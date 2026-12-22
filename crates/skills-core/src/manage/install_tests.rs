//! Tests of installs, updates and new skills, global and in a project.

use super::*;
use crate::lock::read_global;
use crate::lock::GlobalLockEntry;
use crate::manage::testkit::*;
use crate::manage::update::load_baselines;
use crate::scan::scan_scope;
use serde_json::Map;
use std::path::{Path, PathBuf};

use crate::manage::backup::list_backups;
use crate::manage::remove::remove;
use crate::manage::undo::undo;

#[test]
fn install_links_records_and_undoes() {
    let home = tempfile::tempdir().expect("tempdir");
    let e = env(home.path());
    let out = install(
        &e,
        "acme/skills",
        &files("v1"),
        &agents(&["claude-code", "codex"]),
    )
    .expect("install");
    assert_eq!(out.linked, vec!["claude-code", "codex"]);

    let canonical = home.path().join(".agents/skills/pdf");
    let link = home.path().join(".claude/skills/pdf");
    assert!(canonical.join("references/forms.md").is_file());
    assert_eq!(std::fs::read_link(&link).expect("link"), canonical);
    assert_eq!(lock_names(&e), vec!["pdf"]);
    assert!(load_baselines(&e).contains_key("pdf"));

    // The scanner sees it for both agents.
    let report = scan_scope(&e, &Scope::Global);
    assert_eq!(report.skills.len(), 1);

    undo(&e, &out.backup_id).expect("undo");
    assert!(!canonical.exists());
    assert!(link.symlink_metadata().is_err());
    assert!(lock_names(&e).is_empty());
    assert!(load_baselines(&e).is_empty());
}

#[test]
fn update_backs_up_old_version_and_undo_restores_it() {
    let home = tempfile::tempdir().expect("tempdir");
    let e = env(home.path());
    install(&e, "acme/skills", &files("v1"), &agents(&["claude-code"])).expect("v1");
    let out = install(&e, "acme/skills", &files("v2"), &agents(&["claude-code"])).expect("v2");
    let forms = home.path().join(".agents/skills/pdf/references/forms.md");
    assert_eq!(std::fs::read_to_string(&forms).expect("read"), "v2");

    undo(&e, &out.backup_id).expect("undo");
    assert_eq!(std::fs::read_to_string(&forms).expect("read"), "v1");
    // The link survives (it already pointed at the right place).
    assert!(home
        .path()
        .join(".claude/skills/pdf")
        .symlink_metadata()
        .is_ok());
    assert_eq!(lock_names(&e), vec!["pdf"]);
}

#[test]
fn repo_install_is_recorded_like_the_cli_and_local_one_is_not() {
    let home = tempfile::tempdir().expect("tempdir");
    let e = env(home.path());
    let origin = Origin {
        source: "o/r".into(),
        git_ref: Some("dev".into()),
        skill_path: Some("skills/pdf/SKILL.md".into()),
        folder_hash: "abc123".into(),
    };
    let out = install_from(&e, &origin, &named("pdf", "1"), &[]).expect("install");
    let lock = read_global(&e)
        .expect("lock")
        .into_writable()
        .expect("lock");
    let entry = lock.skills.get("pdf").expect("entry");
    assert_eq!(entry.source, "o/r");
    assert_eq!(entry.source_type, "github");
    assert_eq!(entry.source_url, "https://github.com/o/r.git");
    assert_eq!(entry.git_ref.as_deref(), Some("dev"));
    assert_eq!(entry.skill_path.as_deref(), Some("skills/pdf/SKILL.md"));
    assert_eq!(entry.skill_folder_hash, "abc123");

    // A skills.sh update keeps the recorded path.
    install(&e, "o/r", &named("pdf", "2"), &[]).expect("update");
    let lock = read_global(&e)
        .expect("lock")
        .into_writable()
        .expect("lock");
    let entry = lock.skills.get("pdf").expect("entry");
    assert_eq!(entry.skill_path.as_deref(), Some("skills/pdf/SKILL.md"));
    let _ = out;

    // A local folder: files copied, nothing in the lockfile, undone as one.
    let mut local = named("mine", "1");
    local.insert("notes/a.txt".into(), b"hi".to_vec());
    let out = install_local(&e, &local, &[]).expect("local");
    let dir = canonical_skills_dir(&e, &Scope::Global).join("mine");
    assert!(dir.join("notes/a.txt").is_file());
    assert_eq!(lock_names(&e), ["pdf"]);
    assert!(matches!(
        install_local(&e, &local, &[]),
        Err(Error::Refused(_))
    ));
    undo(&e, &out.backup_id).expect("undo");
    assert!(!dir.exists());
    assert_eq!(lock_names(&e), ["pdf"]);
}

#[test]
fn created_skill_is_linked_unlocked_and_undone() {
    let home = tempfile::tempdir().expect("tempdir");
    let e = env(home.path());
    std::fs::create_dir_all(home.path().join(".claude")).expect("mkdir");
    let md = crate::new_skill::skill_md(
        "release-notes",
        "Writes release notes. Use when preparing a release.",
        "",
    );
    let out = create_in(&e, None, &md, &agents(&["claude-code", "codex"])).expect("create");
    assert_eq!(out.linked, vec!["claude-code", "codex"]);
    let canonical = home.path().join(".agents/skills/release-notes");
    assert_eq!(
        std::fs::read_to_string(canonical.join("SKILL.md")).expect("read"),
        md
    );
    let link = home.path().join(".claude/skills/release-notes");
    assert!(link.symlink_metadata().expect("link").is_symlink());
    assert!(lock_names(&e).is_empty());
    let report = crate::scan::scan_scope(&e, &Scope::Global);
    let skill = report
        .skills
        .iter()
        .find(|s| s.meta.name == "release-notes")
        .expect("scanned");
    assert!(crate::health::name_problem(&skill.meta.name).is_none());

    // An existing skill is never replaced.
    assert!(create_in(&e, None, &md, &[]).is_err());
    assert!(create_in(&e, None, "---\nname: Bad Name\ndescription: x\n---\n", &[]).is_err());

    undo(&e, &out.backup_id).expect("undo");
    assert!(!canonical.exists());
    assert!(link.symlink_metadata().is_err());
}

#[test]
fn global_install_links_agents_that_skip_the_canonical_folder() {
    // Antigravity reads .agents/skills in projects, but globally only
    // ~/.gemini/config/skills; Jazz is the other way round.
    let home = tempfile::tempdir().expect("tempdir");
    let e = env(home.path());
    let out = install(
        &e,
        "acme/skills",
        &files("v1"),
        &agents(&["antigravity", "jazz", "codex"]),
    )
    .expect("install");
    assert_eq!(out.linked, vec!["antigravity", "jazz", "codex"]);
    let link = home.path().join(".gemini/config/skills/pdf");
    assert!(link.symlink_metadata().expect("link").is_symlink());
    assert!(link.join("SKILL.md").is_file());
    assert!(!home.path().join(".jazz").exists());
}

#[test]
fn project_install_matches_the_cli_and_undoes() {
    let (home, project, e) = known_project();
    let dir = project.path();
    let out = install_in(
        &e,
        Some(dir),
        "acme/skills",
        &files("v1"),
        &agents(&["claude-code", "codex", "trae"]),
    )
    .expect("install");
    // Trae's folder isn't in the project, so like the CLI no link.
    assert_eq!(out.linked, vec!["claude-code", "codex"]);
    assert!(!dir.join(".trae").exists());

    let canonical = dir.join(".agents/skills/pdf");
    assert!(canonical.join("references/forms.md").is_file());
    let link = dir.join(".claude/skills/pdf");
    assert_eq!(
        std::fs::read_link(&link).expect("link"),
        PathBuf::from("../../.agents/skills/pdf")
    );
    assert!(link.join("SKILL.md").is_file());
    // Exactly what `skills add acme/skills` writes; the hash is the CLI's
    // hashSkillFiles() of these files.
    assert_eq!(
        std::fs::read_to_string(dir.join("skills-lock.json")).expect("lock"),
        "{\n  \"skills\": {\n    \"pdf\": {\n      \"computedHash\": \"3b17eee1aca049b351e21e01be26c7157285319164cd5c400a2600fca70dd1d2\",\n      \"source\": \"acme/skills\",\n      \"sourceType\": \"github\"\n    }\n  },\n  \"version\": 2\n}\n"
    );
    // Nothing global changed.
    assert!(!home.path().join(".agents").exists());
    assert!(load_baselines(&e).is_empty());
    let report = scan_scope(&e, &Scope::Project(dir.to_path_buf()));
    assert_eq!(report.skills.len(), 1);

    undo(&e, &out.backup_id).expect("undo");
    assert!(!canonical.exists());
    assert!(link.symlink_metadata().is_err());
    assert!(!dir.join("skills-lock.json").exists());
}

#[test]
fn project_update_and_remove_back_up_and_undo() {
    let (_home, project, e) = known_project();
    let dir = project.path();
    let lock = dir.join("skills-lock.json");
    let claude = agents(&["claude-code"]);
    install_in(&e, Some(dir), "acme/skills", &files("v1"), &claude).expect("v1");
    let v1_lock = std::fs::read_to_string(&lock).expect("lock");

    let up = install_in(&e, Some(dir), "acme/skills", &files("v2"), &claude).expect("v2");
    let forms = dir.join(".agents/skills/pdf/references/forms.md");
    assert_eq!(std::fs::read_to_string(&forms).expect("read"), "v2");
    assert_ne!(std::fs::read_to_string(&lock).expect("lock"), v1_lock);
    undo(&e, &up.backup_id).expect("undo update");
    assert_eq!(std::fs::read_to_string(&forms).expect("read"), "v1");
    assert_eq!(std::fs::read_to_string(&lock).expect("lock"), v1_lock);

    let scope = Scope::Project(dir.to_path_buf());
    let skill = scan_scope(&e, &scope).skills.remove(0);
    let gone = remove(&e, &skill).expect("remove");
    assert!(scan_scope(&e, &scope).skills.is_empty());
    assert!(dir.join(".claude/skills/pdf").symlink_metadata().is_err());
    assert_eq!(
        std::fs::read_to_string(&lock).expect("lock"),
        "{\n  \"skills\": {},\n  \"version\": 2\n}\n"
    );
    undo(&e, &gone.backup_id).expect("undo remove");
    assert_eq!(scan_scope(&e, &scope).skills.len(), 1);
    assert!(dir.join(".claude/skills/pdf/SKILL.md").is_file());
    assert_eq!(std::fs::read_to_string(&lock).expect("lock"), v1_lock);
}

#[test]
fn project_lock_that_fails_to_parse_is_never_overwritten() {
    let (_home, project, e) = known_project();
    let dir = project.path();
    let claude = agents(&["claude-code"]);
    install_in(&e, Some(dir), "acme/skills", &files("v1"), &claude).expect("v1");
    let skill = scan_scope(&e, &Scope::Project(dir.to_path_buf()))
        .skills
        .remove(0);

    let lock = dir.join("skills-lock.json");
    for broken in [
        "{ not json",
        "{\"version\": 2}",
        "{\n<<<<<<< HEAD\n\"version\": 2\n=======\n>>>>>>> b\n}",
    ] {
        std::fs::write(&lock, broken).expect("write");
        assert!(install_in(&e, Some(dir), "acme/skills", &files("v2"), &claude).is_err());
        assert!(remove(&e, &skill).is_err());
        assert_eq!(std::fs::read_to_string(&lock).expect("read"), broken);
        let forms = dir.join(".agents/skills/pdf/references/forms.md");
        assert_eq!(std::fs::read_to_string(forms).expect("read"), "v1");
    }

    // A newer CLI's lock is left as it is, with a note.
    let newer = "{\"version\": 9, \"skills\": {}}";
    std::fs::write(&lock, newer).expect("write");
    let out = install_in(&e, Some(dir), "acme/skills", &files("v2"), &claude).expect("v2");
    assert!(out.note.is_some());
    assert_eq!(std::fs::read_to_string(&lock).expect("read"), newer);
}

#[test]
fn project_installs_need_a_known_project() {
    let (_home, _project, e) = known_project();
    let stranger = tempfile::tempdir().expect("tempdir");
    let err = install_in(
        &e,
        Some(stranger.path()),
        "acme/skills",
        &files("v1"),
        &agents(&["claude-code"]),
    );
    assert!(matches!(err, Err(Error::Refused(_))));
    assert!(!stranger.path().join(".agents").exists());
    assert!(list_backups(&e).is_empty());
}

#[test]
fn version_1_project_lock_is_upgraded_like_the_cli() {
    let (_home, project, e) = known_project();
    let dir = project.path();
    // A skill the old CLI installed, with its version 1 hash.
    let old = dir.join(".agents/skills/old");
    std::fs::create_dir_all(&old).expect("mkdir");
    std::fs::write(
        old.join("SKILL.md"),
        "---\nname: old\ndescription: Old one. Use for old things.\n---\n",
    )
    .expect("write");
    let legacy = crate::files::legacy_lock_hash(&old).expect("hash");
    std::fs::write(
        dir.join("skills-lock.json"),
        serde_json::json!({"version": 1, "skills": {
            "old": {"source": "o/r", "sourceType": "github", "computedHash": legacy},
            "edited": {"source": "o/r", "sourceType": "github", "computedHash": "stale"}
        }})
        .to_string(),
    )
    .expect("write");

    install_in(&e, Some(dir), "acme/skills", &files("v1"), &agents(&[])).expect("install");
    let crate::lock::LockState::Loaded(lock) = read_local(dir).expect("read") else {
        panic!("expected a lock");
    };
    assert_eq!(lock.version, 2);
    let files_of_old = crate::files::read_skill_files(&old).expect("read");
    assert_eq!(lock.skills["old"].computed_hash, lock_hash(&files_of_old));
    assert_eq!(lock.skills["edited"].computed_hash, "");
    assert_eq!(lock.skills["pdf"].source, "acme/skills");
}

/// A skill folder as `skills add -a <agent>` leaves it: real files, no link.
fn write_copy(dir: &Path, files: &FileMap) {
    for (rel, bytes) in files {
        let path = join_rel(dir, rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, bytes).expect("write");
    }
}

fn is_real_folder(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_dir())
}

#[test]
fn update_keeps_a_global_copy_where_it_is() {
    let home = tempfile::tempdir().expect("tempdir");
    let e = env(home.path());
    let copy = home.path().join(".claude/skills/pdf");
    write_copy(&copy, &files("v1"));
    // Recorded by the CLI, without an install mode and with a field this
    // version doesn't know.
    let mut lock = crate::lock::GlobalLock::default();
    let mut extra = Map::new();
    extra.insert("later".into(), serde_json::json!({"kept": true}));
    lock.skills.insert(
        "pdf".into(),
        GlobalLockEntry {
            source: "acme/skills".into(),
            source_type: "github".into(),
            source_url: "https://github.com/acme/skills.git".into(),
            git_ref: None,
            skill_path: Some("skills/pdf/SKILL.md".into()),
            skill_folder_hash: "abc".into(),
            installed_at: "2026-01-01T00:00:00.000Z".into(),
            updated_at: "2026-01-01T00:00:00.000Z".into(),
            plugin_name: None,
            install_mode: Some("copy".into()),
            extra: extra.clone(),
        },
    );
    crate::lock::write_global(&e, &lock).expect("lock");
    let entry = |e: &Env| {
        let lock = read_global(e).expect("lock").into_writable().expect("lock");
        lock.skills.get("pdf").cloned().expect("entry")
    };
    let before = entry(&e);

    let claude = agents(&["claude-code"]);
    let out = update_in(&e, None, "acme/skills", &files("v2"), &claude).expect("update");
    assert_eq!(out.linked, vec!["claude-code"]);
    assert!(is_real_folder(&copy));
    let forms = copy.join("references/forms.md");
    assert_eq!(std::fs::read_to_string(&forms).expect("read"), "v2");
    assert!(!home.path().join(".agents/skills").exists());
    let after = entry(&e);
    assert_eq!(after.install_mode, before.install_mode);
    assert_eq!(after.extra, extra);
    assert_eq!(after.installed_at, before.installed_at);
    let [backup] = list_backups(&e).try_into().expect("one backup");
    assert_eq!(backup.action, "update");

    undo(&e, &out.backup_id).expect("undo");
    assert!(is_real_folder(&copy));
    assert_eq!(std::fs::read_to_string(&forms).expect("read"), "v1");
    assert_eq!(entry(&e), before);
    assert!(!home.path().join(".agents/skills").exists());
}

#[test]
fn update_keeps_a_project_copy_where_it_is() {
    let (_home, project, e) = known_project();
    let dir = project.path();
    let copy = dir.join(".claude/skills/pdf");
    write_copy(&copy, &files("v1"));
    // `skills add -a claude-code` records no install mode: the copy is
    // found on disk.
    let lock_path = dir.join("skills-lock.json");
    std::fs::write(
        &lock_path,
        serde_json::json!({"version": 2, "skills": {"pdf": {
            "source": "acme/skills",
            "sourceUrl": "https://github.com/acme/skills.git",
            "sourceType": "github",
            "computedHash": lock_hash(&files("v1")),
            "subagents": ["reviewer"]
        }}})
        .to_string(),
    )
    .expect("write");
    let read = || -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(&lock_path).expect("lock")).expect("json")
    };
    let before = read();

    let claude = agents(&["claude-code", "codex"]);
    let out = update_in(&e, Some(dir), "acme/skills", &files("v2"), &claude).expect("update");
    assert_eq!(out.linked, vec!["claude-code"]);
    assert!(is_real_folder(&copy));
    let forms = copy.join("references/forms.md");
    assert_eq!(std::fs::read_to_string(&forms).expect("read"), "v2");
    assert!(!dir.join(".agents").exists());
    let crate::lock::LockState::Loaded(lock) = read_local(dir).expect("read") else {
        panic!("expected a lock");
    };
    let entry = &lock.skills["pdf"];
    assert_eq!(entry.computed_hash, lock_hash(&files("v2")));
    assert_eq!(
        entry.source_url.as_deref(),
        Some("https://github.com/acme/skills.git")
    );
    assert_eq!(entry.extra["subagents"], serde_json::json!(["reviewer"]));
    assert_eq!(entry.install_mode, None);
    let [backup] = list_backups(&e).try_into().expect("one backup");
    assert_eq!(backup.action, "update");

    undo(&e, &out.backup_id).expect("undo");
    assert!(is_real_folder(&copy));
    assert_eq!(std::fs::read_to_string(&forms).expect("read"), "v1");
    assert_eq!(read(), before);
    assert!(!dir.join(".agents").exists());
}

/// `skills add --copy` for a universal agent and Claude Code: a real folder
/// in `.agents/skills` and another in `.claude/skills`, no link.
#[test]
fn update_refreshes_every_copy_of_a_copied_install() {
    let check = |e: &Env, project: Option<&Path>, root: &Path| {
        let copies = [
            root.join(".agents/skills/pdf/references/forms.md"),
            root.join(".claude/skills/pdf/references/forms.md"),
        ];
        let read = |path: &Path| std::fs::read_to_string(path).expect("read");
        let both = agents(&["claude-code", "codex"]);
        let out = update_in(e, project, "acme/skills", &files("v2"), &both).expect("update");
        let mut linked = out.linked.clone();
        linked.sort_unstable();
        assert_eq!(linked, vec!["claude-code", "codex"]);
        for copy in &copies {
            assert_eq!(read(copy), "v2", "{}", copy.display());
            assert!(is_real_folder(
                copy.parent().and_then(Path::parent).expect("folder")
            ));
        }

        undo(e, &out.backup_id).expect("undo");
        for copy in &copies {
            assert_eq!(read(copy), "v1", "{}", copy.display());
        }
    };

    let home = tempfile::tempdir().expect("tempdir");
    let e = env(home.path());
    write_copy(&home.path().join(".agents/skills/pdf"), &files("v1"));
    write_copy(&home.path().join(".claude/skills/pdf"), &files("v1"));
    let mut lock = crate::lock::GlobalLock::default();
    lock.skills.insert(
        "pdf".into(),
        GlobalLockEntry {
            source: "acme/skills".into(),
            source_type: "github".into(),
            source_url: "https://github.com/acme/skills.git".into(),
            git_ref: None,
            skill_path: Some("skills/pdf/SKILL.md".into()),
            skill_folder_hash: "abc".into(),
            installed_at: "2026-01-01T00:00:00.000Z".into(),
            updated_at: "2026-01-01T00:00:00.000Z".into(),
            plugin_name: None,
            install_mode: Some("copy".into()),
            extra: Map::new(),
        },
    );
    crate::lock::write_global(&e, &lock).expect("lock");
    check(&e, None, home.path());

    let (_home, project, e) = known_project();
    let dir = project.path();
    write_copy(&dir.join(".agents/skills/pdf"), &files("v1"));
    write_copy(&dir.join(".claude/skills/pdf"), &files("v1"));
    std::fs::write(
        dir.join("skills-lock.json"),
        serde_json::json!({"version": 2, "skills": {"pdf": {
            "source": "acme/skills",
            "sourceType": "github",
            "computedHash": lock_hash(&files("v1")),
            "installMode": "copy"
        }}})
        .to_string(),
    )
    .expect("write");
    check(&e, Some(dir), dir);
}

#[test]
fn update_of_a_linked_install_and_install_over_a_copy_stay_canonical() {
    let home = tempfile::tempdir().expect("tempdir");
    let e = env(home.path());
    let claude = agents(&["claude-code"]);
    let canonical = home.path().join(".agents/skills/pdf");
    let in_claude = home.path().join(".claude/skills/pdf");

    // Canonical folder + link: updated there, the link stays.
    install(&e, "acme/skills", &files("v1"), &claude).expect("install");
    let up = update_in(&e, None, "acme/skills", &files("v2"), &claude).expect("update");
    assert_eq!(up.linked, vec!["claude-code"]);
    assert_eq!(std::fs::read_link(&in_claude).expect("link"), canonical);
    let forms = canonical.join("references/forms.md");
    assert_eq!(std::fs::read_to_string(&forms).expect("read"), "v2");
    undo(&e, &up.backup_id).expect("undo");
    assert_eq!(std::fs::read_to_string(&forms).expect("read"), "v1");
    assert_eq!(std::fs::read_link(&in_claude).expect("link"), canonical);

    // Install, unlike update, moves a copy to the canonical folder.
    let other = named("other", "v1");
    let copy = home.path().join(".claude/skills/other");
    write_copy(&copy, &other);
    install(&e, "acme/skills", &named("other", "v2"), &claude).expect("install");
    assert!(home.path().join(".agents/skills/other/SKILL.md").is_file());
    assert!(copy.symlink_metadata().expect("link").is_symlink());
}
