//! Editing a skill's SKILL.md.

use crate::env::Env;
use crate::error::{Error, Result};
use crate::lock::write_atomic;
use crate::scan::InstalledSkill;
use crate::skill_md;

use super::backup::{Backup, Item, Outcome};
use super::util::{copy_dir, ensure_managed};

/// Replaces a skill's SKILL.md with `text` after validating it. The whole
/// skill folder is copied into a backup first, so Undo restores it exactly.
/// Renaming is refused: the folder, agent links and lock entry are keyed by
/// the name.
pub fn edit_skill_md(env: &Env, skill: &InstalledSkill, text: &str) -> Result<Outcome> {
    let dir = skill
        .canonical_path
        .clone()
        .unwrap_or_else(|| skill.primary_path().to_path_buf());
    validate_skill_md(text, &skill.meta.name).map_err(Error::Parse)?;
    // Edit the real folder, not a link to it.
    let dir = std::fs::canonicalize(&dir).map_err(|e| Error::io(&dir, e))?;
    let real_file = dir.join(skill_md::SKILL_FILE);
    let link_path = skill
        .canonical_path
        .clone()
        .unwrap_or_else(|| skill.primary_path().to_path_buf());
    ensure_managed(env, None, &link_path)?;

    let mut backup = Backup::new(env, "edit", &skill.meta.name)?;
    let result = (|| -> Result<()> {
        let stored = "item-0".to_owned();
        copy_dir(&dir, &backup.dir.join(&stored))?;
        backup.m.items.push(Item {
            original: link_path.clone(),
            kind: "dir".into(),
            target: None,
            stored: Some(stored),
        });
        // Undo removes the edited folder and moves the copy back. If the
        // skill folder is itself a link, undo restores the folder's contents
        // in place instead (see `undo`).
        backup.m.created.push(link_path.clone());
        backup.save()?;
        write_atomic(&real_file, text.as_bytes())
    })();
    match result {
        Ok(()) => Ok(backup.outcome(Vec::new(), None)),
        Err(e) => {
            backup.rollback();
            Err(e)
        }
    }
}

/// Checks edited SKILL.md text: under 1 MiB, valid frontmatter with `name`
/// and `description`, and the same name as before.
pub fn validate_skill_md(text: &str, expected_name: &str) -> std::result::Result<(), String> {
    if text.len() as u64 > skill_md::MAX_SKILL_MD_BYTES {
        return Err("SKILL.md can't be larger than 1 MiB".into());
    }
    let meta = skill_md::parse(text)?;
    if meta.name != expected_name {
        return Err(format!(
            "The name must stay \"{expected_name}\": its folder, agent links and lockfile entry use it."
        ));
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::env::Scope;
    use crate::manage::install::install;
    use crate::manage::testkit::*;
    use crate::manage::undo::undo;
    use crate::manage::update::{compare, load_baselines, UpdateState};
    use crate::scan::scan_scope;
    use std::path::Path;

    #[test]
    fn edit_validates_backs_up_and_undoes() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        install(&e, "acme/skills", &files("v1"), &agents(&["claude-code"])).expect("install");
        let skill = scan_scope(&e, &Scope::Global).skills.remove(0);
        let md = home.path().join(".agents/skills/pdf/SKILL.md");
        let original = std::fs::read_to_string(&md).expect("read");

        // Renames and broken frontmatter are refused, and nothing changes.
        assert!(edit_skill_md(&e, &skill, "---\nname: other\ndescription: x\n---\n").is_err());
        assert!(edit_skill_md(&e, &skill, "no frontmatter").is_err());
        assert_eq!(std::fs::read_to_string(&md).expect("read"), original);

        let edited = "---\nname: pdf\ndescription: Edited. Use when testing.\n---\n# Mine\n";
        let out = edit_skill_md(&e, &skill, edited).expect("edit");
        assert_eq!(std::fs::read_to_string(&md).expect("read"), edited);
        // Other files are untouched.
        assert!(home
            .path()
            .join(".agents/skills/pdf/references/forms.md")
            .is_file());
        // The edit now counts as a local change.
        let local =
            crate::files::read_skill_files(&home.path().join(".agents/skills/pdf")).expect("read");
        let base = load_baselines(&e).get("pdf").cloned();
        assert_eq!(
            compare(&local, &files("v1"), base.as_deref()),
            UpdateState::EditedLocally
        );

        undo(&e, &out.backup_id).expect("undo");
        assert_eq!(std::fs::read_to_string(&md).expect("read"), original);
        assert!(home
            .path()
            .join(".claude/skills/pdf")
            .symlink_metadata()
            .is_ok());
    }

    #[test]
    fn a_link_inside_a_skill_survives_edit_and_undo() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        install(&e, "acme/skills", &files("v1"), &agents(&["claude-code"])).expect("install");
        let dir = home.path().join(".agents/skills/pdf");
        let link = dir.join("forms-link.md");
        std::os::unix::fs::symlink("references/forms.md", &link).expect("link");
        let skill = scan_scope(&e, &Scope::Global).skills.remove(0);

        let edited = "---\nname: pdf\ndescription: Edited. Use when testing.\n---\n# Mine\n";
        let out = edit_skill_md(&e, &skill, edited).expect("edit");
        undo(&e, &out.backup_id).expect("undo");
        assert_eq!(
            std::fs::read_link(&link).expect("still a link"),
            Path::new("references/forms.md")
        );
        assert_eq!(std::fs::read_to_string(&link).expect("read"), "v1");
        assert!(!std::fs::read_to_string(dir.join("SKILL.md"))
            .expect("read")
            .contains("Mine"));
    }

    #[test]
    fn undoing_an_edit_of_a_linked_skill_keeps_what_was_there() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        let real = home.path().join("mine/notes");
        std::fs::create_dir_all(&real).expect("mkdir");
        let original = "---\nname: notes\ndescription: Notes. Use when writing.\n---\n# Notes\n";
        std::fs::write(real.join("SKILL.md"), original).expect("write");
        let skills = home.path().join(".claude/skills");
        std::fs::create_dir_all(&skills).expect("mkdir");
        std::os::unix::fs::symlink(&real, skills.join("notes")).expect("link");
        let skill = scanned(&e, "notes");

        let edited = "---\nname: notes\ndescription: Edited. Use when testing.\n---\n# Mine\n";
        let out = edit_skill_md(&e, &skill, edited).expect("edit");
        // Work done after the edit.
        std::fs::write(real.join("later.md"), "later").expect("write");
        undo(&e, &out.backup_id).expect("undo");

        assert_eq!(
            std::fs::read_to_string(real.join("SKILL.md")).expect("read"),
            original
        );
        assert!(!real.join("later.md").exists());
        assert!(skills
            .join("notes")
            .symlink_metadata()
            .expect("link")
            .file_type()
            .is_symlink());
        let [kept] = crate::manage::backup::list_backups(&e)
            .try_into()
            .expect("one backup");
        let stored = crate::manage::backup::backups_dir(&e)
            .join(&kept.id)
            .join("item-0");
        assert_eq!(
            std::fs::read_to_string(stored.join("later.md")).expect("kept"),
            "later"
        );
        assert_eq!(
            std::fs::read_to_string(stored.join("SKILL.md")).expect("kept"),
            edited
        );
        // And that backup puts it back the same way.
        undo(&e, &kept.id).expect("undo the undo");
        assert_eq!(
            std::fs::read_to_string(real.join("later.md")).expect("back"),
            "later"
        );
    }
    #[test]
    fn an_undo_that_cant_empty_a_linked_skill_keeps_its_copy() {
        use crate::manage::backup::{backups_dir, list_backups};
        use crate::manage::util::test_volume::{set, Volume};
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        let real = home.path().join("mine/notes");
        std::fs::create_dir_all(&real).expect("mkdir");
        let original = "---\nname: notes\ndescription: Notes. Use when writing.\n---\n# Notes\n";
        std::fs::write(real.join("SKILL.md"), original).expect("write");
        let skills = home.path().join(".claude/skills");
        std::fs::create_dir_all(&skills).expect("mkdir");
        std::os::unix::fs::symlink(&real, skills.join("notes")).expect("link");
        let edited = "---\nname: notes\ndescription: Edited. Use when testing.\n---\n# Mine\n";
        let out = edit_skill_md(&e, &scanned(&e, "notes"), edited).expect("edit");
        std::fs::write(real.join("later.md"), "later").expect("write");

        // The contents are copied to a backup whole, then only partly removed.
        set(Volume::OtherAndBusy);
        assert!(undo(&e, &out.backup_id).is_err());
        set(Volume::Same);
        assert!(!real.join("later.md").exists(), "half removed");

        let all = list_backups(&e);
        assert!(all.iter().any(|b| b.id == out.backup_id), "can retry");
        let kept: Vec<_> = all.iter().filter(|b| b.id != out.backup_id).collect();
        let [kept] = kept.as_slice() else {
            panic!("one backup of the undo, got {}", kept.len());
        };
        let stored = backups_dir(&e).join(&kept.id).join("item-0");
        assert_eq!(
            std::fs::read_to_string(stored.join("later.md")).expect("kept"),
            "later"
        );
        assert_eq!(
            std::fs::read_to_string(stored.join("SKILL.md")).expect("kept"),
            edited
        );
        assert!(!real.with_extension("skillsmate-restore").exists());
        // And it brings the contents back.
        undo(&e, &kept.id).expect("undo the undo");
        assert_eq!(
            std::fs::read_to_string(real.join("later.md")).expect("back"),
            "later"
        );
    }
}
