//! How an installed skill compares with its published version, and the
//! baselines that tell which side changed.

use crate::env::Env;
use crate::error::{Error, Result};
use crate::files::{content_hash, FileMap};
use crate::lock::write_atomic;
use std::collections::BTreeMap;

/// How an installed skill compares with its published version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateState {
    UpToDate,
    /// The published version changed; your copy is untouched since install.
    UpdateAvailable,
    /// You changed your copy; the published version is unchanged.
    EditedLocally,
    /// Both changed since SkillsMate installed it.
    Diverged,
    /// Different, and there's no record of what was installed (installed by
    /// the CLI or by hand), so we can't tell which side changed.
    Differs,
}

impl UpdateState {
    pub const ALL: [UpdateState; 5] = [
        Self::UpToDate,
        Self::UpdateAvailable,
        Self::EditedLocally,
        Self::Diverged,
        Self::Differs,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::UpToDate => "Up to date",
            Self::UpdateAvailable => "Update available",
            Self::EditedLocally => "Edited locally",
            Self::Diverged => "Edited locally and updated",
            Self::Differs => "Differs from skills.sh",
        }
    }
}

pub fn compare(local: &FileMap, remote: &FileMap, baseline: Option<&str>) -> UpdateState {
    if local == remote {
        return UpdateState::UpToDate;
    }
    let Some(base) = baseline else {
        return UpdateState::Differs;
    };
    let (l, r) = (content_hash(local), content_hash(remote));
    match (l == base, r == base) {
        (true, false) => UpdateState::UpdateAvailable,
        (false, true) => UpdateState::EditedLocally,
        _ => UpdateState::Diverged,
    }
}

/// Hash of what SkillsMate last installed for each skill, so later checks can
/// tell your edits apart from upstream updates.
pub fn load_baselines(env: &Env) -> BTreeMap<String, String> {
    std::fs::read_to_string(env.data_dir().join("baselines.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub(super) fn set_baseline(env: &Env, name: &str, hash: Option<String>) -> Result<()> {
    let mut all = load_baselines(env);
    match hash {
        Some(h) => all.insert(name.to_owned(), h),
        None => all.remove(name),
    };
    let json = serde_json::to_string_pretty(&all).map_err(|e| Error::Json {
        path: env.data_dir().join("baselines.json"),
        source: e,
    })?;
    write_atomic(&env.data_dir().join("baselines.json"), json.as_bytes())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::manage::testkit::*;

    #[test]
    fn compare_uses_baseline() {
        let (v1, v2) = (files("v1"), files("v2"));
        let base = content_hash(&v1);
        assert_eq!(compare(&v1, &v1, None), UpdateState::UpToDate);
        assert_eq!(compare(&v1, &v2, None), UpdateState::Differs);
        assert_eq!(compare(&v1, &v2, Some(&base)), UpdateState::UpdateAvailable);
        assert_eq!(compare(&v2, &v1, Some(&base)), UpdateState::EditedLocally);
        assert_eq!(
            compare(&files("x"), &v2, Some(&base)),
            UpdateState::Diverged
        );
    }
}
