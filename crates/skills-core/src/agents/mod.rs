//! Registry of supported coding agents and where each one reads skills from.
//!
//! The data in [`table`] is generated from the official CLI so install paths
//! stay identical. This module only adds the logic for resolving them.

mod table;

use std::path::{Path, PathBuf};

use crate::env::{join_rel, Env, Scope};

/// The directory every skill is stored in, relative to the scope base.
pub const CANONICAL_SKILLS_DIR: &str = ".agents/skills";

/// Stable identifier of an agent, e.g. `claude-code`, as used by `--agent`.
pub type AgentId = &'static str;

/// Where an agent's global skills directory lives.
#[derive(Debug, Clone, Copy)]
pub(crate) enum GlobalDir {
    /// `~/<rel>`
    Home(&'static str),
    /// `$XDG_CONFIG_HOME/<rel>` (or `~/.config/<rel>`)
    Config(&'static str),
    /// `$<var>/<rel>`, falling back to `~/<fallback>/<rel>`.
    EnvHome {
        var: &'static str,
        fallback: &'static str,
        rel: &'static str,
    },
    /// `<root>/skills`, for agents whose folder takes some resolving.
    Root(Root),
}

/// An agent's own folder when finding it takes more than one variable.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Root {
    /// `$OPENCLAW_STATE_DIR`, else the first of `.openclaw`, `.clawdbot`,
    /// `.moltbot` that exists under `$OPENCLAW_HOME` or `~`.
    OpenClaw,
    /// `$HERMES_HOME`, else `~/.hermes` (`%LOCALAPPDATA%\hermes` on Windows),
    /// plus `$HERMES_DATA_DIR_SUFFIX`.
    Hermes,
    /// `$QWEN_HOME`, else `~/.qwen`.
    Qwen,
    /// `$REASONIX_HOME`, else `~/.reasonix` (`%APPDATA%\reasonix` on Windows).
    Reasonix,
}

/// A filesystem marker whose presence means an agent is installed.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Marker {
    Home(&'static str),
    Config(&'static str),
    EnvHome {
        var: &'static str,
        fallback: &'static str,
    },
    /// `$<var>/<rel>`, only checked when the variable is set.
    EnvJoin {
        var: &'static str,
        rel: &'static str,
    },
    /// The variable is set, whatever it holds.
    EnvSet(&'static str),
    /// The agent's [`Root`] folder exists.
    Root(Root),
    /// Relative to the project directory; only checked for project scope.
    Project(&'static str),
    /// A fixed absolute path, such as an app bundle in `/Applications`.
    Absolute(&'static str),
    /// An `agent/` dir plus an `eve` dependency in `package.json`.
    EveProject,
}

#[derive(Debug)]
pub(crate) struct AgentDef {
    pub id: AgentId,
    pub display_name: &'static str,
    pub project_dir: &'static str,
    pub global_dir: Option<GlobalDir>,
    /// Project folders older versions installed into, relative to the project.
    pub legacy_project_dirs: &'static [&'static str],
    /// Folders older versions installed global skills into.
    pub legacy_global_dirs: &'static [GlobalDir],
    /// `false` when the agent reads only its own global folder even though it
    /// reads `.agents/skills` in projects.
    pub global_reads_canonical: bool,
    pub detect: &'static [Marker],
    pub hidden_from_universal_list: bool,
    pub create_project_dir_by_default: bool,
}

/// A supported agent.
#[derive(Debug, Clone, Copy)]
pub struct Agent(&'static AgentDef);

impl Agent {
    /// All agents, in the CLI's order.
    pub fn all() -> impl Iterator<Item = Agent> {
        table::AGENTS.iter().map(Agent)
    }

    pub fn by_id(id: &str) -> Option<Agent> {
        Self::all().find(|a| a.id() == id)
    }

    pub fn id(self) -> AgentId {
        self.0.id
    }

    pub fn display_name(self) -> &'static str {
        self.0.display_name
    }

    /// Universal agents read the canonical `.agents/skills` directory directly,
    /// so installing for them needs no symlink.
    pub fn is_universal(self) -> bool {
        self.0.project_dir == CANONICAL_SKILLS_DIR
    }

    /// Whether this agent is listed among universal agents in the UI. The
    /// `universal` pseudo-agent itself is hidden.
    pub fn shown_in_universal_list(self) -> bool {
        self.is_universal() && !self.0.hidden_from_universal_list
    }

    pub fn supports_global(self) -> bool {
        self.0.global_dir.is_some()
    }

    pub fn creates_project_dir_by_default(self) -> bool {
        self.0.create_project_dir_by_default
    }

    /// Whether the agent reads the canonical `.agents/skills` folder in
    /// `scope`, so installing for it needs no link. Matches the CLI's
    /// `isUniversalAgent` for projects and `readsCanonicalGlobally` globally.
    pub fn reads_canonical(self, scope: &Scope) -> bool {
        match scope {
            Scope::Project(_) => self.is_universal(),
            Scope::Global => {
                self.0.global_reads_canonical
                    && match self.0.global_dir {
                        None => false,
                        Some(GlobalDir::Home(rel)) => {
                            self.is_universal() || rel == CANONICAL_SKILLS_DIR
                        }
                        Some(_) => self.is_universal(),
                    }
            }
        }
    }

    /// The directory this agent loads skills from in `scope`, or `None` if
    /// the agent has no global skills directory. Matches the CLI's
    /// `getAgentBaseDir`.
    pub fn skills_dir(self, env: &Env, scope: &Scope) -> Option<PathBuf> {
        if self.reads_canonical(scope) {
            return Some(canonical_skills_dir(env, scope));
        }
        match scope {
            Scope::Project(dir) => Some(join_rel(dir, self.0.project_dir)),
            Scope::Global => self.0.global_dir.map(|g| resolve_global(env, g)),
        }
    }

    /// Other folders the agent may still hold skills in for `scope`: the
    /// folders older CLI versions installed into (Cursor's `~/.cursor/skills`,
    /// Windsurf's `.windsurf/skills`) and, globally, its own folder when it
    /// installs into `~/.agents/skills`. Scans include them so those skills
    /// aren't missed.
    pub fn other_dirs(self, env: &Env, scope: &Scope) -> Vec<PathBuf> {
        let candidates: Vec<PathBuf> = match scope {
            Scope::Project(dir) => self
                .0
                .legacy_project_dirs
                .iter()
                .map(|rel| join_rel(dir, rel))
                .collect(),
            Scope::Global => self
                .0
                .global_dir
                .iter()
                .chain(self.0.legacy_global_dirs)
                .map(|g| resolve_global(env, *g))
                .collect(),
        };
        let skip = [
            Some(canonical_skills_dir(env, scope)),
            self.skills_dir(env, scope),
        ];
        let mut dirs: Vec<PathBuf> = Vec::new();
        for path in candidates {
            if !skip.contains(&Some(path.clone())) && !dirs.contains(&path) {
                dirs.push(path);
            }
        }
        dirs
    }

    /// Whether the agent appears to be installed on this machine. Project
    /// markers are only checked when `project` is given.
    pub fn is_detected(self, env: &Env, project: Option<&Path>) -> bool {
        self.0
            .detect
            .iter()
            .any(|m| marker_exists(env, project, *m))
    }

    /// The first place outside a project that [`Agent::is_detected`] looks
    /// at, to tell the user where an agent is expected.
    pub fn detect_path(self, env: &Env) -> Option<PathBuf> {
        self.0.detect.iter().find_map(|m| match *m {
            Marker::Home(rel) => Some(join_rel(env.home(), rel)),
            Marker::Config(rel) => Some(join_rel(env.config_home(), rel)),
            Marker::EnvHome { var, fallback } => Some(env_home(env, var, fallback)),
            Marker::EnvJoin { var, rel } => env.path_var(var).map(|p| join_rel(&p, rel)),
            Marker::Absolute(path) => Some(PathBuf::from(path)),
            Marker::Root(root) => Some(resolve_root(env, root)),
            Marker::EnvSet(_) | Marker::Project(_) | Marker::EveProject => None,
        })
    }
}

/// `<base>/.agents/skills` for the given scope.
pub fn canonical_skills_dir(env: &Env, scope: &Scope) -> PathBuf {
    join_rel(env.scope_base(scope), CANONICAL_SKILLS_DIR)
}

/// Every folder an agent keeps project skills in, relative to the project
/// (current and older ones), sorted. Matches the CLI's
/// `AGENT_PROJECT_SKILL_DIRS`.
pub fn project_skill_dirs() -> Vec<&'static str> {
    let mut dirs: Vec<&str> = table::AGENTS
        .iter()
        .flat_map(|a| std::iter::once(a.project_dir).chain(a.legacy_project_dirs.iter().copied()))
        .filter(|d| *d != "skills")
        .collect();
    dirs.sort_unstable();
    dirs.dedup();
    dirs
}

/// Agents that appear to be installed.
pub fn detected_agents(env: &Env, project: Option<&Path>) -> Vec<Agent> {
    Agent::all()
        .filter(|a| a.is_detected(env, project))
        .collect()
}

/// Claude Code's own folder: `$CLAUDE_CONFIG_DIR` or `~/.claude`.
pub fn claude_config_dir(env: &Env) -> PathBuf {
    env_home(env, "CLAUDE_CONFIG_DIR", ".claude")
}

/// Codex's own folder: `$CODEX_HOME` or `~/.codex`.
pub fn codex_home(env: &Env) -> PathBuf {
    env_home(env, "CODEX_HOME", ".codex")
}

fn env_home(env: &Env, var: &str, fallback: &str) -> PathBuf {
    env.path_var(var)
        .unwrap_or_else(|| join_rel(env.home(), fallback))
}

fn resolve_global(env: &Env, dir: GlobalDir) -> PathBuf {
    match dir {
        GlobalDir::Home(rel) => join_rel(env.home(), rel),
        GlobalDir::Config(rel) => join_rel(env.config_home(), rel),
        GlobalDir::EnvHome { var, fallback, rel } => join_rel(&env_home(env, var, fallback), rel),
        GlobalDir::Root(root) => resolve_root(env, root).join("skills"),
    }
}

fn resolve_root(env: &Env, root: Root) -> PathBuf {
    let home = env.home();
    match root {
        Root::OpenClaw => {
            let base = env
                .var("OPENCLAW_HOME")
                .filter(|v| !matches!(*v, "undefined" | "null"))
                .and_then(|v| expand_home(v, home))
                .unwrap_or_else(|| home.to_path_buf());
            if let Some(state) = env
                .var("OPENCLAW_STATE_DIR")
                .and_then(|v| expand_home(v, &base))
            {
                return state;
            }
            [".openclaw", ".clawdbot", ".moltbot"]
                .iter()
                .map(|d| base.join(d))
                .find(|p| p.exists())
                .unwrap_or_else(|| base.join(".openclaw"))
        }
        Root::Hermes => {
            if let Some(path) = env
                .var("HERMES_HOME")
                .and_then(|v| expand_home(&expand_vars(env, v), home))
            {
                return path;
            }
            let suffix = env.var("HERMES_DATA_DIR_SUFFIX").unwrap_or_default();
            if cfg!(windows) {
                env.path_var("LOCALAPPDATA")
                    .unwrap_or_else(|| join_rel(home, "AppData/Local"))
                    .join(format!("hermes{suffix}"))
            } else {
                home.join(format!(".hermes{suffix}"))
            }
        }
        Root::Qwen => env
            .var("QWEN_HOME")
            .and_then(|v| expand_home(v, home))
            .unwrap_or_else(|| home.join(".qwen")),
        Root::Reasonix => env.path_var("REASONIX_HOME").unwrap_or_else(|| {
            if cfg!(windows) {
                env.path_var("APPDATA")
                    .unwrap_or_else(|| join_rel(home, "AppData/Roaming"))
                    .join("reasonix")
            } else {
                home.join(".reasonix")
            }
        }),
    }
}

/// `~` or `~/...` expanded against `home`. Relative results are dropped: the
/// CLI resolves them against its working directory, which a GUI doesn't have.
fn expand_home(value: &str, home: &Path) -> Option<PathBuf> {
    let path = if value == "~" {
        home.to_path_buf()
    } else if let Some(rest) = value
        .strip_prefix("~/")
        .or_else(|| value.strip_prefix("~\\"))
    {
        rest.split(['/', '\\'])
            .filter(|c| !c.is_empty())
            .fold(home.to_path_buf(), |acc, c| acc.join(c))
    } else {
        PathBuf::from(value)
    };
    path.is_absolute().then_some(path)
}

/// `%VAR%` replaced from the environment; unknown variables stay as written.
fn expand_percent_vars(env: &Env, value: &str) -> String {
    let mut out = String::new();
    let mut rest = value;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('%') {
            Some(0) => {
                out.push('%');
                rest = after;
            }
            Some(end) => {
                let name = &after[..end];
                match env.raw_var(name) {
                    Some(v) => out.push_str(v),
                    None => out.push_str(&rest[i..i + end + 2]),
                }
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(&rest[i..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// `$VAR` and `${VAR}` (and `%VAR%` on Windows) replaced from the
/// environment, like Hermes does; unknown variables stay as written.
fn expand_vars(env: &Env, value: &str) -> String {
    let mut out = String::new();
    let mut rest = value;
    while let Some(i) = rest.find('$') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let (name, len) = if let Some(braced) = after.strip_prefix('{') {
            match braced.find('}') {
                Some(end) => (&braced[..end], end + 2),
                None => ("", 0),
            }
        } else {
            let end = after
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(after.len());
            (&after[..end], end)
        };
        match env.raw_var(name).filter(|_| !name.is_empty()) {
            Some(v) => out.push_str(v),
            None => out.push_str(&rest[i..i + 1 + len]),
        }
        rest = &rest[i + 1 + len..];
    }
    out.push_str(rest);
    if cfg!(windows) {
        out = expand_percent_vars(env, &out);
    }
    out
}

fn marker_exists(env: &Env, project: Option<&Path>, marker: Marker) -> bool {
    match marker {
        Marker::Home(rel) => join_rel(env.home(), rel).exists(),
        Marker::Config(rel) => join_rel(env.config_home(), rel).exists(),
        Marker::EnvHome { var, fallback } => env_home(env, var, fallback).exists(),
        Marker::EnvJoin { var, rel } => env
            .path_var(var)
            .is_some_and(|p| join_rel(&p, rel).exists()),
        Marker::Project(rel) => project.is_some_and(|p| join_rel(p, rel).exists()),
        Marker::Absolute(path) => Path::new(path).exists(),
        Marker::EnvSet(var) => env.var(var).is_some(),
        Marker::Root(root) => resolve_root(env, root).exists(),
        Marker::EveProject => project.is_some_and(is_eve_project),
    }
}

fn is_eve_project(project: &Path) -> bool {
    if !project.join("agent").is_dir() {
        return false;
    }
    let Ok(text) = std::fs::read_to_string(project.join("package.json")) else {
        return false;
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else {
        return false;
    };
    ["dependencies", "devDependencies"].iter().any(|k| {
        json.get(k)
            .and_then(|d| d.get("eve"))
            .is_some_and(|v| !v.is_null())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(home: &Path) -> Env {
        Env::new(home.to_path_buf(), [])
    }

    #[test]
    fn registry_matches_upstream_size_and_ids_are_unique() {
        let ids: Vec<_> = Agent::all().map(Agent::id).collect();
        assert_eq!(ids.len(), 78);
        let mut sorted = ids.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), ids.len());
    }

    #[test]
    fn detect_path_names_the_folder_detection_checks() {
        let home = Path::new("/home/u");
        let claude = Agent::by_id("claude-code").expect("claude exists");
        assert_eq!(claude.detect_path(&env(home)), Some(home.join(".claude")));
        // Every agent except project-only ones says where it's looked for.
        let missing = Agent::all()
            .filter(|a| a.id() != "universal" && a.detect_path(&env(home)).is_none())
            .count();
        assert!(missing < 5, "{missing} agents have no global marker");
    }

    #[test]
    fn universal_agents_use_canonical_dir() {
        let home = Path::new("/home/u");
        let codex = Agent::by_id("codex").expect("codex exists");
        assert!(codex.is_universal());
        assert_eq!(
            codex.skills_dir(&env(home), &Scope::Global),
            Some(home.join(".agents").join("skills"))
        );
    }

    #[test]
    fn claude_code_respects_config_dir_override() {
        let home = Path::new("/home/u");
        let custom = std::env::temp_dir().join("claude-custom");
        let e = Env::new(
            home.to_path_buf(),
            [(
                "CLAUDE_CONFIG_DIR".into(),
                custom.to_string_lossy().into_owned(),
            )],
        );
        let claude = Agent::by_id("claude-code").expect("claude-code exists");
        assert_eq!(
            claude.skills_dir(&e, &Scope::Global),
            Some(custom.join("skills"))
        );
        assert_eq!(
            claude.skills_dir(&env(home), &Scope::Global),
            Some(home.join(".claude").join("skills"))
        );
    }

    #[test]
    fn project_scope_joins_project_dir() {
        let project = Path::new("/work/app");
        let trae = Agent::by_id("trae").expect("trae exists");
        assert_eq!(
            trae.skills_dir(&env(Path::new("/h")), &Scope::Project(project.into())),
            Some(project.join(".trae").join("skills"))
        );
    }

    #[test]
    fn cursor_is_universal_but_keeps_its_old_global_dir() {
        let home = Path::new("/home/u");
        let cursor = Agent::by_id("cursor").expect("cursor exists");
        assert!(cursor.is_universal());
        assert_eq!(
            cursor.skills_dir(&env(home), &Scope::Global),
            Some(home.join(".agents").join("skills"))
        );
        assert_eq!(
            cursor.other_dirs(&env(home), &Scope::Global),
            vec![home.join(".cursor").join("skills")]
        );
    }

    #[test]
    fn some_universal_agents_keep_their_own_global_dir() {
        // Antigravity reads .agents/skills in projects but only
        // ~/.gemini/config/skills globally, so global installs link there.
        let home = Path::new("/home/u");
        let agy = Agent::by_id("antigravity").expect("antigravity exists");
        assert!(agy.is_universal());
        assert!(!agy.reads_canonical(&Scope::Global));
        assert_eq!(
            agy.skills_dir(&env(home), &Scope::Global),
            Some(join_rel(home, ".gemini/config/skills"))
        );
        let project = Path::new("/work/app");
        assert_eq!(
            agy.skills_dir(&env(home), &Scope::Project(project.into())),
            Some(join_rel(project, ".agents/skills"))
        );
    }

    #[test]
    fn old_project_dirs_are_still_listed() {
        let project = Path::new("/work/app");
        let windsurf = Agent::by_id("windsurf").expect("windsurf exists");
        assert_eq!(
            windsurf.other_dirs(&env(Path::new("/h")), &Scope::Project(project.into())),
            vec![join_rel(project, ".windsurf/skills")]
        );
    }

    #[test]
    fn some_agents_read_the_canonical_dir_only_globally() {
        // Jazz keeps .jazz/skills in projects but reads ~/.agents/skills.
        let home = Path::new("/home/u");
        let jazz = Agent::by_id("jazz").expect("jazz exists");
        assert!(!jazz.is_universal());
        assert!(jazz.reads_canonical(&Scope::Global));
        assert_eq!(
            jazz.skills_dir(&env(home), &Scope::Global),
            Some(join_rel(home, ".agents/skills"))
        );
        assert_eq!(
            jazz.other_dirs(&env(home), &Scope::Global),
            vec![join_rel(home, ".jazz/skills")]
        );
    }

    #[test]
    fn agent_homes_follow_their_variables() {
        let home = std::env::temp_dir().join("agent-homes");
        let abs = |p: &str| home.join(p).to_string_lossy().into_owned();
        let e = Env::new(
            home.clone(),
            [
                ("QWEN_HOME".into(), "~/q".into()),
                ("HERMES_HOME".into(), "${HERMES_BASE}/h".into()),
                ("HERMES_BASE".into(), abs("base")),
                ("OPENCLAW_STATE_DIR".into(), abs("claw-state")),
                ("REASONIX_HOME".into(), "relative".into()),
            ],
        );
        let dir = |id: &str| {
            Agent::by_id(id)
                .expect("agent exists")
                .skills_dir(&e, &Scope::Global)
        };
        assert_eq!(dir("hermes-agent"), Some(home.join("base/h/skills")));
        assert_eq!(dir("openclaw"), Some(home.join("claw-state/skills")));
        let qwen = Agent::by_id("qwen-code").expect("qwen exists");
        assert_eq!(
            qwen.other_dirs(&e, &Scope::Global),
            vec![home.join("q").join("skills")]
        );
        // A relative path means nothing to a GUI; the default applies.
        let reasonix = Agent::by_id("reasonix").expect("reasonix exists");
        assert_eq!(
            reasonix.detect_path(&e),
            Some(if cfg!(windows) {
                join_rel(&home, "AppData/Roaming/reasonix")
            } else {
                home.join(".reasonix")
            })
        );
    }

    #[test]
    fn unknown_variables_stay_as_written() {
        let e = Env::new(PathBuf::from("/h"), [("A".into(), "x".into())]);
        assert_eq!(expand_vars(&e, "$A/${A}/$B/${C}/$"), "x/x/$B/${C}/$");
        assert_eq!(expand_percent_vars(&e, "%A%/%B%/%%A%"), "x/%B%/%x");
    }

    #[test]
    fn astrbot_is_detected_from_its_variable() {
        let home = tempfile::tempdir().expect("tempdir");
        let astrbot = Agent::by_id("astrbot").expect("astrbot exists");
        assert!(!astrbot.is_detected(&env(home.path()), None));
        let e = Env::new(
            home.path().to_path_buf(),
            [("ASTRBOT_ROOT".into(), "anything".into())],
        );
        assert!(astrbot.is_detected(&e, None));
    }

    #[test]
    fn agents_without_global_dir_return_none() {
        let eve = Agent::by_id("eve").expect("eve exists");
        assert!(!eve.supports_global());
        assert_eq!(eve.skills_dir(&env(Path::new("/h")), &Scope::Global), None);
    }

    #[test]
    fn detection_uses_home_markers() {
        let home = tempfile::tempdir().expect("tempdir");
        let cursor = Agent::by_id("cursor").expect("cursor exists");
        assert!(!cursor.is_detected(&env(home.path()), None));
        std::fs::create_dir(home.path().join(".cursor")).expect("mkdir");
        assert!(cursor.is_detected(&env(home.path()), None));
    }
}
