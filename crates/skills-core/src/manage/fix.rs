//! One-click fixes from Health: broken links and drifted copies.

use crate::env::Env;
use crate::error::{Error, Result};
use std::path::{Path, PathBuf};

use super::backup::{Backup, Outcome};
use super::util::{ensure_managed, link_dir};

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

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::manage::install::install;
    use crate::manage::testkit::*;
    use crate::manage::undo::undo;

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
}
