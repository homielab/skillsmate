//! Installing, updating and creating skills, globally or in a project.

use crate::agents::{canonical_skills_dir, Agent, AgentId};
use crate::env::{join_rel, Env, Scope};
use crate::error::{Error, Result};
use crate::files::{content_hash, lock_hash, validate_snapshot_path, FileMap};
use crate::lock::{read_global, read_local, GlobalLockEntry, LocalLockEntry};
use crate::sanitize::sanitize_name;
use crate::skill_md;
use crate::stats::now_iso;
use serde_json::Map;
use std::path::{Path, PathBuf};

use super::backup::{Backup, Outcome};
use super::remove::keep_baseline;
use super::update::set_baseline;
use super::util::{
    ensure_known_project, is_link_to, link_dir, link_dir_relative, project_root_exists, scope_of,
    update_local_lock, update_lock,
};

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
    pub(super) fn listed(source: &str) -> Self {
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
    install_origin(env, None, origin, files, agents, false)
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
    install_origin(env, project, &Origin::listed(source), files, agents, false)
}

/// Updates an installed skill to its published files, where it is, like the
/// CLI's `skills update`. One that is only there as real folders in agents'
/// own skills folders (`skills add -a <agent>` or `--copy`) keeps them: each
/// gets the new files, and no canonical folder or link is made. Any other is
/// updated like [`install_in`] does, for the `agents` that have it.
pub fn update_in(
    env: &Env,
    project: Option<&Path>,
    source: &str,
    files: &FileMap,
    agents: &[Agent],
) -> Result<Outcome> {
    install_origin(env, project, &Origin::listed(source), files, agents, true)
}

pub(super) fn install_origin(
    env: &Env,
    project: Option<&Path>,
    origin: &Origin,
    files: &FileMap,
    agents: &[Agent],
    update: bool,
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
    let target = base.join(&dir_name);
    let copies = if update && !keeps_canonical(env, project, &meta.name, &target) {
        agent_copies(env, &scope, &base, &dir_name)
    } else {
        Vec::new()
    };

    let action = if !copies.is_empty() || target.symlink_metadata().is_ok() {
        "update"
    } else {
        "install"
    };
    let mut backup = Backup::new_in(env, project, action, &meta.name)?;
    let done = if copies.is_empty() {
        std::fs::create_dir_all(&base)
            .map_err(|e| Error::io(&base, e))
            .and_then(|()| {
                install_steps(
                    env,
                    &mut backup,
                    Some(origin),
                    files,
                    &meta.name,
                    &target,
                    agents,
                )
            })
    } else {
        refresh_copies(env, &mut backup, origin, files, &meta.name, &copies, agents)
    };
    match done {
        Ok((linked, note)) => Ok(backup.outcome(linked, note)),
        Err(e) => {
            backup.rollback();
            Err(e)
        }
    }
}

/// Whether an update of `name` goes to the canonical folder `target`: the
/// skill is installed there and its lock entry doesn't say it was installed
/// as copies. The same test as the CLI's `skills update`.
fn keeps_canonical(env: &Env, project: Option<&Path>, name: &str, target: &Path) -> bool {
    if !target.join(skill_md::SKILL_FILE).is_file() {
        return false;
    }
    let mode = match project {
        Some(dir) => read_local(dir)
            .ok()
            .and_then(|lock| lock.readable())
            .and_then(|lock| lock.skills.get(name)?.install_mode.clone()),
        None => read_global(env)
            .ok()
            .and_then(|lock| lock.readable())
            .and_then(|lock| lock.skills.get(name)?.install_mode.clone()),
    };
    mode.as_deref() != Some(COPY_MODE)
}

/// The lockfile's `installMode` of a skill installed with `--copy`.
const COPY_MODE: &str = "copy";

/// The real folders (not links) named `dir_name` that hold a skill, each
/// once, with the agents that read it: in the agents' own skills folders, and
/// the canonical folder when the skill was installed there as a copy too, as
/// the CLI counts them. Found on disk: `skills add -a <agent>` doesn't always
/// record the install mode.
fn agent_copies(
    env: &Env,
    scope: &Scope,
    base: &Path,
    dir_name: &str,
) -> Vec<(PathBuf, Vec<AgentId>)> {
    let is_copy = |path: &Path| {
        path.symlink_metadata().is_ok_and(|m| m.is_dir())
            && path.join(skill_md::SKILL_FILE).is_file()
    };
    let mut copies: Vec<(PathBuf, Vec<AgentId>)> = Vec::new();
    let canonical = base.join(dir_name);
    if is_copy(&canonical) {
        let readers = Agent::all()
            .filter(|a| a.reads_canonical(scope))
            .map(|a| a.id())
            .collect();
        copies.push((canonical, readers));
    }
    for agent in Agent::all() {
        if agent.reads_canonical(scope) {
            continue;
        }
        let Some(agent_dir) = agent.skills_dir(env, scope) else {
            continue;
        };
        if agent_dir == base {
            continue;
        }
        let path = agent_dir.join(dir_name);
        if let Some((_, ids)) = copies.iter_mut().find(|(p, _)| *p == path) {
            ids.push(agent.id());
            continue;
        }
        if is_copy(&path) {
            copies.push((path, vec![agent.id()]));
        }
    }
    copies
}

/// Replaces each of `copies` with the new files, where it is. Returns the
/// agents among `agents` that read one of them.
fn refresh_copies(
    env: &Env,
    backup: &mut Backup<'_>,
    origin: &Origin,
    files: &FileMap,
    name: &str,
    copies: &[(PathBuf, Vec<AgentId>)],
    agents: &[Agent],
) -> Result<(Vec<AgentId>, Option<String>)> {
    if backup.m.project.is_none() {
        // First, so a rollback puts the same one back.
        keep_baseline(env, backup)?;
    }
    for (copy, _) in copies {
        let staged = stage(files, copy)?;
        backup.stash(copy)?;
        std::fs::rename(staged.keep(), copy).map_err(|e| Error::io(copy, e))?;
        backup.created(copy)?;
    }
    let refreshed = agents
        .iter()
        .map(|a| a.id())
        .filter(|id| copies.iter().any(|(_, ids)| ids.contains(id)))
        .collect();
    let note = record(env, backup, origin, files, name)?;
    Ok((refreshed, note))
}

/// Writes `files` to a new folder next to `target`, ready to be renamed
/// into its place; dropped, it is deleted.
fn stage(files: &FileMap, target: &Path) -> Result<tempfile::TempDir> {
    let base = target
        .parent()
        .ok_or_else(|| Error::Parse("invalid target".into()))?;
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
    Ok(tmp)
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
pub(super) fn install_steps(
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
    if backup.m.project.is_none() {
        // First, so a rollback puts the same one back.
        keep_baseline(env, backup)?;
    }
    // 1. Write the new version next to the target.
    let staged = stage(files, target)?;
    // 2. Move the old version (if any) into the backup, then swap in the new.
    if target.symlink_metadata().is_ok() {
        backup.stash(target)?;
    }
    std::fs::rename(staged.keep(), target).map_err(|e| Error::io(target, e))?;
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
    let note = record(env, backup, origin, files, name)?;
    Ok((linked, note))
}

/// Records the skill like the CLI does, and remembers what was installed.
/// An entry of the same source keeps what the CLI wrote and SkillsMate
/// doesn't set: the install mode, a project's source URL and fields this
/// version doesn't know.
fn record(
    env: &Env,
    backup: &mut Backup<'_>,
    origin: &Origin,
    files: &FileMap,
    name: &str,
) -> Result<Option<String>> {
    let source = origin.source.as_str();
    let path_or = |previous: Option<&String>| origin.skill_path.clone().or(previous.cloned());
    if let Some(dir) = backup.m.project.clone() {
        return update_local_lock(&dir, backup, name, |previous| {
            let same = previous.filter(|p| p.source == source);
            Some(LocalLockEntry {
                source: source.to_owned(),
                source_url: same.and_then(|p| p.source_url.clone()),
                git_ref: origin.git_ref.clone(),
                source_type: "github".into(),
                skill_path: path_or(previous.and_then(|p| p.skill_path.as_ref())),
                computed_hash: lock_hash(files),
                install_mode: same.and_then(|p| p.install_mode.clone()),
                extra: same.map_or_else(Map::new, |p| p.extra.clone()),
            })
        });
    }
    let note = update_lock(env, backup, name, |previous| {
        let now = now_iso();
        let same = previous.filter(|p| p.source == source);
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
            install_mode: same.and_then(|p| p.install_mode.clone()),
            extra: same.map_or_else(Map::new, |p| p.extra.clone()),
        })
    })?;
    set_baseline(env, name, Some(content_hash(files)))?;
    Ok(note)
}

#[cfg(all(test, unix))]
#[path = "install_tests.rs"]
mod tests;
