//! `package_check <home> <step>`: one step of a skill's life in `<home>`, for
//! checking a packaged build from the outside
//! (`packaging/windows/build-msix.ps1 -Install` runs it inside the Microsoft
//! Store package). It is not part of any package.
//!
//! Steps, each its own run: `probe`, `install`, `update`, `remove`, `undo`.
//! A step answers in `<home>/<step>.result`: `ok`, or `error: ...`. Whoever
//! started it may not get its exit code or output, and reading the answer
//! from outside already shows that its files land where others can see them.
//!
//! Skills go to `<home>/.agents/skills` and `<home>/.claude/skills`, backups
//! to `<home>/.skillsmate`, as in the Microsoft Store build. Nothing is read
//! from the real home folder or the network.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use skills_core::files::FileMap;
use skills_core::{manage, scan, Agent, Env, Scope};

const SKILL: &str = "package-check";
const SOURCE: &str = "example/package-check";
/// A new folder under `%LOCALAPPDATA%`: Windows keeps what a packaged app
/// creates there to that app, so it tells whether this runs in a package.
const PROBE: &str = "skillsmate-package-check";

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let (Some(home), Some(step)) = (args.next(), args.next()) else {
        eprintln!("Usage: package_check <home> probe|install|update|remove|undo");
        return ExitCode::from(2);
    };
    let home = PathBuf::from(home);
    let step = step.to_string_lossy().into_owned();
    let result = run(&home, &step);
    let answer = match &result {
        Ok(()) => "ok".to_owned(),
        Err(e) => format!("error: {e}"),
    };
    println!("{step}: {answer}");
    // In one move, so a reader never sees half an answer.
    let (part, file) = (
        home.join(format!("{step}.part")),
        home.join(format!("{step}.result")),
    );
    if let Err(e) = std::fs::write(&part, &answer).and_then(|()| std::fs::rename(&part, &file)) {
        eprintln!("{}: {e}", file.display());
        return ExitCode::FAILURE;
    }
    if result.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn run(home: &Path, step: &str) -> Result<(), String> {
    let env = Env::new(home.to_path_buf(), []).or_data_dir(home.join(".skillsmate"));
    let agents = [Agent::by_id("claude-code").ok_or("no claude-code agent")?];
    match step {
        "probe" => probe(),
        "install" => manage::install(&env, SOURCE, &files("version 1"), &agents)
            .map(drop)
            .map_err(|e| e.to_string()),
        "update" => manage::install(&env, SOURCE, &files("version 2"), &agents)
            .map(drop)
            .map_err(|e| e.to_string()),
        "remove" => {
            let report = scan::scan_scope(&env, &Scope::Global);
            let skill = report
                .skills
                .iter()
                .find(|s| s.meta.name == SKILL)
                .ok_or("the skill isn't installed")?;
            manage::remove(&env, skill)
                .map(drop)
                .map_err(|e| e.to_string())
        }
        // Nothing is kept in memory between steps: the backup is found on
        // disk, as after a restart of the app.
        "undo" => {
            let backup = manage::list_backups(&env)
                .into_iter()
                .find(|b| b.action == "remove" && b.skill == SKILL)
                .ok_or("no backup of the removed skill")?;
            manage::undo(&env, &backup.id)
                .map(drop)
                .map_err(|e| e.to_string())
        }
        other => Err(format!("unknown step '{other}'")),
    }
}

fn files(version: &str) -> FileMap {
    let mut files = FileMap::new();
    files.insert(
        "SKILL.md".into(),
        format!("---\nname: {SKILL}\ndescription: Checks that skills work from inside a package\n---\n\n{version}\n")
            .into_bytes(),
    );
    files.insert("notes/about.md".into(), format!("{version}\n").into_bytes());
    files
}

fn probe() -> Result<(), String> {
    let local = std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA isn't set")?;
    let dir = PathBuf::from(local).join(PROBE);
    let file = dir.join("probe.txt");
    std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::write(&file, "probe"))
        .and_then(|()| std::fs::read_to_string(&file))
        .map(drop)
        .map_err(|e| format!("{}: {e}", file.display()))
}
