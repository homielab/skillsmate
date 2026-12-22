//! The Health page: local findings, online update checks, and one-click fixes.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use skills_core::directory::{to_skill_slug, DirectoryClient};
use skills_core::files::{content_hash, diff, read_skill_files, FileDiff, FileMap};
use skills_core::health::{round_k, Finding, Fix, HealthReport, Severity};
use skills_core::manage::{compare, load_baselines, UpdateState};
use skills_core::stats::format_bytes;
use skills_core::Env;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::data::library::{display_name, library_view, LibraryState, LibraryView};
use crate::data::state::{blocking, plural, AppState, State};

const CONCURRENCY: usize = 4;
pub const MAX_DIFF_LINES: usize = 400;

/// The latest update check for one skill.
pub struct UpdateInfo {
    pub state: UpdateState,
    pub diff: FileDiff,
    /// The published files, kept so "Update" doesn't download again.
    pub remote: FileMap,
    pub source: String,
    /// Content hash of the installed copy the check compared; a copy that
    /// reads differently now was never checked.
    pub local: String,
}

/// The content hash of the skill folder `dir` as it is now.
pub(crate) fn local_hash(dir: &Path) -> String {
    content_hash(&read_skill_files(dir).unwrap_or_default())
}

impl UpdateInfo {
    /// Short label for the Installed list, "" when up to date.
    pub fn badge(&self) -> &'static str {
        match self.state {
            UpdateState::UpToDate => "",
            s => crate::i18n::tr(s.label()),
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
    /// The skills the last check of the whole library covered and that are
    /// still installed; empty until one ran.
    pub checked: HashSet<String>,
    /// Skills skills.sh has no published copy of.
    pub unavailable: HashSet<String>,
    /// Skills that couldn't be fetched, offline for example.
    pub failed: HashSet<String>,
    /// A skill was put back or edited since the check, so what it found no
    /// longer covers every skill.
    pub stale: bool,
}

impl UpdatesState {
    /// `skill` (or, after undoing a batch, some skills) changed to a version
    /// the last check didn't see.
    pub fn changed_since(&mut self, skill: &str) {
        self.forget(skill);
        self.stale = !self.checked.is_empty();
    }

    /// `skill` was updated or removed: what the check said about it is over.
    pub fn forget(&mut self, skill: &str) {
        self.results.remove(skill);
        self.unavailable.remove(skill);
        self.failed.remove(skill);
    }

    /// After a rescan: keeps what is about a skill still installed and, where
    /// `hashes` has its content hash as it is now, unchanged since the check.
    pub fn keep_current(&mut self, installed: &HashSet<&str>, hashes: &HashMap<String, String>) {
        let mut changed = false;
        self.results.retain(|name, u| {
            let same = hashes.get(name).is_none_or(|now| *now == u.local);
            changed |= !same && installed.contains(name.as_str());
            same && installed.contains(name.as_str())
        });
        self.unavailable.retain(|n| installed.contains(n.as_str()));
        self.failed.retain(|n| installed.contains(n.as_str()));
        // A removed skill isn't one of "your skills" in the lines anymore.
        self.checked.retain(|n| installed.contains(n.as_str()));
        self.stale |= changed;
        self.stale &= !self.checked.is_empty();
    }

    /// Updates that lose nothing.
    pub fn available(&self) -> usize {
        self.results
            .values()
            .filter(|u| u.state == UpdateState::UpdateAvailable)
            .count()
    }
}

/// The line under Updates when there is no update to list.
fn nothing_listed(u: &UpdatesState) -> String {
    if u.checked.is_empty() {
        t!("Compares your installed skills with the versions published on skills.sh, file by file. Sends the names of your skills.sh skills to skills.sh.").to_owned()
    } else if !u.failed.is_empty() {
        t!(
            "{} couldn't be checked. Check your connection and try again.",
            plural(u.failed.len(), "skill", "skills")
        )
    } else if u.stale {
        t!("Your skills changed since this check. Check again to compare them.").to_owned()
    } else if u.unavailable.len() >= u.checked.len() {
        t!("skills.sh has no published copy of your skills to compare with.").to_owned()
    } else if !u.unavailable.is_empty() {
        t!("Every other skill matches its published version.").to_owned()
    } else {
        t!("Every skill from skills.sh matches its published version.").to_owned()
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
            title: crate::i18n::tr(&f.title).to_owned(),
            detail: crate::i18n::tr(&f.detail).to_owned(),
            skill,
            key: f.skill.clone().unwrap_or_default(),
            kind: match f.severity {
                Severity::Problem => 2,
                Severity::Warning => 1,
                Severity::Tip => 4,
            },
            fix_label: match f.fix {
                Some(Fix::RemoveBrokenLink) => t!("Remove link"),
                Some(Fix::RelinkCopy) => t!("Use main copy"),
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
        tokens: t!(
            "~{} tokens at every session start · ~{} when used",
            round_k(profile.startup_tokens),
            round_k(profile.body_tokens)
        ),
        usage: if row.usage.is_empty() {
            t!("No use recorded").to_owned()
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
    let available = updates.available();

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
        t!("Everything looks good").to_owned()
    } else {
        parts.join(" · ")
    };

    let (startup, startup_note) = startup_tile(h);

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
            label: crate::i18n::tr(u.state.label()).to_owned(),
            kind: u.kind(),
            summary: u.diff.summary(),
        })
        .collect();

    // Empty until a check has run, so the "Check for updates" prompt stays.
    let updates_status = if updates.checked.is_empty() {
        String::new()
    } else {
        let mut parts: Vec<String> = Vec::new();
        let current = count(UpdateState::UpToDate);
        if current > 0 {
            parts.push(t!("{} up to date", current));
        }
        if available > 0 {
            parts.push(plural(available, "update", "updates"));
        }
        let edited = count(UpdateState::EditedLocally) + count(UpdateState::Diverged);
        if edited > 0 {
            parts.push(t!("{} edited locally", edited));
        }
        let differs = count(UpdateState::Differs);
        if differs > 0 {
            parts.push(t!("{} differ from skills.sh", differs));
        }
        if !updates.unavailable.is_empty() {
            parts.push(t!("{} not on skills.sh", updates.unavailable.len()));
        }
        if !updates.failed.is_empty() {
            parts.push(t!("{} not checked", updates.failed.len()));
        }
        if updates.stale {
            parts.push(t!("changed since the check").to_owned());
        }
        if parts.is_empty() {
            // Everything that differed has been updated since the check.
            parts.push(t!("All up to date").to_owned());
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

/// The skills a check asks skills.sh about, one request each: every
/// skills.sh skill, or with `only` that skill alone.
fn targets(st: &State, only: Option<&str>) -> Vec<Target> {
    let lib = &st.library;
    lib.skills
        .iter()
        .zip(&lib.facts)
        .filter(|(s, _)| only.is_none_or(|key| s.meta.name == key))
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
}

/// Compares every skills.sh skill with its published version. Sends the names
/// of those skills to skills.sh, so it only runs when the user asks.
pub async fn check_updates(state: &AppState) -> Result<UpdatesChecked, String> {
    let client = state.directory()?;
    let env = state.env()?;
    let targets = targets(&state.lock(), None);
    if targets.is_empty() {
        return Ok(UpdatesChecked {
            library: library_view(&state.lock()),
            note: Some(t!("No skills from skills.sh to check.").into()),
        });
    }
    let results = check_all(client, env, targets).await;
    finish(state, results, true).await?;
    Ok(UpdatesChecked {
        library: library_view(&state.lock()),
        note: None,
    })
}

/// Compares one skill with its published version, for "Update" on a skill no
/// check covered. Sends that skill's name and source to skills.sh, nothing
/// about the others.
pub async fn check_skill(state: &AppState, key: &str) -> Result<(), String> {
    let client = state.directory()?;
    let env = state.env()?;
    check_skill_with(state, key, |targets| check_all(client, env, targets)).await
}

/// `check_skill`, with `ask` standing for the requests to skills.sh: it gets
/// everything that is sent.
async fn check_skill_with<F, Fut>(state: &AppState, key: &str, ask: F) -> Result<(), String>
where
    F: FnOnce(Vec<Target>) -> Fut,
    Fut: Future<Output = Vec<Done>>,
{
    let targets = targets(&state.lock(), Some(key));
    if targets.is_empty() {
        return Err(t!(
            "{} didn't come from skills.sh, so there is no published version to update to.",
            key
        ));
    }
    let results = ask(targets).await;
    finish(state, results, false).await?;
    let st = state.lock();
    if st.updates.results.contains_key(key) {
        Ok(())
    } else if st.updates.unavailable.contains(key) {
        Err(t!("skills.sh has no published copy of {}.", key))
    } else if st.updates.failed.contains(key) {
        Err(t!(
            "Couldn't check {}. Check your connection and try again.",
            key
        ))
    } else {
        Err(t!("{} changed while it was checked. Try again.", key))
    }
}

/// Takes in a check's results. The check ran without the lock, so a result
/// about a skill that was removed or changed meanwhile is dropped: it
/// describes a copy that is gone. `whole` = every skill was checked, so
/// these results replace all earlier ones; a skills.sh skill they don't
/// cover (changed or added meanwhile) leaves the check outdated.
async fn finish(state: &AppState, results: Vec<Done>, whole: bool) -> Result<(), String> {
    let results = blocking(move || {
        results
            .into_iter()
            .filter(|r| match &r.checked {
                Checked::Done(info) => r.path.is_dir() && local_hash(&r.path) == info.local,
                _ => r.path.is_dir(),
            })
            .collect::<Vec<_>>()
    })
    .await?;
    let mut guard = state.lock();
    let st = &mut *guard;
    let u = &mut st.updates;
    if whole {
        *u = UpdatesState::default();
    }
    let mut taken = HashSet::new();
    for r in results {
        let mut installed = st.library.skills.iter();
        if !installed.any(|s| s.meta.name == r.name && s.primary_path() == r.path) {
            continue;
        }
        taken.insert(r.name.clone());
        u.forget(&r.name);
        match r.checked {
            Checked::Done(info) => {
                u.results.insert(r.name, info);
            }
            Checked::Unavailable => {
                u.unavailable.insert(r.name);
            }
            Checked::Failed => {
                u.failed.insert(r.name);
            }
        }
    }
    if whole {
        let missed = targets(st, None).iter().any(|t| !taken.contains(&t.name));
        let u = &mut st.updates;
        u.stale = missed && !taken.is_empty();
        u.checked = taken;
    }
    Ok(())
}

/// What a check found for the skill `name` installed at `path`.
struct Done {
    name: String,
    path: PathBuf,
    checked: Checked,
}

async fn check_all(client: DirectoryClient, env: Arc<Env>, targets: Vec<Target>) -> Vec<Done> {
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
                let checked = if failed {
                    Checked::Failed
                } else {
                    Checked::Unavailable
                };
                return Done {
                    name: t.name,
                    path: t.path,
                    checked,
                };
            };
            let path = t.path.clone();
            let local = tokio::task::spawn_blocking(move || read_skill_files(&path))
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_default();
            let state = compare(&local, &remote, baselines.get(&t.name).map(String::as_str));
            let diff = diff(&local, &remote, MAX_DIFF_LINES);
            Done {
                checked: Checked::Done(UpdateInfo {
                    state,
                    diff,
                    remote,
                    source: t.source,
                    local: content_hash(&local),
                }),
                name: t.name,
                path: t.path,
            }
        });
    }
    let mut out = Vec::new();
    // A request that broke off has no result: `finish` sees its skill missing.
    while let Some(r) = set.join_next().await {
        out.extend(r);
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

/// "Loaded at session start", on Health and on the Overview: what the agent
/// that loads the most reads of the global skills, and that agent with its
/// number of skills.
pub fn startup_tile(h: &HealthReport) -> (String, String) {
    match h.startup_by_agent.first() {
        Some((agent, tokens, n)) => (
            t!("~{} tokens", round_k(*tokens)),
            format!("{}, {}", display_name(agent), plural(*n, "skill", "skills")),
        ),
        None => ("0".into(), t!("No agent sees any skills").into()),
    }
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
            local: String::new(),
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
        let names =
            |n: usize| -> HashSet<String> { (0..n).map(|i| format!("skill-{i}")).collect() };
        let checked = |unavailable, failed, stale| UpdatesState {
            checked: names(2),
            unavailable: names(unavailable),
            failed: names(failed),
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
            st.updates.checked = [MANAGED[0], MANAGED[1], "current"]
                .map(str::to_owned)
                .into();
            st.updates.unavailable.insert("elsewhere".to_owned());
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
            st.updates.unavailable.clear();
            st.updates
                .results
                .retain(|_, u| u.state == UpdateState::UpToDate);
        }
        let view = health_view(&state.lock());
        assert!(view.updates.is_empty() && !view.updates_status.is_empty());
        assert_eq!(view.badge, before);
    }

    /// What a check that read the installed copy of `key` just now reports.
    fn checked_now(state: &AppState, key: &str, update: UpdateState) -> Done {
        let st = state.lock();
        let skill = st.library.skills.iter().find(|s| s.meta.name == key);
        let path = skill.expect("installed").primary_path().to_path_buf();
        Done {
            name: key.to_owned(),
            checked: Checked::Done(UpdateInfo {
                local: local_hash(&path),
                ..info(update)
            }),
            path,
        }
    }

    #[test]
    fn update_on_one_skill_asks_skills_sh_about_that_skill_only() {
        let home = testkit::home();
        let state = testkit::scanned(&home);
        let st = state.lock();
        let all = targets(&st, None);
        assert_eq!(all.len(), MANAGED.len());
        let one = targets(&st, Some(MANAGED[0]));
        let [only] = one.as_slice() else {
            panic!("one request, got {}", one.len());
        };
        assert_eq!(
            (only.name.as_str(), only.source.as_str()),
            (MANAGED[0], SOURCE)
        );
        assert!(only.slugs.iter().all(|slug| slug == MANAGED[0]));
        // A skill that isn't from skills.sh is never asked about.
        assert!(targets(&st, Some(testkit::LOCAL)).is_empty());
    }

    #[test]
    fn update_on_one_skill_sends_that_skill_only() {
        use std::sync::Mutex;
        let home = testkit::home();
        let state = testkit::scanned(&home);
        let sent = Mutex::new(Vec::new());
        let ask = |targets: Vec<Target>| {
            sent.lock().expect("sent").extend(
                targets
                    .iter()
                    .map(|t| (t.name.clone(), t.source.clone(), t.slugs.clone())),
            );
            let done = targets
                .into_iter()
                .map(|t| Done {
                    name: t.name,
                    path: t.path,
                    checked: Checked::Unavailable,
                })
                .collect();
            async move { done }
        };
        let result = testkit::run(check_skill_with(&state, MANAGED[0], ask));
        assert!(result.is_err(), "no published copy");
        let sent = sent.into_inner().expect("sent");
        let [(name, source, slugs)] = sent.as_slice() else {
            panic!("one request, got {}", sent.len());
        };
        assert_eq!((name.as_str(), source.as_str()), (MANAGED[0], SOURCE));
        assert!(slugs.iter().all(|slug| slug == MANAGED[0]));
        // It says nothing about the whole library.
        let st = state.lock();
        assert!(st.updates.checked.is_empty());
        assert!(st.updates.unavailable.contains(MANAGED[0]));
    }

    #[test]
    fn removing_a_checked_skill_keeps_the_lines_true() {
        use crate::data::library::refresh;
        let home = testkit::home();
        let state = testkit::scanned(&home);
        let results: Vec<Done> = MANAGED
            .iter()
            .enumerate()
            .map(|(i, key)| {
                let done = checked_now(&state, key, UpdateState::UpToDate);
                if i == 0 {
                    done
                } else {
                    Done {
                        checked: Checked::Unavailable,
                        ..done
                    }
                }
            })
            .collect();
        let matching = results[0].path.clone();
        testkit::run(finish(&state, results, true)).expect("finish");
        let st = state.lock();
        assert_eq!(st.updates.checked.len(), MANAGED.len());
        assert!(!st.updates.stale);
        let other_matches = health_view(&st).updates_note;
        drop(st);

        // The one skill that matched is removed: no "other" skill matches.
        std::fs::remove_dir_all(&matching).expect("remove");
        testkit::run(refresh(&state)).expect("refresh");
        let st = state.lock();
        assert_eq!(st.updates.checked.len(), MANAGED.len() - 1);
        assert_eq!(st.updates.unavailable.len(), st.updates.checked.len());
        assert_ne!(health_view(&st).updates_note, other_matches);
    }

    #[test]
    fn a_result_about_a_skill_that_changed_meanwhile_is_dropped() {
        use crate::data::actions::update_all_keys;
        let available = UpdateState::UpdateAvailable;

        // Updated (its files changed) while the check ran.
        let home = testkit::home();
        let state = testkit::scanned(&home);
        let results = vec![
            checked_now(&state, MANAGED[0], available),
            checked_now(&state, MANAGED[1], available),
        ];
        let dir = results[0].path.clone();
        testkit::write(
            &dir.join("SKILL.md"),
            &testkit::skill_md(MANAGED[0], "New."),
        );
        testkit::run(finish(&state, results, true)).expect("finish");
        assert_eq!(update_all_keys(&state.lock()), [MANAGED[1]]);
        // The edited one wasn't compared: nothing says every skill matches.
        let st = state.lock();
        assert_eq!(st.updates.checked.len(), 1);
        assert!(st.updates.stale);
        let view = health_view(&st);
        assert!(
            view.updates_status.contains("changed"),
            "{}",
            view.updates_status
        );
        drop(st);

        // Removed while the check ran, with and without a result.
        let home = testkit::home();
        let state = testkit::scanned(&home);
        let mut results = vec![
            checked_now(&state, MANAGED[0], available),
            checked_now(&state, MANAGED[1], available),
        ];
        results[1].checked = Checked::Failed;
        for r in &results {
            std::fs::remove_dir_all(&r.path).expect("remove");
        }
        testkit::run(finish(&state, results, true)).expect("finish");
        let st = state.lock();
        assert!(update_all_keys(&st).is_empty());
        assert!(st.updates.results.is_empty() && st.updates.failed.is_empty());
        assert!(health_view(&st).updates.is_empty());
    }

    #[test]
    fn a_rescan_keeps_only_what_the_check_still_knows() {
        use crate::data::library::refresh;
        let home = testkit::home();
        let state = testkit::scanned(&home);
        let results = vec![
            checked_now(&state, MANAGED[0], UpdateState::UpToDate),
            checked_now(&state, MANAGED[1], UpdateState::UpdateAvailable),
        ];
        let (current, failed) = (results[0].path.clone(), results[1].path.clone());
        testkit::run(finish(&state, results, true)).expect("finish");

        // Nothing changed: the results, and the Overview's line, stay.
        let before = library_view(&state.lock());
        let after = testkit::run(refresh(&state)).expect("refresh");
        let lines = |v: &LibraryView| -> Vec<String> {
            v.overview
                .attention
                .iter()
                .map(|a| a.text.clone())
                .collect()
        };
        assert_eq!(lines(&after), lines(&before));
        assert_eq!(after.health.updates.len(), 1);
        state.lock().updates = UpdatesState::default();
        let without = library_view(&state.lock());
        assert_eq!(lines(&without).len() + 1, lines(&before).len());

        // A skill that couldn't be checked is removed: no longer counted.
        let results = vec![
            checked_now(&state, MANAGED[0], UpdateState::UpToDate),
            Done {
                checked: Checked::Failed,
                ..checked_now(&state, MANAGED[1], UpdateState::UpToDate)
            },
        ];
        testkit::run(finish(&state, results, true)).expect("finish");
        assert_eq!(state.lock().updates.failed.len(), 1);
        let said = health_view(&state.lock()).updates_status;
        std::fs::remove_dir_all(&failed).expect("remove");
        testkit::run(refresh(&state)).expect("refresh");
        assert!(state.lock().updates.failed.is_empty());
        assert_ne!(health_view(&state.lock()).updates_status, said);

        // The up-to-date skill is edited outside the app: not checked anymore.
        assert!(state.lock().updates.results.contains_key(MANAGED[0]));
        assert!(!state.lock().updates.stale);
        let edited = testkit::skill_md(MANAGED[0], "Edited by hand.");
        testkit::write(&current.join("SKILL.md"), &edited);
        testkit::run(refresh(&state)).expect("refresh");
        let st = state.lock();
        assert!(st.updates.results.is_empty() && st.updates.stale);
    }
}
