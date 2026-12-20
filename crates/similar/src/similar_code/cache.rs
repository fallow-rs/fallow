//! Bounded persistent cache for source-derived local embeddings.

use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use fallow_engine::source::similar_code::SimilarCodeSourceDigest;
use rustc_hash::{FxHashMap, FxHashSet};
use sha2::{Digest, Sha256};

use super::protocol::{
    EMBEDDING_SEMANTICS_VERSION, EXTRACTION_SEMANTICS_VERSION, MODEL_DIMENSIONS, MODEL_ID,
    MODEL_MAX_TOKENS, MODEL_NORMALIZATION, MODEL_REVISION, WIRE_PROTOCOL_VERSION,
};

const MAGIC: &[u8; 4] = b"FSCV";
const VECTOR_CACHE_VERSION: u32 = 4000;
const TOKEN_TRUNCATED_FLAG: u8 = 1;
const MAX_CACHE_BYTES: usize = 64 * 1024 * 1024;
const HEADER_BYTES: usize = 8 + 4 + 4 + 4 + 4 + 32 + 4;
const MAX_TEMP_FILE_ATTEMPTS: usize = 32;
/// How long a save waits for a concurrent writer, for example a run in a
/// sibling worktree of the same repository.
const LOCK_WAIT: Duration = Duration::from_secs(10);
const LOCK_POLL: Duration = Duration::from_millis(20);

static CACHE_TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CacheLoadState {
    Disabled,
    Missing,
    Hit,
    Corrupt,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct CachedVector {
    pub(super) values: Vec<f32>,
    pub(super) token_truncated: bool,
}

#[derive(Debug, Clone)]
struct CacheLocation {
    root: PathBuf,
    path: PathBuf,
    lock_path: PathBuf,
    /// A checkout can acquire a Git repository after its first run.
    /// Its entries move to the repository store at the next save.
    legacy_path: Option<PathBuf>,
}

impl CacheLocation {
    /// The legacy store of this checkout, when it exists below trusted
    /// directories.
    fn legacy_store(&self) -> Option<&Path> {
        let legacy = self.legacy_path.as_deref()?;
        trusted_existing_parent(&self.root, legacy)
            .ok()?
            .then_some(legacy)
    }

    /// The persisted entries: the repository store merged with the legacy
    /// store of this checkout. The flag tells whether the legacy store had
    /// entries. An entry of the repository store wins.
    fn read(&self) -> (CacheRead, bool) {
        let shared = read_cache(&self.path);
        let legacy = match self.legacy_store().map(read_cache) {
            Some(CacheRead::Hit(entries)) if !entries.is_empty() => entries,
            _ => return (shared, false),
        };
        match shared {
            CacheRead::Hit(mut entries) => {
                for (digest, entry) in legacy {
                    entries.entry(digest).or_insert(entry);
                }
                (CacheRead::Hit(entries), true)
            }
            CacheRead::Missing | CacheRead::Corrupt => (CacheRead::Hit(legacy), true),
            CacheRead::Unsafe(problem) => (CacheRead::Unsafe(problem), false),
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct CacheSaveOutcome {
    pub(super) durable_writes: usize,
    pub(super) problem: Option<String>,
}

pub(super) struct VectorCache {
    location: Option<CacheLocation>,
    entries: FxHashMap<SimilarCodeSourceDigest, CachedVector>,
    active: FxHashSet<SimilarCodeSourceDigest>,
    pending: FxHashSet<SimilarCodeSourceDigest>,
    dirty: bool,
    disabled_problem: Option<String>,
    lock_wait: Duration,
    pub(super) load_state: CacheLoadState,
}

impl VectorCache {
    fn disabled(problem: Option<String>) -> Self {
        Self {
            location: None,
            entries: FxHashMap::default(),
            active: FxHashSet::default(),
            pending: FxHashSet::default(),
            dirty: false,
            disabled_problem: problem,
            lock_wait: LOCK_WAIT,
            load_state: CacheLoadState::Disabled,
        }
    }

    fn empty(location: CacheLocation, load_state: CacheLoadState) -> Self {
        Self {
            location: Some(location),
            entries: FxHashMap::default(),
            active: FxHashSet::default(),
            pending: FxHashSet::default(),
            dirty: load_state == CacheLoadState::Corrupt,
            disabled_problem: None,
            lock_wait: LOCK_WAIT,
            load_state,
        }
    }

    pub(super) fn load(provider_cache_dir: &Path, project_root: &Path, disabled: bool) -> Self {
        if disabled {
            return Self::disabled(None);
        }
        let location = match trusted_cache_location(provider_cache_dir, project_root) {
            Ok(location) => location,
            Err(problem) => return Self::disabled(Some(problem)),
        };
        let (read, legacy_entries) = location.read();
        match read {
            CacheRead::Missing => Self::empty(location, CacheLoadState::Missing),
            CacheRead::Corrupt => Self::empty(location, CacheLoadState::Corrupt),
            CacheRead::Unsafe(problem) => Self::disabled(Some(problem)),
            CacheRead::Hit(entries) => Self {
                // Entries of the legacy store move to the repository store
                // at the next save.
                dirty: legacy_entries,
                location: Some(location),
                entries,
                active: FxHashSet::default(),
                pending: FxHashSet::default(),
                disabled_problem: None,
                lock_wait: LOCK_WAIT,
                load_state: CacheLoadState::Hit,
            },
        }
    }

    pub(super) fn get(&mut self, digest: &SimilarCodeSourceDigest) -> Option<&CachedVector> {
        self.active.insert(*digest);
        self.entries.get(digest)
    }

    pub(super) fn insert(
        &mut self,
        digest: SimilarCodeSourceDigest,
        values: Vec<f32>,
        token_truncated: bool,
    ) -> bool {
        self.active.insert(digest);
        if self.location.is_none()
            || values.len() != MODEL_DIMENSIONS
            || values.iter().any(|value| !value.is_finite())
            || values.iter().all(|value| *value == 0.0)
        {
            return false;
        }
        let entry = CachedVector {
            values,
            token_truncated,
        };
        if self.entries.get(&digest) == Some(&entry) {
            return false;
        }
        self.entries.insert(digest, entry);
        self.pending.insert(digest);
        self.dirty = true;
        true
    }

    pub(super) fn save(&mut self) -> CacheSaveOutcome {
        let Some(location) = self.location.clone() else {
            return CacheSaveOutcome {
                durable_writes: 0,
                problem: self.disabled_problem.clone(),
            };
        };
        if !self.dirty {
            return CacheSaveOutcome::default();
        }
        if let Err(problem) = ensure_secure_parent(&location) {
            return CacheSaveOutcome {
                durable_writes: 0,
                problem: Some(problem),
            };
        }
        let _lock = match wait_for_cache_lock(&location.lock_path, self.lock_wait) {
            Ok(Some(lock)) => lock,
            Ok(None) => {
                return CacheSaveOutcome {
                    durable_writes: 0,
                    problem: Some(
                        "similar-code vector cache lock is contended; persistence was skipped"
                            .to_owned(),
                    ),
                };
            }
            Err(problem) => {
                return CacheSaveOutcome {
                    durable_writes: 0,
                    problem: Some(problem),
                };
            }
        };

        let (read, legacy_entries) = location.read();
        let disk_entries = match read {
            CacheRead::Hit(entries) => entries,
            CacheRead::Missing | CacheRead::Corrupt => FxHashMap::default(),
            CacheRead::Unsafe(problem) => {
                return CacheSaveOutcome {
                    durable_writes: 0,
                    problem: Some(problem),
                };
            }
        };
        let mut merged = disk_entries.clone();
        for digest in &self.active {
            if let Some(entry) = self.entries.get(digest) {
                merged.insert(*digest, entry.clone());
            }
        }
        let ordered = select_entries(&merged, &self.active, max_records());
        let durable_writes = ordered
            .iter()
            .filter(|(digest, entry)| {
                self.pending.contains(digest) && disk_entries.get(digest) != Some(entry)
            })
            .count();
        let bytes = encode_ordered(&ordered);
        if let Err(error) = atomic_replace_cache_no_follow(&location.path, &bytes) {
            return CacheSaveOutcome {
                durable_writes: 0,
                problem: Some(format!(
                    "failed to publish similar-code vector cache {}: {error}",
                    location.path.display()
                )),
            };
        }

        if legacy_entries && let Some(legacy) = location.legacy_store() {
            // The repository store now holds these entries. A failed removal
            // only repeats the merge at the next save.
            let _ = remove_cache_file(legacy);
        }

        self.entries = ordered.into_iter().collect();
        self.pending.clear();
        self.dirty = false;
        CacheSaveOutcome {
            durable_writes,
            problem: None,
        }
    }
}

/// Keep the permanent lock files in place so concurrent writers always
/// contend on the same inode, even after the vectors are gone.
pub(super) fn clear(provider_cache_dir: &Path, project_root: &Path) -> Result<bool, String> {
    let scope = checked_cache_scope(provider_cache_dir, project_root)?;
    let mut stores = Vec::new();
    for layout in [VectorLayout::V3, VectorLayout::V4] {
        let base = layout.base(&scope.root);
        for wire in directories(&scope.root, &base, is_wire_version)? {
            for namespace in std::iter::once(&scope.checkout).chain(&scope.repository) {
                for revision in directories(&scope.root, &wire.join(namespace), |_| true)? {
                    let path = revision.join("vectors.bin");
                    if regular_cache_file(&path)?
                        || regular_cache_file(&revision.join("vectors.lock"))?
                    {
                        stores.push(path);
                    }
                }
            }
        }
    }

    stores.sort_unstable();
    let mut locked = Vec::with_capacity(stores.len());
    for path in &stores {
        if !trusted_existing_parent(&scope.root, path)? {
            return Err(format!(
                "similar-code vector cache directory disappeared for {}",
                path.display()
            ));
        }
        let Some(lock) = try_cache_lock(&path.with_file_name("vectors.lock"))? else {
            return Err(
                "similar-code vector cache lock is contended; retry cache clear".to_owned(),
            );
        };
        locked.push((path, lock));
    }
    let mut removed = false;
    for (path, _) in &locked {
        if trusted_existing_parent(&scope.root, path)? {
            removed |= remove_cache_file(path)?;
        }
    }
    Ok(removed)
}

fn is_wire_version(name: &std::ffi::OsStr) -> bool {
    name.as_encoded_bytes()
        .strip_prefix(b"v")
        .is_some_and(|digits| !digits.is_empty() && digits.iter().all(u8::is_ascii_digit))
}

/// Inspect only matching children. In particular, never enumerate sibling
/// namespaces within a wire directory.
fn directories(
    root: &Path,
    parent: &Path,
    matches: impl Fn(&std::ffi::OsStr) -> bool,
) -> Result<Vec<PathBuf>, String> {
    if !trusted_directory(root, parent)? {
        return Ok(Vec::new());
    }
    let failure = |error| {
        format!(
            "failed to list similar-code vector cache {}: {error}",
            parent.display()
        )
    };
    let mut result = Vec::new();
    for entry in std::fs::read_dir(parent).map_err(failure)? {
        let entry = entry.map_err(failure)?;
        if !matches(&entry.file_name()) {
            continue;
        }
        let kind = entry.file_type().map_err(failure)?;
        if kind.is_symlink() {
            return Err(format!(
                "similar-code vector cache directory {} is not trusted",
                entry.path().display()
            ));
        }
        if kind.is_dir() {
            result.push(entry.path());
        }
    }
    Ok(result)
}

#[expect(
    clippy::filetype_is_file,
    reason = "cache mutation accepts only regular files and rejects symlinks and special files"
)]
fn regular_cache_file(path: &Path) -> Result<bool, String> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(format!(
                "failed to inspect similar-code vector cache {}: {error}",
                path.display()
            ));
        }
    };
    if !metadata.file_type().is_file() {
        return Err(format!(
            "similar-code vector cache {} is not a regular file",
            path.display()
        ));
    }
    Ok(true)
}

fn remove_cache_file(path: &Path) -> Result<bool, String> {
    if !regular_cache_file(path)? {
        return Ok(false);
    }
    std::fs::remove_file(path).map_err(|error| {
        format!(
            "failed to remove similar-code vector cache {}: {error}",
            path.display()
        )
    })?;
    Ok(true)
}

pub(super) fn parameter_digest() -> [u8; 32] {
    parameter_digest_for(EMBEDDING_SEMANTICS_VERSION)
}

fn parameter_digest_for(embedding_semantics_version: u32) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(MODEL_ID.as_bytes());
    hasher.update([0]);
    hasher.update(MODEL_REVISION.as_bytes());
    hasher.update([0]);
    hasher.update(MODEL_NORMALIZATION.as_bytes());
    hasher.update((MODEL_DIMENSIONS as u64).to_le_bytes());
    hasher.update((MODEL_MAX_TOKENS as u64).to_le_bytes());
    hasher.update(WIRE_PROTOCOL_VERSION.to_le_bytes());
    hasher.update(EXTRACTION_SEMANTICS_VERSION.to_le_bytes());
    hasher.update(embedding_semantics_version.to_le_bytes());
    hasher.finalize().into()
}

fn trusted_cache_location(
    provider_cache_dir: &Path,
    project_root: &Path,
) -> Result<CacheLocation, String> {
    trusted_location_for(provider_cache_dir, project_root, VectorLayout::V4)
}

#[derive(Clone, Copy)]
enum VectorLayout {
    V3,
    V4,
}

impl VectorLayout {
    fn base(self, root: &Path) -> PathBuf {
        let vectors = root.join("vectors");
        match self {
            Self::V3 => vectors,
            Self::V4 => vectors.join("fallow-4"),
        }
    }
}

struct CacheScope {
    root: PathBuf,
    checkout: String,
    repository: Option<String>,
}

fn checked_cache_scope(
    provider_cache_dir: &Path,
    project_root: &Path,
) -> Result<CacheScope, String> {
    if !provider_cache_dir.is_absolute() {
        return Err("similar-code vector persistence requires an absolute user cache".to_owned());
    }
    let cache_root = provider_cache_dir
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| "similar-code provider returned an invalid user cache path".to_owned())?;
    let metadata = std::fs::symlink_metadata(cache_root).map_err(|error| {
        format!(
            "similar-code user cache {} is unavailable: {error}",
            cache_root.display()
        )
    })?;
    if !metadata.file_type().is_dir() {
        return Err(format!(
            "similar-code user cache {} is not a trusted directory",
            cache_root.display()
        ));
    }
    let canonical_cache_root = dunce::canonicalize(cache_root).map_err(|error| {
        format!(
            "failed to resolve similar-code user cache {}: {error}",
            cache_root.display()
        )
    })?;
    let canonical_project = dunce::canonicalize(project_root).map_err(|error| {
        format!(
            "failed to resolve similar-code project root {}: {error}",
            project_root.display()
        )
    })?;
    if canonical_cache_root.starts_with(&canonical_project)
        || canonical_project.starts_with(&canonical_cache_root)
    {
        return Err(
            "similar-code vector persistence is disabled because the user cache overlaps the project"
                .to_owned(),
        );
    }

    Ok(CacheScope {
        root: canonical_cache_root,
        checkout: project_namespace(&canonical_project),
        repository: fallow_io::path_guard::repository_common_dir(&canonical_project)
            .map(|dir| repository_namespace(&dir)),
    })
}

fn trusted_location_for(
    provider_cache_dir: &Path,
    project_root: &Path,
    layout: VectorLayout,
) -> Result<CacheLocation, String> {
    let scope = checked_cache_scope(provider_cache_dir, project_root)?;
    let wire = layout
        .base(&scope.root)
        .join(format!("v{WIRE_PROTOCOL_VERSION}"));
    let store = |namespace: &str| {
        wire.join(namespace)
            .join(MODEL_REVISION)
            .join("vectors.bin")
    };
    let checkout = store(&scope.checkout);
    // Source digests let worktrees of one repository share a store.
    let (path, legacy_path) = match scope.repository {
        Some(repository) => (store(&repository), Some(checkout)),
        None => (checkout, None),
    };
    Ok(CacheLocation {
        root: scope.root,
        lock_path: path.with_file_name("vectors.lock"),
        path,
        legacy_path,
    })
}

/// The namespace of the store that all worktrees of the repository with the
/// common Git directory `common_dir` share. The prefix keeps it apart from
/// the namespace of a checkout whose root path has the same bytes.
fn repository_namespace(common_dir: &Path) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"git-common-dir\0");
    hasher.update(common_dir.as_os_str().as_encoded_bytes());
    hex(&hasher.finalize())
}

fn project_namespace(project_root: &Path) -> String {
    let digest = Sha256::digest(project_root.as_os_str().as_encoded_bytes());
    hex(&digest)
}

fn ensure_secure_parent(location: &CacheLocation) -> Result<(), String> {
    let parent = location
        .path
        .parent()
        .ok_or_else(|| "similar-code vector cache has no parent directory".to_owned())?;
    let relative = parent
        .strip_prefix(&location.root)
        .map_err(|_| "similar-code vector cache escaped the verified user cache root".to_owned())?;
    let mut current = location.root.clone();
    for component in relative.components() {
        current.push(component);
        match std::fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_dir() => {}
            Ok(_) => {
                return Err(format!(
                    "similar-code vector cache directory {} is not trusted",
                    current.display()
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                match std::fs::create_dir(&current) {
                    Ok(()) => {}
                    // A concurrent run created it first; accept it only as
                    // a real directory.
                    Err(error)
                        if error.kind() == std::io::ErrorKind::AlreadyExists
                            && std::fs::symlink_metadata(&current)
                                .is_ok_and(|metadata| metadata.file_type().is_dir()) => {}
                    Err(error) => {
                        return Err(format!(
                            "failed to create similar-code vector cache {}: {error}",
                            current.display()
                        ));
                    }
                }
            }
            Err(error) => {
                return Err(format!(
                    "failed to inspect similar-code vector cache {}: {error}",
                    current.display()
                ));
            }
        }
    }
    Ok(())
}

/// Whether the parent directory of `path` exists, with every directory from
/// `root` down to it a real directory. A symlink or a special file in the
/// chain is an error, so a removal never follows a link out of the cache.
fn trusted_existing_parent(root: &Path, path: &Path) -> Result<bool, String> {
    let parent = path
        .parent()
        .ok_or_else(|| "similar-code vector cache has no parent directory".to_owned())?;
    trusted_directory(root, parent)
}

fn trusted_directory(root: &Path, parent: &Path) -> Result<bool, String> {
    let relative = parent
        .strip_prefix(root)
        .map_err(|_| "similar-code vector cache escaped the verified user cache root".to_owned())?;
    let mut current = root.to_path_buf();
    for component in relative.components() {
        current.push(component);
        match std::fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_dir() => {}
            Ok(_) => {
                return Err(format!(
                    "similar-code vector cache directory {} is not trusted",
                    current.display()
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => {
                return Err(format!(
                    "failed to inspect similar-code vector cache {}: {error}",
                    current.display()
                ));
            }
        }
    }
    Ok(true)
}

struct CacheLock(File);

impl Drop for CacheLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

#[expect(
    clippy::filetype_is_file,
    reason = "the advisory lock must be a regular file, never a symlink or special file"
)]
fn try_cache_lock(path: &Path) -> Result<Option<CacheLock>, String> {
    if let Ok(metadata) = std::fs::symlink_metadata(path)
        && !metadata.file_type().is_file()
    {
        return Err(format!(
            "similar-code vector cache lock {} is not a regular file",
            path.display()
        ));
    }
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
        .map_err(|error| {
            format!(
                "failed to open similar-code vector cache lock {}: {error}",
                path.display()
            )
        })?;
    match file.try_lock() {
        Ok(()) => Ok(Some(CacheLock(file))),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(error)) => Err(format!(
            "failed to lock similar-code vector cache {}: {error}",
            path.display()
        )),
    }
}

/// [`try_cache_lock`] that retries until `wait` passes.
fn wait_for_cache_lock(path: &Path, wait: Duration) -> Result<Option<CacheLock>, String> {
    let started = Instant::now();
    loop {
        if let Some(lock) = try_cache_lock(path)? {
            return Ok(Some(lock));
        }
        if started.elapsed() >= wait {
            return Ok(None);
        }
        std::thread::sleep(LOCK_POLL);
    }
}

enum CacheRead {
    Missing,
    Corrupt,
    Unsafe(String),
    Hit(FxHashMap<SimilarCodeSourceDigest, CachedVector>),
}

#[expect(
    clippy::filetype_is_file,
    reason = "cache reads accept only regular files and reject symlinks and special files"
)]
fn read_cache(path: &Path) -> CacheRead {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return CacheRead::Missing,
        Err(_) => return CacheRead::Corrupt,
    };
    if !metadata.file_type().is_file() {
        return CacheRead::Unsafe(format!(
            "similar-code vector cache {} is not a regular file; persistence was disabled",
            path.display()
        ));
    }
    if metadata.len() > MAX_CACHE_BYTES as u64 {
        return CacheRead::Corrupt;
    }
    match std::fs::read(path) {
        Ok(bytes) if bytes.starts_with(b"FSCVEC03") => CacheRead::Missing,
        Ok(bytes) if bytes.len() <= MAX_CACHE_BYTES => {
            decode_cache(&bytes).map_or(CacheRead::Corrupt, CacheRead::Hit)
        }
        Ok(_) | Err(_) => CacheRead::Corrupt,
    }
}

#[expect(
    clippy::filetype_is_file,
    reason = "cache publication accepts only regular destination files and rejects symlinks"
)]
fn atomic_replace_cache_no_follow(path: &Path, content: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "similar-code vector cache has no parent directory".to_owned())?;
    let mut temporary = None;
    for _ in 0..MAX_TEMP_FILE_ATTEMPTS {
        let sequence = CACHE_TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(
            ".vectors.bin.{}.{}.tmp",
            std::process::id(),
            sequence
        ));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => {
                temporary = Some((candidate, file));
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => {
                return Err(format!(
                    "failed to create temporary similar-code vector cache in {}: {error}",
                    parent.display()
                ));
            }
        }
    }
    let Some((temporary_path, mut temporary_file)) = temporary else {
        return Err(format!(
            "failed to reserve a temporary similar-code vector cache in {}",
            parent.display()
        ));
    };

    let publish = (|| {
        temporary_file.write_all(content).map_err(|error| {
            format!(
                "failed to write temporary similar-code vector cache {}: {error}",
                temporary_path.display()
            )
        })?;
        temporary_file.sync_all().map_err(|error| {
            format!(
                "failed to sync temporary similar-code vector cache {}: {error}",
                temporary_path.display()
            )
        })?;
        drop(temporary_file);

        match std::fs::symlink_metadata(path) {
            Ok(metadata) if metadata.file_type().is_file() => {
                std::fs::set_permissions(&temporary_path, metadata.permissions()).map_err(
                    |error| {
                        format!(
                            "failed to preserve similar-code vector cache permissions {}: {error}",
                            path.display()
                        )
                    },
                )?;
            }
            Ok(_) => {
                return Err(format!(
                    "similar-code vector cache {} is not a regular file; persistence was disabled",
                    path.display()
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!(
                    "failed to inspect similar-code vector cache {} before publication: {error}",
                    path.display()
                ));
            }
        }

        std::fs::rename(&temporary_path, path).map_err(|error| {
            format!(
                "failed to atomically replace similar-code vector cache {}: {error}",
                path.display()
            )
        })?;
        sync_cache_directory(parent)?;
        Ok(())
    })();

    if publish.is_err() {
        let _ = std::fs::remove_file(&temporary_path);
    }
    publish
}

#[cfg(unix)]
fn sync_cache_directory(path: &Path) -> Result<(), String> {
    File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| {
            format!(
                "failed to sync similar-code vector cache directory {}: {error}",
                path.display()
            )
        })
}

#[cfg(not(unix))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "the no-op platform implementation preserves the fallible Unix contract"
)]
fn sync_cache_directory(_path: &Path) -> Result<(), String> {
    Ok(())
}

fn record_bytes() -> usize {
    32 + 1 + MODEL_DIMENSIONS * std::mem::size_of::<f32>()
}

fn max_records() -> usize {
    MAX_CACHE_BYTES
        .saturating_sub(HEADER_BYTES)
        .checked_div(record_bytes())
        .unwrap_or(0)
}

fn select_entries(
    entries: &FxHashMap<SimilarCodeSourceDigest, CachedVector>,
    active: &FxHashSet<SimilarCodeSourceDigest>,
    limit: usize,
) -> Vec<(SimilarCodeSourceDigest, CachedVector)> {
    let mut active_entries = entries
        .iter()
        .filter(|(digest, _)| active.contains(digest))
        .map(|(digest, entry)| (*digest, entry.clone()))
        .collect::<Vec<_>>();
    let mut inactive_entries = entries
        .iter()
        .filter(|(digest, _)| !active.contains(digest))
        .map(|(digest, entry)| (*digest, entry.clone()))
        .collect::<Vec<_>>();
    active_entries.sort_by_key(|(digest, _)| *digest);
    inactive_entries.sort_by_key(|(digest, _)| *digest);
    active_entries.extend(inactive_entries);
    active_entries.truncate(limit);
    active_entries
}

#[cfg(test)]
fn encode_cache(
    entries: &FxHashMap<SimilarCodeSourceDigest, CachedVector>,
    active: &FxHashSet<SimilarCodeSourceDigest>,
) -> Vec<u8> {
    encode_ordered(&select_entries(entries, active, max_records()))
}

fn encode_ordered(entries: &[(SimilarCodeSourceDigest, CachedVector)]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(HEADER_BYTES + entries.len() * record_bytes());
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&VECTOR_CACHE_VERSION.to_le_bytes());
    bytes.extend_from_slice(&WIRE_PROTOCOL_VERSION.to_le_bytes());
    bytes.extend_from_slice(&EXTRACTION_SEMANTICS_VERSION.to_le_bytes());
    bytes.extend_from_slice(&EMBEDDING_SEMANTICS_VERSION.to_le_bytes());
    bytes.extend_from_slice(&(MODEL_DIMENSIONS as u32).to_le_bytes());
    bytes.extend_from_slice(&parameter_digest());
    bytes.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for (digest, entry) in entries {
        bytes.extend_from_slice(digest.as_bytes());
        bytes.push(u8::from(entry.token_truncated) * TOKEN_TRUNCATED_FLAG);
        for value in &entry.values {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
    }
    bytes
}

fn decode_cache(bytes: &[u8]) -> Option<FxHashMap<SimilarCodeSourceDigest, CachedVector>> {
    if bytes.len() < HEADER_BYTES || bytes.get(..MAGIC.len())? != MAGIC {
        return None;
    }
    let mut cursor = MAGIC.len();
    if take_u32(bytes, &mut cursor)? != VECTOR_CACHE_VERSION {
        return None;
    }
    let protocol = take_u32(bytes, &mut cursor)?;
    let extraction = take_u32(bytes, &mut cursor)?;
    let embedding = take_u32(bytes, &mut cursor)?;
    let dimensions = take_u32(bytes, &mut cursor)? as usize;
    let parameters: [u8; 32] = bytes.get(cursor..cursor + 32)?.try_into().ok()?;
    cursor += 32;
    let count = take_u32(bytes, &mut cursor)? as usize;
    if protocol != WIRE_PROTOCOL_VERSION
        || extraction != EXTRACTION_SEMANTICS_VERSION
        || embedding != EMBEDDING_SEMANTICS_VERSION
        || dimensions != MODEL_DIMENSIONS
        || parameters != parameter_digest()
        || count > max_records()
        || bytes.len() != HEADER_BYTES.checked_add(count.checked_mul(record_bytes())?)?
    {
        return None;
    }
    let mut entries = FxHashMap::default();
    for _ in 0..count {
        let digest = SimilarCodeSourceDigest::new(bytes.get(cursor..cursor + 32)?.try_into().ok()?);
        cursor += 32;
        let flags = *bytes.get(cursor)?;
        cursor += 1;
        if flags & !TOKEN_TRUNCATED_FLAG != 0 {
            return None;
        }
        let mut values = Vec::with_capacity(MODEL_DIMENSIONS);
        for _ in 0..MODEL_DIMENSIONS {
            let value = f32::from_le_bytes(bytes.get(cursor..cursor + 4)?.try_into().ok()?);
            cursor += 4;
            if !value.is_finite() {
                return None;
            }
            values.push(value);
        }
        if values.iter().all(|value| *value == 0.0) {
            return None;
        }
        let entry = CachedVector {
            values,
            token_truncated: flags & TOKEN_TRUNCATED_FLAG != 0,
        };
        if entries.insert(digest, entry).is_some() {
            return None;
        }
    }
    Some(entries)
}

fn take_u32(bytes: &[u8], cursor: &mut usize) -> Option<u32> {
    let value = u32::from_le_bytes(bytes.get(*cursor..*cursor + 4)?.try_into().ok()?);
    *cursor += 4;
    Some(value)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(
        String::with_capacity(bytes.len().saturating_mul(2)),
        |mut output, byte| {
            use std::fmt::Write as _;
            let _ = write!(output, "{byte:02x}");
            output
        },
    )
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "test fixture construction must fail immediately"
)]
mod tests {
    use super::*;

    struct Fixture {
        temp: tempfile::TempDir,
        provider_cache_dir: PathBuf,
        project_root: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let cache_root = temp.path().join("user-cache");
            let provider_cache_dir = cache_root.join("models").join(MODEL_REVISION);
            let project_root = temp.path().join("project");
            std::fs::create_dir_all(&cache_root).unwrap();
            std::fs::create_dir_all(&project_root).unwrap();
            Self {
                temp,
                provider_cache_dir,
                project_root,
            }
        }

        fn load(&self, disabled: bool) -> VectorCache {
            VectorCache::load(&self.provider_cache_dir, &self.project_root, disabled)
        }

        fn location(&self) -> CacheLocation {
            trusted_cache_location(&self.provider_cache_dir, &self.project_root).unwrap()
        }
    }

    fn vector(value: f32) -> Vec<f32> {
        vec![value; MODEL_DIMENSIONS]
    }

    fn entry(value: f32, token_truncated: bool) -> CachedVector {
        CachedVector {
            values: vector(value),
            token_truncated,
        }
    }

    fn entries(rows: &[(u8, f32)]) -> FxHashMap<SimilarCodeSourceDigest, CachedVector> {
        rows.iter()
            .map(|(digest, value)| {
                (
                    SimilarCodeSourceDigest::new([*digest; 32]),
                    entry(*value, false),
                )
            })
            .collect()
    }

    #[test]
    fn round_trip_uses_full_digest_and_versioned_parameters() {
        let digest = SimilarCodeSourceDigest::new([7; 32]);
        let mut values = FxHashMap::default();
        values.insert(digest, entry(0.25, true));
        let decoded = decode_cache(&encode_cache(&values, &FxHashSet::default())).unwrap();
        assert_eq!(decoded[&digest], entry(0.25, true));

        let mut drifted = encode_cache(&values, &FxHashSet::default());
        drifted[16] ^= 1;
        assert!(decode_cache(&drifted).is_none());
    }

    #[test]
    fn vectors_of_the_previous_embedding_semantics_are_not_loaded() {
        // Embedding semantics v2: macOS builds compute vectors with Accelerate,
        // so every v1 vector cache must clear one time.
        const PREVIOUS: u32 = 1;
        assert_eq!(EMBEDDING_SEMANTICS_VERSION, PREVIOUS + 1);

        let digest = SimilarCodeSourceDigest::new([6; 32]);
        let mut values = FxHashMap::default();
        values.insert(digest, entry(0.25, false));
        let mut previous = encode_cache(&values, &FxHashSet::default());
        previous[16..20].copy_from_slice(&PREVIOUS.to_le_bytes());
        previous[24..56].copy_from_slice(&parameter_digest_for(PREVIOUS));
        assert!(decode_cache(&previous).is_none());
    }

    #[test]
    fn zero_magnitude_cache_vectors_are_rejected() {
        let digest = SimilarCodeSourceDigest::new([8; 32]);
        let mut values = FxHashMap::default();
        values.insert(digest, entry(0.0, false));

        assert!(decode_cache(&encode_cache(&values, &FxHashSet::default())).is_none());
    }

    #[test]
    fn repository_local_cache_bytes_are_never_loaded() {
        let fixture = Fixture::new();
        let digest = SimilarCodeSourceDigest::new([9; 32]);
        let project_cache = fixture
            .project_root
            .join(".fallow/similar-code/v1/vectors.bin");
        std::fs::create_dir_all(project_cache.parent().unwrap()).unwrap();
        let mut values = FxHashMap::default();
        values.insert(digest, entry(0.5, false));
        std::fs::write(&project_cache, encode_cache(&values, &FxHashSet::default())).unwrap();

        let mut cache = fixture.load(false);
        assert_eq!(cache.load_state, CacheLoadState::Missing);
        assert!(cache.get(&digest).is_none());
        assert!(project_cache.exists());
    }

    #[test]
    fn project_overlapping_cache_disables_persistence_without_disabling_vectors() {
        let fixture = Fixture::new();
        let project_cache = fixture.project_root.join("cache");
        std::fs::create_dir_all(&project_cache).unwrap();
        let provider_cache_dir = project_cache.join("models").join(MODEL_REVISION);
        let mut cache = VectorCache::load(&provider_cache_dir, &fixture.project_root, false);
        assert_eq!(cache.load_state, CacheLoadState::Disabled);
        assert!(!cache.insert(SimilarCodeSourceDigest::new([1; 32]), vector(0.5), false));
        assert!(cache.save().problem.is_some());
    }

    #[cfg(unix)]
    #[test]
    fn project_namespace_preserves_non_utf8_path_identity() {
        use std::os::unix::ffi::OsStringExt as _;

        let left = PathBuf::from(std::ffi::OsString::from_vec(vec![b'/', 0xff]));
        let right = PathBuf::from(std::ffi::OsString::from_vec(vec![b'/', 0xfe]));
        assert_ne!(project_namespace(&left), project_namespace(&right));
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_user_cache_root_disables_persistence() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let actual = temp.path().join("actual-cache");
        let linked = temp.path().join("linked-cache");
        let project_root = temp.path().join("project");
        std::fs::create_dir_all(&actual).unwrap();
        std::fs::create_dir_all(&project_root).unwrap();
        symlink(&actual, &linked).unwrap();
        let provider_cache_dir = linked.join("models").join(MODEL_REVISION);

        let cache = VectorCache::load(&provider_cache_dir, &project_root, false);
        assert_eq!(cache.load_state, CacheLoadState::Disabled);
        assert!(
            cache
                .disabled_problem
                .unwrap()
                .contains("not a trusted directory")
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_cache_leaf_is_preserved_and_persistence_fails_closed() {
        use std::os::unix::fs::symlink;

        let fixture = Fixture::new();
        let location = fixture.location();
        ensure_secure_parent(&location).unwrap();
        let target = fixture.project_root.join("cache-symlink-target");
        std::fs::write(&target, b"must remain unchanged").unwrap();

        let mut cache = fixture.load(false);
        assert!(cache.insert(SimilarCodeSourceDigest::new([6; 32]), vector(0.5), false));
        symlink(&target, &location.path).unwrap();

        let outcome = cache.save();
        assert_eq!(outcome.durable_writes, 0);
        assert!(outcome.problem.unwrap().contains("not a regular file"));
        assert!(
            atomic_replace_cache_no_follow(&location.path, b"replacement")
                .unwrap_err()
                .contains("not a regular file")
        );
        assert_eq!(std::fs::read(&target).unwrap(), b"must remain unchanged");
        assert!(
            std::fs::symlink_metadata(&location.path)
                .unwrap()
                .file_type()
                .is_symlink()
        );

        let mut disabled = fixture.load(false);
        assert_eq!(disabled.load_state, CacheLoadState::Disabled);
        assert!(
            disabled
                .save()
                .problem
                .unwrap()
                .contains("persistence was disabled")
        );
    }

    #[test]
    fn save_rereads_and_merges_a_concurrent_writer() {
        let fixture = Fixture::new();
        let first = SimilarCodeSourceDigest::new([1; 32]);
        let second = SimilarCodeSourceDigest::new([2; 32]);
        let mut left = fixture.load(false);
        let mut right = fixture.load(false);
        assert!(left.insert(first, vector(0.25), true));
        assert!(right.insert(second, vector(0.5), false));
        assert_eq!(left.save().durable_writes, 1);
        assert_eq!(right.save().durable_writes, 1);

        let mut merged = fixture.load(false);
        assert_eq!(merged.get(&first), Some(&entry(0.25, true)));
        assert_eq!(merged.get(&second), Some(&entry(0.5, false)));
    }

    #[test]
    fn active_entries_win_deterministic_saturation() {
        let values = entries(&[(1, 0.1), (2, 0.2), (3, 0.3), (4, 0.4)]);
        let active = [
            SimilarCodeSourceDigest::new([3; 32]),
            SimilarCodeSourceDigest::new([4; 32]),
        ]
        .into_iter()
        .collect();
        let selected = select_entries(&values, &active, 3);
        let digests = selected
            .iter()
            .map(|(digest, _)| digest.as_bytes()[0])
            .collect::<Vec<_>>();
        assert_eq!(digests, vec![3, 4, 1]);
    }

    #[test]
    fn lock_contention_reports_no_durable_writes() {
        let fixture = Fixture::new();
        let location = fixture.location();
        ensure_secure_parent(&location).unwrap();
        let held = try_cache_lock(&location.lock_path).unwrap().unwrap();
        let mut cache = fixture.load(false);
        cache.lock_wait = Duration::ZERO;
        assert!(cache.insert(SimilarCodeSourceDigest::new([4; 32]), vector(0.25), false));
        let outcome = cache.save();
        assert_eq!(outcome.durable_writes, 0);
        assert!(outcome.problem.unwrap().contains("contended"));
        drop(held);
        assert_eq!(cache.save().durable_writes, 1);
    }

    #[test]
    fn v3_vectors_are_a_miss_then_the_rebuilt_cache_hits() {
        let fixture = Fixture::new();
        let location = fixture.location();
        ensure_secure_parent(&location).unwrap();
        let mut old = encode_cache(&entries(&[(7, 0.25)]), &FxHashSet::default());
        old[..8].copy_from_slice(b"FSCVEC03");
        let v3 = location
            .root
            .join("vectors")
            .join(format!("v{WIRE_PROTOCOL_VERSION}"))
            .join(project_namespace(
                &dunce::canonicalize(&fixture.project_root).unwrap(),
            ))
            .join(MODEL_REVISION)
            .join("vectors.bin");
        std::fs::create_dir_all(v3.parent().unwrap()).unwrap();
        std::fs::write(&v3, &old).unwrap();
        std::fs::write(&location.path, &old).unwrap();

        let digest = SimilarCodeSourceDigest::new([7; 32]);
        let mut cache = fixture.load(false);
        assert_eq!(cache.load_state, CacheLoadState::Missing);
        assert!(cache.get(&digest).is_none());
        assert!(cache.insert(digest, vector(0.5), false));
        assert_eq!(cache.save().durable_writes, 1);
        assert_eq!(fixture.load(false).get(&digest), Some(&entry(0.5, false)));
        assert_eq!(std::fs::read(v3).unwrap(), old);
    }

    #[test]
    fn corrupt_cache_is_rewritten_without_claiming_vector_writes() {
        let fixture = Fixture::new();
        let location = fixture.location();
        ensure_secure_parent(&location).unwrap();
        std::fs::write(&location.path, b"invalid cache").unwrap();

        let mut cache = fixture.load(false);
        assert_eq!(cache.load_state, CacheLoadState::Corrupt);
        assert_eq!(cache.save().durable_writes, 0);
        assert!(matches!(read_cache(&location.path), CacheRead::Hit(_)));
    }

    #[test]
    fn save_releases_the_advisory_lock_before_returning() {
        let fixture = Fixture::new();
        let mut cache = fixture.load(false);
        assert!(cache.insert(SimilarCodeSourceDigest::new([10; 32]), vector(0.5), false));
        assert_eq!(cache.save().durable_writes, 1);

        let location = fixture.location();
        let reacquired = try_cache_lock(&location.lock_path).unwrap().unwrap();
        drop(reacquired);
    }

    /// A main checkout at `<temp>/main` and a linked worktree at
    /// `<temp>/linked`, laid out as `git worktree add` writes them.
    fn linked_worktree_pair(temp: &Path) -> (PathBuf, PathBuf) {
        let main = temp.join("main");
        let linked = temp.join("linked");
        let admin = main.join(".git/worktrees/linked");
        std::fs::create_dir_all(&admin).unwrap();
        std::fs::create_dir_all(&linked).unwrap();
        std::fs::write(admin.join("commondir"), "../..\n").unwrap();
        std::fs::write(
            admin.join("gitdir"),
            format!("{}\n", linked.join(".git").display()),
        )
        .unwrap();
        std::fs::write(
            linked.join(".git"),
            format!("gitdir: {}\n", admin.display()),
        )
        .unwrap();
        (main, linked)
    }

    #[test]
    fn linked_worktree_reuses_vectors_of_the_main_checkout() {
        let fixture = Fixture::new();
        let (main, linked) = linked_worktree_pair(fixture.temp.path());
        let digest = SimilarCodeSourceDigest::new([11; 32]);
        let mut warm = VectorCache::load(&fixture.provider_cache_dir, &main, false);
        assert!(warm.insert(digest, vector(0.5), false));
        assert_eq!(warm.save().durable_writes, 1);

        let mut cold = VectorCache::load(&fixture.provider_cache_dir, &linked, false);
        assert_eq!(cold.load_state, CacheLoadState::Hit);
        assert_eq!(cold.get(&digest), Some(&entry(0.5, false)));
    }

    #[test]
    fn save_waits_for_a_writer_in_a_sibling_worktree() {
        let fixture = Fixture::new();
        let (main, linked) = linked_worktree_pair(fixture.temp.path());
        let location = trusted_cache_location(&fixture.provider_cache_dir, &linked).unwrap();
        let main_location = trusted_cache_location(&fixture.provider_cache_dir, &main).unwrap();
        assert_eq!(location.lock_path, main_location.lock_path);
        ensure_secure_parent(&location).unwrap();
        let held = try_cache_lock(&location.lock_path).unwrap().unwrap();
        let hold = Duration::from_millis(200);
        let release = std::thread::spawn(move || {
            std::thread::sleep(hold);
            drop(held);
        });
        let mut cache = VectorCache::load(&fixture.provider_cache_dir, &main, false);
        assert!(cache.insert(SimilarCodeSourceDigest::new([12; 32]), vector(0.25), false));
        let started = Instant::now();
        let outcome = cache.save();
        assert!(started.elapsed() >= hold / 2);
        release.join().unwrap();
        assert_eq!(
            outcome,
            CacheSaveOutcome {
                durable_writes: 1,
                problem: None
            }
        );
    }

    fn write_legacy(fixture: &Fixture, root: &Path, digest: u8) -> PathBuf {
        let location = trusted_cache_location(&fixture.provider_cache_dir, root).unwrap();
        let legacy = location.legacy_path.unwrap();
        std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        std::fs::write(
            &legacy,
            encode_cache(&entries(&[(digest, 0.5)]), &FxHashSet::default()),
        )
        .unwrap();
        legacy
    }

    #[test]
    fn each_legacy_checkout_store_moves_into_the_repository_store() {
        let fixture = Fixture::new();
        let (main, linked) = linked_worktree_pair(fixture.temp.path());
        let main_legacy = write_legacy(&fixture, &main, 13);
        let linked_legacy = write_legacy(&fixture, &linked, 14);
        let main_digest = SimilarCodeSourceDigest::new([13; 32]);
        let linked_digest = SimilarCodeSourceDigest::new([14; 32]);

        let mut upgraded = VectorCache::load(&fixture.provider_cache_dir, &main, false);
        assert_eq!(upgraded.get(&main_digest), Some(&entry(0.5, false)));
        assert_eq!(upgraded.save(), CacheSaveOutcome::default());
        assert!(!main_legacy.exists());

        let mut sibling = VectorCache::load(&fixture.provider_cache_dir, &linked, false);
        assert_eq!(sibling.get(&linked_digest), Some(&entry(0.5, false)));
        assert_eq!(sibling.get(&main_digest), Some(&entry(0.5, false)));
        assert_eq!(sibling.save(), CacheSaveOutcome::default());
        assert!(!linked_legacy.exists());

        let mut merged = VectorCache::load(&fixture.provider_cache_dir, &main, false);
        assert_eq!(merged.get(&linked_digest), Some(&entry(0.5, false)));
    }

    #[test]
    fn clear_in_a_sibling_worktree_keeps_migrated_vectors_cleared() {
        let fixture = Fixture::new();
        let (main, linked) = linked_worktree_pair(fixture.temp.path());
        write_legacy(&fixture, &main, 13);
        let digest = SimilarCodeSourceDigest::new([13; 32]);
        let mut upgraded = VectorCache::load(&fixture.provider_cache_dir, &main, false);
        assert!(upgraded.get(&digest).is_some());
        upgraded.save();

        assert!(clear(&fixture.provider_cache_dir, &linked).unwrap());
        let mut cleared = VectorCache::load(&fixture.provider_cache_dir, &main, false);
        assert_eq!(cleared.load_state, CacheLoadState::Missing);
        assert!(cleared.get(&digest).is_none());
        assert!(!clear(&fixture.provider_cache_dir, &main).unwrap());
    }

    #[test]
    fn clear_locks_and_removes_both_majors_and_both_namespaces() {
        let fixture = Fixture::new();
        let (main, _) = linked_worktree_pair(fixture.temp.path());
        let current = trusted_cache_location(&fixture.provider_cache_dir, &main).unwrap();
        let previous =
            trusted_location_for(&fixture.provider_cache_dir, &main, VectorLayout::V3).unwrap();
        let paths = [
            &current.path,
            current.legacy_path.as_ref().unwrap(),
            &previous.path,
            previous.legacy_path.as_ref().unwrap(),
        ];
        for path in paths {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"vectors").unwrap();
        }
        let held = try_cache_lock(&previous.lock_path).unwrap().unwrap();
        assert!(
            clear(&fixture.provider_cache_dir, &main)
                .unwrap_err()
                .contains("contended")
        );
        assert!(paths.iter().all(|path| path.exists()));
        drop(held);
        assert!(clear(&fixture.provider_cache_dir, &main).unwrap());
        assert!(paths.iter().all(|path| !path.exists()));
        assert!(!clear(&fixture.provider_cache_dir, &main).unwrap());
    }

    #[test]
    fn clear_all_versions_locks_every_store_and_preserves_other_namespaces() {
        let fixture = Fixture::new();
        let (main, _) = linked_worktree_pair(fixture.temp.path());
        let location = trusted_cache_location(&fixture.provider_cache_dir, &main).unwrap();
        let vectors = location.root.join("vectors");
        let bytes = encode_cache(&entries(&[(1, 0.5)]), &FxHashSet::default());
        let sibling = repository_namespace(&fixture.project_root.join(".git"));
        let mut targets = Vec::new();
        let mut siblings = Vec::new();
        for base in [vectors.join("fallow-4"), vectors] {
            for wire in [
                "v1".to_owned(),
                "v99".to_owned(),
                format!("v{WIRE_PROTOCOL_VERSION}"),
            ] {
                for revision in ["old", "new"] {
                    let wire_dir = base.join(&wire);
                    for path in [&location.path, location.legacy_path.as_ref().unwrap()] {
                        let namespace = path.ancestors().nth(2).unwrap().file_name().unwrap();
                        targets.push(wire_dir.join(namespace).join(revision));
                    }
                    siblings.push(wire_dir.join(&sibling).join(revision));
                    siblings.push(
                        wire_dir
                            .join(project_namespace(&fixture.project_root))
                            .join(revision),
                    );
                }
            }
        }
        for dir in targets.iter().chain(&siblings) {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("vectors.bin"), &bytes).unwrap();
            std::fs::write(dir.join("other"), b"keep").unwrap();
        }
        targets.sort_unstable();
        targets.dedup();
        let last = targets.last().unwrap().join("vectors.lock");
        let held = try_cache_lock(&last).unwrap().unwrap();
        assert!(
            clear(&fixture.provider_cache_dir, &main)
                .unwrap_err()
                .contains("contended")
        );
        assert!(targets.iter().all(|dir| dir.join("vectors.bin").exists()));
        assert!(targets.iter().all(|dir| dir.join("vectors.lock").exists()));
        drop(held);
        assert!(clear(&fixture.provider_cache_dir, &main).unwrap());
        for dir in targets {
            assert!(!dir.join("vectors.bin").exists());
            assert!(dir.join("other").exists());
        }
        for dir in siblings {
            assert_eq!(std::fs::read(dir.join("vectors.bin")).unwrap(), bytes);
            assert!(!dir.join("vectors.lock").exists());
        }
    }

    #[cfg(unix)]
    #[test]
    fn clear_rejects_links_at_each_level_before_removing_any_vectors() {
        use std::os::unix::fs::symlink;
        for major in ["", "fallow-4"] {
            for level in 0..=4 {
                for leaf in ["vectors.bin", "vectors.lock"] {
                    let fixture = Fixture::new();
                    let location = fixture.location();
                    let base = location.root.join("vectors").join(major);
                    let namespace =
                        project_namespace(&dunce::canonicalize(&fixture.project_root).unwrap());
                    let dir = base.join("v99").join(namespace).join("old");
                    let path = dir.join(leaf);
                    let link = path.ancestors().nth(level).unwrap();
                    let outside = fixture.temp.path().join("outside");
                    let target = if level == 0 {
                        outside.clone()
                    } else {
                        outside.join(path.strip_prefix(link).unwrap())
                    };
                    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
                    let bytes = encode_cache(&entries(&[(1, 0.5)]), &FxHashSet::default());
                    std::fs::write(&target, &bytes).unwrap();
                    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
                    symlink(&outside, link).unwrap();
                    if level < 4 {
                        ensure_secure_parent(&location).unwrap();
                        std::fs::write(&location.path, &bytes).unwrap();
                    }
                    assert!(clear(&fixture.provider_cache_dir, &fixture.project_root).is_err());
                    assert_eq!(std::fs::read(target).unwrap(), bytes);
                    if level < 4 {
                        assert!(location.path.exists());
                    }
                }
            }
        }
    }
    #[test]
    fn contended_clear_removes_nothing() {
        let fixture = Fixture::new();
        let (main, _) = linked_worktree_pair(fixture.temp.path());
        let legacy = write_legacy(&fixture, &main, 13);
        let location = trusted_cache_location(&fixture.provider_cache_dir, &main).unwrap();
        ensure_secure_parent(&location).unwrap();
        let held = try_cache_lock(&location.lock_path).unwrap().unwrap();
        assert!(
            clear(&fixture.provider_cache_dir, &main)
                .unwrap_err()
                .contains("contended")
        );
        assert!(legacy.exists());
        drop(held);
        assert!(clear(&fixture.provider_cache_dir, &main).unwrap());
        assert!(!legacy.exists());
    }

    #[cfg(unix)]
    #[test]
    fn clear_does_not_follow_a_linked_legacy_directory() {
        use std::os::unix::fs::symlink;

        for layout in [VectorLayout::V3, VectorLayout::V4] {
            let fixture = Fixture::new();
            let (main, _) = linked_worktree_pair(fixture.temp.path());
            let location =
                trusted_location_for(&fixture.provider_cache_dir, &main, layout).unwrap();
            let legacy = location.legacy_path.unwrap();
            let outside = fixture.temp.path().join("outside");
            std::fs::create_dir_all(&outside).unwrap();
            let vectors = encode_cache(&entries(&[(1, 0.5)]), &FxHashSet::default());
            std::fs::write(outside.join("vectors.bin"), &vectors).unwrap();
            std::fs::create_dir_all(legacy.parent().unwrap().parent().unwrap()).unwrap();
            symlink(&outside, legacy.parent().unwrap()).unwrap();

            assert!(
                clear(&fixture.provider_cache_dir, &main)
                    .unwrap_err()
                    .contains("not trusted")
            );
            assert_eq!(std::fs::read(outside.join("vectors.bin")).unwrap(), vectors);
            if matches!(layout, VectorLayout::V4) {
                let mut cache = VectorCache::load(&fixture.provider_cache_dir, &main, false);
                assert_eq!(cache.load_state, CacheLoadState::Missing);
                assert!(cache.get(&SimilarCodeSourceDigest::new([1; 32])).is_none());
            }
        }
    }

    #[test]
    fn clear_is_idempotent_and_keeps_the_permanent_lock() {
        let fixture = Fixture::new();
        let digest = SimilarCodeSourceDigest::new([5; 32]);
        let mut cache = fixture.load(false);
        assert!(cache.insert(digest, vector(0.5), false));
        assert_eq!(cache.save().durable_writes, 1);
        let location = fixture.location();

        assert!(clear(&fixture.provider_cache_dir, &fixture.project_root).unwrap());
        assert!(location.lock_path.exists());
        assert!(!clear(&fixture.provider_cache_dir, &fixture.project_root).unwrap());
    }
}
