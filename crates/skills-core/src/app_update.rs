//! Checking for a newer SkillsMate release on GitHub.

use std::time::Duration;

use serde::Deserialize;

use crate::error::{Error, Result};
use crate::sanitize::sanitize_display;

#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub version: String,
    pub url: String,
}

#[derive(Deserialize)]
struct RawRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

/// `owner/repo` from a `https://github.com/owner/repo` URL.
pub fn github_repo(url: &str) -> Option<String> {
    let rest = url.trim_end_matches('/').trim_end_matches(".git");
    let rest = rest.strip_prefix("https://github.com/")?;
    let mut parts = rest.split('/');
    let (owner, repo) = (parts.next()?, parts.next()?);
    let valid = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    (parts.next().is_none() && valid(owner) && valid(repo)).then(|| format!("{owner}/{repo}"))
}

/// The latest published release, or `None` if the repo has none yet.
pub async fn latest_release(repo: &str) -> Result<Option<Release>> {
    let http = reqwest::Client::builder()
        .user_agent(concat!("skillsmate/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(15))
        .https_only(true)
        .build()?;
    let resp = http
        .get(format!(
            "https://api.github.com/repos/{repo}/releases/latest"
        ))
        .header("Accept", "application/vnd.github+json")
        .send()
        .await?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let raw: RawRelease = resp.error_for_status()?.json().await?;
    if raw.draft || raw.prerelease {
        return Ok(None);
    }
    let expected = format!("https://github.com/{repo}/releases/");
    if !raw.html_url.starts_with(&expected) {
        return Err(Error::Parse("unexpected release URL".into()));
    }
    Ok(Some(Release {
        version: sanitize_display(raw.tag_name.trim_start_matches('v')),
        url: raw.html_url,
    }))
}

/// What a release says about itself, a few short lines in each language of
/// the app. Empty when the release has no update file or no notes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReleaseNotes {
    pub en: Vec<String>,
    pub vi: Vec<String>,
}

#[derive(Deserialize)]
struct RawManifest {
    #[serde(default)]
    notes: String,
    #[serde(default)]
    notes_vi: String,
}

/// The update file of the latest release: what the in-app update reads, and
/// where the notes of a release come from.
pub fn latest_manifest_url(repo: &str) -> String {
    format!("https://github.com/{repo}/releases/latest/download/{MANIFEST}")
}

/// Where a release's own files are.
pub fn download_prefix(repo: &str) -> String {
    format!("https://github.com/{repo}/releases/download/")
}

const MANIFEST: &str = "latest.json";
const MAX_MANIFEST_BYTES: usize = 64 * 1024;
const MAX_NOTES: usize = 6;
const MAX_NOTE_CHARS: usize = 200;

/// The lines of a release's notes: one per line, with or without a dash.
pub fn note_lines(text: &str) -> Vec<String> {
    text.lines()
        .map(|line| line.trim().trim_start_matches("- ").trim())
        .filter(|line| !line.is_empty())
        .take(MAX_NOTES)
        .map(|line| sanitize_display(&line.chars().take(MAX_NOTE_CHARS).collect::<String>()))
        .collect()
}

/// The notes of release `version` (as [`latest_release`] returned it).
pub async fn release_notes(repo: &str, version: &str) -> Result<ReleaseNotes> {
    let plain = !version.is_empty()
        && version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'));
    if !plain {
        return Err(Error::Parse("unexpected version".into()));
    }
    let http = reqwest::Client::builder()
        .user_agent(concat!("skillsmate/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(15))
        .https_only(true)
        .build()?;
    let url = format!("{}v{version}/{MANIFEST}", download_prefix(repo));
    let resp = http.get(url).send().await?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(ReleaseNotes::default());
    }
    let body = resp.error_for_status()?.bytes().await?;
    if body.len() > MAX_MANIFEST_BYTES {
        return Err(Error::Parse("update file too large".into()));
    }
    let raw: RawManifest =
        serde_json::from_slice(&body).map_err(|e| Error::Parse(e.to_string()))?;
    Ok(ReleaseNotes {
        en: note_lines(&raw.notes),
        vi: note_lines(&raw.notes_vi),
    })
}

/// Whether `candidate` is a newer version than `current` (`1.10.0` > `1.9.2`;
/// a pre-release such as `2.0.0-beta` is older than `2.0.0`).
pub fn is_newer(candidate: &str, current: &str) -> bool {
    fn parse(v: &str) -> (Vec<u64>, bool) {
        let v = v.trim().trim_start_matches('v');
        let (core, pre) = match v.split_once('-') {
            Some((c, _)) => (c, true),
            None => (v, false),
        };
        let mut nums: Vec<u64> = core.split('.').map(|p| p.parse().unwrap_or(0)).collect();
        nums.resize(3, 0);
        (nums, pre)
    }
    let (a, a_pre) = parse(candidate);
    let (b, b_pre) = parse(current);
    match a.cmp(&b) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => !a_pre && b_pre,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_numerically() {
        assert!(is_newer("0.2.0", "0.1.0"));
        assert!(is_newer("v1.10.0", "1.9.2"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.1.0", "0.2.0"));
        assert!(is_newer("2.0.0", "2.0.0-beta.1"));
        assert!(!is_newer("2.0.0-beta.1", "2.0.0"));
    }

    #[test]
    fn notes_are_a_few_short_plain_lines() {
        let lines = note_lines("- First\n\n  - Second\u{1b}[31m\nThird\n");
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], "First");
        assert!(!lines[1].contains('\u{1b}'));
        let many = "- x\n".repeat(50);
        assert_eq!(note_lines(&many).len(), MAX_NOTES);
        let long = format!("- {}", "y".repeat(5_000));
        assert_eq!(note_lines(&long)[0].chars().count(), MAX_NOTE_CHARS);
    }

    #[test]
    fn repo_from_url() {
        assert_eq!(
            github_repo("https://github.com/acme/skillsmate").as_deref(),
            Some("acme/skillsmate")
        );
        assert_eq!(
            github_repo("https://github.com/acme/skillsmate.git/").as_deref(),
            Some("acme/skillsmate")
        );
        assert_eq!(github_repo("https://example.com/acme/x"), None);
        assert_eq!(github_repo("https://github.com/acme/x/y"), None);
    }
}
