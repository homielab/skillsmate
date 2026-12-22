//! Skill sets: the global skills.sh skills of one computer, saved to a file
//! so another computer (or a teammate) can install the same set.
//!
//! A set is JSON (`format`, `version`, `skills`), or a shell script of the
//! CLI's `npx skills add <source> --skill <name> -g -a <agent> -y` lines.
//! Only skills recorded in the global lockfile with an `owner/repo` source
//! can be exported; local ones are listed so the user knows what's missing.

use serde::{Deserialize, Serialize};

use crate::agents::Agent;
use crate::error::{Error, Result};
use crate::lock::GlobalLock;
use crate::sanitize::sanitize_name;
use crate::scan::InstalledSkill;

/// The `format` field of an exported set.
pub const FORMAT: &str = "skillsmate-skillset";
/// The newest set version this build reads and the one it writes.
pub const VERSION: u32 = 1;
/// Larger files aren't skill sets; refuse before parsing them.
pub const MAX_FILE_BYTES: u64 = 1024 * 1024;
/// More entries than this aren't a real setup.
const MAX_SKILLS: usize = 2000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SkillSet {
    pub format: String,
    pub version: u32,
    pub skills: Vec<SetSkill>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SetSkill {
    /// Frontmatter name.
    pub name: String,
    /// `owner/repo` on skills.sh.
    pub source: String,
    /// Agent ids (`claude-code`, `codex`, …) that had the skill.
    #[serde(default)]
    pub agents: Vec<String>,
}

/// What [`export`] found.
#[derive(Debug, Clone, PartialEq)]
pub struct Export {
    pub set: SkillSet,
    /// Skills that aren't from skills.sh, so another computer can't get them.
    pub local_only: Vec<String>,
}

/// Whether `source` is a skills.sh source (`owner/repo`).
pub fn is_skills_sh_source(source: &str) -> bool {
    let mut parts = source.split('/');
    let ok = |p: Option<&str>| {
        p.is_some_and(|p| {
            !p.is_empty()
                && p != "."
                && p != ".."
                // A leading `-` would read as an option in the exported script.
                && !p.starts_with('-')
                && p.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        })
    };
    ok(parts.next()) && ok(parts.next()) && parts.next().is_none()
}

/// The global skills as a set. `skills` are the global scan's skills,
/// `lock` the global lockfile (`None` when it's missing or unreadable).
pub fn export(skills: &[InstalledSkill], lock: Option<&GlobalLock>) -> Export {
    let mut out = Vec::new();
    let mut local_only = Vec::new();
    for skill in skills {
        let entry = lock.and_then(|l| l.skills.get(&skill.meta.name));
        match entry {
            Some(e)
                if e.source_type == "github"
                    && is_skills_sh_source(&e.source)
                    && install_command(&e.source, &skill.meta.name).is_some() =>
            {
                let mut agents: Vec<String> = Vec::new();
                for i in &skill.installs {
                    if i.agent != "universal" && !agents.iter().any(|a| a == i.agent) {
                        agents.push(i.agent.to_owned());
                    }
                }
                agents.sort();
                out.push(SetSkill {
                    name: skill.meta.name.clone(),
                    source: e.source.clone(),
                    agents,
                });
            }
            _ => local_only.push(skill.meta.name.clone()),
        }
    }
    out.sort_by_key(|s| s.name.to_lowercase());
    local_only.sort_by_key(|s| s.to_lowercase());
    Export {
        set: SkillSet {
            format: FORMAT.into(),
            version: VERSION,
            skills: out,
        },
        local_only,
    }
}

/// The set as pretty JSON, ending in a newline.
pub fn to_json(set: &SkillSet) -> String {
    let mut text = serde_json::to_string_pretty(set).unwrap_or_default();
    text.push('\n');
    text
}

/// The set as a POSIX shell script of the CLI's global install commands.
pub fn to_script(set: &SkillSet) -> String {
    let mut text = String::from(
        "#!/bin/sh\n# Installs these skills globally with the skills CLI (https://skills.sh).\nset -e\n",
    );
    for s in &set.skills {
        let Some(command) = install_command(&s.source, &s.name) else {
            continue;
        };
        text.push_str(&command);
        for a in &s.agents {
            text.push_str(&format!(" -a {}", quote(a)));
        }
        text.push_str(" -y\n");
    }
    text
}

/// The CLI command that installs one skill globally, quoted for a POSIX shell.
/// `None` when a source or name starting with `-` would read as an option.
pub fn install_command(source: &str, name: &str) -> Option<String> {
    if source.starts_with('-') || name.starts_with('-') {
        return None;
    }
    Some(format!(
        "npx skills add {} --skill {} -g",
        quote(source),
        quote(name)
    ))
}

/// Single-quotes `s` for a POSIX shell unless it is plainly safe.
fn quote(s: &str) -> String {
    let plain = !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | ':' | '@'));
    if plain {
        s.to_owned()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

/// Reads a set exported by [`to_json`]. Entries without a usable name or a
/// skills.sh source are dropped by [`plan`], not here.
pub fn parse(text: &str) -> Result<SkillSet> {
    let set: SkillSet = serde_json::from_str(text)
        .map_err(|e| Error::Parse(format!("not a SkillsMate skill set: {e}")))?;
    if set.format != FORMAT {
        return Err(Error::Parse("not a SkillsMate skill set".into()));
    }
    if set.version == 0 || set.version > VERSION {
        return Err(Error::Parse(format!(
            "skill set version {} needs a newer SkillsMate",
            set.version
        )));
    }
    if set.skills.len() > MAX_SKILLS {
        return Err(Error::Parse("too many skills in the set".into()));
    }
    Ok(set)
}

/// What importing one skill of a set would do.
#[derive(Debug, Clone, PartialEq)]
pub enum ImportState {
    Install,
    /// A global skill with this name is already installed.
    Present,
    /// Can't be installed; why.
    Unavailable(String),
}

/// What importing `set` would do, skill by skill, in the set's order.
/// Names repeated in the set count once.
pub fn plan(set: &SkillSet, installed: &[InstalledSkill]) -> Vec<(SetSkill, ImportState)> {
    let mut seen: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for s in &set.skills {
        let key = sanitize_name(&s.name);
        if seen.contains(&key) {
            continue;
        }
        seen.push(key.clone());
        let state = if s.name.trim().is_empty() || key.is_empty() {
            ImportState::Unavailable("no name".into())
        } else if installed
            .iter()
            .any(|i| i.meta.name == s.name || i.dir_name == key)
        {
            ImportState::Present
        } else if !is_skills_sh_source(&s.source) {
            ImportState::Unavailable("not from skills.sh".into())
        } else {
            ImportState::Install
        };
        out.push((s.clone(), state));
    }
    out
}

/// The agents to link an imported skill into: those of `recorded` that are
/// in `available` (the agents this computer installs global skills for),
/// or all of `available` when none of them are.
pub fn import_agents(recorded: &[String], available: &[Agent]) -> Vec<Agent> {
    let picked: Vec<Agent> = available
        .iter()
        .copied()
        .filter(|a| recorded.iter().any(|r| r == a.id()))
        .collect();
    if picked.is_empty() {
        available.to_vec()
    } else {
        picked
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_that_reads_as_an_option_reaches_no_command() {
        for name in ["-x", "--all"] {
            assert_eq!(install_command("acme/skills", name), None);
            let set = SkillSet {
                format: FORMAT.into(),
                version: VERSION,
                skills: vec![SetSkill {
                    name: name.into(),
                    source: "acme/skills".into(),
                    agents: vec![],
                }],
            };
            assert!(!to_script(&set).contains("npx"), "{name}");
        }
        assert_eq!(
            install_command("acme/skills", "pdf").as_deref(),
            Some("npx skills add acme/skills --skill pdf -g")
        );
    }
    use crate::env::{Env, Scope};
    use crate::files::FileMap;
    use crate::lock::{read_global, LockState};
    use crate::manage;
    use crate::scan::scan_scope;
    use std::path::Path;

    fn env(home: &Path) -> Env {
        Env::new(home.to_path_buf(), [])
    }

    fn files(name: &str) -> FileMap {
        let mut f = FileMap::new();
        f.insert(
            "SKILL.md".into(),
            format!(
                "---\nname: {name}\ndescription: {name} tools. Use for {name}.\n---\n# {name}\n"
            )
            .into_bytes(),
        );
        f
    }

    fn agents(ids: &[&str]) -> Vec<Agent> {
        ids.iter().filter_map(|id| Agent::by_id(id)).collect()
    }

    fn lock(e: &Env) -> Option<GlobalLock> {
        match read_global(e).expect("read lock") {
            LockState::Loaded(l) => Some(l),
            _ => None,
        }
    }

    fn global(e: &Env) -> Vec<InstalledSkill> {
        scan_scope(e, &Scope::Global).skills
    }

    /// (name, source) of the global skills.sh skills, sorted.
    fn skills_sh_set(e: &Env) -> Vec<(String, String)> {
        let lock = lock(e).expect("lock");
        let mut out: Vec<(String, String)> = global(e)
            .iter()
            .filter_map(|s| {
                let entry = lock.skills.get(&s.meta.name)?;
                Some((s.meta.name.clone(), entry.source.clone()))
            })
            .collect();
        out.sort();
        out
    }

    #[test]
    fn an_exported_set_imports_into_the_same_skills_on_a_clean_home() {
        let a = tempfile::tempdir().expect("tempdir");
        let ea = env(a.path());
        std::fs::create_dir_all(a.path().join(".claude")).expect("claude dir");
        let claude = agents(&["claude-code"]);
        manage::install(&ea, "acme/skills", &files("pdf"), &claude).expect("pdf");
        manage::install(&ea, "acme/skills", &files("docx"), &claude).expect("docx");
        manage::install(&ea, "other/tools", &files("lint"), &claude).expect("lint");
        // A skill made by hand: not in the lock, so not exportable.
        let local = a.path().join(".agents/skills/mine");
        std::fs::create_dir_all(&local).expect("local dir");
        std::fs::write(
            local.join("SKILL.md"),
            "---\nname: mine\ndescription: Mine.\n---\n",
        )
        .expect("local skill");

        let export = export(&global(&ea), lock(&ea).as_ref());
        assert_eq!(export.local_only, vec!["mine"]);
        assert_eq!(export.set.skills.len(), 3);
        // Agents detected by an app in /Applications may be listed too.
        assert!(export
            .set
            .skills
            .iter()
            .all(|s| s.agents.iter().any(|a| a == "claude-code")));
        let text = to_json(&export.set);

        // Another computer: nothing installed yet.
        let b = tempfile::tempdir().expect("tempdir");
        let eb = env(b.path());
        std::fs::create_dir_all(b.path().join(".claude")).expect("claude dir");
        let set = parse(&text).expect("parse");
        let steps = plan(&set, &global(&eb));
        assert!(steps.iter().all(|(_, st)| *st == ImportState::Install));
        // What skills.sh would serve for each, by name.
        let available = agents(&["claude-code", "codex"]);
        for (skill, _) in &steps {
            let to = import_agents(&skill.agents, &available);
            assert_eq!(to.len(), 1);
            manage::install(&eb, &skill.source, &files(&skill.name), &to).expect("install");
        }
        assert_eq!(skills_sh_set(&eb), skills_sh_set(&ea));
        assert!(b.path().join(".claude/skills/pdf/SKILL.md").is_file());

        // Importing again changes nothing.
        let again = plan(&set, &global(&eb));
        assert!(again.iter().all(|(_, st)| *st == ImportState::Present));
    }

    #[test]
    fn the_preview_sorts_skills_into_install_present_and_unavailable() {
        let home = tempfile::tempdir().expect("tempdir");
        let e = env(home.path());
        manage::install(&e, "acme/skills", &files("pdf"), &[]).expect("pdf");
        let set = SkillSet {
            format: FORMAT.into(),
            version: VERSION,
            skills: vec![
                SetSkill {
                    name: "pdf".into(),
                    source: "acme/skills".into(),
                    agents: vec![],
                },
                SetSkill {
                    name: "docx".into(),
                    source: "acme/skills".into(),
                    agents: vec![],
                },
                SetSkill {
                    name: "docx".into(),
                    source: "acme/skills".into(),
                    agents: vec![],
                },
                SetSkill {
                    name: "web".into(),
                    source: "../etc".into(),
                    agents: vec![],
                },
            ],
        };
        let states: Vec<(String, ImportState)> = plan(&set, &global(&e))
            .into_iter()
            .map(|(s, st)| (s.name, st))
            .collect();
        assert_eq!(
            states,
            vec![
                ("pdf".into(), ImportState::Present),
                ("docx".into(), ImportState::Install),
                (
                    "web".into(),
                    ImportState::Unavailable("not from skills.sh".into())
                ),
            ]
        );
    }

    #[test]
    fn only_skill_sets_this_build_understands_are_read() {
        assert!(parse("{}").is_err());
        assert!(parse(r#"{"format":"other","version":1,"skills":[]}"#).is_err());
        assert!(parse(r#"{"format":"skillsmate-skillset","version":99,"skills":[]}"#).is_err());
        let ok = parse(
            r#"{"format":"skillsmate-skillset","version":1,"skills":[{"name":"pdf","source":"acme/skills"}]}"#,
        )
        .expect("parse");
        assert!(ok.skills[0].agents.is_empty());
    }

    #[test]
    fn the_script_quotes_what_the_shell_would_read() {
        let set = SkillSet {
            format: FORMAT.into(),
            version: VERSION,
            skills: vec![SetSkill {
                name: "it's mine".into(),
                source: "acme/skills".into(),
                agents: vec!["claude-code".into(), "codex".into()],
            }],
        };
        let script = to_script(&set);
        assert!(script.starts_with("#!/bin/sh\n"));
        assert!(script.contains(
            "npx skills add acme/skills --skill 'it'\\''s mine' -g -a claude-code -a codex -y\n"
        ));
    }

    #[test]
    fn skills_sh_sources_are_owner_and_repo() {
        assert!(is_skills_sh_source("vercel-labs/agent-skills"));
        for bad in [
            "",
            "a",
            "a/b/c",
            "../x",
            "a/..",
            "a b/c",
            "https://x/y",
            "-x/y",
            "x/-y",
        ] {
            assert!(!is_skills_sh_source(bad), "{bad}");
        }
    }
}
