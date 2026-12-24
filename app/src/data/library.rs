//! Local library: scanning installed skills and building the Overview,
//! Installed and Agents pages.

use skills_core::watch::{fingerprint, watch_set, WatchSet};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use skills_core::agents::{detected_agents, Agent};
use skills_core::health::{self, round_k, startup_tokens, HealthReport, Severity};
use skills_core::listing::{ListingSettings, Override};
use skills_core::lock::{read_global, LockState};
use skills_core::scan::{scan_scope, InstalledSkill};
use skills_core::skillset::install_command;
use skills_core::stats::{format_bytes, skill_facts, summarize, SkillFacts, Summary, Today};
use skills_core::usage::Usage;
use skills_core::{Env, Scope};

use crate::data::groups::{self, agent_names, GroupList};
use crate::data::health::{health_view, local_hash, HealthView};
use crate::data::state::{blocking, plural, AppState, State};
use crate::i18n::tr;

const MAX_AGENT_BARS: usize = 8;
const MAX_SOURCE_BARS: usize = 6;
/// The Overview's line when no local check found anything. Online audits
/// run only when asked, so it doesn't speak for them.
pub const NO_PROBLEMS: &str = tk!("No problems found by the local checks.");
/// The bar of skills that didn't come from skills.sh.
const LOCAL_SOURCE: &str = tk!("Local (not from skills.sh)");

/// What the app keeps from the last scan.
#[derive(Default)]
pub struct LibraryState {
    /// Rows of the Installed page, without their update badge.
    pub rows: Vec<SkillRow>,
    /// The scanned skills, their facts and health, in the same order.
    pub skills: Vec<InstalledSkill>,
    pub facts: Vec<SkillFacts>,
    pub health: HealthReport,
    pub overview: Overview,
    /// Installed skills to check for audits.
    pub audit_targets: Vec<AuditTarget>,
    /// `(source, name)` and `(source, dir name)` of managed skills, for
    /// "Installed" markers on directory pages.
    pub installed: HashSet<(String, String)>,
    pub agents: Vec<AgentRow>,
    pub detected: usize,
    pub status: String,
    /// Skills in projects and in Claude Code plugins.
    pub projects: GroupList,
    pub plugins: GroupList,
    pub listing: GroupList,
}

#[derive(Debug, Clone)]
pub struct SkillRow {
    /// Frontmatter name; identifies the skill everywhere.
    pub key: String,
    pub name: String,
    pub description: String,
    pub agents: String,
    /// Its folder, with `~` for the home folder.
    pub path: String,
    pub source: String,
    pub meta: String,
    /// "Update available" etc., "" when unknown or up to date.
    pub update: String,
    /// Installed from skills.sh (has a source in the lockfile).
    pub managed: bool,
    /// At least one detected agent can see it.
    pub visible: bool,
    /// How often Claude Code and Codex used it; "" when unknown or not theirs.
    pub usage: String,
    /// The same in a few words, for a list row.
    pub usage_short: String,
    /// No use seen lately, and Claude Code still lists its description.
    pub unused: bool,
    /// Claude Code has it, so its listing can be changed.
    pub claude: bool,
    /// Tokens its name and description take at every session start.
    pub startup_tokens: usize,
}

/// Where a skill is on disk and how to install it again: what "Open
/// SKILL.md", "Show in folder" and the two Copy actions use.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkillLinks {
    pub name: String,
    pub folder: PathBuf,
    pub skill_md: PathBuf,
    /// The folder's full path, as copied.
    pub path: String,
    /// The skills CLI command that installs it; "" when it isn't from
    /// skills.sh or GitHub.
    pub command: String,
}

impl SkillLinks {
    pub fn new(skill: &InstalledSkill, source: Option<&str>) -> Self {
        let folder = skill.primary_path().to_path_buf();
        SkillLinks {
            name: skill.meta.display_name(),
            skill_md: folder.join("SKILL.md"),
            path: folder.display().to_string(),
            command: source
                .and_then(|s| install_command(s, &skill.meta.name))
                .unwrap_or_default(),
            folder,
        }
    }
}

/// The links of the installed skill `key`, from the last scan.
pub fn skill_links(state: &AppState, key: &str) -> Option<SkillLinks> {
    let st = state.lock();
    let lib = &st.library;
    let i = lib.skills.iter().position(|s| s.meta.name == key)?;
    Some(SkillLinks::new(
        &lib.skills[i],
        lib.facts.get(i).and_then(|f| f.source.as_deref()),
    ))
}

/// A filter chip of the Installed page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    All,
    Changed,
    Managed,
    Local,
    Unused,
    Hidden,
}

/// The chips in order, with their labels.
pub const FILTERS: [(Filter, &str); 6] = [
    (Filter::All, tk!("All")),
    (Filter::Changed, tk!("Changed")),
    (Filter::Managed, tk!("From skills.sh")),
    (Filter::Local, tk!("Local")),
    (Filter::Unused, tk!("Unused lately")),
    (Filter::Hidden, tk!("Not visible to agents")),
];

impl Filter {
    pub fn test(self, s: &SkillRow) -> bool {
        match self {
            Filter::All => true,
            Filter::Changed => !s.update.is_empty(),
            Filter::Managed => s.managed,
            Filter::Local => !s.managed,
            Filter::Unused => s.unused,
            Filter::Hidden => !s.visible,
        }
    }

    /// The filter in use: a chip disappears when its count drops to zero, and
    /// the page falls back to All.
    pub fn active(self, skills: &[SkillRow]) -> Filter {
        if self == Filter::All || skills.iter().any(|s| self.test(s)) {
            self
        } else {
            Filter::All
        }
    }

    /// The chips to show with their counts: All, and each filter that
    /// matches something.
    pub fn chips(skills: &[SkillRow]) -> Vec<(Filter, &'static str, usize)> {
        FILTERS
            .iter()
            .map(|(f, label)| (*f, tr(label), skills.iter().filter(|s| f.test(s)).count()))
            .filter(|(f, _, n)| *f == Filter::All || *n > 0)
            .collect()
    }

    /// The rows that pass the filter and contain `needle` (lowercase, "" for
    /// any) in their name, description, source or agents.
    pub fn rows(self, skills: &[SkillRow], needle: &str) -> Vec<SkillRow> {
        skills
            .iter()
            .filter(|s| {
                self.test(s)
                    && (needle.is_empty()
                        || [&s.name, &s.description, &s.source, &s.agents]
                            .iter()
                            .any(|f| f.to_lowercase().contains(needle)))
            })
            .cloned()
            .collect()
    }
}

/// What the Unused lately filter found, and what it can't know.
pub fn unused_note(rows: &[SkillRow]) -> String {
    let tokens: usize = rows.iter().map(|r| r.startup_tokens).sum();
    t!("Claude Code and Codex didn't use {} in the last {} days. Together: ~{} tokens at every session start. Use by other agents isn't counted.", if rows.len() == 1 { t!("this skill") } else { t!("these skills") }, groups::UNUSED_DAYS, round_k(tokens))
}

/// The day a skill was installed: from the lockfile, else when its SKILL.md
/// was last written.
fn installed_day(skill: &InstalledSkill, facts: &SkillFacts, today: Today) -> Option<i64> {
    let recorded = facts.installed_at.as_deref();
    if let Some(day) = recorded.and_then(|at| today.day_of(at)) {
        return Some(day);
    }
    let written = std::fs::metadata(skill.primary_path().join("SKILL.md"))
        .and_then(|m| m.modified())
        .ok()?;
    let secs = written
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    Some(today.day_of_unix(secs))
}

#[derive(Debug, Clone)]
pub struct AgentRow {
    pub name: String,
    pub id: String,
    pub detected: bool,
    pub universal: bool,
    pub global_dir: String,
    pub skills: String,
}

#[derive(Debug, Clone)]
pub struct AuditTarget {
    pub name: String,
    /// `None` for skills not installed from skills.sh.
    pub source: Option<String>,
    pub slug: String,
}

#[derive(Debug, Clone, Default)]
pub struct Bar {
    pub label: String,
    pub value: String,
    pub fraction: f32,
}

#[derive(Debug, Clone)]
pub struct RecentRow {
    pub name: String,
    pub source: String,
    pub when: String,
}

/// A line of the Overview's "Needs attention" list. `kind` is a status mark:
/// 0 fine, 1 warning, 2 failure, 3 neutral.
#[derive(Debug, Clone)]
pub struct Attention {
    pub text: String,
    pub kind: u8,
    /// Which line it is, for the code that replaces or drops it later.
    pub topic: Topic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Topic {
    /// "No problems found": dropped once anything is wrong.
    AllClear,
    /// The result of the last security audit.
    Audit,
    Other,
}

#[derive(Debug, Clone, Default)]
pub struct Overview {
    pub skills: String,
    pub skills_note: String,
    pub agents: String,
    pub agents_note: String,
    /// What every session starts with: the names and descriptions.
    pub startup: String,
    pub startup_note: String,
    pub updated: String,
    pub updated_note: String,
    pub per_agent: Vec<Bar>,
    pub per_agent_note: String,
    pub per_source: Vec<Bar>,
    pub per_source_note: String,
    pub recent: Vec<RecentRow>,
    pub attention: Vec<Attention>,
    /// Set when no skill is installed: the Overview leads with it.
    pub welcome: Option<Welcome>,
}

/// The Overview's welcome for a new or empty setup.
#[derive(Debug, Clone, Default)]
pub struct Welcome {
    pub text: String,
    /// The detected agents, or that none was found.
    pub agents: String,
    /// When no agent is detected: which are supported and where they're
    /// looked for.
    pub no_agent: Option<String>,
}

/// Agents named first when none is detected, by how many people use them.
const WELL_KNOWN: [&str; 6] = [
    "claude-code",
    "codex",
    "cursor",
    "gemini-cli",
    "github-copilot",
    "opencode",
];

fn welcome(env: &Env, detected: &[Agent]) -> Welcome {
    let names: Vec<String> = detected
        .iter()
        .filter(|a| a.id() != "universal")
        .map(|a| a.display_name().to_owned())
        .collect();
    let agents = if names.is_empty() {
        t!("No supported coding agent found on this computer.").to_owned()
    } else {
        t!(
            "Found {} on this computer. Skills you install here work in {}.",
            crate::data::actions::list_names(&names),
            if names.len() == 1 {
                "it"
            } else {
                "all of them"
            }
        )
    };
    let no_agent = names.is_empty().then(|| {
        let home = env.home();
        let examples: Vec<String> = WELL_KNOWN
            .iter()
            .filter_map(|id| {
                let agent = Agent::by_id(id)?;
                let path = agent.detect_path(env)?;
                let shown = match path.strip_prefix(home) {
                    Ok(rel) => format!("~/{}", rel.display()),
                    Err(_) => path.display().to_string(),
                };
                Some(format!("{} ({shown})", agent.display_name()))
            })
            .collect();
        let supported = Agent::all().filter(|a| a.id() != "universal").count();
        t!("SkillsMate supports {} coding agents and finds each one by its folder, for example {}. Install an agent, then press Refresh. Agents lists every supported agent and its skills folder.", supported, crate::data::actions::list_names(&examples))
    });
    Welcome {
        text: t!("Skills teach your coding agents new workflows and know-how. Start with a popular one, or browse skills.sh in Discover.").into(),
        agents,
        no_agent,
    }
}

/// Everything the window shows about the local library.
#[derive(Clone, Default)]
pub struct LibraryView {
    pub overview: Overview,
    pub skills: Vec<SkillRow>,
    pub status: String,
    pub agents: Vec<AgentRow>,
    pub detected_agents: usize,
    pub health: HealthView,
    pub projects: GroupList,
    pub plugins: GroupList,
    pub listing: GroupList,
    /// "Update all (3)" when skills.sh has updates for untouched skills; ""
    /// otherwise.
    pub update_all: String,
}

pub fn library_view(st: &State) -> LibraryView {
    let lib = &st.library;
    let skills = lib
        .rows
        .iter()
        .map(|row| SkillRow {
            update: st
                .updates
                .results
                .get(&row.key)
                .map(|u| u.badge())
                .unwrap_or_default()
                .to_owned(),
            ..row.clone()
        })
        .collect();
    // Known from the last update check, so it outlives a rescan.
    let mut overview = lib.overview.clone();
    let available = st.updates.available();
    if available > 0 {
        overview.attention.insert(
            0,
            Attention {
                text: t!(
                    "{} available. See Health.",
                    plural(available, "update", "updates")
                ),
                kind: 1,
                topic: Topic::Other,
            },
        );
    }
    LibraryView {
        overview,
        skills,
        status: lib.status.clone(),
        agents: lib.agents.clone(),
        detected_agents: lib.detected,
        health: health_view(st),
        projects: lib.projects.clone(),
        plugins: lib.plugins.clone(),
        listing: lib.listing.clone(),
        update_all: match crate::data::actions::update_all_keys(st).len() {
            0 => String::new(),
            n => t!("Update all ({})", n),
        },
    }
}

/// Scans global, project and plugin skills and returns the refreshed library.
pub async fn refresh(state: &AppState) -> Result<LibraryView, String> {
    let env = state.env()?;
    let (library, set, baseline) = blocking(move || {
        // Taken before the scan, so a change during it is noticed next time.
        let set = watch_set(&env);
        let baseline = fingerprint(&set);
        (scan(&env), set, baseline)
    })
    .await?;
    state.lock().watch = WatchState {
        set: Some(Arc::new(set)),
        baseline,
        pending: None,
    };
    Ok(store(state, library).await)
}

/// What the disk looked like at the last scan.
#[derive(Default)]
pub struct WatchState {
    set: Option<Arc<WatchSet>>,
    baseline: u64,
    /// A changed fingerprint seen once; a change counts when it holds for
    /// two looks in a row, so a CLI still writing isn't scanned half-way.
    pending: Option<u64>,
}

/// Whether skills changed on disk since the last scan, by the CLI, an agent
/// or by hand. Called about once a second.
pub async fn disk_changed(state: &AppState) -> Result<bool, String> {
    let Some(set) = state.lock().watch.set.clone() else {
        return Ok(false);
    };
    let now = blocking(move || fingerprint(&set)).await?;
    let mut st = state.lock();
    let w = &mut st.watch;
    if now == w.baseline {
        w.pending = None;
        return Ok(false);
    }
    if w.pending == Some(now) {
        return Ok(true);
    }
    w.pending = Some(now);
    Ok(false)
}

/// One usage scan at a time: the first one reads every transcript.
static USAGE_SCAN: AtomicBool = AtomicBool::new(false);

/// Reads what Claude Code's and Codex's transcripts gained since the last time, then
/// returns the library with the new use counts. `None` when a scan is
/// already running or no count changed, so the library shown is current.
pub async fn scan_usage(state: &AppState) -> Result<Option<LibraryView>, String> {
    let env = state.env()?;
    if USAGE_SCAN.swap(true, Ordering::SeqCst) {
        return Ok(None);
    }
    let library = blocking(move || usage_blocking(&env)).await;
    USAGE_SCAN.store(false, Ordering::SeqCst);
    Ok(match library? {
        Some(library) => Some(store(state, library).await),
        None => None,
    })
}

/// Counts new uses and rescans, unless no count changed.
fn usage_blocking(env: &Env) -> Option<LibraryState> {
    let before = Usage::load(env);
    let mut usage = before.clone();
    usage.update(env);
    // Counts that can't be saved are still shown; the next scan redoes them.
    let _ = usage.save(env);
    (!usage.same_counts(&before)).then(|| scan(env))
}

async fn store(state: &AppState, library: LibraryState) -> LibraryView {
    // An update check's result is about the copy it read: one that reads
    // differently now, changed by an agent or by hand, was never checked.
    let checked: Vec<(String, PathBuf)> = {
        let st = state.lock();
        let skills = library.skills.iter();
        skills
            .filter(|s| st.updates.results.contains_key(&s.meta.name))
            .map(|s| (s.meta.name.clone(), s.primary_path().to_path_buf()))
            .collect()
    };
    let hashes = blocking(move || {
        let hashed = checked.into_iter();
        hashed
            .map(|(name, dir)| (name, local_hash(&dir)))
            .collect::<HashMap<_, _>>()
    })
    .await
    .unwrap_or_default();
    let mut guard = state.lock();
    let st = &mut *guard;
    st.library = library;
    // Nor do results for skills that are gone apply.
    let names: HashSet<&str> = st
        .library
        .skills
        .iter()
        .map(|s| s.meta.name.as_str())
        .collect();
    st.updates.keep_current(&names, &hashes);
    library_view(st)
}

fn scan(env: &Env) -> LibraryState {
    let report = scan_scope(env, &Scope::Global);
    let detected = detected_agents(env, None);
    let (lock, lock_note) = match read_global(env) {
        Ok(LockState::Loaded(lock)) => (Some(lock), None),
        Ok(LockState::Missing) => (None, None),
        Ok(LockState::Outdated { version }) => (
            None,
            Some(Attention {
                text: t!("Your skills lockfile is from an older skills CLI (v{}), so update history isn't available. SkillsMate leaves it untouched.", version),
                kind: 1,
                topic: Topic::Other,
            }),
        ),
        Ok(LockState::Newer { version, lock }) => (
            lock,
            Some(Attention {
                text: t!("Your skills lockfile is from a newer skills CLI (v{}). SkillsMate reads it but won't change it; update SkillsMate to manage it again.", version),
                kind: 1,
                topic: Topic::Other,
            }),
        ),
        Err(e) => (
            None,
            Some(Attention {
                text: t!("Couldn't read the skills lockfile: {}", e),
                kind: 2,
                topic: Topic::Other,
            }),
        ),
    };

    let facts: Vec<SkillFacts> = report
        .skills
        .iter()
        .map(|s| skill_facts(s, lock.as_ref()))
        .collect();
    let summary = summarize(
        &report.skills,
        &facts,
        report.problems.len(),
        detected.len(),
        display_name,
    );
    let today = Today::now();
    let usage = Usage::load(env);

    let listed = ListingSettings::read(env, None);

    let rows: Vec<SkillRow> = report
        .skills
        .iter()
        .zip(&facts)
        .map(|(skill, f)| {
            let visible = skill.installs.iter().any(|i| i.agent != "universal");
            let agents = agent_names(skill);
            let updated = f
                .updated_at
                .as_deref()
                .and_then(|d| today.relative(d))
                .map(|r| t!(" · updated {}", r))
                .unwrap_or_default();
            let (claude, codex) = groups::usage_agents(skill);
            SkillRow {
                key: skill.meta.name.clone(),
                name: skill.meta.display_name(),
                description: skill.meta.description.clone(),
                agents,
                path: health::pretty_path(skill.primary_path(), env.home()),
                source: f.source.clone().unwrap_or_else(|| t!("Local").into()),
                meta: format!("{}{updated}", format_bytes(f.size_bytes)),
                update: String::new(),
                managed: f.source.is_some(),
                visible,
                usage: groups::usage_note(&usage, &skill.meta.name, today, claude, codex),
                usage_short: usage_short(&usage, &skill.meta.name, today, claude, codex),
                // Already turned down in Claude Code: nothing left to clean.
                unused: listed.state(&skill.meta.name) == Override::On
                    && groups::unused_lately(&usage, skill, installed_day(skill, f, today), today),
                claude,
                startup_tokens: startup_tokens(&skill.meta),
            }
        })
        .collect();

    let audit_targets = report
        .skills
        .iter()
        .zip(&facts)
        .map(|(skill, f)| AuditTarget {
            name: skill.meta.display_name(),
            source: f.source.clone(),
            slug: skill.dir_name.clone(),
        })
        .collect();

    let installed = report
        .skills
        .iter()
        .zip(&facts)
        .filter_map(|(skill, f)| Some((f.source.clone()?, skill)))
        .flat_map(|(src, skill)| {
            [
                (src.clone(), skill.meta.name.clone()),
                (src, skill.dir_name.clone()),
            ]
        })
        .collect();

    let detected_ids: Vec<&str> = detected.iter().map(|a| a.id()).collect();
    // (skills this agent sees, row), sorted: detected first, then most skills.
    let mut agents: Vec<(usize, AgentRow)> = Agent::all()
        .filter(|a| a.id() != "universal")
        .map(|a| {
            let global_dir = a
                .skills_dir(env, &Scope::Global)
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| t!("No global skills directory").into());
            let skills = summary
                .per_agent
                .iter()
                .find(|(id, _)| *id == a.id())
                .map_or(0, |(_, n)| *n);
            let row = AgentRow {
                name: a.display_name().to_owned(),
                id: a.id().to_owned(),
                detected: detected_ids.contains(&a.id()),
                universal: a.is_universal(),
                global_dir,
                skills: if skills == 0 {
                    String::new()
                } else {
                    plural(skills, "skill", "skills")
                },
            };
            (skills, row)
        })
        .collect();
    agents.sort_by(|(an, a), (bn, b)| {
        b.detected
            .cmp(&a.detected)
            .then_with(|| bn.cmp(an))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    let mut status = match summary.total {
        0 => t!("No global skills found").to_owned(),
        n => plural(n, t!("global skill"), t!("global skills")),
    };
    if summary.problems > 0 {
        status.push_str(&t!(" · {} could not be read", summary.problems));
    }

    let mut health = health::check_listed(&report, env.home(), display_name, |agent, skill| {
        if agent != groups::CLAUDE_CODE {
            Override::On
        } else if skill.meta.model_invocation_disabled {
            Override::Hidden
        } else {
            listed.state(&skill.meta.name)
        }
    });
    // An overlap is settled once Claude Code no longer shows one of the
    // descriptions (by name only, or off), as chosen from Compare.
    health.drop_overlaps(|name| {
        matches!(
            listed.overrides.get(name),
            Some(Override::NameOnly | Override::Hidden)
        )
    });
    let groups::Groups {
        projects,
        plugins,
        listing,
        hidden,
    } = groups::scan(env, &report.skills, &usage, today);
    health.add(hidden);
    let startup = crate::data::health::startup_tile(&health);
    let mut overview = overview(&summary, today, lock_note, startup);
    if summary.total == 0 {
        overview.welcome = Some(welcome(env, &detected));
    }
    health_attention(&mut overview.attention, &health);
    if listing.badge() > 0 {
        overview.attention.retain(|a| a.topic != Topic::AllClear);
        overview.attention.insert(
            0,
            Attention {
                text: t!("Claude Code's skill listing is over budget in {}, so it stops seeing some skill descriptions. See Visibility.", plural(listing.badge(), "place", "places")),
                kind: 1,
                topic: Topic::Other,
            },
        );
    }

    LibraryState {
        rows,
        skills: report.skills,
        facts,
        health,
        overview,
        audit_targets,
        installed,
        agents: agents.into_iter().map(|(_, row)| row).collect(),
        detected: detected.len(),
        status,
        projects,
        plugins,
        listing,
    }
}

/// Points the Overview at the Health page when it found something wrong, so
/// "No problems found" never sits beside a Health badge.
fn health_attention(attention: &mut Vec<Attention>, health: &HealthReport) {
    let problems = health.count(Severity::Problem);
    let warnings = health.count(Severity::Warning);
    let found_problems = plural(problems, "problem", "problems");
    let found_warnings = plural(warnings, "warning", "warnings");
    let text = match (problems > 0, warnings > 0) {
        (true, true) => t!("Health found {} and {}.", found_problems, found_warnings),
        (true, false) => t!("Health found {}.", found_problems),
        (false, true) => t!("Health found {}.", found_warnings),
        (false, false) => return,
    };
    attention.retain(|a| a.topic != Topic::AllClear);
    attention.insert(
        0,
        Attention {
            text,
            kind: if problems > 0 { 2 } else { 1 },
            topic: Topic::Other,
        },
    );
}

pub fn display_name(id: &str) -> &'static str {
    Agent::by_id(id).map_or(t!("Unknown agent"), Agent::display_name)
}

/// "used 4×, last 6 weeks ago" or "never used": `groups::usage_note` without
/// the agents, which the skill's page names.
fn usage_short(usage: &Usage, name: &str, today: Today, claude: bool, codex: bool) -> String {
    let mut seen = Vec::new();
    if claude && usage.has_history() {
        seen.push(usage.skills.get(name));
    }
    if codex && usage.has_codex_history() {
        seen.push(usage.codex.get(name));
    }
    if seen.is_empty() {
        return String::new();
    }
    let used: Vec<_> = seen.into_iter().flatten().filter(|u| u.count > 0).collect();
    let total: u64 = used.iter().map(|u| u.count).sum();
    if total == 0 {
        return t!("never used").to_owned();
    }
    let last = used.iter().filter_map(|u| u.last.as_deref()).max();
    match last.and_then(|d| today.relative(d)) {
        Some(when) => t!("used {}×, last {}", total, when),
        None => t!("used {}×", total),
    }
}

/// One bar per number of skills: agents that see the same number share it,
/// so twenty agents reading one folder aren't twenty equal bars.
/// The bars, and how many agents they name.
fn agent_bars(per_agent: &[(skills_core::agents::AgentId, usize)]) -> (Vec<Bar>, usize) {
    let max = per_agent.iter().map(|(_, n)| *n).max().unwrap_or(1).max(1);
    let mut groups: Vec<(usize, Vec<&'static str>)> = Vec::new();
    for (id, n) in per_agent {
        match groups.iter_mut().find(|(count, _)| count == n) {
            Some((_, names)) => names.push(display_name(id)),
            None => groups.push((*n, vec![display_name(id)])),
        }
    }
    groups.sort_by_key(|g| std::cmp::Reverse(g.0));
    groups.truncate(MAX_AGENT_BARS);
    let named = groups.iter().map(|(_, names)| names.len()).sum();
    let bars = groups
        .into_iter()
        .map(|(n, mut names)| {
            names.sort_unstable_by_key(|a| a.to_lowercase());
            let label = match names.len() {
                0..=3 => names.join(", "),
                many => t!("{} and {} more", names[..2].join(", "), many - 2),
            };
            Bar {
                label,
                value: plural(n, "skill", "skills"),
                fraction: n as f32 / max as f32,
            }
        })
        .collect();
    (bars, named)
}

/// `startup` is Health's "Loaded at session start" figure and its note.
fn overview(
    s: &Summary,
    today: Today,
    lock_note: Option<Attention>,
    startup: (String, String),
) -> Overview {
    let skills_note = if s.total == 0 {
        t!("Nothing installed yet").to_owned()
    } else {
        t!("{} from skills.sh · {} local", s.managed, s.unmanaged)
    };
    let updated = s
        .recent
        .first()
        .and_then(|r| Some((today.relative(&r.updated_at)?, r.name.clone())));
    let (updated, updated_note) =
        updated.unwrap_or_else(|| ("—".into(), t!("No tracked updates").into()));

    let (per_agent, named) = agent_bars(&s.per_agent);
    let per_agent_note = match plural(s.per_agent.len(), "agent", "agents") {
        all if named < s.per_agent.len() => t!("top {} of {}", named, all),
        all => all,
    };

    // Local skills are a source too: without them the bars would describe
    // only part of the library.
    let mut sources: Vec<(String, usize)> = s
        .per_source
        .iter()
        .map(|c| (c.label.clone(), c.count))
        .collect();
    if s.unmanaged > 0 {
        sources.push((tr(LOCAL_SOURCE).to_owned(), s.unmanaged));
        sources.sort_by_key(|s| std::cmp::Reverse(s.1));
    }
    let source_max = sources.first().map_or(1, |(_, n)| *n).max(1);
    let per_source = sources
        .iter()
        .take(MAX_SOURCE_BARS)
        .map(|(label, n)| Bar {
            label: label.clone(),
            value: plural(*n, "skill", "skills"),
            fraction: *n as f32 / source_max as f32,
        })
        .collect();
    let per_source_note = match s.per_source.len() {
        n if sources.len() > MAX_SOURCE_BARS => t!("top {} · {} on skills.sh", MAX_SOURCE_BARS, n),
        0 => String::new(),
        n => t!("{} on skills.sh", n),
    };

    let recent = s
        .recent
        .iter()
        .map(|r| RecentRow {
            name: r.name.clone(),
            source: r.source.clone(),
            when: today.relative(&r.updated_at).unwrap_or_default(),
        })
        .collect();

    Overview {
        skills: s.total.to_string(),
        skills_note,
        agents: s.agents_in_use.to_string(),
        agents_note: t!("of {} detected", s.detected_agents),
        startup: startup.0,
        startup_note: startup.1,
        updated,
        updated_note,
        per_agent,
        per_agent_note,
        per_source,
        per_source_note,
        recent,
        attention: attention(s, lock_note),
        welcome: None,
    }
}

fn attention(s: &Summary, lock_note: Option<Attention>) -> Vec<Attention> {
    let row = |text: String, kind: u8| Attention {
        text,
        kind,
        topic: Topic::Other,
    };
    let mut rows: Vec<Attention> = Vec::new();
    if s.detected_agents == 0 {
        rows.push(row(
            t!("No coding agents detected on this computer.").into(),
            1,
        ));
    }
    if s.unlinked > 0 {
        rows.push(row(
            t!(
                "{} not visible to any detected agent.",
                plural(s.unlinked, "skill is", "skills are")
            ),
            1,
        ));
    }
    if s.problems > 0 {
        rows.push(row(
            t!(
                "{} an invalid SKILL.md and can't be loaded.",
                plural(s.problems, "skill folder has", "skill folders have")
            ),
            1,
        ));
    }
    if let Some(note) = lock_note {
        rows.push(note);
    }
    if !rows.iter().any(|r| r.kind == 1 || r.kind == 2) {
        rows.insert(
            0,
            Attention {
                text: tr(NO_PROBLEMS).into(),
                kind: 0,
                topic: Topic::AllClear,
            },
        );
    }
    if s.unmanaged > 0 {
        rows.push(row(
            t!(
                "{} installed outside skills.sh, so updates and audits aren't available for {}.",
                plural(s.unmanaged, "skill was", "skills were"),
                if s.unmanaged == 1 { "it" } else { "them" }
            ),
            3,
        ));
    }
    if s.total == 0 {
        rows.push(row(t!("No skills installed yet.").into(), 3));
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn agents_with_the_same_number_of_skills_share_a_bar() {
        let (bars, named) = agent_bars(&[("codex", 9), ("claude-code", 8), ("cursor", 8)]);
        assert_eq!((bars.len(), named), (2, 3));

        // More bars than fit: the agents left out aren't counted as shown.
        let ids: Vec<&str> = Agent::all().map(|a| a.id()).collect();
        let many: Vec<(&str, usize)> = ids.iter().enumerate().map(|(i, id)| (*id, i)).collect();
        assert!(many.len() > MAX_AGENT_BARS);
        let (shown, named) = agent_bars(&many);
        assert_eq!((shown.len(), named), (MAX_AGENT_BARS, MAX_AGENT_BARS));
        assert_eq!(bars[0].label, display_name("codex"));
        assert!((bars[0].fraction - 1.0).abs() < f32::EPSILON);
        for id in ["claude-code", "cursor"] {
            assert!(
                bars[1].label.contains(display_name(id)),
                "{}",
                bars[1].label
            );
        }
        assert!(bars[1].fraction < 1.0);
    }

    #[test]
    fn short_usage_counts_every_agent_that_has_the_skill() {
        use skills_core::usage::SkillUse;
        let mut usage = Usage::default();
        assert!(usage_short(&usage, "pdf", Today::utc(0), true, true).is_empty());
        usage.since = Some("2026-01-01T00:00:00Z".into());
        usage.codex_since = usage.since.clone();
        let never = usage_short(&usage, "pdf", Today::utc(0), true, true);
        assert!(!never.is_empty());
        for (map, count) in [(&mut usage.skills, 3), (&mut usage.codex, 4)] {
            map.insert("pdf".into(), SkillUse { count, last: None });
        }
        let both = usage_short(&usage, "pdf", Today::utc(0), true, true);
        assert!(both.contains('7') && both != never, "{both}");
        // Codex doesn't have it, so its uses don't count.
        assert!(usage_short(&usage, "pdf", Today::utc(0), true, false).contains('3'));
    }

    #[test]
    fn links_point_at_the_skill_and_only_managed_skills_get_a_command() {
        use crate::data::testkit;
        let home = testkit::home();
        let state = testkit::scanned(&home);

        let managed = skill_links(&state, testkit::MANAGED[0]).expect("managed");
        assert!(managed.skill_md.is_file());
        assert_eq!(managed.skill_md.parent(), Some(managed.folder.as_path()));
        assert_eq!(managed.path, managed.folder.display().to_string());
        assert!(managed.command.contains(testkit::SOURCE));
        assert!(managed.command.contains(testkit::MANAGED[0]));

        let local = skill_links(&state, testkit::LOCAL).expect("local");
        assert!(local.skill_md.is_file());
        assert!(local.command.is_empty());

        assert!(skill_links(&state, "no-such-skill").is_none());
    }

    /// What `refresh` does off the UI thread.
    fn refresh_blocking(env: &Env) -> LibraryState {
        let set = watch_set(env);
        let _ = fingerprint(&set);
        scan(env)
    }

    /// Times start and rescan on a power user's library. Run with
    /// `cargo test --release -p skillsmate time_large_library -- --ignored --nocapture`.
    #[test]
    #[ignore = "timing, run by hand"]
    fn time_large_library() {
        let home = tempfile::tempdir().expect("tempdir");
        skills_core::fixture::build(home.path(), skills_core::fixture::Size::LARGE)
            .expect("fixture");
        let env = Env::new(home.path().into(), []);
        let ms = |t: Instant| t.elapsed().as_secs_f64() * 1000.0;

        // Start: the first scan the window shows, then use counts read from
        // every transcript and a second scan with them.
        let t = Instant::now();
        let first = refresh_blocking(&env);
        let start = ms(t);
        let t = Instant::now();
        let counted = usage_blocking(&env);
        let usage_cold = ms(t);
        assert!(counted.is_some(), "the first read finds uses");

        // Rescan after an outside change: the same work with no new uses.
        let mut rescans = Vec::new();
        for _ in 0..5 {
            let t = Instant::now();
            let again = refresh_blocking(&env);
            let _ = usage_blocking(&env);
            rescans.push(ms(t));
            assert_eq!(again.rows.len(), first.rows.len());
        }
        rescans.sort_by(f64::total_cmp);
        println!(
            "skills {} · start {start:.0} ms · use counts {usage_cold:.0} ms · rescan {:.0} ms (median of 5)",
            first.rows.len(),
            rescans[2]
        );
    }

    #[test]
    fn welcome_says_where_agents_are_looked_for() {
        let env = Env::new("/home/u".into(), []);
        let none = welcome(&env, &[]);
        let note = none.no_agent.expect("no agent note");
        assert!(note.contains("Claude Code (~/.claude)"), "{note}");

        let claude = Agent::by_id("claude-code").expect("claude exists");
        let found = welcome(&env, &[claude]);
        assert!(found.no_agent.is_none());
        assert!(found.agents.contains("Claude Code"), "{}", found.agents);
    }

    #[test]
    fn overlap_is_compared_then_settled_by_listing() {
        let home = tempfile::tempdir().expect("tempdir");
        let skills = home.path().join(".claude/skills");
        for (name, description) in [
            ("react-perf", "React performance rules for components, hooks, rendering and memoization. Use when optimizing React apps."),
            ("react-speed", "Performance rules for React components, hooks, memoization and rendering. Use when making React apps faster."),
        ] {
            let dir = skills.join(name);
            std::fs::create_dir_all(&dir).expect("skill dir");
            std::fs::write(
                dir.join("SKILL.md"),
                format!("---\nname: {name}\ndescription: {description}\n---\nBody\n"),
            )
            .expect("SKILL.md");
        }
        let env = Env::new(home.path().into(), []);
        let lib = scan(&env);
        let overlap = lib
            .health
            .findings
            .iter()
            .find(|f| f.other.is_some())
            .expect("an overlap");
        for key in [
            &overlap.skill.clone().expect("skill"),
            overlap.other.as_ref().expect("other"),
        ] {
            let side = crate::data::health::compare_side(&lib, key).expect("a side");
            assert!(side.claude, "{key} is a Claude Code skill");
            assert!(!side.description.is_empty() && !side.size.is_empty());
        }

        let file = skills_core::listing::overrides_file(&env, None);
        std::fs::create_dir_all(file.parent().expect("parent")).expect("settings dir");
        std::fs::write(&file, r#"{"skillOverrides": {"react-speed": "name-only"}}"#)
            .expect("settings");
        let before = lib.health.startup_by_agent[0].1;
        let lib = scan(&env);
        assert!(lib.health.findings.iter().all(|f| f.other.is_none()));
        // Its description no longer counts towards every session.
        assert!(lib.health.startup_by_agent[0].1 < before);
    }

    fn row(key: &str, managed: bool, visible: bool, update: &str) -> SkillRow {
        SkillRow {
            key: key.to_owned(),
            name: key.to_owned(),
            description: format!("About {key}"),
            agents: "Claude Code".to_owned(),
            path: String::new(),
            source: if managed { "acme/skills" } else { "Local" }.to_owned(),
            meta: String::new(),
            update: update.to_owned(),
            managed,
            visible,
            usage: String::new(),
            usage_short: String::new(),
            unused: false,
            claude: true,
            startup_tokens: 10,
        }
    }

    #[test]
    fn filters_count_fall_back_and_search() {
        let rows = [
            row("pdf", true, true, "changed"),
            row("docx", true, true, ""),
            row("notes", false, true, ""),
        ];
        let keys = |rows: Vec<SkillRow>| rows.into_iter().map(|r| r.key).collect::<Vec<_>>();

        // A chip per filter that matches something, with its count.
        let chips: Vec<(Filter, usize)> = Filter::chips(&rows)
            .into_iter()
            .map(|(f, _, n)| (f, n))
            .collect();
        assert_eq!(
            chips,
            [
                (Filter::All, 3),
                (Filter::Changed, 1),
                (Filter::Managed, 2),
                (Filter::Local, 1)
            ]
        );
        assert_eq!(Filter::chips(&[]).len(), 1, "All stays on an empty list");
        for (filter, _) in FILTERS {
            assert_eq!(
                filter.rows(&rows, "").len(),
                rows.iter().filter(|r| filter.test(r)).count()
            );
        }

        // A filter nothing matches anymore falls back to All.
        assert_eq!(Filter::Hidden.active(&rows), Filter::All);
        assert_eq!(Filter::Local.active(&rows), Filter::Local);

        assert_eq!(keys(Filter::Managed.rows(&rows, "")), ["pdf", "docx"]);
        assert_eq!(keys(Filter::Local.rows(&rows, "")), ["notes"]);
        // The search reads the name, description, source and agents.
        assert_eq!(keys(Filter::All.rows(&rows, "about docx")), ["docx"]);
        assert_eq!(keys(Filter::All.rows(&rows, "acme")), ["pdf", "docx"]);
        assert_eq!(Filter::All.rows(&rows, "claude").len(), 3);
        assert!(Filter::Local.rows(&rows, "pdf").is_empty());
    }

    #[test]
    fn scan_counts_skills_sources_and_agents() {
        use crate::data::testkit::{self, LOCAL, MANAGED, SOURCE};
        let home = testkit::home();
        let lib = scan(&testkit::env(&home));
        let total = MANAGED.len() + 1;

        let mut keys: Vec<&str> = lib.rows.iter().map(|r| r.key.as_str()).collect();
        keys.sort_unstable();
        assert_eq!(keys, [MANAGED[0], LOCAL, MANAGED[1]]);
        for row in &lib.rows {
            let managed = MANAGED.contains(&row.key.as_str());
            assert_eq!(row.managed, managed, "{}", row.key);
            assert_eq!(row.source == SOURCE, managed, "{}", row.key);
            assert!(row.visible && row.update.is_empty(), "{}", row.key);
            assert!(row.agents.contains(display_name("claude-code")));
        }
        // The same order everywhere, so an index means the same skill.
        assert_eq!(lib.skills.len(), total);
        assert_eq!(lib.facts.len(), total);
        assert_eq!(lib.audit_targets.len(), total);
        for (row, skill) in lib.rows.iter().zip(&lib.skills) {
            assert_eq!(row.key, skill.meta.name);
        }
        assert_eq!(
            lib.audit_targets
                .iter()
                .filter(|t| t.source.as_deref() == Some(SOURCE))
                .count(),
            MANAGED.len()
        );
        for name in MANAGED {
            assert!(lib
                .installed
                .contains(&(SOURCE.to_owned(), name.to_owned())));
        }
        assert!(!lib.installed.iter().any(|(_, name)| name == LOCAL));

        let o = &lib.overview;
        assert_eq!(o.skills, total.to_string());
        assert!(o.welcome.is_none());
        assert!(lib.status.contains(&total.to_string()), "{}", lib.status);
        let source = o
            .per_source
            .iter()
            .find(|b| b.label == SOURCE)
            .expect("a bar for the source");
        assert_eq!(source.value, plural(MANAGED.len(), "skill", "skills"));
        assert!((source.fraction - 1.0).abs() < f32::EPSILON);
        let agent = o
            .per_agent
            .iter()
            .find(|b| b.label.contains(display_name("claude-code")))
            .expect("a bar for Claude Code");
        assert_eq!(agent.value, plural(total, "skill", "skills"));
        // The same figure as Health's tile, not a sum over every skill.
        assert_eq!(
            (o.startup.clone(), o.startup_note.clone()),
            crate::data::health::startup_tile(&lib.health)
        );
        assert!(!lib.health.startup_by_agent.is_empty());
        assert_eq!(o.recent.len(), MANAGED.len());
        assert!(o.recent.iter().all(|r| r.source == SOURCE));
        // Health found the broken link, so the Overview doesn't say all is well.
        #[cfg(unix)]
        {
            assert!(lib.health.count(Severity::Problem) + lib.health.count(Severity::Warning) > 0);
            assert!(o.attention.iter().all(|a| a.kind != 0));
            assert!(o.attention[0].kind == 1 || o.attention[0].kind == 2);
        }

        // Agents: detected first, with what each sees.
        assert_eq!(
            lib.detected,
            lib.agents.iter().filter(|a| a.detected).count()
        );
        assert!(lib.agents[0].detected);
        let claude = lib
            .agents
            .iter()
            .find(|a| a.id == "claude-code")
            .expect("claude row");
        assert!(claude.detected);
        assert_eq!(claude.skills, plural(total, "skill", "skills"));
        assert!(lib.agents.iter().all(|a| a.id != "universal"));
    }

    #[test]
    fn empty_home_is_welcomed() {
        let home = crate::data::testkit::empty_home();
        let lib = scan(&crate::data::testkit::env(&home));
        assert!(lib.rows.is_empty());
        assert_eq!(lib.overview.skills, "0");
        assert!(lib.overview.welcome.is_some());
        assert!(lib.overview.per_source.is_empty());
        assert!(lib.installed.is_empty());
        assert_eq!(lib.listing.badge(), 0);
    }

    #[test]
    fn view_adds_update_badges_to_the_scan() {
        use crate::data::health::UpdateInfo;
        use crate::data::testkit::{self, MANAGED, SOURCE};
        use skills_core::manage::UpdateState;
        let home = testkit::home();
        let state = testkit::scanned(&home);
        let info = |state| UpdateInfo {
            state,
            diff: Default::default(),
            remote: Default::default(),
            source: SOURCE.to_owned(),
            local: String::new(),
        };

        let before = library_view(&state.lock());
        assert!(before.skills.iter().all(|s| s.update.is_empty()));
        assert!(before.update_all.is_empty());

        {
            let mut st = state.lock();
            let results = &mut st.updates.results;
            results.insert(MANAGED[0].to_owned(), info(UpdateState::UpdateAvailable));
            results.insert(MANAGED[1].to_owned(), info(UpdateState::UpToDate));
        }
        let view = library_view(&state.lock());
        let changed: Vec<&str> = view
            .skills
            .iter()
            .filter(|s| Filter::Changed.test(s))
            .map(|s| s.key.as_str())
            .collect();
        assert_eq!(changed, [MANAGED[0]]);
        assert!(view.update_all.contains('1'), "{}", view.update_all);
        assert_eq!(view.skills.len(), before.skills.len());
        assert_eq!(view.detected_agents, state.lock().library.detected);
    }
}
