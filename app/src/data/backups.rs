//! The Backups page: every backup SkillsMate keeps, newest first.

use skills_core::health::pretty_path;
use skills_core::manage::{list_backups, BackupInfo};
use skills_core::sanitize::sanitize_display;
use skills_core::stats::{format_bytes, relative_date, today};

use crate::data::state::{blocking, plural, AppState};

#[derive(Debug, Clone)]
pub struct BackupRow {
    pub id: String,
    pub skill: String,
    /// What changed, when and where, e.g. "Updated · 3 days ago · 2026-12-18".
    pub detail: String,
    pub size: String,
    pub restorable: bool,
}

#[derive(Debug, Clone, Default)]
pub struct BackupsView {
    pub rows: Vec<BackupRow>,
    /// "12 backups · 3.4 MB".
    pub status: String,
}

/// What a backup's change was, as a word.
pub fn action_label(action: &str) -> &'static str {
    match action {
        "install" => t!("Installed"),
        "update" => t!("Updated"),
        "remove" => t!("Removed"),
        "edit" => t!("Edited"),
        "create" => t!("Created"),
        "fix" => t!("Fixed"),
        "settings" => t!("Visibility changed"),
        "batch" => t!("Several skills at once"),
        "restore" => t!("Restored"),
        "undo" => t!("Undone"),
        _ => t!("Changed"),
    }
}

/// "3 days ago · 2026-12-18".
pub fn when(b: &BackupInfo, today: i64) -> String {
    let date = b.created_at.get(..10).unwrap_or_default();
    match relative_date(&b.created_at, today) {
        Some(rel) => format!("{rel} · {date}"),
        None => date.to_owned(),
    }
}

pub async fn load(state: &AppState) -> Result<BackupsView, String> {
    let env = state.env()?;
    blocking(move || {
        let backups = list_backups(&env);
        let today = today();
        let total: u64 = backups.iter().map(|b| b.size_bytes).sum();
        let rows = backups
            .iter()
            .map(|b| {
                let mut parts = vec![action_label(&b.action).to_owned(), when(b, today)];
                if let Some(p) = &b.project {
                    parts.push(pretty_path(p, env.home()));
                }
                BackupRow {
                    id: b.id.clone(),
                    skill: sanitize_display(&b.skill),
                    detail: parts.join(" · "),
                    size: format_bytes(b.size_bytes),
                    restorable: b.restorable,
                }
            })
            .collect();
        BackupsView {
            rows,
            status: if backups.is_empty() {
                t!("No backups yet").into()
            } else {
                format!(
                    "{} · {}",
                    plural(backups.len(), "backup", "backups"),
                    format_bytes(total)
                )
            },
        }
    })
    .await
}
