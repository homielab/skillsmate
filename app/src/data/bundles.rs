//! The Groups page: the user's groups of skills, and which are on in each
//! project Claude Code knows.

use std::path::PathBuf;

use skills_core::bundles::{self, Bundle};
use skills_core::health::pretty_path;
use skills_core::listing::{overrides_file, ListingSettings, Override};
use skills_core::projects::known_projects;
use skills_core::sanitize::sanitize_display;

use crate::data::actions::{ask, list_names, Confirm, Pending};
use crate::data::groups::folder_name;
use crate::data::state::{blocking, plural, AppState};

pub struct BundleRow {
    pub name: String,
    pub skills: Vec<String>,
    /// The skills by name, and those that aren't installed anymore.
    pub note: String,
}

pub struct ProjectRow {
    pub dir: String,
    pub title: String,
    pub place: String,
    /// Each group and whether it is on here.
    pub groups: Vec<(String, bool)>,
}

pub struct BundlesView {
    pub groups: Vec<BundleRow>,
    /// The skills a group can have: Claude Code's global ones.
    pub skills: Vec<String>,
    pub projects: Vec<ProjectRow>,
    pub status: String,
}

fn claude_skills(state: &AppState) -> Vec<String> {
    let mut names: Vec<String> = state
        .lock()
        .library
        .rows
        .iter()
        .filter(|r| r.claude)
        .map(|r| r.key.clone())
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

/// Groups without the skills that are gone, so those don't count as on or
/// off. A group left empty is dropped.
fn present(groups: Vec<Bundle>, skills: &[String]) -> Vec<Bundle> {
    groups
        .into_iter()
        .map(|mut g| {
            g.skills.retain(|s| skills.contains(s));
            g
        })
        .filter(|g| !g.skills.is_empty())
        .collect()
}

pub async fn view(state: &AppState) -> Result<BundlesView, String> {
    let env = state.env()?;
    let skills = claude_skills(state);
    blocking(move || {
        let groups = bundles::load(&env).map_err(|e| format!("Couldn't read your groups: {e}"))?;
        let rows = groups
            .iter()
            .map(|g| {
                let (here, gone): (Vec<&String>, Vec<&String>) =
                    g.skills.iter().partition(|s| skills.contains(s));
                let here: Vec<String> = here.iter().map(|s| sanitize_display(s)).collect();
                let mut note = if here.is_empty() {
                    "None of its skills is installed for Claude Code".to_owned()
                } else {
                    list_names(&here)
                };
                if !gone.is_empty() && !here.is_empty() {
                    note.push_str(&format!(" · {} not installed", gone.len()));
                }
                BundleRow {
                    name: g.name.clone(),
                    skills: g.skills.clone(),
                    note,
                }
            })
            .collect::<Vec<_>>();
        let usable = present(groups, &skills);
        let projects = if usable.is_empty() {
            Vec::new()
        } else {
            known_projects(&env)
                .into_iter()
                .map(|dir| {
                    let listed = ListingSettings::read(&env, Some(&dir));
                    let is_off = |s: &str| listed.state(s) == Override::Hidden;
                    ProjectRow {
                        title: folder_name(&dir),
                        place: pretty_path(&dir, env.home()),
                        groups: usable
                            .iter()
                            .map(|g| (g.name.clone(), bundles::is_on(g, is_off)))
                            .collect(),
                        dir: dir.display().to_string(),
                    }
                })
                .collect()
        };
        Ok(BundlesView {
            status: if rows.is_empty() {
                String::new()
            } else {
                plural(rows.len(), "group", "groups")
            },
            groups: rows,
            skills,
            projects,
        })
    })
    .await?
}

/// Saves a group; `old` is the name of the one being edited.
pub async fn save(
    state: &AppState,
    old: Option<String>,
    name: String,
    skills: Vec<String>,
) -> Result<(), String> {
    let env = state.env()?;
    blocking(move || bundles::save(&env, old.as_deref(), Bundle { name, skills }))
        .await?
        .map_err(|e| e.to_string())
}

pub async fn prepare_delete(state: &AppState, name: String) -> Result<Confirm, String> {
    Ok(ask(
        state,
        format!("Delete the group {name}?"),
        "Only the group goes away, and this can't be undone. Its skills stay installed, on or off as they are now.".to_owned(),
        "Delete",
        true,
        Pending::DeleteGroup(name),
    ))
}

/// Asks to switch a group on or off in one project.
pub async fn prepare_switch(
    state: &AppState,
    project: String,
    name: String,
    on: bool,
) -> Result<Confirm, String> {
    let env = state.env()?;
    let skills = claude_skills(state);
    let dir = PathBuf::from(project);
    let (changes, file) = blocking({
        let (env, dir, name) = (env.clone(), dir.clone(), name.clone());
        move || {
            let groups = present(bundles::load(&env).map_err(|e| e.to_string())?, &skills);
            let listed = ListingSettings::read(&env, Some(&dir));
            let changes =
                bundles::switch(&groups, &name, on, |s| listed.state(s) == Override::Hidden);
            let file = pretty_path(&overrides_file(&env, Some(&dir)), env.home());
            Ok::<_, String>((changes, file))
        }
    })
    .await??;
    if changes.is_empty() {
        return Err(format!(
            "Nothing to change: every skill of {name} is also in a group that is on here."
        ));
    }
    let names: Vec<String> = changes.iter().map(|(s, _)| sanitize_display(s)).collect();
    let folder = folder_name(&dir);
    let (title, effect, button) = if on {
        (
            format!("Turn {name} on in {folder}?"),
            "Claude Code will list these again in this project",
            "Turn on",
        )
    } else {
        (
            format!("Turn {name} off in {folder}?"),
            "Claude Code will hide these from the model and from the / menu in this project only",
            "Turn off",
        )
    };
    Ok(ask(
        state,
        title,
        format!("{effect}: {}. This is saved in {file}, which is backed up first so you can undo. Running sessions pick it up when they restart.", list_names(&names)),
        button,
        false,
        Pending::Visibility {
            project: Some(dir),
            changes,
            label: format!("the group {name}"),
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::actions::{confirm_pending, undo};
    use crate::data::testkit::{self, LOCAL, MANAGED};

    #[test]
    fn a_group_is_switched_in_one_project_and_undone() {
        let home = testkit::home();
        let state = testkit::scanned(&home);
        let project = testkit::project(&home).display().to_string();
        testkit::run(async {
            assert!(view(&state).await.expect("view").projects.is_empty());
            let skills = vec![MANAGED[0].to_owned(), LOCAL.to_owned(), "gone".to_owned()];
            save(&state, None, "Docs".into(), skills)
                .await
                .expect("save");
            let on = |v: &BundlesView| v.projects[0].groups[0].1;
            let v = view(&state).await.expect("view");
            assert!(on(&v), "on until it is turned off");
            assert!(v.groups[0].note.contains(MANAGED[0]));

            let confirm = prepare_switch(&state, project.clone(), "Docs".into(), false)
                .await
                .expect("confirm");
            assert!(confirm.undo && !confirm.message.contains("gone"));
            confirm_pending(&state, 0, Vec::new()).await.expect("off");
            assert!(!on(&view(&state).await.expect("view")));
            // Only this project's own settings changed.
            let env = testkit::env(&home);
            let global = std::fs::read_to_string(overrides_file(&env, None)).expect("read");
            assert!(!global.contains(LOCAL));

            undo(&state).await.expect("undo");
            assert!(on(&view(&state).await.expect("view")));

            let gone = prepare_delete(&state, "Docs".into()).await.expect("ask");
            assert!(!gone.undo);
            confirm_pending(&state, 0, Vec::new())
                .await
                .expect("delete");
            assert!(view(&state).await.expect("view").groups.is_empty());
        });
    }
}
