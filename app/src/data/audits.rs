//! Security audits for installed skills, from skills.sh's audit partners.
//!
//! Checking is an explicit user action because it sends the names and sources
//! of installed skills to skills.sh.

use std::sync::Arc;

use skills_core::directory::{AuditStatus, DirectoryClient, SkillAudit, SITE_BASE};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::data::library::{Attention, AuditTarget, Overview, Topic};
use crate::data::state::{plural, AppState};

/// Parallel requests to skills.sh while checking.
const CONCURRENCY: usize = 4;

enum Outcome {
    Local,
    NotAudited,
    Failed(String),
    Audited(SkillAudit),
}

pub struct AuditRow {
    pub name: String,
    pub source: String,
    /// Status mark kind.
    pub kind: u8,
    pub label: String,
    pub detail: String,
    pub url: String,
}

pub struct AuditsView {
    pub rows: Vec<AuditRow>,
    pub status: String,
    pub flagged: usize,
    /// The Overview, with the audit result in its "Needs attention" list.
    pub overview: Overview,
}

pub async fn check_audits(state: &AppState) -> Result<AuditsView, String> {
    let client = state.directory()?;
    let targets = state.lock().library.audit_targets.clone();
    let results = fetch_all(client, targets).await;

    let mut rows: Vec<(u8, AuditRow)> = results.iter().map(|(t, o)| row(t, o)).collect();
    rows.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));

    let count = |k: u8| rows.iter().filter(|(_, r)| r.kind == k).count();
    let (passed, warned, failed) = (count(0), count(1), count(2));
    let local = results
        .iter()
        .filter(|(_, o)| matches!(o, Outcome::Local))
        .count();
    let unknown = rows.len() - passed - warned - failed - local;

    let mut parts = vec![t!("{} passed", passed)];
    if warned > 0 {
        parts.push(plural(warned, "warning", "warnings"));
    }
    if failed > 0 {
        parts.push(t!("{} failed", failed));
    }
    if unknown > 0 {
        parts.push(t!("{} not audited", unknown));
    }
    if local > 0 {
        parts.push(t!("{} local", local));
    }

    // Surface the result on the Overview too.
    let mut st = state.lock();
    let attention = &mut st.library.overview.attention;
    attention.retain(|a| a.topic != Topic::Audit);
    let flagged = warned + failed;
    if flagged > 0 {
        attention.insert(
            0,
            Attention {
                text: t!(
                    "Security audit: {} flagged by skills.sh auditors.",
                    plural(flagged, "skill", "skills")
                ),
                kind: if failed > 0 { 2 } else { 1 },
                topic: Topic::Audit,
            },
        );
        attention.retain(|a| a.topic != Topic::AllClear);
    } else if passed > 0 {
        attention.push(Attention {
            text: t!(
                "Security audit: {} passed.",
                plural(passed, "skill", "skills")
            ),
            kind: 0,
            topic: Topic::Audit,
        });
    }

    Ok(AuditsView {
        rows: rows.into_iter().map(|(_, r)| r).collect(),
        status: parts.join(" · "),
        flagged,
        overview: st.library.overview.clone(),
    })
}

async fn ask(client: &DirectoryClient, source: &str, slug: &str) -> Outcome {
    match client.audit(source, slug).await {
        Ok(Some(audit)) => Outcome::Audited(audit),
        Ok(None) => Outcome::NotAudited,
        Err(e) => Outcome::Failed(e.to_string()),
    }
}

/// The audit of one skill, installed or not.
pub async fn one(client: &DirectoryClient, source: String, slug: String) -> AuditRow {
    let outcome = ask(client, &source, &slug).await;
    let target = AuditTarget {
        name: slug.clone(),
        source: Some(source),
        slug,
    };
    row(&target, &outcome).1
}

async fn fetch_all(
    client: DirectoryClient,
    targets: Vec<AuditTarget>,
) -> Vec<(AuditTarget, Outcome)> {
    let permits = Arc::new(Semaphore::new(CONCURRENCY));
    let mut set = JoinSet::new();
    for (i, target) in targets.into_iter().enumerate() {
        let client = client.clone();
        let permits = Arc::clone(&permits);
        set.spawn(async move {
            let outcome = match &target.source {
                None => Outcome::Local,
                Some(source) => {
                    let _permit = permits.acquire().await;
                    ask(&client, source, &target.slug).await
                }
            };
            (i, target, outcome)
        });
    }
    let mut out = Vec::new();
    while let Some(joined) = set.join_next().await {
        if let Ok(result) = joined {
            out.push(result);
        }
    }
    out.sort_by_key(|(i, _, _)| *i);
    out.into_iter().map(|(_, t, o)| (t, o)).collect()
}

/// A row plus its sort rank: failures first, then warnings, unknowns, passes,
/// and local skills last.
fn row(t: &AuditTarget, outcome: &Outcome) -> (u8, AuditRow) {
    let url = t
        .source
        .as_ref()
        .map(|s| format!("{SITE_BASE}/{s}/{}", t.slug))
        .unwrap_or_default();
    let (rank, kind, label, detail) = match outcome {
        Outcome::Local => (
            4,
            3,
            t!("Local").to_owned(),
            t!("Not installed from skills.sh, so there's no public audit.").to_owned(),
        ),
        Outcome::NotAudited => (2, 3, t!("Not audited yet").to_owned(), String::new()),
        Outcome::Failed(e) => (2, 3, t!("Couldn't check").to_owned(), e.clone()),
        Outcome::Audited(audit) => {
            let findings: Vec<String> = audit
                .findings()
                .iter()
                .map(|f| format!("{}: {}", f.provider, f.summary))
                .collect();
            match audit.overall() {
                AuditStatus::Fail => (0, 2, t!("Failed").to_owned(), findings.join("\n")),
                AuditStatus::Warn => (1, 1, t!("Warning").to_owned(), findings.join("\n")),
                AuditStatus::Pass => (
                    3,
                    0,
                    t!("Passed").to_owned(),
                    t!(
                        "{}, no issues",
                        plural(audit.entries.len(), "auditor", "auditors")
                    ),
                ),
                AuditStatus::Unknown => (2, 3, t!("Unknown").to_owned(), findings.join("\n")),
            }
        }
    };
    (
        rank,
        AuditRow {
            name: t.name.clone(),
            source: t.source.clone().unwrap_or_else(|| t!("Local").into()),
            kind,
            label,
            detail,
            url,
        },
    )
}
