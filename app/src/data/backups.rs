//! The Backups page: every backup SkillsMate keeps, newest first.

use skills_core::health::pretty_path;
use skills_core::manage::{list_backups, BackupInfo};
use skills_core::sanitize::sanitize_display;
use skills_core::stats::{format_bytes, Today};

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

/// "3 days ago · 2026-12-18", both by the days where the user is: the
/// backup's time is stored in UTC.
pub fn when(b: &BackupInfo, today: Today) -> String {
    match (
        crate::data::state::relative(today, &b.created_at),
        today.date_of(&b.created_at),
    ) {
        (Some(rel), Some(date)) => format!("{rel} · {date}"),
        _ => b.created_at.get(..10).unwrap_or_default().to_owned(),
    }
}

pub async fn load(state: &AppState) -> Result<BackupsView, String> {
    let env = state.env()?;
    blocking(move || {
        let backups = list_backups(&env);
        let today = Today::now();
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

#[cfg(test)]
mod tests {
    use super::*;
    use skills_core::stats::iso_from_unix;

    #[test]
    fn a_backup_is_dated_by_the_day_where_the_user_is() {
        // 00:25 on 2026-12-23 at UTC+7 is still 2026-12-22 in UTC.
        const MADE: u64 = 1_797_960_300;
        const HOUR: u64 = 3600;
        let backup = |made: u64| BackupInfo {
            id: "x".into(),
            action: "update".into(),
            skill: "pdf".into(),
            created_at: iso_from_unix(made),
            size_bytes: 0,
            project: None,
            restorable: true,
        };
        let here = Today::at(MADE, 7 * 3600);
        let shown = when(&backup(MADE), here);
        assert!(backup(MADE).created_at.starts_with("2026-12-22"));
        assert!(shown.ends_with("2026-12-23"), "{shown}");
        assert_eq!(Some(shown.as_str()), {
            let rel = crate::data::state::relative(here, &backup(MADE).created_at);
            rel.map(|r| format!("{r} · 2026-12-23")).as_deref()
        });
        assert_eq!(
            crate::data::state::relative(here, &backup(MADE).created_at),
            here.relative("2026-12-23")
        );

        // An hour earlier it was the day before there; in UTC, the same day.
        let earlier = backup(MADE - HOUR);
        assert!(when(&earlier, here).ends_with("2026-12-22"));
        assert_ne!(
            here.relative(&earlier.created_at),
            here.relative("2026-12-23")
        );
        let utc = Today::at(MADE, 0);
        assert_eq!(when(&earlier, utc), when(&backup(MADE), utc));

        // A time that can't be read is shown as it is.
        let mut odd = backup(MADE);
        odd.created_at = "not-a-date".into();
        assert_eq!(when(&odd, here), "not-a-date");
    }
}
