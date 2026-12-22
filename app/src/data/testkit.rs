//! Fixtures for the data tests: a temp home with skills, a project and a
//! plugin, and the state the window would hold after its first scan.

use std::path::{Path, PathBuf};

use skills_core::files::FileMap;
use skills_core::{manage, Agent, Env};
use tempfile::TempDir;

use crate::data::library;
use crate::data::state::AppState;

/// Where the fixture's managed skills come from.
pub const SOURCE: &str = "acme/skills";
/// The fixture's skills from [`SOURCE`], and its local one.
pub const MANAGED: [&str; 2] = ["docx", "pdf"];
pub const LOCAL: &str = "notes";
/// A link in Claude Code's folder that points nowhere (Unix only).
#[cfg(unix)]
pub const BROKEN: &str = "ghost";
pub const PROJECT_SKILL: &str = "deploy";
pub const PLUGIN_SKILL: &str = "draw";

pub fn skill_md(name: &str, description: &str) -> String {
    format!("---\nname: {name}\ndescription: {description}\n---\nBody of {name}\n")
}

/// A description no other skill resembles.
pub fn describe(name: &str) -> String {
    format!("Handles {name} files only. Use when the user mentions {name}.")
}

pub fn write_skill(dir: &Path, name: &str, description: &str) {
    std::fs::create_dir_all(dir).expect("skill dir");
    std::fs::write(dir.join("SKILL.md"), skill_md(name, description)).expect("SKILL.md");
}

pub fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
    std::fs::write(path, text).expect("write");
}

/// A JSON string for a path.
fn json(path: &Path) -> String {
    format!("{:?}", path.to_string_lossy())
}

/// A home where only Claude Code's folder exists.
pub fn empty_home() -> TempDir {
    let home = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(home.path().join(".claude")).expect("claude");
    home
}

pub fn env(home: &TempDir) -> Env {
    Env::new(home.path().into(), [])
}

pub fn claude() -> Agent {
    Agent::by_id("claude-code").expect("claude exists")
}

/// Claude Code's global skills folder.
pub fn claude_skills(home: &TempDir) -> PathBuf {
    home.path().join(".claude/skills")
}

/// The project the fixture's Claude Code knows.
pub fn project(home: &TempDir) -> PathBuf {
    home.path().join("work/app")
}

/// A home with two skills installed from [`SOURCE`] for Claude Code, a local
/// skill, a broken link, a known project with one skill and an enabled
/// plugin with one skill.
pub fn home() -> TempDir {
    let home = empty_home();
    let env = env(&home);
    for name in MANAGED {
        let mut files = FileMap::new();
        files.insert(
            "SKILL.md".into(),
            skill_md(name, &describe(name)).into_bytes(),
        );
        manage::install(&env, SOURCE, &files, &[claude()]).expect("install");
    }
    let skills = claude_skills(&home);
    write_skill(&skills.join(LOCAL), LOCAL, &describe(LOCAL));
    #[cfg(unix)]
    std::os::unix::fs::symlink(home.path().join("nowhere"), skills.join(BROKEN)).expect("link");

    let project = project(&home);
    write_skill(
        &project.join(".claude/skills").join(PROJECT_SKILL),
        PROJECT_SKILL,
        &describe(PROJECT_SKILL),
    );
    write(
        &home.path().join(".claude.json"),
        &format!(r#"{{"projects": {{{}: {{}}}}}}"#, json(&project)),
    );

    let plugin = home.path().join(".claude/plugins/cache/art");
    write_skill(
        &plugin.join("skills").join(PLUGIN_SKILL),
        PLUGIN_SKILL,
        &describe(PLUGIN_SKILL),
    );
    write(
        &plugin.join(".claude-plugin/plugin.json"),
        r#"{"name": "art"}"#,
    );
    write(
        &home.path().join(".claude/plugins/installed_plugins.json"),
        &format!(
            r#"{{"version": 2, "plugins": {{"art@market": [{{"scope": "user", "installPath": {}, "version": "1.0.0"}}]}}}}"#,
            json(&plugin)
        ),
    );
    write(
        &home.path().join(".claude/settings.json"),
        r#"{"enabledPlugins": {"art@market": true}}"#,
    );
    home
}

/// A home whose global Claude Code skills don't fit the listing budget.
pub fn crowded_home() -> TempDir {
    let home = empty_home();
    let skills = claude_skills(&home);
    let budget = skills_core::listing::ListingSettings::read(&env(&home), None)
        .budget_chars(skills_core::listing::DEFAULT_WINDOW_TOKENS);
    let each = skills_core::listing::DEFAULT_MAX_DESC_CHARS / 2;
    for i in 0..=(budget / each) {
        let name = format!("skill-{i:02}");
        // Each its own word, so no two overlap.
        let word = format!("w{i} ");
        let description = word.repeat(each / word.len() + 1);
        write_skill(&skills.join(&name), &name, description.trim());
    }
    home
}

/// Runs a future to its end, like the app's runtime does.
pub fn run<T>(work: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Runtime::new()
        .expect("runtime")
        .block_on(work)
}

/// The app state after the first scan of `home`.
pub fn scanned(home: &TempDir) -> AppState {
    let state = AppState::new(Some(env(home)));
    run(library::refresh(&state)).expect("scan");
    state
}
