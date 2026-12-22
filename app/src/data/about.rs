//! The About page: the version, what is new in it, the app's own update
//! check at start, and the links out (feedback, more apps, donate).
//!
//! What a row opens depends on where the build comes from: the Mac App Store
//! build has no update check and no donate link, and its More apps row opens
//! the App Store; the Microsoft Store build has no update check.

use skills_core::app_update::is_newer;
use skills_core::settings::{now_unix, Settings};

use crate::data::state::{blocking, AppState};
use crate::i18n::{self, Choice, Lang};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const APP: &str = "SkillsMate";
const STORE: bool = cfg!(feature = "app-store");
const MS_STORE: bool = cfg!(feature = "ms-store");
/// False in the builds a store updates.
const SELF_UPDATE: bool = !STORE && !MS_STORE;
const REPO: &str = env!("CARGO_PKG_REPOSITORY");
const HOMEPAGE: &str = "https://homielab.com";
const APPLE_DEVELOPER: &str = "https://apps.apple.com/developer/tran-cong-minh/id1453488374";
const DONATE: &str = "https://ko-fi.com/homielab";
pub const FEEDBACK: &str = "skillsmate@homielab.com";
/// The app's number on the App Store, which the Rate row of that build opens.
/// `None` hides the row.
const APP_STORE_ID: Option<&str> = Some("6833176697");
/// The last version without What's New: someone who used the app before it
/// kept track has seen everything up to here.
const BEFORE_WHATS_NEW: &str = "0.5.1";
const NOTES: &str = include_str!("../../whats-new.md");
const NOTES_VI: &str = include_str!("../../whats-new.vi.md");

/// What's New in the app's language.
fn notes() -> &'static str {
    match i18n::lang() {
        Lang::En => NOTES,
        Lang::Vi => NOTES_VI,
    }
}

/// A row of the About page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    CheckUpdate,
    Rate,
    Feedback,
    Share,
    Donate,
    MoreApps,
    Homepage,
}

#[derive(Debug, Clone)]
pub struct Row {
    pub act: Act,
    pub title: &'static str,
    pub note: &'static str,
}

/// The rows of this build, in the order every HomieLab app shows them.
pub fn rows() -> Vec<Row> {
    let row = |act, title, note| Row { act, title, note };
    let mut rows = Vec::new();
    if SELF_UPDATE {
        rows.push(row(
            Act::CheckUpdate,
            t!("Check for updates"),
            t!("See whether a newer SkillsMate is out"),
        ));
    }
    if !STORE {
        rows.push(row(
            Act::Rate,
            t!("Star on GitHub"),
            t!("It helps other people find SkillsMate"),
        ));
    } else if APP_STORE_ID.is_some() {
        rows.push(row(
            Act::Rate,
            t!("Rate SkillsMate"),
            t!("Write a review on the App Store"),
        ));
    }
    rows.push(row(Act::Feedback, t!("Send feedback"), FEEDBACK));
    rows.push(row(
        Act::Share,
        t!("Share with friends"),
        t!("Copies a short note with the link"),
    ));
    if !STORE {
        rows.push(row(
            Act::Donate,
            t!("Donate"),
            t!("Support the work on Ko-fi"),
        ));
    }
    rows.push(row(
        Act::MoreApps,
        t!("More apps from HomieLab"),
        if cfg!(target_os = "macos") {
            t!("On the App Store")
        } else {
            "homielab.com"
        },
    ));
    rows.push(row(Act::Homepage, t!("Homepage"), "homielab.com"));
    rows
}

/// Where this build's users get the app.
fn app_link() -> String {
    match APP_STORE_ID.filter(|_| STORE) {
        Some(id) => format!("https://apps.apple.com/app/id{id}"),
        None => REPO.to_owned(),
    }
}

/// The link a row opens in the browser, the store or the mail app; `None`
/// for a row that does something else.
pub fn url(act: Act) -> Option<String> {
    match act {
        Act::CheckUpdate | Act::Share => None,
        Act::Rate => Some(match APP_STORE_ID.filter(|_| STORE) {
            Some(id) => format!("https://apps.apple.com/app/id{id}?action=write-review"),
            None => REPO.to_owned(),
        }),
        Act::Feedback => Some(format!(
            "mailto:{FEEDBACK}?subject={}&body={}",
            encode(&format!("[{APP} {VERSION}] Feedback")),
            encode(&format!("\n\n\n{}", system_lines()))
        )),
        Act::Donate => (!STORE).then(|| DONATE.to_owned()),
        Act::MoreApps => Some(
            if cfg!(target_os = "macos") {
                APPLE_DEVELOPER
            } else {
                HOMEPAGE
            }
            .to_owned(),
        ),
        Act::Homepage => Some(HOMEPAGE.to_owned()),
    }
}

/// All releases on GitHub.
pub fn changelog_url() -> String {
    format!("{REPO}/releases")
}

/// What Share with friends copies.
pub fn share_text() -> String {
    t!(
        "SkillsMate: one app to see and manage the skills your coding agents load. {}",
        app_link()
    )
}

/// What a feedback mail says about the app and the computer.
fn system_lines() -> String {
    let build = if STORE {
        "Mac App Store"
    } else if MS_STORE {
        "Microsoft Store"
    } else {
        "GitHub release"
    };
    format!(
        "{APP} {VERSION} ({build})\n{} ({})",
        os_name(),
        std::env::consts::ARCH
    )
}

/// "Ubuntu 24.04.1 LTS" on Linux, else the system's family name.
fn os_name() -> String {
    std::fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|text| {
            text.lines()
                .find_map(|l| l.strip_prefix("PRETTY_NAME="))
                .map(|v| v.trim_matches('"').to_owned())
        })
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| std::env::consts::OS.to_owned())
}

/// Percent-encodes `text` for a `mailto:` link.
fn encode(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

// ------------------------------------------------------------ what's new

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct WhatsNew {
    /// Some of `releases` came since the user last looked.
    pub unseen: bool,
    /// What to show: the releases not seen yet, or else the latest one.
    pub releases: Vec<Release>,
}

/// The releases in `whats-new.md`, newest first.
fn releases(text: &str) -> Vec<Release> {
    let mut all: Vec<Release> = Vec::new();
    for line in text.lines() {
        if let Some(version) = line.strip_prefix("## ") {
            all.push(Release {
                version: version.trim().to_owned(),
                notes: Vec::new(),
            });
        } else if let (Some(note), Some(release)) = (line.strip_prefix("- "), all.last_mut()) {
            release.notes.push(note.trim().to_owned());
        }
    }
    all
}

/// What to show of `all` to someone on `current` who last saw `seen`.
fn pick(all: Vec<Release>, current: &str, seen: &str) -> WhatsNew {
    // A release ahead of this build isn't out yet.
    let out: Vec<Release> = all
        .into_iter()
        .filter(|r| !is_newer(&r.version, current))
        .collect();
    let new: Vec<Release> = out
        .iter()
        .filter(|r| is_newer(&r.version, seen))
        .cloned()
        .collect();
    WhatsNew {
        unseen: !new.is_empty(),
        releases: if new.is_empty() {
            out.into_iter().take(1).collect()
        } else {
            new
        },
    }
}

/// Called at start. A new setup has nothing to catch up on: it only
/// remembers the version it started with.
pub async fn whats_new(state: &AppState) -> Result<WhatsNew, String> {
    let env = state.env()?;
    blocking(move || {
        // Used before this version kept track: what came after 0.5 is new.
        let used = env.data_dir().join("usage.json").exists();
        let seen = Settings::update(&env, |settings| {
            match settings.last_seen_whats_new.clone() {
                Some(seen) => seen,
                None if used => BEFORE_WHATS_NEW.to_owned(),
                None => {
                    settings.last_seen_whats_new = Some(VERSION.to_owned());
                    VERSION.to_owned()
                }
            }
        })
        .unwrap_or_else(|_| VERSION.to_owned());
        pick(releases(notes()), VERSION, &seen)
    })
    .await
}

/// The user opened About: what is new has been seen.
pub async fn mark_seen(state: &AppState) -> Result<(), String> {
    let env = state.env()?;
    blocking(move || {
        let _ = Settings::update(&env, |settings| {
            settings.last_seen_whats_new = Some(VERSION.to_owned());
        });
    })
    .await
}

// ------------------------------------------------- update check at start

/// The check for a new version of the app at start, and what the user chose
/// about new versions.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppCheck {
    pub on: bool,
    /// It should run now.
    pub due: bool,
    /// New versions are downloaded as soon as they are found.
    pub auto_download: bool,
    /// The version not to tell about at start.
    pub skipped: Option<String>,
}

/// Called once at start: whether to ask GitHub for a newer version now (at
/// most once a day), remembering that today's check ran.
pub async fn start_app_check(state: &AppState) -> Result<AppCheck, String> {
    let env = state.env()?;
    blocking(move || {
        // The file can't be read, so the check may have been turned off.
        if Settings::unreadable(&env) {
            return AppCheck {
                on: true,
                ..AppCheck::default()
            };
        }
        let now = now_unix();
        Settings::update(&env, |settings| {
            let due = SELF_UPDATE && settings.app_update_check_due(now);
            if due {
                settings.last_app_update_check = Some(now);
            }
            AppCheck {
                on: !settings.app_update_check_off,
                due,
                auto_download: settings.app_update_auto_download,
                skipped: settings.skipped_app_version.clone(),
            }
        })
        // A check the app can't record would repeat at every start.
        .unwrap_or(AppCheck {
            on: true,
            ..AppCheck::default()
        })
    })
    .await
}

/// Turns the check at start on or off. Returns the saved choice.
pub async fn set_app_check(state: &AppState, on: bool) -> Result<bool, String> {
    let env = state.env()?;
    blocking(move || {
        Settings::update(&env, |s| s.app_update_check_off = !on)
            .map(|()| on)
            .map_err(|e| t!("Couldn't save the setting: {}", e))
    })
    .await?
}

/// Turns downloading new versions in the background on or off. Returns the
/// saved choice.
pub async fn set_auto_download(state: &AppState, on: bool) -> Result<bool, String> {
    let env = state.env()?;
    blocking(move || {
        Settings::update(&env, |s| s.app_update_auto_download = on)
            .map(|()| on)
            .map_err(|e| t!("Couldn't save the setting: {}", e))
    })
    .await?
}

/// The check at start stops telling about `version`. Returns it once saved.
pub async fn skip_version(state: &AppState, version: String) -> Result<String, String> {
    let env = state.env()?;
    blocking(move || {
        Settings::update(&env, |s| s.skipped_app_version = Some(version.clone()))
            .map(|()| version)
            .map_err(|e| t!("Couldn't save the setting: {}", e))
    })
    .await?
}

// -------------------------------------------------------------- language

/// The language the user picked, `Choice::System` when none.
pub async fn language(state: &AppState) -> Result<Choice, String> {
    let env = state.env()?;
    blocking(move || Choice::from_setting(Settings::load(&env).language.as_deref())).await
}

/// Saves the language choice. Returns it once saved.
pub async fn set_language(state: &AppState, choice: Choice) -> Result<Choice, String> {
    let env = state.env()?;
    blocking(move || {
        Settings::update(&env, |s| s.language = choice.to_setting())
            .map(|()| choice)
            .map_err(|e| t!("Couldn't save the setting: {}", e))
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_notes_are_short_and_newest_first() {
        let all = releases(NOTES);
        assert!(!all.is_empty());
        for pair in all.windows(2) {
            assert!(is_newer(&pair[0].version, &pair[1].version));
        }
        for r in &all {
            assert!((3..=5).contains(&r.notes.len()), "{}", r.version);
        }
        // Every language tells about the same releases.
        let vi = releases(NOTES_VI);
        let shape = |all: &[Release]| -> Vec<(String, usize)> {
            all.iter()
                .map(|r| (r.version.clone(), r.notes.len()))
                .collect()
        };
        assert_eq!(shape(&all), shape(&vi));
    }

    #[tokio::test]
    async fn the_language_choice_is_saved() {
        let home = tempfile::tempdir().expect("tempdir");
        let state = AppState::new(Some(skills_core::Env::new(home.path().into(), [])));
        assert_eq!(language(&state).await, Ok(Choice::System));
        let vi = Choice::Is(Lang::Vi);
        assert_eq!(set_language(&state, vi).await, Ok(vi));
        assert_eq!(language(&state).await, Ok(vi));
        assert_eq!(
            set_language(&state, Choice::System).await,
            Ok(Choice::System)
        );
        assert_eq!(language(&state).await, Ok(Choice::System));
    }

    #[test]
    fn only_releases_since_the_last_look_are_new() {
        let all = releases("## 2.0.0\n- a\n## 1.2.0\n- b\n## 1.1.0\n- c\n");
        // Two releases skipped: both are shown, the unreleased one isn't.
        let skipped = pick(all.clone(), "1.2.0", "1.0.0");
        assert!(skipped.unseen);
        let versions: Vec<&str> = skipped
            .releases
            .iter()
            .map(|r| r.version.as_str())
            .collect();
        assert_eq!(versions, ["1.2.0", "1.1.0"]);
        // A patch release announces nothing; the page still has the latest.
        let patch = pick(all, "1.2.1", "1.2.0");
        assert!(!patch.unseen);
        assert_eq!(patch.releases[0].version, "1.2.0");
    }

    #[test]
    fn links_fit_the_build() {
        for row in rows() {
            match url(row.act) {
                Some(link) => assert!(link.starts_with("https://") || link.starts_with("mailto:")),
                None => assert!(matches!(row.act, Act::CheckUpdate | Act::Share)),
            }
        }
        let mail = url(Act::Feedback).expect("mail");
        assert!(mail.contains(FEEDBACK) && !mail.contains(' ') && !mail.contains('\n'));
        assert_eq!(rows().iter().any(|r| r.act == Act::Donate), !STORE);
        assert_eq!(
            rows().iter().any(|r| r.act == Act::CheckUpdate),
            SELF_UPDATE
        );
    }
}
