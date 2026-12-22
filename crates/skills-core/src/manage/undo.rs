//! Undoing an operation from its backup.

use crate::env::Env;
use crate::error::{Error, Result};
use crate::lock::{read_global, read_local, GlobalLockEntry, LocalLockEntry};
use std::path::Path;

use super::backup::{
    backups_dir, discard, prune_backups, read_manifest, save_manifest, Backup, Item, Manifest,
};
use super::batch::{undo_batch, BATCH_ACTION};
use super::update::{load_baselines, set_baseline};
use super::util::{
    copy_dir, ensure_known_project, ensure_managed, ensure_manifest, link_raw, move_dir_or_copy,
    remove_empty_local_lock, remove_link, update_local_lock, update_lock,
};
use super::visibility::{undo_settings, SETTINGS_ACTION};

/// The backup an undo leaves: what it took away, so changes made after the
/// undone operation can still be restored.
pub(super) const UNDO_ACTION: &str = "undo";

/// Asks an undo to save what it takes away in a new backup.
#[derive(Clone, Copy, Default)]
pub(super) struct Keep<'a> {
    /// Set on every backup it leaves, when they belong together.
    pub(super) group: Option<&'a str>,
}

/// Reverses an operation from its backup. Returns the skill name, or for a
/// batch "N skills". A skill folder the undo takes away goes into a new
/// backup first, as it is now.
pub fn undo(env: &Env, backup_id: &str) -> Result<String> {
    if backup_id.contains(['/', '\\']) || backup_id.contains("..") {
        return Err(Error::Parse("invalid backup id".into()));
    }
    let result = undo_dir(
        env,
        &backups_dir(env).join(backup_id),
        Some(Keep::default()),
    );
    // Also after a failure: it may have left backups of what it took away.
    prune_backups(env);
    result
}

/// Whether the backup of one operation in `dir` can be undone as things are
/// now. Changes nothing, so a batch can look at every part before it starts.
pub(super) fn check_undo(env: &Env, dir: &Path) -> Result<()> {
    let m = read_manifest(dir)?;
    let project = m.project.as_deref();
    if let Some(p) = project {
        ensure_known_project(env, p)?;
    }
    if m.action == BATCH_ACTION || m.action == SETTINGS_ACTION {
        return Ok(());
    }
    ensure_manifest(env, dir, &m)?;
    // An edit of a linked skill is put back inside the folder that is there.
    if m.action != "edit" {
        for item in &m.items {
            let there = item.original.symlink_metadata().is_ok();
            if there && !m.created.contains(&item.original) {
                return Err(Error::Parse(format!(
                    "can't restore {}: something is already there",
                    item.original.display()
                )));
            }
        }
    }
    if m.lock_touched {
        match project {
            Some(p) => drop(read_local(p)?),
            None => drop(read_global(env)?),
        }
    }
    Ok(())
}

/// `keep` = save the folders this removes in a new backup; `None` for the
/// rollback of an operation that failed, whose folders are half-done work.
pub(super) fn undo_dir(env: &Env, dir: &Path, keep: Option<Keep<'_>>) -> Result<String> {
    undo_manifest(env, dir, read_manifest(dir)?, keep)
}

/// [`undo_dir`] with the manifest given, for a backup whose manifest on disk
/// may be behind.
pub(super) fn undo_manifest(
    env: &Env,
    dir: &Path,
    mut m: Manifest,
    keep: Option<Keep<'_>>,
) -> Result<String> {
    if m.action == BATCH_ACTION {
        return undo_batch(env, dir, m, keep);
    }

    let project = m.project.as_deref();
    if let Some(p) = project {
        ensure_known_project(env, p)?;
    }

    if m.action == SETTINGS_ACTION {
        undo_settings(env, dir, &m)?;
        let _ = discard(dir);
        return Ok(m.skill);
    }

    ensure_manifest(env, dir, &m)?;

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
                undo_linked_edit(env, &m, item, &real, &stored, keep)?;
                let _ = discard(dir);
                return Ok(m.skill);
            }
        }
    }

    let mut saved = match keep {
        Some(keep) => Some(new_backup(env, &m, UNDO_ACTION, keep)?),
        None => None,
    };
    let mut back = 0;
    let result = undo_items(env, dir, &m, &mut saved, &mut back);
    // The new backup stays when it holds a folder, also after a failure:
    // that folder is nowhere else now. Each was recorded before it moved.
    if let Some(saved) = saved {
        if saved.m.items.iter().any(|i| i.kind == "dir") {
            let _ = saved.save();
        } else {
            let _ = discard(&saved.dir);
        }
    }
    if let Err(e) = result {
        // What is back at its place is no longer in the backup: the backup
        // stays, listing what it still holds, so the rest can be undone or
        // restored. What the operation created is gone by then.
        if back > 0 {
            m.items.truncate(m.items.len() - back);
            m.created.clear();
            let _ = save_manifest(dir, &m);
        }
        return Err(e);
    }
    let _ = discard(dir);
    Ok(m.skill)
}

fn new_backup<'a>(env: &'a Env, m: &Manifest, action: &str, keep: Keep<'_>) -> Result<Backup<'a>> {
    let mut saved = Backup::new_in(env, m.project.as_deref(), action, &m.skill)?;
    saved.m.group = keep.group.map(str::to_owned);
    Ok(saved)
}

/// Puts the stored copy of a linked skill back in place of the folder's
/// contents. The contents as they are now go into a backup of their own (an
/// edit's, so undoing it works on the linked folder too).
fn undo_linked_edit(
    env: &Env,
    m: &Manifest,
    item: &Item,
    real: &Path,
    stored: &Path,
    keep: Option<Keep<'_>>,
) -> Result<()> {
    let restored = real.with_extension("skillsmate-restore");
    let _ = std::fs::remove_dir_all(&restored);
    if let Err(e) = copy_dir(stored, &restored) {
        let _ = std::fs::remove_dir_all(&restored);
        return Err(e);
    }
    let Some(keep) = keep else {
        if let Err(e) = std::fs::remove_dir_all(real) {
            let _ = std::fs::remove_dir_all(&restored);
            return Err(Error::io(real, e));
        }
        return std::fs::rename(&restored, real).map_err(|e| Error::io(real, e));
    };
    let mut saved = new_backup(env, m, "edit", keep)?;
    let name = "item-0".to_owned();
    // Recorded before the folder moves: from then on the new backup may
    // hold the only whole copy, and it stays.
    saved.m.items.push(Item {
        original: item.original.clone(),
        kind: "dir".into(),
        target: None,
        stored: Some(name.clone()),
    });
    saved.m.created.push(item.original.clone());
    let moved = saved
        .save()
        .and_then(|()| move_dir_or_copy(real, &saved.dir.join(&name)));
    match moved {
        Ok(None) => std::fs::rename(&restored, real).map_err(|e| Error::io(real, e)),
        Ok(Some(left)) => {
            let _ = std::fs::remove_dir_all(&restored);
            Err(left)
        }
        Err(e) => {
            // Nothing moved.
            let _ = discard(&saved.dir);
            let _ = std::fs::remove_dir_all(&restored);
            Err(e)
        }
    }
}

/// Removes what the operation created, puts back what it moved away, then
/// the lock entry and baseline. With `saved`, what is removed goes into that
/// backup, which becomes the way back to the state before this undo. `back`
/// counts the items put back, the last of the manifest first.
fn undo_items<'a>(
    env: &'a Env,
    dir: &Path,
    m: &Manifest,
    saved: &mut Option<Backup<'a>>,
    back: &mut usize,
) -> Result<()> {
    let project = m.project.as_deref();
    // Remove what the operation created, newest first.
    for path in m.created.iter().rev() {
        let Ok(meta) = path.symlink_metadata() else {
            continue;
        };
        let (link, folder) = (meta.file_type().is_symlink(), meta.is_dir());
        match saved {
            Some(saved) if link || folder => saved.stash(path)?,
            _ if link || meta.is_file() => remove_link(path)?,
            _ if folder => std::fs::remove_dir_all(path).map_err(|e| Error::io(path, e))?,
            _ => {}
        }
    }
    // Put back what it moved away, oldest last so nested order is preserved.
    for item in m.items.iter().rev() {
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
            // Whole at its place is what counts; what couldn't be removed
            // from the backup goes with the backup, which is unlisted first.
            ("dir", _, Some(stored)) => {
                move_dir_or_copy(&dir.join(stored), &item.original)?;
            }
            _ => return Err(Error::Parse("corrupt backup manifest".into())),
        }
        *back += 1;
        if let Some(saved) = saved {
            saved.created(&item.original)?;
        }
    }
    // The lock entry as it is now is recorded in `saved`; without one, in a
    // stand-in that already holds the old manifest's.
    let mut stand_in = Backup {
        env,
        dir: dir.to_path_buf(),
        m: m.clone(),
    };
    if m.lock_touched {
        let b = saved.as_mut().unwrap_or(&mut stand_in);
        match project {
            Some(p) => {
                let before: Option<LocalLockEntry> = m
                    .lock_before
                    .clone()
                    .and_then(|v| serde_json::from_value(v).ok());
                update_local_lock(p, b, &m.skill, |_| before.clone())?;
                if m.lock_created {
                    remove_empty_local_lock(p)?;
                }
            }
            None => {
                let before: Option<GlobalLockEntry> = m
                    .lock_before
                    .clone()
                    .and_then(|v| serde_json::from_value(v).ok());
                update_lock(env, b, &m.skill, |_| before.clone())?;
            }
        }
    }
    if project.is_none() {
        if let Some(saved) = saved {
            saved.m.baseline_before = load_baselines(env).get(&m.skill).cloned();
            saved.save()?;
        }
        set_baseline(env, &m.skill, m.baseline_before.clone())?;
    }
    Ok(())
}
