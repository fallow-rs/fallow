//! The rule that keeps the files of one base commit out of the analysis of
//! another: one process hands out the reusable snapshot path one time.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

/// Reserve the reusable snapshot directory `path` for the caller. `false`
/// when this process reserved it before.
///
/// One command keeps what it reads for its full run: directory listings,
/// manifest texts, canonical paths and read scopes, all by path. A second base
/// commit at the same path would get the entries of the first one. A caller
/// that gets `false` must use a path that this process did not use before, so
/// no cache needs a clear between two base commits. The reservation stays
/// after the snapshot is dropped, because the caches stay too.
pub(super) fn claim_reusable_path(path: &Path) -> bool {
    static CLAIMED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

    let mut claimed = CLAIMED.lock().unwrap_or_else(PoisonError::into_inner);
    if claimed.iter().any(|known| known == path) {
        return false;
    }
    claimed.push(path.to_path_buf());
    true
}
