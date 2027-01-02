//! Size cap of the reusable audit base-snapshot caches of one repository.
//!
//! Age-based reclaim alone does not bound disk use when one repository keeps
//! many materialization scopes warm. After the age pass, the sweep removes the
//! least recently used entries of the sweeping repository until the total size
//! of its entries fits `audit.cacheMaxSizeMb`. It reports each removal with the
//! `over-capacity` reason.
//!
//! The cap applies per repository. Entries of other repositories (the foreign
//! pass) never count and are never removed by size, so a live repository that
//! sets `cacheMaxAgeDays: 0` keeps its caches whatever other repositories set.
//!
//! Each entry records the size of its materialized tree in a trusted sibling
//! `.size` sidecar when it is built. The tree does not change after the build
//! (host overlays are links, which the size walk does not follow), so a sweep
//! reads it in O(1) and measures only the small `.cache` sibling, which grows.
//! An entry with no readable sidecar (built before the sidecar existed) is
//! measured one time and the sweep seeds the sidecar.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use rustc_hash::FxHashSet;

use fallow_engine::repo_refs::reusable_worktree_cache_dir;

use super::{
    CacheLimitSource, GC_LOCK_CONTEXT, ReusableWorktreeLock, SweepDecision, SweepDisposition,
    SweepMode, SweepPass, SweepReport, cache_entry_size_bytes, classify_would_remove,
    directory_size_bytes, last_used_mtime, paths_equal, read_trusted_sidecar,
    remove_cache_entry_under_lock, reusable_audit_worktree_path, sidecar_path,
    write_trusted_sidecar_atomic,
};

/// Sidecar filename suffix recording the byte size of a reusable cache entry.
pub(super) const REUSABLE_SIZE_SUFFIX: &str = ".size";

/// Env var that overrides `audit.cacheMaxSizeMb` from the config.
pub(super) const AUDIT_CACHE_MAX_SIZE_ENV: &str = "FALLOW_AUDIT_CACHE_MAX_SIZE_MB";

/// Default size cap, in MiB, of the reusable caches of one repository.
pub(super) const DEFAULT_AUDIT_CACHE_MAX_SIZE_MB: u32 = 10_240;

/// A decimal `u64` and a newline fit in 32 bytes.
const MAX_SIZE_SIDECAR_BYTES: u64 = 32;

const BYTES_PER_MB: u64 = 1024 * 1024;

/// Effective size cap plus the precedence level that supplied it.
/// `max_bytes` is `None` when the winning value is `0` (size-based reclaim
/// disabled).
#[derive(Debug, Clone, Copy)]
pub struct ResolvedCacheMaxSize {
    pub max_bytes: Option<u64>,
    pub mb: u32,
    pub source: CacheLimitSource,
}

impl ResolvedCacheMaxSize {
    pub(super) fn from_mb(mb: u32, source: CacheLimitSource) -> Self {
        Self {
            max_bytes: (mb != 0).then(|| u64::from(mb) * BYTES_PER_MB),
            mb,
            source,
        }
    }
}

/// Sidecar path that records the byte size of the materialized tree of
/// `reusable_path`.
pub(super) fn reusable_worktree_size_path(reusable_path: &Path) -> PathBuf {
    sidecar_path(reusable_path, REUSABLE_SIZE_SUFFIX)
}

/// Measure the tree of a cache entry, record it in the `.size` sidecar, and
/// return the size of the full entry (the tree and its `.cache` sibling).
/// A failed write only logs: the next sweep measures the entry again.
pub(super) fn record_entry_size(reusable_path: &Path) -> Option<u64> {
    let tree = directory_size_bytes(reusable_path)?;
    write_entry_size(reusable_path, tree);
    Some(tree.saturating_add(sibling_cache_bytes(reusable_path)))
}

/// The `.cache` sibling holds the parse caches of the base run and grows
/// after the build, so each sweep measures it again. It holds few files, so
/// the walk is cheap.
fn sibling_cache_bytes(reusable_path: &Path) -> u64 {
    directory_size_bytes(&reusable_worktree_cache_dir(reusable_path)).unwrap_or(0)
}

fn write_entry_size(reusable_path: &Path, size: u64) {
    let sidecar = reusable_worktree_size_path(reusable_path);
    if let Err(error) = write_trusted_sidecar_atomic(
        reusable_path,
        REUSABLE_SIZE_SUFFIX,
        format!("{size}\n").as_bytes(),
    ) {
        tracing::debug!(
            path = %sidecar.display(),
            error = %error,
            "could not record the size of a reusable audit cache entry",
        );
    }
}

/// Read the `.size` sidecar. A missing, untrusted, oversized, or malformed
/// sidecar reads as `None`. The value only ranks entries for eviction and is
/// never used as a path.
fn read_entry_size(reusable_path: &Path) -> Option<u64> {
    read_trusted_sidecar(
        &reusable_worktree_size_path(reusable_path),
        MAX_SIZE_SIDECAR_BYTES,
    )?
    .trim()
    .parse()
    .ok()
}

/// Whether the age pass kept the entry as a live cache that the size cap may
/// still remove.
const fn size_cap_applies(disposition: SweepDisposition) -> bool {
    matches!(
        disposition,
        SweepDisposition::KeptFresh
            | SweepDisposition::KeptAgeGcDisabled
            | SweepDisposition::KeptGraceSeeded
    )
}

struct Candidate {
    index: usize,
    size: u64,
    last_used: Option<SystemTime>,
}

/// Remove the least recently used entries of the sweeping repository until
/// the total size of its entries fits `max_bytes`.
///
/// The total counts every entry of the repository that stays on disk, also
/// the entries that the size cap cannot remove (a locked entry, an entry of
/// another user, the current entry). The entry of the requested root is
/// never removed by size: the audit that runs the sweep uses it next, so a
/// removal would force a rebuild on each run. Under [`SweepMode::DryRun`]
/// the sweep only reports the decision.
pub(super) fn apply_size_cap(
    repo_root: &Path,
    report: &mut SweepReport,
    max_bytes: Option<u64>,
    mode: SweepMode,
) {
    apply_size_cap_with_current(
        repo_root,
        &reusable_audit_worktree_path(repo_root),
        report,
        max_bytes,
        mode,
    );
}

fn apply_size_cap_with_current(
    repo_root: &Path,
    current_path: &Path,
    report: &mut SweepReport,
    max_bytes: Option<u64>,
    mode: SweepMode,
) {
    let Some(max_bytes) = max_bytes else {
        return;
    };
    let mut seen: FxHashSet<PathBuf> = FxHashSet::default();
    let mut candidates: Vec<Candidate> = Vec::new();
    let mut total: u64 = 0;
    for (index, entry) in report.entries.iter().enumerate() {
        if !matches!(entry.pass, SweepPass::Owned | SweepPass::Legacy)
            || entry.disposition.decision() == SweepDecision::Removed
            || !entry.path.is_dir()
            || !seen.insert(entry.path.clone())
        {
            continue;
        }
        let Some(size) = entry_size(&entry.path, entry.size_bytes, mode) else {
            continue;
        };
        total = total.saturating_add(size);
        if size_cap_applies(entry.disposition) && !paths_equal(&entry.path, current_path) {
            candidates.push(Candidate {
                index,
                size,
                last_used: last_used_mtime(&entry.path),
            });
        }
    }
    if total <= max_bytes {
        return;
    }
    // Oldest first; an entry without a readable `.last-used` counts as oldest.
    candidates.sort_by(|left, right| {
        left.last_used.cmp(&right.last_used).then_with(|| {
            report.entries[left.index]
                .path
                .cmp(&report.entries[right.index].path)
        })
    });
    for candidate in candidates {
        if total <= max_bytes {
            break;
        }
        let entry = &mut report.entries[candidate.index];
        let disposition = match mode {
            SweepMode::Apply => remove_cache_entry_under_lock(
                repo_root,
                &entry.path,
                candidate.last_used,
                SweepDisposition::ReclaimedOverCapacity,
            ),
            SweepMode::DryRun => {
                classify_would_remove(&entry.path, SweepDisposition::ReclaimedOverCapacity)
            }
        };
        if disposition == SweepDisposition::ReclaimedOverCapacity {
            report.removed += 1;
            total = total.saturating_sub(candidate.size);
        }
        // `KeptFresh` here means that an audit used the entry after the
        // pick. The entry stays, and the reason of the age pass is kept.
        if disposition != SweepDisposition::KeptFresh {
            entry.disposition = disposition;
        }
        if entry.size_bytes.is_none() {
            entry.size_bytes = Some(candidate.size);
        }
    }
}

/// The size of one entry: a size that the prune command measured first, then
/// the `.size` sidecar plus a fresh measure of the `.cache` sibling, then a
/// walk of the entry. Under [`SweepMode::Apply`] the walk seeds the sidecar.
fn entry_size(path: &Path, measured: Option<u64>, mode: SweepMode) -> Option<u64> {
    if let Some(size) = measured {
        return Some(size);
    }
    if let Some(tree) = read_entry_size(path) {
        return Some(tree.saturating_add(sibling_cache_bytes(path)));
    }
    match mode {
        SweepMode::Apply => {
            let Some(_lock) = ReusableWorktreeLock::try_acquire(path, GC_LOCK_CONTEXT) else {
                // Locked by an active builder; read-only size for cap accounting,
                // never persist a partial `.size` sidecar.
                return cache_entry_size_bytes(path);
            };
            if let Some(tree) = read_entry_size(path) {
                return Some(tree.saturating_add(sibling_cache_bytes(path)));
            }
            record_entry_size(path)
        }
        SweepMode::DryRun => cache_entry_size_bytes(path),
    }
}

#[cfg(test)]
#[path = "base_worktree_size_cap_tests.rs"]
mod tests;
