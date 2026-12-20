//! Skills that come with Claude Code plugins.
//!
//! Claude Code records installed plugins in
//! `<claude dir>/plugins/installed_plugins.json` and loads the skills in each
//! plugin's `skills/` folder (plus any folders its manifest lists) when the
//! plugin is enabled in `settings.json`. These skills are in no skills folder,
//! so the normal scan never sees them.
//!
//! Read-only and blocking; run it off the UI thread.

use std::path::{Path, PathBuf};

use crate::agents::claude_config_dir;
use crate::env::Env;
use crate::projects::read_capped;
use crate::sanitize::is_within;
use crate::scan::{list_skill_dirs, ScanProblem};
use crate::skill_md::SkillMeta;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginScope {
    /// Installed for every project.
    User,
    /// Installed for one project.
    Project(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginInstall {
    pub scope: PluginScope,
    /// Turned on in that scope's `settings.json`.
    pub enabled: bool,
}

#[derive(Debug, Clone)]
pub struct PluginSkill {
    pub meta: SkillMeta,
    pub path: PathBuf,
}

#[derive(Debug, Clone)]
pub struct Plugin {
    /// `name@marketplace`, as Claude Code identifies it.
    pub id: String,
    pub name: String,
    pub marketplace: String,
    pub version: Option<String>,
    /// The folder the plugin was installed into.
    pub path: PathBuf,
    pub installs: Vec<PluginInstall>,
    pub skills: Vec<PluginSkill>,
    pub problems: Vec<ScanProblem>,
}

impl Plugin {
    /// Enabled for every project.
    pub fn enabled_everywhere(&self) -> bool {
        self.installs
            .iter()
            .any(|i| i.enabled && i.scope == PluginScope::User)
    }

    /// Projects the plugin is enabled in.
    pub fn enabled_projects(&self) -> Vec<&Path> {
        self.installs
            .iter()
            .filter(|i| i.enabled)
            .filter_map(|i| match &i.scope {
                PluginScope::Project(dir) => Some(dir.as_path()),
                PluginScope::User => None,
            })
            .collect()
    }
}

/// Installed Claude Code plugins, sorted by id. Plugins without skills are
/// included, so the caller can say so.
pub fn scan_plugins(env: &Env) -> Vec<Plugin> {
    let claude = claude_config_dir(env);
    let Some(text) = read_capped(&claude.join("plugins").join("installed_plugins.json")) else {
        return Vec::new();
    };
    let mut plugins: Vec<Plugin> = Vec::new();
    for (id, entry) in entries(&text) {
        let Some(path) = entry.install_path else {
            continue;
        };
        if !path.is_absolute() || !path.is_dir() {
            continue;
        }
        let scope = match entry.project {
            Some(dir) => PluginScope::Project(dir),
            None => PluginScope::User,
        };
        let install = PluginInstall {
            enabled: is_enabled(&claude, &scope, &id),
            scope,
        };
        // One plugin per installed folder: scopes usually share it.
        if let Some(existing) = plugins.iter_mut().find(|p| p.id == id && p.path == path) {
            if !existing.installs.contains(&install) {
                existing.installs.push(install);
            }
            continue;
        }
        let (name, marketplace) = match id.rsplit_once('@') {
            Some((n, m)) => (n.to_owned(), m.to_owned()),
            None => (id.clone(), String::new()),
        };
        let (skills, problems) = plugin_skills(&path);
        plugins.push(Plugin {
            id,
            name,
            marketplace,
            version: entry.version,
            path,
            installs: vec![install],
            skills,
            problems,
        });
    }
    plugins.sort_by(|a, b| a.id.cmp(&b.id).then_with(|| a.path.cmp(&b.path)));
    plugins
}

/// Projects named by project-scope installs in `installed_plugins.json`.
pub(crate) fn project_paths(text: &str) -> Vec<PathBuf> {
    entries(text)
        .into_iter()
        .filter_map(|(_, e)| e.project)
        .collect()
}

struct Entry {
    install_path: Option<PathBuf>,
    version: Option<String>,
    project: Option<PathBuf>,
}

/// `(plugin id, install)` pairs. Version 2 of the file keeps a list of
/// installs per plugin; version 1 kept a single object.
fn entries(text: &str) -> Vec<(String, Entry)> {
    let Ok(json) = serde_json::from_str::<serde_json::Value>(text) else {
        return Vec::new();
    };
    let Some(plugins) = json.get("plugins").and_then(|p| p.as_object()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (id, value) in plugins {
        let installs: Vec<&serde_json::Value> = match value {
            serde_json::Value::Array(list) => list.iter().collect(),
            object @ serde_json::Value::Object(_) => vec![object],
            _ => continue,
        };
        for install in installs {
            let text = |key: &str| {
                install
                    .get(key)
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
            };
            // "project" and "local" installs belong to `projectPath`.
            let project = match text("scope") {
                Some("user") | Some("managed") | None => None,
                Some(_) => text("projectPath").map(PathBuf::from),
            };
            out.push((
                id.clone(),
                Entry {
                    install_path: text("installPath").map(PathBuf::from),
                    version: text("version").map(str::to_owned),
                    project,
                },
            ));
        }
    }
    out
}

fn is_enabled(claude: &Path, scope: &PluginScope, id: &str) -> bool {
    let files = match scope {
        PluginScope::User => vec![claude.join("settings.json")],
        PluginScope::Project(dir) => vec![
            dir.join(".claude").join("settings.json"),
            dir.join(".claude").join("settings.local.json"),
        ],
    };
    files.iter().any(|file| {
        read_capped(file)
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .and_then(|json| json.get("enabledPlugins")?.get(id)?.as_bool())
            .unwrap_or(false)
    })
}

/// Skills in the plugin's `skills/` folder and in the folders its manifest
/// lists under `skills`.
fn plugin_skills(root: &Path) -> (Vec<PluginSkill>, Vec<ScanProblem>) {
    let mut dirs = vec![root.join("skills")];
    for manifest in [
        root.join(".claude-plugin").join("plugin.json"),
        root.join("plugin.json"),
    ] {
        let Some(json) = read_capped(&manifest)
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        else {
            continue;
        };
        let listed: Vec<&str> = match json.get("skills") {
            Some(serde_json::Value::String(s)) => vec![s.as_str()],
            Some(serde_json::Value::Array(list)) => {
                list.iter().filter_map(|v| v.as_str()).collect()
            }
            _ => Vec::new(),
        };
        for rel in listed {
            let dir = root.join(rel.trim_start_matches("./"));
            // A manifest must not point outside its own plugin.
            if is_within(root, &dir) && !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
        break;
    }

    let mut skills: Vec<PluginSkill> = Vec::new();
    let mut problems = Vec::new();
    for dir in dirs {
        for (meta, path) in list_skill_dirs(&dir, &mut problems) {
            if !skills.iter().any(|s| s.path == path) {
                skills.push(PluginSkill { meta, path });
            }
        }
    }
    skills.sort_by(|a, b| a.meta.name.cmp(&b.meta.name));
    (skills, problems)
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

    fn write_json(path: &Path, value: &serde_json::Value) {
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, value.to_string()).expect("write");
    }

    #[test]
    fn reads_plugins_their_skills_and_where_they_are_enabled() {
        let home = tempfile::tempdir().expect("tempdir");
        let project = tempfile::tempdir().expect("tempdir");
        let claude = home.path().join(".claude");
        let on = claude.join("plugins").join("cache").join("on");
        let off = claude.join("plugins").join("cache").join("off");
        write_skill(&on.join("skills").join("deploy"), "deploy");
        write_skill(&on.join("extra").join("audit"), "audit");
        write_json(
            &on.join(".claude-plugin").join("plugin.json"),
            &serde_json::json!({"name": "on", "skills": ["./extra", "../../outside"]}),
        );
        write_skill(&off.join("skills").join("draw"), "draw");
        std::fs::create_dir_all(off.join("skills").join("broken")).expect("mkdir");
        std::fs::write(
            off.join("skills").join("broken").join("SKILL.md"),
            "no frontmatter",
        )
        .expect("write");

        write_json(
            &claude.join("plugins").join("installed_plugins.json"),
            &serde_json::json!({
                "version": 2,
                "plugins": {
                    "on@market": [
                        {"scope": "user", "installPath": on, "version": "1.2.0"},
                        {"scope": "project", "projectPath": project.path(), "installPath": on},
                    ],
                    "off@market": [{"scope": "project", "projectPath": project.path(), "installPath": off}],
                    "gone@market": [{"scope": "user", "installPath": claude.join("nowhere")}],
                }
            }),
        );
        write_json(
            &claude.join("settings.json"),
            &serde_json::json!({"enabledPlugins": {"on@market": true, "off@market": true}}),
        );
        write_json(
            &project.path().join(".claude").join("settings.local.json"),
            &serde_json::json!({"enabledPlugins": {"on@market": true, "off@market": false}}),
        );

        let env = Env::new(home.path().to_path_buf(), []);
        let plugins = scan_plugins(&env);
        assert_eq!(plugins.len(), 2);

        let off_plugin = &plugins[0];
        assert_eq!(off_plugin.id, "off@market");
        assert!(!off_plugin.enabled_everywhere());
        assert!(off_plugin.enabled_projects().is_empty());
        assert_eq!(off_plugin.skills.len(), 1);
        assert_eq!(off_plugin.problems.len(), 1);

        let on_plugin = &plugins[1];
        assert_eq!(
            (on_plugin.name.as_str(), on_plugin.marketplace.as_str()),
            ("on", "market")
        );
        assert_eq!(on_plugin.version.as_deref(), Some("1.2.0"));
        assert!(on_plugin.enabled_everywhere());
        assert_eq!(on_plugin.enabled_projects(), vec![project.path()]);
        let names: Vec<&str> = on_plugin
            .skills
            .iter()
            .map(|s| s.meta.name.as_str())
            .collect();
        assert_eq!(names, ["audit", "deploy"]);

        assert_eq!(
            crate::projects::known_projects(&env),
            vec![project.path().to_path_buf()]
        );
    }

    #[test]
    fn missing_or_broken_registry_means_no_plugins() {
        let home = tempfile::tempdir().expect("tempdir");
        let env = Env::new(home.path().to_path_buf(), []);
        assert!(scan_plugins(&env).is_empty());
        write_json(
            &home
                .path()
                .join(".claude")
                .join("plugins")
                .join("installed_plugins.json"),
            &serde_json::json!({"plugins": "nope"}),
        );
        assert!(scan_plugins(&env).is_empty());
    }
}
