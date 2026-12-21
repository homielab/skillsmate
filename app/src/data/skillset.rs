//! Export the global skills.sh skills to a file, and import such a file on
//! another computer.

use std::path::{Path, PathBuf};

use skills_core::lock::{read_global, LockState};
use skills_core::sanitize::{sanitize_display, sanitize_name};
use skills_core::scan::scan_scope;
use skills_core::skillset::{self, ImportState};
use skills_core::Scope;
use tokio::task::JoinSet;

use crate::data::actions::{ask, download, list_names, slugs, Confirm, Pending};
use crate::data::state::{blocking, plural, AppState};

/// File name the save dialog suggests.
pub const EXPORT_NAME: &str = "skills.json";
/// Downloads at the same time while preparing an import.
const PARALLEL: usize = 6;

/// Saves the global skills.sh skills to `path`: a shell script of
/// `npx skills add` lines when it ends in `.sh`, JSON otherwise. Returns the
/// line to show.
pub async fn export_set(state: &AppState, path: PathBuf) -> Result<String, String> {
    let env = state.env()?;
    blocking(move || {
        let skills = scan_scope(&env, &Scope::Global).skills;
        let lock = match read_global(&env) {
            Ok(LockState::Loaded(l)) => Some(l),
            _ => None,
        };
        let export = skillset::export(&skills, lock.as_ref());
        if export.set.skills.is_empty() {
            return Err(
                "No skills from skills.sh are installed globally, so there's nothing to export."
                    .to_owned(),
            );
        }
        let script = path.extension().is_some_and(|e| e == "sh");
        let text = if script {
            skillset::to_script(&export.set)
        } else {
            skillset::to_json(&export.set)
        };
        std::fs::write(&path, text).map_err(|e| format!("Couldn't save the file: {e}"))?;
        Ok(export_message(
            &path,
            export.set.skills.len(),
            &export.local_only,
        ))
    })
    .await?
}

fn export_message(path: &Path, n: usize, local_only: &[String]) -> String {
    let file = path
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut text = format!("Exported {} to {file}", plural(n, "skill", "skills"));
    if !local_only.is_empty() {
        text.push_str(&format!(
            ". Not included, as they aren't from skills.sh: {}",
            list_names(local_only)
        ));
    }
    text
}

/// Reads a set exported on another computer and asks to install what's
/// missing here, after listing what is already installed or can't be had.
pub async fn prepare_import(state: &AppState, path: PathBuf) -> Result<Confirm, String> {
    let env = state.env()?;
    let client = state.directory()?;
    let steps = blocking({
        let env = env.clone();
        move || {
            let size = std::fs::metadata(&path)
                .map_err(|e| format!("Couldn't open the file: {e}"))?
                .len();
            if size > skillset::MAX_FILE_BYTES {
                return Err("That file is too large to be a skill set.".to_owned());
            }
            let text = std::fs::read_to_string(&path)
                .map_err(|e| format!("Couldn't open the file: {e}"))?;
            let set = skillset::parse(&text).map_err(|_| {
                "That file isn't a skill set exported by SkillsMate (choose the .json file, not the script)."
                    .to_owned()
            })?;
            Ok(skillset::plan(
                &set,
                &scan_scope(&env, &Scope::Global).skills,
            ))
        }
    })
    .await??;
    if steps.is_empty() {
        return Err("That skill set is empty.".into());
    }

    let mut present = Vec::new();
    let mut unavailable = Vec::new();
    let mut wanted = Vec::new();
    for (skill, st) in steps {
        match st {
            ImportState::Present => present.push(sanitize_display(&skill.name)),
            ImportState::Unavailable(why) => {
                unavailable.push(format!("{} ({why})", sanitize_display(&skill.name)))
            }
            ImportState::Install => wanted.push(skill),
        }
    }

    // Download what's missing, a few at a time, keeping the set's order.
    let mut fetched = Vec::with_capacity(wanted.len());
    for chunk in wanted.chunks(PARALLEL) {
        let mut jobs = JoinSet::new();
        for (i, skill) in chunk.iter().cloned().enumerate() {
            let client = client.clone();
            jobs.spawn(async move {
                let slugs = slugs(&sanitize_name(&skill.name), &skill.name);
                (
                    i,
                    skill.clone(),
                    download(&client, &skill.source, &slugs).await,
                )
            });
        }
        let mut done: Vec<_> = jobs.join_all().await;
        done.sort_by_key(|(i, ..)| *i);
        fetched.extend(done.into_iter().map(|(_, s, r)| (s, r)));
    }
    let mut items = Vec::new();
    for (skill, result) in fetched {
        match result {
            Ok(files) => items.push((skill.name, skill.source, files, skill.agents)),
            Err(_) => unavailable.push(format!(
                "{} (not on skills.sh)",
                sanitize_display(&skill.name)
            )),
        }
    }

    let mut message = String::new();
    if !items.is_empty() {
        let names: Vec<String> = items.iter().map(|(n, ..)| sanitize_display(n)).collect();
        message.push_str(&format!(
            "{} from skills.sh, for the agents they had where this computer has them. One Undo removes them all.",
            list_names(&names)
        ));
    }
    if !present.is_empty() {
        message.push_str(&format!(
            "\n\nAlready installed, left as {}: {}.",
            if present.len() == 1 {
                "it is"
            } else {
                "they are"
            },
            list_names(&present)
        ));
    }
    if !unavailable.is_empty() {
        message.push_str(&format!(
            "\n\nCan't be installed: {}.",
            list_names(&unavailable)
        ));
    }
    if items.is_empty() {
        return Err(format!(
            "Nothing to install. {}",
            message.trim_start().replace("\n\n", " ")
        ));
    }
    let n = items.len();
    Ok(ask(
        state,
        format!("Install {}?", plural(n, "skill", "skills")),
        message,
        "Install",
        false,
        Pending::InstallMany(items),
    ))
}
