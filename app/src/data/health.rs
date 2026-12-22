//! The Health page: local findings, online update checks, and one-click fixes.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use skills_core::directory::{to_skill_slug, DirectoryClient};
use skills_core::files::{diff, read_skill_files, FileDiff, FileMap};
use skills_core::health::{round_k, Finding, Fix, Severity};
use skills_core::manage::{compare, load_baselines, UpdateState};
use skills_core::stats::format_bytes;
use skills_core::Env;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::data::library::{display_name, library_view, Attention, LibraryState, LibraryView};
use crate::data::state::{plural, AppState, State};

const CONCURRENCY: usize = 4;
pub const MAX_DIFF_LINES: usize = 400;

/// The latest update check for one skill.
pub struct UpdateInfo {
    pub state: UpdateState,
    pub diff: FileDiff,
    /// The published files, kept so "Update" doesn't download again.
    pub remote: FileMap,
    pub source: String,
}

impl UpdateInfo {
    /// Short label for the Installed list, "" when up to date.
    pub fn badge(&self) -> &'static str {
        match self.state {
            UpdateState::UpToDate => "",
            s => s.label(),
        }
    }

    /// Status mark kind.
    pub fn kind(&self) -> u8 {
        match self.state {
            UpdateState::UpToDate => 0,
            UpdateState::UpdateAvailable => 1,
            _ => 4,
        }
    }
}

#[derive(Default)]
pub struct UpdatesState {
    pub results: HashMap<String, UpdateInfo>,
    pub checked: usize,
    /// Skills skills.sh has no published copy of.
    pub unavailable: usize,
    /// Skills that couldn't be fetched, offline for example.
    pub failed: usize,
    /// A skill was put back or edited since the check, so what it found no
    /// longer covers every skill.
    pub stale: bool,
}

impl UpdatesState {
    /// `skill` (or, after undoing a batch, some skills) changed to a version
    /// the last check didn't see.
    pub fn changed_since(&mut self, skill: &str) {
        self.results.remove(skill);
        self.stale = self.checked > 0;
    }
}

/// The line under Updates when there is no update to list.
fn nothing_listed(u: &UpdatesState) -> String {
    if u.checked == 0 {
        "Compares your installed skills with the versions published on skills.sh, file by file. Sends the names of your skills.sh skills to skills.sh.".to_owned()
    } else if u.failed > 0 {
        format!(
            "{} couldn't be checked. Check your connection and try again.",
            plural(u.failed, "skill", "skills")
        )
    } else if u.stale {
        "Your skills changed since this check. Check again to compare them.".to_owned()
    } else if u.unavailable >= u.checked {
        "skills.sh has no published copy of your skills to compare with.".to_owned()
    } else if u.unavailable > 0 {
        "Every other skill matches its published version.".to_owned()
    } else {
        "Every skill from skills.sh matches its published version.".to_owned()
    }
}

struct Target {
    pub name: String,
    pub source: String,
    pub slugs: Vec<String>,
    pub path: PathBuf,
}

enum Checked {
    Done(UpdateInfo),
    Unavailable,
    /// The request failed.
    Failed,
}

#[derive(Debug, Clone)]
pub struct FindingRow {
    pub title: String,
    pub detail: String,
    /// Display name of the skill it's about, "" for general findings.
    pub skill: String,
    /// Frontmatter name, used to open the skill.
    pub key: String,
    /// Status mark kind: 2 problem, 1 warning, 4 tip.
    pub kind: u8,
    /// Button label for a one-click fix, "" when there's none.
    pub fix_label: String,
    /// Position in the last scan's findings; identifies the finding to fix.
    pub index: usize,
    /// For an overlap, the other skill's frontmatter name, "" otherwise.
    pub other: String,
    /// For an overlap, both skills side by side.
    pub compare: Option<Arc<[CompareSide; 2]>>,
}

/// One of two overlapping skills, as the comparison shows it.
#[derive(Debug, Clone)]
pub struct CompareSide {
    pub key: String,
    pub name: String,
    pub description: String,
    /// Where it comes from: `owner/repo` or "Local".
    pub source: String,
    /// "12 KB · 3 files".
    pub size: String,
    /// "~120 tokens at every session start · ~2.1k when used".
    pub tokens: String,
    /// "Used 14 times, last 2 days ago", or that none was recorded.
    pub usage: String,
    pub agents: String,
    /// Claude Code loads it, so its listing can be changed.
    pub claude: bool,
}

impl FindingRow {
    pub fn new(index: usize, f: &Finding, skill: String) -> Self {
        Self {
            title: f.title.clone(),
            detail: f.detail.clone(),
            skill,
            key: f.skill.clone().unwrap_or_default(),
            kind: match f.severity {
                Severity::Problem => 2,
                Severity::Warning => 1,
                Severity::Tip => 4,
            },
            fix_label: match f.fix {
                Some(Fix::RemoveBrokenLink) => "Remove link",
                Some(Fix::RelinkCopy) => "Use main copy",
                None => "",
            }
            .to_owned(),
            index,
            other: f.other.clone().unwrap_or_default(),
            compare: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct UpdateRow {
    pub name: String,
    pub key: String,
    pub source: String,
    pub label: String,
    pub kind: u8,
    pub summary: String,
}

#[derive(Clone, Default)]
pub struct HealthView {
    pub summary: String,
    pub problems: usize,
    pub warnings: usize,
    pub tips: usize,
    pub startup: String,
    pub startup_note: String,
    pub findings: Vec<FindingRow>,
    pub broken_links: usize,
    /// Number shown beside Health in the sidebar.
    pub badge: usize,
    pub updates: Vec<UpdateRow>,
    pub updates_status: String,
    /// The line shown when there is no update to list.
    pub updates_note: String,
}

/// One side of an overlap comparison, from the last scan.
pub(crate) fn compare_side(lib: &LibraryState, key: &str) -> Option<CompareSide> {
    let i = lib.skills.iter().position(|s| s.meta.name == key)?;
    let skill = &lib.skills[i];
    let row = lib.rows.get(i)?;
    let facts = lib.facts.get(i)?;
    let profile = lib.health.profiles.get(i)?;
    Some(CompareSide {
        key: key.to_owned(),
        name: row.name.clone(),
        description: row.description.clone(),
        source: row.source.clone(),
        size: format!(
            "{} · {}",
            format_bytes(facts.size_bytes),
            plural(profile.files, "file", "files")
        ),
        tokens: format!(
            "~{} tokens at every session start · ~{} when used",
            round_k(profile.startup_tokens),
            round_k(profile.body_tokens)
        ),
        usage: if row.usage.is_empty() {
            "No use recorded".to_owned()
        } else {
            row.usage.clone()
        },
        agents: row.agents.clone(),
        claude: skill.installs.iter().any(|i| i.agent == "claude-code"),
    })
}

/// Builds the Health page and its nav badge from the latest scan and update
/// check.
pub fn health_view(st: &State) -> HealthView {
    let lib = &st.library;
    let h = &lib.health;
    let name_of = |key: &str| {
        lib.skills
            .iter()
            .find(|s| s.meta.name == key)
            .map_or_else(|| key.to_owned(), |s| s.meta.display_name())
    };

    let findings: Vec<FindingRow> = h
        .findings
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let mut row =
                FindingRow::new(i, f, f.skill.as_deref().map(name_of).unwrap_or_default());
            if let (Some(a), Some(b)) = (&f.skill, &f.other) {
                if let (Some(a), Some(b)) = (compare_side(lib, a), compare_side(lib, b)) {
                    row.compare = Some(Arc::new([a, b]));
                }
            }
            row
        })
        .collect();

    let (problems, warnings, tips) = (
        h.count(Severity::Problem),
        h.count(Severity::Warning),
        h.count(Severity::Tip),
    );
    let updates = &st.updates;
    let count = |state: UpdateState| {
        updates
            .results
            .values()
            .filter(|u| u.state == state)
            .count()
    };
    let available = count(UpdateState::UpdateAvailable);

    let mut parts = Vec::new();
    if problems > 0 {
        parts.push(plural(problems, "problem", "problems"));
    }
    if warnings > 0 {
        parts.push(plural(warnings, "warning", "warnings"));
    }
    if available > 0 {
        parts.push(plural(available, "update", "updates"));
    }
    if tips > 0 {
        parts.push(plural(tips, "tip", "tips"));
    }
    let summary = if parts.is_empty() {
        "Everything looks good".to_owned()
    } else {
        parts.join(" · ")
    };

    let (startup, startup_note) = match h.startup_by_agent.first() {
        Some((agent, tokens, n)) => (
            format!("~{} tokens", round_k(*tokens)),
            format!("{}, {}", display_name(agent), plural(*n, "skill", "skills")),
        ),
        None => ("0".into(), "No agent sees any skills".into()),
    };

    // Updates: anything not up to date, update-available first.
    let mut list: Vec<(&String, &UpdateInfo)> = updates
        .results
        .iter()
        .filter(|(_, u)| u.state != UpdateState::UpToDate)
        .collect();
    list.sort_by(|a, b| {
        (a.1.state != UpdateState::UpdateAvailable)
            .cmp(&(b.1.state != UpdateState::UpdateAvailable))
            .then_with(|| a.0.cmp(b.0))
    });
    let update_rows = list
        .into_iter()
        .map(|(key, u)| UpdateRow {
            name: name_of(key),
            key: key.clone(),
            source: u.source.clone(),
            label: u.state.label().to_owned(),
            kind: u.kind(),
            summary: u.diff.summary(),
        })
        .collect();

    // Empty until a check has run, so the "Check for updates" prompt stays.
    let updates_status = if updates.checked == 0 {
        String::new()
    } else {
        let mut parts: Vec<String> = Vec::new();
        let current = count(UpdateState::UpToDate);
        if current > 0 {
            parts.push(format!("{current} up to date"));
        }
        if available > 0 {
            parts.push(plural(available, "update", "updates"));
        }
        let edited = count(UpdateState::EditedLocally) + count(UpdateState::Diverged);
        if edited > 0 {
            parts.push(format!("{edited} edited locally"));
        }
        let differs = count(UpdateState::Differs);
        if differs > 0 {
            parts.push(format!("{differs} differ from skills.sh"));
        }
        if updates.unavailable > 0 {
            parts.push(format!("{} not on skills.sh", updates.unavailable));
        }
        if updates.failed > 0 {
            parts.push(format!("{} not checked", updates.failed));
        }
        if updates.stale {
            parts.push("changed since the check".to_owned());
        }
        if parts.is_empty() {
            // Everything that differed has been updated since the check.
            parts.push("All up to date".to_owned());
        }
        parts.join(" · ")
    };

    HealthView {
        summary,
        problems,
        warnings,
        tips,
        startup,
        startup_note,
        broken_links: broken_links(&h.findings).len(),
        findings,
        badge: problems + warnings + available,
        updates: update_rows,
        updates_status,
        updates_note: nothing_listed(updates),
    }
}

pub struct UpdatesChecked {
    pub library: LibraryView,
    /// Something to tell the user instead of results, e.g. nothing to check.
    pub note: Option<String>,
}

/// Compares every skills.sh skill with its published version. Sends the names
/// of those skills to skills.sh, so it only runs when the user asks.
pub async fn check_updates(state: &AppState) -> Result<UpdatesChecked, String> {
    let client = state.directory()?;
    let env = state.env()?;
    let targets: Vec<Target> = {
        let st = state.lock();
        let lib = &st.library;
        lib.skills
            .iter()
            .zip(&lib.facts)
            .filter_map(|(s, f)| {
                let source = f.source.clone()?;
                // Only GitHub owner/repo sources have downloadable snapshots.
                if source.matches('/').count() != 1 {
                    return None;
                }
                let mut slugs = vec![s.dir_name.clone()];
                let alt = to_skill_slug(&s.meta.name);
                if !slugs.contains(&alt) {
                    slugs.push(alt);
                }
                Some(Target {
                    name: s.meta.name.clone(),
                    source,
                    slugs,
                    path: s.primary_path().to_path_buf(),
                })
            })
            .collect()
    };
    if targets.is_empty() {
        return Ok(UpdatesChecked {
            library: library_view(&state.lock()),
            note: Some("No skills from skills.sh to check.".into()),
        });
    }

    let results = check_all(client, env, targets).await;

    let mut guard = state.lock();
    let st = &mut *guard;
    let u = &mut st.updates;
    u.checked = results.len();
    u.unavailable = 0;
    u.failed = 0;
    u.stale = false;
    for (name, r) in results {
        match r {
            Checked::Done(info) => {
                u.results.insert(name, info);
            }
            Checked::Unavailable => {
                u.unavailable += 1;
                u.results.remove(&name);
            }
            Checked::Failed => {
                u.failed += 1;
                u.results.remove(&name);
            }
        }
    }
    let available = u
        .results
        .values()
        .filter(|i| i.state == UpdateState::UpdateAvailable)
        .count();
    // Surface the result on the Overview too.
    let attention = &mut st.library.overview.attention;
    attention
        .retain(|a| !a.text.contains("update available") && !a.text.contains("updates available"));
    if available > 0 {
        attention.insert(
            0,
            Attention {
                text: format!(
                    "{} available. See Health.",
                    plural(available, "update", "updates")
                ),
                kind: 1,
            },
        );
    }
    Ok(UpdatesChecked {
        library: library_view(st),
        note: None,
    })
}

async fn check_all(
    client: DirectoryClient,
    env: Arc<Env>,
    targets: Vec<Target>,
) -> Vec<(String, Checked)> {
    let baselines = Arc::new(
        tokio::task::spawn_blocking(move || load_baselines(&env))
            .await
            .unwrap_or_default(),
    );
    let permits = Arc::new(Semaphore::new(CONCURRENCY));
    let mut set = JoinSet::new();
    for t in targets {
        let client = client.clone();
        let permits = Arc::clone(&permits);
        let baselines = Arc::clone(&baselines);
        set.spawn(async move {
            let _permit = permits.acquire().await;
            let mut remote = None;
            let mut failed = false;
            for slug in &t.slugs {
                match client.download(&t.source, slug).await {
                    Ok(Some(files)) => {
                        remote = Some(files);
                        break;
                    }
                    Ok(None) => {}
                    Err(_) => failed = true,
                }
            }
            let Some(remote) = remote else {
                let why = if failed {
                    Checked::Failed
                } else {
                    Checked::Unavailable
                };
                return (t.name, why);
            };
            let path = t.path.clone();
            let local = tokio::task::spawn_blocking(move || read_skill_files(&path))
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_default();
            let state = compare(&local, &remote, baselines.get(&t.name).map(String::as_str));
            let diff = diff(&local, &remote, MAX_DIFF_LINES);
            (
                t.name,
                Checked::Done(UpdateInfo {
                    state,
                    diff,
                    remote,
                    source: t.source,
                }),
            )
        });
    }
    let mut out = Vec::new();
    while let Some(Ok(r)) = set.join_next().await {
        out.push(r);
    }
    out
}

/// Paths of the broken links among `findings`, in finding order.
pub fn broken_links(findings: &[Finding]) -> Vec<PathBuf> {
    findings
        .iter()
        .filter(|f| f.fix == Some(Fix::RemoveBrokenLink))
        .filter_map(|f| f.path.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::testkit::{self, MANAGED, SOURCE};

    fn info(state: UpdateState) -> UpdateInfo {
        UpdateInfo {
            state,
            diff: FileDiff::default(),
            remote: FileMap::new(),
            source: SOURCE.to_owned(),
        }
    }

    #[cfg(unix)]
    #[test]
    fn findings_are_counted_and_keep_their_place() {
        use crate::data::testkit::BROKEN;
        let home = testkit::home();
        let state = testkit::scanned(&home);
        let st = state.lock();
        let view = health_view(&st);
        let found = &st.library.health.findings;

        assert_eq!(view.findings.len(), found.len());
        assert_eq!(view.problems + view.warnings + view.tips, found.len());
        assert_eq!(view.badge, view.problems + view.warnings);
        assert!(view.badge > 0 && !view.summary.is_empty());
        for (i, row) in view.findings.iter().enumerate() {
            // `index` is what a fix is asked with.
            assert_eq!(row.index, i);
            assert_eq!(row.fix_label.is_empty(), found[i].fix.is_none());
            assert_eq!(row.key.is_empty(), found[i].skill.is_none());
            assert_eq!(row.compare.is_some(), !row.other.is_empty());
        }

        // The broken link is the one thing with a one-click fix.
        assert_eq!(view.broken_links, 1);
        let fixable: Vec<&FindingRow> = view
            .findings
            .iter()
            .filter(|f| !f.fix_label.is_empty())
            .collect();
        assert_eq!(fixable.len(), 1);
        assert!(fixable[0].detail.contains(BROKEN) || fixable[0].title.contains(BROKEN));
        assert_eq!(
            broken_links(found),
            [testkit::claude_skills(&home).join(BROKEN)]
        );

        assert!(view.startup_note.contains(display_name("claude-code")));
        // No check has run yet.
        assert!(view.updates.is_empty() && view.updates_status.is_empty());
    }

    #[test]
    fn overlapping_skills_come_with_both_sides() {
        let home = testkit::empty_home();
        let skills = testkit::claude_skills(&home);
        let description = "React performance rules for components, hooks, rendering and memoization. Use when optimizing React apps.";
        for name in ["react-perf", "react-speed"] {
            testkit::write_skill(&skills.join(name), name, description);
        }
        let state = testkit::scanned(&home);
        let view = health_view(&state.lock());
        let overlap = view
            .findings
            .iter()
            .find(|f| !f.other.is_empty())
            .expect("an overlap");
        let sides = overlap.compare.as_ref().expect("both sides");
        let mut keys = [sides[0].key.as_str(), sides[1].key.as_str()];
        keys.sort_unstable();
        assert_eq!(keys, ["react-perf", "react-speed"]);
        for side in sides.iter() {
            assert!(side.claude && side.description == description);
            assert!(!side.size.is_empty() && !side.tokens.is_empty() && !side.usage.is_empty());
        }
    }

    #[test]
    fn up_to_date_is_only_said_when_every_skill_was_compared() {
        let note = |u: UpdatesState| {
            let home = testkit::home();
            let state = testkit::scanned(&home);
            state.lock().updates = u;
            let v = health_view(&state.lock());
            (v.updates_status, v.updates_note)
        };
        let checked = |unavailable, failed, stale| UpdatesState {
            checked: 2,
            unavailable,
            failed,
            stale,
            ..Default::default()
        };
        let (status, fine) = note(checked(0, 0, false));
        assert!(status.starts_with("All"), "{status}");
        for u in [
            checked(0, 2, false),
            checked(2, 0, false),
            checked(1, 1, false),
            checked(0, 0, true),
        ] {
            let (status, text) = note(u);
            assert!(!status.starts_with("All"), "{status}");
            assert_ne!(text, fine);
        }

        // Undoing an update brings back a version nobody compared.
        let mut u = checked(0, 0, false);
        u.changed_since("2 skills");
        assert!(u.stale);
        // Before any check there is nothing to doubt.
        let mut u = UpdatesState::default();
        u.changed_since("pdf");
        assert!(!u.stale);
    }

    #[test]
    fn update_check_results_are_listed_and_counted() {
        let home = testkit::home();
        let state = testkit::scanned(&home);
        let before = health_view(&state.lock()).badge;
        {
            let mut st = state.lock();
            st.updates.checked = 3;
            st.updates.unavailable = 1;
            let results = &mut st.updates.results;
            results.insert(MANAGED[1].to_owned(), info(UpdateState::UpdateAvailable));
            results.insert(MANAGED[0].to_owned(), info(UpdateState::EditedLocally));
            results.insert("current".to_owned(), info(UpdateState::UpToDate));
        }
        let view = health_view(&state.lock());

        // What can be updated comes first; what is current isn't listed.
        let keys: Vec<&str> = view.updates.iter().map(|u| u.key.as_str()).collect();
        assert_eq!(keys, [MANAGED[1], MANAGED[0]]);
        assert!(view.updates.iter().all(|u| u.source == SOURCE));
        assert!(view.updates.iter().all(|u| !u.label.is_empty()));
        assert_ne!(view.updates[0].kind, view.updates[1].kind);
        // An available update counts in the badge; a local edit doesn't.
        assert_eq!(view.badge, before + 1);
        assert!(!view.updates_status.is_empty());

        // Everything current: a status line, nothing to list.
        {
            let mut st = state.lock();
            st.updates.unavailable = 0;
            st.updates
                .results
                .retain(|_, u| u.state == UpdateState::UpToDate);
        }
        let view = health_view(&state.lock());
        assert!(view.updates.is_empty() && !view.updates_status.is_empty());
        assert_eq!(view.badge, before);
    }
}
