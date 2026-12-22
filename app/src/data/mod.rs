//! Everything the window shows, built from `skills-core` results. Every
//! string, count and label is made here, so the views never re-derive them.

pub mod about;
pub mod actions;
pub mod app;
pub mod audits;
pub mod backups;
pub mod bundles;
pub mod detail;
pub mod explore;
pub mod groups;
pub mod health;
pub mod library;
pub mod preview;
pub mod self_update;
pub mod skillset;
pub mod source;
pub mod state;
#[cfg(test)]
pub(crate) mod testkit;
