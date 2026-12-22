//! Backups: what an operation moved or created, recorded in a manifest so
//! [`undo`](super::undo) and [`restore`](super::restore) can put it back.

use crate::agents::AgentId;
use crate::env::Env;
use crate::error::{Error, Result};
use crate::lock::write_atomic;
use crate::sanitize::sanitize_name;
use crate::stats::now_iso;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use super::restore::restorable;
use super::undo::undo_dir;
use super::util::{ensure_managed, is_plain_name, move_dir, remove_link};

/// Backups kept; older ones are pruned after each operation.
const KEEP_BACKUPS: usize = 30;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Item {
    pub(super) original: PathBuf,
    /// `dir` (moved into the backup) or `symlink` (target recorded).
    pub(super) kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) target: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) stored: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Manifest {
    pub(super) version: u32,
    pub(super) id: String,
    pub(super) action: String,
    pub(super) skill: String,
    pub(super) created_at: String,
    pub(super) items: Vec<Item>,
    /// Paths this operation created; undo removes them.
    pub(super) created: Vec<PathBuf>,
    /// The lock entry before the operation (`None` = there was none).
    pub(super) lock_before: Option<serde_json::Value>,
    pub(super) lock_touched: bool,
    pub(super) baseline_before: Option<String>,
    /// The project this operation changed; `None` = global skills. Its lock
    /// is the project's `skills-lock.json`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) project: Option<PathBuf>,
    /// The operation created the project's `skills-lock.json`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) lock_created: bool,
    /// A batch: the backups of its operations, stored in `parts/`, in the
    /// order they ran.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) parts: Vec<String>,
}

/// What an operation did, for the UI's confirmation and Undo.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub backup_id: String,
    pub skill: String,
    /// Agents that got a link to the skill.
    pub linked: Vec<AgentId>,
    /// Set when the lockfile couldn't be updated safely.
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BackupInfo {
    pub id: String,
    /// What it did. A batch of one skill says what it did to that skill.
    pub action: String,
    pub skill: String,
    pub created_at: String,
    pub size_bytes: u64,
    /// The project it belongs to; `None` = global skills.
    pub project: Option<PathBuf>,
    /// [`restore`](super::restore()) can put it back on its own.
    pub restorable: bool,
}

pub(super) struct Backup<'a> {
    pub(super) env: &'a Env,
    pub(super) dir: PathBuf,
    pub(super) m: Manifest,
}

impl<'a> Backup<'a> {
    pub(super) fn new(env: &'a Env, action: &str, skill: &str) -> Result<Self> {
        Self::new_in(env, None, action, skill)
    }

    pub(super) fn new_in(
        env: &'a Env,
        project: Option<&Path>,
        action: &str,
        skill: &str,
    ) -> Result<Self> {
        let root = backups_dir(env);
        std::fs::create_dir_all(&root).map_err(|e| Error::io(&root, e))?;
        let stamp: String = now_iso()
            .chars()
            .filter(char::is_ascii_digit)
            .take(14)
            .collect();
        let base = format!("{stamp}-{action}-{}", sanitize_name(skill));
        let mut id = base.clone();
        let mut n = 1;
        while root.join(&id).exists() {
            n += 1;
            id = format!("{base}-{n}");
        }
        let dir = root.join(&id);
        std::fs::create_dir(&dir).map_err(|e| Error::io(&dir, e))?;
        Ok(Self {
            env,
            dir,
            m: Manifest {
                version: 1,
                id,
                action: action.into(),
                skill: skill.into(),
                created_at: now_iso(),
                items: Vec::new(),
                created: Vec::new(),
                lock_before: None,
                lock_touched: false,
                baseline_before: None,
                project: project.map(Path::to_path_buf),
                lock_created: false,
                parts: Vec::new(),
            },
        })
    }

    /// Moves a skill folder or link out of the way, into the backup.
    pub(super) fn stash(&mut self, path: &Path) -> Result<()> {
        ensure_managed(self.env, self.m.project.as_deref(), path)?;
        let meta = path.symlink_metadata().map_err(|e| Error::io(path, e))?;
        if meta.file_type().is_symlink() {
            let target = std::fs::read_link(path).map_err(|e| Error::io(path, e))?;
            remove_link(path)?;
            self.m.items.push(Item {
                original: path.to_path_buf(),
                kind: "symlink".into(),
                target: Some(target),
                stored: None,
            });
        } else if meta.is_dir() {
            let stored = format!("item-{}", self.m.items.len());
            move_dir(path, &self.dir.join(&stored))?;
            self.m.items.push(Item {
                original: path.to_path_buf(),
                kind: "dir".into(),
                target: None,
                stored: Some(stored),
            });
        } else {
            return Err(Error::Parse(format!(
                "{} is not a skill folder or link",
                path.display()
            )));
        }
        self.save()
    }

    pub(super) fn created(&mut self, path: &Path) -> Result<()> {
        self.m.created.push(path.to_path_buf());
        self.save()
    }

    pub(super) fn save(&self) -> Result<()> {
        let json = serde_json::to_string_pretty(&self.m).map_err(|e| Error::Json {
            path: self.dir.join("manifest.json"),
            source: e,
        })?;
        write_atomic(&self.dir.join("manifest.json"), json.as_bytes())
    }

    pub(super) fn outcome(self, linked: Vec<AgentId>, note: Option<String>) -> Outcome {
        prune_backups(self.env);
        Outcome {
            backup_id: self.m.id,
            skill: self.m.skill,
            linked,
            note,
        }
    }

    /// Best-effort rollback after a failure part-way through.
    pub(super) fn rollback(self) {
        let _ = self.save();
        // What it made is half-done work, not something to keep.
        let _ = undo_dir(self.env, &self.dir, false);
    }
}

pub(super) fn backups_dir(env: &Env) -> PathBuf {
    env.data_dir().join("backups")
}

/// Backups, newest first. A backup's id is its folder's name; the id its
/// manifest states is only text in a file.
pub fn list_backups(env: &Env) -> Vec<BackupInfo> {
    let mut out: Vec<BackupInfo> = std::fs::read_dir(backups_dir(env))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let id = e.file_name().into_string().ok()?;
            let m = read_manifest(&e.path()).ok()?;
            Some((id, e.path(), m))
        })
        .map(|(id, dir, m)| BackupInfo {
            restorable: restorable(&m),
            id,
            action: match m.parts.as_slice() {
                [part] if is_plain_name(part) => read_manifest(&dir.join("parts").join(part))
                    .map_or(m.action, |part| part.action),
                _ => m.action,
            },
            skill: m.skill,
            created_at: m.created_at,
            size_bytes: crate::stats::dir_size(&dir),
            project: m.project,
        })
        .collect();
    out.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| b.id.cmp(&a.id))
    });
    out
}

pub(super) fn read_manifest(dir: &Path) -> Result<Manifest> {
    let path = dir.join("manifest.json");
    let text = std::fs::read_to_string(&path).map_err(|e| Error::io(&path, e))?;
    serde_json::from_str(&text).map_err(|e| Error::Json { path, source: e })
}

pub(super) fn prune_backups(env: &Env) {
    for old in list_backups(env).into_iter().skip(KEEP_BACKUPS) {
        if is_plain_name(&old.id) {
            let _ = std::fs::remove_dir_all(backups_dir(env).join(&old.id));
        }
    }
}
