//! Shared by the tests of this module.

use crate::agents::Agent;
use crate::env::{Env, Scope};
use crate::files::FileMap;
use crate::lock::read_global;
use crate::scan::scan_scope;
use crate::scan::{InstalledSkill, LinkKind};
use std::path::Path;

pub(super) fn env(home: &Path) -> Env {
    Env::new(home.to_path_buf(), [])
}

pub(super) fn files(version: &str) -> FileMap {
    let mut f = FileMap::new();
    f.insert(
        "SKILL.md".into(),
        format!("---\nname: pdf\ndescription: PDF tools {version}. Use when working with PDFs.\n---\n# PDF\n").into_bytes(),
    );
    f.insert("references/forms.md".into(), version.as_bytes().to_vec());
    f
}

pub(super) fn agents(ids: &[&str]) -> Vec<Agent> {
    ids.iter().filter_map(|id| Agent::by_id(id)).collect()
}

pub(super) fn lock_names(e: &Env) -> Vec<String> {
    match read_global(e).expect("read") {
        crate::lock::LockState::Loaded(l) => l.skills.keys().cloned().collect(),
        _ => Vec::new(),
    }
}

pub(super) fn named(name: &str, version: &str) -> FileMap {
    let mut f = FileMap::new();
    f.insert(
        "SKILL.md".into(),
        format!("---\nname: {name}\ndescription: {name} tools {version}.\n---\n# {name}\n")
            .into_bytes(),
    );
    f
}

pub(super) fn scanned(e: &Env, name: &str) -> InstalledSkill {
    scan_scope(e, &Scope::Global)
        .skills
        .into_iter()
        .find(|s| s.meta.name == name)
        .expect("installed")
}

pub(super) fn agents_of(skill: &InstalledSkill) -> Vec<&str> {
    let mut ids: Vec<&str> = skill
        .installs
        .iter()
        .filter(|i| i.kind != LinkKind::Canonical)
        .map(|i| i.agent)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// A home whose Claude Code knows one project, which has a `.claude`
/// folder but no `.trae` one.
pub(super) fn known_project() -> (tempfile::TempDir, tempfile::TempDir, Env) {
    let home = tempfile::tempdir().expect("tempdir");
    let project = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(project.path().join(".claude")).expect("mkdir");
    std::fs::write(
        home.path().join(".claude.json"),
        serde_json::json!({"projects": {project.path().to_string_lossy(): {}}}).to_string(),
    )
    .expect("write");
    let e = env(home.path());
    (home, project, e)
}

/// Puts something at `path` that a copy must refuse: not a file, a folder or
/// a link. Unlike a file without read permission, it stops root too.
#[cfg(unix)]
pub(super) fn uncopyable(path: &Path) {
    let made = std::process::Command::new("mkfifo")
        .arg(path)
        .status()
        .expect("mkfifo");
    assert!(made.success());
}
