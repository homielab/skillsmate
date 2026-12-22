//! Undoing an operation from its backup.

use crate::env::Env;
use crate::error::{Error, Result};
use crate::lock::{GlobalLockEntry, LocalLockEntry};
use std::path::Path;

use super::backup::{backups_dir, read_manifest, Backup};
use super::batch::{undo_batch, BATCH_ACTION};
use super::update::set_baseline;
use super::util::{
    copy_dir, ensure_known_project, ensure_managed, link_raw, move_dir, remove_empty_local_lock,
    update_local_lock, update_lock,
};
use super::visibility::{undo_settings, SETTINGS_ACTION};

/// Reverses an operation from its backup. Returns the skill name, or for a
/// batch "N skills".
pub fn undo(env: &Env, backup_id: &str) -> Result<String> {
    if backup_id.contains(['/', '\\']) || backup_id.contains("..") {
        return Err(Error::Parse("invalid backup id".into()));
    }
    undo_dir(env, &backups_dir(env).join(backup_id))
}

pub(super) fn undo_dir(env: &Env, dir: &Path) -> Result<String> {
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
