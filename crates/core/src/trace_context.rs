//! The tracing context of a caller, for work that runs on a pool worker.

/// The tracing dispatcher and span of the thread that creates it.
///
/// A rayon worker has the global dispatcher and no span. A caller can set a
/// dispatcher for its own thread only, such as the test-side import scan
/// that silences its warnings. Work that [`TraceContext::run`] wraps keeps
/// the dispatcher and the span of that caller.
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
    use super::TraceContext;

    /// A warning on another thread reaches the dispatcher of the caller.
    #[test]
    fn work_on_another_thread_uses_the_dispatcher_of_the_caller() {
        let (subscriber, handle) = counting_subscriber::counting();
        let dispatch = tracing::Dispatch::new(subscriber);
        let context = tracing::dispatcher::with_default(&dispatch, TraceContext::current);
        std::thread::spawn(move || context.run(|| tracing::warn!("from a worker")))
            .join()
            .expect("the worker ends");
        assert_eq!(handle.events(), 1);
    }

    /// A minimal subscriber that counts events, so the test needs no extra
    /// dependency.
    mod counting_subscriber {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        pub(super) struct Counting(Arc<AtomicUsize>);
        pub(super) struct Handle(Arc<AtomicUsize>);

        impl Handle {
            pub(super) fn events(&self) -> usize {
                self.0.load(Ordering::SeqCst)
            }
        }

        pub(super) fn counting() -> (Counting, Handle) {
            let count = Arc::new(AtomicUsize::new(0));
            (Counting(Arc::clone(&count)), Handle(count))
        }

        impl tracing::Subscriber for Counting {
            fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
                true
            }
            fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
                tracing::span::Id::from_u64(1)
            }
            fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
            fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
            fn event(&self, _: &tracing::Event<'_>) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
            fn enter(&self, _: &tracing::span::Id) {}
            fn exit(&self, _: &tracing::span::Id) {}
        }
    }
}
