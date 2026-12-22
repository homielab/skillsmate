//! How Claude Code lists a skill: `skillOverrides` in its settings.

use crate::env::Env;
use crate::error::{Error, Result};
use crate::listing::{overrides_file, settings_below, Override};
use crate::lock::write_atomic;
use crate::projects::read_capped;
use serde_json::Map;
use std::path::Path;

use super::backup::{Backup, Item, Manifest, Outcome};
use super::util::{ensure_known_project, is_plain_name};

pub(super) const SETTINGS_ACTION: &str = "settings";
const OVERRIDES_KEY: &str = "skillOverrides";

/// How Claude Code should list a skill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    /// Name and description.
    On,
    /// Name only: it stays usable and stops taking listing budget.
    NameOnly,
    /// Hidden from the model and from the `/` menu.
    Off,
}

/// Whether `path` is a Claude Code settings file SkillsMate may write.
pub(super) fn is_settings_file(env: &Env, path: &Path) -> bool {
    if path == overrides_file(env, None) {
        return true;
    }
    path.parent()
        .and_then(Path::parent)
        .is_some_and(|project| path == overrides_file(env, Some(project)))
}

/// Sets how Claude Code lists skills, for one project (its
/// `.claude/settings.local.json`) or for every project (the user's
/// `settings.json`), by editing `skillOverrides`. Everything else in the file
/// is kept. The file as it was goes into a backup, so [`undo`](super::undo()) restores it.
pub fn set_visibility(
    env: &Env,
    project: Option<&Path>,
    changes: &[(String, Visibility)],
    label: &str,
) -> Result<Outcome> {
    if let Some(dir) = project {
        ensure_known_project(env, dir)?;
    }
    let path = overrides_file(env, project);
    let existed = path.symlink_metadata().is_ok();
    let untouched = || {
        Error::Refused(format!(
            "{} isn't a settings file SkillsMate can read, so it was left untouched.",
            path.display()
        ))
    };
    let mut root = if existed {
        let text = read_capped(&path).ok_or_else(untouched)?;
        match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(serde_json::Value::Object(map)) => map,
            _ => return Err(untouched()),
        }
    } else {
        Map::new()
    };
    let mut overrides = match root.get(OVERRIDES_KEY) {
        None => Map::new(),
        Some(serde_json::Value::Object(map)) => map.clone(),
        Some(_) => return Err(untouched()),
    };

    // "On" is the absence of an entry, unless a setting Claude Code reads
    // earlier turns the skill down: then it has to be said.
    let below = settings_below(env, project);
    for (skill, visibility) in changes {
        let value = match visibility {
            Visibility::On if below.state(skill) == Override::On => None,
            Visibility::On => Some("on"),
            Visibility::NameOnly => Some("name-only"),
            Visibility::Off => Some("off"),
        };
        match value {
            Some(v) => {
                overrides.insert(skill.clone(), serde_json::Value::String(v.to_owned()));
            }
            None => {
                overrides.shift_remove(skill);
            }
        }
    }
    if overrides.is_empty() {
        root.shift_remove(OVERRIDES_KEY);
    } else {
        root.insert(
            OVERRIDES_KEY.to_owned(),
            serde_json::Value::Object(overrides),
        );
    }
    let mut text = serde_json::to_string_pretty(&serde_json::Value::Object(root)).map_err(|e| {
        Error::Json {
            path: path.clone(),
            source: e,
        }
    })?;
    text.push('\n');

    let mut backup = Backup::new(env, SETTINGS_ACTION, label)?;
    if existed {
        let stored = "item-0".to_owned();
        std::fs::copy(&path, backup.dir.join(&stored)).map_err(|e| Error::io(&path, e))?;
        backup.m.items.push(Item {
            original: path.clone(),
            kind: "file".into(),
            target: None,
            stored: Some(stored),
        });
        backup.save()?;
    } else {
        backup.created(&path)?;
    }
    if let Err(e) = write_atomic(&path, text.as_bytes()) {
        backup.rollback();
        return Err(e);
    }
    Ok(backup.outcome(Vec::new(), None))
}

/// Puts `skillOverrides` back as it was before [`set_visibility`], in the
/// settings file as it is now: whatever Claude Code or the user wrote to it
/// since stays.
pub(super) fn undo_settings(env: &Env, dir: &Path, m: &Manifest) -> Result<()> {
    let corrupt = || Error::Parse("corrupt backup manifest".into());
    // Check everything before changing anything.
    let mut puts: Vec<(&Path, Option<serde_json::Value>, Option<Before>)> = Vec::new();
    for path in &m.created {
        if !is_settings_file(env, path) {
            return Err(corrupt());
        }
        // The file wasn't there, so neither was the key.
        puts.push((path, None, None));
    }
    for item in &m.items {
        let (true, "file", Some(stored)) = (
            is_settings_file(env, &item.original),
            item.kind.as_str(),
            &item.stored,
        ) else {
            return Err(corrupt());
        };
        if !is_plain_name(stored) {
            return Err(corrupt());
        }
        let stored = dir.join(stored);
        let text = std::fs::read_to_string(&stored).map_err(|e| Error::io(&stored, e))?;
        let Ok(serde_json::Value::Object(old)) = serde_json::from_str(&text) else {
            return Err(corrupt());
        };
        let overrides = old.get(OVERRIDES_KEY).cloned();
        puts.push((&item.original, overrides, Some(Before { root: old, text })));
    }
    for (path, overrides, before) in puts {
        let ours = m.created.iter().any(|c| c == path);
        put_overrides(path, overrides, ours, before.as_ref())?;
    }
    Ok(())
}

/// A settings file as it was before the change.
struct Before {
    root: Map<String, serde_json::Value>,
    text: String,
}

/// Sets `skillOverrides` in the settings file `path` to `overrides`, or
/// removes the key. `ours` = SkillsMate created the file, so it goes when
/// nothing else is left in it. When the result says what `before` said, the
/// file gets its old text back, formatting included.
fn put_overrides(
    path: &Path,
    overrides: Option<serde_json::Value>,
    ours: bool,
    before: Option<&Before>,
) -> Result<()> {
    let mut root = if path.symlink_metadata().is_ok() {
        let now = read_capped(path)
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok());
        match now {
            Some(serde_json::Value::Object(map)) => map,
            _ => {
                return Err(Error::Refused(format!(
                "{} isn't a settings file SkillsMate can read anymore, so it was left untouched.",
                path.display()
            )))
            }
        }
    } else if overrides.is_none() {
        // Deleted since, and there is nothing to put back.
        return Ok(());
    } else {
        Map::new()
    };
    match overrides {
        Some(value) => {
            root.insert(OVERRIDES_KEY.to_owned(), value);
        }
        None => {
            root.shift_remove(OVERRIDES_KEY);
        }
    }
    if ours && root.is_empty() {
        return std::fs::remove_file(path).map_err(|e| Error::io(path, e));
    }
    if let Some(before) = before.filter(|b| b.root == root) {
        return write_atomic(path, before.text.as_bytes());
    }
    let mut text = serde_json::to_string_pretty(&serde_json::Value::Object(root)).map_err(|e| {
        Error::Json {
            path: path.to_path_buf(),
            source: e,
        }
    })?;
    text.push('\n');
    write_atomic(path, text.as_bytes())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::manage::backup::list_backups;
    use crate::manage::testkit::*;
    use crate::manage::undo::undo;

    #[test]
    fn visibility_edits_only_skill_overrides_and_undoes() {
        let home = tempfile::tempdir().expect("tempdir");
        let project = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        let claude = home.path().join(".claude");
        std::fs::create_dir_all(&claude).expect("mkdir");
        let user = claude.join("settings.json");
        let before = "{\n  \"model\": \"x\",\n  \"skillOverrides\": {\n    \"old\": \"off\"\n  },\n  \"env\": {}\n}\n";
        std::fs::write(&user, before).expect("write");
        std::fs::write(
            home.path().join(".claude.json"),
            serde_json::json!({"projects": {project.path().to_string_lossy(): {}}}).to_string(),
        )
        .expect("write");

        // For every project: other keys and their order stay.
        let out = set_visibility(
            &e,
            None,
            &[
                ("lint".into(), Visibility::NameOnly),
                ("old".into(), Visibility::On),
            ],
            "2 skills",
        )
        .expect("set");
        assert_eq!(
            std::fs::read_to_string(&user).expect("read"),
            "{\n  \"model\": \"x\",\n  \"skillOverrides\": {\n    \"lint\": \"name-only\"\n  },\n  \"env\": {}\n}\n"
        );
        assert_eq!(undo(&e, &out.backup_id).expect("undo"), "2 skills");
        assert_eq!(std::fs::read_to_string(&user).expect("read"), before);

        // For one project: a new local file; "on" is spelled out because the
        // user's settings turn the skill off.
        let local = project.path().join(".claude").join("settings.local.json");
        let out = set_visibility(
            &e,
            Some(project.path()),
            &[
                ("old".into(), Visibility::On),
                ("lint".into(), Visibility::Off),
            ],
            "2 skills",
        )
        .expect("set");
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&local).expect("read")).expect("json");
        assert_eq!(
            json,
            serde_json::json!({"skillOverrides": {"old": "on", "lint": "off"}})
        );
        undo(&e, &out.backup_id).expect("undo");
        assert!(!local.exists());

        // Removing the last entry removes the key.
        set_visibility(&e, None, &[("old".into(), Visibility::On)], "old").expect("set");
        assert!(!std::fs::read_to_string(&user)
            .expect("read")
            .contains("skillOverrides"));
    }

    #[test]
    fn visibility_refuses_unknown_projects_and_unreadable_settings() {
        let home = tempfile::tempdir().expect("tempdir");
        let stranger = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        let change = [("lint".to_owned(), Visibility::Off)];
        assert!(set_visibility(&e, Some(stranger.path()), &change, "lint").is_err());
        assert!(!stranger.path().join(".claude").exists());

        let claude = home.path().join(".claude");
        std::fs::create_dir_all(&claude).expect("mkdir");
        for broken in ["{ not json", "[]", "{\"skillOverrides\": 3}"] {
            std::fs::write(claude.join("settings.json"), broken).expect("write");
            assert!(set_visibility(&e, None, &change, "lint").is_err());
            assert_eq!(
                std::fs::read_to_string(claude.join("settings.json")).expect("read"),
                broken
            );
        }
        assert!(list_backups(&e).is_empty());
    }

    #[test]
    fn undoing_visibility_keeps_what_was_written_since() {
        let home = tempfile::tempdir().expect("tempdir");
        let project = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        let claude = home.path().join(".claude");
        std::fs::create_dir_all(&claude).expect("mkdir");
        let user = claude.join("settings.json");
        std::fs::write(&user, r#"{"model": "x", "skillOverrides": {"old": "off"}}"#)
            .expect("write");
        std::fs::write(
            home.path().join(".claude.json"),
            serde_json::json!({"projects": {project.path().to_string_lossy(): {}}}).to_string(),
        )
        .expect("write");
        let read = |path: &Path| -> serde_json::Value {
            serde_json::from_str(&std::fs::read_to_string(path).expect("read")).expect("json")
        };
        let change = [("lint".to_owned(), Visibility::Off)];

        // Claude Code writes to the file after the change.
        let out = set_visibility(&e, None, &change, "lint").expect("set");
        let mut now = read(&user);
        now["model"] = "y".into();
        now["enabledPlugins"] = serde_json::json!({"art@market": true});
        std::fs::write(&user, now.to_string()).expect("write");
        undo(&e, &out.backup_id).expect("undo");
        assert_eq!(
            read(&user),
            serde_json::json!({
                "model": "y",
                "skillOverrides": {"old": "off"},
                "enabledPlugins": {"art@market": true},
            })
        );

        // A file the change created stays when something else is in it now.
        let local = project.path().join(".claude").join("settings.local.json");
        let out = set_visibility(&e, Some(project.path()), &change, "lint").expect("set");
        let mut now = read(&local);
        now["permissions"] = serde_json::json!({"allow": ["Bash(ls)"]});
        std::fs::write(&local, now.to_string()).expect("write");
        undo(&e, &out.backup_id).expect("undo");
        assert_eq!(
            read(&local),
            serde_json::json!({"permissions": {"allow": ["Bash(ls)"]}})
        );

        // A file that can't be read anymore is left as it is.
        let out = set_visibility(&e, None, &change, "lint").expect("set");
        std::fs::write(&user, "{ not json").expect("write");
        assert!(undo(&e, &out.backup_id).is_err());
        assert_eq!(std::fs::read_to_string(&user).expect("read"), "{ not json");
    }
}
