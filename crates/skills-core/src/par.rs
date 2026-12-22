//! Order-preserving parallel map for scans: skill folders and projects are
//! independent, and a large library has hundreds of them.

use std::cell::Cell;
use std::num::NonZeroUsize;
use std::thread;

/// Below this many items a thread costs more than it saves.
const MIN_PER_THREAD: usize = 4;

thread_local! {
    /// Set on the threads `map` starts, so a `map` inside another one stays
    /// on its thread instead of starting cores × cores of them.
    static WORKER: Cell<bool> = const { Cell::new(false) };
}

/// `items.iter().map(f).collect()`, spread over the CPU's cores. Results keep
/// the order of `items`.
pub fn map<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let cores = thread::available_parallelism().map_or(1, NonZeroUsize::get);
    let threads = cores.min(items.len() / MIN_PER_THREAD).max(1);
    if threads == 1 || WORKER.get() {
        return items.iter().map(f).collect();
    }
    let chunk = items.len().div_ceil(threads);
    let f = &f;
    thread::scope(|s| {
        let handles: Vec<_> = items
            .chunks(chunk)
            .map(|part| {
                s.spawn(move || {
                    WORKER.set(true);
                    part.iter().map(f).collect::<Vec<R>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| match h.join() {
                Ok(part) => part,
                Err(panic) => std::panic::resume_unwind(panic),
            })
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_map_inside_another_starts_no_threads() {
        let items: Vec<usize> = (0..64).collect();
        let inner = map(&items, |_| {
            let outer = thread::current().id();
            let nested = WORKER.get();
            let ids = map(&items, |_| thread::current().id());
            !nested || ids.iter().all(|id| *id == outer)
        });
        assert!(inner.into_iter().all(|ok| ok));
    }

    #[test]
    fn keeps_order_for_any_size() {
        for n in [0, 1, 7, 8, 100, 1001] {
            let items: Vec<usize> = (0..n).collect();
            let doubled = map(&items, |i| i * 2);
            assert_eq!(doubled, items.iter().map(|i| i * 2).collect::<Vec<_>>());
        }
    }
}
