//! Skill folder contents: reading them from disk, validating downloaded
//! snapshots, hashing, and diffing two versions.
//!
//! The exclusions match the CLI's `copyDirectory` / snapshot rules: `.git`,
//! `__pycache__` and `__pypackages__` folders and `metadata.json` files are not
//! part of a skill.

use std::collections::BTreeMap;
use std::path::{Component, Path};

use sha2::{Digest, Sha256};

use crate::error::{Error, Result};

const EXCLUDED_DIRS: [&str; 3] = [".git", "__pycache__", "__pypackages__"];
const EXCLUDED_FILES: [&str; 1] = ["metadata.json"];

/// Limits for one skill. Real skills are a handful of small files.
pub const MAX_FILES: usize = 500;
pub const MAX_TOTAL_BYTES: u64 = 10 * 1024 * 1024;
const MAX_DEPTH: usize = 12;

/// A skill's files: relative `/`-separated path → contents, sorted by path.
pub type FileMap = BTreeMap<String, Vec<u8>>;

/// Reads every file in a skill folder (no symlinks followed).
pub fn read_skill_files(dir: &Path) -> Result<FileMap> {
    let mut out = FileMap::new();
    let mut total = 0u64;
    walk(dir, dir, 0, None, &mut out, &mut total)?;
    Ok(out)
}

/// The files [`read_skill_files`] leaves out: they aren't part of the skill,
/// but they sit in its folder where an agent can read or run them, so the
/// security check reads them too. Same limits, counted on their own.
pub fn read_excluded_files(dir: &Path) -> Result<FileMap> {
    let mut out = FileMap::new();
    let mut total = 0u64;
    walk(dir, dir, 0, Some(false), &mut out, &mut total)?;
    Ok(out)
}

/// `excluded` is `None` to read the skill's files, or `Some(inside)` to read
/// only the left-out ones, `inside` telling whether `dir` is under a left-out
/// folder.
fn walk(
    root: &Path,
    dir: &Path,
    depth: usize,
    excluded: Option<bool>,
    out: &mut FileMap,
    total: &mut u64,
) -> Result<()> {
    let entries = std::fs::read_dir(dir).map_err(|e| Error::io(dir, e))?;
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(meta) = path.symlink_metadata() else {
            continue;
        };
        if meta.is_dir() {
            let left_out = EXCLUDED_DIRS.contains(&name.as_str());
            if left_out && excluded.is_none() {
                continue;
            }
            // Not skipped: what sits deeper would go unread and unchecked.
            if depth >= MAX_DEPTH {
                return Err(Error::Parse(format!(
                    "skill folder {} is nested deeper than the limit",
                    root.display()
                )));
            }
            let excluded = excluded.map(|inside| inside || left_out);
            walk(root, &path, depth + 1, excluded, out, total)?;
        } else if meta.is_file()
            && match excluded {
                None => !EXCLUDED_FILES.contains(&name.as_str()),
                Some(inside) => inside || EXCLUDED_FILES.contains(&name.as_str()),
            }
        {
            *total += meta.len();
            if out.len() >= MAX_FILES || *total > MAX_TOTAL_BYTES {
                return Err(Error::Parse(format!(
                    "skill folder {} is larger than the limit",
                    root.display()
                )));
            }
            let rel = path
                .strip_prefix(root)
                .map_err(|_| Error::Parse("path outside skill folder".into()))?;
            let key = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            let bytes = std::fs::read(&path).map_err(|e| Error::io(&path, e))?;
            out.insert(key, bytes);
        }
    }
    Ok(())
}

/// Checks a relative path from a downloaded snapshot before it touches disk:
/// no absolute paths, no `..`, no empty or hidden-traversal components, no
/// backslashes or NULs, and not an excluded file.
pub fn validate_snapshot_path(path: &str) -> Result<()> {
    let bad = |why: &str| Err(Error::Parse(format!("unsafe file path {path:?}: {why}")));
    if path.is_empty() || path.len() > 512 {
        return bad("empty or too long");
    }
    if path.contains('\\') || path.contains('\0') || path.contains(':') {
        return bad("invalid character");
    }
    if path.starts_with('/') {
        return bad("absolute");
    }
    for seg in path.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return bad("empty, '.' or '..' segment");
        }
    }
    if Path::new(path)
        .components()
        .any(|c| !matches!(c, Component::Normal(_)))
    {
        return bad("not a plain relative path");
    }
    Ok(())
}

/// Whether a snapshot path should be written (mirrors the CLI's exclusions).
pub fn is_installable(path: &str) -> bool {
    let mut parts: Vec<&str> = path.split('/').collect();
    let Some(file) = parts.pop() else {
        return false;
    };
    !EXCLUDED_FILES.contains(&file) && parts.iter().all(|p| !EXCLUDED_DIRS.contains(p))
}

/// SHA-256 over sorted `(path, contents)` pairs. Used for SkillsMate's own
/// baselines; it is not the CLI's `skillFolderHash` (a GitHub tree SHA).
pub fn content_hash(files: &FileMap) -> String {
    let mut h = Sha256::new();
    for (path, bytes) in files {
        h.update((path.len() as u64).to_le_bytes());
        h.update(path.as_bytes());
        h.update((bytes.len() as u64).to_le_bytes());
        h.update(bytes);
    }
    h.finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
}

/// The CLI's `computedHash` for `skills-lock.json` version 2: SHA-256 over the
/// installable files sorted by UTF-8 path, each framed as
/// `path NUL length NUL contents`, with CRLF turned into LF in text files
/// (files without a NUL byte).
pub fn lock_hash(files: &FileMap) -> String {
    let mut h = Sha256::new();
    for (path, bytes) in files.iter().filter(|(p, _)| is_installable(p)) {
        let contents = lf_line_endings(bytes);
        h.update(path.as_bytes());
        h.update(b"\0");
        h.update(contents.len().to_string().as_bytes());
        h.update(b"\0");
        h.update(&contents);
    }
    hex(&h.finalize())
}

fn lf_line_endings(bytes: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    if bytes.contains(&0) || !bytes.windows(2).any(|w| w == b"\r\n") {
        return std::borrow::Cow::Borrowed(bytes);
    }
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    std::borrow::Cow::Owned(out)
}

/// The hash `skills-lock.json` version 1 used, so a version 1 entry can be
/// checked against the files on disk before it is upgraded: every regular
/// file except under `.git` and `node_modules`, sorted like JavaScript's
/// `localeCompare`, as unframed path + contents. `None` when the folder can't
/// be read or is over the size limits.
pub fn legacy_lock_hash(dir: &Path) -> Option<String> {
    fn collect(root: &Path, dir: &Path, depth: usize, out: &mut Vec<(String, Vec<u8>)>) -> bool {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return false;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                return false;
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            if kind.is_dir() {
                if name == ".git" || name == "node_modules" {
                    continue;
                }
                if depth >= MAX_DEPTH || !collect(root, &path, depth + 1, out) {
                    return false;
                }
            } else if kind.is_file() {
                let Ok(bytes) = std::fs::read(&path) else {
                    return false;
                };
                let Ok(rel) = path.strip_prefix(root) else {
                    return false;
                };
                let key = rel
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/");
                out.push((key, bytes));
                let total: usize = out.iter().map(|(_, b)| b.len()).sum();
                if out.len() > MAX_FILES || total as u64 > MAX_TOTAL_BYTES {
                    return false;
                }
            }
        }
        true
    }
    let mut files = Vec::new();
    if !collect(dir, dir, 0, &mut files) {
        return None;
    }
    files.sort_by(|a, b| locale_order(&a.0, &b.0));
    let mut h = Sha256::new();
    for (path, bytes) in &files {
        h.update(path.as_bytes());
        h.update(bytes);
    }
    Some(hex(&h.finalize()))
}

/// An approximation of `localeCompare` in Node's default ICU collation:
/// punctuation first, then digits, then letters ignoring case, lower case
/// before upper case on a tie.
fn locale_order(a: &str, b: &str) -> std::cmp::Ordering {
    const PUNCT: &str = "_-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$";
    fn key(c: char) -> (u32, u32) {
        if let Some(i) = PUNCT.find(c) {
            (0, i as u32)
        } else if c.is_ascii_digit() {
            (1, c as u32)
        } else {
            (2, c.to_lowercase().next().unwrap_or(c) as u32)
        }
    }
    let primary = a.chars().map(key).cmp(b.chars().map(key));
    primary.then_with(|| {
        // Lower case sorts first on a tie: compare inverted case.
        let flip = |c: char| {
            if c.is_uppercase() {
                1
            } else {
                0
            }
        };
        a.chars().map(flip).cmp(b.chars().map(flip))
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Files that look like code an agent can run.
pub fn script_files(files: &FileMap) -> Vec<String> {
    const EXT: [&str; 10] = [
        ".sh", ".bash", ".zsh", ".py", ".js", ".mjs", ".ts", ".rb", ".ps1", ".bat",
    ];
    files
        .keys()
        .filter(|p| p.starts_with("scripts/") || EXT.iter().any(|e| p.ends_with(e)))
        .cloned()
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffLineKind {
    /// A file header such as `SKILL.md (modified)`.
    File,
    Added,
    Removed,
    Context,
    /// "… 12 unchanged lines" and similar notes.
    Note,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: DiffLineKind,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FileDiff {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub modified: Vec<String>,
    /// Lines added / removed across text files.
    pub lines_added: usize,
    pub lines_removed: usize,
    /// A readable diff, capped at `max_lines`.
    pub lines: Vec<DiffLine>,
}

impl FileDiff {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.modified.is_empty()
    }

    /// "2 files changed, +14 −3".
    pub fn summary(&self) -> String {
        let files = self.added.len() + self.removed.len() + self.modified.len();
        let noun = if files == 1 { "file" } else { "files" };
        format!(
            "{files} {noun} changed, +{} −{}",
            self.lines_added, self.lines_removed
        )
    }
}

/// Compares `old` (installed) with `new` (published).
pub fn diff(old: &FileMap, new: &FileMap, max_lines: usize) -> FileDiff {
    let mut d = FileDiff::default();
    let push = |d: &mut FileDiff, kind: DiffLineKind, text: String| {
        if d.lines.len() < max_lines {
            d.lines.push(DiffLine { kind, text });
        }
    };
    for path in old
        .keys()
        .chain(new.keys().filter(|k| !old.contains_key(*k)))
    {
        let (a, b) = (old.get(path), new.get(path));
        if a == b {
            continue;
        }
        let a_text = a.map(|x| String::from_utf8_lossy(x).into_owned());
        let b_text = b.map(|x| String::from_utf8_lossy(x).into_owned());
        let status = match (a, b) {
            (None, Some(_)) => {
                d.added.push(path.clone());
                "added"
            }
            (Some(_), None) => {
                d.removed.push(path.clone());
                "removed"
            }
            _ => {
                d.modified.push(path.clone());
                "modified"
            }
        };
        push(&mut d, DiffLineKind::File, format!("{path} ({status})"));
        let is_text = |x: Option<&Vec<u8>>| x.is_none_or(|v| std::str::from_utf8(v).is_ok());
        if !is_text(a) || !is_text(b) {
            push(&mut d, DiffLineKind::Note, "binary file".into());
            continue;
        }
        let (a_text, b_text) = (a_text.unwrap_or_default(), b_text.unwrap_or_default());
        let text_diff = similar::TextDiff::from_lines(&a_text, &b_text);
        for group in text_diff.grouped_ops(2) {
            for op in group {
                for change in text_diff.iter_changes(&op) {
                    let line = change.value().trim_end_matches(['\n', '\r']).to_owned();
                    let kind = match change.tag() {
                        similar::ChangeTag::Insert => {
                            d.lines_added += 1;
                            DiffLineKind::Added
                        }
                        similar::ChangeTag::Delete => {
                            d.lines_removed += 1;
                            DiffLineKind::Removed
                        }
                        similar::ChangeTag::Equal => DiffLineKind::Context,
                    };
                    push(&mut d, kind, line);
                }
            }
            push(&mut d, DiffLineKind::Note, "…".into());
        }
    }
    if d.lines.len() >= max_lines {
        d.lines.push(DiffLine {
            kind: DiffLineKind::Note,
            text: "Diff truncated.".into(),
        });
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(items: &[(&str, &str)]) -> FileMap {
        items
            .iter()
            .map(|(p, c)| ((*p).to_owned(), c.as_bytes().to_vec()))
            .collect()
    }

    #[test]
    fn reads_folder_with_exclusions() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("SKILL.md"), "x").expect("write");
        std::fs::write(dir.path().join("metadata.json"), "{}").expect("write");
        std::fs::create_dir_all(dir.path().join("scripts")).expect("mkdir");
        std::fs::write(dir.path().join("scripts/run.sh"), "echo").expect("write");
        std::fs::create_dir_all(dir.path().join(".git")).expect("mkdir");
        std::fs::write(dir.path().join(".git/HEAD"), "ref").expect("write");
        let files = read_skill_files(dir.path()).expect("read");
        assert_eq!(
            files.keys().collect::<Vec<_>>(),
            vec!["SKILL.md", "scripts/run.sh"]
        );
        assert_eq!(script_files(&files), vec!["scripts/run.sh"]);
        std::fs::create_dir_all(dir.path().join("scripts/__pycache__/x")).expect("mkdir");
        std::fs::write(dir.path().join("scripts/__pycache__/x/run.sh"), "echo").expect("write");
        let rest = read_excluded_files(dir.path()).expect("read");
        assert_eq!(
            rest.keys().collect::<Vec<_>>(),
            vec![".git/HEAD", "metadata.json", "scripts/__pycache__/x/run.sh"]
        );
    }

    #[test]
    fn a_folder_nested_past_the_limit_is_an_error_not_a_gap() {
        let dir = tempfile::tempdir().expect("tempdir");
        let at_limit = dir.path().join(["d"; MAX_DEPTH].join("/"));
        std::fs::create_dir_all(&at_limit).expect("mkdir");
        std::fs::write(at_limit.join("run.sh"), "echo").expect("write");
        assert_eq!(read_skill_files(dir.path()).expect("read").len(), 1);
        std::fs::create_dir_all(at_limit.join("d")).expect("mkdir");
        assert!(read_skill_files(dir.path()).is_err());
    }

    #[test]
    fn snapshot_paths_are_validated() {
        for ok in ["SKILL.md", "references/a.md", "scripts/x.py"] {
            assert!(validate_snapshot_path(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "/etc/passwd",
            "../x",
            "a/../../x",
            "a//b",
            "a\\b",
            "C:x",
            "./a",
        ] {
            assert!(validate_snapshot_path(bad).is_err(), "{bad}");
        }
        assert!(!is_installable("metadata.json"));
        assert!(!is_installable("__pycache__/x.pyc"));
        assert!(is_installable("references/metadata.md"));
    }

    #[test]
    fn hash_is_order_independent_and_content_sensitive() {
        let a = map(&[("a", "1"), ("b", "2")]);
        let b = map(&[("b", "2"), ("a", "1")]);
        assert_eq!(content_hash(&a), content_hash(&b));
        assert_ne!(
            content_hash(&a),
            content_hash(&map(&[("a", "1"), ("b", "3")]))
        );
        // Path/content boundaries are length-prefixed.
        assert_ne!(
            content_hash(&map(&[("ab", "c")])),
            content_hash(&map(&[("a", "bc")]))
        );
    }

    #[test]
    fn diff_reports_files_and_lines() {
        let old = map(&[("SKILL.md", "a\nb\nc\n"), ("old.md", "x")]);
        let new = map(&[("SKILL.md", "a\nB\nc\nd\n"), ("new.md", "y")]);
        let d = diff(&old, &new, 100);
        assert_eq!(d.modified, vec!["SKILL.md"]);
        assert_eq!(d.removed, vec!["old.md"]);
        assert_eq!(d.added, vec!["new.md"]);
        assert_eq!((d.lines_added, d.lines_removed), (3, 2));
        assert!(d
            .lines
            .iter()
            .any(|l| l.kind == DiffLineKind::Added && l.text == "B"));
        assert_eq!(d.summary(), "3 files changed, +3 −2");
        assert!(diff(&old, &old, 100).is_empty());
    }

    #[test]
    fn lock_hash_matches_the_cli() {
        // Expected values come from the CLI's hashSkillFiles().
        let mut f = FileMap::new();
        f.insert("b.txt".into(), b"a\r\nb\r\n".to_vec());
        f.insert("A.bin".into(), vec![1, 0, 13, 10]);
        f.insert("\u{e9}.md".into(), b"x".to_vec());
        assert_eq!(
            lock_hash(&f),
            "d116a782072ca1c08c226a8f1ab4d9625c18f4874937262c80376fc2d8efb8cf"
        );
        // Excluded files don't count.
        f.insert("metadata.json".into(), b"{}".to_vec());
        f.insert("__pycache__/x.pyc".into(), b"0".to_vec());
        assert_eq!(
            lock_hash(&f),
            "d116a782072ca1c08c226a8f1ab4d9625c18f4874937262c80376fc2d8efb8cf"
        );
    }

    #[test]
    fn legacy_lock_hash_matches_the_cli() {
        let dir = tempfile::tempdir().expect("tempdir");
        let d = dir.path();
        for (rel, text) in [
            ("SKILL.md", "s"),
            ("references/forms.md", "f"),
            ("metadata.json", "m"),
            ("scripts/run_all.sh", "r"),
            ("scripts/run-all.sh", "q"),
            (".git/HEAD", "ignored"),
        ] {
            let path = d.join(rel);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
            std::fs::write(path, text).expect("write");
        }
        // From the CLI's computeLegacySkillFolderHash() over these files.
        assert_eq!(
            legacy_lock_hash(d).as_deref(),
            Some("9bdf1af3402b2bea30b00fe34f52e93d54c18cfb177a778113465b5083fd0ab5")
        );
    }
}
