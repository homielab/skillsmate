//! SkillsMate's own settings, kept in `<data dir>/settings.json`.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::env::Env;
use crate::error::{Error, Result};
use crate::lock::write_atomic;

const FILE: &str = "settings.json";
/// The update check at start runs at most this often.
const CHECK_EVERY_SECS: u64 = 86_400;
/// One change of the saved settings at a time ([`Settings::update`]).
static CHANGING: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// Check skills.sh for skill updates when the app starts. It sends the
    /// names of the installed skills, so it is off until the user turns it on.
    pub check_updates_at_start: bool,
    /// Unix time of the last check at start.
    pub last_update_check: Option<u64>,
    /// The user turned off the check for a new version of the app at start.
    pub app_update_check_off: bool,
    /// Unix time of the last check for a new version of the app at start.
    pub last_app_update_check: Option<u64>,
    /// The version whose What's New the user has seen. `None` on a new setup.
    pub last_seen_whats_new: Option<String>,
    /// The app's language (`en`, `vi`). `None` follows the system.
    pub language: Option<String>,
    /// The newer version of the app the user chose not to be told about.
    pub skipped_app_version: Option<String>,
    /// Download a newer version of the app as soon as the check finds one.
    pub app_update_auto_download: bool,
    /// What a newer version of the app saved here, kept as it is.
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

impl Settings {
    /// The saved settings; the defaults when nothing was saved or it can't be
    /// read.
    pub fn load(env: &Env) -> Self {
        std::fs::read(env.data_dir().join(FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// Whether a settings file is there that can't be read. Its choices are
    /// unknown, so nothing they would have turned off may run.
    pub fn unreadable(env: &Env) -> bool {
        // Bytes, not text: a file that isn't UTF-8 is unreadable too.
        std::fs::read(env.data_dir().join(FILE))
            .is_ok_and(|bytes| serde_json::from_slice::<Self>(&bytes).is_err())
    }

    /// Changes the saved settings: loads them, lets `change` edit them and
    /// saves when something changed. One caller at a time, so two changes at
    /// start can't undo each other. A file that can't be read is kept as
    /// `settings.json.bad` before it is replaced.
    pub fn update<T>(env: &Env, change: impl FnOnce(&mut Self) -> T) -> Result<T> {
        let _one = CHANGING.lock().unwrap_or_else(PoisonError::into_inner);
        if Self::unreadable(env) {
            let path = env.data_dir().join(FILE);
            std::fs::rename(&path, path.with_extension("json.bad"))
                .map_err(|e| Error::io(&path, e))?;
        }
        let mut settings = Self::load(env);
        let before = settings.clone();
        let out = change(&mut settings);
        if settings != before {
            settings.save(env)?;
        }
        Ok(out)
    }

    pub fn save(&self, env: &Env) -> Result<()> {
        let path = env.data_dir().join(FILE);
        let json = serde_json::to_string_pretty(self).map_err(|e| Error::Json {
            path: path.clone(),
            source: e,
        })?;
        write_atomic(&path, json.as_bytes())
    }

    /// Whether the check at start should run at `now` (Unix time): turned on,
    /// and not run in the last day. A last check in the future (the clock was
    /// set back) doesn't hold it off.
    pub fn update_check_due(&self, now: u64) -> bool {
        self.check_updates_at_start
            && self
                .last_update_check
                .is_none_or(|last| last > now || now - last >= CHECK_EVERY_SECS)
    }
}

impl Settings {
    /// Whether the check for a new version of the app should run at `now`:
    /// not turned off, and not run in the last day.
    pub fn app_update_check_due(&self, now: u64) -> bool {
        !self.app_update_check_off
            && self
                .last_app_update_check
                .is_none_or(|last| last > now || now - last >= CHECK_EVERY_SECS)
    }
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_by_default_and_due_once_a_day_when_on() {
        let now = 1_800_000_000;
        let mut s = Settings::default();
        assert!(!s.check_updates_at_start);
        // The app's own check is on until turned off, once a day.
        assert!(s.app_update_check_due(now));
        s.last_app_update_check = Some(now - 60);
        assert!(!s.app_update_check_due(now));
        s.last_app_update_check = Some(now - CHECK_EVERY_SECS);
        assert!(s.app_update_check_due(now));
        s.app_update_check_off = true;
        assert!(!s.app_update_check_due(now));
        s.app_update_check_off = false;
        assert!(!s.update_check_due(now));

        s.check_updates_at_start = true;
        assert!(s.update_check_due(now), "never checked");
        s.last_update_check = Some(now);
        assert!(!s.update_check_due(now));
        assert!(!s.update_check_due(now + CHECK_EVERY_SECS - 1));
        assert!(s.update_check_due(now + CHECK_EVERY_SECS));
        assert!(s.update_check_due(now - 10), "clock set back");

        s.check_updates_at_start = false;
        assert!(!s.update_check_due(now + CHECK_EVERY_SECS));
    }

    #[test]
    fn saved_settings_are_read_back_and_bad_files_mean_defaults() {
        let home = tempfile::tempdir().expect("tempdir");
        let env = Env::new(home.path().into(), []);
        assert_eq!(Settings::load(&env), Settings::default());

        let saved = Settings {
            check_updates_at_start: true,
            last_update_check: Some(42),
            ..Settings::default()
        };
        saved.save(&env).expect("save");
        assert_eq!(Settings::load(&env), saved);

        std::fs::write(env.data_dir().join(FILE), "not json").expect("write");
        assert_eq!(Settings::load(&env), Settings::default());
        // Unknown and missing fields are fine: an older or newer version's file.
        std::fs::write(env.data_dir().join(FILE), r#"{"later": 1}"#).expect("write");
        let mut read = Settings::load(&env);
        assert!(
            read.other.remove("later").is_some(),
            "kept for that version"
        );
        assert_eq!(read, Settings::default());
    }

    #[test]
    fn changes_keep_what_others_saved_and_what_they_do_not_know() {
        let home = tempfile::tempdir().expect("tempdir");
        let env = Env::new(home.path().into(), []);
        // Nothing changed, nothing written.
        Settings::update(&env, |_| ()).expect("update");
        assert!(!env.data_dir().join(FILE).exists());

        Settings::update(&env, |s| s.last_update_check = Some(1)).expect("update");
        Settings::update(&env, |s| s.language = Some("vi".into())).expect("update");
        let saved = Settings::load(&env);
        assert_eq!(saved.last_update_check, Some(1));
        assert_eq!(saved.language.as_deref(), Some("vi"));

        // A newer version's field survives a change made by this one.
        let path = env.data_dir().join(FILE);
        std::fs::write(&path, r#"{"later": 1, "language": "vi"}"#).expect("write");
        Settings::update(&env, |s| s.app_update_check_off = true).expect("update");
        let text = std::fs::read_to_string(&path).expect("read");
        assert!(text.contains("later") && text.contains("vi"));

        // A file that can't be read is set aside, not written over.
        std::fs::write(&path, "not json").expect("write");
        assert!(Settings::unreadable(&env));
        Settings::update(&env, |s| s.language = Some("en".into())).expect("update");
        assert!(!Settings::unreadable(&env));
        let kept = std::fs::read_to_string(path.with_extension("json.bad")).expect("kept");
        assert_eq!(kept, "not json");
    }
}
