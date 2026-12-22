//! App-level data: startup facts, home folder access, the app's own update
//! check, and which links may be opened.

use std::path::PathBuf;

use skills_core::app_update::{github_repo, is_newer, latest_release, release_notes};
use skills_core::settings::{now_unix, Settings};

use crate::data::state::{blocking, AppState};

pub struct Bootstrap {
    pub version: &'static str,
    pub mac: bool,
    /// False in the Mac App Store and Microsoft Store builds, which their
    /// store updates.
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
/// `None` in the Mac App Store and Microsoft Store builds, which their store
/// updates.
fn release_repo() -> Option<String> {
    if cfg!(any(feature = "app-store", feature = "ms-store")) {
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
    /// The newer version, "" when there's none.
    pub version: String,
    /// What it brings, a few lines in the app's language; may be empty.
    pub notes: Vec<String>,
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
        ..AppUpdate::default()
    };
    let Some(repo) = release_repo() else {
        return Ok(say(t!("Update checks aren't set up for this build.")));
    };
    Ok(match latest_release(&repo).await {
        Ok(Some(r)) if is_newer(&r.version, env!("CARGO_PKG_VERSION")) => {
            // The notes are a help, not a need: without them the version
            // still shows.
            let notes = release_notes(&repo, &r.version).await.unwrap_or_default();
            AppUpdate {
                status: t!("Version {} is available", r.version),
                url: r.url,
                notes: match crate::i18n::lang() {
                    crate::i18n::Lang::Vi if !notes.vi.is_empty() => notes.vi,
                    _ => notes.en,
                },
                version: r.version,
            }
        }
        Ok(_) => say(t!("You're on the latest version")),
        Err(_) => say(t!("Couldn't check for updates")),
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
        let now = now_unix();
        Settings::update(&env, |settings| {
            let due = settings.update_check_due(now);
            if due {
                settings.last_update_check = Some(now);
            }
            AutoCheck {
                on: settings.check_updates_at_start,
                due,
            }
        })
        // Not saved, not run: a check the app can't record would repeat at
        // every start.
        .unwrap_or(AutoCheck {
            on: true,
            due: false,
        })
    })
    .await
}

/// Turns the check at start on or off. Returns the saved choice.
pub async fn set_auto_check(state: &AppState, on: bool) -> Result<bool, String> {
    let env = state.env()?;
    blocking(move || {
        Settings::update(&env, |s| s.check_updates_at_start = on)
            .map(|()| on)
            .map_err(|e| t!("Couldn't save the setting: {}", e))
    })
    .await?
}

/// Checks a skill's SKILL.md before the system opens it: a real Markdown
/// file, also after following links, so a link named SKILL.md can't start
/// something else. Returns the file to open.
pub async fn checked_skill_md(path: PathBuf) -> Result<PathBuf, String> {
    blocking(move || {
        let real = std::fs::canonicalize(&path)
            .map_err(|_| t!("This skill has no SKILL.md to open.").to_owned())?;
        let markdown = real
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("md"));
        if real.is_file() && markdown {
            Ok(real)
        } else {
            Err(t!("SKILL.md isn't a Markdown file, so it wasn't opened.").to_owned())
        }
    })
    .await?
}

/// `path` as a `file://` link. macOS opens it through the workspace, which
/// also works in the sandboxed App Store build (starting `open` may not).
#[cfg(any(target_os = "macos", test))]
pub fn file_url(path: &std::path::Path) -> String {
    let mut url = String::from("file://");
    for b in path.to_string_lossy().bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~') {
            url.push(b as char);
        } else {
            url.push_str(&format!("%{b:02X}"));
        }
    }
    url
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
        return Err(t!("SkillsMate only opens skills.sh and its own release pages.").into());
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

    #[test]
    fn file_links_escape_what_a_link_cannot_hold() {
        let url = file_url(std::path::Path::new("/Users/me/my skills/é#1/SKILL.md"));
        assert_eq!(url, "file:///Users/me/my%20skills/%C3%A9%231/SKILL.md");
    }

    #[test]
    fn only_a_real_markdown_file_is_opened() {
        let home = testkit::home();
        let skill = testkit::claude_skills(&home).join(testkit::LOCAL);
        testkit::run(async {
            let ok = checked_skill_md(skill.join("SKILL.md")).await;
            assert!(ok.is_ok_and(|p| p.is_file()));
            assert!(checked_skill_md(skill.join("missing.md")).await.is_err());
            assert!(checked_skill_md(skill.clone()).await.is_err(), "a folder");

            #[cfg(unix)]
            {
                let tool = home.path().join("tool.sh");
                std::fs::write(&tool, "#!/bin/sh\n").expect("write");
                let link = home.path().join("SKILL.md");
                std::os::unix::fs::symlink(&tool, &link).expect("link");
                assert!(checked_skill_md(link).await.is_err(), "a link to a script");
            }
        });
    }
}
