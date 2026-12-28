//! Two pieces of work at once, with the first one on the calling thread.

use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{Scope, ScopedJoinHandle, Thread};
use std::time::Duration;

use fallow_io::installed_reads::PoolId;

use crate::thread_pool::{WORKER_STACK_SIZE, register_thread_stack};

/// Run `side` beside `main` and return both results. If a helper thread
/// cannot start, the caller gets `None` and runs the side work itself.
///
/// `main` stays on the calling thread, because a diagnostics recorder must run
/// there (see [`fallow_types::diagnostic_scope::with_scratch_diagnostics`]).
/// The side work gets the scratch flag and the tracing context of the caller.
pub fn run_beside<S: Send, M>(
    side: impl FnOnce() -> S + Send,
    main: impl FnOnce() -> M,
) -> (Option<S>, M) {
    let scratch = fallow_types::diagnostic_scope::is_scratch_run();
    let trace = TraceContext::current();
    let side = move || {
        trace.run(|| {
            if scratch {
                fallow_types::diagnostic_scope::with_scratch_diagnostics(side)
            } else {
                side()
            }
        })
    };
    // A plain helper sends nested parallel work to the global pool. Keep
    // script config reads on workers that belong to this run (issue #7869).
    let main = || catch_unwind(AssertUnwindSafe(main));
    let (side_result, main_result) =
        if PoolId::current().is_some() && rayon::current_thread_index().is_some() {
            let mut result = None;
            let main_result = rayon::in_place_scope(|scope| {
                scope.spawn(|_| result = Some(catch_unwind(AssertUnwindSafe(side))));
                main()
            });
            (result, main_result)
        } else {
            std::thread::scope(|scope| {
                let spawned = spawn_helper(scope, "fallow-beside", side);
                let main_result = main();
                // The caller must service pool jobs even if main panics (issue #5668).
                (spawned.ok().map(Helper::wait), main_result)
            })
        };
    // A panic of the main job takes precedence over a panic of the side job.
    let main_result = main_result.unwrap_or_else(|panic| resume_unwind(panic));
    let side_result = side_result.map(|result| result.unwrap_or_else(|panic| resume_unwind(panic)));
    (side_result, main_result)
}

/// How long a waiting pool worker parks when its pool has no pending job.
/// The helper wakes the worker when it finishes, so the limit only bounds how
/// late the worker sees a job that the helper queues on the pool.
const IDLE_POLL: Duration = Duration::from_millis(1);

/// A scoped helper thread from [`spawn_helper`].
#[must_use = "a helper must be joined with `Helper::join`"]
pub struct Helper<'scope, T> {
    handle: ScopedJoinHandle<'scope, T>,
    finished: Arc<AtomicBool>,
}

/// Start `work` on a scoped helper thread named `name`, with the stack size
/// and the [`PoolId`] of the calling pool worker. The calling thread must be
/// the thread that joins the helper, because the helper wakes that thread when
/// it finishes.
///
/// # Errors
///
/// Returns the error of the thread start.
pub fn spawn_helper<'scope, 'env, T: Send + 'scope>(
    scope: &'scope Scope<'scope, 'env>,
    name: &str,
    work: impl FnOnce() -> T + Send + 'scope,
) -> std::io::Result<Helper<'scope, T>> {
    let finished = Arc::new(AtomicBool::new(false));
    let signal = FinishSignal {
        finished: Arc::clone(&finished),
        waiter: std::thread::current(),
    };
    let pool = PoolId::current();
    let handle = std::thread::Builder::new()
        .name(name.to_owned())
        .stack_size(WORKER_STACK_SIZE)
        .spawn_scoped(scope, move || {
            // Dropped after `work` returns or panics.
            let _signal = signal;
            register_thread_stack(WORKER_STACK_SIZE);
            PoolId::enter(pool);
            work()
        })?;
    Ok(Helper { handle, finished })
}

impl<T> Helper<'_, T> {
    /// Wait for the helper to finish, and return its result or resume its
    /// panic.
    pub fn join(self) -> T {
        self.wait()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    }

    /// Wait for the helper to finish, and return its result or its panic.
    ///
    /// A plain join holds the slot of a pool worker. The helper can queue
    /// parallel work on the same pool, and when every worker waits like this,
    /// no worker is left to run that work (issue #5668). A pool worker
    /// therefore runs pending jobs of its pool until the helper finishes. A
    /// thread outside a pool holds no slot and blocks.
    fn wait(self) -> std::thread::Result<T> {
        while !self.finished.load(Ordering::Acquire) {
            match rayon::yield_now() {
                Some(rayon::Yield::Executed) => {}
                Some(rayon::Yield::Idle) => std::thread::park_timeout(IDLE_POLL),
                None => break,
            }
        }
        self.handle.join()
    }
}

/// Marks a helper finished and wakes its waiter when dropped.
struct FinishSignal {
    finished: Arc<AtomicBool>,
    waiter: Thread,
}

impl Drop for FinishSignal {
    fn drop(&mut self) {
        self.finished.store(true, Ordering::Release);
        self.waiter.unpark();
    }
}

/// The tracing dispatcher and span of the thread that creates it.
///
/// A worker thread has the global dispatcher and no span. A caller can set a
/// dispatcher for its own thread only, such as the test-side import scan that
/// silences its warnings. Work that [`TraceContext::run`] wraps keeps the
/// dispatcher and the span of that caller. The engine keeps its own copy of
/// the core type, because engine code reaches the core only through the
/// backend adapter.
#[derive(Clone)]
pub struct TraceContext {
    dispatch: tracing::Dispatch,
    span: tracing::Span,
}

impl TraceContext {
    /// The context of the current thread.
    #[must_use]
    pub fn current() -> Self {
        Self {
            dispatch: tracing::dispatcher::get_default(Clone::clone),
            span: tracing::Span::current(),
        }
    }

    /// Run `work` with the dispatcher and the span of this context.
    pub fn run<T>(&self, work: impl FnOnce() -> T) -> T {
        tracing::dispatcher::with_default(&self.dispatch, || self.span.in_scope(work))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::run_beside;

    /// Issue #5668: the side work queues a job on the pool of the caller, and
    /// the caller is the only worker of that pool.
    #[test]
    fn a_pool_worker_runs_the_pool_jobs_of_the_side_thread_it_waits_for() {
        let pool = crate::thread_pool::worker_pool_builder(1)
            .build()
            .expect("build a one-thread pool");
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let results = pool.install(|| run_beside(|| pool.install(|| 2), || 1));
            let _ = sender.send(results);
        });
        assert_eq!(
            receiver.recv_timeout(Duration::from_secs(30)),
            Ok((Some(2), 1)),
            "the side thread waited for a pool job that no worker ran"
        );
    }

    /// Issue #5668: a panic of the main work still waits for the side work,
    /// which queues a job on the only worker of the pool.
    #[test]
    fn a_panic_of_the_main_work_reaches_the_caller_while_the_side_work_needs_the_pool() {
        let pool = crate::thread_pool::worker_pool_builder(1)
            .build()
            .expect("build a one-thread pool");
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                pool.install(|| run_beside(|| pool.install(|| 2), || panic!("main work")))
            }));
            let message = outcome
                .err()
                .and_then(|panic| panic.downcast_ref::<&str>().map(|text| (*text).to_owned()));
            let _ = sender.send(message);
        });
        assert_eq!(
            receiver.recv_timeout(Duration::from_secs(30)),
            Ok(Some("main work".to_owned())),
            "the panic of the main work did not reach the caller"
        );
    }
}
