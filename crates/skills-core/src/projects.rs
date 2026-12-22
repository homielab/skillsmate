//! Skills installed inside projects.
//!
//! SkillsMate has no project list of its own. It reads the projects the user
//! already opened in Claude Code (`.claude.json`, the keys of `projects`) and
//! Codex (`config.toml`, the `[projects."<path>"]` tables), then scans each
//! one like the CLI's project scope.
//!
//! Blocking; run it off the UI thread.

use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::agents::{claude_config_dir, codex_home};
use crate::env::{Env, Scope};
use crate::scan::{scan_scope, ScanReport};

/// Agent config files are a few MB at most; the cap bounds memory use.
const MAX_CONFIG_BYTES: u64 = 64 * 1024 * 1024;
/// Stop after this many projects, so a huge history can't stall a scan.
const MAX_PROJECTS: usize = 1_000;

/// A project that has skills, or skill folders that failed to load.
#[derive(Debug)]
pub struct ProjectSkills {
    pub dir: PathBuf,
    pub report: ScanReport,
}

/// Reads a text file, or `None` when it is missing, unreadable or too large.
pub(crate) fn read_capped(path: &Path) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let mut text = String::new();
    file.take(MAX_CONFIG_BYTES + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() as u64 <= MAX_CONFIG_BYTES).then_some(text)
}

/// Claude Code's `.claude.json`: in `$CLAUDE_CONFIG_DIR` when that is set,
/// otherwise next to `~/.claude`.
pub(crate) fn claude_json(env: &Env) -> PathBuf {
    match env.path_var("CLAUDE_CONFIG_DIR") {
        Some(dir) => dir.join(".claude.json"),
        None => env.home().join(".claude.json"),
    }
}

/// Project folders known to Claude Code and Codex that still exist, sorted.
/// The home folder is left out: its skills are the global ones.
pub fn known_projects(env: &Env) -> Vec<PathBuf> {
    let mut found: BTreeSet<PathBuf> = BTreeSet::new();

    if let Some(text) = read_capped(&claude_json(env)) {
        found.extend(claude_projects(&text));
    }
    if let Some(text) = read_capped(&codex_home(env).join("config.toml")) {
        found.extend(codex_projects(&text));
    }
    // A project-scope plugin install also names a project.
    if let Some(text) = read_capped(
        &claude_config_dir(env)
            .join("plugins")
            .join("installed_plugins.json"),
    ) {
        found.extend(crate::plugins::project_paths(&text));
    }

    found
        .into_iter()
        .filter(|p| p.is_absolute() && !env.home().starts_with(p) && p.is_dir())
        .take(MAX_PROJECTS)
        .collect()
}

/// Scans every known project and returns the ones with something to show.
pub fn scan_projects(env: &Env) -> Vec<ProjectSkills> {
    let known = known_projects(env);
    crate::par::map(&known, |dir| {
        let report = scan_scope(env, &Scope::Project(dir.clone()));
        let empty = report.skills.is_empty()
            && report.problems.is_empty()
            && report.broken_links.is_empty();
        (!empty).then(|| ProjectSkills {
            dir: dir.clone(),
            report,
        })
    })
    .into_iter()
    .flatten()
    .collect()
}

fn claude_projects(text: &str) -> Vec<PathBuf> {
    let Ok(json) = serde_json::from_str::<serde_json::Value>(text) else {
        return Vec::new();
    };
    json.get("projects")
        .and_then(|p| p.as_object())
        .map(|map| map.keys().map(PathBuf::from).collect())
        .unwrap_or_default()
}

/// The paths of `[projects."<path>"]` and `[projects.'<path>']` tables.
fn codex_projects(text: &str) -> Vec<PathBuf> {
    text.lines()
        .filter_map(|line| {
            let key = line
                .trim()
                .strip_prefix("[projects.")?
                .strip_suffix(']')?
                .trim();
            if let Some(literal) = key.strip_prefix('\'').and_then(|k| k.strip_suffix('\'')) {
                return Some(PathBuf::from(literal));
            }
            let basic = key.strip_prefix('"')?.strip_suffix('"')?;
            Some(PathBuf::from(unescape(basic)))
        })
        .collect()
}

/// Undoes the escapes a path can have in a TOML basic string.
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some(n @ ('\\' | '"')) => out.push(n),
            Some(n) => {
                out.push('\\');
                out.push(n);
            }
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_skill(dir: &Path, name: &str) {
        std::fs::create_dir_all(dir).expect("mkdir");
        std::fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: Does {name} things when asked.\n---\nBody\n"),
        )
        .expect("write");
    }

    #[test]
    fn codex_tables_are_parsed() {
        let text = "model = \"x\"\n[projects.\"/work/app\"]\ntrust_level = \"trusted\"\n\n[projects.'C:\\work\\b']\n[projects.\"C:\\\\work\\\\c\"]\n[other.\"/no\"]\n";
        assert_eq!(
            codex_projects(text),
            vec![
                PathBuf::from("/work/app"),
                PathBuf::from("C:\\work\\b"),
                PathBuf::from("C:\\work\\c"),
            ]
        );
    }

    #[test]
    fn finds_projects_from_both_agents_and_scans_them() {
        let home = tempfile::tempdir().expect("tempdir");
        let work = tempfile::tempdir().expect("tempdir");
        let with_skill = work.path().join("app");
        let empty = work.path().join("empty");
        let codex_only = work.path().join("api");
        for d in [&with_skill, &empty, &codex_only] {
            std::fs::create_dir_all(d).expect("mkdir");
        }
        write_skill(
            &with_skill.join(".claude").join("skills").join("lint"),
            "lint",
        );
        write_skill(
            &codex_only.join(".agents").join("skills").join("ship"),
            "ship",
        );

        let projects = serde_json::json!({
            "projects": {
                with_skill.to_string_lossy(): {},
                empty.to_string_lossy(): {},
                home.path().to_string_lossy(): {},
                work.path().join("gone").to_string_lossy(): {},
            }
        });
        std::fs::write(home.path().join(".claude.json"), projects.to_string()).expect("write");
        std::fs::create_dir_all(home.path().join(".codex")).expect("mkdir");
        std::fs::write(
            home.path().join(".codex").join("config.toml"),
            format!("[projects.'{}']\n", codex_only.display()),
        )
        .expect("write");

        let env = Env::new(home.path().to_path_buf(), []);
        let mut known = known_projects(&env);
        known.sort();
        let mut expected = vec![with_skill.clone(), empty, codex_only.clone()];
        expected.sort();
        assert_eq!(known, expected);

        let scanned = scan_projects(&env);
        let names: Vec<(PathBuf, String)> = scanned
            .iter()
            .flat_map(|p| {
                p.report
                    .skills
                    .iter()
                    .map(|s| (p.dir.clone(), s.meta.name.clone()))
            })
            .collect();
        let mut expected = vec![
            (with_skill, "lint".to_owned()),
            (codex_only, "ship".to_owned()),
        ];
        expected.sort();
        assert_eq!(names, expected);
    }

    #[test]
    fn unreadable_config_means_no_projects() {
        let home = tempfile::tempdir().expect("tempdir");
        std::fs::write(home.path().join(".claude.json"), "{not json").expect("write");
        assert!(known_projects(&Env::new(home.path().to_path_buf(), [])).is_empty());
    }
}
