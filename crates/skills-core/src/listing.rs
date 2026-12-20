//! What Claude Code tells the model about your skills.
//!
//! At the start of a session Claude Code puts a listing of every skill's name
//! and description into context. Its documentation
//! (code.claude.com/docs/en/skills, "Skill descriptions are cut short") gives
//! the rules this module follows:
//!
//! - The listing has a character budget of 1% of the model's context window
//!   (`skillListingBudgetFraction`), or the fixed count in
//!   `SLASH_COMMAND_TOOL_CHAR_BUDGET`.
//! - Every name is always listed. When the listing is over budget,
//!   descriptions are dropped, starting with the skills invoked least.
//! - `description` plus `when_to_use` is cut at 1,536 characters
//!   (`skillListingMaxDescChars`) whatever the budget.
//! - `disable-model-invocation: true` and the `skillOverrides` states
//!   `user-invocable-only` and `off` hide a skill from the model; `name-only`
//!   lists it without a description. Overrides don't apply to plugin skills.
//!
//! The documentation doesn't say how the 1% converts to characters. This
//! module uses 4 characters per token, which gives the 8,000 characters
//! Claude Code used for a 200k window. Skills bundled with Claude Code are in
//! the same listing and aren't counted here, so the result is a lower bound.

use std::collections::HashMap;
use std::path::Path;

use crate::agents::claude_config_dir;
use crate::env::Env;
use crate::projects::read_capped;
use crate::skill_md::SkillMeta;

pub const DEFAULT_BUDGET_FRACTION: f64 = 0.01;
pub const DEFAULT_MAX_DESC_CHARS: usize = 1_536;
/// The context window assumed when the model isn't known.
pub const DEFAULT_WINDOW_TOKENS: usize = 200_000;
const CHARS_PER_TOKEN: f64 = 4.0;
/// Punctuation around one entry (`- name: description\n`).
const ENTRY_OVERHEAD: usize = 5;

/// A `skillOverrides` state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Override {
    On,
    NameOnly,
    /// `user-invocable-only` and `off`: the model doesn't see the skill.
    Hidden,
}

/// The settings file SkillsMate writes `skillOverrides` to: the project's
/// local settings, like Claude Code's own `/skills` menu, or the user's
/// settings for every project.
pub fn overrides_file(env: &Env, project: Option<&Path>) -> std::path::PathBuf {
    match project {
        Some(dir) => dir.join(".claude").join("settings.local.json"),
        None => claude_config_dir(env).join("settings.json"),
    }
}

/// The settings Claude Code reads before the file SkillsMate writes: none
/// for the user's settings, the user's and the project's for a project.
pub(crate) fn settings_below(env: &Env, project: Option<&Path>) -> ListingSettings {
    let mut settings = ListingSettings::default();
    if let Some(dir) = project {
        for file in [
            claude_config_dir(env).join("settings.json"),
            dir.join(".claude").join("settings.json"),
        ] {
            if let Some(json) = read_capped(&file)
                .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            {
                settings.apply(&json);
            }
        }
    }
    settings
}

/// The settings that shape the listing, merged from user, project and local
/// settings (later ones win).
#[derive(Debug, Clone, PartialEq)]
pub struct ListingSettings {
    pub budget_fraction: f64,
    /// A fixed budget from `SLASH_COMMAND_TOOL_CHAR_BUDGET`.
    pub char_budget: Option<usize>,
    pub max_desc_chars: usize,
    pub overrides: HashMap<String, Override>,
}

impl Default for ListingSettings {
    fn default() -> Self {
        Self {
            budget_fraction: DEFAULT_BUDGET_FRACTION,
            char_budget: None,
            max_desc_chars: DEFAULT_MAX_DESC_CHARS,
            overrides: HashMap::new(),
        }
    }
}

impl ListingSettings {
    /// Reads Claude Code's settings for a session started in `project`, or
    /// outside any project.
    pub fn read(env: &Env, project: Option<&Path>) -> Self {
        let mut settings = Self::default();
        if let Some(n) = env
            .var("SLASH_COMMAND_TOOL_CHAR_BUDGET")
            .and_then(|v| v.parse().ok())
        {
            settings.char_budget = Some(n);
        }
        let mut files = vec![claude_config_dir(env).join("settings.json")];
        if let Some(dir) = project {
            files.push(dir.join(".claude").join("settings.json"));
            files.push(dir.join(".claude").join("settings.local.json"));
        }
        for file in files {
            if let Some(json) = read_capped(&file)
                .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            {
                settings.apply(&json);
            }
        }
        settings
    }

    pub(crate) fn apply(&mut self, json: &serde_json::Value) {
        if let Some(f) = json
            .get("skillListingBudgetFraction")
            .and_then(|v| v.as_f64())
            .filter(|f| f.is_finite() && *f > 0.0 && *f <= 1.0)
        {
            self.budget_fraction = f;
        }
        if let Some(n) = json
            .get("skillListingMaxDescChars")
            .and_then(|v| v.as_u64())
        {
            self.max_desc_chars = usize::try_from(n).unwrap_or(usize::MAX);
        }
        // Settings can also set the environment variable.
        if let Some(n) = json
            .get("env")
            .and_then(|e| e.get("SLASH_COMMAND_TOOL_CHAR_BUDGET"))
            .and_then(|v| match v {
                serde_json::Value::String(s) => s.trim().parse::<usize>().ok(),
                other => other.as_u64().and_then(|n| usize::try_from(n).ok()),
            })
        {
            self.char_budget = Some(n);
        }
        if let Some(map) = json.get("skillOverrides").and_then(|v| v.as_object()) {
            for (name, state) in map {
                let state = match state.as_str() {
                    Some("on") => Override::On,
                    Some("name-only") => Override::NameOnly,
                    Some("user-invocable-only") | Some("off") => Override::Hidden,
                    _ => continue,
                };
                self.overrides.insert(name.clone(), state);
            }
        }
    }

    /// The `skillOverrides` state of a skill; `On` when there is none.
    pub fn state(&self, skill: &str) -> Override {
        self.overrides.get(skill).copied().unwrap_or(Override::On)
    }

    /// The listing's budget in characters for a context window.
    pub fn budget_chars(&self, window_tokens: usize) -> usize {
        self.char_budget.unwrap_or_else(|| {
            (window_tokens as f64 * self.budget_fraction * CHARS_PER_TOKEN).round() as usize
        })
    }
}

/// A skill a session could list.
#[derive(Debug, Clone)]
pub struct Candidate<'a> {
    /// The name Claude Code lists it under (`plugin:skill` for plugin skills).
    pub name: String,
    pub meta: &'a SkillMeta,
    /// Plugin skills ignore `skillOverrides`.
    pub from_plugin: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shown {
    /// Name and description.
    Full,
    /// Name and description, cut at the per-skill cap.
    Cut,
    /// Name only, by a `skillOverrides` entry.
    NameOnly,
    /// Not in the listing: the model can't pick the skill on its own.
    Hidden,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub shown: Shown,
    /// Characters the entry takes in the listing; 0 when hidden.
    pub chars: usize,
    /// Characters of description text listed, after the cap.
    pub desc_chars: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listing {
    /// Same order as the candidates.
    pub entries: Vec<Entry>,
    pub budget_chars: usize,
    /// What the listing needs with every description in place.
    pub wanted_chars: usize,
    /// The fewest descriptions Claude Code must drop to fit the budget; 0
    /// when the listing fits. Which ones depends on how often each skill is
    /// invoked, which SkillsMate doesn't know.
    pub min_dropped: usize,
}

impl Listing {
    pub fn over_by(&self) -> usize {
        self.wanted_chars.saturating_sub(self.budget_chars)
    }

    pub fn listed(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| e.shown != Shown::Hidden)
            .count()
    }
}

/// The descriptions Claude Code most likely drops from a listing that is over
/// budget: least-used skills first (the longer description first among
/// equals), until it fits. Indexes into `listing.entries`.
pub fn likely_dropped(listing: &Listing, uses: impl Fn(&str) -> u64) -> Vec<usize> {
    let mut order: Vec<(u64, usize)> = listing
        .entries
        .iter()
        .enumerate()
        .filter(|(_, e)| e.desc_chars > 0)
        .map(|(i, e)| (uses(&e.name), i))
        .collect();
    order.sort_by(|(a_uses, a), (b_uses, b)| {
        a_uses.cmp(b_uses).then_with(|| {
            listing.entries[*b]
                .desc_chars
                .cmp(&listing.entries[*a].desc_chars)
        })
    });
    let mut over = listing.over_by();
    let mut dropped = Vec::new();
    for (_, i) in order {
        if over == 0 {
            break;
        }
        over = over.saturating_sub(listing.entries[i].desc_chars);
        dropped.push(i);
    }
    dropped
}

/// Works out the listing for one session.
pub fn simulate(
    candidates: &[Candidate<'_>],
    settings: &ListingSettings,
    window_tokens: usize,
) -> Listing {
    let entries: Vec<Entry> = candidates.iter().map(|c| entry(c, settings)).collect();
    let budget_chars = settings.budget_chars(window_tokens);
    let wanted_chars: usize = entries.iter().map(|e| e.chars).sum();

    // Dropping the longest descriptions first frees the most per skill, so
    // it gives the smallest number that can fit.
    let mut descs: Vec<usize> = entries
        .iter()
        .map(|e| e.desc_chars)
        .filter(|n| *n > 0)
        .collect();
    descs.sort_unstable_by(|a, b| b.cmp(a));
    let mut over = wanted_chars.saturating_sub(budget_chars);
    let mut min_dropped = 0;
    for n in descs {
        if over == 0 {
            break;
        }
        over = over.saturating_sub(n);
        min_dropped += 1;
    }

    Listing {
        entries,
        budget_chars,
        wanted_chars,
        min_dropped,
    }
}

fn entry(c: &Candidate<'_>, settings: &ListingSettings) -> Entry {
    let state = if c.from_plugin {
        Override::On
    } else {
        settings
            .overrides
            .get(&c.name)
            .copied()
            .unwrap_or(Override::On)
    };
    let name_chars = c.name.chars().count() + ENTRY_OVERHEAD;
    if c.meta.model_invocation_disabled || state == Override::Hidden {
        return Entry {
            name: c.name.clone(),
            shown: Shown::Hidden,
            chars: 0,
            desc_chars: 0,
        };
    }
    if state == Override::NameOnly {
        return Entry {
            name: c.name.clone(),
            shown: Shown::NameOnly,
            chars: name_chars,
            desc_chars: 0,
        };
    }
    let mut full = c.meta.description.chars().count();
    if let Some(when) = &c.meta.when_to_use {
        // Listed after the description, with a space between.
        full += when.chars().count() + 1;
    }
    let desc_chars = full.min(settings.max_desc_chars);
    Entry {
        name: c.name.clone(),
        shown: if full > settings.max_desc_chars {
            Shown::Cut
        } else {
            Shown::Full
        },
        chars: name_chars + desc_chars,
        desc_chars,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(description_chars: usize) -> SkillMeta {
        SkillMeta {
            name: "x".into(),
            description: "d".repeat(description_chars),
            ..SkillMeta::default()
        }
    }

    fn candidate<'a>(name: &str, meta: &'a SkillMeta) -> Candidate<'a> {
        Candidate {
            name: name.into(),
            meta,
            from_plugin: false,
        }
    }

    #[test]
    fn budget_follows_the_window_the_fraction_and_the_fixed_count() {
        let mut s = ListingSettings::default();
        assert_eq!(s.budget_chars(200_000), 8_000);
        assert_eq!(s.budget_chars(1_000_000), 40_000);
        s.budget_fraction = 0.02;
        assert_eq!(s.budget_chars(200_000), 16_000);
        s.char_budget = Some(30_000);
        assert_eq!(s.budget_chars(200_000), 30_000);
    }

    #[test]
    fn a_listing_that_fits_drops_nothing() {
        let m = meta(100);
        let listing = simulate(
            &[candidate("one", &m), candidate("two", &m)],
            &ListingSettings::default(),
            200_000,
        );
        assert_eq!(listing.wanted_chars, 2 * (3 + ENTRY_OVERHEAD + 100));
        assert_eq!((listing.over_by(), listing.min_dropped), (0, 0));
        assert_eq!(listing.listed(), 2);
    }

    #[test]
    fn overflow_counts_the_fewest_descriptions_to_drop() {
        let (small, big) = (meta(100), meta(1_000));
        let mut candidates = vec![candidate("big-a", &big), candidate("big-b", &big)];
        let names: Vec<String> = (0..70).map(|i| format!("s{i:02}")).collect();
        candidates.extend(names.iter().map(|n| candidate(n, &small)));
        let listing = simulate(&candidates, &ListingSettings::default(), 200_000);
        // 2 × 1,010 + 70 × 108 = 9,580: 1,580 over, so both big ones go.
        assert_eq!(listing.wanted_chars, 9_580);
        assert_eq!(listing.over_by(), 1_580);
        assert_eq!(listing.min_dropped, 2);
    }

    #[test]
    fn the_least_used_descriptions_are_dropped_first() {
        let m = meta(3_000);
        let settings = ListingSettings {
            max_desc_chars: 3_000,
            ..ListingSettings::default()
        };
        let listing = simulate(
            &[
                candidate("daily", &m),
                candidate("never", &m),
                candidate("rare", &m),
            ],
            &settings,
            200_000,
        );
        // 9,024 wanted, 8,000 allowed: one description has to go.
        let uses = |name: &str| match name {
            "daily" => 40,
            "rare" => 2,
            _ => 0,
        };
        assert_eq!(likely_dropped(&listing, uses), [1]);
        assert!(likely_dropped(&simulate(&[], &settings, 200_000), uses).is_empty());
    }

    #[test]
    fn caps_overrides_and_frontmatter_shape_each_entry() {
        let long = SkillMeta {
            when_to_use: Some("w".repeat(600)),
            ..meta(1_000)
        };
        let off = SkillMeta {
            model_invocation_disabled: true,
            ..meta(50)
        };
        let plain = meta(50);
        let mut settings = ListingSettings::default();
        settings.apply(&serde_json::json!({
            "skillListingMaxDescChars": 1200,
            "skillOverrides": {"quiet": "name-only", "gone": "off", "plug:in": "off", "odd": 3}
        }));
        let mut plugin = candidate("plug:in", &plain);
        plugin.from_plugin = true;
        let listing = simulate(
            &[
                candidate("long", &long),
                candidate("manual", &off),
                candidate("quiet", &plain),
                candidate("gone", &plain),
                plugin,
            ],
            &settings,
            200_000,
        );
        let shown: Vec<(Shown, usize)> = listing
            .entries
            .iter()
            .map(|e| (e.shown, e.desc_chars))
            .collect();
        assert_eq!(
            shown,
            [
                (Shown::Cut, 1_200),
                (Shown::Hidden, 0),
                (Shown::NameOnly, 0),
                (Shown::Hidden, 0),
                (Shown::Full, 50),
            ]
        );
        assert_eq!(listing.listed(), 3);
    }

    #[test]
    fn settings_merge_with_local_winning() {
        let home = tempfile::tempdir().expect("tempdir");
        let project = tempfile::tempdir().expect("tempdir");
        let write = |path: &Path, json: serde_json::Value| {
            std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
            std::fs::write(path, json.to_string()).expect("write");
        };
        write(
            &home.path().join(".claude").join("settings.json"),
            serde_json::json!({
                "skillListingBudgetFraction": 0.02,
                "skillOverrides": {"a": "off", "b": "name-only"},
                "env": {"SLASH_COMMAND_TOOL_CHAR_BUDGET": "12000"}
            }),
        );
        write(
            &project.path().join(".claude").join("settings.local.json"),
            serde_json::json!({"skillOverrides": {"a": "on"}, "skillListingBudgetFraction": 7}),
        );
        let env = Env::new(home.path().to_path_buf(), []);

        let global = ListingSettings::read(&env, None);
        assert_eq!(global.char_budget, Some(12_000));
        assert_eq!(global.overrides.get("a"), Some(&Override::Hidden));

        let local = ListingSettings::read(&env, Some(project.path()));
        assert_eq!(local.budget_fraction, 0.02);
        assert_eq!(local.overrides.get("a"), Some(&Override::On));
        assert_eq!(local.overrides.get("b"), Some(&Override::NameOnly));
    }
}
