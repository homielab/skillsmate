//! Restoring a skill from an older backup, and deleting backups.

use crate::env::Env;
use crate::error::{Error, Result};
use crate::lock::{read_local, GlobalLockEntry, LocalLockEntry};
use std::path::PathBuf;

use super::backup::{backups_dir, list_backups, read_manifest, Backup, Manifest, Outcome};
use super::update::{load_baselines, set_baseline};
use super::util::{
    copy_dir, ensure_known_project, ensure_manifest, link_raw, update_local_lock, update_lock,
};

/// Changes to skill folders, whose backup holds what to put back.
pub(super) fn restorable(m: &Manifest) -> bool {
    matches!(
        m.action.as_str(),
        "install" | "update" | "remove" | "restore" | "create"
    )
}

pub(super) fn checked_backup_dir(env: &Env, backup_id: &str) -> Result<PathBuf> {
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
    ensure_manifest(env, &dir, &m)?;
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::env::Scope;
    use crate::manage::install::install;
    use crate::manage::remove::remove;
    use crate::manage::testkit::*;
    use crate::manage::undo::undo;
    use crate::scan::scan_scope;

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
    fn a_tampered_backup_changes_nothing() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        let a = agents(&["claude-code"]);
        install(&e, "acme/skills", &files("v1"), &a).expect("install");
        let id = install(&e, "acme/skills", &files("v2"), &a)
            .expect("v2")
            .backup_id;
        let outside = home.path().join("notes");
        std::fs::create_dir_all(&outside).expect("dir");
        let md = home.path().join(".agents/skills/pdf/references/forms.md");
        let path = backups_dir(&e).join(&id).join("manifest.json");
        let good = std::fs::read_to_string(&path).expect("read");
        let count = list_backups(&e).len();
        for (key, value) in [
            ("created", serde_json::json!([outside])),
            (
                "items",
                serde_json::json!([{"original": outside, "kind": "dir", "stored": "item-0"}]),
            ),
            (
                "items",
                serde_json::json!([{
                    "original": home.path().join(".agents/skills/pdf"),
                    "kind": "dir",
                    "stored": "../../x"
                }]),
            ),
        ] {
            let mut m: serde_json::Value = serde_json::from_str(&good).expect("json");
            m[key] = value;
            std::fs::write(&path, m.to_string()).expect("write");
            assert!(restore(&e, &id).is_err());
            assert!(undo(&e, &id).is_err());
            assert!(outside.is_dir());
            assert_eq!(std::fs::read_to_string(&md).expect("still there"), "v2");
            assert_eq!(list_backups(&e).len(), count, "no backup of a refusal");
        }

        // A stored copy that is gone: what is installed now stays.
        std::fs::write(&path, &good).expect("write");
        std::fs::remove_dir_all(backups_dir(&e).join(&id).join("item-0")).expect("lose it");
        assert!(undo(&e, &id).is_err());
        assert!(restore(&e, &id).is_err());
        assert_eq!(std::fs::read_to_string(&md).expect("still there"), "v2");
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
}
