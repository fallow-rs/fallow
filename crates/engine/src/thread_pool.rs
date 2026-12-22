//! Shared Rayon pool construction for analysis workloads.

use std::fmt;

use fallow_io::installed_reads::PoolId;

/// Worker stack size for analysis thread pools.
///
/// Recursive AST extraction and analysis overflow the default Rayon worker
/// stack on deeply nested sources, so every pool that runs analysis work must
/// be built with this size. The CLI and LSP global pools and the programmatic
/// per-call pools share this builder so embedders cannot drift. A thread that
/// runs analysis outside these pools, such as a Tokio blocking thread in a
/// server, needs this size too.
pub const WORKER_STACK_SIZE: usize = 16 * 1024 * 1024;

/// Maximum number of Rayon worker threads accepted for an analysis pool.
///
/// Each worker reserves [`WORKER_STACK_SIZE`] bytes of stack space, so
/// unbounded thread counts can exhaust host resources or fail worker creation.
pub const MAX_THREADS: usize = 256;

/// Failure returned when the global analysis Rayon pool cannot be initialized.
#[derive(Debug)]
pub enum ThreadPoolInitError {
    /// The requested worker count exceeded [`MAX_THREADS`].
    ExceedsMax {
        /// Worker count requested by the caller.
        requested: usize,
        /// Maximum supported worker count.
        max: usize,
    },
    /// Rayon failed to build or install the global thread pool.
    Build(rayon::ThreadPoolBuildError),
}

impl fmt::Display for ThreadPoolInitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ExceedsMax { requested, max } => {
                write!(
                    f,
                    "requested {requested} worker threads exceeds the maximum of {max}"
                )
            }
            Self::Build(err) => write!(f, "failed to initialize analysis thread pool: {err}"),
        }
    }
}

impl std::error::Error for ThreadPoolInitError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::ExceedsMax { .. } => None,
            Self::Build(err) => Some(err),
        }
    }
}

/// Resolve a requested thread count against `host_parallelism` to a bounded
/// positive worker count in `1..=MAX_THREADS`.
///
/// `None` and `Some(0)` both mean automatic sizing, resolved to a bounded
/// positive count before pool construction so `0` never delegates unchecked to
/// `RAYON_NUM_THREADS` or oversized host counts.
#[must_use]
pub fn resolve_worker_threads_with_host(
    requested: Option<usize>,
    host_parallelism: usize,
) -> usize {
    match requested {
        None | Some(0) => host_parallelism.clamp(1, MAX_THREADS),
        Some(n) => n.clamp(1, MAX_THREADS),
    }
}

/// Resolve a requested thread count against the current host parallelism.
#[must_use]
pub fn resolve_worker_threads(requested: Option<usize>) -> usize {
    resolve_worker_threads_with_host(requested, crate::resolved_run::available_threads())
}

/// Rayon pool builder preconfigured with the analysis worker stack size.
///
/// Each worker registers its stack size, so a bounded parse of an ordinary
/// file runs on the worker and only a file that needs more stack gets its own
/// thread (`fallow_extract::parse_bounded`). Each worker also knows its pool, so
/// overlapping runs keep separate records of the installed files that they read.
/// Use [`try_init_rayon_pool`] for the global pool, which all runs share.
#[must_use]
pub fn worker_pool_builder(threads: usize) -> rayon::ThreadPoolBuilder {
    pool_builder(threads, Some(PoolId::for_new_pool()))
}

fn pool_builder(threads: usize, pool: Option<PoolId>) -> rayon::ThreadPoolBuilder {
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .stack_size(WORKER_STACK_SIZE)
        .start_handler(move |_| {
            fallow_extract::register_thread_stack(WORKER_STACK_SIZE);
            PoolId::enter(pool.clone());
        })
}

/// Build and install the process-global Rayon analysis pool.
///
/// A `threads` value of `0` resolves to the bounded host parallelism
/// (`1..=MAX_THREADS`) before pool creation.
///
/// # Errors
///
/// Returns [`ThreadPoolInitError::ExceedsMax`] when `threads > MAX_THREADS`,
/// or [`ThreadPoolInitError::Build`] when Rayon cannot start the worker
/// threads or the global pool is already initialized.
pub fn try_init_rayon_pool(threads: usize) -> Result<(), ThreadPoolInitError> {
    if threads > MAX_THREADS {
        return Err(ThreadPoolInitError::ExceedsMax {
            requested: threads,
            max: MAX_THREADS,
        });
    }
    let resolved = resolve_worker_threads(Some(threads));
    // Work of any run can reach the global pool, so its workers name no run.
    try_init_global_pool_with(|| pool_builder(resolved, None).build_global())
}

/// Run a Rayon global pool initializer and map any failure into
/// [`ThreadPoolInitError::Build`].
///
/// Exposed so callers and tests can verify error handling with a custom
/// builder (for example a failing spawn handler) without allocating a large
/// thread pool.
///
/// # Errors
///
/// Returns [`ThreadPoolInitError::Build`] when `init` fails.
pub fn try_init_global_pool_with(
    init: impl FnOnce() -> Result<(), rayon::ThreadPoolBuildError>,
) -> Result<(), ThreadPoolInitError> {
    init().map_err(ThreadPoolInitError::Build)
}

/// Record that the current thread has `size` bytes of stack, so a bounded
/// parse on it stays on it when the stack is large enough. A process calls
/// this for its main thread. Pool workers from [`worker_pool_builder`] do it
/// themselves.
pub fn register_thread_stack(size: usize) {
    fallow_extract::register_thread_stack(size);
}

/// Give each audit fixture its own workers. During a nested join, a waiting
/// worker on a shared pool can start another full audit on the same stack.
///
/// # Panics
///
/// Panics if the worker pool cannot start or the fixture panics.
#[cfg(any(test, feature = "testing"))]
pub fn in_audit_pool<T: Send>(run: impl FnOnce() -> T + Send) -> T {
    worker_pool_builder(2)
        .build()
        .unwrap_or_else(|error| panic!("cannot start audit workers: {error}"))
        .install(run)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_worker_threads_bounds_automatic_and_explicit_counts() {
        assert_eq!(resolve_worker_threads_with_host(None, 0), 1);
        assert_eq!(resolve_worker_threads_with_host(None, 8), 8);
        assert_eq!(resolve_worker_threads_with_host(None, 10_000), MAX_THREADS);
        assert_eq!(resolve_worker_threads_with_host(Some(0), 0), 1);
        assert_eq!(resolve_worker_threads_with_host(Some(0), 12), 12);
        assert_eq!(
            resolve_worker_threads_with_host(Some(0), 10_000),
            MAX_THREADS
        );
        assert_eq!(resolve_worker_threads_with_host(Some(1), 12), 1);
        assert_eq!(
            resolve_worker_threads_with_host(Some(MAX_THREADS), 12),
            MAX_THREADS
        );
    }

    #[test]
    fn try_init_rayon_pool_rejects_counts_above_ceiling_before_allocating() {
        let err = try_init_rayon_pool(MAX_THREADS + 1)
            .expect_err("counts above MAX_THREADS must fail before build_global");
        assert!(matches!(
            err,
            ThreadPoolInitError::ExceedsMax {
                requested: 257,
                max: MAX_THREADS
            }
        ));
        assert!(err.to_string().contains("256"));
    }
}
