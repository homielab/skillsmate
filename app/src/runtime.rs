//! The Tokio runtime the data layer runs on. GPUI has its own executor; work
//! is spawned here and its result awaited from the UI.

use std::future::Future;
use std::sync::LazyLock;

static RUNTIME: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("failed to start the background runtime")
});

/// Runs `work` on the Tokio runtime. The returned future can be awaited from
/// any executor.
pub fn run<T, F>(work: F) -> impl Future<Output = Result<T, String>>
where
    T: Send + 'static,
    F: Future<Output = Result<T, String>> + Send + 'static,
{
    let handle = RUNTIME.spawn(work);
    async move {
        handle
            .await
            .map_err(|e| format!("A background task failed: {e}"))?
    }
}
