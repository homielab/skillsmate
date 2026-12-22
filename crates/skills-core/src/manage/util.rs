//! Shared by the operations: lockfile entries, path checks, links and
//! folder moves.

use crate::agents::{canonical_skills_dir, Agent};
use crate::env::{Env, Scope};
use crate::error::{Error, Result};
use crate::lock::{
    local_lock_path, read_global, read_local, read_local_writable, write_global, write_local,
    GlobalLock, GlobalLockEntry, LocalLockEntry,
};
use crate::projects::known_projects;
use std::path::{Path, PathBuf};

use super::backup::{Backup, Manifest};

/// Applies `change` to the skill's global lock entry when the lock is safely
/// writable, recording the previous entry in the backup. Returns a note for
/// the user when it couldn't write.
pub(super) fn update_lock(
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
pub(super) fn update_local_lock(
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
pub(super) fn remove_empty_local_lock(project: &Path) -> Result<()> {
    if let crate::lock::LockState::Loaded(lock) = read_local(project)? {
        if lock.skills.is_empty() {
            let path = local_lock_path(project);
            std::fs::remove_file(&path).map_err(|e| Error::io(&path, e))?;
        }
    }
    Ok(())
}

pub(super) fn scope_of(project: Option<&Path>) -> Scope {
    project.map_or(Scope::Global, |p| Scope::Project(p.to_path_buf()))
}

/// Refuses a project folder that Claude Code or Codex didn't open.
pub(super) fn ensure_known_project(env: &Env, dir: &Path) -> Result<()> {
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
pub(super) fn project_root_exists(project: &Path, agent_dir: &Path) -> bool {
    agent_dir
        .strip_prefix(project)
        .ok()
        .and_then(|rel| rel.components().next())
        .is_some_and(|first| project.join(first).is_dir())
}

/// Every folder SkillsMate may change: the canonical skills folder and each
/// agent's skills folder, global ones or, for a project, the project's.
pub(super) fn managed_roots(env: &Env, project: Option<&Path>) -> Vec<PathBuf> {
    let scope = scope_of(project);
    let mut roots = vec![canonical_skills_dir(env, &scope)];
    for agent in Agent::all() {
        roots.extend(agent.skills_dir(env, &scope));
        roots.extend(agent.other_dirs(env, &scope));
    }
    roots
}

/// Refuses paths that aren't a direct child of a managed skills folder.
pub(super) fn ensure_managed(env: &Env, project: Option<&Path>, path: &Path) -> Result<()> {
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

/// One path component, so it can't lead out of the folder it is joined to.
pub(super) fn is_plain_name(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    matches!(parts.next(), Some(std::path::Component::Normal(_))) && parts.next().is_none()
}

/// Checks everything a backup would move, delete or put back, before any of
/// it is touched: a manifest that was tampered with, or a stored copy that is
/// gone from the backup folder `dir`, changes nothing.
pub(super) fn ensure_manifest(env: &Env, dir: &Path, m: &Manifest) -> Result<()> {
    let project = m.project.as_deref();
    for path in &m.created {
        ensure_managed(env, project, path)?;
    }
    for item in &m.items {
        ensure_managed(env, project, &item.original)?;
        let whole = match (item.kind.as_str(), &item.target, &item.stored) {
            ("symlink", Some(_), _) => true,
            ("dir", _, Some(stored)) => is_plain_name(stored) && dir.join(stored).is_dir(),
            _ => false,
        };
        if !whole {
            return Err(Error::Parse("corrupt backup manifest".into()));
        }
    }
    Ok(())
}

/// Whether `link` is a link that resolves to `target`.
pub(super) fn is_link_to(link: &Path, target: &Path) -> bool {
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
pub(super) fn link_dir_relative(target: &Path, link: &Path) -> Result<()> {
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
pub(super) fn relative_path(from: &Path, to: &Path) -> Option<PathBuf> {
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
pub(super) fn link_dir(target: &Path, link: &Path) -> Result<()> {
    match link_raw(target, link) {
        Ok(()) => Ok(()),
        Err(_) if cfg!(windows) => copy_dir(target, link),
        Err(e) => Err(e),
    }
}

#[cfg(unix)]
pub(super) fn link_raw(target: &Path, link: &Path) -> Result<()> {
    std::os::unix::fs::symlink(target, link).map_err(|e| Error::io(link, e))
}

#[cfg(windows)]
pub(super) fn link_raw(target: &Path, link: &Path) -> Result<()> {
    std::os::windows::fs::symlink_dir(target, link).map_err(|e| Error::io(link, e))
}

/// Removes a link (or a plain file), never what it points to. Windows removes
/// a link to a folder like a folder, and refuses to remove it like a file.
pub(super) fn remove_link(path: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt;
        let meta = path.symlink_metadata().map_err(|e| Error::io(path, e))?;
        if meta.file_type().is_symlink_dir() {
            return std::fs::remove_dir(path).map_err(|e| Error::io(path, e));
        }
    }
    std::fs::remove_file(path).map_err(|e| Error::io(path, e))
}

/// Moves a folder, copying across filesystems when a rename can't. A copy
/// that is whole while the original couldn't be removed entirely is an error
/// here; [`move_dir_or_copy`] tells that case apart.
pub(super) fn move_dir(from: &Path, to: &Path) -> Result<()> {
    match move_dir_or_copy(from, to)? {
        None => Ok(()),
        Some(left) => Err(left),
    }
}

/// Like [`move_dir`], for callers that must not lose track of the copy.
/// `Ok(Some(error))`: `to` holds a whole copy, but `from` couldn't be removed
/// entirely, so part of it is still there and `to` may be the only whole one.
/// `Err`: nothing was moved.
pub(super) fn move_dir_or_copy(from: &Path, to: &Path) -> Result<Option<Error>> {
    #[cfg(test)]
    let renamed = match test_volume::get() {
        test_volume::Volume::Same => std::fs::rename(from, to),
        _ => Err(std::io::ErrorKind::CrossesDevices.into()),
    };
    #[cfg(not(test))]
    let renamed = std::fs::rename(from, to);
    match renamed {
        Ok(()) => Ok(None),
        Err(e) if e.kind() == std::io::ErrorKind::CrossesDevices => {
            // The original goes only once the copy is whole.
            if let Err(e) = copy_dir(from, to) {
                let _ = std::fs::remove_dir_all(to);
                return Err(e);
            }
            Ok(remove_moved(from).err().map(|e| Error::io(from, e)))
        }
        Err(e) => Err(Error::io(from, e)),
    }
}

fn remove_moved(from: &Path) -> std::io::Result<()> {
    #[cfg(test)]
    if test_volume::get() == test_volume::Volume::OtherAndBusy {
        return test_volume::remove_part(from);
    }
    std::fs::remove_dir_all(from)
}

/// Copies a folder with everything in it. A link inside is copied as a link
/// to the same target, never followed. Anything that can't be read or copied
/// is an error, so a copy is whole or it failed; what was copied until then
/// is left for the caller to remove.
pub(super) fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to).map_err(|e| Error::io(to, e))?;
    for entry in std::fs::read_dir(from).map_err(|e| Error::io(from, e))? {
        let entry = entry.map_err(|e| Error::io(from, e))?;
        let src = entry.path();
        let dst = to.join(entry.file_name());
        let meta = src.symlink_metadata().map_err(|e| Error::io(&src, e))?;
        if meta.file_type().is_symlink() {
            copy_link(&src, &dst)?;
        } else if meta.is_dir() {
            copy_dir(&src, &dst)?;
        } else if meta.is_file() {
            std::fs::copy(&src, &dst).map_err(|e| Error::io(&src, e))?;
        } else {
            return Err(Error::Refused(format!(
                "{} is not a file, a folder or a link, so it can't be copied.",
                src.display()
            )));
        }
    }
    Ok(())
}

/// Makes `dst` a link to whatever the link `src` points to.
fn copy_link(src: &Path, dst: &Path) -> Result<()> {
    let target = std::fs::read_link(src).map_err(|e| Error::io(src, e))?;
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(&target, dst);
    // Windows has one kind of link for folders and one for files.
    #[cfg(windows)]
    let made = if src.is_dir() {
        std::os::windows::fs::symlink_dir(&target, dst)
    } else {
        std::os::windows::fs::symlink_file(&target, dst)
    };
    made.map_err(|e| Error::io(dst, e))
}

/// Copies the folder `from` to `to`, which must not exist: into a temporary
/// folder beside it first, moved into place in one step. A copy that fails
/// leaves nothing at `to` or beside it.
pub(super) fn copy_dir_into_place(from: &Path, to: &Path) -> Result<()> {
    let parent = to
        .parent()
        .ok_or_else(|| Error::Parse("invalid target".into()))?;
    let tmp = tempfile::Builder::new()
        .prefix(".skillsmate-")
        .tempdir_in(parent)
        .map_err(|e| Error::io(parent, e))?;
    copy_dir(from, tmp.path())?;
    let tmp_path = tmp.keep();
    std::fs::rename(&tmp_path, to).map_err(|e| {
        let _ = std::fs::remove_dir_all(&tmp_path);
        Error::io(to, e)
    })
}

/// Lets a test move folders as if to another disk, which a temporary folder
/// can't offer. Per thread, so tests running side by side don't see it.
#[cfg(test)]
pub(super) mod test_volume {
    use std::cell::Cell;
    use std::path::Path;

    #[derive(Clone, Copy, PartialEq)]
    pub(in crate::manage) enum Volume {
        Same,
        /// Every move copies, then removes the original.
        Other,
        /// As `Other`, and the original can only be removed in part.
        OtherAndBusy,
    }

    thread_local! {
        static VOLUME: Cell<Volume> = const { Cell::new(Volume::Same) };
    }

    pub(super) fn get() -> Volume {
        VOLUME.with(Cell::get)
    }

    pub(in crate::manage) fn set(volume: Volume) {
        VOLUME.with(|v| v.set(volume));
    }

    /// Removes the files directly in `from` and fails, like a removal that
    /// meets a locked file further down.
    pub(super) fn remove_part(from: &Path) -> std::io::Result<()> {
        for entry in std::fs::read_dir(from)?.flatten() {
            if !entry.path().is_dir() {
                std::fs::remove_file(entry.path())?;
            }
        }
        Err(std::io::ErrorKind::PermissionDenied.into())
    }
}
