//! Per-file metadata and content hashes for resolution input files.
//!
//! `resolution_inputs_hash` reads manifests, tsconfigs, and lockfiles to key
//! the graph cache. Persisting settled [`SourceFingerprint`] values alongside
//! each file's 64-bit content hash lets warm runs validate unchanged regular
//! files with a single `lstat` instead of re-reading and re-hashing every file.

use fallow_types::source_fingerprint::SourceFingerprint;
use serde::{Deserialize, Serialize};

/// Persisted fingerprints and content hashes for resolution input files.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolutionInputCache {
    /// Sorted by [`CachedResolutionInput::key`] for deterministic encoding and
    /// binary search lookup.
    pub entries: Vec<CachedResolutionInput>,
}

/// Cached metadata and derived resolution facts for one resolution input file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedResolutionInput {
    /// Root-relative portable key (forward slashes, `../` for ancestors).
    pub key: String,
    /// Metadata captured before the content read, with `ctime_ns` zeroed when
    /// the file was not settled before the read started.
    pub fingerprint: SourceFingerprint,
    /// 64-bit `xxh3` hash of the file bytes.
    pub content_hash: u64,
    /// For `tsconfig*.json` files: true when the file may declare `extends` or
    /// `references` links that require filesystem resolution.
    pub tsconfig_has_links: bool,
    /// For root or workspace `package.json` files: static relative entry target
    /// paths extracted from `main`, `module`, `types`, `typings`, and `exports`.
    /// `None` when entry targets were not extracted for this file.
    pub package_entry_targets: Option<Vec<String>>,
}

impl ResolutionInputCache {
    /// Compute the 64-bit content hash for a resolution input file.
    #[must_use]
    pub fn content_hash(bytes: &[u8]) -> u64 {
        xxhash_rust::xxh3::xxh3_64(bytes)
    }

    /// Look up a cached entry by its portable key.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&CachedResolutionInput> {
        self.entries
            .binary_search_by(|entry| entry.key.as_str().cmp(key))
            .ok()
            .map(|idx| &self.entries[idx])
    }
}
