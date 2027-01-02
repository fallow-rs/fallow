//! Stack sizing for the parse and the walks of one user source.
//!
//! The Oxc parser and the Fallow AST walks recurse once per nesting level,
//! and a stack overflow aborts the process. Each nesting level uses at least
//! one source byte, and the stack use per source byte is bounded (see
//! `docs/reference/extract-internals.md`). So a stack sized from the source
//! length cannot overflow. A parse runs on the current thread when that
//! thread has enough stack left, and on a scoped thread of the needed size
//! otherwise.

use std::cell::Cell;

use fallow_io::installed_reads::PoolId;

/// Stack bytes reserved per source byte.
///
/// A shape without brackets uses at most about 570 bytes per source byte in
/// a release build and about 1350 in a debug build. AddressSanitizer pads
/// every frame, so the fuzz build reserves 8 times the debug factor.
const STACK_PER_SOURCE_BYTE: usize = if cfg!(fuzzing) {
    8 * 2048
} else if cfg!(debug_assertions) {
    2048
} else {
    1024
};

/// Stack bytes reserved per level of bracket nesting, on top of the length
/// term. An unclosed `(` costs one source byte and about 1900 stack bytes per
/// level in a release build. The nesting guard caps the depth, so this term
/// adds at most a few MiB.
const STACK_PER_BRACKET_LEVEL: usize = if cfg!(fuzzing) { 8 * 4096 } else { 4096 };

/// Stack for the frames around the parse: the caller, the walks that do not
/// recurse with the source, and the thread start.
const BASE_STACK: usize = 256 * 1024;

/// Largest stack a parse asks for. The stack is a reservation: a parse
/// touches only the pages that its depth uses. A larger need is refused, so
/// the file counts as too deep instead of parsing on too small a stack. In a
/// 64-bit release build only a source over 64 MB reaches the cap, which needs
/// `--max-file-size 0` or a raised limit. A thread with such a stack can fail
/// to start under strict memory limits; the parse then runs on the current
/// thread.
const MAX_STACK: usize = if cfg!(target_pointer_width = "64") {
    64 << 30
} else {
    1 << 30
};

thread_local! {
    /// Address near the top of this thread's stack and the stack size, when
    /// the thread was started with a known size.
    static KNOWN_STACK: Cell<Option<(usize, usize)>> = const { Cell::new(None) };

    /// Whether a pool worker waits for this thread.
    static HOLDS_POOL_WORKER: Cell<bool> = const { Cell::new(false) };
}

/// Record that the current thread was started with `size` bytes of stack.
///
/// Call it first thing in the thread, for example from a Rayon
/// `start_handler`. A thread that never calls it counts as having no stack
/// to spare, so each bounded parse on it gets its own thread.
pub fn register_thread_stack(size: usize) {
    let top = stack_address();
    KNOWN_STACK.with(|known| known.set(Some((top, size))));
}

/// Stack that a parse of `source_len` bytes with `bracket_depth` nested
/// brackets can use, or `None` when that is more than the cap.
pub fn stack_need(source_len: usize, bracket_depth: usize) -> Option<usize> {
    let need = source_len
        .saturating_mul(STACK_PER_SOURCE_BYTE)
        .saturating_add(bracket_depth.saturating_mul(STACK_PER_BRACKET_LEVEL))
        .saturating_add(BASE_STACK);
    (need <= MAX_STACK).then_some(need)
}

/// Whether the current thread is a sized parse thread that a Rayon worker
/// waits for.
///
/// Such a thread must not start parallel work. The work goes to the pool, and
/// when every worker waits like this, no worker is left to run it.
pub fn holds_pool_worker() -> bool {
    HOLDS_POOL_WORKER.with(Cell::get)
}

/// Run `run` with at least `need` bytes of stack.
///
/// The sized thread holds the slot of a pool worker that calls this, see
/// [`holds_pool_worker`].
///
/// When the sized thread cannot start, `run` runs on the current thread, as
/// it did before stack sizing existed.
pub fn run_with_stack<R: Send>(need: usize, run: impl FnOnce() -> R + Send) -> R {
    if remaining_stack() >= need {
        return run();
    }
    // The closure must survive a failed spawn, so the thread takes it from
    // a shared slot instead of by value.
    let slot = std::sync::Mutex::new(Some(run));
    let take = || {
        slot.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    };
    // A config parser can read installed presets on the sized thread.
    let pool = PoolId::current();
    let holds_worker = holds_pool_worker() || rayon::current_thread_index().is_some();
    let spawned = std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(need)
            .spawn_scoped(scope, || {
                register_thread_stack(need);
                PoolId::enter(pool);
                HOLDS_POOL_WORKER.with(|holds| holds.set(holds_worker));
                take().map(|run| run())
            })
            .map(|handle| {
                handle
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
    });
    match spawned {
        Ok(Some(result)) => result,
        Ok(None) | Err(_) => match take() {
            Some(run) => run(),
            None => unreachable!("the spawned thread took the closure and returned its result"),
        },
    }
}

/// Stack left on the current thread, or 0 when its size is unknown.
fn remaining_stack() -> usize {
    KNOWN_STACK.with(Cell::get).map_or(0, |(top, size)| {
        // Every supported target grows the stack downward.
        let used = top.saturating_sub(stack_address());
        size.saturating_sub(used)
    })
}

#[inline(never)]
fn stack_address() -> usize {
    let marker = 0_u8;
    std::ptr::from_ref(std::hint::black_box(&marker)) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROBE_STACK: usize = 4 << 20;

    fn on_registered_thread(probe: impl FnOnce() + Send + 'static) {
        std::thread::Builder::new()
            .stack_size(PROBE_STACK)
            .spawn(move || {
                register_thread_stack(PROBE_STACK);
                probe();
            })
            .expect("probe thread should start")
            .join()
            .expect("probe thread should finish");
    }

    #[test]
    fn need_grows_with_length_and_brackets() {
        assert_eq!(stack_need(0, 0), Some(BASE_STACK));
        assert!(stack_need(1000, 0) > stack_need(100, 0));
        assert!(stack_need(1000, 500) > stack_need(1000, 0));
        assert_eq!(stack_need(usize::MAX, usize::MAX), None);
        assert_eq!(stack_need(MAX_STACK / STACK_PER_SOURCE_BYTE + 1, 0), None);
    }

    #[test]
    fn unknown_thread_has_no_stack_to_spare() {
        std::thread::spawn(|| assert_eq!(remaining_stack(), 0))
            .join()
            .expect("probe thread should finish");
    }

    #[test]
    fn registered_thread_reports_its_stack() {
        on_registered_thread(|| {
            let remaining = remaining_stack();
            assert!(remaining > PROBE_STACK - (1 << 20) && remaining <= PROBE_STACK);
        });
    }

    #[test]
    fn small_need_runs_on_the_current_thread() {
        on_registered_thread(|| {
            let caller = std::thread::current().id();
            assert_eq!(
                run_with_stack(1 << 20, || std::thread::current().id()),
                caller
            );
        });
    }

    #[test]
    fn large_need_runs_on_a_sized_thread() {
        let caller = std::thread::current().id();
        let (ran_on, remaining) = run_with_stack(64 << 20, || {
            (std::thread::current().id(), remaining_stack())
        });
        assert_ne!(ran_on, caller);
        assert!(remaining > 60 << 20);
    }
}
