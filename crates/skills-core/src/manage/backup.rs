//! Backups: what an operation moved or created, recorded in a manifest so
//! [`undo`](super::undo) and [`restore`](super::restore) can put it back.

use crate::agents::AgentId;
use crate::env::Env;
use crate::error::{Error, Result};
use crate::lock::write_atomic;
use crate::sanitize::sanitize_name;
use crate::stats::now_iso;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use super::restore::restorable;
use super::undo::undo_manifest;
use super::util::{ensure_managed, is_plain_name, move_dir_or_copy, remove_link};

/// Backups kept; older ones are pruned after each operation. The backups one
/// undo leaves count as one, like the batch they came from.
pub(super) const KEEP_BACKUPS: usize = 30;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Item {
    pub(super) original: PathBuf,
    /// `dir` (moved into the backup) or `symlink` (target recorded).
    pub(super) kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) target: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) stored: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Manifest {
    pub(super) version: u32,
    pub(super) id: String,
    pub(super) action: String,
    pub(super) skill: String,
    pub(super) created_at: String,
    pub(super) items: Vec<Item>,
    /// Paths this operation created; undo removes them.
    pub(super) created: Vec<PathBuf>,
    /// The lock entry before the operation (`None` = there was none).
    pub(super) lock_before: Option<serde_json::Value>,
    pub(super) lock_touched: bool,
    pub(super) baseline_before: Option<String>,
    /// The project this operation changed; `None` = global skills. Its lock
    /// is the project's `skills-lock.json`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) project: Option<PathBuf>,
    /// The operation created the project's `skills-lock.json`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) lock_created: bool,
    /// A batch: the backups of its operations, stored in `parts/`, in the
    /// order they ran.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) parts: Vec<String>,
    /// Backups made together (undoing a batch leaves one per skill) share
    /// this, so pruning keeps or deletes them as one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) group: Option<String>,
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
    /// What it did. A batch of one skill says what it did to that skill.
    pub action: String,
    pub skill: String,
    pub created_at: String,
    pub size_bytes: u64,
    /// The project it belongs to; `None` = global skills.
    pub project: Option<PathBuf>,
    /// [`restore`](super::restore()) can put it back on its own.
    pub restorable: bool,
}

pub(super) struct Backup<'a> {
    pub(super) env: &'a Env,
    pub(super) dir: PathBuf,
    pub(super) m: Manifest,
}

impl<'a> Backup<'a> {
    pub(super) fn new(env: &'a Env, action: &str, skill: &str) -> Result<Self> {
        Self::new_in(env, None, action, skill)
    }

    pub(super) fn new_in(
        env: &'a Env,
        project: Option<&Path>,
        action: &str,
        skill: &str,
    ) -> Result<Self> {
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
                group: None,
            },
        })
    }

    /// Moves a skill folder or link out of the way, into the backup. It is
    /// recorded in the saved manifest before it moves: when the manifest
    /// can't be saved (a full disk), nothing has moved, and what did move is
    /// always listed. That also holds for a folder copied whole whose
    /// original couldn't be removed entirely, which is an error here: the
    /// copy may be the only whole one.
    pub(super) fn stash(&mut self, path: &Path) -> Result<()> {
        ensure_managed(self.env, self.m.project.as_deref(), path)?;
        let meta = path.symlink_metadata().map_err(|e| Error::io(path, e))?;
        let item = if meta.file_type().is_symlink() {
            Item {
                original: path.to_path_buf(),
                kind: "symlink".into(),
                target: Some(std::fs::read_link(path).map_err(|e| Error::io(path, e))?),
                stored: None,
            }
        } else if meta.is_dir() {
            Item {
                original: path.to_path_buf(),
                kind: "dir".into(),
                target: None,
                stored: Some(format!("item-{}", self.m.items.len())),
            }
        } else {
            return Err(Error::Parse(format!(
                "{} is not a skill folder or link",
                path.display()
            )));
        };
        let stored = item.stored.clone();
        self.m.items.push(item);
        if let Err(e) = self.save() {
            self.m.items.pop();
            return Err(e);
        }
        let moved = match stored {
            Some(stored) => move_dir_or_copy(path, &self.dir.join(stored)),
            None => remove_link(path).map(|()| None),
        };
        match moved {
            Ok(None) => Ok(()),
            Ok(Some(left)) => Err(left),
            Err(e) => {
                // Nothing moved.
                self.m.items.pop();
                let _ = self.save();
                Err(e)
            }
        }
    }

    pub(super) fn created(&mut self, path: &Path) -> Result<()> {
        self.m.created.push(path.to_path_buf());
        self.save()
    }

    pub(super) fn save(&self) -> Result<()> {
        save_manifest(&self.dir, &self.m)
    }

    pub(super) fn outcome(self, linked: Vec<AgentId>, note: Option<String>) -> Outcome {
        prune_backups(self.env);
        Outcome {
            backup_id: self.m.id,
            skill: self.m.skill,
            linked,
            note,
        }
    }

    /// Best-effort rollback after a failure part-way through. A rollback
    /// that can't finish leaves the backup, with what it holds, in the list.
    pub(super) fn rollback(self) {
        let _ = self.save();
        // From the manifest in memory: the one on disk is older when saving
        // it is what failed. What the operation made is half-done work, not
        // something to keep.
        let _ = undo_manifest(self.env, &self.dir, self.m, None);
    }
}

pub(super) fn save_manifest(dir: &Path, m: &Manifest) -> Result<()> {
    let path = dir.join("manifest.json");
    #[cfg(test)]
    test_save::check(&path)?;
    let json = serde_json::to_string_pretty(m).map_err(|e| Error::Json {
        path: path.clone(),
        source: e,
    })?;
    write_atomic(&path, json.as_bytes())
}

/// Deletes a backup folder, its manifest first: a backup that can't be
/// removed whole (a locked file) is no longer listed, so one that is listed
/// is never half-empty. A manifest that can't be removed leaves the backup
/// as it is.
pub(super) fn discard(dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(dir.join("manifest.json")) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    std::fs::remove_dir_all(dir)
}

pub(super) fn backups_dir(env: &Env) -> PathBuf {
    env.data_dir().join("backups")
}

/// Backups, newest first. A backup's id is its folder's name; the id its
/// manifest states is only text in a file.
pub fn list_backups(env: &Env) -> Vec<BackupInfo> {
    listed(env).into_iter().map(|(info, _)| info).collect()
}

/// [`list_backups`], each with the group its manifest names.
fn listed(env: &Env) -> Vec<(BackupInfo, Option<String>)> {
    let mut out: Vec<(BackupInfo, Option<String>)> = std::fs::read_dir(backups_dir(env))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let id = e.file_name().into_string().ok()?;
            let m = read_manifest(&e.path()).ok()?;
            Some((id, e.path(), m))
        })
        .map(|(id, dir, m)| {
            let info = BackupInfo {
                restorable: restorable(&m),
                id,
                action: match m.parts.as_slice() {
                    [part] if is_plain_name(part) => read_manifest(&dir.join("parts").join(part))
                        .map_or(m.action, |part| part.action),
                    _ => m.action,
                },
                skill: m.skill,
                created_at: m.created_at,
                size_bytes: crate::stats::dir_size(&dir),
                project: m.project,
            };
            (info, m.group)
        })
        .collect();
    out.sort_by(|(a, _), (b, _)| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| b.id.cmp(&a.id))
    });
    out
}

pub(super) fn read_manifest(dir: &Path) -> Result<Manifest> {
    let path = dir.join("manifest.json");
    let text = std::fs::read_to_string(&path).map_err(|e| Error::io(&path, e))?;
    serde_json::from_str(&text).map_err(|e| Error::Json { path, source: e })
}

pub(super) fn prune_backups(env: &Env) {
    // Newest first; a group takes one place, at its newest backup.
    let mut groups: Vec<String> = Vec::new();
    let mut kept = 0;
    for (old, group) in listed(env) {
        match group {
            Some(g) if groups.contains(&g) => continue,
            Some(g) if kept < KEEP_BACKUPS => groups.push(g),
            _ if kept < KEEP_BACKUPS => {}
            _ => {
                if is_plain_name(&old.id) {
                    let _ = discard(&backups_dir(env).join(&old.id));
                }
                continue;
            }
        }
        kept += 1;
    }
}

/// Lets a test make saving a manifest fail, as on a full disk. Per thread.
#[cfg(test)]
pub(super) mod test_save {
    use crate::error::{Error, Result};
    use std::cell::Cell;
    use std::path::Path;

    thread_local! {
        /// Saves that still work, and whether every later one fails too.
        static FAIL: Cell<Option<(usize, bool)>> = const { Cell::new(None) };
    }

    /// The save after `after` more fails; with `stays`, so does every later
    /// one. `None` = saves work.
    pub(in crate::manage) fn fail(plan: Option<(usize, bool)>) {
        FAIL.with(|f| f.set(plan));
    }

    pub(super) fn check(path: &Path) -> Result<()> {
        FAIL.with(|f| match f.get() {
            Some((0, stays)) => {
                f.set(stays.then_some((0, true)));
                Err(Error::io(path, std::io::ErrorKind::StorageFull.into()))
            }
            Some((n, stays)) => {
                f.set(Some((n - 1, stays)));
                Ok(())
            }
            None => Ok(()),
        })
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::test_save::fail;
    use super::*;
    use crate::env::Scope;
    use crate::manage::fix::relink_copy;
    use crate::manage::install::{install, install_in};
    use crate::manage::remove::{link_agent, remove, unlink_agent};
    use crate::manage::restore::{delete_backup, restore};
    use crate::manage::testkit::*;
    use crate::manage::undo::undo;
    use crate::manage::util::test_volume::{set, Volume};
    use crate::scan::scan_scope;

    /// Whether the skill in `dir` is there whole at `version`, or comes back
    /// from one of the backups the app lists as restorable.
    fn kept(e: &Env, dir: &Path, version: &str) -> bool {
        let whole = || {
            dir.join("SKILL.md").is_file()
                && std::fs::read_to_string(dir.join("references/forms.md"))
                    .ok()
                    .as_deref()
                    == Some(version)
        };
        whole()
            || list_backups(e)
                .iter()
                .filter(|b| b.restorable)
                .any(|b| restore(e, &b.id).is_ok() && whole())
    }

    /// Runs `op` on a fresh home once per point where saving a manifest can
    /// start to fail, on one disk and across two where the original can't be
    /// removed whole. However it ends, the skill at `version` must be kept.
    fn never_lost(
        version: &str,
        op: impl Fn(&Env, &Path) -> Result<Outcome>,
        setup: impl Fn() -> (Vec<tempfile::TempDir>, Env, PathBuf),
    ) {
        for volume in [Volume::Same, Volume::OtherAndBusy] {
            for stays in [false, true] {
                for after in 0..8 {
                    let (_tmp, e, dir) = setup();
                    set(volume);
                    fail(Some((after, stays)));
                    let result = op(&e, &dir);
                    fail(None);
                    set(Volume::Same);
                    assert!(
                        result.is_ok() || kept(&e, &dir, version),
                        "lost with save {after} failing (stays: {stays})"
                    );
                }
            }
        }
    }

    fn global(versions: &[&str]) -> (Vec<tempfile::TempDir>, Env, PathBuf) {
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        for v in versions {
            install(&e, "acme/skills", &files(v), &agents(&["claude-code"])).expect("install");
        }
        let dir = home.path().join(".agents/skills/pdf");
        (vec![home], e, dir)
    }

    #[test]
    fn a_remove_that_cant_save_its_backup_keeps_the_skill() {
        never_lost(
            "v1",
            |e, _| remove(e, &scanned(e, "pdf")),
            || global(&["v1"]),
        );
        // A project skill with a link in `.claude`.
        never_lost(
            "v1",
            |e, dir| {
                let project = dir.ancestors().nth(3).expect("project").to_path_buf();
                let skill = scan_scope(e, &Scope::Project(project)).skills.remove(0);
                remove(e, &skill)
            },
            || {
                let (home, project, e) = known_project();
                let a = agents(&["claude-code"]);
                install_in(&e, Some(project.path()), "acme/skills", &files("v1"), &a)
                    .expect("install");
                let dir = project.path().join(".agents/skills/pdf");
                assert!(project.path().join(".claude/skills/pdf").exists());
                (vec![home, project], e, dir)
            },
        );
    }

    #[test]
    fn an_update_that_cant_save_its_backup_keeps_the_skill() {
        never_lost(
            "v1",
            |e, _| install(e, "acme/skills", &files("v2"), &agents(&["claude-code"])),
            || global(&["v1"]),
        );
    }

    #[test]
    fn a_restore_that_cant_save_its_backup_keeps_the_skill() {
        never_lost(
            "v2",
            |e, _| {
                let before_v2 = list_backups(e)
                    .into_iter()
                    .find(|b| b.action == "update")
                    .expect("backup");
                restore(e, &before_v2.id)
            },
            || global(&["v1", "v2"]),
        );
    }

    #[test]
    fn an_undo_that_stops_halfway_can_be_finished() {
        let (home, e, dir) = global(&["v1"]);
        let link = home[0].path().join(".claude/skills/pdf");
        let gone = remove(&e, &scanned(&e, "pdf")).expect("remove");

        // The folder goes back, the link can't: something took its place.
        std::fs::write(&link, "in the way").expect("write");
        assert!(undo(&e, &gone.backup_id).is_err());
        assert!(dir.join("SKILL.md").is_file());
        assert!(list_backups(&e).iter().any(|b| b.id == gone.backup_id));

        // The backup lists what it still holds, so it works again.
        std::fs::remove_file(&link).expect("remove");
        undo(&e, &gone.backup_id).expect("undo the rest");
        assert!(link.join("SKILL.md").is_file());
        assert_eq!(lock_names(&e), vec!["pdf"]);
        assert!(list_backups(&e).iter().all(|b| b.id != gone.backup_id));

        // Restore works on such a backup too.
        let gone = remove(&e, &scanned(&e, "pdf")).expect("remove");
        std::fs::write(&link, "in the way").expect("write");
        assert!(undo(&e, &gone.backup_id).is_err());
        std::fs::remove_file(&link).expect("remove");
        restore(&e, &gone.backup_id).expect("restore");
        assert!(dir.join("SKILL.md").is_file() && link.join("SKILL.md").is_file());
        assert_eq!(lock_names(&e), vec!["pdf"]);
    }

    #[test]
    fn a_backup_that_cant_be_deleted_whole_is_not_listed() {
        use std::os::unix::fs::PermissionsExt;
        let (_home, e, _) = global(&["v1", "v2"]);
        let id = list_backups(&e)
            .into_iter()
            .find(|b| b.action == "update")
            .expect("backup")
            .id;
        // Nothing can be removed from this folder (except by root).
        let locked = backups_dir(&e).join(&id).join("item-0/references");
        let mode = |m| std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(m));
        mode(0o555).expect("chmod");
        let deleted = delete_backup(&e, &id);
        mode(0o755).expect("chmod");
        assert!(list_backups(&e).iter().all(|b| b.id != id));
        assert_eq!(deleted.is_ok(), !backups_dir(&e).join(&id).exists());
    }

    #[test]
    fn a_fix_or_agent_removal_that_stops_halfway_can_be_restored() {
        let (home, e, canonical) = global(&["v1"]);
        let home = &home[0];
        let copy = home.path().join(".claude/skills/pdf");
        let make_copy = || {
            std::fs::remove_file(&copy).expect("remove link");
            std::fs::create_dir_all(copy.join("references")).expect("mkdir");
            std::fs::copy(canonical.join("SKILL.md"), copy.join("SKILL.md")).expect("copy");
            std::fs::write(copy.join("references/forms.md"), "mine").expect("write");
        };
        // The only whole copy is in the backup: Restore brings it back.
        let restored = |e: &Env, action: &str| {
            assert!(!copy.join("SKILL.md").exists(), "half removed");
            let all = list_backups(e);
            let b = all.iter().find(|b| b.action == action).expect("backup");
            assert!(b.restorable, "{} can be restored", b.action);
            restore(e, &b.id).expect("restore");
            assert!(copy.join("SKILL.md").is_file());
            assert_eq!(
                std::fs::read_to_string(copy.join("references/forms.md")).expect("read"),
                "mine"
            );
        };

        make_copy();
        set(Volume::OtherAndBusy);
        assert!(relink_copy(&e, &copy, &canonical, "pdf").is_err());
        set(Volume::Same);
        restored(&e, "fix");

        // Another agent has the skill, so Claude Code isn't the last one.
        let other = crate::agents::Agent::all()
            .find(|a| {
                a.id() != "claude-code"
                    && a.supports_global()
                    && !a.reads_canonical(&Scope::Global)
                    && a.skills_dir(&e, &Scope::Global) != Some(home.path().join(".claude/skills"))
            })
            .expect("another linking agent");
        link_agent(&e, &scanned(&e, "pdf"), other).expect("link");
        let skill = scanned(&e, "pdf");
        set(Volume::OtherAndBusy);
        assert!(unlink_agent(&e, &skill, "claude-code").is_err());
        set(Volume::Same);
        restored(&e, "unlink");

        // A link taken away holds no folder: Undo only, as before.
        std::fs::remove_dir_all(&copy).expect("remove");
        std::os::unix::fs::symlink(&canonical, &copy).expect("link");
        let out = unlink_agent(&e, &scanned(&e, "pdf"), "claude-code").expect("unlink");
        let all = list_backups(&e);
        let b = all.iter().find(|b| b.id == out.backup_id).expect("backup");
        assert!(!b.restorable);
    }

    #[test]
    fn a_backup_from_an_earlier_version_lists_and_restores() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        let skill = home.path().join(".agents/skills/pdf");
        let link = home.path().join(".claude/skills/pdf");
        let dir = backups_dir(&e).join("20261201000000-remove-pdf");
        std::fs::create_dir_all(dir.join("item-1/references")).expect("mkdir");
        std::fs::write(dir.join("item-1/SKILL.md"), "old").expect("write");
        std::fs::write(dir.join("item-1/references/forms.md"), "old").expect("write");
        // As 0.5 wrote it.
        let manifest = serde_json::json!({
            "version": 1, "id": "20261201000000-remove-pdf", "action": "remove",
            "skill": "pdf", "createdAt": "2026-12-01T00:00:00.000Z",
            "items": [
                {"original": link, "kind": "symlink", "target": skill},
                {"original": skill, "kind": "dir", "stored": "item-1"},
            ],
            "created": [], "lockBefore": null, "lockTouched": false, "baselineBefore": null,
        });
        let text = serde_json::to_string_pretty(&manifest).expect("json");
        std::fs::write(dir.join("manifest.json"), text).expect("write");

        let [listed] = list_backups(&e).try_into().expect("one backup");
        assert!(listed.restorable && listed.action == "remove");
        restore(&e, &listed.id).expect("restore");
        assert_eq!(
            std::fs::read_to_string(link.join("references/forms.md")).expect("read"),
            "old"
        );
        // Undo moves it out of the backup, which then goes.
        restore_undone(&e, &skill);
        undo(&e, &listed.id).expect("undo");
        assert!(skill.join("SKILL.md").is_file());
        assert!(list_backups(&e).iter().all(|b| b.id != listed.id));
    }

    /// Takes away what a restore put back, so the backup can be undone.
    fn restore_undone(e: &Env, skill: &Path) {
        let back = list_backups(e)
            .into_iter()
            .find(|b| b.action == "restore")
            .expect("restore backup");
        undo(e, &back.id).expect("undo restore");
        assert!(skill.symlink_metadata().is_err());
    }
}
