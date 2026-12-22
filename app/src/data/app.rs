//! App-level data: startup facts, home folder access, the app's own update
//! check, and which links may be opened.

use skills_core::app_update::{github_repo, is_newer, latest_release};
use skills_core::settings::{now_unix, Settings};

use crate::data::state::{blocking, AppState};

pub struct Bootstrap {
    pub version: &'static str,
    pub mac: bool,
    /// False in the Mac App Store build, which the App Store updates.
    pub can_check_app_update: bool,
    /// False when the network client couldn't start.
    pub online: bool,
    /// The sandboxed build needs the user to grant access to their home
    /// folder before anything else works.
    pub needs_access: bool,
    /// The home folder to ask for, when `needs_access`.
    pub access_home: String,
}

/// `SKILLSMATE_THEME=dark|light` overrides the system appearance.
pub fn theme_override() -> Option<String> {
    let theme = std::env::var("SKILLSMATE_THEME")
        .ok()?
        .trim()
        .to_lowercase();
    matches!(theme.as_str(), "dark" | "light").then_some(theme)
}

pub fn bootstrap(state: &AppState) -> Bootstrap {
    let needs_access = !state.has_env();
    Bootstrap {
        version: env!("CARGO_PKG_VERSION"),
        mac: cfg!(target_os = "macos"),
        can_check_app_update: release_repo().is_some(),
        online: state.search.is_some() && state.directory.is_some(),
        needs_access,
        access_home: if needs_access {
            crate::access_home()
        } else {
            String::new()
        },
    }
}

/// Opens the folder picker so the user can grant access to their home folder
/// (sandboxed Mac App Store build). Not `async`: the picker must run on the
/// main thread. An empty error means the user cancelled.
pub fn grant_access(state: &AppState) -> Result<(), String> {
    let env = crate::choose_home()?;
    state.set_env(env);
    Ok(())
}

/// The GitHub repo SkillsMate releases are published to, from Cargo.toml.
/// `None` in the Mac App Store build, which the App Store updates.
fn release_repo() -> Option<String> {
    if cfg!(feature = "app-store") {
        return None;
    }
    github_repo(env!("CARGO_PKG_REPOSITORY"))
}

#[derive(Default)]
pub struct AppUpdate {
    /// What to tell the user, "" for nothing.
    pub status: String,
    /// The release page of a newer version, "" when there's none.
    pub url: String,
}

/// Checks GitHub for a newer SkillsMate. Says nothing unless `manual` or a
/// newer version exists.
pub async fn check_app_update(manual: bool) -> Result<AppUpdate, String> {
    let say = |status: &str| AppUpdate {
        status: if manual {
            status.to_owned()
        } else {
            String::new()
        },
        url: String::new(),
    };
    let Some(repo) = release_repo() else {
        return Ok(say("Update checks aren't set up for this build."));
    };
    Ok(match latest_release(&repo).await {
        Ok(Some(r)) if is_newer(&r.version, env!("CARGO_PKG_VERSION")) => AppUpdate {
            status: format!("Version {} is available", r.version),
            url: r.url,
        },
        Ok(_) => say("You're on the latest version"),
        Err(_) => say("Couldn't check for updates"),
    })
}

/// The check for skill updates at start.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AutoCheck {
    /// The user turned it on.
    pub on: bool,
    /// It should run now.
    pub due: bool,
}

/// Called once at start: says whether to check skills.sh for skill updates
/// now, and when so remembers that today's check ran. Off unless the user
/// turned it on, since the check sends the names of their skills.
pub async fn start_auto_check(state: &AppState) -> Result<AutoCheck, String> {
    let env = state.env()?;
    blocking(move || {
        let mut settings = Settings::load(&env);
        let now = now_unix();
        let due = settings.update_check_due(now);
        if due {
            settings.last_update_check = Some(now);
            // Not saved, not run: a check the app can't record would repeat
            // at every start.
            if settings.save(&env).is_err() {
                return AutoCheck {
                    on: true,
                    due: false,
                };
            }
        }
        AutoCheck {
            on: settings.check_updates_at_start,
            due,
        }
    })
    .await
}

/// Turns the check at start on or off. Returns the saved choice.
pub async fn set_auto_check(state: &AppState, on: bool) -> Result<bool, String> {
    let env = state.env()?;
    blocking(move || {
        let mut settings = Settings::load(&env);
        settings.check_updates_at_start = on;
        settings
            .save(&env)
            .map(|()| on)
            .map_err(|e| format!("Couldn't save the setting: {e}"))
    })
    .await?
}

/// Checks a link before it is opened in the default browser. Only skills.sh
/// pages and this app's GitHub releases are allowed, since URLs are built
/// from network data.
pub fn checked_url(url: &str) -> Result<&str, String> {
    let releases = release_repo().map(|r| format!("https://github.com/{r}/releases/"));
    let allowed = ["https://www.skills.sh/", "https://skills.sh/"]
        .iter()
        .any(|p| url.starts_with(p))
        || releases.is_some_and(|r| url.starts_with(&r));
    if !allowed || url.contains("..") || url.chars().any(char::is_whitespace) {
        return Err("SkillsMate only opens skills.sh and its own release pages.".into());
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::testkit;

    #[test]
    fn check_at_start_is_off_until_turned_on_then_runs_once_a_day() {
        let home = testkit::empty_home();
        let env = testkit::env(&home);
        let state = AppState::new(Some(testkit::env(&home)));
        testkit::run(async {
            // A new setup: nothing to run, nothing written.
            let first = start_auto_check(&state).await.expect("start");
            assert_eq!(first, AutoCheck::default());
            assert!(!env.data_dir().join("settings.json").exists());

            assert!(set_auto_check(&state, true).await.expect("on"));
            let due = start_auto_check(&state).await.expect("start");
            assert!(due.on && due.due);
            // The next start the same day: on, but not again.
            let again = start_auto_check(&state).await.expect("start");
            assert!(again.on && !again.due);

            // A day later it runs again.
            let mut settings = Settings::load(&env);
            settings.last_update_check = settings.last_update_check.map(|t| t - 86_400);
            settings.save(&env).expect("save");
            assert!(start_auto_check(&state).await.expect("start").due);

            assert!(!set_auto_check(&state, false).await.expect("off"));
            let off = start_auto_check(&state).await.expect("start");
            assert_eq!(off, AutoCheck::default());
        });
    }
}
