//! Two pieces of work at once, with the first one on the calling thread.

use std::thread::ScopedJoinHandle;
use std::time::Duration;

use crate::thread_pool::{WORKER_STACK_SIZE, register_thread_stack};

/// Run `side` on a scoped thread while this thread runs `main`, and return
/// both results. The side result is `None` when the thread does not start;
/// the caller then runs that work itself.
///
/// `main` stays on the calling thread, because a diagnostics recorder must run
/// there (see [`fallow_types::diagnostic_scope::with_scratch_diagnostics`]).
/// The scoped thread gets the scratch flag, the tracing context and the stack
/// size of a pool worker.
pub fn run_beside<S: Send, M>(
    side: impl FnOnce() -> S + Send,
    main: impl FnOnce() -> M,
) -> (Option<S>, M) {
    let scratch = fallow_types::diagnostic_scope::is_scratch_run();
    let trace = TraceContext::current();
    std::thread::scope(|scope| {
        let spawned = std::thread::Builder::new()
            .name("fallow-beside".to_string())
            .stack_size(WORKER_STACK_SIZE)
            .spawn_scoped(scope, move || {
                register_thread_stack(WORKER_STACK_SIZE);
                trace.run(|| {
                    if scratch {
                        fallow_types::diagnostic_scope::with_scratch_diagnostics(side)
                    } else {
                        side()
                    }
                })
            });
        let main_result = main();
        let side_result = spawned.ok().map(join_scoped);
        (side_result, main_result)
    })
}

/// How long a pool worker sleeps in [`join_scoped`] when the pool has no
/// pending job.
const IDLE_POLL: Duration = Duration::from_millis(1);

/// Wait for a scoped thread to finish, and return its result or resume its
/// panic.
///
/// A plain join holds the slot of a pool worker. The scoped thread can queue
/// parallel work on the same pool, and when every worker waits like this, no
/// worker is left to run that work (issue #5668). A pool worker therefore
/// runs pending jobs of its pool until the thread finishes. A thread outside
/// a pool holds no slot and blocks.
pub fn join_scoped<T>(handle: ScopedJoinHandle<'_, T>) -> T {
    while !handle.is_finished() {
        match rayon::yield_now() {
            Some(rayon::Yield::Executed) => {}
            Some(rayon::Yield::Idle) => std::thread::sleep(IDLE_POLL),
            None => break,
        }
    }
    handle
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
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
}
