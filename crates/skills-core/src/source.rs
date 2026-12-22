//! Skills straight from a GitHub repo or a local folder, like the CLI's
//! `skills add <source>`: reading what the user typed, finding the skills in
//! it and fetching their files.
//!
//! GitHub repos are read without git, the way the CLI's fast path does: one
//! call to the Trees API, then the files from `raw.githubusercontent.com`.
//! The rules follow `src/sources/parser.ts` and `findSkillMdPaths` in
//! `src/sources/blob.ts` of vercel-labs/skills.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::StreamExt;
use serde::Deserialize;

use crate::agents::project_skill_dirs;
use crate::files::{is_installable, read_skill_files, FileMap, MAX_FILES, MAX_TOTAL_BYTES};
use crate::manage::Origin;
use crate::skill_md::{self, SkillMeta, MAX_SKILL_MD_BYTES, SKILL_FILE};
use crate::{Error, Result};

/// How deep skills may sit inside a known skills folder
/// (`skills/<category>/<category>/<skill>`).
const CONTAINER_DEPTH: usize = 3;
/// Folders that never hold skills.
const SKIP_DIRS: [&str; 3] = ["node_modules", ".git", "__pycache__"];
/// The most skills listed from one source.
pub const MAX_SKILLS: usize = 300;
/// GitHub's tree listing of a large repo is a few MB.
const MAX_TREE_BYTES: usize = 16 * 1024 * 1024;
/// Folders looked at when searching a local folder, so a pick like the home
/// folder ends instead of walking the whole disk.
const MAX_LOCAL_DIRS: usize = 20_000;
/// Files fetched at the same time.
const PARALLEL: usize = 8;

/// Where skills come from, as the user typed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    GitHub(Repo),
    /// A folder on this computer (absolute).
    Local(PathBuf),
}

/// A GitHub repo, with what the user narrowed it to.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Repo {
    /// `owner/repo`.
    pub owner_repo: String,
    /// Branch, tag or commit; `None` is the default branch.
    pub git_ref: Option<String>,
    /// Folder inside the repo to look in.
    pub subpath: Option<String>,
    /// Only the skill with this name (`owner/repo@skill`).
    pub skill: Option<String>,
}

impl Repo {
    /// The URL the CLI records in the lockfile.
    pub fn url(&self) -> String {
        format!("https://github.com/{}.git", self.owner_repo)
    }
}

fn refused<T>(text: &str) -> Result<T> {
    Err(Error::Refused(text.into()))
}

const UNSUPPORTED: &str =
    "Enter a GitHub repo (owner/repo or a github.com link) or the full path of a folder.";

/// Reads what the user typed: `owner/repo`, `owner/repo/sub/folder`,
/// `owner/repo@skill`, `owner/repo#branch`, a github.com link (also
/// `/tree/<branch>/<folder>`), or the full path of a local folder (`~/` is
/// `home`). Nothing else is supported, and nothing is fetched here.
pub fn parse(input: &str, home: &Path) -> Result<Source> {
    let input = input.trim();
    if input.is_empty() {
        return refused(UNSUPPORTED);
    }
    if let Some(rest) = input.strip_prefix("~/") {
        return Ok(Source::Local(home.join(rest)));
    }
    if Path::new(input).is_absolute() {
        return Ok(Source::Local(PathBuf::from(input)));
    }
    if input.starts_with('.') || input.starts_with('~') {
        return refused("Enter the full path of the folder, or pick it with Choose folder.");
    }

    // `#ref` and `#ref@skill`.
    let (input, fragment) = match input.split_once('#') {
        Some((before, fragment)) => (before, Some(fragment)),
        None => (input, None),
    };
    let (mut git_ref, mut skill) = (None, None);
    if let Some(fragment) = fragment.filter(|f| !f.is_empty()) {
        match fragment.split_once('@') {
            Some((r, s)) => {
                git_ref = Some(r).filter(|r| !r.is_empty()).map(percent_decode);
                skill = Some(s).filter(|s| !s.is_empty()).map(percent_decode);
            }
            None => git_ref = Some(percent_decode(fragment)),
        }
    }
    let input = input.strip_prefix("github:").unwrap_or(input);

    let (owner, repo, subpath) = if let Some(segments) = github_url_segments(input)? {
        let mut it = segments.into_iter();
        let (Some(owner), Some(repo)) = (it.next(), it.next()) else {
            return refused("That link doesn't name a repo (github.com/owner/repo).");
        };
        let rest: Vec<&str> = it.collect();
        let mut subpath = None;
        // Other repo pages (issues, blob…) resolve to the repo.
        if rest.first() == Some(&"tree") && rest.len() > 1 {
            git_ref = Some(percent_decode(rest[1]));
            if rest.len() > 2 {
                let decoded: Vec<String> = rest[2..].iter().map(|s| percent_decode(s)).collect();
                subpath = Some(decoded.join("/"));
            }
        }
        (owner.to_owned(), repo.to_owned(), subpath)
    } else {
        if input.contains(':') {
            return refused(UNSUPPORTED);
        }
        let Some((owner, rest)) = input.split_once('/') else {
            return refused(UNSUPPORTED);
        };
        match rest.split_once('@') {
            // `owner/repo@skill`
            Some((repo, name)) if !repo.contains('/') && !name.is_empty() => {
                if is_version_pin(name) && git_ref.is_none() && skill.is_none() {
                    git_ref = Some(name.to_owned());
                } else if skill.is_none() {
                    skill = Some(name.to_owned());
                }
                (owner.to_owned(), repo.to_owned(), None)
            }
            _ => {
                let rest = rest.trim_end_matches('/');
                let (repo, subpath) = match rest.split_once('/') {
                    Some((repo, sub)) => (repo, Some(sub.to_owned())),
                    None => (rest, None),
                };
                (owner.to_owned(), repo.to_owned(), subpath)
            }
        }
    };

    let repo = repo.strip_suffix(".git").unwrap_or(&repo);
    let owner_ok = !owner.is_empty()
        && owner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-');
    let repo_ok = !repo.is_empty()
        && repo != "."
        && repo != ".."
        && repo
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if !owner_ok || !repo_ok {
        return refused(UNSUPPORTED);
    }
    let subpath = match subpath {
        Some(sub) => {
            let sub = sub.replace('\\', "/");
            if sub.split('/').any(|seg| seg == "..") {
                return refused("The folder inside the repo can't contain \"..\".");
            }
            let sub = sub.trim_matches('/').to_owned();
            Some(sub).filter(|s| !s.is_empty())
        }
        None => None,
    };
    Ok(Source::GitHub(Repo {
        owner_repo: format!("{owner}/{repo}"),
        git_ref: git_ref.filter(|r| !r.is_empty()),
        subpath,
        skill,
    }))
}

/// The path segments of a github.com link; `None` when `input` isn't a link
/// to GitHub. Links to other hosts are refused.
fn github_url_segments(input: &str) -> Result<Option<Vec<&str>>> {
    let lower = input.to_ascii_lowercase();
    let (rest, has_scheme) = if lower.starts_with("https://") {
        (&input[8..], true)
    } else if lower.starts_with("http://") {
        (&input[7..], true)
    } else {
        (input, false)
    };
    let rest = rest.split('?').next().unwrap_or(rest);
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = authority.rsplit('@').next().unwrap_or(authority);
    let host = host.split(':').next().unwrap_or(host).to_ascii_lowercase();
    if host != "github.com" && host != "www.github.com" {
        if has_scheme {
            return refused(UNSUPPORTED);
        }
        return Ok(None);
    }
    Ok(Some(path.split('/').filter(|s| !s.is_empty()).collect()))
}

/// `v1.2.3`, `1.2` or a commit hash: `owner/repo@<this>` pins a version.
fn is_version_pin(value: &str) -> bool {
    let is_sha = (7..=40).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_hexdigit());
    let version = value.strip_prefix('v').unwrap_or(value);
    let core = version.split(['-', '+']).next().unwrap_or(version);
    let parts: Vec<&str> = core.split('.').collect();
    let is_version = parts.len() > 1
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    is_sha || is_version
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((hi * 16 + lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_owned())
}

// ------------------------------------------------------------- discovery ---

fn is_skill_md(path: &str) -> bool {
    path.rsplit('/')
        .next()
        .is_some_and(|file| file.eq_ignore_ascii_case(SKILL_FILE))
}

/// The SKILL.md files that count as skills among `paths` (`/`-separated,
/// relative to the repo or folder), looking only inside `subpath` when given.
///
/// Like the CLI: a SKILL.md at the root or one folder down, then the known
/// skills folders (`skills/`, `skills/.curated/`, each agent's own folder…)
/// up to three folders deep; when none of those has a skill, any SKILL.md up
/// to five folders deep.
pub fn find_skill_md_paths(paths: &[String], subpath: Option<&str>) -> Vec<String> {
    let prefix = match subpath {
        Some(sub) if !sub.is_empty() => format!("{}/", sub.trim_end_matches('/')),
        _ => String::new(),
    };
    let skill_mds: Vec<&String> = paths
        .iter()
        .filter(|p| is_skill_md(p) && (prefix.is_empty() || p.starts_with(&prefix)))
        .collect();
    if skill_mds.is_empty() {
        return Vec::new();
    }
    let lower: HashSet<String> = skill_mds.iter().map(|p| p.to_lowercase()).collect();
    // A `skills` folder picked directly is a skills folder itself, unless it
    // has its own `skills/` inside.
    let nested = format!("{prefix}skills/");
    let root_is_container = (prefix == "skills/" || prefix.ends_with("/skills/"))
        && !paths.iter().any(|p| p.starts_with(&nested));

    let mut priority = vec![
        String::new(),
        "skills/".to_owned(),
        "skills/.curated/".to_owned(),
        "skills/.experimental/".to_owned(),
        "skills/.system/".to_owned(),
    ];
    priority.extend(project_skill_dirs().iter().map(|d| format!("{d}/")));

    let mut found: Vec<String> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for container in &priority {
        let full = format!("{prefix}{container}");
        let is_container = !container.is_empty() || root_is_container;
        for path in &skill_mds {
            let Some(rest) = path.strip_prefix(&full) else {
                continue;
            };
            let parts: Vec<&str> = rest.split('/').collect();
            let take = match parts.len() {
                1 | 2 => true,
                n if is_container && n <= CONTAINER_DEPTH + 1 => {
                    // Not inside another skill, nor inside a skipped folder.
                    let dirs = &parts[..n - 1];
                    let inside_skill = (1..dirs.len()).any(|i| {
                        let ancestor = dirs[..i].join("/");
                        lower.contains(&format!("{full}{ancestor}/skill.md").to_lowercase())
                    });
                    !inside_skill && dirs.iter().all(|d| !SKIP_DIRS.contains(d))
                }
                _ => false,
            };
            if take && seen.insert(path.as_str()) {
                found.push((*path).clone());
            }
        }
    }
    if !found.is_empty() {
        return found;
    }
    skill_mds
        .into_iter()
        .filter(|p| p.split('/').count() <= 6)
        .cloned()
        .collect()
}

/// The folder of a SKILL.md path; empty for one at the root.
fn folder_of(skill_md_path: &str) -> &str {
    skill_md_path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// A skill found in a source, not installed yet.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub meta: SkillMeta,
    /// Its SKILL.md inside the source, e.g. `skills/pdf/SKILL.md`.
    pub path: String,
}

/// Keeps the skills worth listing from parsed SKILL.md files, in order: one
/// per name (the first wins), none marked internal, only `only` when the
/// user named one. Returns them with how many files couldn't be read as a
/// skill.
pub fn select(
    parsed: Vec<(String, std::result::Result<SkillMeta, String>)>,
    only: Option<&str>,
) -> (Vec<Found>, usize) {
    let mut names = HashSet::new();
    let mut unreadable = 0;
    let mut out = Vec::new();
    for (path, meta) in parsed {
        let Ok(meta) = meta else {
            unreadable += 1;
            continue;
        };
        if let Some(only) = only {
            if !meta.name.eq_ignore_ascii_case(only) {
                continue;
            }
        } else if meta.internal {
            continue;
        }
        if names.insert(meta.name.clone()) {
            out.push(Found { meta, path });
        }
    }
    (out, unreadable)
}

// ---------------------------------------------------------------- GitHub ---

/// One entry of a repo's file tree.
#[derive(Debug, Clone, Deserialize)]
pub struct TreeEntry {
    pub path: String,
    /// `blob` (a file) or `tree` (a folder).
    #[serde(rename = "type")]
    pub kind: String,
    pub sha: String,
    #[serde(default)]
    pub size: Option<u64>,
}

/// Every file and folder of a repo at one branch.
#[derive(Debug, Clone)]
pub struct RepoTree {
    pub sha: String,
    /// What it was asked for: the user's ref, or `HEAD`.
    pub branch: String,
    pub entries: Vec<TreeEntry>,
    /// GitHub cut the list short (a very large repo).
    pub truncated: bool,
}

/// Parses the Trees API answer for `branch`.
pub fn parse_tree(json: &str, branch: &str) -> Result<RepoTree> {
    #[derive(Deserialize)]
    struct Raw {
        sha: String,
        tree: Vec<TreeEntry>,
        #[serde(default)]
        truncated: bool,
    }
    let raw: Raw =
        serde_json::from_str(json).map_err(|e| Error::Parse(format!("GitHub's file list: {e}")))?;
    Ok(RepoTree {
        sha: raw.sha,
        branch: branch.to_owned(),
        entries: raw.tree,
        truncated: raw.truncated,
    })
}

impl RepoTree {
    /// The SKILL.md files that count as skills, inside `subpath` when given.
    pub fn skill_md_paths(&self, subpath: Option<&str>) -> Vec<String> {
        let files: Vec<String> = self
            .entries
            .iter()
            .filter(|e| e.kind == "blob")
            .map(|e| e.path.clone())
            .collect();
        find_skill_md_paths(&files, subpath)
    }

    /// The git tree hash of a skill's folder, which the CLI records to see
    /// later whether the skill changed.
    pub fn folder_hash(&self, skill_md_path: &str) -> Option<String> {
        let folder = folder_of(skill_md_path);
        if folder.is_empty() {
            return Some(self.sha.clone());
        }
        self.entries
            .iter()
            .find(|e| e.kind == "tree" && e.path == folder)
            .map(|e| e.sha.clone())
    }

    /// The files of one skill: path inside the skill → path in the repo.
    /// Refuses a skill over the size limits before anything is fetched.
    pub fn skill_files(&self, skill_md_path: &str) -> Result<Vec<(String, String)>> {
        let folder = folder_of(skill_md_path);
        let prefix = if folder.is_empty() {
            String::new()
        } else {
            format!("{folder}/")
        };
        let mut out = Vec::new();
        let mut total = 0u64;
        for entry in self.entries.iter().filter(|e| e.kind == "blob") {
            let Some(rel) = entry.path.strip_prefix(&prefix) else {
                continue;
            };
            if !is_installable(rel) {
                continue;
            }
            total += entry.size.unwrap_or(0);
            if out.len() >= MAX_FILES || total > MAX_TOTAL_BYTES {
                return refused(
                    "This skill is larger than SkillsMate installs (500 files, 10 MB).",
                );
            }
            // The app always reads `SKILL.md`, whatever case the repo uses.
            let rel = if entry.path == skill_md_path {
                SKILL_FILE.to_owned()
            } else {
                rel.to_owned()
            };
            out.push((rel, entry.path.clone()));
        }
        Ok(out)
    }

    /// What to record in the lockfile for a skill from this tree.
    pub fn origin(&self, repo: &Repo, skill_md_path: &str) -> Origin {
        Origin {
            source: repo.owner_repo.clone(),
            git_ref: repo.git_ref.clone(),
            skill_path: Some(skill_md_path.to_owned()),
            folder_hash: self.folder_hash(skill_md_path).unwrap_or_default(),
        }
    }
}

/// Reads public GitHub repos without git and without an account.
#[derive(Debug, Clone)]
pub struct GitHubClient {
    http: reqwest::Client,
}

impl GitHubClient {
    pub fn new() -> Result<Self> {
        let http = reqwest::Client::builder()
            .user_agent(concat!("skillsmate/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(30))
            .https_only(true)
            .build()?;
        Ok(Self { http })
    }

    /// The repo's file tree at the user's ref, or at its default branch.
    pub async fn tree(&self, repo: &Repo) -> Result<RepoTree> {
        let branches: Vec<&str> = match &repo.git_ref {
            Some(r) => vec![r.as_str()],
            None => vec!["HEAD", "main", "master"],
        };
        for branch in branches {
            let mut url = reqwest::Url::parse("https://api.github.com/repos/")
                .map_err(|e| Error::Parse(e.to_string()))?;
            url.path_segments_mut()
                .map_err(|()| Error::Parse("bad URL".into()))?
                .pop_if_empty()
                .extend(repo.owner_repo.split('/'))
                .extend(["git", "trees", branch]);
            url.set_query(Some("recursive=1"));
            let resp = self
                .http
                .get(url)
                .header("Accept", "application/vnd.github.v3+json")
                .send()
                .await?;
            let status = resp.status();
            if status == reqwest::StatusCode::FORBIDDEN
                || status == reqwest::StatusCode::TOO_MANY_REQUESTS
            {
                return refused(
                    "GitHub is limiting requests from this network. Try again in a few minutes.",
                );
            }
            if !status.is_success() {
                continue;
            }
            let body = read_capped(resp, MAX_TREE_BYTES).await?;
            let text = String::from_utf8(body)
                .map_err(|_| Error::Parse("GitHub's file list is not UTF-8".into()))?;
            return parse_tree(&text, branch);
        }
        Err(Error::Refused(match &repo.git_ref {
            Some(r) => format!(
                "Couldn't find {} at \"{r}\" on GitHub. Check the name and the branch; private repos aren't supported.",
                repo.owner_repo
            ),
            None => format!(
                "Couldn't find {} on GitHub. Check the name; private repos aren't supported.",
                repo.owner_repo
            ),
        }))
    }

    /// One file of the repo, at most `cap` bytes.
    async fn file(&self, repo: &Repo, branch: &str, path: &str, cap: usize) -> Result<Vec<u8>> {
        let mut url = reqwest::Url::parse("https://raw.githubusercontent.com/")
            .map_err(|e| Error::Parse(e.to_string()))?;
        url.path_segments_mut()
            .map_err(|()| Error::Parse("bad URL".into()))?
            .pop_if_empty()
            .extend(repo.owner_repo.split('/'))
            .extend(branch.split('/'))
            .extend(path.split('/'));
        let resp = self.http.get(url).send().await?.error_for_status()?;
        read_capped(resp, cap).await
    }

    /// The skills in the repo (inside its subpath, only its named skill),
    /// with how many SKILL.md files couldn't be read as a skill.
    pub async fn skills(&self, repo: &Repo, tree: &RepoTree) -> Result<(Vec<Found>, usize)> {
        let mut paths = tree.skill_md_paths(repo.subpath.as_deref());
        paths.truncate(MAX_SKILLS);
        let parsed: Vec<_> = futures_util::stream::iter(paths)
            .map(|path| async move {
                let cap = MAX_SKILL_MD_BYTES as usize;
                let meta = match self.file(repo, &tree.branch, &path, cap).await {
                    Ok(bytes) => skill_md::parse(&String::from_utf8_lossy(&bytes)),
                    Err(e) => Err(e.to_string()),
                };
                (path, meta)
            })
            .buffered(PARALLEL)
            .collect()
            .await;
        Ok(select(parsed, repo.skill.as_deref()))
    }

    /// Every file of one skill.
    pub async fn download(&self, repo: &Repo, tree: &RepoTree, found: &Found) -> Result<FileMap> {
        let wanted = tree.skill_files(&found.path)?;
        let fetched: Vec<Result<(String, Vec<u8>)>> = futures_util::stream::iter(wanted)
            .map(|(rel, full)| async move {
                let bytes = self
                    .file(repo, &tree.branch, &full, MAX_TOTAL_BYTES as usize)
                    .await?;
                Ok((rel, bytes))
            })
            .buffered(PARALLEL)
            .collect()
            .await;
        let mut files = FileMap::new();
        let mut total = 0u64;
        for item in fetched {
            let (rel, bytes) = item?;
            total += bytes.len() as u64;
            if total > MAX_TOTAL_BYTES {
                return refused(
                    "This skill is larger than SkillsMate installs (500 files, 10 MB).",
                );
            }
            files.insert(rel, bytes);
        }
        if !files.contains_key(SKILL_FILE) {
            return Err(Error::Parse("no SKILL.md".into()));
        }
        Ok(files)
    }
}

async fn read_capped(mut resp: reqwest::Response, cap: usize) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    while let Some(chunk) = resp.chunk().await? {
        if buf.len() + chunk.len() > cap {
            return Err(Error::Parse(format!("response larger than {cap} bytes")));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

// ----------------------------------------------------------------- local ---

/// The skills in a local folder, with how many SKILL.md files couldn't be
/// read as a skill. Found by the same rules as in a repo; links aren't
/// followed.
pub fn local_skills(root: &Path) -> Result<(Vec<Found>, usize)> {
    if !root.is_dir() {
        return Err(Error::Refused(format!(
            "{} isn't a folder.",
            root.display()
        )));
    }
    let mut paths = Vec::new();
    let mut budget = MAX_LOCAL_DIRS;
    walk_skill_mds(root, "", 0, &mut paths, &mut budget);
    paths.sort();
    // A picked `skills` folder is searched like `skills/` in a repo.
    let picked_skills_dir =
        root.file_name().is_some_and(|n| n == "skills") && !root.join("skills").is_dir();
    let mut found = if picked_skills_dir {
        let inside: Vec<String> = paths.iter().map(|p| format!("skills/{p}")).collect();
        find_skill_md_paths(&inside, Some("skills"))
            .into_iter()
            .filter_map(|p| p.strip_prefix("skills/").map(str::to_owned))
            .collect()
    } else {
        find_skill_md_paths(&paths, None)
    };
    found.truncate(MAX_SKILLS);
    let parsed = found
        .into_iter()
        .map(|path| {
            let dir = crate::env::join_rel(root, folder_of(&path));
            let meta = skill_md::read_skill_dir(&dir).map_err(|e| e.to_string());
            (path, meta)
        })
        .collect();
    Ok(select(parsed, None))
}

/// Every file of a skill found by [`local_skills`] in `root`.
pub fn read_local(root: &Path, found: &Found) -> Result<FileMap> {
    let dir = crate::env::join_rel(root, folder_of(&found.path));
    let mut files = read_skill_files(&dir)?;
    files.retain(|path, _| is_installable(path));
    if !files.contains_key(SKILL_FILE) {
        return Err(Error::Parse("no SKILL.md".into()));
    }
    Ok(files)
}

fn walk_skill_mds(dir: &Path, rel: &str, depth: usize, out: &mut Vec<String>, budget: &mut usize) {
    if *budget == 0 {
        return;
    }
    *budget -= 1;
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = if rel.is_empty() {
            name.clone()
        } else {
            format!("{rel}/{name}")
        };
        if kind.is_dir() {
            if depth < 5 && !SKIP_DIRS.contains(&name.as_str()) {
                walk_skill_mds(&entry.path(), &path, depth + 1, out, budget);
            }
        } else if kind.is_file() && name == SKILL_FILE {
            out.push(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn github(input: &str) -> Repo {
        match parse(input, Path::new("/home/me")) {
            Ok(Source::GitHub(repo)) => repo,
            other => panic!("{input}: {other:?}"),
        }
    }

    fn paths(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn reads_repos_links_and_folders() {
        let plain = github("vercel-labs/agent-skills");
        assert_eq!(plain.owner_repo, "vercel-labs/agent-skills");
        assert_eq!(
            plain,
            github(" https://github.com/vercel-labs/agent-skills.git ")
        );
        assert_eq!(
            plain,
            github("github.com/vercel-labs/agent-skills/issues/3")
        );
        assert_eq!(
            plain.url(),
            "https://github.com/vercel-labs/agent-skills.git"
        );

        let sub = github("https://github.com/o/r/tree/feat%2Fx/skills/pdf?tab=readme");
        assert_eq!(sub.git_ref.as_deref(), Some("feat/x"));
        assert_eq!(sub.subpath.as_deref(), Some("skills/pdf"));
        assert_eq!(
            github("o/r/skills/pdf/").subpath.as_deref(),
            Some("skills/pdf")
        );
        assert_eq!(github("o/r@pdf").skill.as_deref(), Some("pdf"));
        assert_eq!(github("o/r@v1.2.0").git_ref.as_deref(), Some("v1.2.0"));
        let both = github("o/r#dev@pdf");
        assert_eq!(both.git_ref.as_deref(), Some("dev"));
        assert_eq!(both.skill.as_deref(), Some("pdf"));

        let home = Path::new("/home/me");
        let abs = if cfg!(windows) {
            "C:\\skills"
        } else {
            "/tmp/skills"
        };
        assert_eq!(parse(abs, home).ok(), Some(Source::Local(abs.into())));
        assert_eq!(
            parse("~/my skills", home).ok(),
            Some(Source::Local(home.join("my skills")))
        );
    }

    #[test]
    fn refuses_what_it_cannot_fetch() {
        let home = Path::new("/home/me");
        for bad in [
            "",
            "pdf",
            "./skills",
            "https://gitlab.com/o/r",
            "https://example.com/skill.zip",
            "git@github.com:o/r.git",
            "o/r/../../etc",
            "o w/r",
            "o/..",
            "https://github.com/onlyowner",
        ] {
            assert!(
                matches!(parse(bad, home), Err(Error::Refused(_))),
                "{bad:?} should be refused"
            );
        }
    }

    #[test]
    fn finds_skills_like_the_cli() {
        // Root-level folders and known skills folders, three levels deep.
        let repo = paths(&[
            "README.md",
            "pdf/SKILL.md",
            "skills/a/SKILL.md",
            "skills/cat/b/SKILL.md",
            "skills/cat/sub/c/SKILL.md",
            "skills/cat/sub/deeper/d/SKILL.md",
            "skills/a/nested/SKILL.md",
            "skills/node_modules/x/y/SKILL.md",
            ".claude/skills/e/skill.md",
            "examples/deep/f/SKILL.md",
        ]);
        assert_eq!(
            find_skill_md_paths(&repo, None),
            paths(&[
                "pdf/SKILL.md",
                "skills/a/SKILL.md",
                "skills/cat/b/SKILL.md",
                "skills/cat/sub/c/SKILL.md",
                ".claude/skills/e/skill.md",
            ])
        );
        // Nothing in the usual places: any SKILL.md up to five folders deep.
        let odd = paths(&["examples/deep/f/SKILL.md", "a/b/c/d/e/f/SKILL.md"]);
        assert_eq!(
            find_skill_md_paths(&odd, None),
            paths(&["examples/deep/f/SKILL.md"])
        );
        // A subpath narrows it; a `skills` subpath is searched as a skills folder.
        assert_eq!(
            find_skill_md_paths(&repo, Some("skills/cat")),
            paths(&["skills/cat/b/SKILL.md"])
        );
        assert_eq!(
            find_skill_md_paths(&repo, Some("skills")),
            paths(&[
                "skills/a/SKILL.md",
                "skills/cat/b/SKILL.md",
                "skills/cat/sub/c/SKILL.md",
            ])
        );
        assert!(find_skill_md_paths(&paths(&["README.md"]), None).is_empty());
    }

    #[test]
    fn tree_gives_files_hash_and_lock_origin() {
        let json = r#"{"sha":"root1","truncated":false,"tree":[
            {"path":"skills","type":"tree","sha":"t0"},
            {"path":"skills/pdf","type":"tree","sha":"t1"},
            {"path":"skills/pdf/SKILL.md","type":"blob","sha":"b1","size":120},
            {"path":"skills/pdf/scripts/run.py","type":"blob","sha":"b2","size":40},
            {"path":"skills/pdf/metadata.json","type":"blob","sha":"b3","size":9},
            {"path":"skills/pdf/.git/config","type":"blob","sha":"b4","size":9},
            {"path":"skills/pdf-tools/SKILL.md","type":"blob","sha":"b5","size":10},
            {"path":"SKILL.md","type":"blob","sha":"b6","size":10}
        ]}"#;
        let tree = parse_tree(json, "HEAD").expect("tree");
        assert_eq!(
            tree.skill_files("skills/pdf/SKILL.md").expect("files"),
            vec![
                ("SKILL.md".to_owned(), "skills/pdf/SKILL.md".to_owned()),
                (
                    "scripts/run.py".to_owned(),
                    "skills/pdf/scripts/run.py".to_owned()
                ),
            ]
        );
        let repo = github("o/r#dev");
        let origin = tree.origin(&repo, "skills/pdf/SKILL.md");
        assert_eq!(origin.source, "o/r");
        assert_eq!(origin.git_ref.as_deref(), Some("dev"));
        assert_eq!(origin.skill_path.as_deref(), Some("skills/pdf/SKILL.md"));
        assert_eq!(origin.folder_hash, "t1");
        assert_eq!(tree.folder_hash("SKILL.md").as_deref(), Some("root1"));

        let big = r#"{"sha":"s","tree":[
            {"path":"a/SKILL.md","type":"blob","sha":"1","size":10},
            {"path":"a/model.bin","type":"blob","sha":"2","size":99999999}
        ]}"#;
        let tree = parse_tree(big, "HEAD").expect("tree");
        assert!(matches!(
            tree.skill_files("a/SKILL.md"),
            Err(Error::Refused(_))
        ));
        assert!(parse_tree("{\"message\":\"Not Found\"}", "HEAD").is_err());
    }

    #[test]
    fn local_folder_lists_and_reads_skills() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path().join("skills");
        let write = |rel: &str, text: &str| {
            let path = crate::env::join_rel(&root, rel);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
            std::fs::write(path, text).expect("write");
        };
        let md = |name: &str| format!("---\nname: {name}\ndescription: Does {name}.\n---\nBody\n");
        write("a/SKILL.md", &md("a"));
        write("a/notes.txt", "hi");
        write("a/metadata.json", "{}");
        write("group/b/SKILL.md", &md("b"));
        write("group/dup/SKILL.md", &md("a"));
        write(
            "hidden/SKILL.md",
            "---\nname: hidden\ndescription: x\nmetadata:\n  internal: true\n---\n",
        );
        write("broken/SKILL.md", "no frontmatter");

        let (found, unreadable) = local_skills(&root).expect("skills");
        let names: Vec<&str> = found.iter().map(|f| f.meta.name.as_str()).collect();
        assert_eq!(names, ["a", "b"]);
        assert_eq!(unreadable, 1);
        let files = read_local(&root, &found[0]).expect("files");
        assert_eq!(
            files.keys().map(String::as_str).collect::<Vec<_>>(),
            ["SKILL.md", "notes.txt"]
        );

        let empty = tmp.path().join("empty");
        std::fs::create_dir_all(&empty).expect("mkdir");
        assert!(local_skills(&empty).expect("skills").0.is_empty());
        assert!(matches!(
            local_skills(&tmp.path().join("missing")),
            Err(Error::Refused(_))
        ));
    }
}
