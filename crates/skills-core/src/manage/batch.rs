//! Several operations under one backup, undone together.

use crate::env::Env;
use crate::error::{Error, Result};
use crate::lock::write_atomic;
use std::path::Path;

use super::backup::{backups_dir, Backup, Manifest, Outcome};
use super::undo::{check_undo, undo_dir, Keep};
use super::util::move_dir;

pub(super) const BATCH_ACTION: &str = "batch";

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
/// are gathered into one, so a single [`undo`](super::undo()) reverses the whole batch.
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

/// Reverses a batch, newest operation first. Every part is looked at before
/// anything changes, so a part that can't be undone leaves the whole batch
/// as it is. One that still fails midway stops it; the parts not yet undone
/// stay in the backup for another try. The backups the undo leaves (`keep`)
/// are one group, so they take one place among the backups kept, as the
/// batch did.
pub(super) fn undo_batch(
    env: &Env,
    dir: &Path,
    mut m: Manifest,
    keep: Option<Keep<'_>>,
) -> Result<String> {
    let group = dir.file_name().map(|n| n.to_string_lossy().into_owned());
    let keep = keep.map(|k| Keep {
        group: k.group.or(group.as_deref()),
    });
    for part in &m.parts {
        if part.contains(['/', '\\']) || part.contains("..") {
            return Err(Error::Parse("invalid backup id".into()));
        }
        check_undo(env, &dir.join("parts").join(part))?;
    }
    while let Some(part) = m.parts.last().cloned() {
        if part.contains(['/', '\\']) || part.contains("..") {
            return Err(Error::Parse("invalid backup id".into()));
        }
        undo_dir(env, &dir.join("parts").join(&part), keep)?;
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::env::Scope;
    use crate::files::FileMap;
    use crate::manage::backup::list_backups;
    use crate::manage::install::install;
    use crate::manage::remove::remove;
    use crate::manage::testkit::*;
    use crate::manage::undo::undo;
    use crate::scan::scan_scope;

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
        // The two installs, and the updated versions the undo took away.
        let actions = |e: &Env| -> Vec<String> {
            let mut all: Vec<String> = list_backups(e).into_iter().map(|b| b.action).collect();
            all.sort();
            all
        };
        assert_eq!(actions(&e), ["install", "install", "undo", "undo"]);

        // Nothing worked: no backup at all.
        let none = batch(
            &e,
            &[FileMap::new()],
            |_| "x".into(),
            |f| install(&e, "acme/skills", f, &a),
        )
        .expect("batch");
        assert!(none.backup_id.is_none());
        assert_eq!(list_backups(&e).len(), 4);
    }

    #[test]
    fn a_batch_with_a_part_that_cant_be_undone_changes_nothing() {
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
        let jobs = [named("alpha", "v2"), named("beta", "v2")];
        let up = batch(
            &e,
            &jobs,
            |_| "x".into(),
            |f| install(&e, "acme/skills", f, &a),
        )
        .expect("batch");
        let id = up.backup_id.expect("backup");
        let backups = list_backups(&e).len();

        // The first part lost its stored copy; the last one is undone first.
        let parts = backups_dir(&e).join(&id).join("parts");
        let first = parts
            .join(format!("0-{}", up.done[0].backup_id))
            .join("item-0");
        let aside = home.path().join("aside");
        std::fs::rename(&first, &aside).expect("move away");
        assert!(undo(&e, &id).is_err());
        assert!(skill_md("alpha").contains("v2") && skill_md("beta").contains("v2"));
        assert_eq!(list_backups(&e).len(), backups);

        // With the cause gone, the same backup undoes all of it.
        std::fs::rename(&aside, &first).expect("move back");
        undo(&e, &id).expect("undo");
        assert!(skill_md("alpha").contains("v1") && skill_md("beta").contains("v1"));
    }

    #[test]
    fn a_batch_of_one_is_listed_by_what_it_did() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        let a = agents(&["claude-code"]);
        let jobs = [named("alpha", "v1")];
        let one = batch(
            &e,
            &jobs,
            |_| "x".into(),
            |f| install(&e, "acme/skills", f, &a),
        )
        .expect("batch");
        let [listed] = list_backups(&e).try_into().expect("one backup");
        assert_eq!(Some(&listed.id), one.backup_id.as_ref());
        assert_eq!(
            (listed.action.as_str(), listed.skill.as_str()),
            ("install", "alpha")
        );
        assert_eq!(undo(&e, &listed.id).expect("undo"), "alpha");
    }
    #[test]
    fn undoing_a_big_batch_takes_one_place_among_the_backups() {
        use crate::manage::backup::KEEP_BACKUPS;
        use crate::manage::restore::restore;
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        let a = agents(&["claude-code"]);
        // An older backup that is the only copy of a removed skill.
        install(&e, "acme/skills", &named("old", "v1"), &a).expect("install");
        let gone = remove(&e, &scanned(&e, "old")).expect("remove");

        let many = KEEP_BACKUPS + 5;
        let jobs = |version: &str| -> Vec<FileMap> {
            (0..many)
                .map(|n| named(&format!("s{n:02}"), version))
                .collect()
        };
        let run = |jobs: &[FileMap]| {
            batch(
                &e,
                jobs,
                |_| "x".into(),
                |f| install(&e, "acme/skills", f, &a),
            )
            .expect("batch")
        };
        run(&jobs("v1"));
        let up = run(&jobs("v2"));
        undo(&e, &up.backup_id.expect("backup")).expect("undo");

        // Every folder the undo took away is kept, and so is the older one,
        // also once later operations prune again.
        install(&e, "acme/skills", &named("extra", "v1"), &a).expect("install");
        let all = list_backups(&e);
        assert!(all.iter().any(|b| b.id == gone.backup_id));
        let undone: Vec<_> = all.iter().filter(|b| b.action == "undo").collect();
        assert_eq!(undone.len(), many);
        let first = undone.iter().find(|b| b.skill == "s00").expect("s00");
        restore(&e, &first.id).expect("restore");
        let md = home.path().join(".agents/skills/s00/SKILL.md");
        assert!(std::fs::read_to_string(md).expect("read").contains("v2"));
        restore(&e, &gone.backup_id).expect("restore");
        assert!(home.path().join(".agents/skills/old/SKILL.md").is_file());
    }
}
