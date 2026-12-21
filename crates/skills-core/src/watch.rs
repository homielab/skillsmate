//! Notices when skills change on disk, from the CLI, an agent or by hand.
//!
//! Polls a fingerprint instead of using file system events: a few hundred
//! `stat` calls a second cost next to nothing, need no extra dependency, and
//! behave the same in the sandboxed build and on every platform.

use std::collections::BTreeSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::agents::{canonical_skills_dir, Agent};
use crate::env::{Env, Scope};
use crate::lock::{global_lock_path, local_lock_path};
use crate::projects::known_projects;

/// The folders and files whose changes matter.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WatchSet {
    /// Skills folders: their entries and each entry's SKILL.md.
    dirs: Vec<PathBuf>,
    /// Lockfiles.
    files: Vec<PathBuf>,
}

/// Blocking: what to watch for the global skills and every known project.
/// An agent's folder counts when it or its parent exists, so a first skill
/// for an installed agent is noticed too.
pub fn watch_set(env: &Env) -> WatchSet {
    let mut dirs = BTreeSet::new();
    let mut files = vec![global_lock_path(env)];
    let mut add_scope = |scope: &Scope| {
        dirs.insert(canonical_skills_dir(env, scope));
        for agent in Agent::all() {
            let others = agent.other_dirs(env, scope);
            for dir in agent.skills_dir(env, scope).into_iter().chain(others) {
                if dir.exists() || dir.parent().is_some_and(Path::exists) {
                    dirs.insert(dir);
                }
            }
        }
    };
    add_scope(&Scope::Global);
    for project in known_projects(env) {
        add_scope(&Scope::Project(project.clone()));
        files.push(local_lock_path(&project));
    }
    WatchSet {
        dirs: dirs.into_iter().collect(),
        files,
    }
}

fn hash_meta(path: &Path, follow: bool, h: &mut DefaultHasher) {
    let meta = if follow {
        std::fs::metadata(path)
    } else {
        std::fs::symlink_metadata(path)
    };
    match meta {
        Ok(m) => {
            m.len().hash(h);
            m.is_dir().hash(h);
            m.file_type().is_symlink().hash(h);
            m.modified()
                .ok()
                .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
                .hash(h);
        }
        Err(_) => 0u8.hash(h),
    }
}

/// Blocking: a number that changes when a skill is added, removed, relinked
/// or its SKILL.md edited, or a lockfile changes.
pub fn fingerprint(set: &WatchSet) -> u64 {
    let mut h = DefaultHasher::new();
    for dir in &set.dirs {
        dir.hash(&mut h);
        let Ok(read) = std::fs::read_dir(dir) else {
            0u8.hash(&mut h);
            continue;
        };
        let mut entries: Vec<PathBuf> = read.flatten().map(|e| e.path()).collect();
        entries.sort();
        for entry in entries {
            entry.hash(&mut h);
            hash_meta(&entry, false, &mut h);
            std::fs::read_link(&entry).ok().hash(&mut h);
            hash_meta(&entry.join("SKILL.md"), true, &mut h);
        }
    }
    for file in &set.files {
        file.hash(&mut h);
        hash_meta(file, true, &mut h);
    }
    h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_changes_with_skills_and_locks_only() {
        let home = tempfile::tempdir().expect("tempdir");
        let project = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            home.path().join(".claude.json"),
            serde_json::json!({"projects": {project.path().to_string_lossy(): {}}}).to_string(),
        )
        .expect("write");
        std::fs::create_dir_all(home.path().join(".claude")).expect("mkdir");
        let env = Env::new(home.path().to_path_buf(), []);
        let set = watch_set(&env);
        let mut last = fingerprint(&set);
        let mut changed = |what: &str| {
            let now = fingerprint(&set);
            assert_ne!(now, last, "{what} wasn't noticed");
            last = now;
        };

        // A first skill for an installed agent whose skills folder is new.
        let skill = home.path().join(".claude/skills/pdf");
        std::fs::create_dir_all(&skill).expect("mkdir");
        std::fs::write(skill.join("SKILL.md"), "one").expect("write");
        changed("a new global skill");
        std::fs::write(skill.join("SKILL.md"), "edited").expect("write");
        changed("an edited SKILL.md");

        let canonical = project.path().join(".agents/skills/lint");
        std::fs::create_dir_all(&canonical).expect("mkdir");
        changed("a new project skill");
        std::fs::write(project.path().join("skills-lock.json"), "{}").expect("write");
        changed("a new project lockfile");

        std::fs::remove_dir_all(&skill).expect("remove");
        changed("a removed skill");

        // Other files and repeated looks change nothing.
        std::fs::write(project.path().join("README.md"), "hi").expect("write");
        std::fs::create_dir_all(home.path().join("Documents")).expect("mkdir");
        assert_eq!(fingerprint(&set), last);
    }
}
