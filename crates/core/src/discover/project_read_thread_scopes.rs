//! The scope state of the unit tests, one per thread.
//!
//! `cargo test` runs all unit tests as threads of one process. With one state
//! for the process, a scope that one test holds open also answers the probes of
//! the other tests, from a listing that can be older than the files that they
//! just wrote (issue #8021). A thread without a scope of its own asks the file
//! system.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};

std::thread_local! {
    static OPEN: Cell<usize> = const { Cell::new(0) };
    static EPOCH: Cell<u64> = const { Cell::new(0) };
}

/// The last epoch of all threads. The caches of the process are keyed by
/// epoch, so two threads never get the same one.
static LAST_EPOCH: AtomicU64 = AtomicU64::new(0);

pub(super) struct OpenScopes;
pub(super) static OPEN_LISTING_SCOPES: OpenScopes = OpenScopes;

#[expect(
    clippy::unused_self,
    reason = "the calls are the same as those on the atomic of a normal build"
)]
impl OpenScopes {
    pub(super) fn load(&self, _: Ordering) -> usize {
        OPEN.get()
    }

    pub(super) fn fetch_add(&self, count: usize, _: Ordering) -> usize {
        OPEN.replace(OPEN.get() + count)
    }

    pub(super) fn fetch_sub(&self, count: usize, _: Ordering) -> usize {
        OPEN.replace(OPEN.get() - count)
    }
}

pub(super) struct ListingEpoch;
pub(super) static LISTING_EPOCH: ListingEpoch = ListingEpoch;

#[expect(
    clippy::unused_self,
    reason = "the calls are the same as those on the atomic of a normal build"
)]
impl ListingEpoch {
    pub(super) fn load(&self, _: Ordering) -> u64 {
        EPOCH.get()
    }

    pub(super) fn fetch_add(&self, count: u64, order: Ordering) -> u64 {
        EPOCH.replace(LAST_EPOCH.fetch_add(count, order) + count)
    }
}

/// Put this new thread into the open scope of the thread that has `epoch`,
/// as each worker thread of an analysis is in a normal build.
pub(super) fn join_epoch(epoch: u64) {
    OPEN.set(1);
    EPOCH.set(epoch);
}
