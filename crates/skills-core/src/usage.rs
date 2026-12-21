//! Which skills Claude Code and Codex actually used.
//!
//! Claude Code keeps a transcript of every session in
//! `<claude dir>/projects/**/*.jsonl`. A skill shows up there when the model
//! calls the `Skill` tool, or when the user runs it as a slash command.
//!
//! Codex keeps one in `<codex home>/sessions/YYYY/MM/DD/rollout-*.jsonl`. A
//! skill shows up there when the user picks it (`$name`: Codex adds a user
//! message starting `<skill>\n<name>name</name>`), when the model calls the
//! `skills.read` tool, or when it reads `…/skills/<name>/SKILL.md` with a
//! shell command (how Codex itself spots an implicit use). The catalog of
//! available skills sent with every session is not a use and isn't counted.
//!
//! SkillsMate keeps the totals in its own data folder, because both agents
//! delete or archive old transcripts.
//!
//! Transcripts only grow, so each one is read from where the last scan
//! stopped. The first scan reads everything and can take a while. Nothing
//! but the counts is kept: no prompts, no replies. Blocking.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use crate::agents::{claude_config_dir, codex_home};
use crate::env::Env;
use crate::error::Result;
use crate::lock::write_atomic;
use crate::stats::iso_from_unix;

const STORE_FILE: &str = "usage.json";
const STORE_VERSION: u32 = 1;
const MAX_DEPTH: usize = 6;
const MAX_FILES: usize = 200_000;
const TOOL_MARKER: &str = "\"name\":\"Skill\"";
const COMMAND_OPEN: &str = "<command-name>/";
const COMMAND_CLOSE: &str = "</command-name>";
const CODEX_SKILL_OPEN: &str = "<skill>";
const CODEX_NAME_OPEN: &str = "<name>";
const CODEX_NAME_CLOSE: &str = "</name>";
const SKILL_FILE: &str = "SKILL.md";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillUse {
    pub count: u64,
    /// ISO-8601 time of the latest use.
    pub last: Option<String>,
}

/// Use counts per skill name: Claude Code's as it names them (`skill`, or
/// `plugin:skill` for plugin skills), Codex's by skill name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    version: u32,
    /// ISO-8601 time the oldest transcript seen was last written: roughly
    /// when the history starts. `None` until the first scan.
    pub since: Option<String>,
    pub skills: BTreeMap<String, SkillUse>,
    /// Like `since`, for Codex's sessions; `None` while there are none.
    #[serde(default)]
    pub codex_since: Option<String>,
    #[serde(default)]
    pub codex: BTreeMap<String, SkillUse>,
    /// Bytes already read of each transcript.
    files: BTreeMap<String, u64>,
}

/// Whose transcript a line comes from.
#[derive(Clone, Copy)]
enum Source {
    Claude,
    Codex,
}

impl Usage {
    /// The saved counts, or empty ones when nothing was saved or it can't be
    /// read.
    pub fn load(env: &Env) -> Self {
        std::fs::read_to_string(env.data_dir().join(STORE_FILE))
            .ok()
            .and_then(|text| serde_json::from_str::<Usage>(&text).ok())
            .filter(|u| u.version == STORE_VERSION)
            .unwrap_or_default()
    }

    pub fn save(&self, env: &Env) -> Result<()> {
        let mut copy = self.clone();
        copy.version = STORE_VERSION;
        let json = serde_json::to_string(&copy).unwrap_or_default();
        write_atomic(&env.data_dir().join(STORE_FILE), json.as_bytes())
    }

    /// Whether a scan has run, so "never used" means something.
    pub fn has_history(&self) -> bool {
        self.since.is_some()
    }

    /// How often Claude Code used `skill`.
    pub fn count(&self, skill: &str) -> u64 {
        self.skills.get(skill).map_or(0, |u| u.count)
    }

    /// Whether Codex sessions have been read.
    pub fn has_codex_history(&self) -> bool {
        self.codex_since.is_some()
    }

    /// Whether `other` shows the same counts and history, ignoring how far
    /// each transcript was read: nothing the user sees changed.
    pub fn same_counts(&self, other: &Usage) -> bool {
        self.since == other.since
            && self.skills == other.skills
            && self.codex_since == other.codex_since
            && self.codex == other.codex
    }

    /// Reads what was added to Claude Code's and Codex's transcripts since
    /// the last scan.
    pub fn update(&mut self, env: &Env) {
        let oldest = self.update_from(&claude_config_dir(env).join("projects"), Source::Claude);
        self.since = match (self.since.take(), oldest) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b).or_else(|| Some(crate::stats::now_iso())),
        };
        let sessions = codex_home(env).join("sessions");
        if sessions.is_dir() {
            let oldest = self.update_from(&sessions, Source::Codex);
            self.codex_since = match (self.codex_since.take(), oldest) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b).or_else(|| Some(crate::stats::now_iso())),
            };
        }
    }

    /// Reads the transcripts under `root`; returns when the oldest was last
    /// written.
    fn update_from(&mut self, root: &Path, source: Source) -> Option<String> {
        let mut oldest: Option<u64> = None;
        for path in transcripts(root) {
            let Ok(meta) = path.metadata() else {
                continue;
            };
            if let Some(secs) = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
            {
                oldest = Some(oldest.map_or(secs, |o| o.min(secs)));
            }
            let key = path.to_string_lossy().into_owned();
            let done = self.files.get(&key).copied().unwrap_or(0);
            if meta.len() == done {
                continue;
            }
            // A transcript that shrank was rewritten: counting it again would
            // double its skills, so only follow it from here on.
            let read_to = if meta.len() < done {
                meta.len()
            } else {
                self.read_from(&path, done, source).unwrap_or(done)
            };
            self.files.insert(key, read_to);
        }
        oldest.map(iso_from_unix)
    }

    /// Counts the complete lines after `offset` and returns the new offset.
    fn read_from(&mut self, path: &Path, offset: u64, source: Source) -> Option<u64> {
        let mut file = std::fs::File::open(path).ok()?;
        file.seek(SeekFrom::Start(offset)).ok()?;
        let mut reader = BufReader::with_capacity(1 << 16, file);
        let mut line = Vec::new();
        let mut position = offset;
        loop {
            line.clear();
            let read = reader.read_until(b'\n', &mut line).ok()?;
            // A last line without a newline is still being written.
            if read == 0 || line.last() != Some(&b'\n') {
                return Some(position);
            }
            position += read as u64;
            if let Ok(text) = std::str::from_utf8(&line) {
                match source {
                    Source::Claude => self.count_line(text),
                    Source::Codex => self.count_codex_line(text),
                }
            }
        }
    }

    fn count_line(&mut self, line: &str) {
        let tool = line.contains(TOOL_MARKER) && line.contains("\"type\":\"assistant\"");
        let command = line.contains(COMMAND_OPEN) && line.contains("\"type\":\"user\"");
        if !tool && !command {
            return;
        }
        let Ok(json) = serde_json::from_str::<serde_json::Value>(line) else {
            return;
        };
        let when = json.get("timestamp").and_then(|t| t.as_str());
        let content = json.get("message").and_then(|m| m.get("content"));
        match json.get("type").and_then(|t| t.as_str()) {
            Some("assistant") => {
                let blocks = content.and_then(|c| c.as_array());
                for block in blocks.into_iter().flatten() {
                    let is_skill = block.get("type").and_then(|t| t.as_str()) == Some("tool_use")
                        && block.get("name").and_then(|n| n.as_str()) == Some("Skill");
                    let name = block
                        .get("input")
                        .and_then(|i| i.get("skill"))
                        .and_then(|s| s.as_str());
                    if let (true, Some(name)) = (is_skill, name) {
                        self.record(name, when);
                    }
                }
            }
            Some("user") => {
                // A slash command is the whole message, as plain text.
                let text = match content {
                    Some(serde_json::Value::String(s)) => Some(s.as_str()),
                    Some(serde_json::Value::Array(blocks)) => blocks
                        .first()
                        .and_then(|b| b.get("text"))
                        .and_then(|t| t.as_str()),
                    _ => None,
                };
                if let Some(name) = text.and_then(command_name) {
                    self.record(name, when);
                }
            }
            _ => {}
        }
    }

    fn count_codex_line(&mut self, line: &str) {
        if !line.contains("\"response_item\"")
            || !(line.contains(CODEX_SKILL_OPEN)
                || line.contains(SKILL_FILE)
                || line.contains("\"read\""))
        {
            return;
        }
        let Ok(json) = serde_json::from_str::<serde_json::Value>(line) else {
            return;
        };
        if json.get("type").and_then(|t| t.as_str()) != Some("response_item") {
            return;
        }
        let when = json.get("timestamp").and_then(|t| t.as_str());
        let Some(item) = json.get("payload") else {
            return;
        };
        let text = |key: &str| item.get(key).and_then(|v| v.as_str());
        let mut names: Vec<String> = Vec::new();
        match text("type") {
            // A skill the user picked: Codex adds its SKILL.md as a user
            // message of its own.
            Some("message") if text("role") == Some("user") => {
                let blocks = item.get("content").and_then(|c| c.as_array());
                for block in blocks.into_iter().flatten() {
                    let body = block.get("text").and_then(|t| t.as_str()).unwrap_or("");
                    if let Some(name) = picked_skill(body) {
                        names.push(name.to_owned());
                    }
                }
            }
            Some("function_call") => {
                let args = text("arguments").unwrap_or("");
                if text("namespace") == Some("skills") && text("name") == Some("read") {
                    let args: serde_json::Value = serde_json::from_str(args).unwrap_or_default();
                    let resource = args.get("resource").and_then(|r| r.as_str());
                    let main = resource.is_none_or(|r| r.ends_with(SKILL_FILE));
                    if let (true, Some(package)) =
                        (main, args.get("package").and_then(|p| p.as_str()))
                    {
                        names.push(package.to_owned());
                    }
                } else {
                    names.extend(skill_md_reads(args));
                }
            }
            Some("local_shell_call") => {
                let command = item
                    .get("action")
                    .and_then(|a| a.get("command"))
                    .map(|c| c.to_string())
                    .unwrap_or_default();
                names.extend(skill_md_reads(&command));
            }
            _ => {}
        }
        names.sort();
        names.dedup();
        for name in names {
            Self::record_in(&mut self.codex, &name, when);
        }
    }

    fn record(&mut self, name: &str, when: Option<&str>) {
        Self::record_in(&mut self.skills, name, when);
    }

    fn record_in(skills: &mut BTreeMap<String, SkillUse>, name: &str, when: Option<&str>) {
        let name = name.trim().trim_start_matches('/');
        if name.is_empty() || name.len() > 200 {
            return;
        }
        let entry = skills.entry(name.to_owned()).or_default();
        entry.count += 1;
        if let Some(when) = when {
            if entry.last.as_deref().is_none_or(|last| last < when) {
                entry.last = Some(when.to_owned());
            }
        }
    }
}

/// The name in `<command-name>/name</command-name>`.
fn command_name(text: &str) -> Option<&str> {
    let start = text.find(COMMAND_OPEN)? + COMMAND_OPEN.len();
    let end = text[start..].find(COMMAND_CLOSE)? + start;
    Some(&text[start..end])
}

/// The name in a Codex message that starts `<skill>\n<name>name</name>`.
fn picked_skill(text: &str) -> Option<&str> {
    let rest = text.trim_start().strip_prefix(CODEX_SKILL_OPEN)?;
    let rest = rest.trim_start().strip_prefix(CODEX_NAME_OPEN)?;
    let end = rest.find(CODEX_NAME_CLOSE)?;
    Some(rest[..end].trim())
}

/// Skill names from `…/skills/<name>/SKILL.md` paths in a shell command.
fn skill_md_reads(command: &str) -> Vec<String> {
    let is_sep = |c: char| c == '/' || c == '\\';
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = command[from..].find(SKILL_FILE) {
        let at = from + i;
        from = at + SKILL_FILE.len();
        // `…/skills/<name>/` before it, separators escaped or not.
        let before = command[..at].trim_end_matches(is_sep);
        if before.len() == command[..at].len() {
            continue;
        }
        let name_start = before.rfind(is_sep).map_or(0, |p| p + 1);
        let name = &before[name_start..];
        let parent = before[..name_start].trim_end_matches(is_sep);
        let ok_name = !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'));
        if ok_name && parent.ends_with("skills") {
            out.push(name.to_owned());
        }
    }
    out
}

fn transcripts(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if kind.is_dir() && depth < MAX_DEPTH {
                stack.push((path, depth + 1));
            } else if kind.is_file() && path.extension().is_some_and(|e| e == "jsonl") {
                out.push(path);
                if out.len() >= MAX_FILES {
                    return out;
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn tool_line(skill: &str, when: &str) -> String {
        serde_json::json!({
            "type": "assistant",
            "timestamp": when,
            "message": {"content": [
                {"type": "text", "text": "ok"},
                {"type": "tool_use", "name": "Skill", "input": {"skill": skill}},
            ]}
        })
        .to_string()
            + "\n"
    }

    fn command_line(name: &str, when: &str) -> String {
        serde_json::json!({
            "type": "user",
            "timestamp": when,
            "message": {"content": format!("<command-name>/{name}</command-name>\n<command-args></command-args>")}
        })
        .to_string()
            + "\n"
    }

    #[test]
    fn counts_tool_calls_and_slash_commands_incrementally() {
        let home = tempfile::tempdir().expect("tempdir");
        let env = Env::new(home.path().to_path_buf(), []);
        let dir = home
            .path()
            .join(".claude")
            .join("projects")
            .join("-work-app");
        std::fs::create_dir_all(dir.join("subagents")).expect("mkdir");
        let main = dir.join("a.jsonl");

        // Tool definitions and quoted text mention the marker without using it.
        let noise = serde_json::json!({
            "type": "api-request-shape",
            "tools": "{\"name\":\"Skill\"} \"type\":\"assistant\""
        })
        .to_string()
            + "\n";
        let quoted = serde_json::json!({
            "type": "assistant",
            "message": {"content": [{"type": "text", "text": "\"name\":\"Skill\" <command-name>/x</command-name>"}]}
        })
        .to_string()
            + "\n";
        std::fs::write(
            &main,
            [
                noise,
                quoted,
                tool_line("deploy", "2026-11-02T10:00:00.000Z"),
                tool_line("cloudflare:wrangler", "2026-11-03T10:00:00.000Z"),
                command_line("deploy", "2026-11-01T10:00:00.000Z"),
            ]
            .concat(),
        )
        .expect("write");
        std::fs::write(
            dir.join("subagents").join("b.jsonl"),
            tool_line("deploy", "2026-11-05T10:00:00.000Z"),
        )
        .expect("write");

        let mut usage = Usage::load(&env);
        assert!(!usage.has_history());
        usage.update(&env);
        assert!(usage.has_history());
        assert_eq!(usage.count("deploy"), 3);
        assert_eq!(
            usage.skills["deploy"].last.as_deref(),
            Some("2026-11-05T10:00:00.000Z")
        );
        assert_eq!(usage.count("cloudflare:wrangler"), 1);
        assert_eq!(usage.count("x"), 0);
        usage.save(&env).expect("save");

        // A second scan reads only what was added; a half-written line waits.
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&main)
            .expect("open");
        let half = tool_line("deploy", "2026-11-06T10:00:00.000Z");
        file.write_all(tool_line("lint", "2026-11-06T09:00:00.000Z").as_bytes())
            .expect("write");
        file.write_all(half.trim_end().as_bytes()).expect("write");

        let mut usage = Usage::load(&env);
        usage.update(&env);
        assert_eq!((usage.count("deploy"), usage.count("lint")), (3, 1));

        file.write_all(b"\n").expect("write");
        usage.update(&env);
        assert_eq!(usage.count("deploy"), 4);
    }

    fn codex_line(payload: serde_json::Value, when: &str) -> String {
        serde_json::json!({"timestamp": when, "type": "response_item", "payload": payload})
            .to_string()
            + "\n"
    }

    #[test]
    fn counts_codex_picks_skill_reads_and_shell_reads() {
        let home = tempfile::tempdir().expect("tempdir");
        let codex = home.path().join("codex-home");
        let env = Env::new(
            home.path().to_path_buf(),
            [("CODEX_HOME".into(), codex.to_string_lossy().into_owned())],
        );
        let day = codex.join("sessions/2026/12/01");
        std::fs::create_dir_all(&day).expect("mkdir");
        let lines = [
            // The catalog of available skills is not a use.
            codex_line(
                serde_json::json!({"type": "message", "role": "developer", "content": [
                    {"type": "input_text", "text": "<skills_instructions>\n- pdf: PDFs (file: /h/.agents/skills/pdf/SKILL.md)\n</skills_instructions>"}
                ]}),
                "2026-12-01T09:00:00.000Z",
            ),
            // The same item as an event: not counted twice.
            serde_json::json!({"timestamp": "2026-12-01T09:00:01.000Z", "type": "event_msg",
                "payload": {"type": "item_completed", "item": "<skill>\n<name>pdf</name>"}})
            .to_string()
                + "\n",
            codex_line(
                serde_json::json!({"type": "message", "role": "user", "content": [
                    {"type": "input_text", "text": "<skill>\n<name>pdf</name>\n<path>/h/.agents/skills/pdf/SKILL.md</path>\n# PDF\n</skill>"}
                ]}),
                "2026-12-01T10:00:00.000Z",
            ),
            codex_line(
                serde_json::json!({"type": "function_call", "name": "exec_command",
                    "arguments": serde_json::json!({"cmd": "sed -n '1,200p' .agents/skills/swift-ui/SKILL.md && cat ~/.agents/skills/swift-ui/SKILL.md"}).to_string()}),
                "2026-12-01T11:00:00.000Z",
            ),
            codex_line(
                serde_json::json!({"type": "function_call", "namespace": "skills", "name": "read",
                    "arguments": "{\"package\":\"pdf\"}"}),
                "2026-12-02T08:00:00.000Z",
            ),
            // A supporting file and a SKILL.md outside a skills folder aren't uses.
            codex_line(
                serde_json::json!({"type": "function_call", "namespace": "skills", "name": "read",
                    "arguments": "{\"package\":\"pdf\",\"resource\":\"references/forms.md\"}"}),
                "2026-12-02T08:01:00.000Z",
            ),
            codex_line(
                serde_json::json!({"type": "function_call", "name": "exec_command",
                    "arguments": "{\"cmd\":\"cat docs/SKILL.md\"}"}),
                "2026-12-02T08:02:00.000Z",
            ),
        ];
        std::fs::write(day.join("rollout-a.jsonl"), lines.concat()).expect("write");

        let mut usage = Usage::load(&env);
        assert!(!usage.has_codex_history());
        usage.update(&env);
        assert!(usage.has_codex_history());
        assert_eq!(usage.codex["pdf"].count, 2);
        assert_eq!(
            usage.codex["pdf"].last.as_deref(),
            Some("2026-12-02T08:00:00.000Z")
        );
        assert_eq!(usage.codex["swift-ui"].count, 1);
        assert_eq!(usage.codex.len(), 2);
        // Kept apart from Claude Code's counts, and only counts are stored.
        assert_eq!(usage.count("pdf"), 0);
        usage.save(&env).expect("save");
        let saved = std::fs::read_to_string(env.data_dir().join(STORE_FILE)).expect("read");
        assert!(!saved.contains("# PDF") && !saved.contains("sed -n"));
        let mut again = Usage::load(&env);
        again.update(&env);
        assert_eq!(again.codex["pdf"].count, 2);
    }

    #[test]
    fn same_counts_ignores_reading_without_new_uses() {
        let home = tempfile::tempdir().expect("tempdir");
        let env = Env::new(home.path().to_path_buf(), []);
        let dir = home.path().join(".claude").join("projects").join("-w");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let file = dir.join("a.jsonl");
        std::fs::write(&file, tool_line("deploy", "2026-11-02T10:00:00.000Z")).expect("write");
        let mut first = Usage::load(&env);
        first.update(&env);
        assert!(!first.same_counts(&Usage::load(&env)));

        // The transcript grows without a skill use: nothing to show.
        let chat = serde_json::json!({"type": "user", "message": {"content": "hi"}}).to_string();
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&file)
            .expect("open");
        writeln!(f, "{chat}").expect("append");
        let mut second = first.clone();
        second.update(&env);
        assert_ne!(second, first, "the read offset moved");
        assert!(second.same_counts(&first));

        f.write_all(tool_line("deploy", "2026-11-03T10:00:00.000Z").as_bytes())
            .expect("append");
        let mut third = second.clone();
        third.update(&env);
        assert!(!third.same_counts(&second));
    }

    #[test]
    fn skill_md_paths_name_the_skill() {
        assert_eq!(
            skill_md_reads(r"type C:\\Users\\me\\.agents\\skills\\lint\\SKILL.md"),
            vec!["lint"]
        );
        assert!(skill_md_reads("cat SKILL.md").is_empty());
        assert!(skill_md_reads("cat a/b/SKILL.md").is_empty());
    }

    #[test]
    fn a_broken_store_starts_empty() {
        let home = tempfile::tempdir().expect("tempdir");
        let data = home.path().join("data");
        std::fs::create_dir_all(&data).expect("mkdir");
        std::fs::write(data.join(STORE_FILE), "{").expect("write");
        let env = Env::new(
            home.path().to_path_buf(),
            [(
                "SKILLSMATE_DATA_DIR".into(),
                data.to_string_lossy().into_owned(),
            )],
        );
        assert_eq!(Usage::load(&env), Usage::default());
    }
}
