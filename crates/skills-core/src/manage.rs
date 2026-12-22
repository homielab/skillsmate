//! Changing installed skills: install, update, remove, one-click fixes, and
//! undo.
//!
//! Safety rules:
//! - Nothing is deleted outright. Anything replaced or removed is first moved
//!   into a backup under `<data dir>/backups/<id>/`, described by a
//!   `manifest.json` that [`undo`] uses to put everything back.
//! - Every path touched must sit directly inside a known skills folder (the
//!   canonical `.agents/skills` or an agent's skills folder, globally or in a
//!   project SkillsMate knows).
//! - New files are written to a temporary folder next to the target and moved
//!   into place in one rename, so agents never see a half-written skill.
//! - On failure mid-way, completed steps are rolled back from the backup.
//! - A lockfile (global `.skill-lock.json`, project `skills-lock.json`) is only
//!   written when it is safely writable (see [`LockState::into_writable`]); it
//!   keeps the CLI's format. One that fails to parse is never overwritten.
//!
//! Project installs match the CLI's `skills add` without `-g`: the skill goes
//! to `<project>/.agents/skills/<name>`, agents that read another folder get a
//! relative link to it, and `skills-lock.json` records it.
//!
//! Blocking; run off the UI thread.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Map;

use crate::agents::{canonical_skills_dir, Agent, AgentId};
use crate::env::{join_rel, Env, Scope};
use crate::error::{Error, Result};
use crate::files::{content_hash, lock_hash, validate_snapshot_path, FileMap};
use crate::listing::{overrides_file, settings_below, Override};
use crate::lock::{
    local_lock_path, read_global, read_local, read_local_writable, write_atomic, write_global,
    write_local, GlobalLock, GlobalLockEntry, LocalLockEntry,
};
use crate::projects::{known_projects, read_capped};
use crate::sanitize::sanitize_name;
use crate::scan::{InstalledSkill, LinkKind};
use crate::skill_md;
use crate::stats::now_iso;

/// Backups kept; older ones are pruned after each operation.
const KEEP_BACKUPS: usize = 30;

// ----------------------------------------------------------- update state ---

/// How an installed skill compares with its published version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateState {
    UpToDate,
    /// The published version changed; your copy is untouched since install.
    UpdateAvailable,
    /// You changed your copy; the published version is unchanged.
    EditedLocally,
    /// Both changed since SkillsMate installed it.
    Diverged,
    /// Different, and there's no record of what was installed (installed by
    /// the CLI or by hand), so we can't tell which side changed.
    Differs,
}

impl UpdateState {
    pub fn label(self) -> &'static str {
        match self {
            Self::UpToDate => "Up to date",
            Self::UpdateAvailable => "Update available",
            Self::EditedLocally => "Edited locally",
            Self::Diverged => "Edited locally and updated",
            Self::Differs => "Differs from skills.sh",
        }
    }
}

pub fn compare(local: &FileMap, remote: &FileMap, baseline: Option<&str>) -> UpdateState {
    if local == remote {
        return UpdateState::UpToDate;
    }
    let Some(base) = baseline else {
        return UpdateState::Differs;
    };
    let (l, r) = (content_hash(local), content_hash(remote));
    match (l == base, r == base) {
        (true, false) => UpdateState::UpdateAvailable,
        (false, true) => UpdateState::EditedLocally,
        _ => UpdateState::Diverged,
    }
}

// -------------------------------------------------------------- baselines ---

/// Hash of what SkillsMate last installed for each skill, so later checks can
/// tell your edits apart from upstream updates.
pub fn load_baselines(env: &Env) -> BTreeMap<String, String> {
    std::fs::read_to_string(env.data_dir().join("baselines.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn set_baseline(env: &Env, name: &str, hash: Option<String>) -> Result<()> {
    let mut all = load_baselines(env);
    match hash {
        Some(h) => all.insert(name.to_owned(), h),
        None => all.remove(name),
    };
    let json = serde_json::to_string_pretty(&all).map_err(|e| Error::Json {
        path: env.data_dir().join("baselines.json"),
        source: e,
    })?;
    write_atomic(&env.data_dir().join("baselines.json"), json.as_bytes())
}

// ---------------------------------------------------------------- backups ---

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Item {
    original: PathBuf,
    /// `dir` (moved into the backup) or `symlink` (target recorded).
    kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    target: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stored: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    version: u32,
    id: String,
    action: String,
    skill: String,
    created_at: String,
    items: Vec<Item>,
    /// Paths this operation created; undo removes them.
    created: Vec<PathBuf>,
    /// The lock entry before the operation (`None` = there was none).
    lock_before: Option<serde_json::Value>,
    lock_touched: bool,
    baseline_before: Option<String>,
    /// The project this operation changed; `None` = global skills. Its lock
    /// is the project's `skills-lock.json`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    project: Option<PathBuf>,
    /// The operation created the project's `skills-lock.json`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    lock_created: bool,
    /// A batch: the backups of its operations, stored in `parts/`, in the
    /// order they ran.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    parts: Vec<String>,
}

/// What an operation did, for the UI's confirmation and Undo.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub backup_id: String,
    pub skill: String,
    /// Agents that got a link to the skill.
    pub linked: Vec<AgentId>,
    /// Set when the lockfile couldn't be updated safely.
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BackupInfo {
    pub id: String,
    pub action: String,
    pub skill: String,
    pub created_at: String,
    pub size_bytes: u64,
    /// The project it belongs to; `None` = global skills.
    pub project: Option<PathBuf>,
    /// [`restore`] can put it back on its own.
    pub restorable: bool,
}

struct Backup<'a> {
    env: &'a Env,
    dir: PathBuf,
    m: Manifest,
}

impl<'a> Backup<'a> {
    fn new(env: &'a Env, action: &str, skill: &str) -> Result<Self> {
        Self::new_in(env, None, action, skill)
    }

    fn new_in(env: &'a Env, project: Option<&Path>, action: &str, skill: &str) -> Result<Self> {
        let root = backups_dir(env);
        std::fs::create_dir_all(&root).map_err(|e| Error::io(&root, e))?;
        let stamp: String = now_iso()
            .chars()
            .filter(char::is_ascii_digit)
            .take(14)
            .collect();
        let base = format!("{stamp}-{action}-{}", sanitize_name(skill));
        let mut id = base.clone();
        let mut n = 1;
        while root.join(&id).exists() {
            n += 1;
            id = format!("{base}-{n}");
        }
        let dir = root.join(&id);
        std::fs::create_dir(&dir).map_err(|e| Error::io(&dir, e))?;
        Ok(Self {
            env,
            dir,
            m: Manifest {
                version: 1,
                id,
                action: action.into(),
                skill: skill.into(),
                created_at: now_iso(),
                items: Vec::new(),
                created: Vec::new(),
                lock_before: None,
                lock_touched: false,
                baseline_before: None,
                project: project.map(Path::to_path_buf),
                lock_created: false,
                parts: Vec::new(),
            },
        })
    }

    /// Moves a skill folder or link out of the way, into the backup.
    fn stash(&mut self, path: &Path) -> Result<()> {
        ensure_managed(self.env, self.m.project.as_deref(), path)?;
        let meta = path.symlink_metadata().map_err(|e| Error::io(path, e))?;
        if meta.file_type().is_symlink() {
            let target = std::fs::read_link(path).map_err(|e| Error::io(path, e))?;
            std::fs::remove_file(path).map_err(|e| Error::io(path, e))?;
            self.m.items.push(Item {
                original: path.to_path_buf(),
                kind: "symlink".into(),
                target: Some(target),
                stored: None,
            });
        } else if meta.is_dir() {
            let stored = format!("item-{}", self.m.items.len());
            move_dir(path, &self.dir.join(&stored))?;
            self.m.items.push(Item {
                original: path.to_path_buf(),
                kind: "dir".into(),
                target: None,
                stored: Some(stored),
            });
        } else {
            return Err(Error::Parse(format!(
                "{} is not a skill folder or link",
                path.display()
            )));
        }
        self.save()
    }

    fn created(&mut self, path: &Path) -> Result<()> {
        self.m.created.push(path.to_path_buf());
        self.save()
    }

    fn save(&self) -> Result<()> {
        let json = serde_json::to_string_pretty(&self.m).map_err(|e| Error::Json {
            path: self.dir.join("manifest.json"),
            source: e,
        })?;
        write_atomic(&self.dir.join("manifest.json"), json.as_bytes())
    }

    fn outcome(self, linked: Vec<AgentId>, note: Option<String>) -> Outcome {
        prune_backups(self.env);
        Outcome {
            backup_id: self.m.id,
            skill: self.m.skill,
            linked,
            note,
        }
    }

    /// Best-effort rollback after a failure part-way through.
    fn rollback(self) {
        let id = self.m.id.clone();
        let _ = self.save();
        let _ = undo(self.env, &id);
    }
}

fn backups_dir(env: &Env) -> PathBuf {
    env.data_dir().join("backups")
}

/// Backups, newest first.
pub fn list_backups(env: &Env) -> Vec<BackupInfo> {
    let mut out: Vec<BackupInfo> = std::fs::read_dir(backups_dir(env))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| read_manifest(&e.path()).ok().map(|m| (e.path(), m)))
        .map(|(dir, m)| BackupInfo {
            restorable: restorable(&m),
            id: m.id,
            action: m.action,
            skill: m.skill,
            created_at: m.created_at,
            size_bytes: crate::stats::dir_size(&dir),
            project: m.project,
        })
        .collect();
    out.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| b.id.cmp(&a.id))
    });
    out
}

fn read_manifest(dir: &Path) -> Result<Manifest> {
    let path = dir.join("manifest.json");
    let text = std::fs::read_to_string(&path).map_err(|e| Error::io(&path, e))?;
    serde_json::from_str(&text).map_err(|e| Error::Json { path, source: e })
}

fn prune_backups(env: &Env) {
    for old in list_backups(env).into_iter().skip(KEEP_BACKUPS) {
        let dir = backups_dir(env).join(&old.id);
        if dir.starts_with(backups_dir(env)) {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

// ------------------------------------------------------------- operations ---

/// Installs (or updates) a skill from its published files and links it into
/// each of `agents` that needs a link. Replaced folders and links go to a
/// backup first.
pub fn install(env: &Env, source: &str, files: &FileMap, agents: &[Agent]) -> Result<Outcome> {
    install_in(env, None, source, files, agents)
}

/// Where an installed skill came from, as the lockfile records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    /// `owner/repo`.
    pub source: String,
    /// Branch, tag or commit it was asked for; `None` is the default branch.
    pub git_ref: Option<String>,
    /// Its SKILL.md inside the repo. `None` keeps what the lockfile has.
    pub skill_path: Option<String>,
    /// GitHub tree SHA of its folder, which the CLI's update check compares;
    /// empty when unknown.
    pub folder_hash: String,
}

impl Origin {
    /// A skill from skills.sh, where only the repo is known.
    fn listed(source: &str) -> Self {
        Self {
            source: source.to_owned(),
            git_ref: None,
            skill_path: None,
            folder_hash: String::new(),
        }
    }
}

/// [`install`] for a skill fetched from its GitHub repo, recorded like
/// `skills add owner/repo -g` does: with its path, ref and folder hash.
pub fn install_from(
    env: &Env,
    origin: &Origin,
    files: &FileMap,
    agents: &[Agent],
) -> Result<Outcome> {
    install_origin(env, None, origin, files, agents)
}

/// [`install`] into `project` (a project SkillsMate knows) instead of
/// globally, like the CLI's `skills add` without `-g`. An agent whose folder
/// root (such as `.claude`) isn't in the project gets no link, as with the
/// CLI, unless it creates that folder by default.
pub fn install_in(
    env: &Env,
    project: Option<&Path>,
    source: &str,
    files: &FileMap,
    agents: &[Agent],
) -> Result<Outcome> {
    install_origin(env, project, &Origin::listed(source), files, agents)
}

fn install_origin(
    env: &Env,
    project: Option<&Path>,
    origin: &Origin,
    files: &FileMap,
    agents: &[Agent],
) -> Result<Outcome> {
    if let Some(dir) = project {
        ensure_known_project(env, dir)?;
        // Refuse before touching anything when the lockfile can't be read.
        read_local(dir)?;
    }
    let scope = scope_of(project);
    let skill_md = files
        .get("SKILL.md")
        .ok_or_else(|| Error::Parse("no SKILL.md".into()))?;
    let meta = skill_md::parse(&String::from_utf8_lossy(skill_md))
        .map_err(|e| Error::Parse(format!("SKILL.md: {e}")))?;
    let dir_name = sanitize_name(&meta.name);
    let base = canonical_skills_dir(env, &scope);
    std::fs::create_dir_all(&base).map_err(|e| Error::io(&base, e))?;
    let target = base.join(&dir_name);

    let action = if target.exists() || target.symlink_metadata().is_ok() {
        "update"
    } else {
        "install"
    };
    let mut backup = Backup::new_in(env, project, action, &meta.name)?;
    match install_steps(
        env,
        &mut backup,
        Some(origin),
        files,
        &meta.name,
        &target,
        agents,
    ) {
        Ok((linked, note)) => Ok(backup.outcome(linked, note)),
        Err(e) => {
            backup.rollback();
            Err(e)
        }
    }
}

/// Creates a skill the user wrote: `skill_md` becomes its SKILL.md in the
/// canonical folder of `project` (or the global one), linked into each of
/// `agents` that needs a link. It isn't recorded in a lockfile, like a skill
/// made by hand. Refuses to replace an existing skill; Undo removes it.
pub fn create_in(
    env: &Env,
    project: Option<&Path>,
    skill_md: &str,
    agents: &[Agent],
) -> Result<Outcome> {
    if let Some(dir) = project {
        ensure_known_project(env, dir)?;
    }
    let meta = skill_md::parse(skill_md).map_err(|e| Error::Parse(format!("SKILL.md: {e}")))?;
    if let Some(problem) = crate::health::name_problem(&meta.name) {
        return Err(Error::Parse(format!("the name {problem}")));
    }
    let scope = scope_of(project);
    let base = canonical_skills_dir(env, &scope);
    std::fs::create_dir_all(&base).map_err(|e| Error::io(&base, e))?;
    let target = base.join(sanitize_name(&meta.name));
    if target.symlink_metadata().is_ok() {
        return Err(Error::Parse(format!(
            "a skill named \"{}\" already exists",
            meta.name
        )));
    }
    let mut files = FileMap::new();
    files.insert(skill_md::SKILL_FILE.into(), skill_md.as_bytes().to_vec());
    let mut backup = Backup::new_in(env, project, "create", &meta.name)?;
    match install_steps(env, &mut backup, None, &files, &meta.name, &target, agents) {
        Ok((linked, note)) => Ok(backup.outcome(linked, note)),
        Err(e) => {
            backup.rollback();
            Err(e)
        }
    }
}

/// Installs a skill copied from a folder on this computer as a local skill:
/// global, linked into each of `agents` that needs a link, and not recorded
/// in the lockfile, like a skill made by hand. Refuses to replace an existing
/// skill; Undo removes it.
pub fn install_local(env: &Env, files: &FileMap, agents: &[Agent]) -> Result<Outcome> {
    let skill_md = files
        .get(skill_md::SKILL_FILE)
        .ok_or_else(|| Error::Parse("no SKILL.md".into()))?;
    let meta = skill_md::parse(&String::from_utf8_lossy(skill_md))
        .map_err(|e| Error::Parse(format!("SKILL.md: {e}")))?;
    let base = canonical_skills_dir(env, &Scope::Global);
    std::fs::create_dir_all(&base).map_err(|e| Error::io(&base, e))?;
    let target = base.join(sanitize_name(&meta.name));
    if target.symlink_metadata().is_ok() {
        return Err(Error::Refused(format!(
            "a skill named \"{}\" already exists",
            meta.name
        )));
    }
    let mut backup = Backup::new(env, "install", &meta.name)?;
    match install_steps(env, &mut backup, None, files, &meta.name, &target, agents) {
        Ok((linked, note)) => Ok(backup.outcome(linked, note)),
        Err(e) => {
            backup.rollback();
            Err(e)
        }
    }
}

/// `source` is the skills.sh source to record in the lockfile; `None` for a
/// skill the user created, which isn't recorded.
fn install_steps(
    env: &Env,
    backup: &mut Backup<'_>,
    origin: Option<&Origin>,
    files: &FileMap,
    name: &str,
    target: &Path,
    agents: &[Agent],
) -> Result<(Vec<AgentId>, Option<String>)> {
    let base = target
        .parent()
        .ok_or_else(|| Error::Parse("invalid target".into()))?;
    // 1. Write the new version next to the target.
    let tmp = tempfile::Builder::new()
        .prefix(".skillsmate-")
        .tempdir_in(base)
        .map_err(|e| Error::io(base, e))?;
    for (rel, bytes) in files {
        validate_snapshot_path(rel)?;
        let path = join_rel(tmp.path(), rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
        }
        std::fs::write(&path, bytes).map_err(|e| Error::io(&path, e))?;
    }
    // 2. Move the old version (if any) into the backup, then swap in the new.
    if target.symlink_metadata().is_ok() {
        backup.stash(target)?;
    }
    let tmp_path = tmp.keep();
    std::fs::rename(&tmp_path, target).map_err(|e| Error::io(target, e))?;
    backup.created(target)?;

    // 3. Link into agents that don't read the canonical folder.
    let project = backup.m.project.clone();
    let scope = scope_of(project.as_deref());
    let dir_name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut linked = Vec::new();
    for agent in agents {
        if agent.reads_canonical(&scope) {
            linked.push(agent.id());
            continue;
        }
        let Some(agent_dir) = agent.skills_dir(env, &scope) else {
            continue;
        };
        if agent_dir == base {
            linked.push(agent.id());
            continue;
        }
        if let Some(dir) = &project {
            if !agent.creates_project_dir_by_default() && !project_root_exists(dir, &agent_dir) {
                continue;
            }
        }
        let link = agent_dir.join(&dir_name);
        if is_link_to(&link, target) {
            linked.push(agent.id());
            continue;
        }
        if link.symlink_metadata().is_ok() {
            backup.stash(&link)?;
        }
        std::fs::create_dir_all(&agent_dir).map_err(|e| Error::io(&agent_dir, e))?;
        if project.is_some() {
            link_dir_relative(target, &link)?;
        } else {
            link_dir(target, &link)?;
        }
        backup.created(&link)?;
        linked.push(agent.id());
    }

    // 4. Record it like the CLI does, and remember what we installed.
    let Some(origin) = origin else {
        return Ok((linked, None));
    };
    let source = origin.source.as_str();
    let path_or = |previous: Option<&String>| origin.skill_path.clone().or(previous.cloned());
    if let Some(dir) = &project {
        let note = update_local_lock(dir, backup, name, |previous| {
            Some(LocalLockEntry {
                source: source.to_owned(),
                source_url: None,
                git_ref: origin.git_ref.clone(),
                source_type: "github".into(),
                skill_path: path_or(previous.and_then(|p| p.skill_path.as_ref())),
                computed_hash: lock_hash(files),
                install_mode: None,
                extra: Map::new(),
            })
        })?;
        return Ok((linked, note));
    }
    let note = update_lock(env, backup, name, |previous| {
        let now = now_iso();
        Some(GlobalLockEntry {
            source: source.to_owned(),
            source_type: "github".into(),
            source_url: format!("https://github.com/{source}.git"),
            git_ref: origin.git_ref.clone(),
            skill_path: path_or(previous.and_then(|p| p.skill_path.as_ref())),
            // The CLI's update check compares a GitHub tree SHA, known only
            // for a skill fetched from its repo; SkillsMate tracks updates
            // with its own baseline.
            skill_folder_hash: origin.folder_hash.clone(),
            installed_at: previous.map_or_else(|| now.clone(), |p| p.installed_at.clone()),
            updated_at: now,
            plugin_name: None,
            install_mode: None,
            extra: Map::new(),
        })
    })?;
    backup.m.baseline_before = load_baselines(env).get(name).cloned();
    backup.save()?;
    set_baseline(env, name, Some(content_hash(files)))?;
    Ok((linked, note))
}

/// Removes a global skill: its main folder, agent links and copies, and its
/// lock entry. Everything goes to a backup.
pub fn remove(env: &Env, skill: &InstalledSkill) -> Result<Outcome> {
    let project = match &skill.scope {
        Scope::Global => None,
        Scope::Project(dir) => {
            ensure_known_project(env, dir)?;
            read_local(dir)?;
            Some(dir.as_path())
        }
    };
    let mut backup = Backup::new_in(env, project, "remove", &skill.meta.name)?;
    let result = (|| -> Result<Option<String>> {
        for install in &skill.installs {
            if install.kind != LinkKind::Canonical
                && Some(&install.path) != skill.canonical_path.as_ref()
                && install.path.symlink_metadata().is_ok()
            {
                backup.stash(&install.path)?;
            }
        }
        if let Some(c) = &skill.canonical_path {
            if c.symlink_metadata().is_ok() {
                backup.stash(c)?;
            }
        }
        if let Some(dir) = project {
            return update_local_lock(dir, &mut backup, &skill.meta.name, |_| None);
        }
        let note = update_lock(env, &mut backup, &skill.meta.name, |_| None)?;
        backup.m.baseline_before = load_baselines(env).get(&skill.meta.name).cloned();
        backup.save()?;
        set_baseline(env, &skill.meta.name, None)?;
        Ok(note)
    })();
    match result {
        Ok(note) => Ok(backup.outcome(Vec::new(), note)),
        Err(e) => {
            backup.rollback();
            Err(e)
        }
    }
}

/// Whether `skill` would be left to no agent once `agent` lost it. Like the
/// CLI, an agent that only reads the canonical folder counts when it is
/// installed on this machine; one with its own link or copy always counts.
pub fn is_last_agent(env: &Env, skill: &InstalledSkill, agent: &str) -> bool {
    !skill.installs.iter().any(|i| {
        i.agent != agent
            && i.agent != "universal"
            && (i.kind != LinkKind::Canonical
                || Agent::by_id(i.agent).is_some_and(|a| a.is_detected(env, None)))
    })
}

/// The link or copy `agent` has of `skill` in its own folder. Empty when it
/// reads the skill from the canonical folder.
fn own_installs<'s>(skill: &'s InstalledSkill, agent: &str) -> Vec<&'s Path> {
    skill
        .installs
        .iter()
        .filter(|i| {
            i.agent == agent
                && i.kind != LinkKind::Canonical
                && Some(&i.path) != skill.canonical_path.as_ref()
        })
        .map(|i| i.path.as_path())
        .collect()
}

/// Remembers the skill's update baseline, which undo puts back.
fn keep_baseline(env: &Env, backup: &mut Backup<'_>) -> Result<()> {
    backup.m.baseline_before = load_baselines(env).get(&backup.m.skill).cloned();
    backup.save()
}

/// Gives one more agent a global skill: a link in the agent's skills folder
/// to the canonical copy, like the CLI's `skills add -g -a <agent>` for a
/// skill already installed. The lockfile doesn't record agents, so it stays
/// as it is.
pub fn link_agent(env: &Env, skill: &InstalledSkill, agent: Agent) -> Result<Outcome> {
    let scope = Scope::Global;
    let canonical = match (&skill.scope, &skill.canonical_path) {
        (Scope::Global, Some(c)) => c,
        _ => {
            return Err(Error::Parse(
                "only a global skill in ~/.agents/skills can be linked for another agent".into(),
            ))
        }
    };
    if agent.reads_canonical(&scope) {
        return Err(Error::Parse(format!(
            "{} already reads ~/.agents/skills",
            agent.display_name()
        )));
    }
    let dir = agent.skills_dir(env, &scope).ok_or_else(|| {
        Error::Parse(format!(
            "{} has no global skills folder",
            agent.display_name()
        ))
    })?;
    let link = dir.join(&skill.dir_name);
    let mut backup = Backup::new(env, "link", &skill.meta.name)?;
    let result = (|| -> Result<()> {
        keep_baseline(env, &mut backup)?;
        if is_link_to(&link, canonical) {
            return Ok(());
        }
        if link.symlink_metadata().is_ok() {
            backup.stash(&link)?;
        }
        std::fs::create_dir_all(&dir).map_err(|e| Error::io(&dir, e))?;
        link_dir(canonical, &link)?;
        backup.created(&link)
    })();
    match result {
        Ok(()) => Ok(backup.outcome(vec![agent.id()], None)),
        Err(e) => {
            backup.rollback();
            Err(e)
        }
    }
}

/// Takes a global skill away from one agent: its link or copy in that
/// agent's folder goes to a backup, like the CLI's `skills remove -g -a
/// <agent>`. The canonical copy and the lock entry stay while another agent
/// has the skill; taking it from the last one is [`remove`].
pub fn unlink_agent(env: &Env, skill: &InstalledSkill, agent: &str) -> Result<Outcome> {
    if !matches!(skill.scope, Scope::Global) {
        return Err(Error::Parse(
            "only a global skill can be removed from one agent".into(),
        ));
    }
    if is_last_agent(env, skill, agent) {
        return remove(env, skill);
    }
    let paths = own_installs(skill, agent);
    if paths.is_empty() {
        return Err(Error::Parse(
            "that agent reads the skill from ~/.agents/skills, which other agents use too".into(),
        ));
    }
    let mut backup = Backup::new(env, "unlink", &skill.meta.name)?;
    let result = (|| -> Result<()> {
        keep_baseline(env, &mut backup)?;
        for path in paths {
            if path.symlink_metadata().is_ok() {
                backup.stash(path)?;
            }
        }
        Ok(())
    })();
    match result {
        Ok(()) => Ok(backup.outcome(Vec::new(), None)),
        Err(e) => {
            backup.rollback();
            Err(e)
        }
    }
}

/// Removes a symlink whose target no longer exists.
pub fn remove_broken_link(env: &Env, path: &Path) -> Result<Outcome> {
    if path.metadata().is_ok() {
        return Err(Error::Parse(format!("{} is not broken", path.display())));
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut backup = Backup::new(env, "fix", &name)?;
    match backup.stash(path) {
        Ok(()) => Ok(backup.outcome(Vec::new(), None)),
        Err(e) => {
            backup.rollback();
            Err(e)
        }
    }
}

/// Removes several broken symlinks as one operation: one backup, so a single
/// Undo restores them all. Links that work again by now are left alone.
/// `Outcome::skill` reads like "3 broken links".
pub fn remove_broken_links(env: &Env, paths: &[PathBuf]) -> Result<Outcome> {
    let broken: Vec<&PathBuf> = paths
        .iter()
        .filter(|p| p.symlink_metadata().is_ok() && p.metadata().is_err())
        .collect();
    if broken.is_empty() {
        return Err(Error::Parse("no broken links left to remove".into()));
    }
    let label = match broken.len() {
        1 => "1 broken link".to_owned(),
        n => format!("{n} broken links"),
    };
    let mut backup = Backup::new(env, "fix", &label)?;
    let result = broken.iter().try_for_each(|p| backup.stash(p));
    match result {
        Ok(()) => Ok(backup.outcome(Vec::new(), None)),
        Err(e) => {
            backup.rollback();
            Err(e)
        }
    }
}

/// Replaces an agent's separate copy of a skill with a link to the main copy.
pub fn relink_copy(env: &Env, copy: &Path, canonical: &Path, skill: &str) -> Result<Outcome> {
    ensure_managed(env, None, canonical)?;
    let mut backup = Backup::new(env, "fix", skill)?;
    let result = (|| -> Result<()> {
        backup.stash(copy)?;
        link_dir(canonical, copy)?;
        backup.created(copy)
    })();
    match result {
        Ok(()) => Ok(backup.outcome(Vec::new(), None)),
        Err(e) => {
            backup.rollback();
            Err(e)
        }
    }
}

/// Replaces a skill's SKILL.md with `text` after validating it. The whole
/// skill folder is copied into a backup first, so Undo restores it exactly.
/// Renaming is refused: the folder, agent links and lock entry are keyed by
/// the name.
pub fn edit_skill_md(env: &Env, skill: &InstalledSkill, text: &str) -> Result<Outcome> {
    let dir = skill
        .canonical_path
        .clone()
        .unwrap_or_else(|| skill.primary_path().to_path_buf());
    validate_skill_md(text, &skill.meta.name).map_err(Error::Parse)?;
    // Edit the real folder, not a link to it.
    let dir = std::fs::canonicalize(&dir).map_err(|e| Error::io(&dir, e))?;
    let real_file = dir.join(skill_md::SKILL_FILE);
    let link_path = skill
        .canonical_path
        .clone()
        .unwrap_or_else(|| skill.primary_path().to_path_buf());
    ensure_managed(env, None, &link_path)?;

    let mut backup = Backup::new(env, "edit", &skill.meta.name)?;
    let result = (|| -> Result<()> {
        let stored = "item-0".to_owned();
        copy_dir(&dir, &backup.dir.join(&stored))?;
        backup.m.items.push(Item {
            original: link_path.clone(),
            kind: "dir".into(),
            target: None,
            stored: Some(stored),
        });
        // Undo removes the edited folder and moves the copy back. If the
        // skill folder is itself a link, undo restores the folder's contents
        // in place instead (see `undo`).
        backup.m.created.push(link_path.clone());
        backup.save()?;
        write_atomic(&real_file, text.as_bytes())
    })();
    match result {
        Ok(()) => Ok(backup.outcome(Vec::new(), None)),
        Err(e) => {
            backup.rollback();
            Err(e)
        }
    }
}

/// Checks edited SKILL.md text: under 1 MiB, valid frontmatter with `name`
/// and `description`, and the same name as before.
pub fn validate_skill_md(text: &str, expected_name: &str) -> std::result::Result<(), String> {
    if text.len() as u64 > skill_md::MAX_SKILL_MD_BYTES {
        return Err("SKILL.md can't be larger than 1 MiB".into());
    }
    let meta = skill_md::parse(text)?;
    if meta.name != expected_name {
        return Err(format!(
            "The name must stay \"{expected_name}\": its folder, agent links and lockfile entry use it."
        ));
    }
    Ok(())
}

// ------------------------------------------------------------ visibility ---

const SETTINGS_ACTION: &str = "settings";
const OVERRIDES_KEY: &str = "skillOverrides";

/// How Claude Code should list a skill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    /// Name and description.
    On,
    /// Name only: it stays usable and stops taking listing budget.
    NameOnly,
    /// Hidden from the model and from the `/` menu.
    Off,
}

/// Whether `path` is a Claude Code settings file SkillsMate may write.
fn is_settings_file(env: &Env, path: &Path) -> bool {
    if path == overrides_file(env, None) {
        return true;
    }
    path.parent()
        .and_then(Path::parent)
        .is_some_and(|project| path == overrides_file(env, Some(project)))
}

/// Sets how Claude Code lists skills, for one project (its
/// `.claude/settings.local.json`) or for every project (the user's
/// `settings.json`), by editing `skillOverrides`. Everything else in the file
/// is kept. The file as it was goes into a backup, so [`undo`] restores it.
pub fn set_visibility(
    env: &Env,
    project: Option<&Path>,
    changes: &[(String, Visibility)],
    label: &str,
) -> Result<Outcome> {
    if let Some(dir) = project {
        ensure_known_project(env, dir)?;
    }
    let path = overrides_file(env, project);
    let existed = path.symlink_metadata().is_ok();
    let untouched = || {
        Error::Refused(format!(
            "{} isn't a settings file SkillsMate can read, so it was left untouched.",
            path.display()
        ))
    };
    let mut root = if existed {
        let text = read_capped(&path).ok_or_else(untouched)?;
        match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(serde_json::Value::Object(map)) => map,
            _ => return Err(untouched()),
        }
    } else {
        Map::new()
    };
    let mut overrides = match root.get(OVERRIDES_KEY) {
        None => Map::new(),
        Some(serde_json::Value::Object(map)) => map.clone(),
        Some(_) => return Err(untouched()),
    };

    // "On" is the absence of an entry, unless a setting Claude Code reads
    // earlier turns the skill down: then it has to be said.
    let below = settings_below(env, project);
    for (skill, visibility) in changes {
        let value = match visibility {
            Visibility::On if below.state(skill) == Override::On => None,
            Visibility::On => Some("on"),
            Visibility::NameOnly => Some("name-only"),
            Visibility::Off => Some("off"),
        };
        match value {
            Some(v) => {
                overrides.insert(skill.clone(), serde_json::Value::String(v.to_owned()));
            }
            None => {
                overrides.shift_remove(skill);
            }
        }
    }
    if overrides.is_empty() {
        root.shift_remove(OVERRIDES_KEY);
    } else {
        root.insert(
            OVERRIDES_KEY.to_owned(),
            serde_json::Value::Object(overrides),
        );
    }
    let mut text = serde_json::to_string_pretty(&serde_json::Value::Object(root)).map_err(|e| {
        Error::Json {
            path: path.clone(),
            source: e,
        }
    })?;
    text.push('\n');

    let mut backup = Backup::new(env, SETTINGS_ACTION, label)?;
    if existed {
        let stored = "item-0".to_owned();
        std::fs::copy(&path, backup.dir.join(&stored)).map_err(|e| Error::io(&path, e))?;
        backup.m.items.push(Item {
            original: path.clone(),
            kind: "file".into(),
            target: None,
            stored: Some(stored),
        });
        backup.save()?;
    } else {
        backup.created(&path)?;
    }
    if let Err(e) = write_atomic(&path, text.as_bytes()) {
        backup.rollback();
        return Err(e);
    }
    Ok(backup.outcome(Vec::new(), None))
}

/// Puts a settings file back as it was before [`set_visibility`].
fn undo_settings(env: &Env, dir: &Path, m: &Manifest) -> Result<()> {
    for path in &m.created {
        if !is_settings_file(env, path) {
            return Err(Error::Parse("corrupt backup manifest".into()));
        }
        if path.is_file() {
            std::fs::remove_file(path).map_err(|e| Error::io(path, e))?;
        }
    }
    for item in &m.items {
        let (true, "file", Some(stored)) = (
            is_settings_file(env, &item.original),
            item.kind.as_str(),
            &item.stored,
        ) else {
            return Err(Error::Parse("corrupt backup manifest".into()));
        };
        let stored = dir.join(stored);
        let bytes = std::fs::read(&stored).map_err(|e| Error::io(&stored, e))?;
        write_atomic(&item.original, &bytes)?;
    }
    Ok(())
}

const BATCH_ACTION: &str = "batch";

/// What a batch did: the operations that worked, under one backup, and the
/// skills that failed with why.
#[derive(Debug, Clone, PartialEq)]
pub struct BatchOutcome {
    /// Undoes every operation that worked; `None` when none did.
    pub backup_id: Option<String>,
    pub done: Vec<Outcome>,
    /// Skill name and error, in order.
    pub failed: Vec<(String, String)>,
}

/// Runs `op` for each item (an install, update or remove, each with its own
/// backup) and keeps going when one fails. The backups of those that worked
/// are gathered into one, so a single [`undo`] reverses the whole batch.
pub fn batch<T>(
    env: &Env,
    items: &[T],
    name: impl Fn(&T) -> String,
    mut op: impl FnMut(&T) -> Result<Outcome>,
) -> Result<BatchOutcome> {
    let mut group = Backup::new(env, BATCH_ACTION, &format!("{} skills", items.len()))?;
    let parts = group.dir.join("parts");
    std::fs::create_dir(&parts).map_err(|e| Error::io(&parts, e))?;
    let mut done = Vec::new();
    let mut failed = Vec::new();
    for item in items {
        match op(item) {
            Ok(outcome) => {
                // Move it in at once, before a later operation prunes it.
                // Numbered: two operations in one second can share an id.
                let from = backups_dir(env).join(&outcome.backup_id);
                let part = format!("{}-{}", group.m.parts.len(), outcome.backup_id);
                move_dir(&from, &parts.join(&part))?;
                group.m.parts.push(part);
                group.save()?;
                done.push(outcome);
            }
            Err(e) => failed.push((name(item), e.to_string())),
        }
    }
    if done.is_empty() {
        let _ = std::fs::remove_dir_all(&group.dir);
        return Ok(BatchOutcome {
            backup_id: None,
            done,
            failed,
        });
    }
    group.m.skill = match done.as_slice() {
        [one] => one.skill.clone(),
        many => format!("{} skills", many.len()),
    };
    group.save()?;
    let id = group.outcome(Vec::new(), None).backup_id;
    Ok(BatchOutcome {
        backup_id: Some(id),
        done,
        failed,
    })
}

/// Reverses a batch, newest operation first. A part that can't be undone
/// stops it; the parts not yet undone stay in the backup for another try.
fn undo_batch(env: &Env, dir: &Path, mut m: Manifest) -> Result<String> {
    while let Some(part) = m.parts.last().cloned() {
        if part.contains(['/', '\\']) || part.contains("..") {
            return Err(Error::Parse("invalid backup id".into()));
        }
        undo_dir(env, &dir.join("parts").join(&part))?;
        m.parts.pop();
        let json = serde_json::to_string_pretty(&m).map_err(|e| Error::Json {
            path: dir.join("manifest.json"),
            source: e,
        })?;
        write_atomic(&dir.join("manifest.json"), json.as_bytes())?;
    }
    let _ = std::fs::remove_dir_all(dir);
    Ok(m.skill)
}

/// Reverses an operation from its backup. Returns the skill name, or for a
/// batch "N skills".
pub fn undo(env: &Env, backup_id: &str) -> Result<String> {
    if backup_id.contains(['/', '\\']) || backup_id.contains("..") {
        return Err(Error::Parse("invalid backup id".into()));
    }
    undo_dir(env, &backups_dir(env).join(backup_id))
}

fn undo_dir(env: &Env, dir: &Path) -> Result<String> {
    let dir = dir.to_path_buf();
    let m = read_manifest(&dir)?;
    if m.action == BATCH_ACTION {
        return undo_batch(env, &dir, m);
    }

    let project = m.project.as_deref();
    if let Some(p) = project {
        ensure_known_project(env, p)?;
    }

    if m.action == SETTINGS_ACTION {
        undo_settings(env, &dir, &m)?;
        let _ = std::fs::remove_dir_all(&dir);
        return Ok(m.skill);
    }

    // Edits of a skill whose folder is a link: restore the files in place,
    // leaving the link alone.
    if m.action == "edit" {
        if let [item] = m.items.as_slice() {
            if item
                .original
                .symlink_metadata()
                .is_ok_and(|md| md.file_type().is_symlink())
            {
                ensure_managed(env, project, &item.original)?;
                let real = std::fs::canonicalize(&item.original)
                    .map_err(|e| Error::io(&item.original, e))?;
                let stored = dir.join(item.stored.as_deref().unwrap_or("item-0"));
                let restored = real.with_extension("skillsmate-restore");
                copy_dir(&stored, &restored)?;
                std::fs::remove_dir_all(&real).map_err(|e| Error::io(&real, e))?;
                std::fs::rename(&restored, &real).map_err(|e| Error::io(&real, e))?;
                let _ = std::fs::remove_dir_all(&dir);
                return Ok(m.skill);
            }
        }
    }

    // Remove what the operation created, newest first.
    for path in m.created.iter().rev() {
        ensure_managed(env, project, path)?;
        match path.symlink_metadata() {
            Ok(meta) if meta.file_type().is_symlink() || meta.is_file() => {
                std::fs::remove_file(path).map_err(|e| Error::io(path, e))?;
            }
            Ok(meta) if meta.is_dir() => {
                std::fs::remove_dir_all(path).map_err(|e| Error::io(path, e))?;
            }
            _ => {}
        }
    }
    // Put back what it moved away, oldest last so nested order is preserved.
    for item in m.items.iter().rev() {
        ensure_managed(env, project, &item.original)?;
        if item.original.symlink_metadata().is_ok() {
            return Err(Error::Parse(format!(
                "can't restore {}: something is already there",
                item.original.display()
            )));
        }
        if let Some(parent) = item.original.parent() {
            std::fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
        }
        match (item.kind.as_str(), &item.target, &item.stored) {
            ("symlink", Some(target), _) => link_raw(target, &item.original)?,
            ("dir", _, Some(stored)) => move_dir(&dir.join(stored), &item.original)?,
            _ => return Err(Error::Parse("corrupt backup manifest".into())),
        }
    }
    if m.lock_touched {
        let mut b = Backup {
            env,
            dir: dir.clone(),
            m: m.clone(),
        };
        match project {
            Some(p) => {
                let before: Option<LocalLockEntry> = m
                    .lock_before
                    .clone()
                    .and_then(|v| serde_json::from_value(v).ok());
                update_local_lock(p, &mut b, &m.skill, |_| before.clone())?;
                if m.lock_created {
                    remove_empty_local_lock(p)?;
                }
            }
            None => {
                let before: Option<GlobalLockEntry> = m
                    .lock_before
                    .clone()
                    .and_then(|v| serde_json::from_value(v).ok());
                update_lock(env, &mut b, &m.skill, |_| before.clone())?;
            }
        }
    }
    if project.is_none() {
        set_baseline(env, &m.skill, m.baseline_before.clone())?;
    }
    let _ = std::fs::remove_dir_all(&dir);
    Ok(m.skill)
}

// ------------------------------------------------------- restore, prune ---

/// Changes to skill folders, whose backup holds what to put back.
fn restorable(m: &Manifest) -> bool {
    matches!(
        m.action.as_str(),
        "install" | "update" | "remove" | "restore" | "create"
    )
}

fn checked_backup_dir(env: &Env, backup_id: &str) -> Result<PathBuf> {
    if backup_id.is_empty() || backup_id.contains(['/', '\\']) || backup_id.contains("..") {
        return Err(Error::Parse("invalid backup id".into()));
    }
    Ok(backups_dir(env).join(backup_id))
}

/// Puts a skill back the way it was before the change `backup_id` recorded,
/// even when later changes followed. The backup stays, and whatever is there
/// now goes into a new backup, so the restore can be undone too.
pub fn restore(env: &Env, backup_id: &str) -> Result<Outcome> {
    let dir = checked_backup_dir(env, backup_id)?;
    let m = read_manifest(&dir)?;
    if !restorable(&m) {
        return Err(Error::Parse(
            "this kind of change can only be undone right after it".into(),
        ));
    }
    let project = m.project.as_deref();
    if let Some(p) = project {
        ensure_known_project(env, p)?;
        read_local(p)?;
    }
    let mut new = Backup::new_in(env, project, "restore", &m.skill)?;
    let result = (|| -> Result<Option<String>> {
        // 1. Move what is at those places now out of the way.
        let mut paths: Vec<&PathBuf> = m
            .created
            .iter()
            .chain(m.items.iter().map(|i| &i.original))
            .collect();
        paths.sort();
        paths.dedup();
        for path in paths {
            if path.symlink_metadata().is_ok() {
                new.stash(path)?;
            }
        }
        // 2. Put back what the backup holds, as copies so it stays usable.
        for item in &m.items {
            ensure_managed(env, project, &item.original)?;
            if let Some(parent) = item.original.parent() {
                std::fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
            }
            match (item.kind.as_str(), &item.target, &item.stored) {
                ("symlink", Some(target), _) => link_raw(target, &item.original)?,
                ("dir", _, Some(stored)) => copy_dir(&dir.join(stored), &item.original)?,
                _ => return Err(Error::Parse("corrupt backup manifest".into())),
            }
            new.created(&item.original)?;
        }
        // 3. The lock entry and what SkillsMate installed, as they were.
        let note = match (m.lock_touched, project) {
            (false, _) => None,
            (true, Some(p)) => {
                let before: Option<LocalLockEntry> = m
                    .lock_before
                    .clone()
                    .and_then(|v| serde_json::from_value(v).ok());
                update_local_lock(p, &mut new, &m.skill, |_| before.clone())?
            }
            (true, None) => {
                let before: Option<GlobalLockEntry> = m
                    .lock_before
                    .clone()
                    .and_then(|v| serde_json::from_value(v).ok());
                update_lock(env, &mut new, &m.skill, |_| before.clone())?
            }
        };
        if project.is_none() {
            // Undo resets the baseline to this, so record it either way.
            new.m.baseline_before = load_baselines(env).get(&m.skill).cloned();
            new.save()?;
            if m.lock_touched {
                set_baseline(env, &m.skill, m.baseline_before.clone())?;
            }
        }
        Ok(note)
    })();
    match result {
        Ok(note) => Ok(new.outcome(Vec::new(), note)),
        Err(e) => {
            new.rollback();
            Err(e)
        }
    }
}

/// Deletes one backup for good.
pub fn delete_backup(env: &Env, backup_id: &str) -> Result<()> {
    let dir = checked_backup_dir(env, backup_id)?;
    read_manifest(&dir)?;
    std::fs::remove_dir_all(&dir).map_err(|e| Error::io(&dir, e))
}

/// Deletes the backups made before `cutoff` (an ISO time like
/// `created_at`). Returns how many.
pub fn delete_backups_before(env: &Env, cutoff: &str) -> Result<usize> {
    let mut n = 0;
    for b in list_backups(env) {
        if b.created_at.as_str() < cutoff {
            delete_backup(env, &b.id)?;
            n += 1;
        }
    }
    Ok(n)
}

/// Deletes the backups older than `days` days. Returns how many.
pub fn delete_backups_older_than(env: &Env, days: u64) -> Result<usize> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let cutoff = crate::stats::iso_from_unix(now.saturating_sub(days * 86_400));
    delete_backups_before(env, &cutoff)
}

// ---------------------------------------------------------------- helpers ---

/// Applies `change` to the skill's global lock entry when the lock is safely
/// writable, recording the previous entry in the backup. Returns a note for
/// the user when it couldn't write.
fn update_lock(
    env: &Env,
    backup: &mut Backup<'_>,
    name: &str,
    change: impl FnOnce(Option<&GlobalLockEntry>) -> Option<GlobalLockEntry>,
) -> Result<Option<String>> {
    let Some(mut lock) = read_global(env)?.into_writable() else {
        return Ok(Some(
            "The skills lockfile is from a different CLI version, so it wasn't changed.".into(),
        ));
    };
    let previous = lock.skills.get(name).cloned();
    if !backup.m.lock_touched {
        backup.m.lock_before = previous.as_ref().and_then(|p| serde_json::to_value(p).ok());
        backup.m.lock_touched = true;
        backup.save()?;
    }
    match change(previous.as_ref()) {
        Some(entry) => {
            lock.skills.insert(name.to_owned(), entry);
        }
        None => {
            lock.skills.shift_remove(name);
        }
    }
    if lock == GlobalLock::default() && previous.is_none() {
        return Ok(None);
    }
    write_global(env, &lock)?;
    Ok(None)
}

/// Applies `change` to the skill's entry in a project's `skills-lock.json`,
/// recording the previous entry in the backup. A lockfile that fails to parse
/// is an error and stays untouched; one from a newer CLI is left alone with a
/// note for the user.
fn update_local_lock(
    project: &Path,
    backup: &mut Backup<'_>,
    name: &str,
    change: impl FnOnce(Option<&LocalLockEntry>) -> Option<LocalLockEntry>,
) -> Result<Option<String>> {
    let Some(mut lock) = read_local_writable(project)? else {
        return Ok(Some(
            "The project's skills-lock.json is from a different CLI version, so it wasn't changed."
                .into(),
        ));
    };
    let existed = local_lock_path(project).symlink_metadata().is_ok();
    let previous = lock.skills.get(name).cloned();
    if !backup.m.lock_touched {
        backup.m.lock_before = previous.as_ref().and_then(|p| serde_json::to_value(p).ok());
        backup.m.lock_touched = true;
        backup.m.lock_created = !existed;
        backup.save()?;
    }
    let next = change(previous.as_ref());
    if next.is_none() && previous.is_none() {
        return Ok(None);
    }
    match next {
        Some(entry) => {
            lock.skills.insert(name.to_owned(), entry);
        }
        None => {
            lock.skills.shift_remove(name);
        }
    }
    write_local(project, &lock)?;
    Ok(None)
}

/// Deletes a project lock left with no skills, when SkillsMate created it.
fn remove_empty_local_lock(project: &Path) -> Result<()> {
    if let crate::lock::LockState::Loaded(lock) = read_local(project)? {
        if lock.skills.is_empty() {
            let path = local_lock_path(project);
            std::fs::remove_file(&path).map_err(|e| Error::io(&path, e))?;
        }
    }
    Ok(())
}

fn scope_of(project: Option<&Path>) -> Scope {
    project.map_or(Scope::Global, |p| Scope::Project(p.to_path_buf()))
}

/// Refuses a project folder that Claude Code or Codex didn't open.
fn ensure_known_project(env: &Env, dir: &Path) -> Result<()> {
    if known_projects(env).iter().any(|p| p == dir) {
        Ok(())
    } else {
        Err(Error::Refused(format!(
            "{} isn't a project SkillsMate knows.",
            dir.display()
        )))
    }
}

/// The agents a project install reaches: detected agents that read the
/// canonical folder, create their project folder by default, or whose folder
/// root is already in the project.
pub fn project_agents(env: &Env, project: &Path) -> Vec<Agent> {
    let scope = Scope::Project(project.to_path_buf());
    crate::agents::detected_agents(env, Some(project))
        .into_iter()
        .filter(|a| a.id() != "universal")
        .filter(|a| {
            a.is_universal()
                || a.creates_project_dir_by_default()
                || a.skills_dir(env, &scope)
                    .is_some_and(|d| project_root_exists(project, &d))
        })
        .collect()
}

/// Whether the first folder of `agent_dir` below `project` (such as
/// `.claude` for `.claude/skills`) exists, the CLI's test for linking a
/// project skill into an agent.
fn project_root_exists(project: &Path, agent_dir: &Path) -> bool {
    agent_dir
        .strip_prefix(project)
        .ok()
        .and_then(|rel| rel.components().next())
        .is_some_and(|first| project.join(first).is_dir())
}

/// Every folder SkillsMate may change: the canonical skills folder and each
/// agent's skills folder, global ones or, for a project, the project's.
fn managed_roots(env: &Env, project: Option<&Path>) -> Vec<PathBuf> {
    let scope = scope_of(project);
    let mut roots = vec![canonical_skills_dir(env, &scope)];
    for agent in Agent::all() {
        roots.extend(agent.skills_dir(env, &scope));
        roots.extend(agent.other_dirs(env, &scope));
    }
    roots
}

/// Refuses paths that aren't a direct child of a managed skills folder.
fn ensure_managed(env: &Env, project: Option<&Path>, path: &Path) -> Result<()> {
    let ok = path.parent().is_some_and(|parent| {
        managed_roots(env, project).iter().any(|r| r == parent)
            && path
                .file_name()
                .is_some_and(|n| !n.is_empty() && n != "." && n != "..")
    });
    if ok {
        Ok(())
    } else {
        Err(Error::PathEscape {
            path: path.to_path_buf(),
            base: canonical_skills_dir(env, &scope_of(project)),
        })
    }
}

/// Whether `link` is a link that resolves to `target`.
fn is_link_to(link: &Path, target: &Path) -> bool {
    std::fs::read_link(link).is_ok()
        && matches!(
            (std::fs::canonicalize(link), std::fs::canonicalize(target)),
            (Ok(a), Ok(b)) if a == b
        )
}

/// Links `link` to `target` with a relative path, like the CLI does in a
/// project, so the links still work when the project is moved or cloned. The
/// path starts from the link folder's real location, in case it is a link
/// itself. Windows gets an absolute link (the CLI uses a junction there).
fn link_dir_relative(target: &Path, link: &Path) -> Result<()> {
    if cfg!(windows) {
        return link_dir(target, link);
    }
    let parent = link.parent().unwrap_or(Path::new(""));
    let from = std::fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
    let to = std::fs::canonicalize(target).unwrap_or_else(|_| target.to_path_buf());
    let rel = relative_path(&from, &to).unwrap_or(to);
    link_raw(&rel, link)
}

/// The path from folder `from` to `to`; both absolute. `None` when they share
/// no root.
fn relative_path(from: &Path, to: &Path) -> Option<PathBuf> {
    let from: Vec<_> = from.components().collect();
    let to: Vec<_> = to.components().collect();
    let common = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    if common == 0 {
        return None;
    }
    let mut out = PathBuf::new();
    for _ in common..from.len() {
        out.push("..");
    }
    for c in &to[common..] {
        out.push(c);
    }
    Some(out)
}

/// Links `link` to the folder `target`: a symlink on Unix. On Windows a
/// directory symlink needs Developer Mode, so fall back to a copy, as the CLI
/// does when symlinks fail.
fn link_dir(target: &Path, link: &Path) -> Result<()> {
    match link_raw(target, link) {
        Ok(()) => Ok(()),
        Err(_) if cfg!(windows) => copy_dir(target, link),
        Err(e) => Err(e),
    }
}

#[cfg(unix)]
fn link_raw(target: &Path, link: &Path) -> Result<()> {
    std::os::unix::fs::symlink(target, link).map_err(|e| Error::io(link, e))
}

#[cfg(windows)]
fn link_raw(target: &Path, link: &Path) -> Result<()> {
    std::os::windows::fs::symlink_dir(target, link).map_err(|e| Error::io(link, e))
}

/// Moves a folder, copying across filesystems when a rename can't.
fn move_dir(from: &Path, to: &Path) -> Result<()> {
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::CrossesDevices => {
            copy_dir(from, to)?;
            std::fs::remove_dir_all(from).map_err(|e| Error::io(from, e))
        }
        Err(e) => Err(Error::io(from, e)),
    }
}

fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to).map_err(|e| Error::io(to, e))?;
    for entry in std::fs::read_dir(from)
        .map_err(|e| Error::io(from, e))?
        .flatten()
    {
        let src = entry.path();
        let dst = to.join(entry.file_name());
        let meta = src.symlink_metadata().map_err(|e| Error::io(&src, e))?;
        if meta.is_dir() {
            copy_dir(&src, &dst)?;
        } else if meta.is_file() {
            std::fs::copy(&src, &dst).map_err(|e| Error::io(&src, e))?;
        }
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::scan::scan_scope;

    fn env(home: &Path) -> Env {
        Env::new(home.to_path_buf(), [])
    }

    fn files(version: &str) -> FileMap {
        let mut f = FileMap::new();
        f.insert(
            "SKILL.md".into(),
            format!("---\nname: pdf\ndescription: PDF tools {version}. Use when working with PDFs.\n---\n# PDF\n").into_bytes(),
        );
        f.insert("references/forms.md".into(), version.as_bytes().to_vec());
        f
    }

    fn agents(ids: &[&str]) -> Vec<Agent> {
        ids.iter().filter_map(|id| Agent::by_id(id)).collect()
    }

    fn lock_names(e: &Env) -> Vec<String> {
        match read_global(e).expect("read") {
            crate::lock::LockState::Loaded(l) => l.skills.keys().cloned().collect(),
            _ => Vec::new(),
        }
    }

    fn named(name: &str, version: &str) -> FileMap {
        let mut f = FileMap::new();
        f.insert(
            "SKILL.md".into(),
            format!("---\nname: {name}\ndescription: {name} tools {version}.\n---\n# {name}\n")
                .into_bytes(),
        );
        f
    }

    #[test]
    fn restoring_an_older_backup_works_and_can_be_undone() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        let a = agents(&["claude-code"]);
        let md = home.path().join(".agents/skills/pdf/references/forms.md");
        let read = || std::fs::read_to_string(&md).unwrap_or_default();
        install(&e, "acme/skills", &files("v1"), &a).expect("install");
        let to_v2 = install(&e, "acme/skills", &files("v2"), &a).expect("v2");
        install(&e, "acme/skills", &files("v3"), &a).expect("v3");
        assert_eq!(read(), "v3");

        // Back to what was there before v2, two changes ago.
        let back = restore(&e, &to_v2.backup_id).expect("restore");
        assert_eq!(read(), "v1");
        assert!(home.path().join(".claude/skills/pdf/SKILL.md").is_file());
        assert_eq!(lock_names(&e), vec!["pdf"]);
        assert!(list_backups(&e).iter().any(|b| b.id == to_v2.backup_id));
        undo(&e, &back.backup_id).expect("undo restore");
        assert_eq!(read(), "v3");

        // A removed skill comes back with its lock entry.
        let skill = scan_scope(&e, &Scope::Global).skills.remove(0);
        let gone = remove(&e, &skill).expect("remove");
        assert!(lock_names(&e).is_empty());
        let back = restore(&e, &gone.backup_id).expect("restore");
        assert_eq!(read(), "v3");
        assert_eq!(lock_names(&e), vec!["pdf"]);
        undo(&e, &back.backup_id).expect("undo restore");
        assert!(!md.exists());
        assert!(lock_names(&e).is_empty());

        let info = list_backups(&e);
        assert!(info
            .iter()
            .all(|b| b.restorable && b.size_bytes > 0 || b.action == "install"));
    }

    #[test]
    fn pruning_deletes_only_older_backups() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        let a = agents(&["claude-code"]);
        let ids: Vec<String> = ["v1", "v2", "v3"]
            .iter()
            .map(|v| {
                install(&e, "acme/skills", &files(v), &a)
                    .expect("install")
                    .backup_id
            })
            .collect();
        // Age the first two.
        for (id, when) in ids
            .iter()
            .zip(["2026-01-01T00:00:00.000Z", "2026-03-01T00:00:00.000Z"])
        {
            let path = backups_dir(&e).join(id).join("manifest.json");
            let mut m: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&path).expect("read")).expect("json");
            m["createdAt"] = when.into();
            std::fs::write(&path, m.to_string()).expect("write");
        }
        assert_eq!(
            delete_backups_before(&e, "2026-02-01T00:00:00.000Z").expect("prune"),
            1
        );
        let left: Vec<String> = list_backups(&e).into_iter().map(|b| b.id).collect();
        assert_eq!(left.len(), 2);
        assert!(!left.contains(&ids[0]));
        assert_eq!(delete_backups_older_than(&e, 30).expect("prune"), 1);
        assert_eq!(list_backups(&e)[0].id, ids[2]);
        delete_backup(&e, &ids[2]).expect("delete");
        assert!(list_backups(&e).is_empty());
        assert!(delete_backup(&e, "../x").is_err());
    }

    #[test]
    fn batch_keeps_going_past_a_failure_and_undoes_as_one() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        let a = agents(&["claude-code"]);
        for name in ["alpha", "beta"] {
            install(&e, "acme/skills", &named(name, "v1"), &a).expect("install");
        }
        let skill_md = |name: &str| {
            std::fs::read_to_string(home.path().join(format!(".agents/skills/{name}/SKILL.md")))
                .unwrap_or_default()
        };

        // Update both; the bad one in the middle fails, the others still run.
        let jobs = [named("alpha", "v2"), FileMap::new(), named("beta", "v2")];
        let up = batch(
            &e,
            &jobs,
            |_| "broken".into(),
            |f| install(&e, "acme/skills", f, &a),
        )
        .expect("batch");
        assert_eq!(up.done.len(), 2);
        assert_eq!(up.failed.len(), 1);
        assert!(skill_md("alpha").contains("v2") && skill_md("beta").contains("v2"));
        let up_id = up.backup_id.expect("backup");

        // Remove both and one from a project SkillsMate doesn't know, which
        // fails.
        let skills = scan_scope(&e, &Scope::Global).skills;
        let mut unknown = skills[0].clone();
        unknown.scope = Scope::Project(home.path().join("elsewhere"));
        let targets = [skills[0].clone(), unknown, skills[1].clone()];
        let gone = batch(&e, &targets, |s| s.meta.name.clone(), |s| remove(&e, s)).expect("batch");
        assert_eq!((gone.done.len(), gone.failed.len()), (2, 1));
        assert!(scan_scope(&e, &Scope::Global).skills.is_empty());
        assert!(lock_names(&e).is_empty());

        // One undo each restores everything the batch changed.
        undo(&e, &gone.backup_id.expect("backup")).expect("undo remove");
        let mut names = lock_names(&e);
        names.sort();
        assert_eq!(names, vec!["alpha", "beta"]);
        assert_eq!(scan_scope(&e, &Scope::Global).skills.len(), 2);
        assert_eq!(undo(&e, &up_id).expect("undo update"), "2 skills");
        assert!(skill_md("alpha").contains("v1") && skill_md("beta").contains("v1"));
        assert!(
            list_backups(&e).len() == 2,
            "only the two installs are left"
        );

        // Nothing worked: no backup at all.
        let none = batch(
            &e,
            &[FileMap::new()],
            |_| "x".into(),
            |f| install(&e, "acme/skills", f, &a),
        )
        .expect("batch");
        assert!(none.backup_id.is_none());
        assert_eq!(list_backups(&e).len(), 2);
    }

    #[test]
    fn install_links_records_and_undoes() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        let out = install(
            &e,
            "acme/skills",
            &files("v1"),
            &agents(&["claude-code", "codex"]),
        )
        .expect("install");
        assert_eq!(out.linked, vec!["claude-code", "codex"]);

        let canonical = home.path().join(".agents/skills/pdf");
        let link = home.path().join(".claude/skills/pdf");
        assert!(canonical.join("references/forms.md").is_file());
        assert_eq!(std::fs::read_link(&link).expect("link"), canonical);
        assert_eq!(lock_names(&e), vec!["pdf"]);
        assert!(load_baselines(&e).contains_key("pdf"));

        // The scanner sees it for both agents.
        let report = scan_scope(&e, &Scope::Global);
        assert_eq!(report.skills.len(), 1);

        undo(&e, &out.backup_id).expect("undo");
        assert!(!canonical.exists());
        assert!(link.symlink_metadata().is_err());
        assert!(lock_names(&e).is_empty());
        assert!(load_baselines(&e).is_empty());
    }

    fn scanned(e: &Env, name: &str) -> InstalledSkill {
        scan_scope(e, &Scope::Global)
            .skills
            .into_iter()
            .find(|s| s.meta.name == name)
            .expect("installed")
    }

    fn agents_of(skill: &InstalledSkill) -> Vec<&str> {
        let mut ids: Vec<&str> = skill
            .installs
            .iter()
            .filter(|i| i.kind != LinkKind::Canonical)
            .map(|i| i.agent)
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    #[test]
    fn agent_is_linked_and_unlinked_alone() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        install(&e, "acme/skills", &files("v1"), &agents(&["claude-code"])).expect("install");
        let canonical = home.path().join(".agents/skills/pdf");
        let claude = home.path().join(".claude/skills/pdf");
        let cursor = Agent::all()
            .find(|a| {
                a.id() != "claude-code"
                    && a.supports_global()
                    && !a.reads_canonical(&Scope::Global)
                    && a.skills_dir(&e, &Scope::Global) != Some(home.path().join(".claude/skills"))
            })
            .expect("another linking agent");
        let cursor_link = cursor
            .skills_dir(&e, &Scope::Global)
            .expect("cursor dir")
            .join("pdf");
        let lock_before =
            std::fs::read(home.path().join(".agents/.skill-lock.json")).expect("lock");
        let same_lock = || {
            std::fs::read(home.path().join(".agents/.skill-lock.json")).expect("lock")
                == lock_before
        };
        assert!(
            !cursor.reads_canonical(&Scope::Global),
            "test needs a linking agent"
        );

        // Link: only that agent's link appears; the lockfile is untouched.
        let before = agents_of(&scanned(&e, "pdf")).len();
        let out = link_agent(&e, &scanned(&e, "pdf"), cursor).expect("link");
        assert_eq!(out.linked, vec![cursor.id()]);
        assert!(is_link_to(&cursor_link, &canonical));
        assert!(is_link_to(&claude, &canonical));
        assert_eq!(agents_of(&scanned(&e, "pdf")).len(), before + 1);
        assert!(same_lock());
        undo(&e, &out.backup_id).expect("undo link");
        assert!(cursor_link.symlink_metadata().is_err());
        assert!(load_baselines(&e).contains_key("pdf"));

        // Unlink: the other agent, the canonical copy and the lock stay.
        link_agent(&e, &scanned(&e, "pdf"), cursor).expect("link again");
        let skill = scanned(&e, "pdf");
        assert!(!is_last_agent(&e, &skill, "claude-code"));
        let out = unlink_agent(&e, &skill, "claude-code").expect("unlink");
        assert!(claude.symlink_metadata().is_err());
        assert!(is_link_to(&cursor_link, &canonical));
        assert!(canonical.join("SKILL.md").is_file());
        assert!(same_lock());
        assert!(!agents_of(&scanned(&e, "pdf")).contains(&"claude-code"));
        undo(&e, &out.backup_id).expect("undo unlink");
        assert!(is_link_to(&claude, &canonical));
        assert!(load_baselines(&e).contains_key("pdf"));
    }

    #[test]
    fn unlinking_the_last_agent_removes_the_skill() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        install(&e, "acme/skills", &files("v1"), &agents(&["claude-code"])).expect("install");
        // As on a machine with no other agent installed (an app in
        // /Applications can make one count on the machine running the test).
        let mut skill = scanned(&e, "pdf");
        skill
            .installs
            .retain(|i| i.agent == "claude-code" || i.agent == "universal");
        assert!(is_last_agent(&e, &skill, "claude-code"));

        // An agent that isn't installed and only reads the shared folder
        // doesn't keep the skill; one with its own link does.
        let mut shared = skill.clone();
        shared.installs.push(crate::scan::AgentInstall {
            agent: "no-such-agent",
            path: home.path().join(".agents/skills/pdf"),
            kind: LinkKind::Canonical,
        });
        assert!(is_last_agent(&e, &shared, "claude-code"));
        shared.installs[0].kind = LinkKind::Symlink;
        shared.installs.last_mut().expect("pushed").kind = LinkKind::Symlink;
        assert!(!is_last_agent(&e, &shared, "claude-code"));

        let out = unlink_agent(&e, &skill, "claude-code").expect("unlink");
        assert!(!home.path().join(".agents/skills/pdf").exists());
        assert!(home
            .path()
            .join(".claude/skills/pdf")
            .symlink_metadata()
            .is_err());
        assert!(lock_names(&e).is_empty());

        undo(&e, &out.backup_id).expect("undo");
        assert_eq!(agents_of(&scanned(&e, "pdf")), vec!["claude-code"]);
        assert_eq!(lock_names(&e), vec!["pdf"]);
    }

    #[test]
    fn agents_reading_the_shared_folder_are_not_linked_or_unlinked() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        install(&e, "acme/skills", &files("v1"), &agents(&["claude-code"])).expect("install");
        let shared = Agent::all()
            .find(|a| a.id() != "universal" && a.reads_canonical(&Scope::Global))
            .expect("an agent that reads ~/.agents/skills");
        assert!(link_agent(&e, &scanned(&e, "pdf"), shared).is_err());
        let mut skill = scanned(&e, "pdf");
        skill.installs.push(crate::scan::AgentInstall {
            agent: shared.id(),
            path: home.path().join(".agents/skills/pdf"),
            kind: LinkKind::Canonical,
        });
        assert!(unlink_agent(&e, &skill, shared.id()).is_err());
        assert!(home.path().join(".agents/skills/pdf/SKILL.md").is_file());
    }

    #[test]
    fn update_backs_up_old_version_and_undo_restores_it() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        install(&e, "acme/skills", &files("v1"), &agents(&["claude-code"])).expect("v1");
        let out = install(&e, "acme/skills", &files("v2"), &agents(&["claude-code"])).expect("v2");
        let forms = home.path().join(".agents/skills/pdf/references/forms.md");
        assert_eq!(std::fs::read_to_string(&forms).expect("read"), "v2");

        undo(&e, &out.backup_id).expect("undo");
        assert_eq!(std::fs::read_to_string(&forms).expect("read"), "v1");
        // The link survives (it already pointed at the right place).
        assert!(home
            .path()
            .join(".claude/skills/pdf")
            .symlink_metadata()
            .is_ok());
        assert_eq!(lock_names(&e), vec!["pdf"]);
    }

    #[test]
    fn remove_moves_everything_to_backup_and_undo_restores() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        install(&e, "acme/skills", &files("v1"), &agents(&["claude-code"])).expect("install");
        let skill = scan_scope(&e, &Scope::Global).skills.remove(0);

        let out = remove(&e, &skill).expect("remove");
        let canonical = home.path().join(".agents/skills/pdf");
        assert!(!canonical.exists());
        assert!(home
            .path()
            .join(".claude/skills/pdf")
            .symlink_metadata()
            .is_err());
        assert!(lock_names(&e).is_empty());
        assert_eq!(list_backups(&e)[0].action, "remove");

        undo(&e, &out.backup_id).expect("undo");
        assert!(canonical.join("SKILL.md").is_file());
        assert!(home
            .path()
            .join(".claude/skills/pdf")
            .symlink_metadata()
            .is_ok());
        assert_eq!(lock_names(&e), vec!["pdf"]);
    }

    #[test]
    fn fixes_broken_links_and_drifted_copies() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        let skills = home.path().join(".claude/skills");
        std::fs::create_dir_all(&skills).expect("mkdir");
        let dead = skills.join("gone");
        std::os::unix::fs::symlink(home.path().join("nowhere"), &dead).expect("symlink");
        let out = remove_broken_link(&e, &dead).expect("fix");
        assert!(dead.symlink_metadata().is_err());
        undo(&e, &out.backup_id).expect("undo");
        assert!(dead.symlink_metadata().is_ok());

        install(&e, "acme/skills", &files("v1"), &[]).expect("install");
        let canonical = home.path().join(".agents/skills/pdf");
        let copy = skills.join("pdf");
        std::fs::create_dir_all(&copy).expect("mkdir");
        std::fs::write(copy.join("SKILL.md"), "old").expect("write");
        relink_copy(&e, &copy, &canonical, "pdf").expect("relink");
        assert_eq!(std::fs::read_link(&copy).expect("link"), canonical);
    }

    #[test]
    fn removes_broken_links_together_and_undo_restores_all() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        let mut dead = Vec::new();
        for dir in [".claude/skills", ".cursor/skills"] {
            let skills = home.path().join(dir);
            std::fs::create_dir_all(&skills).expect("mkdir");
            for name in ["gone", "lost"] {
                let link = skills.join(name);
                std::os::unix::fs::symlink(home.path().join("nowhere"), &link).expect("symlink");
                dead.push(link);
            }
        }
        // A link that works again and a path outside skill folders are skipped
        // or refused, never removed.
        install(&e, "acme/skills", &files("v1"), &agents(&["claude-code"])).expect("install");
        let working = home.path().join(".claude/skills/pdf");
        let mut paths = dead.clone();
        paths.push(working.clone());

        let out = remove_broken_links(&e, &paths).expect("fix all");
        assert_eq!(out.skill, "4 broken links");
        assert!(dead.iter().all(|p| p.symlink_metadata().is_err()));
        assert!(working.join("SKILL.md").is_file());

        undo(&e, &out.backup_id).expect("undo");
        assert!(dead.iter().all(|p| p.symlink_metadata().is_ok()));

        let outside = home.path().join("Documents/link");
        std::fs::create_dir_all(home.path().join("Documents")).expect("mkdir");
        std::os::unix::fs::symlink(home.path().join("nowhere"), &outside).expect("symlink");
        assert!(remove_broken_links(&e, &[dead[0].clone(), outside.clone()]).is_err());
        // The failed run rolled back: the first link is restored.
        assert!(dead[0].symlink_metadata().is_ok());
        assert!(outside.symlink_metadata().is_ok());
        assert!(remove_broken_links(&e, &[working]).is_err());
    }

    #[test]
    fn refuses_paths_outside_skill_folders() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        let outside = home.path().join("Documents");
        std::fs::create_dir_all(&outside).expect("mkdir");
        let mut b = Backup::new(&e, "fix", "x").expect("backup");
        assert!(matches!(b.stash(&outside), Err(Error::PathEscape { .. })));
        assert!(outside.exists());
        assert!(undo(&e, "../etc").is_err());
    }

    #[test]
    fn edit_validates_backs_up_and_undoes() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        install(&e, "acme/skills", &files("v1"), &agents(&["claude-code"])).expect("install");
        let skill = scan_scope(&e, &Scope::Global).skills.remove(0);
        let md = home.path().join(".agents/skills/pdf/SKILL.md");
        let original = std::fs::read_to_string(&md).expect("read");

        // Renames and broken frontmatter are refused, and nothing changes.
        assert!(edit_skill_md(&e, &skill, "---\nname: other\ndescription: x\n---\n").is_err());
        assert!(edit_skill_md(&e, &skill, "no frontmatter").is_err());
        assert_eq!(std::fs::read_to_string(&md).expect("read"), original);

        let edited = "---\nname: pdf\ndescription: Edited. Use when testing.\n---\n# Mine\n";
        let out = edit_skill_md(&e, &skill, edited).expect("edit");
        assert_eq!(std::fs::read_to_string(&md).expect("read"), edited);
        // Other files are untouched.
        assert!(home
            .path()
            .join(".agents/skills/pdf/references/forms.md")
            .is_file());
        // The edit now counts as a local change.
        let local =
            crate::files::read_skill_files(&home.path().join(".agents/skills/pdf")).expect("read");
        let base = load_baselines(&e).get("pdf").cloned();
        assert_eq!(
            compare(&local, &files("v1"), base.as_deref()),
            UpdateState::EditedLocally
        );

        undo(&e, &out.backup_id).expect("undo");
        assert_eq!(std::fs::read_to_string(&md).expect("read"), original);
        assert!(home
            .path()
            .join(".claude/skills/pdf")
            .symlink_metadata()
            .is_ok());
    }

    #[test]
    fn visibility_edits_only_skill_overrides_and_undoes() {
        let home = tempfile::tempdir().expect("tempdir");
        let project = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        let claude = home.path().join(".claude");
        std::fs::create_dir_all(&claude).expect("mkdir");
        let user = claude.join("settings.json");
        let before = "{\n  \"model\": \"x\",\n  \"skillOverrides\": {\n    \"old\": \"off\"\n  },\n  \"env\": {}\n}\n";
        std::fs::write(&user, before).expect("write");
        std::fs::write(
            home.path().join(".claude.json"),
            serde_json::json!({"projects": {project.path().to_string_lossy(): {}}}).to_string(),
        )
        .expect("write");

        // For every project: other keys and their order stay.
        let out = set_visibility(
            &e,
            None,
            &[
                ("lint".into(), Visibility::NameOnly),
                ("old".into(), Visibility::On),
            ],
            "2 skills",
        )
        .expect("set");
        assert_eq!(
            std::fs::read_to_string(&user).expect("read"),
            "{\n  \"model\": \"x\",\n  \"skillOverrides\": {\n    \"lint\": \"name-only\"\n  },\n  \"env\": {}\n}\n"
        );
        assert_eq!(undo(&e, &out.backup_id).expect("undo"), "2 skills");
        assert_eq!(std::fs::read_to_string(&user).expect("read"), before);

        // For one project: a new local file; "on" is spelled out because the
        // user's settings turn the skill off.
        let local = project.path().join(".claude").join("settings.local.json");
        let out = set_visibility(
            &e,
            Some(project.path()),
            &[
                ("old".into(), Visibility::On),
                ("lint".into(), Visibility::Off),
            ],
            "2 skills",
        )
        .expect("set");
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&local).expect("read")).expect("json");
        assert_eq!(
            json,
            serde_json::json!({"skillOverrides": {"old": "on", "lint": "off"}})
        );
        undo(&e, &out.backup_id).expect("undo");
        assert!(!local.exists());

        // Removing the last entry removes the key.
        set_visibility(&e, None, &[("old".into(), Visibility::On)], "old").expect("set");
        assert!(!std::fs::read_to_string(&user)
            .expect("read")
            .contains("skillOverrides"));
    }

    #[test]
    fn visibility_refuses_unknown_projects_and_unreadable_settings() {
        let home = tempfile::tempdir().expect("tempdir");
        let stranger = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        let change = [("lint".to_owned(), Visibility::Off)];
        assert!(set_visibility(&e, Some(stranger.path()), &change, "lint").is_err());
        assert!(!stranger.path().join(".claude").exists());

        let claude = home.path().join(".claude");
        std::fs::create_dir_all(&claude).expect("mkdir");
        for broken in ["{ not json", "[]", "{\"skillOverrides\": 3}"] {
            std::fs::write(claude.join("settings.json"), broken).expect("write");
            assert!(set_visibility(&e, None, &change, "lint").is_err());
            assert_eq!(
                std::fs::read_to_string(claude.join("settings.json")).expect("read"),
                broken
            );
        }
        assert!(list_backups(&e).is_empty());
    }

    #[test]
    fn repo_install_is_recorded_like_the_cli_and_local_one_is_not() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        let origin = Origin {
            source: "o/r".into(),
            git_ref: Some("dev".into()),
            skill_path: Some("skills/pdf/SKILL.md".into()),
            folder_hash: "abc123".into(),
        };
        let out = install_from(&e, &origin, &named("pdf", "1"), &[]).expect("install");
        let lock = read_global(&e)
            .expect("lock")
            .into_writable()
            .expect("lock");
        let entry = lock.skills.get("pdf").expect("entry");
        assert_eq!(entry.source, "o/r");
        assert_eq!(entry.source_type, "github");
        assert_eq!(entry.source_url, "https://github.com/o/r.git");
        assert_eq!(entry.git_ref.as_deref(), Some("dev"));
        assert_eq!(entry.skill_path.as_deref(), Some("skills/pdf/SKILL.md"));
        assert_eq!(entry.skill_folder_hash, "abc123");

        // A skills.sh update keeps the recorded path.
        install(&e, "o/r", &named("pdf", "2"), &[]).expect("update");
        let lock = read_global(&e)
            .expect("lock")
            .into_writable()
            .expect("lock");
        let entry = lock.skills.get("pdf").expect("entry");
        assert_eq!(entry.skill_path.as_deref(), Some("skills/pdf/SKILL.md"));
        let _ = out;

        // A local folder: files copied, nothing in the lockfile, undone as one.
        let mut local = named("mine", "1");
        local.insert("notes/a.txt".into(), b"hi".to_vec());
        let out = install_local(&e, &local, &[]).expect("local");
        let dir = canonical_skills_dir(&e, &Scope::Global).join("mine");
        assert!(dir.join("notes/a.txt").is_file());
        assert_eq!(lock_names(&e), ["pdf"]);
        assert!(matches!(
            install_local(&e, &local, &[]),
            Err(Error::Refused(_))
        ));
        undo(&e, &out.backup_id).expect("undo");
        assert!(!dir.exists());
        assert_eq!(lock_names(&e), ["pdf"]);
    }

    #[test]
    fn created_skill_is_linked_unlocked_and_undone() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        std::fs::create_dir_all(home.path().join(".claude")).expect("mkdir");
        let md = crate::new_skill::skill_md(
            "release-notes",
            "Writes release notes. Use when preparing a release.",
            "",
        );
        let out = create_in(&e, None, &md, &agents(&["claude-code", "codex"])).expect("create");
        assert_eq!(out.linked, vec!["claude-code", "codex"]);
        let canonical = home.path().join(".agents/skills/release-notes");
        assert_eq!(
            std::fs::read_to_string(canonical.join("SKILL.md")).expect("read"),
            md
        );
        let link = home.path().join(".claude/skills/release-notes");
        assert!(link.symlink_metadata().expect("link").is_symlink());
        assert!(lock_names(&e).is_empty());
        let report = crate::scan::scan_scope(&e, &Scope::Global);
        let skill = report
            .skills
            .iter()
            .find(|s| s.meta.name == "release-notes")
            .expect("scanned");
        assert!(crate::health::name_problem(&skill.meta.name).is_none());

        // An existing skill is never replaced.
        assert!(create_in(&e, None, &md, &[]).is_err());
        assert!(create_in(&e, None, "---\nname: Bad Name\ndescription: x\n---\n", &[]).is_err());

        undo(&e, &out.backup_id).expect("undo");
        assert!(!canonical.exists());
        assert!(link.symlink_metadata().is_err());
    }

    #[test]
    fn global_install_links_agents_that_skip_the_canonical_folder() {
        // Antigravity reads .agents/skills in projects, but globally only
        // ~/.gemini/config/skills; Jazz is the other way round.
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        let out = install(
            &e,
            "acme/skills",
            &files("v1"),
            &agents(&["antigravity", "jazz", "codex"]),
        )
        .expect("install");
        assert_eq!(out.linked, vec!["antigravity", "jazz", "codex"]);
        let link = home.path().join(".gemini/config/skills/pdf");
        assert!(link.symlink_metadata().expect("link").is_symlink());
        assert!(link.join("SKILL.md").is_file());
        assert!(!home.path().join(".jazz").exists());
    }

    /// A home whose Claude Code knows one project, which has a `.claude`
    /// folder but no `.trae` one.
    fn known_project() -> (tempfile::TempDir, tempfile::TempDir, Env) {
        let home = tempfile::tempdir().expect("tempdir");
        let project = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(project.path().join(".claude")).expect("mkdir");
        std::fs::write(
            home.path().join(".claude.json"),
            serde_json::json!({"projects": {project.path().to_string_lossy(): {}}}).to_string(),
        )
        .expect("write");
        let e = env(home.path());
        (home, project, e)
    }

    #[test]
    fn project_install_matches_the_cli_and_undoes() {
        let (home, project, e) = known_project();
        let dir = project.path();
        let out = install_in(
            &e,
            Some(dir),
            "acme/skills",
            &files("v1"),
            &agents(&["claude-code", "codex", "trae"]),
        )
        .expect("install");
        // Trae's folder isn't in the project, so like the CLI no link.
        assert_eq!(out.linked, vec!["claude-code", "codex"]);
        assert!(!dir.join(".trae").exists());

        let canonical = dir.join(".agents/skills/pdf");
        assert!(canonical.join("references/forms.md").is_file());
        let link = dir.join(".claude/skills/pdf");
        assert_eq!(
            std::fs::read_link(&link).expect("link"),
            PathBuf::from("../../.agents/skills/pdf")
        );
        assert!(link.join("SKILL.md").is_file());
        // Exactly what `skills add acme/skills` writes; the hash is the CLI's
        // hashSkillFiles() of these files.
        assert_eq!(
            std::fs::read_to_string(dir.join("skills-lock.json")).expect("lock"),
            "{\n  \"skills\": {\n    \"pdf\": {\n      \"computedHash\": \"3b17eee1aca049b351e21e01be26c7157285319164cd5c400a2600fca70dd1d2\",\n      \"source\": \"acme/skills\",\n      \"sourceType\": \"github\"\n    }\n  },\n  \"version\": 2\n}\n"
        );
        // Nothing global changed.
        assert!(!home.path().join(".agents").exists());
        assert!(load_baselines(&e).is_empty());
        let report = scan_scope(&e, &Scope::Project(dir.to_path_buf()));
        assert_eq!(report.skills.len(), 1);

        undo(&e, &out.backup_id).expect("undo");
        assert!(!canonical.exists());
        assert!(link.symlink_metadata().is_err());
        assert!(!dir.join("skills-lock.json").exists());
    }

    #[test]
    fn project_update_and_remove_back_up_and_undo() {
        let (_home, project, e) = known_project();
        let dir = project.path();
        let lock = dir.join("skills-lock.json");
        let claude = agents(&["claude-code"]);
        install_in(&e, Some(dir), "acme/skills", &files("v1"), &claude).expect("v1");
        let v1_lock = std::fs::read_to_string(&lock).expect("lock");

        let up = install_in(&e, Some(dir), "acme/skills", &files("v2"), &claude).expect("v2");
        let forms = dir.join(".agents/skills/pdf/references/forms.md");
        assert_eq!(std::fs::read_to_string(&forms).expect("read"), "v2");
        assert_ne!(std::fs::read_to_string(&lock).expect("lock"), v1_lock);
        undo(&e, &up.backup_id).expect("undo update");
        assert_eq!(std::fs::read_to_string(&forms).expect("read"), "v1");
        assert_eq!(std::fs::read_to_string(&lock).expect("lock"), v1_lock);

        let scope = Scope::Project(dir.to_path_buf());
        let skill = scan_scope(&e, &scope).skills.remove(0);
        let gone = remove(&e, &skill).expect("remove");
        assert!(scan_scope(&e, &scope).skills.is_empty());
        assert!(dir.join(".claude/skills/pdf").symlink_metadata().is_err());
        assert_eq!(
            std::fs::read_to_string(&lock).expect("lock"),
            "{\n  \"skills\": {},\n  \"version\": 2\n}\n"
        );
        undo(&e, &gone.backup_id).expect("undo remove");
        assert_eq!(scan_scope(&e, &scope).skills.len(), 1);
        assert!(dir.join(".claude/skills/pdf/SKILL.md").is_file());
        assert_eq!(std::fs::read_to_string(&lock).expect("lock"), v1_lock);
    }

    #[test]
    fn project_lock_that_fails_to_parse_is_never_overwritten() {
        let (_home, project, e) = known_project();
        let dir = project.path();
        let claude = agents(&["claude-code"]);
        install_in(&e, Some(dir), "acme/skills", &files("v1"), &claude).expect("v1");
        let skill = scan_scope(&e, &Scope::Project(dir.to_path_buf()))
            .skills
            .remove(0);

        let lock = dir.join("skills-lock.json");
        for broken in [
            "{ not json",
            "{\"version\": 2}",
            "{\n<<<<<<< HEAD\n\"version\": 2\n=======\n>>>>>>> b\n}",
        ] {
            std::fs::write(&lock, broken).expect("write");
            assert!(install_in(&e, Some(dir), "acme/skills", &files("v2"), &claude).is_err());
            assert!(remove(&e, &skill).is_err());
            assert_eq!(std::fs::read_to_string(&lock).expect("read"), broken);
            let forms = dir.join(".agents/skills/pdf/references/forms.md");
            assert_eq!(std::fs::read_to_string(forms).expect("read"), "v1");
        }

        // A newer CLI's lock is left as it is, with a note.
        let newer = "{\"version\": 9, \"skills\": {}}";
        std::fs::write(&lock, newer).expect("write");
        let out = install_in(&e, Some(dir), "acme/skills", &files("v2"), &claude).expect("v2");
        assert!(out.note.is_some());
        assert_eq!(std::fs::read_to_string(&lock).expect("read"), newer);
    }

    #[test]
    fn project_installs_need_a_known_project() {
        let (_home, _project, e) = known_project();
        let stranger = tempfile::tempdir().expect("tempdir");
        let err = install_in(
            &e,
            Some(stranger.path()),
            "acme/skills",
            &files("v1"),
            &agents(&["claude-code"]),
        );
        assert!(matches!(err, Err(Error::Refused(_))));
        assert!(!stranger.path().join(".agents").exists());
        assert!(list_backups(&e).is_empty());
    }

    #[test]
    fn version_1_project_lock_is_upgraded_like_the_cli() {
        let (_home, project, e) = known_project();
        let dir = project.path();
        // A skill the old CLI installed, with its version 1 hash.
        let old = dir.join(".agents/skills/old");
        std::fs::create_dir_all(&old).expect("mkdir");
        std::fs::write(
            old.join("SKILL.md"),
            "---\nname: old\ndescription: Old one. Use for old things.\n---\n",
        )
        .expect("write");
        let legacy = crate::files::legacy_lock_hash(&old).expect("hash");
        std::fs::write(
            dir.join("skills-lock.json"),
            serde_json::json!({"version": 1, "skills": {
                "old": {"source": "o/r", "sourceType": "github", "computedHash": legacy},
                "edited": {"source": "o/r", "sourceType": "github", "computedHash": "stale"}
            }})
            .to_string(),
        )
        .expect("write");

        install_in(&e, Some(dir), "acme/skills", &files("v1"), &agents(&[])).expect("install");
        let crate::lock::LockState::Loaded(lock) = read_local(dir).expect("read") else {
            panic!("expected a lock");
        };
        assert_eq!(lock.version, 2);
        let files_of_old = crate::files::read_skill_files(&old).expect("read");
        assert_eq!(lock.skills["old"].computed_hash, lock_hash(&files_of_old));
        assert_eq!(lock.skills["edited"].computed_hash, "");
        assert_eq!(lock.skills["pdf"].source, "acme/skills");
    }

    #[test]
    fn compare_uses_baseline() {
        let (v1, v2) = (files("v1"), files("v2"));
        let base = content_hash(&v1);
        assert_eq!(compare(&v1, &v1, None), UpdateState::UpToDate);
        assert_eq!(compare(&v1, &v2, None), UpdateState::Differs);
        assert_eq!(compare(&v1, &v2, Some(&base)), UpdateState::UpdateAvailable);
        assert_eq!(compare(&v2, &v1, Some(&base)), UpdateState::EditedLocally);
        assert_eq!(
            compare(&files("x"), &v2, Some(&base)),
            UpdateState::Diverged
        );
    }
}
