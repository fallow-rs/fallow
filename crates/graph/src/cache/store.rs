//! Persisted graph-cache store: coarse all-or-nothing load / save of a
//! previously-built [`ModuleGraph`].
//!
//! Mirrors the extraction cache store (`fallow_extract::cache::store`): the
//! payload is postcard-encoded. The store writes it to a uniquely named temp
//! file and renames that file into place, without fsync. It also writes a
//! `.gitignore`, so `.fallow/` is never committed. Every IO error is
//! swallowed (the graph cache is best-effort and must never fail analysis); a
//! corrupt or version-mismatched file misses and the graph is rebuilt fresh, but the
//! loader names WHY it missed through [`CacheRejection`] so the run can report
//! a refusal instead of leaving it indistinguishable from a first run.

use fallow_io::path_guard::CacheTarget;
use fallow_types::cache_rejection::CacheRejection;
use serde::{Deserialize, Serialize};
use xxhash_rust::xxh3::xxh3_64;

use super::{CachedResolvedProject, GRAPH_CACHE_VERSION, GraphCacheManifest};
use crate::graph::ModuleGraph;

/// Filename of the persisted graph cache inside the cache directory.
pub const GRAPH_CACHE_FILE: &str = "graph-cache.bin";

/// The size limit of the graph cache file. The graph of a large monorepo
/// stays far below it, and a larger file is not read.
const MAX_GRAPH_CACHE_SIZE: u64 = 1024 * 1024 * 1024;

/// On-disk graph cache entry: a manifest plus the graph it validates.
#[derive(Serialize, Deserialize)]
pub struct GraphCacheStore {
    /// Schema version. Checked on load; a mismatch misses so a stale file from
    /// an older binary is never deserialized into the wrong shape.
    pub version: u32,
    /// Inputs that must match the current run for the graph to be trusted.
    pub manifest: GraphCacheManifest,
    /// The previously-built graph. Its `namespace_imported` bitset is
    /// `#[serde(skip)]`, so the loader reconstructs it from the edge set.
    pub graph: ModuleGraph,
    /// Resolver output aligned with the cached graph. Exact manifest hits use
    /// it alongside the graph; stable-key resolver hits remap it and rebuild
    /// the graph with current `FileId`s.
    pub resolved_project: CachedResolvedProject,
}

impl GraphCacheStore {
    /// Load the persisted graph cache from `cache_dir`.
    ///
    /// # Errors
    ///
    /// Returns the [`CacheRejection`] that decided against reuse: the file is
    /// missing, undecodable, or written for a different
    /// `GRAPH_CACHE_VERSION`. The caller compares the loaded manifest against
    /// the current inputs before trusting the graph or resolver payload, and
    /// reports its own rejection reason for that comparison.
    ///
    /// The version is read from the file header BEFORE the payload is
    /// decoded. A format bump changes the encoded shape, so a blob
    /// from the previous release fails to decode and a version comparison made
    /// afterwards is unreachable on the one event that triggers it most: an
    /// upgrade. `fallow doctor` reports this reason verbatim, so a routine
    /// version bump must not read as corruption, and a file that is not a
    /// fallow cache at all must not read as a version bump.
    ///
    /// A file that existed and was then refused logs at warn: the run paid the
    /// read and the decode and reused nothing. A missing file stays quiet.
    ///
    /// The read goes through [`CacheTarget::read_file`]: a file that resolves
    /// outside the base of `target`, a file that is not a regular file, and a
    /// file over 1 GiB are refused before a byte is read.
    pub fn load(target: CacheTarget<'_>) -> Result<Self, CacheRejection> {
        let data = target
            .read_file(GRAPH_CACHE_FILE, MAX_GRAPH_CACHE_SIZE)
            .map_err(|refusal| {
                if refusal.is_not_found() {
                    return CacheRejection::Absent;
                }
                tracing::warn!("Graph cache could not be read, rebuilding: {refusal}");
                CacheRejection::Unreadable
            })?;
        let payload = read_header(&data)?;
        let mut store: Self = match postcard::from_bytes(payload) {
            Ok(store) => store,
            Err(_) => {
                tracing::warn!(
                    "Graph cache carries the current format version but its payload could not be \
                     decoded, rebuilding"
                );
                return Err(CacheRejection::Undecodable);
            }
        };
        // The header already agreed with `GRAPH_CACHE_VERSION`, so this catches
        // only a file whose header and payload disagree.
        if store.version != GRAPH_CACHE_VERSION {
            tracing::warn!(
                cached_version = store.version,
                expected_version = GRAPH_CACHE_VERSION,
                "Graph cache header and payload declare different format versions, rebuilding"
            );
            return Err(CacheRejection::VersionMismatch);
        }
        // `namespace_imported` is `#[serde(skip)]`; rebuild it from the persisted
        // edges so the loaded graph is byte-identical to a fresh build.
        store.graph.reconstruct_namespace_imported();
        Ok(store)
    }

    /// Persist this graph cache to the cache directory of `target`, best-effort.
    ///
    /// Creates the cache directory, writes a `.gitignore`, encodes the store
    /// with postcard, and writes `graph-cache.bin` atomically. Every IO error
    /// is logged at debug and swallowed; the graph cache must never fail the
    /// surrounding analysis run.
    ///
    /// A symlink that leaves the base of `target` skips the save.
    ///
    /// Returns true when the cache file is written.
    pub fn save(&self, target: CacheTarget<'_>) -> bool {
        if let Err(error) = target.check(&target.dir().join(GRAPH_CACHE_FILE)) {
            tracing::debug!("Skipped the graph cache save: {error}");
            return false;
        }
        if let Err(error) = target.write_gitignore() {
            tracing::debug!("Failed to write graph cache .gitignore: {error}");
            // Continue: a missing .gitignore does not invalidate the cache file.
        }

        let encoded = match postcard::to_allocvec(self) {
            Ok(bytes) => bytes,
            Err(error) => {
                tracing::debug!("Failed to encode graph cache: {error}");
                return false;
            }
        };

        if let Err(error) = target.write_file(GRAPH_CACHE_FILE, &framed(self.version, &encoded)) {
            tracing::debug!("Failed to write graph cache: {error}");
            return false;
        }
        true
    }

    /// Remove the graph cache from the cache directory of `target`,
    /// best-effort, for a run whose result must not be stored. Without this,
    /// each later run reads and decodes an old file that it cannot use.
    ///
    /// A symlink that leaves the base of `target` skips the removal.
    pub fn remove(target: CacheTarget<'_>) {
        let path = target.dir().join(GRAPH_CACHE_FILE);
        let result = target
            .check(&path)
            .and_then(|()| std::fs::remove_file(&path));
        if let Err(error) = result
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::debug!("Failed to remove graph cache: {error}");
        }
    }
}

/// Marker written ahead of new graph-cache payload so the format version can
/// be read without decoding the payload it describes.
///
/// Constant across format bumps: only the version field beside it moves. That
/// lets future upgrades report an explicit version mismatch; older unframed
/// caches still report an ambiguous decode failure.
const GRAPH_CACHE_MAGIC: [u8; 4] = *b"FLWG";

/// Bytes the framing adds ahead of the payload: the magic, a little-endian
/// `u32` format version and a little-endian `u64` checksum of the payload.
const GRAPH_CACHE_HEADER_LEN: usize = GRAPH_CACHE_MAGIC.len() + size_of::<u32>() + size_of::<u64>();

/// Prepend the format header to an encoded payload.
///
/// The version comes from the store being written rather than from the
/// constant, so the header always describes the payload behind it.
fn framed(version: u32, payload: &[u8]) -> Vec<u8> {
    let mut framed = Vec::with_capacity(GRAPH_CACHE_HEADER_LEN + payload.len());
    framed.extend_from_slice(&GRAPH_CACHE_MAGIC);
    framed.extend_from_slice(&version.to_le_bytes());
    framed.extend_from_slice(&xxh3_64(payload).to_le_bytes());
    framed.extend_from_slice(payload);
    framed
}

/// Split a cache file into its declared version and its payload, refusing
/// anything this binary cannot read WITHOUT decoding it first.
///
/// A recognized header exposes a version mismatch without decoding. Releases
/// before framing wrote raw payloads, so a missing header cannot distinguish
/// an older cache from foreign or damaged data. `Undecodable` keeps that
/// uncertainty explicit and the next successful run replaces the blob.
///
/// A payload with one changed bit can still decode, into another edge or
/// another flag. The checksum refuses such a payload.
fn read_header(data: &[u8]) -> Result<&[u8], CacheRejection> {
    let too_short = || {
        tracing::warn!("Graph cache is too short to carry a format header, rebuilding");
        CacheRejection::Undecodable
    };
    let (declared_magic, rest) = data
        .split_first_chunk::<{ GRAPH_CACHE_MAGIC.len() }>()
        .ok_or_else(too_short)?;
    let (declared_version, rest) = rest
        .split_first_chunk::<{ size_of::<u32>() }>()
        .ok_or_else(too_short)?;
    if *declared_magic != GRAPH_CACHE_MAGIC {
        tracing::warn!("Graph cache does not carry fallow's cache framing, rebuilding");
        return Err(CacheRejection::Undecodable);
    }
    let declared = u32::from_le_bytes(*declared_version);
    if declared != GRAPH_CACHE_VERSION {
        tracing::warn!(
            cached_version = declared,
            expected_version = GRAPH_CACHE_VERSION,
            "Graph cache format upgraded, rebuilding (one-time cost after version bump)"
        );
        return Err(CacheRejection::VersionMismatch);
    }
    // Another version can have another header, so the checksum comes last.
    let (declared_checksum, payload) = rest
        .split_first_chunk::<{ size_of::<u64>() }>()
        .ok_or_else(too_short)?;
    if u64::from_le_bytes(*declared_checksum) != xxh3_64(payload) {
        tracing::warn!("Graph cache is damaged: its checksum does not match, rebuilding");
        return Err(CacheRejection::Undecodable);
    }
    Ok(payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Unframed data may come from a release predating the header. Its origin
    /// is unknown, so the error does not establish corruption.
    #[test]
    fn a_blob_without_fallows_framing_is_undecodable() {
        assert_eq!(
            read_header(b"written-by-an-older-build").err(),
            Some(CacheRejection::Undecodable)
        );
    }

    #[test]
    fn a_blob_too_short_to_carry_a_header_is_undecodable() {
        assert_eq!(
            read_header(&[0_u8; 3]).err(),
            Some(CacheRejection::Undecodable)
        );
    }

    #[test]
    fn a_header_declaring_another_version_is_refused_without_reading_the_payload() {
        let blob = framed(GRAPH_CACHE_VERSION + 1, b"payload");

        assert_eq!(
            read_header(&blob).err(),
            Some(CacheRejection::VersionMismatch)
        );
    }

    #[test]
    fn a_header_at_the_current_version_hands_back_the_payload_it_frames() {
        let blob = framed(GRAPH_CACHE_VERSION, b"payload");

        assert_eq!(read_header(&blob), Ok(b"payload".as_slice()));
    }

    /// A clone can hold a `graph-cache.bin` link. The loader reads no file
    /// that resolves outside the base of the cache directory.
    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_cache_file_link_out_of_the_cache_dir_is_not_read() {
        let temp = tempfile::tempdir().expect("temp");
        let dir = temp.path().join("cache");
        let outside = temp.path().join("outside");
        std::fs::create_dir_all(&dir).expect("cache dir");
        std::fs::create_dir_all(&outside).expect("outside dir");
        let file = outside.join(GRAPH_CACHE_FILE);
        std::fs::write(&file, framed(GRAPH_CACHE_VERSION, b"data")).expect("file");
        std::os::unix::fs::symlink(&file, dir.join(GRAPH_CACHE_FILE)).expect("link");

        assert_eq!(
            GraphCacheStore::load(CacheTarget::inside(&dir)).err(),
            Some(CacheRejection::Unreadable)
        );
    }
}
