//! "Install from…": skills from a GitHub repo or a folder on this computer,
//! for skills that aren't listed on skills.sh.
//!
//! [`look`] finds the skills and remembers them; [`prepare`] fetches the
//! chosen ones, scans them and returns the confirmation. Nothing is written
//! before the user confirms.

use std::path::PathBuf;

use skills_core::files::script_files;
use skills_core::health::pretty_path;
use skills_core::security;
use skills_core::source::{self, Found, GitHubClient, Repo, RepoTree, Source, MAX_SKILLS};
use skills_core::Error;

use crate::data::actions::{agent_choices, ask, risk_note, Confirm, FromItem, Pending};
use crate::data::state::{blocking, plural, AppState};

/// What the last [`look`] found.
#[derive(Clone)]
pub enum Looked {
    GitHub {
        repo: Repo,
        tree: RepoTree,
        found: Vec<Found>,
    },
    Local {
        root: PathBuf,
        found: Vec<Found>,
    },
}

/// The skills of a source, to choose from.
#[derive(Debug, Clone)]
pub struct SourceList {
    /// Where they are from: `owner/repo` or the folder.
    pub from: String,
    /// "3 skills", plus what the user should know about the list.
    pub note: String,
    pub skills: Vec<SourceSkill>,
}

#[derive(Debug, Clone)]
pub struct SourceSkill {
    /// Frontmatter name; what [`prepare`] takes.
    pub key: String,
    pub name: String,
    pub description: String,
    /// Where it sits in the source.
    pub path: String,
    /// "Installed" or "Installed, will be replaced"; empty for a new skill.
    pub status: String,
    /// It can't be installed from here (a local skill that already exists).
    pub blocked: bool,
}

fn message(e: Error) -> String {
    match e {
        Error::Http(_) => {
            t!("Couldn't reach GitHub. Check your connection and try again.").to_owned()
        }
        other => other.to_string(),
    }
}

/// Finds the skills in what the user typed or picked. Fetches from GitHub
/// for a repo; changes nothing.
pub async fn look(state: &AppState, input: String) -> Result<SourceList, String> {
    let env = state.env()?;
    state.lock().source = None;
    let (looked, from, unreadable, cut) =
        match source::parse(&input, env.home()).map_err(message)? {
            Source::GitHub(repo) => {
                let client = GitHubClient::new().map_err(message)?;
                let tree = client.tree(&repo).await.map_err(message)?;
                let (found, unreadable) = client.skills(&repo, &tree).await.map_err(message)?;
                let mut from = repo.owner_repo.clone();
                if let Some(sub) = &repo.subpath {
                    from.push_str(&format!("/{sub}"));
                }
                if let Some(r) = &repo.git_ref {
                    from.push_str(&t!(" at {}", r));
                }
                let cut = tree.truncated;
                (Looked::GitHub { repo, tree, found }, from, unreadable, cut)
            }
            Source::Local(root) => {
                let dir = root.clone();
                let (found, unreadable) = blocking(move || source::local_skills(&dir))
                    .await?
                    .map_err(message)?;
                let from = pretty_path(&root, env.home());
                (Looked::Local { root, found }, from, unreadable, false)
            }
        };
    let (found, local) = match &looked {
        Looked::GitHub { found, .. } => (found, false),
        Looked::Local { found, .. } => (found, true),
    };
    if found.is_empty() {
        return Err(if unreadable > 0 {
            t!(
                "No skills found in {}: {} couldn't be read (it needs a name and a description).",
                from,
                plural(unreadable, "SKILL.md file", "SKILL.md files")
            )
        } else {
            t!(
                "No skills found in {}. A skill is a folder with a SKILL.md file.",
                from
            )
        });
    }
    let skills = {
        let st = state.lock();
        found
            .iter()
            .map(|f| {
                let installed = st.library.skills.iter().any(|s| s.meta.name == f.meta.name);
                SourceSkill {
                    key: f.meta.name.clone(),
                    name: f.meta.display_name(),
                    description: f.meta.description.clone(),
                    path: f.path.clone(),
                    status: match (installed, local) {
                        (false, _) => String::new(),
                        (true, true) => t!("Installed").to_owned(),
                        (true, false) => t!("Installed, will be replaced").to_owned(),
                    },
                    blocked: installed && local,
                }
            })
            .collect::<Vec<_>>()
    };
    let mut note = plural(skills.len(), "skill", "skills");
    if unreadable > 0 {
        note.push_str(&t!(
            " · {} couldn't be read",
            plural(unreadable, "SKILL.md file", "SKILL.md files")
        ));
    }
    if cut || skills.len() >= MAX_SKILLS {
        note.push_str(t!(
            " · the list may be incomplete; narrow it with a folder (owner/repo/folder)"
        ));
    }
    state.lock().source = Some(looked);
    Ok(SourceList { from, note, skills })
}

/// Fetches the chosen skills of the last [`look`], scans them and asks to
/// install them globally.
pub async fn prepare(state: &AppState, keys: Vec<String>) -> Result<Confirm, String> {
    let env = state.env()?;
    let looked = state
        .lock()
        .source
        .clone()
        .ok_or(t!("Look for skills first."))?;
    let chosen = |found: &[Found]| -> Vec<Found> {
        found
            .iter()
            .filter(|f| keys.contains(&f.meta.name))
            .cloned()
            .collect()
    };
    let mut items = Vec::new();
    let from = match looked {
        Looked::GitHub { repo, tree, found } => {
            let client = GitHubClient::new().map_err(message)?;
            for f in chosen(&found) {
                let files = client
                    .download(&repo, &tree, &f)
                    .await
                    .map_err(|e| t!("Couldn't get {}: {}", f.meta.display_name(), message(e)))?;
                items.push(FromItem {
                    name: f.meta.name.clone(),
                    origin: Some(tree.origin(&repo, &f.path)),
                    files,
                });
            }
            repo.owner_repo
        }
        Looked::Local { root, found } => {
            let picked = chosen(&found);
            let dir = root.clone();
            let read = blocking(move || {
                picked
                    .into_iter()
                    .map(|f| {
                        let files = source::read_local(&dir, &f).map_err(|e| {
                            t!("Couldn't read {}: {}", f.meta.display_name(), message(e))
                        })?;
                        Ok(FromItem {
                            name: f.meta.name,
                            origin: None,
                            files,
                        })
                    })
                    .collect::<Result<Vec<_>, String>>()
            })
            .await??;
            items.extend(read);
            pretty_path(&root, env.home())
        }
    };
    if items.is_empty() {
        return Err(t!("Choose at least one skill.").to_owned());
    }

    let local = items.iter().all(|i| i.origin.is_none());
    let mut message = t!(
        "From {}. {} saved to ~/.agents/skills, for the agents you choose{}. You can undo it.",
        from,
        if items.len() == 1 {
            t!("It is")
        } else {
            t!("They are")
        },
        if local {
            t!(", as a local skill (not recorded in the lockfile)")
        } else {
            t!(", and recorded in the lockfile like the skills CLI does")
        }
    );
    let replaced: Vec<String> = {
        let st = state.lock();
        items
            .iter()
            .filter(|i| st.library.skills.iter().any(|s| s.meta.name == i.name))
            .map(|i| i.name.clone())
            .collect()
    };
    if !replaced.is_empty() && !local {
        message.push_str(&t!(
            "\n\nReplaces your copy of {} (backed up first).",
            replaced.join(", ")
        ));
    }
    for item in &items {
        let meta = item
            .files
            .get("SKILL.md")
            .and_then(|b| skills_core::skill_md::parse(&String::from_utf8_lossy(b)).ok());
        let scripts = script_files(&item.files);
        if !scripts.is_empty() {
            message.push_str(&t!("\n\n{} includes code your agent can run ({}). Review it before trusting a skill from someone you don't know.", item.name, scripts.iter().take(3).cloned().collect::<Vec<_>>().join(", ")));
        }
        let risks = security::scan(&item.files, meta.as_ref());
        message.push_str(&risk_note(
            &t!(
                "{}: SkillsMate found things worth reading first:",
                item.name
            ),
            &risks,
        ));
    }
    let title = match items.as_slice() {
        [one] => t!("Install {}?", one.name),
        many => t!("Install {}?", plural(many.len(), "skill", "skills")),
    };
    let agents = agent_choices(&env, &[None]);
    let mut confirm = ask(
        state,
        title,
        message,
        t!("Install"),
        false,
        Pending::InstallFrom(items),
    );
    confirm.agents = agents;
    confirm.creates = true;
    Ok(confirm)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::actions::{confirm_last, undo};
    use skills_core::Env;

    #[test]
    fn local_folder_is_listed_installed_as_local_and_undone() {
        let home = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(home.path().join(".claude")).expect("claude");
        let from = home.path().join("work/skills");
        for name in ["alpha", "beta"] {
            let dir = from.join(name);
            std::fs::create_dir_all(dir.join("scripts")).expect("skill dir");
            std::fs::write(
                dir.join("SKILL.md"),
                format!(
                    "---\nname: {name}\ndescription: Does {name}. Use when testing.\n---\nBody\n"
                ),
            )
            .expect("SKILL.md");
            std::fs::write(dir.join("scripts/run.sh"), "echo hi\n").expect("script");
        }
        let state = AppState::new(Some(Env::new(home.path().into(), [])));
        let saved = home.path().join(".agents/skills");
        let rt = tokio::runtime::Runtime::new().expect("runtime");
        rt.block_on(async {
            // Nothing to install: a clear message, nothing written.
            for bad in ["not a source", "https://example.com/x.zip"] {
                assert!(look(&state, bad.to_owned()).await.is_err(), "{bad}");
            }
            let empty = home.path().join("empty");
            std::fs::create_dir_all(&empty).expect("empty");
            let nothing = look(&state, empty.to_string_lossy().into_owned()).await;
            assert!(nothing.is_err());
            assert!(prepare(&state, vec!["alpha".into()]).await.is_err());
            assert!(!saved.exists());

            let list = look(&state, from.to_string_lossy().into_owned())
                .await
                .expect("list");
            let keys: Vec<&str> = list.skills.iter().map(|s| s.key.as_str()).collect();
            assert_eq!(keys, ["alpha", "beta"]);
            assert!(list.skills.iter().all(|s| !s.blocked));

            // The confirmation names the code the skill brings.
            let confirm = prepare(&state, vec!["alpha".into()])
                .await
                .expect("confirm");
            assert!(
                confirm.message.contains("scripts/run.sh"),
                "{}",
                confirm.message
            );
            assert!(!confirm.agents.is_empty());
            assert!(!saved.exists(), "nothing is written before confirming");

            confirm_last(&state).await.expect("install");
            assert!(saved.join("alpha/scripts/run.sh").is_file());
            assert!(!saved.join("beta").exists());
            // A local skill: not in the lockfile.
            assert!(!home.path().join(".agents/.skill-lock.json").exists());
            // One skill: Backups names it and what happened to it.
            let backups = crate::data::backups::load(&state).await.expect("backups");
            let [row] = backups.rows.as_slice() else {
                panic!("one backup, got {}", backups.rows.len());
            };
            let installed = crate::data::backups::action_label("install");
            assert_eq!(row.skill, "alpha");
            assert!(row.detail.starts_with(installed), "{}", row.detail);

            undo(&state).await.expect("undo");
            assert!(!saved.join("alpha").exists());
        });
    }
}
