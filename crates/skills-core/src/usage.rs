//! Which skills Claude Code actually used.
//!
//! Claude Code keeps a transcript of every session in
//! `<claude dir>/projects/**/*.jsonl`. A skill shows up there when the model
//! calls the `Skill` tool, or when the user runs it as a slash command.
//! SkillsMate counts both and keeps the totals in its own data folder,
//! because Claude Code deletes old transcripts.
//!
//! Transcripts only grow, so each one is read from where the last scan
//! stopped. The first scan reads everything and can take a while. Nothing
//! but the counts is kept: no prompts, no replies. Blocking.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use crate::agents::claude_config_dir;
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

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillUse {
    pub count: u64,
    /// ISO-8601 time of the latest use.
    pub last: Option<String>,
}

/// Use counts per skill name, as Claude Code names them (`skill`, or
/// `plugin:skill` for plugin skills).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    version: u32,
    /// ISO-8601 time the oldest transcript seen was last written: roughly
    /// when the history starts. `None` until the first scan.
    pub since: Option<String>,
    pub skills: BTreeMap<String, SkillUse>,
    /// Bytes already read of each transcript.
    files: BTreeMap<String, u64>,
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

    pub fn count(&self, skill: &str) -> u64 {
        self.skills.get(skill).map_or(0, |u| u.count)
    }

    /// Reads what was added to Claude Code's transcripts since the last scan.
    pub fn update(&mut self, env: &Env) {
        let root = claude_config_dir(env).join("projects");
        let mut oldest: Option<u64> = None;
        for path in transcripts(&root) {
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
                self.read_from(&path, done).unwrap_or(done)
            };
            self.files.insert(key, read_to);
        }
        let oldest = oldest.map(iso_from_unix);
        self.since = match (self.since.take(), oldest) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b).or_else(|| Some(crate::stats::now_iso())),
        };
    }

    /// Counts the complete lines after `offset` and returns the new offset.
    fn read_from(&mut self, path: &Path, offset: u64) -> Option<u64> {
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
                self.count_line(text);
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

    fn record(&mut self, name: &str, when: Option<&str>) {
        let name = name.trim().trim_start_matches('/');
        if name.is_empty() || name.len() > 200 {
            return;
        }
        let entry = self.skills.entry(name.to_owned()).or_default();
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
