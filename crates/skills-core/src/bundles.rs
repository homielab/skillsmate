//! The user's own groups of skills ("Web", "Writing"), kept in
//! `<data dir>/skill-groups.json`, and what switching one on or off in a
//! project changes in Claude Code's listing there.
//!
//! Whether a group is on isn't stored: it is on when none of its skills is
//! off, so a change made elsewhere never leaves it wrong.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::env::Env;
use crate::error::{Error, Result};
use crate::lock::write_atomic;
use crate::manage::Visibility;

const FILE: &str = "skill-groups.json";
const VERSION: u32 = 1;
const MAX_NAME_CHARS: usize = 40;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bundle {
    pub name: String,
    /// Frontmatter names of global skills.
    pub skills: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct Stored {
    version: u32,
    groups: Vec<Bundle>,
}

fn path(env: &Env) -> PathBuf {
    env.data_dir().join(FILE)
}

/// The saved groups. A file that can't be read is an error, never "no
/// groups", so saving can't wipe it.
pub fn load(env: &Env) -> Result<Vec<Bundle>> {
    let path = path(env);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(Error::io(&path, e)),
    };
    let stored: Stored = serde_json::from_str(&text).map_err(|e| Error::Json {
        path: path.clone(),
        source: e,
    })?;
    if stored.version != VERSION {
        return Err(Error::Refused(format!(
            "{} is from a newer SkillsMate, so it was left untouched.",
            path.display()
        )));
    }
    Ok(stored.groups)
}

fn store(env: &Env, groups: Vec<Bundle>) -> Result<()> {
    let path = path(env);
    let json = serde_json::to_string_pretty(&Stored {
        version: VERSION,
        groups,
    })
    .map_err(|e| Error::Json {
        path: path.clone(),
        source: e,
    })?;
    write_atomic(&path, json.as_bytes())
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Adds a group, or replaces the one called `old`.
pub fn save(env: &Env, old: Option<&str>, mut group: Bundle) -> Result<()> {
    group.name = group.name.trim().to_owned();
    if group.name.is_empty() || group.name.chars().count() > MAX_NAME_CHARS {
        return Err(Error::Refused(format!(
            "Give the group a name of up to {MAX_NAME_CHARS} characters."
        )));
    }
    if group.skills.is_empty() {
        return Err(Error::Refused("Pick at least one skill.".into()));
    }
    let mut groups = load(env)?;
    let at = old.and_then(|old| groups.iter().position(|g| g.name == old));
    if groups
        .iter()
        .enumerate()
        .any(|(i, g)| Some(i) != at && same(&g.name, &group.name))
    {
        return Err(Error::Refused(format!(
            "There is already a group called {}.",
            group.name
        )));
    }
    match at {
        Some(i) => groups[i] = group,
        None => groups.push(group),
    }
    groups.sort_by_key(|g| g.name.to_lowercase());
    store(env, groups)
}

/// Deletes a group. Its skills and their listing stay as they are.
pub fn delete(env: &Env, name: &str) -> Result<()> {
    let mut groups = load(env)?;
    groups.retain(|g| g.name != name);
    store(env, groups)
}

/// Whether a group is on where `is_off` says which skills are off.
pub fn is_on(group: &Bundle, is_off: impl Fn(&str) -> bool) -> bool {
    !group.skills.iter().any(|s| is_off(s))
}

/// The listing changes that switch `name` on or off. A skill that another
/// group still needs stays on, and one that is listed by name only stays so.
pub fn switch(
    groups: &[Bundle],
    name: &str,
    on: bool,
    is_off: impl Fn(&str) -> bool,
) -> Vec<(String, Visibility)> {
    let Some(group) = groups.iter().find(|g| g.name == name) else {
        return Vec::new();
    };
    let needed = |skill: &str| {
        groups
            .iter()
            .filter(|g| g.name != name && is_on(g, &is_off))
            .any(|g| g.skills.iter().any(|s| s == skill))
    };
    group
        .skills
        .iter()
        .filter(|s| is_off(s) == on)
        .filter(|s| on || !needed(s))
        .map(|s| {
            let to = if on { Visibility::On } else { Visibility::Off };
            (s.clone(), to)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundle(name: &str, skills: &[&str]) -> Bundle {
        Bundle {
            name: name.into(),
            skills: skills.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    #[test]
    fn groups_are_saved_renamed_and_deleted() {
        let home = tempfile::tempdir().expect("tempdir");
        let env = Env::new(home.path().into(), []);
        assert_eq!(load(&env).expect("none yet"), []);
        save(&env, None, bundle(" Web ", &["react"])).expect("save");
        save(&env, None, bundle("Docs", &["pdf"])).expect("save");
        assert!(save(&env, None, bundle("web", &["x"])).is_err(), "taken");
        assert!(save(&env, None, bundle("", &["x"])).is_err());
        assert!(save(&env, None, bundle("Empty", &[])).is_err());

        save(&env, Some("Web"), bundle("Site", &["react", "css"])).expect("rename");
        assert_eq!(
            load(&env).expect("load"),
            [bundle("Docs", &["pdf"]), bundle("Site", &["react", "css"])]
        );
        delete(&env, "Docs").expect("delete");
        assert_eq!(load(&env).expect("load").len(), 1);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_never_overwritten() {
        let home = tempfile::tempdir().expect("tempdir");
        let env = Env::new(home.path().into(), []);
        save(&env, None, bundle("Web", &["react"])).expect("save");
        for text in ["not json", r#"{"version": 9, "groups": []}"#] {
            std::fs::write(path(&env), text).expect("write");
            assert!(save(&env, None, bundle("New", &["a"])).is_err());
            assert!(delete(&env, "Web").is_err());
            assert_eq!(std::fs::read_to_string(path(&env)).expect("read"), text);
        }
    }

    #[test]
    fn switching_a_group_spares_skills_another_group_needs() {
        let groups = [bundle("Web", &["react", "pdf"]), bundle("Docs", &["pdf"])];
        let none_off = |_: &str| false;
        assert_eq!(
            switch(&groups, "Web", false, none_off),
            [("react".to_owned(), Visibility::Off)]
        );
        // With Web off, nothing holds pdf anymore.
        let react_off = |s: &str| s == "react";
        assert!(!is_on(&groups[0], react_off) && is_on(&groups[1], react_off));
        assert_eq!(
            switch(&groups, "Docs", false, react_off),
            [("pdf".to_owned(), Visibility::Off)]
        );
        assert_eq!(
            switch(&groups, "Web", true, react_off),
            [("react".to_owned(), Visibility::On)]
        );
        assert!(switch(&groups, "Web", true, none_off).is_empty());
        assert!(switch(&groups, "Gone", true, none_off).is_empty());
    }
}
