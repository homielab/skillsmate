//! Restoring a skill from an older backup, and deleting backups.

use crate::env::Env;
use crate::error::{Error, Result};
use crate::lock::{read_local, GlobalLockEntry, LocalLockEntry};
use std::path::PathBuf;

use super::backup::{backups_dir, discard, list_backups, read_manifest, Backup, Manifest, Outcome};
use super::undo::UNDO_ACTION;
use super::update::{load_baselines, set_baseline};
use super::util::{
    copy_dir_into_place, ensure_known_project, ensure_manifest, link_raw, update_local_lock,
    update_lock,
};

/// Changes to skill folders, whose backup holds what to put back. A fix or
/// an agent change counts when it holds a folder: after one that stopped
/// halfway, that copy may be the only whole one.
pub(super) fn restorable(m: &Manifest) -> bool {
    match m.action.as_str() {
        "install" | "update" | "remove" | "restore" | "create" | UNDO_ACTION => true,
        "fix" | "link" | "unlink" => m.items.iter().any(|i| i.kind == "dir"),
        _ => false,
    }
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
        if project.is_none() {
            // Undo and a rollback reset the baseline to this.
            new.m.baseline_before = load_baselines(env).get(&m.skill).cloned();
        }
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
                // Whole or not at all: a copy that fails leaves nothing
                // here for the rollback to trip over.
                ("dir", _, Some(stored)) => {
                    copy_dir_into_place(&dir.join(stored), &item.original)?;
                }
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
    discard(&dir).map_err(|e| Error::io(&dir, e))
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
    use crate::manage::backup::BackupInfo;
    use crate::manage::install::install;
    use crate::manage::remove::remove;
    use crate::manage::testkit::*;
    use crate::manage::undo::undo;
    use crate::scan::scan_scope;
    use std::path::Path;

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

    #[test]
    fn a_copy_keeps_links_and_fails_on_what_it_cant_read() {
        use crate::manage::util::copy_dir;
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().expect("tempdir");
        let from = tmp.path().join("from");
        std::fs::create_dir_all(from.join("sub")).expect("mkdir");
        std::fs::write(from.join("sub/a.md"), "a").expect("write");
        std::os::unix::fs::symlink("sub/a.md", from.join("to-file")).expect("link");
        std::os::unix::fs::symlink("sub", from.join("to-dir")).expect("link");
        std::os::unix::fs::symlink("nowhere", from.join("dangling")).expect("link");

        let to = tmp.path().join("to");
        copy_dir(&from, &to).expect("copy");
        for (link, target) in [
            ("to-file", "sub/a.md"),
            ("to-dir", "sub"),
            ("dangling", "nowhere"),
        ] {
            assert_eq!(
                std::fs::read_link(to.join(link)).expect(link),
                Path::new(target)
            );
        }
        assert_eq!(
            std::fs::read_to_string(to.join("to-file")).expect("read"),
            "a"
        );

        // A file nobody may read stops the copy, except for root, who reads
        // everything and gets a whole copy.
        let secret = from.join("sub/secret.md");
        std::fs::write(&secret, "s").expect("write");
        std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let readable = std::fs::read(&secret).is_ok();
        let again = copy_dir(&from, &tmp.path().join("again"));
        assert_eq!(again.is_ok(), readable);
        std::fs::remove_file(&secret).expect("remove");

        // So does anything that isn't a file, a folder or a link.
        uncopyable(&from.join("sub/pipe"));
        assert!(copy_dir(&from, &tmp.path().join("third")).is_err());
    }

    #[test]
    fn restore_keeps_a_link_inside_the_skill() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        let a = agents(&["claude-code"]);
        install(&e, "acme/skills", &files("v1"), &a).expect("install");
        let link = home.path().join(".agents/skills/pdf/forms-link.md");
        std::os::unix::fs::symlink("references/forms.md", &link).expect("link");
        let to_v2 = install(&e, "acme/skills", &files("v2"), &a).expect("v2");
        assert!(link.symlink_metadata().is_err());

        restore(&e, &to_v2.backup_id).expect("restore");
        assert_eq!(
            std::fs::read_link(&link).expect("still a link"),
            Path::new("references/forms.md")
        );
        assert_eq!(std::fs::read_to_string(&link).expect("read"), "v1");
    }

    #[test]
    fn a_restore_that_fails_midway_leaves_what_was_there() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        let a = agents(&["claude-code"]);
        install(&e, "acme/skills", &files("v1"), &a).expect("install");
        let to_v2 = install(&e, "acme/skills", &files("v2"), &a).expect("v2");
        let skills = home.path().join(".agents/skills");
        let md = skills.join("pdf/references/forms.md");

        // One entry of the stored copy can't be copied.
        let stuck = backups_dir(&e)
            .join(&to_v2.backup_id)
            .join("item-0/references/pipe");
        uncopyable(&stuck);
        let before = list_backups(&e).len();
        assert!(restore(&e, &to_v2.backup_id).is_err());

        assert_eq!(std::fs::read_to_string(&md).expect("still there"), "v2");
        assert_eq!(lock_names(&e), vec!["pdf"]);
        let left: Vec<String> = std::fs::read_dir(&skills)
            .expect("read")
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, ["pdf"], "no half-copied folder");
        assert_eq!(list_backups(&e).len(), before, "no backup of a failure");

        // Without the skill in place, the path stays absent.
        let gone = remove(&e, &scanned(&e, "pdf")).expect("remove");
        assert!(restore(&e, &to_v2.backup_id).is_err());
        assert!(skills.join("pdf").symlink_metadata().is_err());
        assert_eq!(std::fs::read_dir(&skills).expect("read").count(), 0);
        restore(&e, &gone.backup_id).expect("the other backup still works");
        assert_eq!(std::fs::read_to_string(&md).expect("back"), "v2");
    }

    #[test]
    fn undo_saves_what_it_takes_away() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        let a = agents(&["claude-code"]);
        install(&e, "acme/skills", &files("v1"), &a).expect("install");
        let to_v2 = install(&e, "acme/skills", &files("v2"), &a).expect("v2");
        let md = home.path().join(".agents/skills/pdf/references/forms.md");
        // Work done after the update.
        std::fs::write(&md, "mine").expect("write");

        undo(&e, &to_v2.backup_id).expect("undo");
        assert_eq!(std::fs::read_to_string(&md).expect("read"), "v1");
        let kept: Vec<BackupInfo> = list_backups(&e)
            .into_iter()
            .filter(|b| b.action == "undo")
            .collect();
        let [kept] = kept.as_slice() else {
            panic!("one backup of the undo, got {}", kept.len());
        };
        assert!(kept.restorable && kept.skill == "pdf");
        assert!(!list_backups(&e).iter().any(|b| b.id == to_v2.backup_id));

        // From Backups, the folder as it was just before the undo comes back.
        restore(&e, &kept.id).expect("restore");
        assert_eq!(std::fs::read_to_string(&md).expect("read"), "mine");
        assert!(home.path().join(".claude/skills/pdf/SKILL.md").is_file());
        assert_eq!(lock_names(&e), vec!["pdf"]);

        // Undoing a removal takes nothing away, so it leaves no backup.
        let count = list_backups(&e).len();
        let gone = remove(&e, &scanned(&e, "pdf")).expect("remove");
        undo(&e, &gone.backup_id).expect("undo");
        assert_eq!(std::fs::read_to_string(&md).expect("read"), "mine");
        assert_eq!(list_backups(&e).len(), count);
    }

    #[test]
    fn pruning_never_follows_the_id_a_manifest_states() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        let root = backups_dir(&e);
        let keep = e.data_dir().join("settings.json");
        std::fs::create_dir_all(&root).expect("mkdir");
        std::fs::write(&keep, "{}").expect("write");
        // More than are kept; the oldest ones claim to be somewhere else.
        let total = 40;
        for n in 0..total {
            let dir = root.join(format!("b{n:02}"));
            std::fs::create_dir(&dir).expect("mkdir");
            let id = match n {
                0 => "..".to_owned(),
                1 => "../..".to_owned(),
                2 => format!("b{:02}", total - 1),
                _ => format!("b{n:02}"),
            };
            let manifest = serde_json::json!({
                "version": 1, "id": id, "action": "install", "skill": "pdf",
                "createdAt": format!("2026-01-{:02}T00:00:00.000Z", n + 1),
                "items": [], "created": [], "lockBefore": null, "lockTouched": false,
                "baselineBefore": null,
            });
            std::fs::write(dir.join("manifest.json"), manifest.to_string()).expect("write");
        }
        crate::manage::backup::prune_backups(&e);

        assert!(keep.is_file() && home.path().is_dir());
        let mut left: Vec<String> = list_backups(&e).into_iter().map(|b| b.id).collect();
        left.sort();
        let newest: Vec<String> = (10..total).map(|n| format!("b{n:02}")).collect();
        assert_eq!(
            left, newest,
            "the oldest folders went, whatever they claimed"
        );
    }
    /// The file `rel` of the folder a backup stores.
    fn stored(e: &Env, id: &str, rel: &str) -> Option<String> {
        std::fs::read_dir(backups_dir(e).join(id))
            .expect("read")
            .flatten()
            .find_map(|entry| std::fs::read_to_string(entry.path().join(rel)).ok())
    }

    #[test]
    fn moving_to_another_disk_keeps_everything() {
        use crate::manage::util::test_volume::{set, Volume};
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        let a = agents(&["claude-code"]);
        install(&e, "acme/skills", &files("v1"), &a).expect("install");
        let link = home.path().join(".agents/skills/pdf/forms-link.md");
        std::os::unix::fs::symlink("references/forms.md", &link).expect("link");

        set(Volume::Other);
        let to_v2 = install(&e, "acme/skills", &files("v2"), &a).expect("v2");
        undo(&e, &to_v2.backup_id).expect("undo");
        assert_eq!(
            std::fs::read_link(&link).expect("still a link"),
            Path::new("references/forms.md")
        );
        assert_eq!(std::fs::read_to_string(&link).expect("read"), "v1");
        let all = list_backups(&e);
        let kept = all.iter().find(|b| b.action == "undo").expect("backup");
        assert_eq!(
            stored(&e, &kept.id, "references/forms.md").as_deref(),
            Some("v2")
        );
    }

    #[test]
    fn an_undo_that_cant_remove_the_folder_keeps_its_copy() {
        use crate::manage::util::test_volume::{set, Volume};
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        let a = agents(&["claude-code"]);
        install(&e, "acme/skills", &files("v1"), &a).expect("install");
        let to_v2 = install(&e, "acme/skills", &files("v2"), &a).expect("v2");
        let dir = home.path().join(".agents/skills/pdf");
        let md = dir.join("references/forms.md");
        std::fs::write(&md, "mine").expect("write");

        // The folder is copied to the backup whole, then only partly removed.
        set(Volume::OtherAndBusy);
        assert!(undo(&e, &to_v2.backup_id).is_err());
        set(Volume::Same);
        assert!(!dir.join("SKILL.md").exists(), "half removed");

        let all = list_backups(&e);
        assert!(all.iter().any(|b| b.id == to_v2.backup_id), "can retry");
        let kept: Vec<&BackupInfo> = all.iter().filter(|b| b.action == "undo").collect();
        let [kept] = kept.as_slice() else {
            panic!("one backup of the undo, got {}", kept.len());
        };
        assert_eq!(
            stored(&e, &kept.id, "references/forms.md").as_deref(),
            Some("mine")
        );
        assert!(stored(&e, &kept.id, "SKILL.md").is_some());

        // And it brings the folder back whole.
        restore(&e, &kept.id).expect("restore");
        assert_eq!(std::fs::read_to_string(&md).expect("read"), "mine");
        assert!(dir.join("SKILL.md").is_file());
    }

    #[test]
    fn a_remove_that_cant_finish_keeps_its_copy() {
        use crate::manage::util::test_volume::{set, Volume};
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        let a = agents(&["claude-code"]);
        install(&e, "acme/skills", &files("v1"), &a).expect("install");
        let dir = home.path().join(".agents/skills/pdf");
        let before: Vec<String> = list_backups(&e).into_iter().map(|b| b.id).collect();

        set(Volume::OtherAndBusy);
        assert!(remove(&e, &scanned(&e, "pdf")).is_err());
        set(Volume::Same);
        assert!(!dir.join("SKILL.md").exists(), "half removed");

        // The rollback couldn't put it back; the whole copy is still listed.
        let new: Vec<BackupInfo> = list_backups(&e)
            .into_iter()
            .filter(|b| !before.contains(&b.id))
            .collect();
        let [kept] = new.as_slice() else {
            panic!("one backup of the remove, got {}", new.len());
        };
        assert!(kept.restorable);
        assert!(stored(&e, &kept.id, "SKILL.md").is_some());
        restore(&e, &kept.id).expect("restore");
        assert!(dir.join("SKILL.md").is_file());
        assert_eq!(
            std::fs::read_to_string(dir.join("references/forms.md")).expect("read"),
            "v1"
        );
    }
}
