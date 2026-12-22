//! Skills that come with Claude Code plugins.
//!
//! Claude Code records installed plugins in
//! `<claude dir>/plugins/installed_plugins.json` and loads the skills in each
//! plugin's `skills/` folder (plus any folders its manifest lists) when the
//! plugin is enabled in `settings.json`. These skills are in no skills folder,
//! so the normal scan never sees them.
//!
//! Plugins added on claude.ai are not in that file. Claude Code copies them to
//! `<claude dir>/plugins/synced/<organization id>_<account id>/`, one folder
//! per account that ever signed in, each with a `manifest.json` naming its
//! plugins. That layout is internal to Claude Code and undocumented, so every
//! step of reading it gives up quietly. Only the signed-in account's folder
//! is read. Claude Code loads every plugin that folder's manifest names, in
//! every project, whatever the manifest's `installationPreference` says (seen
//! on 2.1.354: a session lists exactly the skills of its account's folder),
//! so a [`Plugin::synced`] plugin is installed for the user and enabled
//! unless `settings.json` turns its id off (assumed to work as for installed
//! plugins; no synced plugin was seen turned off).
//!
//! Read-only and blocking; run it off the UI thread.

use std::path::{Path, PathBuf};

use crate::agents::claude_config_dir;
use crate::env::Env;
use crate::projects::{claude_json, read_capped};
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
    /// Where it is installed and enabled. A synced plugin has one entry, for
    /// every project.
    pub installs: Vec<PluginInstall>,
    /// Copied from the signed-in claude.ai account, which is where it is
    /// managed: a folder removed here may be synced back.
    pub synced: bool,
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

/// Claude Code plugins, installed here or synced from the signed-in claude.ai
/// account, sorted by id. Plugins without skills are included, so the caller
/// can say so.
pub fn scan_plugins(env: &Env) -> Vec<Plugin> {
    let claude = claude_config_dir(env);
    let mut plugins = installed_plugins(&claude);
    plugins.extend(synced_plugins(env, &claude));
    plugins.sort_by(|a, b| a.id.cmp(&b.id).then_with(|| a.path.cmp(&b.path)));
    plugins
}

fn installed_plugins(claude: &Path) -> Vec<Plugin> {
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
            enabled: is_enabled(claude, &scope, &id),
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
            synced: false,
            skills,
            problems,
        });
    }
    plugins
}

/// The marketplace part of a synced plugin's id, as Claude Code writes it.
const SYNCED: &str = "synced";

/// Plugins Claude Code copied from the signed-in claude.ai account.
fn synced_plugins(env: &Env, claude: &Path) -> Vec<Plugin> {
    let Some(account) = synced_account_dir(env, claude) else {
        return Vec::new();
    };
    let Some(manifest) = read_capped(&account.join("manifest.json"))
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
    else {
        return Vec::new();
    };
    let Some(listed) = manifest.get("plugins").and_then(|p| p.as_array()) else {
        return Vec::new();
    };

    let mut plugins: Vec<Plugin> = Vec::new();
    for entry in listed {
        let text = |key: &str| {
            entry
                .get(key)
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
        };
        let Some(listed_name) = text("name") else {
            continue;
        };
        let generation = entry.get("generation").and_then(|v| v.as_u64());
        let Some(path) = synced_plugin_dir(&account, listed_name, generation) else {
            continue;
        };
        if plugins.iter().any(|p| p.path == path) {
            continue;
        }
        // The listed name can be an id; the plugin's own manifest has the
        // name Claude Code lists its skills under.
        let own = plugin_manifest(&path);
        let own_text = |key: &str| {
            own.as_ref()
                .and_then(|json| json.get(key)?.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        let name = own_text("name").unwrap_or_else(|| listed_name.to_owned());
        let (skills, problems) = plugin_skills(&path);
        let id = format!("{name}@{SYNCED}");
        plugins.push(Plugin {
            installs: vec![PluginInstall {
                scope: PluginScope::User,
                enabled: !is_turned_off(claude, &id),
            }],
            id,
            name,
            marketplace: text("marketplaceName").unwrap_or_default().to_owned(),
            version: own_text("version"),
            path,
            synced: true,
            skills,
            problems,
        });
    }
    plugins
}

/// The folder Claude Code syncs the signed-in account's plugins into.
fn synced_account_dir(env: &Env, claude: &Path) -> Option<PathBuf> {
    let json: serde_json::Value = serde_json::from_str(&read_capped(&claude_json(env))?).ok()?;
    let account = json.get("oauthAccount")?;
    let id = |key: &str| account.get(key)?.as_str().filter(|s| is_account_id(s));
    let folder = format!("{}_{}", id("organizationUuid")?, id("accountUuid")?);
    real_dir(claude.join("plugins").join("synced").join(folder))
}

/// Ids become a folder name, so only what a UUID is made of.
fn is_account_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

/// A synced plugin's folder: its listed name, with `~g<generation>` added
/// once it has been replaced. The name comes from a file, so it must be one
/// plain folder name directly inside the account's folder.
fn synced_plugin_dir(account: &Path, name: &str, generation: Option<u64>) -> Option<PathBuf> {
    let mut parts = Path::new(name).components();
    let plain = matches!(
        (parts.next(), parts.next()),
        (Some(std::path::Component::Normal(_)), None)
    );
    if !plain || name.contains(['/', '\\']) {
        return None;
    }
    generation
        .map(|g| format!("{name}~g{g}"))
        .into_iter()
        .chain([name.to_owned()])
        .find_map(|folder| real_dir(account.join(folder)))
}

/// `path` when it is a folder itself, not a link to one somewhere else.
fn real_dir(path: PathBuf) -> Option<PathBuf> {
    std::fs::symlink_metadata(&path)
        .is_ok_and(|meta| meta.is_dir())
        .then_some(path)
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

/// Whether the user's `settings.json` names the plugin and says `false`.
/// Synced plugins load without an entry there; that `false` stops one is
/// assumed from how installed plugins behave, not seen.
///
/// Only that file is read, like a user-scope install in `is_enabled`: a
/// project's `.claude/settings.json` or `settings.local.json` would turn it
/// off for that project alone, which `Plugin::installs` can't say (enabled
/// everywhere, or in named projects), and nobody has seen Claude Code do it
/// for a synced plugin.
fn is_turned_off(claude: &Path, id: &str) -> bool {
    read_capped(&claude.join("settings.json"))
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|json| json.get("enabledPlugins")?.get(id)?.as_bool())
        == Some(false)
}

/// The plugin's own manifest, when it has a readable one.
fn plugin_manifest(root: &Path) -> Option<serde_json::Value> {
    [
        root.join(".claude-plugin").join("plugin.json"),
        root.join("plugin.json"),
    ]
    .iter()
    .find_map(|file| serde_json::from_str(&read_capped(file)?).ok())
}

/// Skills in the plugin's `skills/` folder and in the folders its manifest
/// lists under `skills`.
fn plugin_skills(root: &Path) -> (Vec<PluginSkill>, Vec<ScanProblem>) {
    let mut dirs = vec![root.join("skills")];
    if let Some(json) = plugin_manifest(root) {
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

    const ORG: &str = "0a6f277c-d361-43b4-95b6-f25ed3168b2b";
    const ME: &str = "a94a660d-57e4-4dbc-815d-47fabd80aeec";
    const OTHER: &str = "21e006d1-2b7d-49da-95b0-4ad3ef9c6153";
    const ID_NAMED: &str = "a6190374-55ce-4171-a8be-e5528fcdd517";

    fn sign_in(home: &Path, account: &str) {
        write_json(
            &home.join(".claude.json"),
            &serde_json::json!({"oauthAccount": {"organizationUuid": ORG, "accountUuid": account}}),
        );
    }

    fn account_dir(home: &Path, account: &str) -> PathBuf {
        home.join(".claude")
            .join("plugins")
            .join("synced")
            .join(format!("{ORG}_{account}"))
    }

    /// A synced plugin folder with one skill and its own manifest.
    fn write_synced(dir: &Path, name: &str, skill: &str) {
        write_skill(&dir.join("skills").join(skill), skill);
        write_json(
            &dir.join(".claude-plugin").join("plugin.json"),
            &serde_json::json!({"name": name, "version": "1.0.0"}),
        );
    }

    fn synced(env: &Env) -> Vec<(String, Vec<String>)> {
        scan_plugins(env)
            .into_iter()
            .filter(|p| p.synced)
            .map(|p| {
                let skills = p.skills.into_iter().map(|s| s.meta.name).collect();
                (p.name, skills)
            })
            .collect()
    }

    #[test]
    fn synced_plugins_of_the_signed_in_account_are_read_under_their_real_names() {
        let home = tempfile::tempdir().expect("tempdir");
        let mine = account_dir(home.path(), ME);
        write_synced(&mine.join(ID_NAMED), "agent-protocols", "handoff");
        write_synced(&mine.join("engineering~g2"), "engineering", "standup");
        // No manifest of its own: the listed name is all there is.
        write_skill(&mine.join("commit-message/skills/commit"), "commit");
        // A folder the manifest no longer lists.
        write_synced(&mine.join("left-behind"), "left-behind", "stale");
        write_json(
            &mine.join("manifest.json"),
            &serde_json::json!({"plugins": [
                {"pluginId": "plugin_1", "name": ID_NAMED, "version": "0001",
                 "marketplaceName": "directory"},
                {"pluginId": "plugin_2", "name": "engineering", "generation": 2},
                {"pluginId": "plugin_3", "name": "commit-message"},
                {"pluginId": "plugin_3", "name": "commit-message"},
                {"pluginId": "plugin_4", "name": "not-downloaded"},
                {"pluginId": "plugin_5"},
                "nonsense",
            ]}),
        );
        // Another account on the same computer has the same plugin and more.
        let theirs = account_dir(home.path(), OTHER);
        write_synced(&theirs.join("engineering~g2"), "engineering", "standup");
        write_synced(&theirs.join("design"), "design", "critique");
        write_json(
            &theirs.join("manifest.json"),
            &serde_json::json!({"plugins": [
                {"name": "engineering", "generation": 2}, {"name": "design"},
            ]}),
        );
        sign_in(home.path(), ME);

        let env = Env::new(home.path().to_path_buf(), []);
        assert_eq!(
            synced(&env),
            [
                ("agent-protocols".to_owned(), vec!["handoff".to_owned()]),
                ("commit-message".to_owned(), vec!["commit".to_owned()]),
                ("engineering".to_owned(), vec!["standup".to_owned()]),
            ]
        );
        let plugins = scan_plugins(&env);
        let protocols = &plugins[0];
        assert_eq!(protocols.id, "agent-protocols@synced");
        assert_eq!(protocols.marketplace, "directory");
        assert_eq!(protocols.version.as_deref(), Some("1.0.0"));
        assert_eq!(protocols.path, mine.join(ID_NAMED));
        assert!(protocols.enabled_everywhere());

        sign_in(home.path(), OTHER);
        let names: Vec<String> = synced(&env).into_iter().map(|(name, _)| name).collect();
        assert_eq!(names, ["design", "engineering"]);
    }

    #[test]
    fn synced_plugins_of_the_account_are_loaded_everywhere_unless_turned_off() {
        let home = tempfile::tempdir().expect("tempdir");
        let claude = home.path().join(".claude");
        let (org, me, other) = ("0a6f277c-d361", "a94a660d-57e4", "21e006d1-2b7d");
        let mine = claude.join(format!("plugins/synced/{org}_{me}"));
        let theirs = claude.join(format!("plugins/synced/{org}_{other}"));
        write_synced(&mine.join("pwa"), "pwa", "checklist");
        write_synced(&mine.join("notes"), "notes", "recall");
        write_synced(&theirs.join("design"), "design", "critique");
        // Neither preference is a switch: both kinds load.
        write_json(
            &mine.join("manifest.json"),
            &serde_json::json!({"plugins": [
                {"name": "pwa", "installationPreference": "auto_install"},
                {"name": "notes", "installationPreference": "available"},
            ]}),
        );
        write_json(
            &theirs.join("manifest.json"),
            &serde_json::json!({"plugins": [{"name": "design"}]}),
        );
        write_json(
            &home.path().join(".claude.json"),
            &serde_json::json!({"oauthAccount": {"organizationUuid": org, "accountUuid": me}}),
        );
        let env = Env::new(home.path().to_path_buf(), []);
        let loaded = |env: &Env| -> Vec<String> {
            scan_plugins(env)
                .into_iter()
                .filter(|p| p.enabled_everywhere())
                .map(|p| p.id)
                .collect()
        };
        assert_eq!(loaded(&env), ["notes@synced", "pwa@synced"]);

        write_json(
            &claude.join("settings.json"),
            &serde_json::json!({"enabledPlugins": {"notes@synced": false}}),
        );
        assert_eq!(loaded(&env), ["pwa@synced"]);

        // A record that can't be read counts nothing and fails nothing.
        std::fs::write(mine.join("manifest.json"), "{\"plugins\": [").expect("write");
        assert!(scan_plugins(&env).is_empty());
        std::fs::remove_file(mine.join("manifest.json")).expect("remove");
        assert!(scan_plugins(&env).is_empty());
    }

    #[test]
    fn synced_plugins_follow_the_claude_config_dir() {
        let home = tempfile::tempdir().expect("tempdir");
        let config = home.path().join("profile");
        let mine = config
            .join("plugins")
            .join("synced")
            .join(format!("{ORG}_{ME}"));
        write_synced(&mine.join("design"), "design", "critique");
        write_json(
            &mine.join("manifest.json"),
            &serde_json::json!({"plugins": [{"name": "design"}]}),
        );
        sign_in(&config, ME);
        let env = Env::new(
            home.path().to_path_buf(),
            [(
                "CLAUDE_CONFIG_DIR".to_owned(),
                config.to_string_lossy().into_owned(),
            )],
        );
        assert_eq!(synced(&env).len(), 1);
    }

    #[test]
    fn a_missing_or_broken_sync_leaves_installed_plugins_alone() {
        let home = tempfile::tempdir().expect("tempdir");
        let claude = home.path().join(".claude");
        let local = claude.join("plugins").join("cache").join("local");
        write_skill(&local.join("skills").join("deploy"), "deploy");
        write_json(
            &claude.join("plugins").join("installed_plugins.json"),
            &serde_json::json!({"plugins": {"local@market": [{"scope": "user", "installPath": local}]}}),
        );
        let env = Env::new(home.path().to_path_buf(), []);
        let only_local = |what: &str| {
            let ids: Vec<String> = scan_plugins(&env).into_iter().map(|p| p.id).collect();
            assert_eq!(ids, ["local@market"], "{what}");
        };

        only_local("not signed in, nothing synced");
        let mine = account_dir(home.path(), ME);
        write_synced(&mine.join("design"), "design", "critique");
        write_json(
            &mine.join("manifest.json"),
            &serde_json::json!({"plugins": [{"name": "design"}]}),
        );
        only_local("not signed in");
        write_json(
            &home.path().join(".claude.json"),
            &serde_json::json!({"oauthAccount": {"organizationUuid": 7}}),
        );
        only_local("an account without ids");

        sign_in(home.path(), ME);
        assert_eq!(scan_plugins(&env).len(), 2, "signed in");
        std::fs::write(mine.join("manifest.json"), "{not json").expect("write");
        only_local("a manifest that isn't JSON");
        for changed in [
            serde_json::json!({"plugins": {"design": {}}}),
            serde_json::json!({"plugins": [{"name": 3}, {"title": "design"}, null]}),
            serde_json::json!([]),
        ] {
            write_json(&mine.join("manifest.json"), &changed);
            only_local("a manifest in another shape");
        }
        std::fs::remove_file(mine.join("manifest.json")).expect("remove");
        only_local("no manifest");
        sign_in(home.path(), OTHER);
        only_local("an account with no synced folder");
    }

    #[test]
    fn a_synced_manifest_cannot_lead_outside_the_accounts_folder() {
        let home = tempfile::tempdir().expect("tempdir");
        let mine = account_dir(home.path(), ME);
        let theirs = account_dir(home.path(), OTHER);
        write_synced(&theirs.join("design"), "design", "critique");
        let outside = home.path().join("outside");
        write_synced(&outside, "outside", "secret");
        write_synced(&mine.join("nested").join("inner"), "inner", "deep");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, mine.join("linked")).expect("link");

        let other_account = format!("../{ORG}_{OTHER}/design");
        let absolute = outside.to_string_lossy().into_owned();
        write_json(
            &mine.join("manifest.json"),
            &serde_json::json!({"plugins": [
                {"name": other_account}, {"name": absolute}, {"name": "../../../../outside"},
                {"name": ".."}, {"name": "."}, {"name": "nested/inner"},
                {"name": "nested\\inner"}, {"name": "linked"},
            ]}),
        );
        sign_in(home.path(), ME);
        let env = Env::new(home.path().to_path_buf(), []);
        assert!(synced(&env).is_empty());

        // Nor can the account's ids.
        write_json(
            &home.path().join(".claude.json"),
            &serde_json::json!({"oauthAccount": {
                "organizationUuid": "../synced", "accountUuid": format!("{ORG}_{OTHER}"),
            }}),
        );
        assert!(synced(&env).is_empty());
    }
}
