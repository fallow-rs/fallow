//! Guarded file reads, project paths and atomic writes for Fallow.

#![warn(missing_docs)]
#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        reason = "tests use unwrap and expect to keep fixture setup concise"
    )
)]

/// Atomic cache-file replacement, shared by the extraction cache and the graph
/// cache so concurrent fallow processes never interleave a write.
pub mod atomic_file;
/// The base snapshots of `fallow audit` and the lookups above a project.
pub mod audit_snapshot;
/// Run-scoped directory cache for path canonicalization.
pub mod canonical_cache;
/// The package files of a pnpm or Bun global store that a project links to.
pub mod global_store;
/// The installed files that a run reads.
pub mod installed_reads;
mod link_walk;
/// Refuse cache writes through a symlink that leaves the project.
pub mod path_guard;
/// Bounded reads of project files: no link out of the root, regular files
/// only, and a size limit.
pub mod read_guard;
/// The directory that the reads of a project may reach.
pub mod read_scope;
/// The checkout that an audit base snapshot stands for.
pub mod snapshot_checkout;
/// Report files that keep their old content until the report is complete.
pub mod staged_file;
/// Writes to stderr that ignore a failure.
pub mod stderr;
#[cfg(windows)]
mod windows_open;
