//! Cache store: load, save, and query cached module data.

use std::borrow::Cow;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(test)]
use std::cell::Cell;

use fallow_io::path_guard::CacheTarget;
use fallow_io::read_guard::ReadRefusal;
use fallow_types::cache_rejection::CacheRejection;
use rustc_hash::FxHashMap;
use xxhash_rust::xxh3::xxh3_64;

use bitcode::{Decode, Encode};

use super::conversion::module_to_cached;
use super::types::{
    CACHE_VERSION, CachedModule, DEFAULT_CACHE_MAX_SIZE, EVICTION_SIGNIFICANT_BPS,
    EVICTION_TARGET_BPS, EVICTION_TRIGGER_BPS,
};

/// True when the line offsets of `module` are empty, as for a module with
/// no position data, or have the shape that
/// [`fallow_types::extract::compute_line_offsets`] gives: a first offset of
/// 0, then strictly rising offsets. The cache directory is a path in the
/// checkout, so the loader checks the offsets before a position lookup uses
/// them.
fn has_valid_line_offsets(module: &CachedModule) -> bool {
    module.line_offsets.first().is_none_or(|first| *first == 0)
        && module.line_offsets.windows(2).all(|pair| pair[0] < pair[1])
}

/// The name of the cache file in the cache directory.
const CACHE_FILE: &str = "cache.bin";

#[cfg(test)]
thread_local! {
    static FULL_STORE_ENCODE_COUNT: Cell<usize> = const { Cell::new(0) };
    static LAST_WORKING_SET_EVICTED_COUNT: Cell<usize> = const { Cell::new(0) };
}

/// What one eviction did to the working set of the latest run.
///
/// The working set is the entries that the latest run saw. An evicted
/// working-set entry is a file that the next run of the same scope parses
/// again, also on an unchanged tree.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct WorkingSetEviction {
    /// Entries that the latest run saw.
    pub(super) entries: usize,
    /// Working-set entries that eviction removed to stay under the cap.
    pub(super) evicted: usize,
    /// Encoded size of the working set before eviction, estimated as its
    /// share of the encoded store.
    pub(super) encoded_bytes: usize,
}

static WORKING_SET_EVICTION_WARNED: AtomicBool = AtomicBool::new(false);

const BYTES_PER_MIB: usize = 1024 * 1024;

/// Headroom, in basis points of the working set, in the suggested cap. A save
/// above 80 percent of the cap evicts the entries of earlier runs, and a save
/// above the cap also evicts the working set. With a cap of 125 percent of the
/// working set, the working set alone stays under the 80 percent trigger.
const SUGGESTED_CAP_BPS: usize = 12_500;

/// Warn once for each process when the cap forced out working-set entries.
///
/// The warning uses the analysis diagnostic target, so a quiet run does not
/// print it. A long-lived process, such as the language server, saves after
/// each analysis, and one line is enough for it.
fn warn_working_set_evicted(eviction: &WorkingSetEviction, max_size_bytes: usize) {
    let Some(message) = working_set_eviction_message(eviction, max_size_bytes) else {
        return;
    };
    if WORKING_SET_EVICTION_WARNED.swap(true, Ordering::Relaxed) {
        return;
    }
    tracing::warn!(target: fallow_types::ANALYSIS_DIAGNOSTIC_LOG_TARGET, "{message}");
}

/// The warning text for an eviction that removed working-set entries, or
/// `None` when the whole working set stayed in the cache.
pub(super) fn working_set_eviction_message(
    eviction: &WorkingSetEviction,
    max_size_bytes: usize,
) -> Option<String> {
    if eviction.evicted == 0 || eviction.entries == 0 {
        return None;
    }
    let percent = (eviction.evicted.saturating_mul(100) / eviction.entries).max(1);
    let cap_mib = max_size_bytes.div_ceil(BYTES_PER_MIB);
    let suggested_mib = (eviction.encoded_bytes / 10_000)
        .saturating_mul(SUGGESTED_CAP_BPS)
        .div_ceil(BYTES_PER_MIB)
        .max(cap_mib.saturating_add(1));
    Some(format!(
        "Parse cache is full: {evicted} of {total} files of this run ({percent}%) do not fit in \
         the {cap_mib} MiB cap, so the next run parses them again. Set `cache.maxSizeMb` in the \
         config or FALLOW_CACHE_MAX_SIZE to {suggested_mib} or more.",
        evicted = eviction.evicted,
        total = eviction.entries,
    ))
}

/// Cached module information stored on disk.
///
/// Keys are root-relative paths with directory separators written as `/`, and
/// the root is recorded once in the header. Absolute keys made the blob
/// unusable anywhere but the directory that wrote it: a container job, a
/// matrix over roots, a GitLab shell executor, or a plain `cp -Rp` to a
/// sibling path paid the full decode of a multi-megabyte file and then missed
/// every single lookup, with nothing on stderr to say so.
#[derive(Debug, Encode, Decode)]
pub struct CacheStore {
    version: u32,
    /// Stable hash of extraction-affecting config fields.
    config_hash: u64,
    /// Project root the entries are relative to, forward-slash normalised and
    /// without a trailing separator. Informational after load: the loader
    /// re-anchors to the CURRENT root, because a blob restored under another
    /// path is exactly the case root-relative keys exist to serve.
    root: String,
    /// Map from root-relative file path to cached module data.
    entries: FxHashMap<String, CachedModule>,
}

impl CacheStore {
    /// Create a new empty cache anchored at `root`.
    #[must_use]
    pub fn new(root: &Path) -> Self {
        Self {
            version: CACHE_VERSION,
            config_hash: 0,
            root: normalise_root(root),
            entries: FxHashMap::default(),
        }
    }

    /// Load cache from disk.
    ///
    /// # Errors
    ///
    /// Returns the [`CacheRejection`] that decided against reuse. Every branch
    /// names itself instead of collapsing into a bare miss: a run that read a
    /// multi-megabyte blob and then refused it costs the same as a cold run,
    /// and without a named reason it is indistinguishable from having no cache
    /// at all. Callers carry
    /// the reason into the perf table and `fallow doctor`.
    ///
    /// The version is read from the file header BEFORE the payload is
    /// decoded, because the two are decided by different things. A format bump
    /// changes the encoded shape, so decoding a blob from the previous release
    /// fails outright and never reaches a version comparison made afterwards:
    /// the most ordinary event there is (upgrading fallow) then reported
    /// "cache file could not be decoded", which reads as corruption and sent
    /// people looking for a damaged disk. With the version in front, an upgrade
    /// says the format changed. The framing is checked separately from the
    /// version it carries, so an unframed or unreadable payload reports `Undecodable`
    /// rather than borrowing the upgrade message.
    ///
    /// Every branch that refuses a file that DID exist logs at warn, because
    /// the user paid the read and got nothing back. Only the missing-file case
    /// stays quiet.
    pub fn load(
        target: CacheTarget<'_>,
        root: &Path,
        expected_config_hash: u64,
        max_size_bytes: usize,
    ) -> Result<Self, CacheRejection> {
        Self::load_counting_bytes(target, root, expected_config_hash, max_size_bytes).0
    }

    /// [`Self::load`], plus the number of cache bytes read from disk.
    ///
    /// The count is returned also when the cache is refused, because the run
    /// paid for the read either way. It is zero when no file was read.
    ///
    /// The read goes through [`CacheTarget::read_file`]: a file that resolves
    /// outside the base of `target`, a file that is not a regular file, and a
    /// file over the size ceiling are refused before a byte is read.
    pub fn load_counting_bytes(
        target: CacheTarget<'_>,
        root: &Path,
        expected_config_hash: u64,
        max_size_bytes: usize,
    ) -> (Result<Self, CacheRejection>, u64) {
        let safety_ceiling = max_size_bytes.max(DEFAULT_CACHE_MAX_SIZE);
        let data = match target.read_file(CACHE_FILE, safety_ceiling as u64) {
            Ok(data) => data,
            Err(refusal) if refusal.is_not_found() => return (Err(CacheRejection::Absent), 0),
            Err(ReadRefusal::TooLarge { max_bytes, .. }) => {
                let size_bytes = std::fs::metadata(target.dir().join(CACHE_FILE))
                    .map_or_else(|_| max_bytes.saturating_add(1), |meta| meta.len());
                tracing::warn!(
                    size_mb = size_bytes / (1024 * 1024),
                    ceiling_mb = max_bytes / (1024 * 1024),
                    "Cache file exceeds safety ceiling, ignoring"
                );
                return (
                    Err(CacheRejection::Oversize {
                        size_bytes,
                        ceiling_bytes: max_bytes,
                    }),
                    0,
                );
            }
            Err(refusal) => {
                tracing::warn!("Cache file could not be read, rebuilding: {refusal}");
                return (Err(CacheRejection::Unreadable), 0);
            }
        };
        let bytes_read = data.len() as u64;
        (
            Self::decode_loaded(&data, root, expected_config_hash),
            bytes_read,
        )
    }

    fn decode_loaded(
        data: &[u8],
        root: &Path,
        expected_config_hash: u64,
    ) -> Result<Self, CacheRejection> {
        let payload = read_header(data)?;
        let mut store: Self = match bitcode::decode(payload) {
            Ok(s) => s,
            Err(_) => {
                tracing::warn!(
                    "Cache file carries the current format version but its payload could not be \
                     decoded, rebuilding"
                );
                return Err(CacheRejection::Undecodable);
            }
        };
        // The header already agreed with `CACHE_VERSION`, so this catches only a
        // file whose header and payload disagree: a spliced or hand-edited blob.
        if store.version != CACHE_VERSION {
            tracing::warn!(
                cached_version = store.version,
                expected_version = CACHE_VERSION,
                "Cache header and payload declare different format versions, rebuilding"
            );
            return Err(CacheRejection::VersionMismatch);
        }
        if !store.entries.values().all(has_valid_line_offsets) {
            tracing::warn!("Cache file holds malformed line offsets, rebuilding");
            return Err(CacheRejection::Undecodable);
        }
        if store.config_hash != expected_config_hash {
            tracing::warn!(
                target: fallow_types::ANALYSIS_DIAGNOSTIC_LOG_TARGET,
                "Cache was built under different extraction config, rebuilding from cold"
            );
            return Err(CacheRejection::ConfigHashMismatch);
        }
        let current_root = normalise_root(root);
        if store.root != current_root {
            tracing::debug!(
                cached_root = %store.root,
                "Reusing a cache written under a different project root"
            );
            store.root = current_root;
        }
        Ok(store)
    }

    /// Save cache to disk with write-time size enforcement and atomic rename.
    /// A symlink that leaves the base of `target` stops the save before any
    /// write.
    pub fn save(
        &mut self,
        target: CacheTarget<'_>,
        config_hash: u64,
        max_size_bytes: usize,
    ) -> Result<(), String> {
        target
            .write_gitignore()
            .map_err(|e| format!("Failed to write cache .gitignore: {e}"))?;

        self.config_hash = config_hash;
        let initial_entries = self.entries.len();
        let mut encoded = self.encode();

        #[cfg(test)]
        LAST_WORKING_SET_EVICTED_COUNT.with(|count| count.set(0));

        let trigger = (max_size_bytes / 10_000).saturating_mul(EVICTION_TRIGGER_BPS);
        if encoded.len().saturating_add(CACHE_HEADER_LEN) > trigger {
            // The cap is a promise about the file, and the file carries the
            // header as well as the payload, so eviction aims below both.
            let target = (max_size_bytes / 10_000)
                .saturating_mul(EVICTION_TARGET_BPS)
                .saturating_sub(CACHE_HEADER_LEN);
            // The working set of the latest run may fill the whole cap.
            let working_set = max_size_bytes.saturating_sub(CACHE_HEADER_LEN);
            let (new_encoded, eviction) = self.evict_lru_to_target(target, working_set, encoded);
            encoded = new_encoded;

            #[cfg(test)]
            LAST_WORKING_SET_EVICTED_COUNT.with(|count| count.set(eviction.evicted));

            let evicted = initial_entries.saturating_sub(self.entries.len());
            let final_size = encoded.len();
            warn_working_set_evicted(&eviction, max_size_bytes);
            let significant_evicted =
                initial_entries.saturating_mul(EVICTION_SIGNIFICANT_BPS) / 10_000;
            if evicted >= significant_evicted && initial_entries > 0 {
                tracing::info!(
                    evicted_entries = evicted,
                    remaining_entries = self.entries.len(),
                    final_size_kb = final_size / 1024,
                    max_size_kb = max_size_bytes / 1024,
                    "Cache eviction: removed oldest entries to stay under cap"
                );
            } else {
                tracing::debug!(
                    evicted_entries = evicted,
                    remaining_entries = self.entries.len(),
                    final_size_kb = final_size / 1024,
                    max_size_kb = max_size_bytes / 1024,
                    "Cache eviction"
                );
            }
        }

        target
            .write_file_parts(CACHE_FILE, &[&header(self.version, &encoded), &encoded])
            .map_err(|e| format!("Failed to write cache file: {e}"))
    }

    /// Evict the entries that runs saw least recently until the re-encoded
    /// size is under `target_bytes` or only one entry remains.
    ///
    /// The entries with the newest seen stamp are the working set of the
    /// latest run, and they all share that one stamp. Eviction removes older
    /// entries down to `target_bytes` first. It removes working-set entries
    /// only down to `working_set_bytes`, which is the cap itself. The low
    /// target gives headroom for entries that other scopes add. The working
    /// set must not go down to the low target: a working set a little over
    /// the trigger then loses about 40 percent of its entries on every save,
    /// and the next run parses those files again. The tie order of the keys
    /// is stable, so the same entries go on each save and the rest stay hits.
    ///
    /// When every entry is in the working set and the store fits in the cap,
    /// nothing can go, so the size estimate of each entry is skipped.
    fn evict_lru_to_target(
        &mut self,
        target_bytes: usize,
        working_set_bytes: usize,
        encoded: Vec<u8>,
    ) -> (Vec<u8>, WorkingSetEviction) {
        if encoded.len() <= working_set_bytes && self.all_seen_together() {
            let eviction = WorkingSetEviction {
                entries: self.entries.len(),
                evicted: 0,
                encoded_bytes: encoded.len(),
            };
            return (encoded, eviction);
        }
        let mut order: Vec<(u64, String, usize)> = self
            .entries
            .iter()
            .map(|(key, entry)| {
                (
                    entry.last_seen_secs,
                    key.clone(),
                    bitcode::encode(entry)
                        .len()
                        .saturating_add(key.len())
                        .max(1),
                )
            })
            .collect();
        order.sort();
        let newest = order.last().map_or(0, |(seen, _, _)| *seen);
        let working_set_from = order.partition_point(|(seen, _, _)| *seen < newest);

        let estimated_total: usize = order
            .iter()
            .map(|(_, _, estimated_bytes)| estimated_bytes)
            .sum();
        let estimated_working_set: usize = order[working_set_from..]
            .iter()
            .map(|(_, _, estimated_bytes)| estimated_bytes)
            .sum();
        // The per-entry estimates overshoot the real encoding, so the share of
        // the real size gives the working-set size that a cap must hold.
        let working_set_encoded_bytes = (encoded.len() as u128)
            .saturating_mul(estimated_working_set as u128)
            .checked_div(estimated_total as u128)
            .map_or(encoded.len(), |bytes| {
                usize::try_from(bytes).unwrap_or(usize::MAX)
            });
        let mut cursor = EvictionCursor {
            idx: 0,
            estimated_remaining: estimated_total,
        };
        let mut encoded = encoded;
        if working_set_from > 0 {
            encoded = self.evict_order_range(
                &order,
                &mut cursor,
                working_set_from,
                target_bytes,
                encoded,
            );
        }
        let working_set_target = target_bytes.max(working_set_bytes);
        let working_set_evicted = if encoded.len() > working_set_target {
            let keep_newest_from = order.len().saturating_sub(1);
            let before_ws_idx = cursor.idx;
            encoded = self.evict_order_range(
                &order,
                &mut cursor,
                keep_newest_from,
                working_set_target,
                encoded,
            );
            cursor.idx.saturating_sub(before_ws_idx)
        } else {
            0
        };

        if encoded.len() > working_set_target && self.entries.len() == 1 {
            tracing::warn!(
                encoded_kb = encoded.len() / 1024,
                target_kb = working_set_target / 1024,
                "Single cache entry exceeds configured max; cache will overshoot the cap"
            );
        }
        let eviction = WorkingSetEviction {
            entries: order.len() - working_set_from,
            evicted: working_set_evicted,
            encoded_bytes: working_set_encoded_bytes,
        };
        (encoded, eviction)
    }

    /// Whether all entries have the same seen stamp.
    fn all_seen_together(&self) -> bool {
        let mut stamps = self.entries.values().map(|entry| entry.last_seen_secs);
        stamps
            .next()
            .is_none_or(|first| stamps.all(|stamp| stamp == first))
    }

    /// Remove entries in `order` from `cursor.idx` up to (not including)
    /// `end` until the re-encoded size is under `target_bytes`.
    fn evict_order_range(
        &mut self,
        order: &[(u64, String, usize)],
        cursor: &mut EvictionCursor,
        end: usize,
        target_bytes: usize,
        mut encoded: Vec<u8>,
    ) -> Vec<u8> {
        const MAX_REFINEMENT_PASSES: usize = 2;
        const ESTIMATE_SAFETY_BPS: usize = 9_800;
        for _ in 0..MAX_REFINEMENT_PASSES {
            if encoded.len() <= target_bytes || cursor.idx >= end {
                return encoded;
            }

            let estimated_budget = estimated_eviction_budget(
                cursor.estimated_remaining,
                target_bytes,
                encoded.len(),
                ESTIMATE_SAFETY_BPS,
            );
            let start_idx = cursor.idx;
            while cursor.idx < end && cursor.estimated_remaining > estimated_budget {
                self.evict_at(order, cursor);
            }
            if cursor.idx == start_idx {
                self.evict_at(order, cursor);
            }
            encoded = self.encode();
        }

        if encoded.len() > target_bytes && cursor.idx < end {
            let conservative_budget = target_bytes / 2;
            while cursor.idx < end && cursor.estimated_remaining > conservative_budget {
                self.evict_at(order, cursor);
            }
            encoded = self.encode();
        }

        // Per-entry encodings are deliberately conservative, but keep the
        // configured cap exact if a future bitcode layout violates that
        // estimate. This safety path runs only after byte-aware retention had
        // three opportunities to preserve a recent suffix.
        if encoded.len() > target_bytes && cursor.idx < end {
            while cursor.idx < end {
                self.evict_at(order, cursor);
            }
            encoded = self.encode();
        }
        encoded
    }

    fn evict_at(&mut self, order: &[(u64, String, usize)], cursor: &mut EvictionCursor) {
        let (_, key, estimated_bytes) = &order[cursor.idx];
        self.entries.remove(key);
        cursor.estimated_remaining = cursor.estimated_remaining.saturating_sub(*estimated_bytes);
        cursor.idx += 1;
    }

    fn encode(&self) -> Vec<u8> {
        #[cfg(test)]
        FULL_STORE_ENCODE_COUNT.with(|count| count.set(count.get() + 1));
        bitcode::encode(self)
    }

    #[cfg(test)]
    pub(super) fn reset_full_store_encode_count() {
        FULL_STORE_ENCODE_COUNT.with(|count| count.set(0));
    }

    #[cfg(test)]
    pub(super) fn full_store_encode_count() -> usize {
        FULL_STORE_ENCODE_COUNT.with(Cell::get)
    }

    #[cfg(test)]
    pub(super) fn reset_last_working_set_evicted_count() {
        LAST_WORKING_SET_EVICTED_COUNT.with(|count| count.set(0));
    }

    #[cfg(test)]
    pub(super) fn last_working_set_evicted_count() -> usize {
        LAST_WORKING_SET_EVICTED_COUNT.with(Cell::get)
    }

    /// Use a root-relative key where possible. Convert Windows separators
    /// to slashes, preserving literal backslashes on Unix.
    ///
    /// A path outside the root keeps its own normalised spelling. It is still
    /// stable within one root, which is all a lookup needs, and no root-
    /// relative spelling of it exists to prefer.
    fn key_for<'a>(&self, path: &'a Path) -> Cow<'a, str> {
        match normalized_path(path) {
            Cow::Borrowed(text) => Cow::Borrowed(self.relative_key(text)),
            Cow::Owned(text) => Cow::Owned(self.relative_key(&text).to_owned()),
        }
    }

    fn relative_key<'a>(&self, text: &'a str) -> &'a str {
        if self.root.is_empty() {
            return text;
        }
        text.strip_prefix(&self.root)
            .and_then(|rest| rest.strip_prefix('/'))
            .unwrap_or(text)
    }

    /// Look up a cached module by path and content hash.
    /// Returns None if not cached or hash mismatch.
    #[must_use]
    pub fn get(&self, path: &Path, content_hash: u64) -> Option<&CachedModule> {
        let entry = self.get_by_path_only(path)?;
        if entry.content_hash == content_hash {
            Some(entry)
        } else {
            None
        }
    }

    /// Insert or update a cached module.
    pub fn insert(&mut self, path: &Path, module: CachedModule) {
        let key = self.key_for(path);
        self.entries.insert(key.into_owned(), module);
    }

    /// Replace the source fingerprint of the entry for `path`, and keep the
    /// rest of the entry.
    ///
    /// A fresh checkout or a restored cache moves the file timestamps but not
    /// the content. Rebuilding such an entry from the module copies every
    /// extracted fact again, so a caller whose content hash still matches
    /// refreshes only the metadata. Returns `false` when no entry exists.
    pub fn refresh_fingerprint(
        &mut self,
        path: &Path,
        fingerprint: fallow_types::source_fingerprint::SourceFingerprint,
    ) -> bool {
        let key = self.key_for(path);
        let Some(entry) = self.entries.get_mut(key.as_ref()) else {
            return false;
        };
        entry.mtime_ns = fingerprint.mtime_ns;
        entry.ctime_ns = fingerprint.ctime_ns;
        entry.file_size = fingerprint.file_size;
        true
    }

    /// Store the module for `path` and return whether the store changed.
    ///
    /// Reuse blocks only when the content matches and the reader accepted
    /// the entry. A rejected entry can contain a corrupt optional block
    /// that this run did not extract.
    ///
    /// For a reusable entry, refresh the fingerprint if necessary. If a
    /// pass adds facts, keep the blocks from passes that this run skipped.
    pub fn record_module(
        &mut self,
        path: &Path,
        module: &crate::ModuleInfo,
        fingerprint: fallow_types::source_fingerprint::SourceFingerprint,
        needs: crate::ParseNeeds,
    ) -> bool {
        let key = self.key_for(path);
        let Some(cached) = self.entries.get_mut(key.as_ref()).filter(|cached| {
            cached.content_hash == module.content_hash && cached.rejected.get().is_none()
        }) else {
            self.entries.insert(
                key.into_owned(),
                module_to_cached(module, fingerprint, needs),
            );
            return true;
        };
        if cached.extracted().covers(needs) {
            return cached.source_fingerprint() != fingerprint
                && self.refresh_fingerprint(path, fingerprint);
        }
        let mut refreshed = module_to_cached(module, fingerprint, needs);
        refreshed.complexity = refreshed.complexity.or_else(|| cached.complexity.take());
        refreshed.call_facts = refreshed.call_facts.or_else(|| cached.call_facts.take());
        refreshed.flags = refreshed.flags.or_else(|| cached.flags.take());
        refreshed.component_contracts = refreshed
            .component_contracts
            .or_else(|| cached.component_contracts.take());
        refreshed.test_signals = refreshed
            .test_signals
            .or_else(|| cached.test_signals.take());
        refreshed.checked_creates = refreshed
            .checked_creates
            .or_else(|| cached.checked_creates.take());
        refreshed.security = refreshed.security.or_else(|| cached.security.take());
        *cached = refreshed;
        true
    }

    /// Look up a cached module by path only (ignoring hash).
    #[must_use]
    pub fn get_by_path_only(&self, path: &Path) -> Option<&CachedModule> {
        self.entries.get(self.key_for(path).as_ref())
    }

    /// Remove cache entries for files that no longer exist on disk, and mark
    /// the entries for every discovered file as seen by this run.
    ///
    /// Returns `true` when any entry was removed. The seen stamp alone does
    /// not make the store dirty: a run that saves nothing else does not
    /// rewrite the whole blob to persist it, and the next run that saves
    /// stamps the same files again.
    ///
    /// The seen stamp orders eviction. A file that every run discovers keeps a
    /// current stamp even when it never changes, so `evict_lru_to_target`
    /// removes the entries that only another scope reads before it removes
    /// the files that this scope reads on every run.
    ///
    /// The predicate is deliberately "still exists", not "was discovered by
    /// this run". Discovery is scoped: `--production` drops test and story
    /// files, `--root` narrows to a subtree, and `ignorePatterns` differs per
    /// command. Evicting whatever the current scope did not walk meant one
    /// `--production` run threw away the entries for every test file, and the
    /// next full run reparsed them from cold. A broken symlink also counts
    /// as present, so the existence check uses `symlink_metadata`.
    pub fn retain_paths(&mut self, files: &[fallow_types::discover::DiscoveredFile]) -> bool {
        use rustc_hash::FxHashSet;
        let current_keys: FxHashSet<String> = files
            .iter()
            .map(|f| self.key_for(&f.path).into_owned())
            .collect();
        let before = self.entries.len();
        let root = Path::new(&self.root);
        let now = super::conversion::current_unix_seconds();
        let mut folded = None;
        self.entries.retain(|key, entry| {
            if current_keys.contains(key) {
                entry.last_seen_secs = now;
                return true;
            }
            let path = root.join(key);
            if std::fs::symlink_metadata(&path).is_err() {
                return false;
            }
            // On case-insensitive volumes the old spelling still resolves
            // after a rename. Check the directory only for possible aliases.
            let spellings = folded.get_or_insert_with(|| {
                current_keys
                    .iter()
                    .map(|k| (k.to_lowercase(), k))
                    .collect::<FxHashMap<_, _>>()
            });
            spellings
                .get(&key.to_lowercase())
                .is_none_or(|current| has_exact_spelling(&path, &root.join(current)))
        });
        self.entries.len() != before
    }

    /// Number of cached entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the cache is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Position in the sorted eviction order, and the estimated size of the
/// entries that remain.
struct EvictionCursor {
    idx: usize,
    estimated_remaining: usize,
}

/// Marker written ahead of every cache payload so the format version can be
/// read without decoding the payload it describes.
///
/// Constant across format bumps: only the version field beside it moves. That
/// lets future upgrades report an explicit version mismatch; older unframed
/// caches still report an ambiguous decode failure.
const CACHE_MAGIC: [u8; 4] = *b"FLWX";

/// Bytes the framing adds ahead of the payload: the magic, a little-endian
/// `u32` format version and a little-endian `u64` checksum of the payload.
pub(super) const CACHE_HEADER_LEN: usize = CACHE_MAGIC.len() + size_of::<u32>() + size_of::<u64>();

/// The format header for an encoded payload.
///
/// The version comes from the store being written rather than from the
/// constant, so the header always describes the payload behind it.
fn header(version: u32, payload: &[u8]) -> [u8; CACHE_HEADER_LEN] {
    let mut header = [0; CACHE_HEADER_LEN];
    let (magic, rest) = header.split_at_mut(CACHE_MAGIC.len());
    let (declared_version, checksum) = rest.split_at_mut(size_of::<u32>());
    magic.copy_from_slice(&CACHE_MAGIC);
    declared_version.copy_from_slice(&version.to_le_bytes());
    checksum.copy_from_slice(&xxh3_64(payload).to_le_bytes());
    header
}

/// The bytes of a cache file with `payload`.
#[cfg(test)]
pub(super) fn framed(version: u32, payload: &[u8]) -> Vec<u8> {
    [header(version, payload).as_slice(), payload].concat()
}

/// Split a cache file into its declared version and its payload, refusing
/// anything this binary cannot read WITHOUT decoding it first.
///
/// The version check has to come first: a format bump changes the encoded
/// shape, so a blob from the previous release fails to decode and a version
/// comparison made after the decode is unreachable on the one event that
/// triggers it most, an upgrade.
///
/// A recognized header exposes a version mismatch without decoding. Releases
/// before framing wrote raw payloads, so a missing header cannot distinguish
/// an older cache from foreign or damaged data. `Undecodable` keeps that
/// uncertainty explicit and the next successful run replaces the blob.
///
/// A payload with one changed bit can still decode, into another export name
/// or another flag. The checksum refuses such a payload.
fn read_header(data: &[u8]) -> Result<&[u8], CacheRejection> {
    let too_short = || {
        tracing::warn!("Cache file is too short to carry a format header, rebuilding");
        CacheRejection::Undecodable
    };
    let (declared_magic, rest) = data
        .split_first_chunk::<{ CACHE_MAGIC.len() }>()
        .ok_or_else(too_short)?;
    let (declared_version, rest) = rest
        .split_first_chunk::<{ size_of::<u32>() }>()
        .ok_or_else(too_short)?;
    if *declared_magic != CACHE_MAGIC {
        tracing::warn!("Cache file does not carry fallow's cache framing, rebuilding");
        return Err(CacheRejection::Undecodable);
    }
    let declared = u32::from_le_bytes(*declared_version);
    if declared != CACHE_VERSION {
        tracing::warn!(
            cached_version = declared,
            expected_version = CACHE_VERSION,
            "Cache format upgraded, rebuilding (one-time cost after version bump)"
        );
        return Err(CacheRejection::VersionMismatch);
    }
    // Another version can have another header, so the checksum comes last.
    let (declared_checksum, payload) = rest
        .split_first_chunk::<{ size_of::<u64>() }>()
        .ok_or_else(too_short)?;
    if u64::from_le_bytes(*declared_checksum) != xxh3_64(payload) {
        tracing::warn!("Cache file is damaged: its checksum does not match, rebuilding");
        return Err(CacheRejection::Undecodable);
    }
    Ok(payload)
}

pub(super) fn estimated_eviction_budget(
    estimated_remaining: usize,
    target_bytes: usize,
    encoded_bytes: usize,
    safety_bps: usize,
) -> usize {
    if encoded_bytes == 0 {
        return 0;
    }

    const BASIS_POINTS: u128 = 10_000;
    let scaled = estimated_remaining as u128 * target_bytes as u128 / encoded_bytes as u128;
    let safety = (safety_bps as u128).min(BASIS_POINTS);
    let budget = scaled / BASIS_POINTS * safety + scaled % BASIS_POINTS * safety / BASIS_POINTS;
    budget.min(usize::MAX as u128) as usize
}

// Distinct files can differ only in case on a case-sensitive volume.
// Keep the cached spelling if both names exist or the directory is unreadable.
fn has_exact_spelling(path: &Path, current: &Path) -> bool {
    path.ancestors().zip(current.ancestors()).all(|(old, new)| {
        let (Some(name), Some(parent)) = (old.file_name(), old.parent()) else {
            return true;
        };
        new.file_name() == Some(name)
            || std::fs::read_dir(parent).map_or(true, |mut entries| {
                entries.any(|entry| entry.map_or(true, |entry| entry.file_name() == name))
            })
    })
}

// A backslash is an ordinary filename character on Unix (#6825).
fn normalized_path(path: &Path) -> Cow<'_, str> {
    let text = path.to_string_lossy();
    if cfg!(windows) && text.contains('\\') {
        Cow::Owned(text.replace('\\', "/"))
    } else {
        text
    }
}

/// Normalise a project root for storage and prefix stripping: forward slashes,
/// no trailing separator. An empty root disables stripping, which is what a
/// default-constructed store gets.
fn normalise_root(root: &Path) -> String {
    let mut text = normalized_path(root).into_owned();
    if text.ends_with('/') {
        text.pop();
    }
    text
}

impl Default for CacheStore {
    fn default() -> Self {
        Self::new(Path::new(""))
    }
}
