//! Two pieces of work at once, with the first one on the calling thread.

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
        let side_result = spawned.ok().map(|handle| {
            handle
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
        });
        (side_result, main_result)
    })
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
