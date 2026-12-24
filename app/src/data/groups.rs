//! The Projects, Plugins and Visibility pages: skills that live outside the
//! global skills folders, grouped by the project or Claude Code plugin they
//! belong to, and what Claude Code lists of all of them in a session.
//! Read-only.

use skills_core::files::{read_excluded_files, read_skill_files};
use skills_core::health::{
    check_hidden, hidden_in_project, pretty_path, round_k, startup_tokens, Finding,
};
use skills_core::listing::{
    likely_dropped, simulate, Candidate, Listing, ListingSettings, Override, Shown,
    DEFAULT_WINDOW_TOKENS,
};
use skills_core::par;
use skills_core::plugins::{scan_plugins, Plugin};
use skills_core::projects::{known_projects, scan_projects, ProjectSkills};
use skills_core::scan::InstalledSkill;
use skills_core::security::{self, Level};
use skills_core::skill_md::SkillMeta;
use skills_core::stats::{format_count, Today};
use skills_core::usage::{SkillUse, Usage};
use skills_core::Env;

use crate::data::library::display_name;
use crate::data::state::plural;

#[derive(Debug, Clone)]
pub struct GroupSkill {
    pub name: String,
    pub description: String,
    /// Who loads it, "" when the group already says so.
    pub note: String,
    /// Its folder: inside the group's own folder when it is there, else
    /// from the home folder (`~`).
    pub path: String,
    pub tokens: String,
    /// Set when the user can change how Claude Code lists this skill.
    pub control: Option<Control>,
    /// Set for a skill inside a project, which can be removed or updated.
    pub project: Option<ProjectSkill>,
}

/// A skill inside a project, as the Projects page acts on it.
#[derive(Debug, Clone)]
pub struct ProjectSkill {
    /// The project folder.
    pub dir: String,
    /// Frontmatter name.
    pub key: String,
    /// Recorded from GitHub in skills-lock.json, so skills.sh may have a
    /// newer copy.
    pub updatable: bool,
}

/// The current `skillOverrides` state of a skill: "on", "name-only" or "off".
#[derive(Debug, Clone)]
pub struct Control {
    pub skill: String,
    pub state: &'static str,
}

/// One project or plugin and its skills.
#[derive(Debug, Clone)]
pub struct SkillGroup {
    pub id: String,
    pub title: String,
    /// Where it is, or which version of what.
    pub place: String,
    /// A state worth a label, such as "Disabled"; "" otherwise.
    pub pill: String,
    /// Its skills aren't loaded anywhere right now.
    pub off: bool,
    /// The pill reports something to fix.
    pub warn: bool,
    pub summary: String,
    /// "Loaded by …" when every skill here has the same agents, so the rows
    /// don't each repeat them; "" otherwise.
    pub agents: String,
    pub skills: Vec<GroupSkill>,
    pub problems: Vec<String>,
    /// Where a change to this group's skills is saved: "global", a project
    /// folder, or "" when nothing here can be changed.
    pub scope: String,
    /// Label of the group's one-step fix; "" when there is none.
    pub bulk: String,
    /// The skills that fix would list by name only.
    pub trim: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct GroupList {
    pub groups: Vec<SkillGroup>,
    pub status: String,
    /// Number shown beside the page in the sidebar; 0 for none.
    pub badge: usize,
}

/// The three pages built from one scan.
#[derive(Debug, Clone, Default)]
pub struct Groups {
    pub projects: GroupList,
    pub plugins: GroupList,
    pub listing: GroupList,
    /// Project skills a global skill hides from Claude Code, for Health.
    pub hidden: Vec<Finding>,
}

impl GroupList {
    pub fn badge(&self) -> usize {
        self.badge
    }

    /// The skills a group's one-step fix would change.
    pub fn trim(&self, scope: &str) -> Vec<String> {
        self.groups
            .iter()
            .find(|g| g.scope == scope && !scope.is_empty())
            .map(|g| g.trim.clone())
            .unwrap_or_default()
    }
}

/// The `scope` of the group for skills outside any project.
pub const GLOBAL_SCOPE: &str = "global";

/// Blocking: scans every known project and installed plugin. `global` is the
/// result of the global scan.
pub fn scan(env: &Env, global: &[InstalledSkill], usage: &Usage, today: Today) -> Groups {
    let used = Used { usage, today };
    let known = known_projects(env).len();
    let scanned = scan_projects(env);
    let installed = scan_plugins(env);
    Groups {
        projects: projects(env, known, &scanned, &used),
        plugins: plugins(env, &installed, &used),
        listing: listing(env, global, &scanned, &installed, &used),
        hidden: check_hidden(global, &scanned, env.home()),
    }
}

/// Claude Code's and Codex's use counts and the day to count back from.
struct Used<'a> {
    pub usage: &'a Usage,
    pub today: Today,
}

impl Used<'_> {
    /// A plugin skill, which only Claude Code loads.
    fn note(&self, name: &str) -> String {
        usage_note(self.usage, name, self.today, true, false)
    }

    /// A skill installed for some agents.
    fn note_for(&self, skill: &InstalledSkill) -> String {
        let (claude, codex) = usage_agents(skill);
        usage_note(self.usage, &skill.meta.name, self.today, claude, codex)
    }
}

pub const CODEX: &str = "codex";

/// Whether Claude Code and Codex have `skill`, so their use counts apply.
pub fn usage_agents(skill: &InstalledSkill) -> (bool, bool) {
    let has = |id: &str| skill.installs.iter().any(|i| i.agent == id);
    (has(CLAUDE_CODE), has(CODEX))
}

/// "used 14 times, last 3 days ago", "used 9 times (Claude Code 6, Codex
/// 3), last today", "never used by Claude Code", or "" when no transcripts
/// of the agents that have the skill (`claude`, `codex`) were read yet.
pub fn usage_note(usage: &Usage, name: &str, today: Today, claude: bool, codex: bool) -> String {
    let mut agents: Vec<(&str, Option<&SkillUse>)> = Vec::new();
    if claude && usage.has_history() {
        agents.push(("Claude Code", usage.skills.get(name)));
    }
    if codex && usage.has_codex_history() {
        agents.push(("Codex", usage.codex.get(name)));
    }
    if agents.is_empty() {
        return String::new();
    }
    let used: Vec<(&str, &SkillUse)> = agents
        .iter()
        .filter_map(|(who, u)| u.filter(|u| u.count > 0).map(|u| (*who, u)))
        .collect();
    if used.is_empty() {
        return match agents.as_slice() {
            [(one, _)] => t!("never used by {}", one),
            [(one, _), (other, _), ..] => t!("never used by {} or {}", one, other),
            [] => String::new(),
        };
    }
    let total: u64 = used.iter().map(|(_, u)| u.count).sum();
    let times = plural(
        usize::try_from(total).unwrap_or(usize::MAX),
        "time",
        "times",
    );
    let split = match (agents.len(), used.as_slice()) {
        (1, _) => String::new(),
        (_, [(who, _)]) => t!(" by {}", who),
        (_, many) => {
            let parts: Vec<String> = many
                .iter()
                .map(|(who, u)| format!("{who} {}", u.count))
                .collect();
            format!(" ({})", parts.join(", "))
        }
    };
    let last = used.iter().filter_map(|(_, u)| u.last.as_deref()).max();
    match last.and_then(|d| crate::data::state::relative(today, d)) {
        Some(when) => t!("used {}{}, last {}", times, split, when),
        None => t!("used {}{}", times, split),
    }
}

/// How far back a skill counts as used lately, in days.
pub const UNUSED_DAYS: i64 = 30;
/// The least history "not used lately" can be judged on. Claude Code deletes
/// transcripts after 30 days, so a first scan rarely sees more than that.
const MIN_HISTORY_DAYS: i64 = 14;

/// Whether no use of `skill` was seen lately by the agents that have it and
/// keep transcripts. False when that can't be known: neither agent has it,
/// the history is too short, or it was installed (`installed`, a day) lately.
pub fn unused_lately(
    usage: &Usage,
    skill: &InstalledSkill,
    installed: Option<i64>,
    today: Today,
) -> bool {
    let recent = |day: i64| today.day() - day < UNUSED_DAYS;
    if installed.is_none_or(recent) {
        return false;
    }
    let (claude, codex) = usage_agents(skill);
    let name = skill.meta.name.as_str();
    let mut judged = false;
    for (has, since, used) in [
        (claude, &usage.since, usage.skills.get(name)),
        (codex, &usage.codex_since, usage.codex.get(name)),
    ] {
        let Some(since) = since.as_deref().filter(|_| has) else {
            continue;
        };
        if today
            .day_of(since)
            .is_none_or(|day| today.day() - day < MIN_HISTORY_DAYS)
        {
            return false;
        }
        if let Some(u) = used.filter(|u| u.count > 0) {
            // A use without a date may be a recent one.
            if u.last
                .as_deref()
                .and_then(|at| today.day_of(at))
                .is_none_or(recent)
            {
                return false;
            }
        }
        judged = true;
    }
    judged
}

/// One line per serious risk in a skill's folder, for a group's problems.
fn risk_lines(meta: &SkillMeta, dir: &std::path::Path) -> Vec<String> {
    // Not checked isn't clean.
    let Ok(files) = read_skill_files(dir) else {
        return vec![t!("{} couldn't be checked: it has too many files, is too large or can't be read. Look through its folder before you trust it.", meta.display_name())];
    };
    let mut lines = Vec::new();
    // Too much beside the skill: its own files are still checked.
    let rest = read_excluded_files(dir).unwrap_or_else(|_| {
        lines.push(t!("{}'s folder also holds files that aren't part of the skill (such as a .git or __pycache__ folder), too many or too large to check. Look through them before you trust it.", meta.display_name()));
        Default::default()
    });
    let risks = security::scan_with(&files, &rest, Some(meta));
    lines.extend(
        risks
            .into_iter()
            .filter(|r| r.rule.level() == Level::High)
            .map(|r| {
                format!(
                    "{}: {}. {}",
                    meta.display_name(),
                    crate::i18n::tr(r.rule.title()),
                    r.evidence()
                )
            }),
    );
    lines
}

fn join_note(parts: &[&str]) -> String {
    parts
        .iter()
        .filter(|p| !p.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(" · ")
}

fn skill_row(
    env: &Env,
    meta: &SkillMeta,
    dir: &std::path::Path,
    base: &std::path::Path,
    note: String,
) -> (usize, GroupSkill) {
    let tokens = startup_tokens(meta);
    let row = GroupSkill {
        name: meta.display_name(),
        description: meta.description.clone(),
        note,
        // The group's head already shows where the group is.
        path: match dir.strip_prefix(base) {
            Ok(inside) if !inside.as_os_str().is_empty() => inside.display().to_string(),
            _ => pretty_path(dir, env.home()),
        },
        tokens: t!("~{} tokens", round_k(tokens)),
        control: None,
        project: None,
    };
    (tokens, row)
}

fn startup(tokens: usize) -> String {
    t!("~{} tokens at every session start", round_k(tokens))
}

// --------------------------------------------------------------- projects

fn projects(env: &Env, known: usize, scanned: &[ProjectSkills], used: &Used) -> GroupList {
    let mut scanned: Vec<(usize, SkillGroup)> = par::map(scanned, |p| project_group(env, p, used));
    scanned.sort_by(|(an, a), (bn, b)| {
        bn.cmp(an)
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
    });
    let skills: usize = scanned.iter().map(|(n, _)| n).sum();
    let with_skills = scanned.iter().filter(|(n, _)| *n > 0).count();

    let status = if known == 0 {
        t!("No projects found. SkillsMate looks at the projects you opened in Claude Code and Codex.")
            .to_owned()
    } else if skills == 0 {
        t!(
            "No project skills in the {} you opened in Claude Code and Codex",
            plural(known, "project", "projects")
        )
    } else {
        t!(
            "{} in {} of {}",
            plural(skills, "skill", "skills"),
            with_skills,
            plural(known, "project", "projects")
        )
    };
    GroupList {
        groups: scanned.into_iter().map(|(_, g)| g).collect(),
        status,
        badge: skills,
    }
}

/// The agents that load a skill, as one line.
pub fn agent_names(skill: &InstalledSkill) -> String {
    let mut names: Vec<&str> = skill
        .installs
        .iter()
        .filter(|i| i.agent != "universal")
        .map(|i| display_name(i.agent))
        .collect();
    names.sort_unstable_by_key(|a| a.to_lowercase());
    names.dedup();
    match names.len() {
        0 => t!("Not visible to any detected agent").to_owned(),
        n if n <= 4 => names.join(" · "),
        n => t!("{} · +{} more", names[..3].join(" · "), n - 3),
    }
}

fn project_group(env: &Env, project: &ProjectSkills, used: &Used) -> (usize, SkillGroup) {
    let report = &project.report;
    let mut total = 0;
    let lock = match skills_core::lock::read_local(&project.dir) {
        Ok(skills_core::lock::LockState::Loaded(lock)) => Some(lock),
        _ => None,
    };
    // The same agents on every skill are said once, on the project.
    let agents: Vec<String> = report.skills.iter().map(agent_names).collect();
    let shared = agents
        .first()
        .filter(|first| agents.len() > 1 && agents.iter().all(|a| a == *first))
        .cloned();
    let skills: Vec<GroupSkill> = report
        .skills
        .iter()
        .zip(&agents)
        .map(|(s, agents)| {
            let usage = used.note_for(s);
            let agents = if shared.is_some() {
                ""
            } else {
                agents.as_str()
            };
            let (tokens, mut row) = skill_row(
                env,
                &s.meta,
                s.primary_path(),
                &project.dir,
                join_note(&[agents, &usage]),
            );
            total += tokens;
            let updatable = lock
                .as_ref()
                .and_then(|l| l.skills.get(&s.meta.name))
                .is_some_and(|e| e.source_type == "github" && e.source.matches('/').count() == 1);
            row.project = Some(ProjectSkill {
                dir: project.dir.display().to_string(),
                key: s.meta.name.clone(),
                updatable,
            });
            row
        })
        .collect();

    let mut problems: Vec<String> = report
        .problems
        .iter()
        .map(|p| t!("{} can't be loaded: {}", folder_name(&p.path), p.reason))
        .collect();
    for s in &report.skills {
        problems.extend(risk_lines(&s.meta, s.primary_path()));
    }
    if !report.broken_links.is_empty() {
        problems.push(t!(
            "{} to a skill that no longer exists",
            plural(report.broken_links.len(), "link points", "links point")
        ));
    }

    let summary = match skills.len() {
        0 => t!("No loadable skills").to_owned(),
        n => t!(
            "{} · {} in this project",
            plural(n, "skill", "skills"),
            startup(total)
        ),
    };
    let group = SkillGroup {
        id: project.dir.display().to_string(),
        title: folder_name(&project.dir),
        place: pretty_path(&project.dir, env.home()),
        pill: String::new(),
        off: false,
        warn: false,
        summary,
        agents: match shared {
            Some(a)
                if report
                    .skills
                    .iter()
                    .any(|s| s.installs.iter().any(|i| i.agent != "universal")) =>
            {
                t!("Loaded by {}", a)
            }
            Some(a) => a,
            None => String::new(),
        },
        skills,
        problems,
        scope: String::new(),
        bulk: String::new(),
        trim: Vec::new(),
    };
    (report.skills.len(), group)
}

pub(crate) fn folder_name(path: &std::path::Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

// ---------------------------------------------------------------- plugins

/// What is known about a plugin's skills being loaded, in the page's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Loaded {
    Enabled,
    Disabled,
}

/// A loaded plugin's skills listed under its name in at least one session.
type Counted = (Loaded, usize, usize, SkillGroup);

/// For each plugin, the plugin that takes the listing of its skill names:
/// Claude Code lists a `plugin:skill` name once, so of two loaded plugins
/// with one name the later one's same-named skills never show (the order of
/// `add_plugin_skills`: plugins enabled everywhere first, then by id).
fn hidden_by(installed: &[Plugin]) -> Vec<Option<&Plugin>> {
    let on = |p: &Plugin| p.enabled_everywhere() || !p.enabled_projects().is_empty();
    installed
        .iter()
        .enumerate()
        .map(|(i, plugin)| {
            if !on(plugin) {
                return None;
            }
            let same = |other: &&Plugin| other.name == plugin.name && on(other);
            let earlier = || installed[..i].iter().filter(same);
            let everywhere = |other: &&Plugin| other.enabled_everywhere();
            if plugin.enabled_everywhere() {
                return earlier().find(everywhere);
            }
            // Loaded in some projects only: hidden when each of them loads
            // another plugin of that name first.
            let anywhere = installed.iter().filter(same).find(everywhere);
            anywhere.or_else(|| {
                let mut first = None;
                let covered = plugin.enabled_projects().into_iter().all(|dir| {
                    let found = earlier().find(|o| o.enabled_projects().contains(&dir));
                    first = first.or(found);
                    found.is_some()
                });
                first.filter(|_| covered)
            })
        })
        .collect()
}

fn plugins(env: &Env, installed: &[Plugin], used: &Used) -> GroupList {
    let hidden_by = hidden_by(installed);
    let mut groups: Vec<Counted> = installed
        .iter()
        .zip(hidden_by)
        .filter(|(p, _)| !p.skills.is_empty() || !p.problems.is_empty())
        .map(|(p, hidden_by)| plugin_group(env, p, hidden_by, used))
        .collect();
    // Loaded plugins first, the most expensive on top.
    groups.sort_by(|(a_state, a_tokens, _, a), (b_state, b_tokens, _, b)| {
        a_state
            .cmp(b_state)
            .then_with(|| b_tokens.cmp(a_tokens))
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
    });

    let of =
        |state: Loaded| -> Vec<&Counted> { groups.iter().filter(|(s, ..)| *s == state).collect() };
    let count = |list: &[&Counted]| -> usize { list.iter().map(|(_, _, n, _)| n).sum() };
    let loaded = of(Loaded::Enabled);
    let disabled = of(Loaded::Disabled).len();
    let skills = count(&loaded);
    let tokens: usize = loaded.iter().map(|(_, t, ..)| t).sum();

    let mut status = Vec::new();
    if groups.is_empty() {
        status.push(t!("No Claude Code plugins with skills are installed").to_owned());
    } else if !loaded.is_empty() {
        status.push(t!(
            "{} from {} · {}",
            plural(skills, "skill", "skills"),
            plural(
                loaded.len(),
                "enabled Claude Code plugin",
                "enabled Claude Code plugins"
            ),
            startup(tokens)
        ));
    } else {
        status.push(t!("No enabled Claude Code plugin has skills").to_owned());
    }
    if disabled > 0 {
        status.push(t!("{} disabled", disabled));
    }
    GroupList {
        groups: groups.into_iter().map(|(.., g)| g).collect(),
        status: status.join(" · "),
        badge: skills,
    }
}

/// `hidden_by`: the loaded plugin of the same name that comes first, whose
/// skills are listed instead of this one's same-named skills.
fn plugin_group(env: &Env, plugin: &Plugin, hidden_by: Option<&Plugin>, used: &Used) -> Counted {
    let mut total = 0;
    let mut listed = 0;
    let skills: Vec<GroupSkill> = plugin
        .skills
        .iter()
        .map(|s| {
            let hidden = hidden_by
                .is_some_and(|other| other.skills.iter().any(|o| o.meta.name == s.meta.name));
            if hidden {
                // Not in any session's listing, so it costs nothing there.
                let note = t!("Not listed: another plugin with this name comes first").to_owned();
                let (_, mut row) = skill_row(env, &s.meta, &s.path, &plugin.path, note);
                row.tokens = String::new();
                return row;
            }
            let usage = used.note(&format!("{}:{}", plugin.name, s.meta.name));
            let (tokens, row) = skill_row(env, &s.meta, &s.path, &plugin.path, usage);
            total += tokens;
            listed += 1;
            row
        })
        .collect();

    let everywhere = plugin.enabled_everywhere();
    let in_projects = plugin.enabled_projects();
    let on = everywhere || !in_projects.is_empty();
    let mut count = plural(skills.len(), "skill", "skills");
    if let Some(other) = hidden_by.filter(|_| listed < skills.len()) {
        // Both plugins stay shown; this one says why it counts for less.
        let which = if other.marketplace.is_empty() {
            t!("another plugin").to_owned()
        } else {
            t!("the one from {}", other.marketplace)
        };
        count.push_str(&t!(
            ", {} not listed (Claude Code lists a name once, and {} comes first)",
            skills.len() - listed,
            which
        ));
    }
    let state = if on {
        Loaded::Enabled
    } else {
        Loaded::Disabled
    };
    let (pill, summary) = if plugin.synced {
        // Claude Code copies it from the account again, so there is nothing
        // to change here.
        let cost = if on {
            t!("{} in every project", startup(total))
        } else {
            t!("not loaded while the plugin is disabled").to_owned()
        };
        (
            t!("Synced from claude.ai").to_owned(),
            t!("{} · {} · comes from your claude.ai account. To remove it, remove it on claude.ai: a folder deleted here can be synced back.", count, cost),
        )
    } else if everywhere {
        (
            String::new(),
            t!("{} · {} in every project", count, startup(total)),
        )
    } else if let [only] = in_projects.as_slice() {
        (
            t!("One project").to_owned(),
            t!(
                "{} · {} in {}",
                count,
                startup(total),
                pretty_path(only, env.home())
            ),
        )
    } else if on {
        (
            plural(in_projects.len(), "project", "projects"),
            t!(
                "{} · {} in {}",
                count,
                startup(total),
                plural(in_projects.len(), "project", "projects")
            ),
        )
    } else {
        (
            t!("Disabled").to_owned(),
            t!("{} · not loaded while the plugin is disabled", count),
        )
    };

    let mut place = Vec::new();
    if !plugin.marketplace.is_empty() {
        place.push(plugin.marketplace.clone());
    }
    if let Some(version) = &plugin.version {
        place.push(t!("version {}", version));
    }
    place.push(pretty_path(&plugin.path, env.home()));

    let group = SkillGroup {
        id: format!("{}:{}", plugin.id, plugin.path.display()),
        title: skills_core::sanitize::sanitize_display(&plugin.name),
        place: skills_core::sanitize::sanitize_display(&place.join(" · ")),
        pill,
        off: state == Loaded::Disabled,
        warn: state == Loaded::Disabled,
        summary,
        agents: String::new(),
        skills,
        problems: plugin
            .problems
            .iter()
            .map(|p| t!("{} can't be loaded: {}", folder_name(&p.path), p.reason))
            .chain(
                plugin
                    .skills
                    .iter()
                    .flat_map(|s| risk_lines(&s.meta, &s.path)),
            )
            .collect(),
        scope: String::new(),
        bulk: String::new(),
        trim: Vec::new(),
    };
    (state, total, listed, group)
}

// ------------------------------------------------------------- visibility

/// How many skills to name in one line before counting the rest.
const MAX_CUT_NAMES: usize = 5;
pub const CLAUDE_CODE: &str = "claude-code";

/// A skill Claude Code could list, and where it comes from.
struct Listed<'a> {
    pub name: String,
    pub meta: &'a SkillMeta,
    pub dir: &'a std::path::Path,
    pub origin: String,
    pub from_plugin: bool,
}

fn claude_skills<'a>(skills: &'a [InstalledSkill], origin: &str) -> Vec<Listed<'a>> {
    skills
        .iter()
        .filter(|s| s.installs.iter().any(|i| i.agent == CLAUDE_CODE))
        .map(|s| Listed {
            name: s.meta.name.clone(),
            meta: &s.meta,
            dir: s.primary_path(),
            origin: origin.to_owned(),
            from_plugin: false,
        })
        .collect()
}

fn plugin_skills<'a>(plugin: &'a Plugin) -> impl Iterator<Item = Listed<'a>> {
    plugin.skills.iter().map(|s| Listed {
        name: format!("{}:{}", plugin.name, s.meta.name),
        meta: &s.meta,
        dir: &s.path,
        origin: t!("Plugin {}", plugin.name),
        from_plugin: true,
    })
}

/// Adds the plugins' skills. Claude Code lists a `plugin:skill` name once,
/// also when two plugins share a name (one installed here and its copy
/// synced from claude.ai, or the same plugin from two marketplaces).
fn add_plugin_skills<'a>(all: &mut Vec<Listed<'a>>, plugins: impl Iterator<Item = &'a Plugin>) {
    for listed in plugins.flat_map(plugin_skills) {
        if !all.iter().any(|a| a.from_plugin && a.name == listed.name) {
            all.push(listed);
        }
    }
}

/// What Claude Code lists in a session outside any project, and in each
/// project that adds skills or plugins of its own.
fn listing(
    env: &Env,
    global: &[InstalledSkill],
    projects: &[ProjectSkills],
    plugins: &[Plugin],
    used: &Used,
) -> GroupList {
    let mut base: Vec<Listed> = claude_skills(global, t!("Global"));
    add_plugin_skills(&mut base, plugins.iter().filter(|p| p.enabled_everywhere()));

    let mut groups = Vec::new();
    let mut over = 0;
    if !base.is_empty() {
        let (is_over, group) = listing_group(
            env,
            t!("Outside a project").to_owned(),
            t!("Global skills and plugins enabled everywhere").to_owned(),
            GLOBAL_SCOPE.to_owned(),
            &base,
            &ListingSettings::read(env, None),
            used,
        );
        over += usize::from(is_over);
        groups.push(group);
    }

    // Each project's listing is built on its own, so in parallel.
    let per_project = par::map(projects, |project| {
        let own = claude_skills(&project.report.skills, t!("This project"));
        let own_plugins: Vec<&Plugin> = plugins
            .iter()
            .filter(|p| {
                !p.enabled_everywhere() && p.enabled_projects().contains(&project.dir.as_path())
            })
            .collect();
        if own.is_empty() && own_plugins.is_empty() {
            return None;
        }
        // A personal skill wins over a project skill with the same name.
        let mut all: Vec<Listed> = base
            .iter()
            .map(|l| Listed {
                name: l.name.clone(),
                meta: l.meta,
                dir: l.dir,
                origin: l.origin.clone(),
                from_plugin: l.from_plugin,
            })
            .collect();
        for l in own {
            if !all.iter().any(|a| !a.from_plugin && a.name == l.name) {
                all.push(l);
            }
        }
        add_plugin_skills(&mut all, own_plugins.into_iter());

        let (is_over, mut group) = listing_group(
            env,
            folder_name(&project.dir),
            pretty_path(&project.dir, env.home()),
            project.dir.display().to_string(),
            &all,
            &ListingSettings::read(env, Some(&project.dir)),
            used,
        );
        // Its own skills a global one hides: shown last, at no cost.
        for hidden in hidden_in_project(global, &project.report.skills) {
            let note = t!("This project · your global skill with this name is used instead");
            let (_, mut row) = skill_row(
                env,
                &hidden.skill.meta,
                hidden.path,
                hidden.path,
                note.to_owned(),
            );
            row.tokens = t!("not listed").to_owned();
            group.skills.push(row);
        }
        Some((is_over, group))
    });
    for (is_over, group) in per_project.into_iter().flatten() {
        over += usize::from(is_over);
        groups.push(group);
    }
    // Sessions over budget first.
    groups.sort_by_key(|g| !g.warn);

    let status = if groups.is_empty() {
        t!("Claude Code has no skills to list").to_owned()
    } else if over == 0 {
        t!("Claude Code's skill listing fits its budget everywhere · estimated for a 200k-token model, without Claude Code's bundled skills").to_owned()
    } else {
        t!("Claude Code's skill listing is over budget in {} of {} · estimated for a 200k-token model, without Claude Code's bundled skills", over, plural(groups.len(), "place", "places"))
    };
    GroupList {
        groups,
        status,
        badge: over,
    }
}

/// The first few names, then how many more.
fn short_list(names: &[&str]) -> String {
    match names.len() {
        n if n > MAX_CUT_NAMES => t!(
            "{} and {} more",
            names[..MAX_CUT_NAMES].join(", "),
            n - MAX_CUT_NAMES
        ),
        _ => names.join(", "),
    }
}

fn chars(n: usize) -> String {
    t!("{} characters", format_count(n as u64))
}

fn listing_group(
    env: &Env,
    title: String,
    place: String,
    scope: String,
    listed: &[Listed],
    settings: &ListingSettings,
    used: &Used,
) -> (bool, SkillGroup) {
    let candidates: Vec<Candidate> = listed
        .iter()
        .map(|l| Candidate {
            name: l.name.clone(),
            meta: l.meta,
            from_plugin: l.from_plugin,
        })
        .collect();
    let result: Listing = simulate(&candidates, settings, DEFAULT_WINDOW_TOKENS);
    let is_over = result.over_by() > 0;

    let mut problems = Vec::new();
    if is_over {
        let large = settings.budget_chars(1_000_000);
        let fits_large = result.wanted_chars <= large;
        problems.push(t!("Over budget by {}: Claude Code drops the descriptions of at least {}, the ones you invoke least, and can no longer match them to what you ask.{}", chars(result.over_by()), plural(result.min_dropped, "skill", "skills"), if fits_large && large > result.budget_chars {
                t!(" A 1M-token model has room for {}, so it fits there.", chars(large))
            } else {
                String::new()
            }));
    }
    // With use counts, name the skills that lose their description.
    let dropped = if used.usage.has_history() {
        likely_dropped(&result, |name| used.usage.count(name))
    } else {
        Vec::new()
    };
    if !dropped.is_empty() {
        let names: Vec<&str> = dropped
            .iter()
            .map(|i| result.entries[*i].name.as_str())
            .collect();
        problems.push(t!(
            "Likely dropped, as the least used: {}",
            skills_core::sanitize::sanitize_display(&short_list(&names))
        ));
    }
    let cut: Vec<&str> = result
        .entries
        .iter()
        .filter(|e| e.shown == Shown::Cut)
        .map(|e| e.name.as_str())
        .collect();
    // A cap the user set is their choice; the default one cutting a
    // description is worth fixing at the source.
    let custom_cap = settings.max_desc_chars != skills_core::listing::DEFAULT_MAX_DESC_CHARS;
    if !cut.is_empty() && !custom_cap {
        let names = short_list(&cut);
        problems.push(t!(
            "{} cut at {}, so put the main use first: {}",
            plural(cut.len(), "description is", "descriptions are"),
            chars(settings.max_desc_chars),
            skills_core::sanitize::sanitize_display(&names)
        ));
    }

    // Over budget, the one-step fix lists by name only the skills Claude
    // Code never used: they stay usable and stop taking room. Plugin skills
    // can't be changed this way.
    let trim: Vec<String> = if is_over && used.usage.has_history() {
        result
            .entries
            .iter()
            .zip(listed)
            .filter(|(e, l)| !l.from_plugin && e.desc_chars > 0 && used.usage.count(&e.name) == 0)
            .map(|(e, _)| e.name.clone())
            .collect()
    } else {
        Vec::new()
    };

    // Largest entries first.
    let mut order: Vec<usize> = (0..result.entries.len()).collect();
    order.sort_by(|a, b| result.entries[*b].chars.cmp(&result.entries[*a].chars));
    let skills: Vec<GroupSkill> = order
        .into_iter()
        .map(|i| {
            let (entry, source) = (&result.entries[i], &listed[i]);
            let by_frontmatter = source.meta.model_invocation_disabled;
            let state = match entry.shown {
                Shown::Full if dropped.contains(&i) => t!(" · description likely dropped"),
                Shown::Full => "",
                Shown::Cut => t!(" · description cut"),
                Shown::NameOnly => t!(" · name only"),
                Shown::Hidden if by_frontmatter => {
                    t!(" · hidden from Claude by its own SKILL.md, you can still run it yourself")
                }
                Shown::Hidden => t!(" · hidden from Claude"),
            };
            let control = (!source.from_plugin && !by_frontmatter).then(|| Control {
                skill: entry.name.clone(),
                state: match settings.state(&entry.name) {
                    Override::On => "on",
                    Override::NameOnly => "name-only",
                    Override::Hidden => "off",
                },
            });
            GroupSkill {
                name: skills_core::sanitize::sanitize_display(&entry.name),
                description: source.meta.description.clone(),
                note: join_note(&[
                    &format!("{}{state}", source.origin),
                    &used.note(&entry.name),
                ]),
                path: pretty_path(source.dir, env.home()),
                tokens: match entry.shown {
                    Shown::Hidden => t!("not listed").to_owned(),
                    _ => chars(entry.chars),
                },
                control,
                project: None,
            }
        })
        .collect();

    let listed_count = result.listed();
    let mut summary = t!(
        "{} listed · {} of {}",
        plural(listed_count, "skill", "skills"),
        format_count(result.wanted_chars as u64),
        chars(result.budget_chars)
    );
    if !cut.is_empty() && custom_cap {
        summary.push_str(&t!(
            " · {} cut at your limit of {}",
            plural(cut.len(), "description", "descriptions"),
            chars(settings.max_desc_chars)
        ));
    }
    let group = SkillGroup {
        id: format!("listing:{place}"),
        title,
        place,
        pill: if is_over {
            t!("Over budget").to_owned()
        } else {
            String::new()
        },
        off: false,
        warn: is_over,
        summary,
        agents: String::new(),
        skills,
        problems,
        scope,
        bulk: match trim.len() {
            0 => String::new(),
            n => t!(
                "List {} by name only",
                plural(n, "unused skill", "unused skills")
            ),
        },
        trim,
    };
    (is_over, group)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::testkit::{self, LOCAL, MANAGED, PLUGIN_SKILL, PROJECT_SKILL};
    use skills_core::scan::scan_scope;
    use skills_core::usage::SkillUse;
    use skills_core::Scope;

    const DAY: i64 = 20_000;
    const TODAY: Today = Today::utc(DAY);

    fn groups(home: &tempfile::TempDir, usage: &Usage) -> Groups {
        let env = testkit::env(home);
        let global = scan_scope(&env, &Scope::Global).skills;
        scan(&env, &global, usage, TODAY)
    }

    /// Claude Code transcripts were read; `used` are the skills in them.
    fn claude_history(used: &[(&str, u64)]) -> Usage {
        let mut usage = Usage::default();
        usage.since = Some("2024-01-01T00:00:00Z".to_owned());
        for (name, count) in used {
            usage.skills.insert(
                (*name).to_owned(),
                SkillUse {
                    count: *count,
                    last: None,
                },
            );
        }
        usage
    }

    #[test]
    fn projects_and_plugins_show_their_skills() {
        let home = testkit::home();
        let g = groups(&home, &Usage::default());

        assert_eq!(g.projects.badge(), 1);
        let [project] = g.projects.groups.as_slice() else {
            panic!("one project, got {}", g.projects.groups.len());
        };
        let [skill] = project.skills.as_slice() else {
            panic!("one project skill");
        };
        let on = skill.project.as_ref().expect("a project skill");
        assert_eq!(on.key, PROJECT_SKILL);
        assert_eq!(
            std::path::Path::new(&on.dir),
            testkit::project(&home).as_path()
        );
        assert!(!on.updatable, "no skills-lock.json, so nothing to update");
        assert!(!project.off && project.problems.is_empty());

        let [plugin] = g.plugins.groups.as_slice() else {
            panic!("one plugin, got {}", g.plugins.groups.len());
        };
        assert!(!plugin.off, "enabled in settings.json");
        assert_eq!(plugin.skills.len(), 1);
        assert!(plugin.skills[0].name.contains(PLUGIN_SKILL));
        assert!(plugin.skills[0].control.is_none() && plugin.skills[0].project.is_none());
    }

    #[test]
    fn a_plugin_synced_from_claude_ai_is_shown_as_such_and_cant_be_changed() {
        let home = testkit::home();
        let (org, account) = ("0a6f277c-d361", "a94a660d-57e4");
        let folder = home
            .path()
            .join(format!(".claude/plugins/synced/{org}_{account}"));
        let id_named = "a6190374-55ce-4171-a8be-e5528fcdd517";
        testkit::write_skill(
            &folder.join(id_named).join("skills/handoff"),
            "handoff",
            &testkit::describe("handoff"),
        );
        testkit::write(
            &folder.join(id_named).join(".claude-plugin/plugin.json"),
            r#"{"name": "agent-protocols"}"#,
        );
        testkit::write(
            &folder.join("manifest.json"),
            &format!(
                r#"{{"plugins": [{{"name": "{id_named}", "marketplaceName": "directory"}}]}}"#
            ),
        );
        // Signed in, next to the projects the fixture already knows.
        let claude_json = home.path().join(".claude.json");
        let known = std::fs::read_to_string(&claude_json).expect("read");
        let signed_in = known.replacen(
            '{',
            &format!(
                r#"{{"oauthAccount": {{"organizationUuid": "{org}", "accountUuid": "{account}"}}, "#
            ),
            1,
        );
        testkit::write(&claude_json, &signed_in);
        let before = groups(&testkit::home(), &Usage::default());
        let g = groups(&home, &Usage::default());

        assert_eq!(g.plugins.groups.len(), before.plugins.groups.len() + 1);
        let synced = g
            .plugins
            .groups
            .iter()
            .find(|p| p.title == "agent-protocols")
            .expect("the synced plugin");
        assert!(synced.pill.contains("claude.ai") && synced.summary.contains("claude.ai"));
        assert!(synced.place.contains("directory"));
        // Loaded, and nothing to act on.
        assert!(!synced.off && !synced.warn);
        assert!(synced.scope.is_empty() && synced.bulk.is_empty() && synced.trim.is_empty());
        let [skill] = synced.skills.as_slice() else {
            panic!("one synced skill");
        };
        assert!(skill.control.is_none() && skill.project.is_none());
        assert_eq!(g.plugins.badge(), before.plugins.badge() + 1);
        // Claude Code loads it in every project, so every list has it once.
        assert_eq!(g.listing.groups.len(), before.listing.groups.len());
        for (list, was) in g.listing.groups.iter().zip(&before.listing.groups) {
            let listed = |l: &SkillGroup| {
                l.skills
                    .iter()
                    .filter(|s| s.name == "agent-protocols:handoff")
                    .count()
            };
            assert_eq!((listed(list), listed(was)), (1, 0));
            assert_eq!(list.skills.len(), was.skills.len() + 1);
        }
    }

    #[test]
    fn a_synced_plugin_turned_off_or_doubling_an_installed_one_adds_nothing() {
        let home = testkit::home();
        let (org, account) = ("0a6f277c-d361", "a94a660d-57e4");
        let folder = home
            .path()
            .join(format!(".claude/plugins/synced/{org}_{account}"));
        for name in ["notes", "twin"] {
            testkit::write_skill(
                &folder.join(name).join("skills/recall"),
                "recall",
                &testkit::describe("recall"),
            );
        }
        testkit::write(
            &folder.join("manifest.json"),
            r#"{"plugins": [{"name": "notes"}, {"name": "twin"}]}"#,
        );
        let claude_json = home.path().join(".claude.json");
        let known = std::fs::read_to_string(&claude_json).expect("read");
        let signed_in = known.replacen(
            '{',
            &format!(
                r#"{{"oauthAccount": {{"organizationUuid": "{org}", "accountUuid": "{account}"}}, "#
            ),
            1,
        );
        testkit::write(&claude_json, &signed_in);
        let names = |home: &tempfile::TempDir| -> Vec<String> {
            groups(home, &Usage::default()).listing.groups[0]
                .skills
                .iter()
                .map(|s| s.name.clone())
                .collect()
        };
        let both = names(&home);
        assert!(both.contains(&"notes:recall".to_owned()));
        assert!(both.contains(&"twin:recall".to_owned()));

        // Two plugins that list the same name: Claude Code shows it once.
        testkit::write(
            &folder.join("twin/.claude-plugin/plugin.json"),
            r#"{"name": "notes"}"#,
        );
        let once = names(&home);
        assert_eq!(once.len(), both.len() - 1);
        assert_eq!(once.iter().filter(|n| *n == "notes:recall").count(), 1);
        // The Plugins page counts what Visibility lists; both are shown, and
        // the one left out says so.
        let g = groups(&home, &Usage::default());
        let from_plugins = |g: &Groups| -> usize {
            let names = g.listing.groups[0].skills.iter();
            names.filter(|s| s.name.contains(':')).count()
        };
        assert_eq!(g.plugins.badge, from_plugins(&g));
        let twins: Vec<&SkillGroup> = g
            .plugins
            .groups
            .iter()
            .filter(|p| p.title == "notes")
            .collect();
        assert_eq!(twins.len(), 2);
        let said = |p: &&&SkillGroup| p.summary.contains("not listed");
        assert_eq!(twins.iter().filter(said).count(), 1);

        // Turned off in settings.json: not loaded, so not listed.
        testkit::write(
            &home.path().join(".claude/settings.json"),
            r#"{"enabledPlugins": {"art@market": true, "notes@synced": false, "twin@synced": false}}"#,
        );
        let g = groups(&home, &Usage::default());
        assert_eq!(g.listing.groups[0].skills.len(), both.len() - 2);
        assert!(g.plugins.status.contains("disabled"));
    }

    #[test]
    fn a_project_skill_that_cant_be_read_is_not_shown_as_clean() {
        let home = testkit::home();
        let clean = groups(&home, &Usage::default());
        assert!(clean.projects.groups[0].problems.is_empty());
        let deep = testkit::project(&home)
            .join(".claude/skills")
            .join(PROJECT_SKILL)
            .join("d/".repeat(13));
        std::fs::create_dir_all(deep).expect("deep folder");
        let g = groups(&home, &Usage::default());
        assert_eq!(g.projects.groups[0].problems.len(), 1);
        assert!(g.projects.groups[0].problems[0].contains(PROJECT_SKILL));
    }

    #[test]
    fn listing_within_budget_has_a_group_per_place() {
        let home = testkit::home();
        let g = groups(&home, &Usage::default());
        let list = &g.listing;
        assert_eq!(list.badge(), 0);
        assert!(list.groups.iter().all(|g| !g.warn && g.trim.is_empty()));

        let global = list
            .groups
            .iter()
            .find(|g| g.scope == GLOBAL_SCOPE)
            .expect("the global listing");
        // Global skills and the plugin's; only the first can be changed.
        assert_eq!(global.skills.len(), MANAGED.len() + 2);
        let controls: Vec<&Control> = global
            .skills
            .iter()
            .filter_map(|s| s.control.as_ref())
            .collect();
        let mut names: Vec<&str> = controls.iter().map(|c| c.skill.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, [MANAGED[0], LOCAL, MANAGED[1]]);
        assert!(controls.iter().all(|c| c.state == "on"));

        // The project's session lists its own skill on top of those.
        let scope = testkit::project(&home).display().to_string();
        let project = list
            .groups
            .iter()
            .find(|g| g.scope == scope)
            .expect("the project's listing");
        assert_eq!(project.skills.len(), global.skills.len() + 1);
        assert!(list.trim(&scope).is_empty());
    }

    #[test]
    fn a_project_skill_hidden_by_a_global_one_is_shown_as_not_listed() {
        let home = testkit::home();
        let scope = testkit::project(&home).display().to_string();
        let project_listing = || {
            let g = groups(&home, &Usage::default());
            let group = g.listing.groups.into_iter().find(|g| g.scope == scope);
            (group.expect("the project's listing"), g.hidden)
        };
        let (before, hidden) = project_listing();
        assert!(hidden.is_empty());

        let own = testkit::project(&home).join(".claude/skills").join(LOCAL);
        testkit::write_skill(&own, LOCAL, "The project's own notes, for its releases.");
        let (after, hidden) = project_listing();
        assert_eq!(after.summary, before.summary, "it costs nothing");
        assert_eq!(after.skills.len(), before.skills.len() + 1);
        let row = after.skills.last().expect("rows");
        assert_eq!(row.name, LOCAL);
        assert_eq!(row.tokens, t!("not listed"));
        assert!(
            row.control.is_none(),
            "a change would act on the global one"
        );
        let [finding] = hidden.as_slice() else {
            panic!("one finding, got {}", hidden.len());
        };
        assert_eq!(finding.skill.as_deref(), Some(LOCAL));

        // Health has it too.
        let st = testkit::scanned(&home);
        assert!(st.lock().library.health.findings.contains(finding));
    }

    #[test]
    fn listing_over_budget_offers_to_trim_unused_skills() {
        let home = testkit::crowded_home();
        let total = std::fs::read_dir(testkit::claude_skills(&home))
            .expect("skills")
            .count();

        // Without use counts there's nothing to base a fix on.
        let blind = groups(&home, &Usage::default());
        assert_eq!(blind.listing.badge(), 1);
        let group = &blind.listing.groups[0];
        assert!(group.warn && !group.pill.is_empty() && !group.problems.is_empty());
        assert_eq!(group.skills.len(), total);
        assert!(group.trim.is_empty() && group.bulk.is_empty());

        // With them, the fix is every skill Claude Code never used.
        let used = "skill-00";
        let counted = groups(&home, &claude_history(&[(used, 7)]));
        let group = &counted.listing.groups[0];
        assert_eq!(group.trim.len(), total - 1);
        assert!(!group.trim.iter().any(|name| name == used));
        assert!(!group.bulk.is_empty());
        assert_eq!(counted.listing.trim(GLOBAL_SCOPE), group.trim);
        assert!(counted.listing.trim("").is_empty());

        // Listed by name only, they fit again.
        let overrides: Vec<String> = group
            .trim
            .iter()
            .map(|name| format!(r#""{name}": "name-only""#))
            .collect();
        std::fs::write(
            skills_core::listing::overrides_file(&testkit::env(&home), None),
            format!(r#"{{"skillOverrides": {{{}}}}}"#, overrides.join(", ")),
        )
        .expect("settings");
        let fixed = groups(&home, &claude_history(&[(used, 7)]));
        assert_eq!(fixed.listing.badge(), 0);
        let group = &fixed.listing.groups[0];
        assert!(!group.warn && group.trim.is_empty());
        let named = group
            .skills
            .iter()
            .filter(|s| s.control.as_ref().is_some_and(|c| c.state == "name-only"))
            .count();
        assert_eq!(named, total - 1);
    }

    #[test]
    fn usage_note_names_who_used_a_skill_and_how_often() {
        let none = Usage::default();
        assert!(usage_note(&none, "pdf", TODAY, true, true).is_empty());

        let claude = claude_history(&[("pdf", 14)]);
        // Not Claude Code's skill: its transcripts say nothing about it.
        assert!(usage_note(&claude, "pdf", TODAY, false, true).is_empty());
        let used = usage_note(&claude, "pdf", TODAY, true, false);
        assert!(used.contains("14"), "{used}");
        let never = usage_note(&claude, "docx", TODAY, true, false);
        assert!(!never.is_empty() && never != used && !never.contains("14"));

        // Both agents read: each count is named.
        let mut both = claude_history(&[("pdf", 6)]);
        both.codex_since = both.since.clone();
        both.codex.insert(
            "pdf".to_owned(),
            SkillUse {
                count: 3,
                last: None,
            },
        );
        let split = usage_note(&both, "pdf", TODAY, true, true);
        for part in ["9", "6", "3", "Claude Code", "Codex"] {
            assert!(split.contains(part), "{split}");
        }
        // Only what the skill's agents did counts.
        let one = usage_note(&both, "pdf", TODAY, false, true);
        assert!(one.contains('3') && !one.contains('6'), "{one}");
    }

    #[test]
    fn unused_needs_enough_history_and_an_old_install() {
        let home = testkit::home();
        let skills = scan_scope(&testkit::env(&home), &Scope::Global).skills;
        let skill = &skills[0];
        let day = |days_ago: i64| {
            let secs = u64::try_from(DAY - days_ago).expect("day") * 86_400;
            Some(skills_core::stats::iso_from_unix(secs))
        };
        let old = Some(DAY - 90);
        let usage = |since: i64, last: Option<i64>| {
            let mut u = Usage::default();
            u.since = day(since);
            if let Some(last) = last {
                u.skills.insert(
                    skill.meta.name.clone(),
                    SkillUse {
                        count: 1,
                        last: day(last),
                    },
                );
            }
            u
        };
        assert!(unused_lately(&usage(60, None), skill, old, TODAY));
        assert!(unused_lately(&usage(60, Some(45)), skill, old, TODAY));

        assert!(!unused_lately(&usage(60, Some(3)), skill, old, TODAY));
        assert!(!unused_lately(&usage(5, None), skill, old, TODAY), "short");
        assert!(!unused_lately(
            &usage(60, None),
            skill,
            Some(DAY - 2),
            TODAY
        ));
        assert!(!unused_lately(&usage(60, None), skill, None, TODAY));
        assert!(!unused_lately(&Usage::default(), skill, old, TODAY));
    }

    #[test]
    fn lines_shorten_long_lists() {
        let names: Vec<String> = (0..MAX_CUT_NAMES + 2).map(|i| format!("s{i}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let short = short_list(&names);
        assert!(short.contains(names[0]) && !short.contains(names[MAX_CUT_NAMES]));
        assert!(short.contains('2'), "{short}");
        assert_eq!(
            short_list(&names[..2]),
            format!("{}, {}", names[0], names[1])
        );
    }
}
