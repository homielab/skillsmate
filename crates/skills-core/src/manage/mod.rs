//! Changing installed skills: install, update, remove, one-click fixes, and
//! undo.
//!
//! Safety rules:
//! - Nothing is deleted outright. Anything replaced or removed is first moved
//!   into a backup under `<data dir>/backups/<id>/`, described by a
//!   `manifest.json` that [`undo`] uses to put everything back.
//! - Every path touched must sit directly inside a known skills folder (the
//!   canonical `.agents/skills` or an agent's skills folder, globally or in a
//!   project SkillsMate knows).
//! - New files are written to a temporary folder next to the target and moved
//!   into place in one rename, so agents never see a half-written skill.
//! - On failure mid-way, completed steps are rolled back from the backup.
//! - A lockfile (global `.skill-lock.json`, project `skills-lock.json`) is only
//!   written when it is safely writable (see [`crate::lock::LockState::into_writable`]); it
//!   keeps the CLI's format. One that fails to parse is never overwritten.
//!
//! Project installs match the CLI's `skills add` without `-g`: the skill goes
//! to `<project>/.agents/skills/<name>`, agents that read another folder get a
//! relative link to it, and `skills-lock.json` records it.
//!
//! Blocking; run off the UI thread.

mod backup;
mod batch;
mod edit;
mod fix;
mod install;
mod remove;
mod restore;
#[cfg(all(test, unix))]
mod testkit;
mod undo;
mod update;
mod util;
mod visibility;

pub use backup::{list_backups, BackupInfo, Outcome};
pub use batch::{batch, BatchOutcome};
pub use edit::{edit_skill_md, validate_skill_md};
pub use fix::{relink_copy, remove_broken_link, remove_broken_links};
pub use install::{create_in, install, install_from, install_in, install_local, update_in, Origin};
pub use remove::{is_last_agent, link_agent, remove, unlink_agent};
pub use restore::{delete_backup, delete_backups_before, delete_backups_older_than, restore};
pub use undo::undo;
pub use update::{compare, load_baselines, UpdateState};
pub use util::project_agents;
pub use visibility::{set_visibility, Visibility};
