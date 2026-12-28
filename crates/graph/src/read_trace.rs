//! Trace of the paths that import resolution reads.
//!
//! The persisted graph cache stores import resolutions. A warm run can only
//! reuse them when the cache key covers each path that the resolution read.
//! With the `read-trace` feature, the file system calls of `oxc_resolver` and
//! the direct path checks of the resolution fallbacks report their paths
//! here, and `ReadRecorder` collects the paths below a scope directory.
//! Tests use the recorded read set to check that the cache key covers each
//! path.
//!
//! The trace does not see the manifest loads in `fallow_config` (the
//! `package.json` and Deno configs of the project and workspace roots, and
//! the `tsconfig.json` chains), or the read of `.pnp.cjs` in the `pnp` crate.
//! The resolver input hash reads each of these files by name.
//!
//! Without the feature, the trace records nothing, so a release build pays
//! no cost for it. The helpers report missed paths and read package
//! manifests to [`crate::missed_probes`] in every build.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use fallow_io::read_guard::DEFAULT_MAX_READ_BYTES;
use oxc_resolver::{FileMetadata, FileSystem, FileSystemOs, ResolveError};

use rustc_hash::FxHashSet;

use crate::crossed_paths::Found;
use crate::missed_probes;

/// What a resolution step learned from a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ReadKind {
    /// The step read the content of the path.
    Content,
    /// The step checked if the path exists, or if it is a file.
    File,
    /// The step checked if the path is a directory.
    Dir,
}

/// The file system of the `oxc_resolver` instances that resolution builds.
/// It reports each missed path to [`crate::missed_probes`], and with the
/// `read-trace` feature each call to the read trace.
pub(crate) type ResolverFs = ProbeFs;

/// The resolver type of the resolution stage.
pub(crate) type Resolver = oxc_resolver::ResolverGeneric<ResolverFs>;

#[cfg(feature = "read-trace")]
pub use recording::{ReadEvent, ReadRecorder};

#[cfg(feature = "read-trace")]
use recording::note;

#[cfg(not(feature = "read-trace"))]
#[inline(always)]
const fn note(_path: &Path, _kind: ReadKind) {}

/// Path checks that report the path to the read trace.
pub(crate) trait TracedPath {
    /// [`Path::is_file`], recorded as a [`ReadKind::File`] read.
    fn traced_is_file(&self) -> bool;
    /// [`Path::is_dir`], recorded as a [`ReadKind::Dir`] read.
    fn traced_is_dir(&self) -> bool;
    /// [`Path::exists`], recorded as a [`ReadKind::File`] read.
    fn traced_exists(&self) -> bool;
}

impl TracedPath for Path {
    fn traced_is_file(&self) -> bool {
        note(self, ReadKind::File);
        checked_metadata(self).is_ok_and(|metadata| metadata.is_file())
    }

    fn traced_is_dir(&self) -> bool {
        note(self, ReadKind::Dir);
        checked_metadata(self).is_ok_and(|metadata| metadata.is_dir())
    }

    fn traced_exists(&self) -> bool {
        note(self, ReadKind::File);
        checked_metadata(self).is_ok()
    }
}

/// [`std::fs::metadata`], with a missing path reported as a missed probe and
/// a found path as a crossed path.
fn checked_metadata(path: &Path) -> io::Result<std::fs::Metadata> {
    let own = std::fs::symlink_metadata(path);
    let is_link = own.as_ref().is_ok_and(std::fs::Metadata::is_symlink);
    let result = if is_link {
        std::fs::metadata(path)
    } else {
        own
    };
    missed_probes::note_if_missing(path, &result);
    if is_link {
        missed_probes::note_found(path, Found::Unknown);
    } else if let Ok(metadata) = &result {
        missed_probes::note_found(path, metadata.into());
    }
    result
}

/// The text of the regular file at `path`, recorded as a content read. A
/// special file or a file over the size limit is an error.
pub(crate) fn read_to_string(path: impl AsRef<Path>) -> io::Result<String> {
    let path = path.as_ref();
    let result = read_manifest(path).and_then(FileSystemOs::validate_string);
    missed_probes::note_read(path, &result);
    note(path, content_kind(result.is_ok()));
    result
}

/// [`dunce::canonicalize`], recorded as a [`ReadKind::File`] read.
pub(crate) fn canonicalize(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    let path = path.as_ref();
    note(path, ReadKind::File);
    let result = realpath(path);
    missed_probes::note_if_missing(path, &result);
    if result.is_ok() {
        missed_probes::note_found(path, Found::Unknown);
    }
    result
}

/// [`dunce::canonicalize`] of a directory, not recorded. The caller records
/// each file that it resolves below the directory, so the read trace keeps
/// the same paths as a [`canonicalize`] of each file.
pub(crate) fn canonicalize_dir_untraced(dir: &Path) -> io::Result<PathBuf> {
    realpath(dir)
}

fn realpath(path: &Path) -> io::Result<PathBuf> {
    #[cfg(test)]
    REALPATH_CALLS.with(|calls| calls.set(calls.get() + 1));
    dunce::canonicalize(path)
}

/// [`canonicalize`] for a path that resolution only probes, which often does
/// not exist. `realpath` makes one system call for each path component
/// before it reaches a missing leaf. One `lstat` finds the miss in a single
/// system call, and a plain non-symlink file resolves through the run-scoped
/// directory cache without calling `realpath`.
///
/// Uses `fallback_cache` when no global
/// [`fallow_io::canonical_cache::CanonicalDirPass`] is active.
pub(crate) fn canonicalize_probe_with_cache(
    path: &Path,
    fallback_cache: Option<&fallow_io::canonical_cache::CanonicalDirCache>,
) -> io::Result<PathBuf> {
    match std::fs::symlink_metadata(path) {
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            note(path, ReadKind::File);
            let result = Err(error);
            missed_probes::note_if_missing(path, &result);
            result
        }
        Ok(meta) => {
            note(path, ReadKind::File);
            let result = if fallow_io::canonical_cache::is_pass_active() {
                fallow_io::canonical_cache::canonicalize_with_meta(path, &meta)
            } else if let Some(cache) = fallback_cache {
                cache.canonicalize_with_meta(path, &meta)
            } else {
                realpath(path)
            };
            missed_probes::note_if_missing(path, &result);
            missed_probes::note_found(path, (&meta).into());
            result
        }
        Err(_) => canonicalize(path),
    }
}

/// Record that a step learned that `path` exists, as a [`ReadKind::File`]
/// read, when it found the path without a call to [`canonicalize`].
pub(crate) fn note_existing_file(path: &Path) {
    note(path, ReadKind::File);
}

#[cfg(test)]
thread_local! {
    static REALPATH_CALLS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The number of `realpath` calls on this thread.
#[cfg(all(test, unix))]
pub(crate) fn realpath_calls() -> u64 {
    REALPATH_CALLS.with(std::cell::Cell::get)
}

/// The resolver of a project at `root`. For a root in an audit snapshot, the
/// resolver finds no `node_modules`, `package.json`, `tsconfig.json` or Yarn
/// PnP file above the snapshot root (see [`fallow_io::audit_snapshot`]).
pub(crate) fn resolver_for_root(
    root: &Path,
    options: oxc_resolver::ResolveOptions,
    tsconfig_reads: TsconfigReadLog,
) -> Resolver {
    resolver_with_manifest(root, options, tsconfig_reads, None)
}

/// Give a resolver its own view of package manifests. Record each read of
/// the original file before the resolver receives its copy.
pub(crate) fn resolver_with_manifest(
    root: &Path,
    options: oxc_resolver::ResolveOptions,
    tsconfig_reads: TsconfigReadLog,
    manifest: Option<fn(Vec<u8>) -> Vec<u8>>,
) -> Resolver {
    let fs = ProbeFs {
        os: FileSystemOs::new(options.yarn_pnp),
        yarn_pnp: options.yarn_pnp,
        ceiling: fallow_io::audit_snapshot::snapshot_root(root).map(Path::to_path_buf),
        tsconfig_reads,
        manifest,
    };
    Resolver::new_with_file_system(fs, options)
}

/// The operating system file system of the resolver. Each call that finds
/// no path reports it as a missed probe, and each call goes to the read
/// trace. With a snapshot root, a lookup above that root finds nothing.
pub(crate) struct ProbeFs {
    os: FileSystemOs,
    yarn_pnp: bool,
    /// The snapshot root.
    ceiling: Option<PathBuf>,
    tsconfig_reads: TsconfigReadLog,
    manifest: Option<fn(Vec<u8>) -> Vec<u8>>,
}

/// The paths of the tsconfig files that a resolver read, and each `extends`
/// that `resolve::missing_tsconfigs` cannot look up again.
///
/// `oxc_resolver` reads only tsconfig files as text. It reads a package
/// manifest as bytes.
#[derive(Clone, Default)]
pub(crate) struct TsconfigReadLog(Arc<Mutex<FxHashSet<PathBuf>>>);

impl TsconfigReadLog {
    pub(crate) fn note(&self, path: &Path) {
        let mut paths = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        paths.insert(path.to_path_buf());
    }

    /// The paths, sorted.
    pub(crate) fn paths(&self) -> Vec<PathBuf> {
        let mut paths: Vec<PathBuf> = {
            let read = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            read.iter().cloned().collect()
        };
        paths.sort_unstable();
        paths
    }
}

impl ProbeFs {
    fn refuse(&self, path: &Path) -> io::Result<()> {
        match &self.ceiling {
            Some(ceiling) if fallow_io::audit_snapshot::is_lookup_above(ceiling, path) => {
                Err(io::Error::from(io::ErrorKind::NotFound))
            }
            _ => Ok(()),
        }
    }

    /// [`read_manifest`]. With Yarn PnP, a path in a zip archive or a virtual
    /// directory does not exist on disk, so `oxc_resolver` finds its content.
    fn read_bytes(&self, path: &Path) -> io::Result<Vec<u8>> {
        match read_manifest(path) {
            Err(error)
                if self.yarn_pnp
                    && matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                    )
                    && self.os.metadata(path).is_ok_and(FileMetadata::is_file) =>
            {
                self.os.read(path)
            }
            result => result,
        }
    }
}

/// The content of the regular file at `path`. A special file and a file over
/// [`DEFAULT_MAX_READ_BYTES`] are errors.
fn read_manifest(path: &Path) -> io::Result<Vec<u8>> {
    fallow_io::read_guard::read_regular_up_to(path, DEFAULT_MAX_READ_BYTES)
}

impl FileSystem for ProbeFs {
    fn new(yarn_pnp: bool) -> Self {
        Self {
            os: FileSystemOs::new(yarn_pnp),
            yarn_pnp,
            ceiling: None,
            tsconfig_reads: TsconfigReadLog::default(),
            manifest: None,
        }
    }

    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        self.refuse(path)?;
        let result = self.read_bytes(path);
        missed_probes::note_read(path, &result);
        note(path, content_kind(result.is_ok()));
        if let Some(manifest) = self.manifest
            && path.file_name().is_some_and(|name| name == "package.json")
        {
            return result.map(manifest);
        }
        result
    }

    fn read_to_string(&self, path: &Path) -> io::Result<String> {
        self.refuse(path)?;
        let result = self
            .read_bytes(path)
            .and_then(FileSystemOs::validate_string);
        // A read of invalid text or of a directory gives an error, and a later
        // config at this path can be valid.
        if result.is_ok() || path.exists() {
            self.tsconfig_reads.note(path);
        }
        missed_probes::note_read(path, &result);
        note(path, content_kind(result.is_ok()));
        result
    }

    fn metadata(&self, path: &Path) -> io::Result<FileMetadata> {
        note(path, ReadKind::File);
        self.refuse(path)?;
        let result = self.os.metadata(path);
        missed_probes::note_if_missing(path, &result);
        result
    }

    fn symlink_metadata(&self, path: &Path) -> io::Result<FileMetadata> {
        note(path, ReadKind::File);
        self.refuse(path)?;
        let result = self.os.symlink_metadata(path);
        missed_probes::note_if_missing(path, &result);
        // The resolver reads each path on the way to a result with this call.
        // It also reads a file here that it needs as a directory.
        if let Ok(metadata) = &result {
            let found = if metadata.is_symlink() {
                Found::Unknown
            } else if metadata.is_dir() {
                Found::Dir
            } else {
                Found::File
            };
            missed_probes::note_found(path, found);
        }
        result
    }

    fn read_link(&self, path: &Path) -> Result<PathBuf, ResolveError> {
        note(path, ReadKind::File);
        self.os.read_link(path)
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        note(path, ReadKind::File);
        self.refuse(path)?;
        let result = self.os.canonicalize(path);
        missed_probes::note_if_missing(path, &result);
        result
    }
}

/// A content read of a missing file only learned that the file is absent.
const fn content_kind(found: bool) -> ReadKind {
    if found {
        ReadKind::Content
    } else {
        ReadKind::File
    }
}

#[cfg(feature = "read-trace")]
mod recording {
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

    use rustc_hash::FxHashSet;

    use super::ReadKind;

    /// One recorded read.
    #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
    pub struct ReadEvent {
        /// The absolute path, as the resolution step spelled it.
        pub path: PathBuf,
        /// What the step learned from the path.
        pub kind: ReadKind,
    }

    struct Active {
        id: u64,
        scopes: Vec<PathBuf>,
        events: FxHashSet<ReadEvent>,
    }

    /// The number of open recorders. A zero count keeps [`note`] at one
    /// atomic load, so tests that do not record pay almost nothing.
    static OPEN: AtomicUsize = AtomicUsize::new(0);
    static NEXT_ID: AtomicU64 = AtomicU64::new(0);
    static RECORDERS: Mutex<Vec<Active>> = Mutex::new(Vec::new());

    /// Collects the reads below one scope directory until [`Self::finish`].
    ///
    /// Recorders are process-wide, because resolution runs on rayon workers.
    /// Tests that run at the same time stay apart when each one uses its own
    /// temporary directory as the scope.
    #[derive(Debug)]
    pub struct ReadRecorder {
        id: u64,
    }

    impl ReadRecorder {
        /// Start to record the reads of paths below `scope`. The recorder
        /// also matches the canonical spelling of `scope`.
        #[must_use]
        pub fn start(scope: &Path) -> Self {
            let mut scopes = vec![scope.to_path_buf()];
            if let Ok(canonical) = dunce::canonicalize(scope)
                && canonical != scope
            {
                scopes.push(canonical);
            }
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            RECORDERS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(Active {
                    id,
                    scopes,
                    events: FxHashSet::default(),
                });
            OPEN.fetch_add(1, Ordering::SeqCst);
            Self { id }
        }

        /// Stop the recorder and return its reads, sorted by path and kind.
        #[must_use]
        pub fn finish(self) -> Vec<ReadEvent> {
            let Some(active) = remove(self.id) else {
                return Vec::new();
            };
            let mut events: Vec<ReadEvent> = active.events.into_iter().collect();
            events.sort_unstable();
            events
        }
    }

    /// A test that panics before [`ReadRecorder::finish`] must not leave the
    /// recorder open, or each later file system call takes the lock.
    impl Drop for ReadRecorder {
        fn drop(&mut self) {
            let _ = remove(self.id);
        }
    }

    fn remove(id: u64) -> Option<Active> {
        let active = {
            let mut recorders = RECORDERS.lock().unwrap_or_else(|e| e.into_inner());
            let index = recorders.iter().position(|active| active.id == id)?;
            recorders.swap_remove(index)
        };
        OPEN.fetch_sub(1, Ordering::SeqCst);
        Some(active)
    }

    pub fn note(path: &Path, kind: ReadKind) {
        if OPEN.load(Ordering::Relaxed) == 0 || !path.is_absolute() {
            return;
        }
        let mut recorders = RECORDERS.lock().unwrap_or_else(|e| e.into_inner());
        for active in recorders.iter_mut() {
            if active.scopes.iter().any(|scope| path.starts_with(scope)) {
                active.events.insert(ReadEvent {
                    path: path.to_path_buf(),
                    kind,
                });
            }
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    /// A project can commit a nested `package.json` as a link to a special file.
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_special_file_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("package.json");
        std::os::unix::fs::symlink("/dev/null", &link).unwrap();
        for yarn_pnp in [false, true] {
            let fs = ProbeFs::new(yarn_pnp);
            assert!(fs.read(&link).is_err());
            assert!(fs.read_to_string(&link).is_err());
        }
        assert!(read_to_string(&link).is_err());

        std::fs::remove_file(&link).unwrap();
        std::fs::write(&link, "{}").unwrap();
        assert_eq!(ProbeFs::new(true).read(&link).unwrap(), b"{}");
    }
}
