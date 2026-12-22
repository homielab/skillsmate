//! Removing a skill, and adding it to or taking it from one agent.

use crate::agents::Agent;
use crate::env::{Env, Scope};
use crate::error::{Error, Result};
use crate::lock::read_local;
use crate::scan::{InstalledSkill, LinkKind};
use std::path::Path;

use super::backup::{Backup, Outcome};
use super::update::{load_baselines, set_baseline};
use super::util::{ensure_known_project, is_link_to, link_dir, update_local_lock, update_lock};

/// Removes a global skill: its main folder, agent links and copies, and its
/// lock entry. Everything goes to a backup.
pub fn remove(env: &Env, skill: &InstalledSkill) -> Result<Outcome> {
    let project = match &skill.scope {
        Scope::Global => None,
        Scope::Project(dir) => {
            ensure_known_project(env, dir)?;
            read_local(dir)?;
            Some(dir.as_path())
        }
    };
    let mut backup = Backup::new_in(env, project, "remove", &skill.meta.name)?;
    let result = (|| -> Result<Option<String>> {
        if project.is_none() {
            // First, so a rollback puts the same one back.
            keep_baseline(env, &mut backup)?;
        }
        for install in &skill.installs {
            if install.kind != LinkKind::Canonical
                && Some(&install.path) != skill.canonical_path.as_ref()
                && install.path.symlink_metadata().is_ok()
            {
                backup.stash(&install.path)?;
            }
        }
        if let Some(c) = &skill.canonical_path {
            if c.symlink_metadata().is_ok() {
                backup.stash(c)?;
            }
        }
        if let Some(dir) = project {
            return update_local_lock(dir, &mut backup, &skill.meta.name, |_| None);
        }
        let note = update_lock(env, &mut backup, &skill.meta.name, |_| None)?;
        set_baseline(env, &skill.meta.name, None)?;
        Ok(note)
    })();
    match result {
        Ok(note) => Ok(backup.outcome(Vec::new(), note)),
        Err(e) => {
            backup.rollback();
            Err(e)
        }
    }
}

/// Whether `skill` would be left to no agent once `agent` lost it. Like the
/// CLI, an agent that only reads the canonical folder counts when it is
/// installed on this machine; one with its own link or copy always counts.
pub fn is_last_agent(env: &Env, skill: &InstalledSkill, agent: &str) -> bool {
    !skill.installs.iter().any(|i| {
        i.agent != agent
            && i.agent != "universal"
            && (i.kind != LinkKind::Canonical
                || Agent::by_id(i.agent).is_some_and(|a| a.is_detected(env, None)))
    })
}

/// The link or copy `agent` has of `skill` in its own folder. Empty when it
/// reads the skill from the canonical folder.
pub(super) fn own_installs<'s>(skill: &'s InstalledSkill, agent: &str) -> Vec<&'s Path> {
    skill
        .installs
        .iter()
        .filter(|i| {
            i.agent == agent
                && i.kind != LinkKind::Canonical
                && Some(&i.path) != skill.canonical_path.as_ref()
        })
        .map(|i| i.path.as_path())
        .collect()
}

/// Remembers the skill's update baseline, which undo puts back.
pub(super) fn keep_baseline(env: &Env, backup: &mut Backup<'_>) -> Result<()> {
    backup.m.baseline_before = load_baselines(env).get(&backup.m.skill).cloned();
    backup.save()
}

/// Gives one more agent a global skill: a link in the agent's skills folder
/// to the canonical copy, like the CLI's `skills add -g -a <agent>` for a
/// skill already installed. The lockfile doesn't record agents, so it stays
/// as it is.
pub fn link_agent(env: &Env, skill: &InstalledSkill, agent: Agent) -> Result<Outcome> {
    let scope = Scope::Global;
    let canonical = match (&skill.scope, &skill.canonical_path) {
        (Scope::Global, Some(c)) => c,
        _ => {
            return Err(Error::Parse(
                "only a global skill in ~/.agents/skills can be linked for another agent".into(),
            ))
        }
    };
    if agent.reads_canonical(&scope) {
        return Err(Error::Parse(format!(
            "{} already reads ~/.agents/skills",
            agent.display_name()
        )));
    }
    let dir = agent.skills_dir(env, &scope).ok_or_else(|| {
        Error::Parse(format!(
            "{} has no global skills folder",
            agent.display_name()
        ))
    })?;
    let link = dir.join(&skill.dir_name);
    let mut backup = Backup::new(env, "link", &skill.meta.name)?;
    let result = (|| -> Result<()> {
        keep_baseline(env, &mut backup)?;
        if is_link_to(&link, canonical) {
            return Ok(());
        }
        if link.symlink_metadata().is_ok() {
            backup.stash(&link)?;
        }
        std::fs::create_dir_all(&dir).map_err(|e| Error::io(&dir, e))?;
        link_dir(canonical, &link)?;
        backup.created(&link)
    })();
    match result {
        Ok(()) => Ok(backup.outcome(vec![agent.id()], None)),
        Err(e) => {
            backup.rollback();
            Err(e)
        }
    }
}

/// Takes a global skill away from one agent: its link or copy in that
/// agent's folder goes to a backup, like the CLI's `skills remove -g -a
/// <agent>`. The canonical copy and the lock entry stay while another agent
/// has the skill; taking it from the last one is [`remove`].
pub fn unlink_agent(env: &Env, skill: &InstalledSkill, agent: &str) -> Result<Outcome> {
    if !matches!(skill.scope, Scope::Global) {
        return Err(Error::Parse(
            "only a global skill can be removed from one agent".into(),
        ));
    }
    if is_last_agent(env, skill, agent) {
        return remove(env, skill);
    }
    let paths = own_installs(skill, agent);
    if paths.is_empty() {
        return Err(Error::Parse(
            "that agent reads the skill from ~/.agents/skills, which other agents use too".into(),
        ));
    }
    let mut backup = Backup::new(env, "unlink", &skill.meta.name)?;
    let result = (|| -> Result<()> {
        keep_baseline(env, &mut backup)?;
        for path in paths {
            if path.symlink_metadata().is_ok() {
                backup.stash(path)?;
            }
        }
        Ok(())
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
    use crate::manage::backup::list_backups;
    use crate::manage::install::install;
    use crate::manage::testkit::*;
    use crate::manage::undo::undo;
    use crate::scan::scan_scope;

    #[test]
    fn agent_is_linked_and_unlinked_alone() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        install(&e, "acme/skills", &files("v1"), &agents(&["claude-code"])).expect("install");
        let canonical = home.path().join(".agents/skills/pdf");
        let claude = home.path().join(".claude/skills/pdf");
        let cursor = Agent::all()
            .find(|a| {
                a.id() != "claude-code"
                    && a.supports_global()
                    && !a.reads_canonical(&Scope::Global)
                    && a.skills_dir(&e, &Scope::Global) != Some(home.path().join(".claude/skills"))
            })
            .expect("another linking agent");
        let cursor_link = cursor
            .skills_dir(&e, &Scope::Global)
            .expect("cursor dir")
            .join("pdf");
        let lock_before =
            std::fs::read(home.path().join(".agents/.skill-lock.json")).expect("lock");
        let same_lock = || {
            std::fs::read(home.path().join(".agents/.skill-lock.json")).expect("lock")
                == lock_before
        };
        assert!(
            !cursor.reads_canonical(&Scope::Global),
            "test needs a linking agent"
        );

        // Link: only that agent's link appears; the lockfile is untouched.
        let before = agents_of(&scanned(&e, "pdf")).len();
        let out = link_agent(&e, &scanned(&e, "pdf"), cursor).expect("link");
        assert_eq!(out.linked, vec![cursor.id()]);
        assert!(is_link_to(&cursor_link, &canonical));
        assert!(is_link_to(&claude, &canonical));
        assert_eq!(agents_of(&scanned(&e, "pdf")).len(), before + 1);
        assert!(same_lock());
        undo(&e, &out.backup_id).expect("undo link");
        assert!(cursor_link.symlink_metadata().is_err());
        assert!(load_baselines(&e).contains_key("pdf"));

        // Unlink: the other agent, the canonical copy and the lock stay.
        link_agent(&e, &scanned(&e, "pdf"), cursor).expect("link again");
        let skill = scanned(&e, "pdf");
        assert!(!is_last_agent(&e, &skill, "claude-code"));
        let out = unlink_agent(&e, &skill, "claude-code").expect("unlink");
        assert!(claude.symlink_metadata().is_err());
        assert!(is_link_to(&cursor_link, &canonical));
        assert!(canonical.join("SKILL.md").is_file());
        assert!(same_lock());
        assert!(!agents_of(&scanned(&e, "pdf")).contains(&"claude-code"));
        undo(&e, &out.backup_id).expect("undo unlink");
        assert!(is_link_to(&claude, &canonical));
        assert!(load_baselines(&e).contains_key("pdf"));
    }

    #[test]
    fn unlinking_the_last_agent_removes_the_skill() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        install(&e, "acme/skills", &files("v1"), &agents(&["claude-code"])).expect("install");
        // As on a machine with no other agent installed (an app in
        // /Applications can make one count on the machine running the test).
        let mut skill = scanned(&e, "pdf");
        skill
            .installs
            .retain(|i| i.agent == "claude-code" || i.agent == "universal");
        assert!(is_last_agent(&e, &skill, "claude-code"));

        // An agent that isn't installed and only reads the shared folder
        // doesn't keep the skill; one with its own link does.
        let mut shared = skill.clone();
        shared.installs.push(crate::scan::AgentInstall {
            agent: "no-such-agent",
            path: home.path().join(".agents/skills/pdf"),
            kind: LinkKind::Canonical,
        });
        assert!(is_last_agent(&e, &shared, "claude-code"));
        shared.installs[0].kind = LinkKind::Symlink;
        shared.installs.last_mut().expect("pushed").kind = LinkKind::Symlink;
        assert!(!is_last_agent(&e, &shared, "claude-code"));

        let out = unlink_agent(&e, &skill, "claude-code").expect("unlink");
        assert!(!home.path().join(".agents/skills/pdf").exists());
        assert!(home
            .path()
            .join(".claude/skills/pdf")
            .symlink_metadata()
            .is_err());
        assert!(lock_names(&e).is_empty());

        undo(&e, &out.backup_id).expect("undo");
        assert_eq!(agents_of(&scanned(&e, "pdf")), vec!["claude-code"]);
        assert_eq!(lock_names(&e), vec!["pdf"]);
    }

    #[test]
    fn agents_reading_the_shared_folder_are_not_linked_or_unlinked() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        install(&e, "acme/skills", &files("v1"), &agents(&["claude-code"])).expect("install");
        let shared = Agent::all()
            .find(|a| a.id() != "universal" && a.reads_canonical(&Scope::Global))
            .expect("an agent that reads ~/.agents/skills");
        assert!(link_agent(&e, &scanned(&e, "pdf"), shared).is_err());
        let mut skill = scanned(&e, "pdf");
        skill.installs.push(crate::scan::AgentInstall {
            agent: shared.id(),
            path: home.path().join(".agents/skills/pdf"),
            kind: LinkKind::Canonical,
        });
        assert!(unlink_agent(&e, &skill, shared.id()).is_err());
        assert!(home.path().join(".agents/skills/pdf/SKILL.md").is_file());
    }

    #[test]
    fn remove_moves_everything_to_backup_and_undo_restores() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        install(&e, "acme/skills", &files("v1"), &agents(&["claude-code"])).expect("install");
        let skill = scan_scope(&e, &Scope::Global).skills.remove(0);

        let out = remove(&e, &skill).expect("remove");
        let canonical = home.path().join(".agents/skills/pdf");
        assert!(!canonical.exists());
        assert!(home
            .path()
            .join(".claude/skills/pdf")
            .symlink_metadata()
            .is_err());
        assert!(lock_names(&e).is_empty());
        assert_eq!(list_backups(&e)[0].action, "remove");

        undo(&e, &out.backup_id).expect("undo");
        assert!(canonical.join("SKILL.md").is_file());
        assert!(home
            .path()
            .join(".claude/skills/pdf")
            .symlink_metadata()
            .is_ok());
        assert_eq!(lock_names(&e), vec!["pdf"]);
    }
}
