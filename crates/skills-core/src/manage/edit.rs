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
}
