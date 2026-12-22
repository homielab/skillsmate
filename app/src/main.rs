// Hide the console window on Windows release builds.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

//! SkillsMate desktop app: a GPUI window around `skills-core`.
//!
//! `data` builds everything the window shows; `ui` only renders it and keeps
//! view state. Filesystem and network work runs on a Tokio runtime
//! (`runtime`), so the window never blocks.

// GPUI macros name their crate `gpui`; it comes through gpui-kit.
extern crate gpui_kit as gpui;

#[macro_use]
mod i18n;
mod data;
#[cfg(all(target_os = "macos", feature = "app-store"))]
mod home_access;
mod runtime;
mod ui;

use skills_core::Env;

fn main() {
    let env = initial_env();
    i18n::init(env.as_ref());
    ui::run(data::state::AppState::new(env));
}

// ---- Home folder: the user's own, except in the sandboxed App Store build.

/// The environment to start with, or `None` when the user must grant access
/// to their home folder first.
#[cfg(not(all(target_os = "macos", feature = "app-store")))]
fn initial_env() -> Option<Env> {
    match system_env() {
        Ok(env) => Some(env),
        Err(e) => {
            eprintln!("skillsmate: {e}");
            None
        }
    }
}

#[cfg(not(all(target_os = "macos", feature = "app-store")))]
pub(crate) fn access_home() -> String {
    String::new()
}

#[cfg(not(all(target_os = "macos", feature = "app-store")))]
pub(crate) fn choose_home() -> Result<Env, String> {
    system_env().map_err(|e| t!("Couldn't find your home folder: {}", e))
}

#[cfg(not(any(feature = "app-store", feature = "ms-store")))]
fn system_env() -> skills_core::Result<Env> {
    Env::from_system()
}

/// Microsoft Store build: Windows keeps what a Store app creates under
/// AppData in a folder only that app sees and deletes it with the app, so
/// backups go to `~/.skillsmate`, which stays.
#[cfg(all(feature = "ms-store", not(feature = "app-store")))]
fn system_env() -> skills_core::Result<Env> {
    let env = Env::from_system()?;
    let dir = env.home().join(".skillsmate");
    Ok(env.or_data_dir(dir))
}

/// Sandboxed build: restores the home folder access granted earlier.
/// SkillsMate's own data stays in its container.
#[cfg(all(target_os = "macos", feature = "app-store"))]
fn initial_env() -> Option<Env> {
    // Not sandboxed (e.g. `cargo run --features app-store`): nothing to grant.
    if std::env::var_os("APP_SANDBOX_CONTAINER_ID").is_none() {
        return Env::from_system().ok();
    }
    home_access::restore().map(sandbox_env)
}

#[cfg(all(target_os = "macos", feature = "app-store"))]
fn sandbox_env(home: std::path::PathBuf) -> Env {
    let mut vars: Vec<(String, String)> = std::env::vars().collect();
    if let Some(dir) = home_access::container_data_dir() {
        vars.push((
            "SKILLSMATE_DATA_DIR".into(),
            dir.to_string_lossy().into_owned(),
        ));
    }
    Env::new(home, vars)
}

#[cfg(all(target_os = "macos", feature = "app-store"))]
pub(crate) fn access_home() -> String {
    home_access::real_home()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(all(target_os = "macos", feature = "app-store"))]
pub(crate) fn choose_home() -> Result<Env, String> {
    let expected = home_access::real_home().ok_or(t!("Couldn't find your home folder."))?;
    home_access::choose(&expected).map(sandbox_env)
}
