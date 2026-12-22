//! The skill detail view.

use skills_core::directory::{to_skill_slug, SITE_BASE};
use skills_core::files::{read_skill_files, DiffLineKind, FileDiff};
use skills_core::health::{pretty_path, round_k, SkillProfile};
use skills_core::manage::UpdateState;
use skills_core::markdown::{blocks, BlockKind};
use skills_core::sanitize::visible_line;
use skills_core::scan::{InstalledSkill, LinkKind};
use skills_core::security::{is_risky_line, Risk};
use skills_core::stats::{format_bytes, SkillFacts, Today};
use skills_core::Scope;

use crate::data::actions::install_agents;
use crate::data::health::FindingRow;
use crate::data::library::{display_name, SkillLinks};
use crate::data::state::{blocking, plural, AppState};

/// Everything the detail view needs from the state, gathered under the lock
/// and turned into a [`Detail`] after reading files off-thread.
struct Input {
    pub env: std::sync::Arc<skills_core::Env>,
    pub home: std::path::PathBuf,
    pub skill: InstalledSkill,
    pub facts: SkillFacts,
    pub profile: SkillProfile,
    pub findings: Vec<FindingRow>,
    pub update: Option<UpdateView>,
    pub usage: String,
}

/// The update check result as the detail view shows it.
struct UpdateView {
    pub state: UpdateState,
    pub label: String,
    pub kind: u8,
    pub summary: String,
    pub diff: Vec<DiffRow>,
}

pub struct AgentUse {
    pub id: String,
    pub name: String,
    pub how: String,
    /// It has its own link or copy, which can be taken away.
    pub removable: bool,
}

#[derive(Debug, Clone)]
pub struct DiffRow {
    /// 0 file header, 1 added, 2 removed, 3 context, 4 note
    pub kind: u8,
    pub text: String,
    /// An added line the local security scan flags.
    pub risky: bool,
}

/// SKILL.md's instructions as blocks to show.
pub fn md_blocks(body: &str) -> Vec<MdBlock> {
    blocks(body)
        .into_iter()
        .map(|b| MdBlock {
            kind: match b.kind {
                BlockKind::Heading1 => 0,
                BlockKind::Heading2 => 1,
                BlockKind::Heading3 => 2,
                BlockKind::Paragraph => 3,
                BlockKind::Bullet => 4,
                BlockKind::Code => 5,
                BlockKind::Quote => 6,
                BlockKind::Table => 7,
            },
            note: table_note(b.cut_rows, b.cut_columns),
            text: b.text,
            depth: b.depth,
            rows: b.rows,
        })
        .collect()
}

/// What a table leaves out, "" when it is whole.
fn table_note(rows: usize, columns: usize) -> String {
    let more_rows = plural(rows, "more row", "more rows");
    let more_columns = plural(columns, "more column", "more columns");
    match (rows > 0, columns > 0) {
        (true, true) => t!("{} and {} not shown.", more_rows, more_columns),
        (true, false) => t!("{} not shown.", more_rows),
        (false, true) => t!("{} not shown.", more_columns),
        (false, false) => String::new(),
    }
}

/// The longest line shown of a file or a diff.
pub const MAX_LINE_CHARS: usize = 400;

/// A diff as rows to show. `found` is what the scan says about the new
/// version, for the rules that look at a whole file.
pub fn diff_rows(diff: &FileDiff, found: &[Risk]) -> Vec<DiffRow> {
    let mut path = "";
    diff.lines
        .iter()
        .map(|l| {
            if l.kind == DiffLineKind::File {
                // "scripts/run.sh (modified)"
                path = l.text.rsplit_once(" (").map_or("", |(p, _)| p);
            }
            let risky = l.kind == DiffLineKind::Added
                && (is_risky_line(path, &l.text)
                    || found.iter().any(|r| r.file == path && r.is_line(&l.text)));
            DiffRow {
                kind: match l.kind {
                    DiffLineKind::File => 0,
                    DiffLineKind::Added => 1,
                    DiffLineKind::Removed => 2,
                    DiffLineKind::Context => 3,
                    DiffLineKind::Note => 4,
                },
                text: visible_line(&l.text, MAX_LINE_CHARS),
                risky,
            }
        })
        .collect()
}

pub struct MdBlock {
    /// 0 h1, 1 h2, 2 h3, 3 paragraph, 4 bullet, 5 code, 6 quote, 7 table
    pub kind: u8,
    pub text: String,
    pub depth: usize,
    /// A table's rows of cells, the header first.
    pub rows: Vec<Vec<String>>,
    /// Under a table: the rows and columns it leaves out, else "".
    pub note: String,
}

pub struct FileRow {
    pub path: String,
    pub size: String,
}

pub struct Detail {
    pub key: String,
    pub name: String,
    pub description: String,
    pub version: String,
    pub source: String,
    pub managed: bool,
    pub location: String,
    pub links: SkillLinks,
    pub size: String,
    pub files_count: String,
    pub active_tokens: String,
    pub startup_tokens: String,
    pub update_label: String,
    /// A newer version is published and this copy is as installed.
    pub update_available: bool,
    pub update_summary: String,
    pub can_update: bool,
    /// Installed from skills.sh, so its published copy can go into a project.
    pub can_add_to_project: bool,
    pub url: String,
    pub license: String,
    pub compatibility: String,
    pub allowed_tools: String,
    pub agents: Vec<AgentUse>,
    /// Detected agents that could get it too: id and name.
    pub more_agents: Vec<(String, String)>,
    /// How often Claude Code and Codex used it; "" when unknown.
    pub usage: String,
    pub findings: Vec<FindingRow>,
    pub diff: Vec<DiffRow>,
    pub body: Vec<MdBlock>,
    pub files: Vec<FileRow>,
}

/// The detail view of one installed skill, or `None` if it no longer exists.
pub async fn detail(state: &AppState, key: String) -> Result<Option<Detail>, String> {
    let env = state.env()?;
    let input = {
        let st = state.lock();
        let lib = &st.library;
        let Some(i) = lib.skills.iter().position(|s| s.meta.name == key) else {
            return Ok(None);
        };
        let findings = lib
            .health
            .findings
            .iter()
            .enumerate()
            .filter(|(_, f)| f.skill.as_deref() == Some(key.as_str()))
            .map(|(i, f)| FindingRow::new(i, f, String::new()))
            .collect();
        let update = st.updates.results.get(&key).map(|u| UpdateView {
            state: u.state,
            label: crate::i18n::tr(u.state.label()).to_owned(),
            kind: u.kind(),
            summary: if u.diff.is_empty() {
                String::new()
            } else {
                u.diff.summary()
            },
            diff: diff_rows(&u.diff, &[]),
        });
        Input {
            env: env.clone(),
            home: env.home().to_path_buf(),
            skill: lib.skills[i].clone(),
            facts: lib.facts.get(i).cloned().unwrap_or_default(),
            profile: lib.health.profiles.get(i).cloned().unwrap_or_default(),
            findings,
            update,
            usage: lib
                .rows
                .iter()
                .find(|r| r.key == key)
                .map(|r| r.usage.clone())
                .unwrap_or_default(),
        }
    };
    blocking(move || build(input)).await.map(Some)
}

fn build(input: Input) -> Detail {
    let Input {
        env,
        home,
        skill,
        facts,
        profile,
        findings,
        update,
        usage,
    } = input;
    let files = read_skill_files(skill.primary_path()).unwrap_or_default();

    let mut agents: Vec<AgentUse> = Vec::new();
    for i in skill.installs.iter().filter(|i| i.agent != "universal") {
        if agents.iter().any(|a| a.id == i.agent) {
            continue;
        }
        let how = match i.kind {
            LinkKind::Canonical => t!("reads the main copy"),
            LinkKind::Symlink => t!("linked to the main copy"),
            LinkKind::Copy => t!("has its own copy"),
        };
        agents.push(AgentUse {
            id: i.agent.to_owned(),
            name: display_name(i.agent).to_owned(),
            how: how.to_owned(),
            removable: i.kind != LinkKind::Canonical
                && Some(&i.path) != skill.canonical_path.as_ref(),
        });
    }
    agents.sort_by(|a, b| a.name.cmp(&b.name));
    // A link needs the main copy in ~/.agents/skills to point to.
    let more_agents = if skill.canonical_path.is_some() {
        install_agents(&env)
            .into_iter()
            .filter(|a| !a.reads_canonical(&Scope::Global))
            .filter(|a| !agents.iter().any(|u| u.id == a.id()))
            .map(|a| (a.id().to_owned(), a.display_name().to_owned()))
            .collect()
    } else {
        Vec::new()
    };

    let today = Today::now();
    let update_available = update
        .as_ref()
        .is_some_and(|u| u.state == UpdateState::UpdateAvailable);
    let (update_label, _, update_summary, diff, can_update) = match update {
        Some(u) => {
            let can = u.state != UpdateState::UpToDate;
            (u.label, u.kind, u.summary, u.diff, can)
        }
        None => {
            let note = match facts
                .updated_at
                .as_deref()
                .and_then(|d| crate::data::state::relative(today, d))
            {
                Some(r) => t!("Updated {}", r),
                None if facts.source.is_some() => t!("Not checked yet").into(),
                None => t!("Installed by hand").into(),
            };
            let label = if facts.source.is_some() {
                t!("Unchecked")
            } else {
                t!("Local")
            };
            (label.to_owned(), 3, note, Vec::new(), false)
        }
    };

    let url = facts
        .source
        .as_ref()
        .filter(|s| s.matches('/').count() == 1)
        .map(|s| format!("{SITE_BASE}/{s}/{}", to_skill_slug(&skill.meta.name)))
        .unwrap_or_default();

    let body = md_blocks(&skill.meta.body);

    let file_rows = files
        .iter()
        .map(|(p, bytes)| FileRow {
            path: p.clone(),
            size: format_bytes(bytes.len() as u64),
        })
        .collect();

    Detail {
        key: skill.meta.name.clone(),
        name: skill.meta.display_name(),
        description: skill.meta.description.clone(),
        version: skill.meta.version.clone().unwrap_or_default(),
        source: facts.source.clone().unwrap_or_else(|| t!("Local").into()),
        managed: facts.source.is_some(),
        location: pretty_path(skill.primary_path(), &home),
        links: SkillLinks::new(&skill, facts.source.as_deref()),
        size: format_bytes(facts.size_bytes),
        files_count: plural(profile.files.max(files.len()), "file", "files"),
        active_tokens: format!("~{}", round_k(profile.body_tokens)),
        startup_tokens: format!("~{}", round_k(profile.startup_tokens)),
        update_label,
        update_available,
        update_summary,
        can_update,
        can_add_to_project: facts
            .source
            .as_ref()
            .is_some_and(|s| s.matches('/').count() == 1),
        url,
        license: skill.meta.license.clone().unwrap_or_default(),
        compatibility: skill.meta.compatibility.clone().unwrap_or_default(),
        allowed_tools: skill.meta.allowed_tools.clone().unwrap_or_default(),
        agents,
        more_agents,
        usage,
        findings,
        diff,
        body,
        files: file_rows,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cut_table_says_so_and_a_whole_one_does_not() {
        let whole = md_blocks("| a | b |\n|---|---|\n| c | d |\n");
        assert!(whole[0].note.is_empty());

        let line = |cell: &str| format!("|{}\n", format!(" {cell} |").repeat(50));
        let wide = md_blocks(&format!("{}{}{}", line("h"), line("---"), line("a")));
        assert_eq!(wide[0].rows.len(), 2);
        assert!(wide[0].rows[0].len() < 50);
        assert!(wide[0].note.contains("30"));

        let long = md_blocks(&format!("| a |\n|---|\n{}", "| c |\n".repeat(5_000)));
        assert!(long[0].rows.len() < 5_000);
        assert!(!long[0].note.is_empty());
    }
}
