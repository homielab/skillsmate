//! State shared by the data functions.
//!
//! They run on the Tokio runtime (`crate::runtime`). Filesystem work goes through
//! [`blocking`]; the [`State`] lock is only held for short, non-blocking
//! sections and never across an `.await`.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};

use skills_core::directory::DirectoryClient;
use skills_core::search::SearchClient;
use skills_core::Env;

use crate::data::{actions, explore, health, library, source};

/// What the app remembers between calls.
#[derive(Default)]
pub struct State {
    pub library: library::LibraryState,
    pub explore: explore::ExploreState,
    pub updates: health::UpdatesState,
    pub actions: actions::ActionState,
    pub watch: library::WatchState,
    /// What the last "Install from…" search found.
    pub source: Option<source::Looked>,
}

pub struct AppState {
    /// `None` until SkillsMate knows the home folder it may use (the sandboxed
    /// Mac App Store build asks for it on first launch).
    env: RwLock<Option<Arc<Env>>>,
    pub search: Option<SearchClient>,
    pub directory: Option<DirectoryClient>,
    inner: Mutex<State>,
}

impl AppState {
    pub fn new(env: Option<Env>) -> Self {
        Self {
            env: RwLock::new(env.map(Arc::new)),
            search: SearchClient::new().ok(),
            directory: DirectoryClient::new().ok(),
            inner: Mutex::new(State::default()),
        }
    }

    pub fn env(&self) -> Result<Arc<Env>, String> {
        self.env
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or_else(|| t!("SkillsMate doesn't have access to your home folder yet.").to_owned())
    }

    pub fn has_env(&self) -> bool {
        self.env
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    #[cfg_attr(not(all(target_os = "macos", feature = "app-store")), allow(dead_code))]
    pub fn set_env(&self, env: Env) {
        *self.env.write().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(env));
    }

    pub fn lock(&self) -> MutexGuard<'_, State> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn directory(&self) -> Result<DirectoryClient, String> {
        self.directory
            .clone()
            .ok_or_else(|| t!("Online features are unavailable.").to_owned())
    }
}

/// Runs blocking (filesystem) work off the async runtime's worker threads.
pub async fn blocking<T, F>(work: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| t!("A background task failed: {}", e))
}

/// "today", "3 days ago", "2 weeks ago" in the app's language, by the days
/// where the user is.
pub fn relative(today: skills_core::stats::Today, iso: &str) -> Option<String> {
    use skills_core::stats::Ago;
    Some(match today.ago(iso)? {
        Ago::Today => t!("today").into(),
        Ago::Yesterday => t!("yesterday").into(),
        Ago::Days(n) => t!("{} days ago", n),
        Ago::Weeks(1) => t!("1 week ago").into(),
        Ago::Weeks(n) => t!("{} weeks ago", n),
        Ago::Months(1) => t!("1 month ago").into(),
        Ago::Months(n) => t!("{} months ago", n),
        Ago::Years(1) => t!("1 year ago").into(),
        Ago::Years(n) => t!("{} years ago", n),
    })
}

/// "1 skill", "3 skills", "6,802 skills", in the app's language (the
/// singular is the text that is translated).
pub fn plural(n: usize, one: &str, many: &str) -> String {
    crate::i18n::count(n, one, many)
}
