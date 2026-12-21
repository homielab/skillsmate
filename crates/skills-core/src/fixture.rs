//! A large fake home for timing scans: global skills linked into several
//! agents, projects with their own skills, Claude Code plugins and
//! transcripts. Only built with the `fixture` feature (tests and benches).

use std::fs;
use std::io;
use std::path::Path;

use serde_json::{json, Map, Value};

/// How much to generate.
#[derive(Debug, Clone, Copy)]
pub struct Size {
    pub skills: usize,
    pub projects: usize,
    pub skills_per_project: usize,
    pub plugins: usize,
    pub skills_per_plugin: usize,
    pub transcripts: usize,
    pub lines_per_transcript: usize,
}

impl Size {
    /// A power user: 500 global skills, 30 projects, plugins, transcripts.
    pub const LARGE: Size = Size {
        skills: 500,
        projects: 30,
        skills_per_project: 8,
        plugins: 6,
        skills_per_plugin: 5,
        transcripts: 60,
        lines_per_transcript: 200,
    };
}

const WORDS: [&str; 48] = [
    "react",
    "postgres",
    "docker",
    "kubernetes",
    "terraform",
    "invoices",
    "pdf",
    "slides",
    "charts",
    "testing",
    "playwright",
    "migrations",
    "billing",
    "stripe",
    "email",
    "seo",
    "images",
    "video",
    "audio",
    "translation",
    "security",
    "audit",
    "logging",
    "metrics",
    "graphql",
    "rest",
    "swift",
    "kotlin",
    "android",
    "ios",
    "rust",
    "python",
    "pandas",
    "excel",
    "figma",
    "design",
    "accessibility",
    "release",
    "changelog",
    "git",
    "review",
    "refactor",
    "performance",
    "caching",
    "search",
    "auth",
    "payments",
    "onboarding",
];

/// A description with its own mix of topics, so skills overlap only now and
/// then, as in a real library.
fn description(i: usize) -> String {
    let pick = |k: usize| WORDS[(i * 7 + k * 13 + i / 7 * k) % WORDS.len()];
    format!(
        "Use when working on {} and {}, covering {}, {} and {} for {} projects.",
        pick(1),
        pick(2),
        pick(3),
        pick(4),
        pick(5),
        pick(6)
    )
}

fn skill_md(name: &str, i: usize) -> String {
    let mut body = format!(
        "---\nname: {name}\ndescription: {}\n---\n# {name}\n\n",
        description(i)
    );
    for n in 0..40 {
        body.push_str(&format!(
            "{n}. Read the input, check step {n} of the {name} workflow and write the result. Run `scripts/run.sh --step {n}` when needed.\n"
        ));
    }
    body
}

fn write_skill(dir: &Path, name: &str, i: usize) -> io::Result<()> {
    fs::create_dir_all(dir.join("scripts"))?;
    fs::create_dir_all(dir.join("references"))?;
    fs::write(dir.join("SKILL.md"), skill_md(name, i))?;
    fs::write(
        dir.join("scripts").join("run.sh"),
        format!("#!/bin/sh\necho step \"$2\" of {name}\n"),
    )?;
    fs::write(
        dir.join("references").join("guide.md"),
        format!(
            "# {name} guide\n\n{}",
            "Background for the workflow.\n".repeat(60)
        ),
    )
}

fn link(target: &Path, link: &Path) -> io::Result<()> {
    fs::create_dir_all(link.parent().unwrap_or(link))?;
    #[cfg(unix)]
    return std::os::unix::fs::symlink(target, link);
    #[cfg(windows)]
    return std::os::windows::fs::symlink_dir(target, link);
}

fn write_json(path: &Path, value: &Value) -> io::Result<()> {
    fs::create_dir_all(path.parent().unwrap_or(path))?;
    fs::write(path, serde_json::to_vec_pretty(value)?)
}

/// Fills `home` (normally an empty temp dir) with `size` worth of skills.
pub fn build(home: &Path, size: Size) -> io::Result<()> {
    // Detected agents: Claude Code (symlinks), Codex and Cursor (universal).
    for dir in [".claude", ".codex", ".cursor"] {
        fs::create_dir_all(home.join(dir))?;
    }

    // Global skills, 4 in 5 from skills.sh, all linked into Claude Code.
    let mut lock = Map::new();
    for i in 0..size.skills {
        let name = format!("skill-{i:03}");
        let dir = home.join(".agents").join("skills").join(&name);
        write_skill(&dir, &name, i)?;
        link(&dir, &home.join(".claude").join("skills").join(&name))?;
        if i % 5 != 0 {
            let source = format!("owner{}/repo{}", i % 25, i % 7);
            lock.insert(
                name.clone(),
                json!({
                    "source": source,
                    "sourceType": "github",
                    "sourceUrl": format!("https://github.com/{source}.git"),
                    "skillPath": format!("skills/{name}/SKILL.md"),
                    "skillFolderHash": format!("{i:040x}"),
                    "installedAt": "2026-10-01T10:00:00.000Z",
                    "updatedAt": format!("2026-11-{:02}T10:00:00.000Z", 1 + i % 28),
                }),
            );
        }
    }
    write_json(
        &home.join(".agents").join(".skill-lock.json"),
        &json!({"version": 3, "skills": lock, "dismissed": {}}),
    )?;

    // Projects known to Claude Code, each with its own skills.
    let mut projects = Map::new();
    for p in 0..size.projects {
        let root = home.join("code").join(format!("project-{p:02}"));
        for s in 0..size.skills_per_project {
            let name = format!("p{p:02}-skill-{s}");
            let dir = root.join(".agents").join("skills").join(&name);
            write_skill(&dir, &name, p * 100 + s)?;
            link(&dir, &root.join(".claude").join("skills").join(&name))?;
        }
        projects.insert(root.to_string_lossy().into_owned(), json!({}));
    }
    write_json(&home.join(".claude.json"), &json!({ "projects": projects }))?;

    // User-scope plugins, all enabled.
    let claude = home.join(".claude");
    let mut installed = Map::new();
    let mut enabled = Map::new();
    for g in 0..size.plugins {
        let id = format!("plugin-{g}@market");
        let root = claude
            .join("plugins")
            .join("cache")
            .join(format!("plugin-{g}"));
        for s in 0..size.skills_per_plugin {
            let name = format!("plugin{g}-skill-{s}");
            write_skill(
                &root.join("skills").join(&name),
                &name,
                10_000 + g * 100 + s,
            )?;
        }
        installed.insert(
            id.clone(),
            json!([{"scope": "user", "installPath": root, "version": "1.0.0"}]),
        );
        enabled.insert(id, Value::Bool(true));
    }
    write_json(
        &claude.join("plugins").join("installed_plugins.json"),
        &json!({"version": 2, "plugins": installed}),
    )?;
    write_json(
        &claude.join("settings.json"),
        &json!({ "enabledPlugins": enabled }),
    )?;

    // Transcripts: mostly chat, with a skill use every tenth line.
    let sessions = claude.join("projects").join("-home-code-project-00");
    fs::create_dir_all(&sessions)?;
    for t in 0..size.transcripts {
        let mut text = String::new();
        for l in 0..size.lines_per_transcript {
            let line = if l % 10 == 0 {
                json!({
                    "type": "assistant",
                    "timestamp": "2026-11-20T10:00:00.000Z",
                    "message": {"content": [
                        {"type": "tool_use", "name": "Skill", "input": {"skill": format!("skill-{:03}", (t + l) % size.skills.max(1))}}
                    ]}
                })
            } else {
                json!({
                    "type": "user",
                    "timestamp": "2026-11-20T10:00:00.000Z",
                    "message": {"content": "Please look at the build output and tell me what failed and why, then suggest a fix."}
                })
            };
            text.push_str(&line.to_string());
            text.push('\n');
        }
        fs::write(sessions.join(format!("session-{t:03}.jsonl")), text)?;
    }
    Ok(())
}
