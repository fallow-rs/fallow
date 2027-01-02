//! Bounded reads of project files.
//!
//! fallow reads project files such as a config file, a `tsconfig.json` or a
//! `CODEOWNERS` file in full. The helpers here read such a file only when it
//! resolves inside the project root, is a regular file, and fits a size
//! limit. A link that resolves inside the root stays allowed. A device or a
//! very large file is refused before the read, so the read cannot block or
//! fill memory.
//!
//! Each check fails closed: when the helper cannot decide, it refuses.

use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::link_walk::{Stop, prefix_compatible, resolve_below};
use crate::snapshot_checkout::{
    CheckoutPath, checkout_path, has_checkout_for, is_shared_with_checkout,
};
#[cfg(windows)]
use crate::windows_open::open_relative_inside_resolved;

/// The default size limit for a project file that fallow reads in full.
///
/// Config files, `tsconfig.json` files, rule packs and `CODEOWNERS` files of
/// large monorepos stay well below 1 MiB. 16 MiB leaves room for configs
/// that tools write, and still stops a read of a device or a multi-gigabyte
/// file.
pub const DEFAULT_MAX_READ_BYTES: u64 = 16 * 1024 * 1024;

/// The reason that a bounded read refused a file.
///
/// The `Display` text names the path and the reason. It never contains
/// content of the file.
#[derive(Debug)]
pub enum ReadRefusal {
    /// The path, after symlinks are resolved, is outside the root.
    OutsideRoot {
        /// The path as the caller gave it.
        path: PathBuf,
        /// The root that the path must stay in.
        root: PathBuf,
    },
    /// The path is not a regular file, for example a directory or a device.
    NotRegularFile {
        /// The path as the caller gave it.
        path: PathBuf,
    },
    /// The file is larger than the limit.
    TooLarge {
        /// The path as the caller gave it.
        path: PathBuf,
        /// The limit in bytes.
        max_bytes: u64,
    },
    /// The path or the root does not resolve, or the read failed.
    Io {
        /// The path as the caller gave it.
        path: PathBuf,
        /// The error of the file system call.
        source: std::io::Error,
    },
}

impl ReadRefusal {
    /// The path as the caller gave it.
    #[must_use]
    pub fn path(&self) -> &Path {
        match self {
            Self::OutsideRoot { path, .. }
            | Self::NotRegularFile { path }
            | Self::TooLarge { path, .. }
            | Self::Io { path, .. } => path,
        }
    }

    /// True when the file does not exist. A link on the path that does not
    /// resolve gives [`ReadRefusal::OutsideRoot`], not this state, so a
    /// dangling link and a link to a file outside the root look the same.
    #[must_use]
    pub fn is_not_found(&self) -> bool {
        matches!(self, Self::Io { source, .. } if source.kind() == std::io::ErrorKind::NotFound)
    }

    /// The refusal as an I/O error: the source error of [`Self::Io`], and an
    /// [`std::io::ErrorKind::InvalidInput`] error with the reason otherwise.
    #[must_use]
    fn into_io(self) -> std::io::Error {
        match self {
            Self::Io { source, .. } => source,
            refusal => std::io::Error::new(std::io::ErrorKind::InvalidInput, refusal),
        }
    }
}

impl fmt::Display for ReadRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutsideRoot { path, root } => write!(
                f,
                "refusing to read {}: it resolves to a location outside {}",
                path.display(),
                root.display()
            ),
            Self::NotRegularFile { path } => write!(
                f,
                "refusing to read {}: it is not a regular file",
                path.display()
            ),
            Self::TooLarge { path, max_bytes } => write!(
                f,
                "refusing to read {}: it is larger than {max_bytes} bytes",
                path.display()
            ),
            Self::Io { path, source } => {
                write!(f, "cannot read {}: {source}", path.display())
            }
        }
    }
}

impl std::error::Error for ReadRefusal {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// True when `path`, after symlinks are resolved, is `root` or a path below
/// the resolved `root`. A relative `path` is taken relative to `root`.
///
/// Each component and each symlink target resolves in turn, and a step that
/// leaves the root gives `false`, also when a later `..` would come back. So
/// the answer depends only on entries inside the root.
///
/// Returns `false` when `root` or `path` does not resolve, for example a
/// missing file, a dangling link or a path that is too long.
///
/// In an audit base snapshot, a path of an installed package resolves to the
/// checkout and counts as inside, the same as in the head pass (see
/// [`crate::snapshot_checkout`]).
#[must_use]
pub fn is_inside_root(root: &Path, path: &Path) -> bool {
    let Ok(canonical_root) = canonicalize(root) else {
        return false;
    };
    resolves_inside(root, &canonical_root, path)
}

/// Whether `path` resolves below `canonical_root`, or to a file that an
/// audit base snapshot shares with the checkout.
fn resolves_inside(root: &Path, canonical_root: &Path, path: &Path) -> bool {
    match resolve_below(root, canonical_root, path) {
        Ok(_) => true,
        Err(Stop::Outside) => {
            has_checkout_for(canonical_root)
                && canonicalize(&root.join(path))
                    .is_ok_and(|target| is_shared_with_checkout(canonical_root, &target))
        }
        Err(_) => false,
    }
}

/// Whether a link on `path` leaves `root`, or that cannot be decided. A
/// missing entry inside `root`, also one that a link names, does not leave it.
/// The check reads nothing outside `root` for a path that is spelled below it.
#[must_use]
pub fn leaves_root(root: &Path, path: &Path) -> bool {
    let canonical_root = match canonicalize(root) {
        Ok(canonical_root) => canonical_root,
        Err(error) => return error.kind() != std::io::ErrorKind::NotFound,
    };
    match resolve_below(root, &canonical_root, path) {
        Ok(_) | Err(Stop::Missing { .. }) => false,
        Err(Stop::Outside) => !resolves_inside(root, &canonical_root, path),
        Err(Stop::Unreadable(_)) => true,
    }
}

/// [`is_inside_root`] for a `canonical_root` that is already resolved, so
/// the check does not resolve the root again.
#[must_use]
pub fn is_inside_canonical_root(canonical_root: &Path, path: &Path) -> bool {
    resolves_inside(canonical_root, canonical_root, path)
}

/// Read `path` in full when it resolves inside `root`, is a regular file and
/// has at most `max_bytes` bytes. A relative `path` is taken relative to
/// `root`. Use [`DEFAULT_MAX_READ_BYTES`] when no other limit applies.
///
/// # Errors
///
/// Returns a [`ReadRefusal`] when a check fails or the read fails.
pub fn read_bytes_inside(root: &Path, path: &Path, max_bytes: u64) -> Result<Vec<u8>, ReadRefusal> {
    let canonical_root = canonicalize(root).map_err(|source| ReadRefusal::Io {
        path: path.to_path_buf(),
        source,
    })?;
    read_bytes_inside_resolved(root, &canonical_root, path, max_bytes)
}

/// [`read_bytes_inside`] for a `canonical_root` that the caller resolved
/// from `root` before, so the read does not resolve the root again.
///
/// # Errors
///
/// Returns a [`ReadRefusal`] when a check fails or the read fails.
pub fn read_bytes_inside_resolved(
    root: &Path,
    canonical_root: &Path,
    path: &Path,
    max_bytes: u64,
) -> Result<Vec<u8>, ReadRefusal> {
    read_bytes_in(root, canonical_root, path, max_bytes, |dir| {
        resolve_dir_below(root, canonical_root, dir)
    })
}

/// The first `max_bytes` bytes of `path`, with the checks of
/// [`read_bytes_inside_resolved`]. A longer file is not refused.
///
/// # Errors
///
/// Returns a [`ReadRefusal`] when a check fails or the read fails.
pub fn read_prefix_inside_resolved(
    root: &Path,
    canonical_root: &Path,
    path: &Path,
    max_bytes: u64,
) -> Result<Vec<u8>, ReadRefusal> {
    let io = |source: std::io::Error| ReadRefusal::Io {
        path: path.to_path_buf(),
        source,
    };
    let resolved = resolve_below(root, canonical_root, path).map_err(|stop| match stop {
        Stop::Outside | Stop::Missing { in_link: true } => ReadRefusal::OutsideRoot {
            path: path.to_path_buf(),
            root: root.to_path_buf(),
        },
        Stop::Missing { in_link: false } => io(std::io::ErrorKind::NotFound.into()),
        Stop::Unreadable(source) => io(source),
    })?;
    let file = open_file_inside_resolved(canonical_root, &resolved).map_err(io)?;
    if !file.metadata().map_err(io)?.is_file() {
        return Err(ReadRefusal::NotRegularFile {
            path: path.to_path_buf(),
        });
    }
    let mut bytes = Vec::new();
    file.take(max_bytes).read_to_end(&mut bytes).map_err(io)?;
    Ok(bytes)
}

/// The resolved form of the directory `dir`, a path joined to `root`, when
/// each step of it stays in the root.
fn resolve_dir_below(root: &Path, canonical_root: &Path, dir: &Path) -> Option<PathBuf> {
    // A relative root is part of `dir` already.
    let dir = dir.strip_prefix(root).unwrap_or(dir);
    resolve_below(root, canonical_root, dir).ok()
}

/// [`is_inside_root`] for a `canonical_root` that the caller resolved from
/// `root` before.
#[must_use]
pub fn is_inside_resolved_root(root: &Path, canonical_root: &Path, path: &Path) -> bool {
    resolves_inside(root, canonical_root, path)
}

/// The resolved form of `root`, as [`read_bytes_inside`] and
/// [`is_inside_root`] resolve it.
///
/// # Errors
///
/// Returns the error of the resolve.
pub fn resolve_root(root: &Path) -> std::io::Result<PathBuf> {
    canonicalize(root)
}

/// A root for many bounded reads, such as the probes of many candidate
/// files. The root resolves once, and each directory that holds a missing
/// candidate resolves once. So a missing candidate costs one `lstat` call.
/// A read gives the same result as [`read_bytes_inside`] with the same root.
///
/// A file system change after a directory resolves is not seen, so keep a
/// `ReadRoot` for one scan only.
#[derive(Debug)]
pub struct ReadRoot {
    root: PathBuf,
    canonical: Result<PathBuf, std::io::ErrorKind>,
    dirs: std::cell::RefCell<rustc_hash::FxHashMap<PathBuf, Option<PathBuf>>>,
}

impl ReadRoot {
    /// A read root for `root`.
    #[must_use]
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            canonical: canonicalize(root).map_err(|error| error.kind()),
            dirs: std::cell::RefCell::default(),
        }
    }

    /// A read root for `root`, whose resolved form `canonical_root` the
    /// caller found before.
    #[must_use]
    pub fn with_resolved(root: &Path, canonical_root: PathBuf) -> Self {
        Self {
            root: root.to_path_buf(),
            canonical: Ok(canonical_root),
            dirs: std::cell::RefCell::default(),
        }
    }

    /// [`read_bytes_inside`] with this root.
    ///
    /// # Errors
    ///
    /// Returns a [`ReadRefusal`] when a check fails or the read fails.
    fn read_bytes(&self, path: &Path, max_bytes: u64) -> Result<Vec<u8>, ReadRefusal> {
        let canonical_root = self.canonical.as_ref().map_err(|kind| ReadRefusal::Io {
            path: path.to_path_buf(),
            source: std::io::Error::from(*kind),
        })?;
        read_bytes_in(&self.root, canonical_root, path, max_bytes, |dir| {
            self.resolved_dir(canonical_root, dir)
        })
    }

    /// [`resolve_dir_below`], one time for each directory.
    fn resolved_dir(&self, canonical_root: &Path, dir: &Path) -> Option<PathBuf> {
        self.dirs
            .borrow_mut()
            .entry(dir.to_path_buf())
            .or_insert_with(|| resolve_dir_below(&self.root, canonical_root, dir))
            .clone()
    }

    /// [`read_to_string_inside`] with this root.
    ///
    /// # Errors
    ///
    /// Returns a [`ReadRefusal`] when a check fails, the read fails, or the
    /// content is not valid UTF-8.
    pub fn read_to_string(&self, path: &Path, max_bytes: u64) -> Result<String, ReadRefusal> {
        let bytes = self.read_bytes(path, max_bytes)?;
        into_string(path, bytes)
    }

    /// [`is_inside_root`] with this root.
    #[must_use]
    pub fn is_inside(&self, path: &Path) -> bool {
        let Ok(canonical_root) = &self.canonical else {
            return false;
        };
        let joined = self.root.join(path);
        if !is_on_volume_of_root(&self.root, canonical_root, &joined) {
            return false;
        }
        // A path with no entry does not resolve, so one `lstat` call answers.
        let may_probe = !cfg!(windows)
            || parent_is_inside(&self.root, canonical_root, &joined, |dir| {
                self.resolved_dir(canonical_root, dir)
            });
        if may_probe
            && joined
                .symlink_metadata()
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        {
            return false;
        }
        resolves_inside(&self.root, canonical_root, path)
    }
}

/// Whether `joined` can be below the root by its volume. A caller asks this
/// before it reads the metadata of a path that a project names.
fn is_on_volume_of_root(root: &Path, canonical_root: &Path, joined: &Path) -> bool {
    joined.starts_with(root) || prefix_compatible(canonical_root, joined)
}

/// Whether the directory that holds `joined` is the root or resolves inside
/// it. On Windows a metadata read below a link to a network share connects to
/// that host, so a caller asks this before it.
fn parent_is_inside(
    root: &Path,
    canonical_root: &Path,
    joined: &Path,
    resolve_dir: impl FnOnce(&Path) -> Option<PathBuf>,
) -> bool {
    joined.parent().is_some_and(|dir| {
        dir == root || resolve_dir(dir).is_some_and(|dir| dir.starts_with(canonical_root))
    })
}

/// The checks and the read of [`read_bytes_inside`] for the resolved root
/// `canonical_root`. `resolve_dir` resolves the directory that holds a
/// missing entry.
fn read_bytes_in(
    root: &Path,
    canonical_root: &Path,
    path: &Path,
    max_bytes: u64,
    resolve_dir: impl FnOnce(&Path) -> Option<PathBuf>,
) -> Result<Vec<u8>, ReadRefusal> {
    let joined = root.join(path);
    let io = |source: std::io::Error| ReadRefusal::Io {
        path: path.to_path_buf(),
        source,
    };
    let outside = || ReadRefusal::OutsideRoot {
        path: path.to_path_buf(),
        root: root.to_path_buf(),
    };
    if let Some(source) = missing_inside(root, canonical_root, &joined, resolve_dir) {
        return Err(io(source));
    }
    let resolved = match resolve_below(root, canonical_root, path) {
        Ok(resolved) => resolved,
        Err(Stop::Outside) => {
            let place = has_checkout_for(canonical_root)
                .then(|| canonicalize(&joined).ok())
                .flatten()
                .and_then(|target| checkout_path(canonical_root, &target));
            return match place {
                Some(CheckoutPath::Shared {
                    root,
                    path: resolved,
                }) => read_resolved_inside(path, &joined, &root, &resolved, max_bytes),
                Some(CheckoutPath::BaseVersion(resolved)) => {
                    let root = dunce::simplified(canonical_root);
                    read_resolved_inside(path, &joined, root, &resolved, max_bytes)
                }
                None => Err(outside()),
            };
        }
        Err(Stop::Missing { in_link: true }) => return Err(outside()),
        Err(Stop::Missing { in_link: false }) => {
            return Err(io(std::io::ErrorKind::NotFound.into()));
        }
        Err(Stop::Unreadable(source)) => return Err(io(source)),
    };
    read_resolved_inside(path, &joined, canonical_root, &resolved, max_bytes)
}

/// The `NotFound` error of `joined` when no entry, not even a link, has that
/// name and the nearest existing directory above it resolves inside
/// `canonical_root`. No link exists below a missing entry, so the full walk
/// of [`resolve_below`] cannot find a link out of the root. The walk up
/// costs one `lstat` call for each missing directory. `None` sends the path
/// to the full walk: an entry that exists, a dangling link, a `..`
/// component, a path on another volume, a directory that does not resolve, or
/// a directory outside the root.
fn missing_inside(
    root: &Path,
    canonical_root: &Path,
    joined: &Path,
    resolve_dir: impl FnOnce(&Path) -> Option<PathBuf>,
) -> Option<std::io::Error> {
    use std::path::Component;
    // The system resolves a `..` outside the root, so the answer would show
    // whether a directory exists there.
    if joined.components().any(|part| part == Component::ParentDir)
        || !is_on_volume_of_root(root, canonical_root, joined)
    {
        return None;
    }
    if cfg!(windows) {
        return parent_is_inside(root, canonical_root, joined, resolve_dir)
            .then(|| joined.symlink_metadata().err())
            .flatten()
            .filter(|error| error.kind() == std::io::ErrorKind::NotFound);
    }
    let error = joined.symlink_metadata().err()?;
    if error.kind() != std::io::ErrorKind::NotFound {
        return None;
    }
    let mut missing = joined;
    loop {
        if !matches!(missing.components().next_back(), Some(Component::Normal(_))) {
            return None;
        }
        let dir = missing.parent()?;
        if dir == root {
            return Some(error);
        }
        match dir.symlink_metadata() {
            Err(dir_error) if dir_error.kind() == std::io::ErrorKind::NotFound => missing = dir,
            Err(_) => return None,
            Ok(_) => {
                let inside = resolve_dir(dir).is_some_and(|dir| dir.starts_with(canonical_root));
                return inside.then_some(error);
            }
        }
    }
}

/// `std::fs::canonicalize`, counted in test builds (see
/// `canonicalize_calls`).
fn canonicalize(path: &Path) -> std::io::Result<PathBuf> {
    #[cfg(any(test, feature = "testing"))]
    CANONICALIZE_CALLS.with(|calls| calls.set(calls.get() + 1));
    std::fs::canonicalize(path)
}

#[cfg(any(test, feature = "testing"))]
std::thread_local! {
    static CANONICALIZE_CALLS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The number of path resolutions that the bounded read helpers made on this
/// thread. A test compares two counts to check the cost of a scan.
#[cfg(any(test, feature = "testing"))]
#[must_use]
pub fn canonicalize_calls() -> u64 {
    CANONICALIZE_CALLS.with(std::cell::Cell::get)
}

/// [`read_bytes_inside`] that also requires valid UTF-8.
///
/// # Errors
///
/// Returns a [`ReadRefusal`] when a check fails, the read fails, or the
/// content is not valid UTF-8.
pub fn read_to_string_inside(
    root: &Path,
    path: &Path,
    max_bytes: u64,
) -> Result<String, ReadRefusal> {
    let bytes = read_bytes_inside(root, path, max_bytes)?;
    into_string(path, bytes)
}

/// Read `path` in full when it is a regular file with at most `max_bytes`
/// bytes, with no root check. Use this only for a path that may leave the
/// project by design, for example an absolute `extends` value of the user.
///
/// # Errors
///
/// Returns a [`ReadRefusal`] when a check fails, the read fails, or the
/// content is not valid UTF-8.
pub fn read_to_string_bounded(path: &Path, max_bytes: u64) -> Result<String, ReadRefusal> {
    let bytes = read_resolved(path, path, max_bytes)?;
    into_string(path, bytes)
}

/// [`read_to_string_bounded`] for bytes: read `path` in full when it is a
/// regular file with at most `max_bytes` bytes, with no root check.
///
/// # Errors
///
/// Returns a [`ReadRefusal`] when a check fails or the read fails.
pub fn read_bytes_bounded(path: &Path, max_bytes: u64) -> Result<Vec<u8>, ReadRefusal> {
    read_resolved(path, path, max_bytes)
}

/// [`read_bytes_bounded`] for a path that the caller already verified with
/// `symlink_metadata` to be a regular file (not a symlink, device, or FIFO).
///
/// The open refuses symlinks on Unix and Windows and checks the opened file
/// descriptor for regular-file type and size before reading.
///
/// # Errors
///
/// Returns a [`ReadRefusal`] when a check fails or the read fails.
pub fn read_bytes_bounded_prechecked(path: &Path, max_bytes: u64) -> Result<Vec<u8>, ReadRefusal> {
    read_resolved_inner(path, path, None, path, max_bytes, false)
}

/// Read `path` as [`std::fs::read`] does, but refuse a path that is not a
/// regular file.
///
/// A read of a special file can wait or can have no end. The check uses the
/// opened file, so it costs no more system calls than [`std::fs::read`]. The
/// read follows links and has no size limit.
///
/// Do not use it for a path that the user gives in a flag. Such a path can be
/// a pipe on purpose, for example `--diff-file <(git diff)`.
///
/// # Errors
///
/// Returns the error of the open or the read, and
/// [`std::io::ErrorKind::InvalidInput`] for a path that is not a regular file.
pub fn read_regular_file(path: impl AsRef<Path>) -> std::io::Result<Vec<u8>> {
    read_regular_up_to(path.as_ref(), u64::MAX)
}

/// [`read_regular_file`] as text.
///
/// # Errors
///
/// Returns an error of [`read_regular_file`], and
/// [`std::io::ErrorKind::InvalidData`] for content that is not UTF-8.
pub fn read_regular_text(path: impl AsRef<Path>) -> std::io::Result<String> {
    let path = path.as_ref();
    into_string(path, read_regular_file(path)?).map_err(ReadRefusal::into_io)
}

/// [`read_regular_file`] for a file of at most `max_bytes` bytes.
///
/// # Errors
///
/// Returns an error of [`read_regular_file`], and
/// [`std::io::ErrorKind::InvalidInput`] for a larger file.
pub fn read_regular_up_to(path: &Path, max_bytes: u64) -> std::io::Result<Vec<u8>> {
    let recorded = crate::installed_reads::start_read(path, path);
    let (file, meta) = open_regular_file(path)?;
    let bytes = read_opened(path, file, &meta, max_bytes).map_err(ReadRefusal::into_io)?;
    if let Some(started) = recorded {
        crate::installed_reads::record(path, path, &meta, started, &bytes);
    }
    Ok(bytes)
}

/// Open `path` as [`std::fs::File::open`] does, but refuse a path that is not
/// a regular file (see [`read_regular_file`]). Returns the metadata of the
/// opened file.
///
/// # Errors
///
/// Returns the error of the open or of the metadata call, and
/// [`std::io::ErrorKind::InvalidInput`] for a path that is not a regular file.
pub fn open_regular_file(path: &Path) -> std::io::Result<(std::fs::File, std::fs::Metadata)> {
    let file = open_without_blocking(path, false)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        let path = path.to_path_buf();
        return Err(ReadRefusal::NotRegularFile { path }.into_io());
    }
    Ok((file, meta))
}

/// Whether `path` is a regular file with at most `max_bytes` bytes, after a
/// link resolves. A bounded read of such a file does not refuse it for its
/// type or size.
#[must_use]
pub fn is_bounded_regular_file(path: &Path, max_bytes: u64) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() <= max_bytes)
}

/// Open `resolved_path` for reading without following symlinks below
/// `canonical_root`.
///
/// `canonical_root` is the resolved base directory and `resolved_path` is a
/// resolved file path below it. On Unix, this walks each path component from
/// `canonical_root` with `openat` (`O_DIRECTORY | O_NOFOLLOW`) and opens the
/// final entry with `O_NOFOLLOW | O_NONBLOCK | O_NOCTTY`. On Windows, this
/// opens `resolved_path` without a follow of a final link and verifies that
/// `GetFinalPathNameByHandleW` gives a path below `canonical_root`.
///
/// # Errors
///
/// Returns [`std::io::ErrorKind::PermissionDenied`] when `resolved_path` is
/// outside `canonical_root` or its opened target changed,
/// [`std::io::ErrorKind::InvalidInput`] when `resolved_path` does not name a
/// normal file path below `canonical_root`, or the underlying OS error.
pub fn open_file_inside_resolved(
    canonical_root: &Path,
    resolved_path: &Path,
) -> std::io::Result<std::fs::File> {
    let relative = resolved_path.strip_prefix(canonical_root).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "target path is outside the resolved root directory",
        )
    })?;
    open_relative_inside_resolved(canonical_root, relative, resolved_path)
}

#[cfg(unix)]
const fn dir_traversal_flags() -> rustix::fs::OFlags {
    use rustix::fs::OFlags;

    #[cfg(any(target_os = "linux", target_os = "android", target_os = "freebsd"))]
    {
        OFlags::PATH
            .union(OFlags::DIRECTORY)
            .union(OFlags::CLOEXEC)
            .union(OFlags::NOFOLLOW)
    }
    #[cfg(target_os = "macos")]
    {
        // macOS `O_SEARCH` is `O_EXEC (0x4000_0000) | O_DIRECTORY`: allows
        // traversing execute-only (mode 0111/0711) directories with `openat`.
        const O_EXEC: u32 = 0x4000_0000;
        OFlags::from_bits_retain(O_EXEC)
            .union(OFlags::DIRECTORY)
            .union(OFlags::CLOEXEC)
            .union(OFlags::NOFOLLOW)
    }
    #[cfg(not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "freebsd",
        target_os = "macos"
    )))]
    {
        OFlags::RDONLY
            .union(OFlags::DIRECTORY)
            .union(OFlags::CLOEXEC)
            .union(OFlags::NOFOLLOW)
    }
}

#[cfg(unix)]
fn open_relative_inside_resolved(
    canonical_root: &Path,
    relative: &Path,
    _resolved_path: &Path,
) -> std::io::Result<std::fs::File> {
    use rustix::fs::{Mode, OFlags, open, openat};

    let dir_flags = dir_traversal_flags();
    let mut components = relative.components().peekable();
    let mut directory = open(canonical_root, dir_flags, Mode::empty())?;

    while let Some(component) = components.next() {
        let std::path::Component::Normal(name) = component else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "target path contains an invalid path component",
            ));
        };
        if components.peek().is_some() {
            directory = openat(&directory, name, dir_flags, Mode::empty())?;
        } else {
            let file = openat(
                &directory,
                name,
                OFlags::RDONLY
                    | OFlags::CLOEXEC
                    | OFlags::NOFOLLOW
                    | OFlags::NONBLOCK
                    | OFlags::NOCTTY,
                Mode::empty(),
            )?;
            return Ok(file.into());
        }
    }

    Err(std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        "target path must name a file below the resolved root directory",
    ))
}

#[cfg(not(any(unix, windows)))]
fn open_relative_inside_resolved(
    _canonical_root: &Path,
    relative: &Path,
    resolved_path: &Path,
) -> std::io::Result<std::fs::File> {
    let mut has_component = false;
    for component in relative.components() {
        let std::path::Component::Normal(_) = component else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "target path contains an invalid path component",
            ));
        };
        has_component = true;
    }
    if !has_component {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "target path must name a file below the resolved root directory",
        ));
    }
    std::fs::File::open(resolved_path)
}

fn read_resolved(path: &Path, resolved: &Path, max_bytes: u64) -> Result<Vec<u8>, ReadRefusal> {
    read_resolved_inner(path, path, None, resolved, max_bytes, true)
}

/// `lookup` is `path` joined to the root that the caller gave.
pub(crate) fn read_resolved_inside(
    path: &Path,
    lookup: &Path,
    canonical_root: &Path,
    resolved: &Path,
    max_bytes: u64,
) -> Result<Vec<u8>, ReadRefusal> {
    read_resolved_inner(
        path,
        lookup,
        Some(canonical_root),
        resolved,
        max_bytes,
        true,
    )
}

fn read_resolved_inner(
    path: &Path,
    lookup: &Path,
    canonical_root: Option<&Path>,
    resolved: &Path,
    max_bytes: u64,
    check_metadata_before_open: bool,
) -> Result<Vec<u8>, ReadRefusal> {
    let io = |source: std::io::Error| ReadRefusal::Io {
        path: path.to_path_buf(),
        source,
    };
    let not_regular = || ReadRefusal::NotRegularFile {
        path: path.to_path_buf(),
    };
    let too_large = || ReadRefusal::TooLarge {
        path: path.to_path_buf(),
        max_bytes,
    };
    let recorded = crate::installed_reads::start_read(lookup, resolved);
    // The check before the open skips a device or a FIFO without opening it.
    // The path can change between that check and the open, so the opened
    // file is checked again. The open does not wait for a FIFO writer.
    if check_metadata_before_open {
        // A confined path has no links, so a link there is a swap.
        let pre = match canonical_root {
            Some(_) => std::fs::symlink_metadata(resolved),
            None => std::fs::metadata(resolved),
        }
        .map_err(io)?;
        if !pre.is_file() {
            return Err(not_regular());
        }
        if pre.len() > max_bytes {
            return Err(too_large());
        }
    }
    let file = match canonical_root {
        Some(root) => open_file_inside_resolved(root, resolved),
        None => open_without_blocking(resolved, !check_metadata_before_open),
    }
    .map_err(io)?;
    let meta = file.metadata().map_err(io)?;
    if !meta.is_file() {
        return Err(not_regular());
    }
    let bytes = read_opened(path, file, &meta, max_bytes)?;
    if let Some(started) = recorded {
        crate::installed_reads::record(lookup, resolved, &meta, started, &bytes);
    }
    Ok(bytes)
}

/// Read the regular file `file` with the metadata `meta`, up to `max_bytes`
/// bytes. `path` names the file in a refusal.
fn read_opened(
    path: &Path,
    file: std::fs::File,
    meta: &std::fs::Metadata,
    max_bytes: u64,
) -> Result<Vec<u8>, ReadRefusal> {
    let too_large = || ReadRefusal::TooLarge {
        path: path.to_path_buf(),
        max_bytes,
    };
    if meta.len() > max_bytes {
        return Err(too_large());
    }
    // Pre-allocate from the regular file length so Take::read_to_end reads in
    // one pass instead of growing from an empty buffer.
    let initial_cap = usize::try_from(meta.len().min(max_bytes).min(DEFAULT_MAX_READ_BYTES))
        .unwrap_or(0)
        .saturating_add(1);
    let mut bytes = Vec::with_capacity(initial_cap);
    // The file can grow after the metadata call, so the read stops one byte
    // past the limit and refuses the file when it reaches that byte.
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|source| ReadRefusal::Io {
            path: path.to_path_buf(),
            source,
        })?;
    if bytes.len() as u64 > max_bytes {
        return Err(too_large());
    }
    Ok(bytes)
}

/// Open `path` for reading. On Unix the open does not wait for the writer of
/// a FIFO, so a FIFO that replaces a checked file cannot hang the read, and a
/// terminal does not become the controlling terminal. When `no_follow` is
/// true, the open also refuses a final-component symlink.
#[cfg(unix)]
fn open_without_blocking(path: &Path, no_follow: bool) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut flags = rustix::fs::OFlags::NONBLOCK | rustix::fs::OFlags::NOCTTY;
    if no_follow {
        flags |= rustix::fs::OFlags::NOFOLLOW;
    }
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(flags.bits().cast_signed())
        .open(path)
}

/// Open `path` for reading, and refuse a pipe or another device. When
/// `no_follow` is true, the open also refuses a final-component link.
#[cfg(windows)]
fn open_without_blocking(path: &Path, no_follow: bool) -> std::io::Result<std::fs::File> {
    if no_follow {
        return crate::windows_open::open_no_follow(path);
    }
    let file = std::fs::File::open(path)?;
    crate::windows_open::ensure_disk_file(&file)?;
    Ok(file)
}

#[cfg(not(any(unix, windows)))]
fn open_without_blocking(path: &Path, _no_follow: bool) -> std::io::Result<std::fs::File> {
    std::fs::File::open(path)
}

fn into_string(path: &Path, bytes: Vec<u8>) -> Result<String, ReadRefusal> {
    String::from_utf8(bytes).map_err(|_| ReadRefusal::Io {
        path: path.to_path_buf(),
        source: std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "stream did not contain valid UTF-8",
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A path that leaves the canonical root and comes back through `..` is
    /// refused, whether the entry outside exists or not. Windows applies `..`
    /// by text before it opens a path, so the case exists on Unix only.
    #[test]
    #[cfg(unix)]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_path_that_leaves_the_canonical_root_and_comes_back_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let outer = canonicalize(dir.path()).unwrap();
        let root = outer.join("root");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        let reentry = root.join("../other/../root/sub");
        assert!(is_inside_canonical_root(&root, &root.join("sub")));
        assert!(!is_inside_canonical_root(&root, &reentry));
        std::fs::create_dir(outer.join("other")).unwrap();
        assert!(!is_inside_canonical_root(&root, &reentry));
    }

    /// The checked open does not wait for a FIFO writer, and the check of
    /// the opened file refuses what is not a regular file.
    #[test]
    #[cfg(unix)]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn the_open_does_not_wait_for_a_fifo_and_checks_the_opened_file() {
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("pipe.json");
        let status = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(status.success());
        let file = open_without_blocking(&fifo, false).unwrap();
        assert!(!file.metadata().unwrap().is_file());
        assert!(matches!(
            read_to_string_bounded(&fifo, 16),
            Err(ReadRefusal::NotRegularFile { .. })
        ));
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn reads_a_regular_file_inside_the_root() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.json"), "{}").unwrap();
        let text = read_to_string_inside(dir.path(), Path::new("a.json"), 16).unwrap();
        assert_eq!(text, "{}");
        let abs = dir.path().join("a.json");
        assert_eq!(read_bytes_inside(dir.path(), &abs, 16).unwrap(), b"{}");
        assert!(is_inside_root(dir.path(), &abs));
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn bounded_bytes_read_takes_regular_files_within_the_limit_only() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.json");
        std::fs::write(&file, "{}").unwrap();
        assert_eq!(read_bytes_bounded(&file, 16).unwrap(), b"{}");
        assert!(is_bounded_regular_file(&file, 16));
        assert!(read_bytes_bounded(&file, 1).is_err());
        assert!(!is_bounded_regular_file(&file, 1));
        assert!(read_bytes_bounded(dir.path(), 16).is_err());
        assert!(!is_bounded_regular_file(dir.path(), 16));
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn refuses_a_file_over_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.json"), "0123456789").unwrap();
        let err = read_to_string_inside(dir.path(), Path::new("a.json"), 4).unwrap_err();
        assert!(matches!(err, ReadRefusal::TooLarge { max_bytes: 4, .. }));
        assert!(!err.to_string().contains("0123"));
        let err = read_to_string_bounded(&dir.path().join("a.json"), 4).unwrap_err();
        assert!(matches!(err, ReadRefusal::TooLarge { .. }));
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn refuses_a_directory() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        let err = read_to_string_inside(dir.path(), Path::new("sub"), 16).unwrap_err();
        assert!(matches!(err, ReadRefusal::NotRegularFile { .. }));
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn refuses_a_missing_file_and_reports_not_found() {
        let dir = tempfile::tempdir().unwrap();
        let err = read_to_string_inside(dir.path(), Path::new("none.json"), 16).unwrap_err();
        assert!(err.is_not_found());
        assert!(!is_inside_root(dir.path(), Path::new("none.json")));
        assert!(!is_inside_root(&dir.path().join("no-root"), Path::new("x")));
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn refuses_a_dot_dot_path_that_leaves_the_root() {
        let outer = tempfile::tempdir().unwrap();
        let root = outer.path().join("project");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(outer.path().join("other.txt"), "content-7531").unwrap();
        let err = read_to_string_inside(&root, Path::new("../other.txt"), 16).unwrap_err();
        assert!(matches!(err, ReadRefusal::OutsideRoot { .. }));
        assert!(!err.to_string().contains("content-7531"));
        assert!(!is_inside_root(&root, Path::new("../other.txt")));
    }

    /// A link that leaves the root and comes back through `..` is outside
    /// the root. The answer does not depend on whether the directory outside
    /// the root exists.
    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn refuses_a_link_that_leaves_the_root_and_comes_back() {
        for middle_exists in [true, false] {
            let outer = tempfile::tempdir().unwrap();
            let root = outer.path().join("project");
            std::fs::create_dir(&root).unwrap();
            std::fs::write(root.join("real.json"), "{}").unwrap();
            if middle_exists {
                std::fs::create_dir(outer.path().join("probe")).unwrap();
            }
            std::os::unix::fs::symlink("../probe/../project/real.json", root.join("a.json"))
                .unwrap();
            std::os::unix::fs::symlink(
                outer.path().join("probe/../project/real.json"),
                root.join("b.json"),
            )
            .unwrap();
            for name in ["a.json", "b.json"] {
                let path = Path::new(name);
                assert!(
                    !is_inside_root(&root, path),
                    "{name}, middle exists: {middle_exists}"
                );
                assert!(!ReadRoot::new(&root).is_inside(path), "{name}");
                assert!(
                    matches!(
                        read_bytes_inside(&root, path, 16),
                        Err(ReadRefusal::OutsideRoot { .. })
                    ),
                    "{name}, middle exists: {middle_exists}"
                );
            }
        }
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn refuses_a_link_that_leaves_the_root() {
        let outer = tempfile::tempdir().unwrap();
        let root = outer.path().join("project");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(outer.path().join("other.txt"), "content-7531").unwrap();
        std::os::unix::fs::symlink(outer.path().join("other.txt"), root.join("a.json")).unwrap();
        let err = read_to_string_inside(&root, Path::new("a.json"), 16).unwrap_err();
        assert!(matches!(err, ReadRefusal::OutsideRoot { .. }));
        assert!(!is_inside_root(&root, Path::new("a.json")));
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn allows_a_link_that_stays_inside_the_root() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("real.json"), "{}").unwrap();
        std::os::unix::fs::symlink("real.json", dir.path().join("a.json")).unwrap();
        let text = read_to_string_inside(dir.path(), Path::new("a.json"), 16).unwrap();
        assert_eq!(text, "{}");
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn refuses_a_dangling_link_as_outside_the_root() {
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink("/nonexistent/fallow/target", dir.path().join("a.json"))
            .unwrap();
        let err = read_to_string_inside(dir.path(), Path::new("a.json"), 16).unwrap_err();
        assert!(matches!(err, ReadRefusal::OutsideRoot { .. }), "{err:?}");
        assert!(!err.is_not_found());
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::os::unix::fs::symlink("missing-dir", dir.path().join("sub/link")).unwrap();
        let err = read_to_string_inside(dir.path(), Path::new("sub/link/a.json"), 16).unwrap_err();
        assert!(matches!(err, ReadRefusal::OutsideRoot { .. }), "{err:?}");
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_missing_file_inside_the_root_stays_not_found() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        for path in ["sub/none.json", "sub/../none.json", "none/a.json"] {
            let err = read_to_string_inside(dir.path(), Path::new(path), 16).unwrap_err();
            assert!(err.is_not_found(), "{path}: {err:?}");
        }
        let err = read_to_string_inside(dir.path(), Path::new("../none.json"), 16).unwrap_err();
        assert!(matches!(err, ReadRefusal::OutsideRoot { .. }), "{err:?}");
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_missing_file_through_another_spelling_of_the_root_stays_not_found() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("real");
        std::fs::create_dir(&root).unwrap();
        std::os::unix::fs::symlink(&root, dir.path().join("alias")).unwrap();
        let path = dir.path().join("alias/none.json");
        let err = read_to_string_inside(&root, &path, 16).unwrap_err();
        assert!(err.is_not_found(), "{err:?}");
    }

    /// A missing file inside the root costs no whole-path resolution beyond
    /// the one of the root.
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_missing_file_inside_the_root_costs_no_prefix_walk() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        let before = canonicalize_calls();
        let err = read_to_string_inside(dir.path(), Path::new("none.json"), 16).unwrap_err();
        assert!(err.is_not_found(), "{err:?}");
        // The root only.
        assert_eq!(canonicalize_calls() - before, 1);

        let reader = ReadRoot::new(dir.path());
        let before = canonicalize_calls();
        for name in [
            "a.json",
            "b.json",
            "sub/a.json",
            "sub/b.json",
            "sub/c.json",
            "none/a.json",
            "none/deeper/b.json",
        ] {
            let err = reader.read_to_string(Path::new(name), 16).unwrap_err();
            assert!(err.is_not_found(), "{name}: {err:?}");
        }
        assert_eq!(canonicalize_calls() - before, 0);
    }

    /// The kind of a read result, to compare two reads of one path.
    #[cfg(unix)]
    fn kind(result: Result<Vec<u8>, ReadRefusal>) -> String {
        match result {
            Ok(bytes) => format!("ok {bytes:?}"),
            Err(ReadRefusal::OutsideRoot { .. }) => "outside".to_string(),
            Err(ReadRefusal::NotRegularFile { .. }) => "not regular".to_string(),
            Err(ReadRefusal::TooLarge { .. }) => "too large".to_string(),
            Err(ReadRefusal::Io { source, .. }) => format!("io {:?}", source.kind()),
        }
    }

    /// A read root refuses each path that the free read refuses, with the
    /// same kind of refusal, and reads each file that the free read reads.
    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_read_root_gives_the_results_of_the_free_read() {
        let outer = tempfile::tempdir().unwrap();
        let root = outer.path().join("project");
        let elsewhere = outer.path().join("elsewhere");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::create_dir(&elsewhere).unwrap();
        std::fs::write(root.join("own.json"), "{}").unwrap();
        std::fs::write(outer.path().join("other.json"), "{}").unwrap();
        std::fs::write(root.join("big.json"), "0123456789").unwrap();
        let link = |target: &Path, name: &str| {
            std::os::unix::fs::symlink(target, root.join(name)).unwrap();
        };
        link(&outer.path().join("other.json"), "out.json");
        link(&elsewhere, "linked");
        link(Path::new("/nonexistent/fallow/target"), "dangling.json");
        link(Path::new("missing-dir"), "sub/dangling-dir");
        link(Path::new("own.json"), "inner.json");
        link(Path::new("/dev/zero"), "zero.json");
        let reader = ReadRoot::new(&root);
        let paths = [
            "own.json",
            "none.json",
            "big.json",
            "sub",
            "sub/none.json",
            "sub/../none.json",
            "none/a.json",
            "none/deeper/a.json",
            "sub/none/a.json",
            "linked/none/a.json",
            "../none.json",
            "../other.json",
            "out.json",
            "linked/none.json",
            "linked/../other.json",
            "dangling.json",
            "sub/dangling-dir/a.json",
            "inner.json",
            "zero.json",
            "own.json/a.json",
        ];
        let canonical = std::fs::canonicalize(&root).unwrap();
        let absolute = [
            canonical.join("own.json"),
            canonical.join("none.json"),
            canonical.join("none/a.json"),
            canonical.join("out.json"),
            canonical.join("linked/none.json"),
        ];
        let paths = paths
            .iter()
            .map(Path::new)
            .chain(absolute.iter().map(PathBuf::as_path));
        for path in paths {
            let free = kind(read_bytes_inside(&root, path, 4));
            assert_eq!(kind(reader.read_bytes(path, 4)), free, "{}", path.display());
            assert_eq!(
                reader.is_inside(path),
                is_inside_root(&root, path),
                "{}",
                path.display()
            );
        }
        assert_eq!(
            kind(read_bytes_inside(&root, Path::new("out.json"), 4)),
            "outside"
        );
        assert_eq!(
            kind(read_bytes_inside(&root, Path::new("linked/none.json"), 4)),
            "outside"
        );
        assert_eq!(
            kind(read_bytes_inside(&root, Path::new("linked/none/a.json"), 4)),
            "outside"
        );
        assert_eq!(
            kind(read_bytes_inside(
                &root,
                Path::new("sub/dangling-dir/a.json"),
                4
            )),
            "outside"
        );
        assert_eq!(
            kind(read_bytes_inside(&root, Path::new("dangling.json"), 4)),
            "outside"
        );
        assert_eq!(
            kind(read_bytes_inside(&root, Path::new("sub"), 4)),
            "not regular"
        );
        assert_eq!(
            kind(read_bytes_inside(&root, Path::new("big.json"), 4)),
            "too large"
        );
    }

    /// A read root of a root that does not resolve refuses each read.
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_read_root_that_does_not_resolve_refuses_each_read() {
        let dir = tempfile::tempdir().unwrap();
        let reader = ReadRoot::new(&dir.path().join("none"));
        let err = reader.read_bytes(Path::new("a.json"), 16).unwrap_err();
        assert!(err.is_not_found(), "{err:?}");
        assert!(!reader.is_inside(Path::new("a.json")));
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "file system access is blocked by Miri isolation")]
    fn refuses_a_device_even_without_a_root_check() {
        let err = read_to_string_bounded(Path::new("/dev/zero"), 16).unwrap_err();
        assert!(matches!(err, ReadRefusal::NotRegularFile { .. }));
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn prechecked_bounded_read_reads_regular_files_and_refuses_oversized_or_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.json");
        let payload = "x".repeat(4096);
        std::fs::write(&file, &payload).unwrap();
        assert_eq!(
            read_bytes_bounded_prechecked(&file, 8192).unwrap(),
            payload.as_bytes()
        );
        assert!(matches!(
            read_bytes_bounded_prechecked(&file, 1024),
            Err(ReadRefusal::TooLarge {
                max_bytes: 1024,
                ..
            })
        ));
        #[cfg(unix)]
        assert!(matches!(
            read_bytes_bounded_prechecked(dir.path(), 8192),
            Err(ReadRefusal::NotRegularFile { .. })
        ));
        #[cfg(not(unix))]
        assert!(matches!(
            read_bytes_bounded_prechecked(dir.path(), 8192),
            Err(ReadRefusal::NotRegularFile { .. } | ReadRefusal::Io { .. })
        ));
        #[cfg(unix)]
        {
            let link = dir.path().join("link.json");
            std::os::unix::fs::symlink(&file, &link).unwrap();
            assert!(read_bytes_bounded_prechecked(&link, 8192).is_err());
        }
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn open_file_inside_resolved_rejects_outside_and_root_paths() {
        let outer = tempfile::tempdir().unwrap();
        let root = outer.path().join("project");
        let sub = root.join("nested");
        std::fs::create_dir_all(&sub).unwrap();
        let file = sub.join("config.json");
        let outside = outer.path().join("secret.json");
        std::fs::write(&file, "{}").unwrap();
        std::fs::write(&outside, "secret").unwrap();

        let canonical_root = std::fs::canonicalize(&root).unwrap();
        let resolved_file = std::fs::canonicalize(&file).unwrap();
        let resolved_outside = std::fs::canonicalize(&outside).unwrap();

        let mut opened = open_file_inside_resolved(&canonical_root, &resolved_file).unwrap();
        let mut text = String::new();
        opened.read_to_string(&mut text).unwrap();
        assert_eq!(text, "{}");

        let outside_err =
            open_file_inside_resolved(&canonical_root, &resolved_outside).unwrap_err();
        assert_eq!(outside_err.kind(), std::io::ErrorKind::PermissionDenied);

        let root_err = open_file_inside_resolved(&canonical_root, &canonical_root).unwrap_err();
        assert_eq!(root_err.kind(), std::io::ErrorKind::InvalidInput);
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn open_file_inside_resolved_rejects_swapped_intermediate_and_final_symlinks() {
        let outer = tempfile::tempdir().unwrap();
        let root = outer.path().join("project");
        let nested = root.join("nested");
        let outside_dir = outer.path().join("outside");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::create_dir_all(&outside_dir).unwrap();
        let target = nested.join("data.json");
        let outside_file = outside_dir.join("data.json");
        std::fs::write(&target, "inside").unwrap();
        std::fs::write(&outside_file, "outside").unwrap();

        let canonical_root = std::fs::canonicalize(&root).unwrap();
        let resolved_target = std::fs::canonicalize(&target).unwrap();

        // Final component replaced by a symlink after resolution.
        std::fs::remove_file(&target).unwrap();
        std::os::unix::fs::symlink(&outside_file, &target).unwrap();
        assert!(open_file_inside_resolved(&canonical_root, &resolved_target).is_err());

        // Intermediate directory replaced by a symlink after resolution.
        std::fs::remove_file(&target).unwrap();
        std::fs::remove_dir(&nested).unwrap();
        std::os::unix::fs::symlink(&outside_dir, &nested).unwrap();
        assert!(open_file_inside_resolved(&canonical_root, &resolved_target).is_err());
    }

    #[cfg(any(
        target_os = "linux",
        target_os = "android",
        target_os = "freebsd",
        target_os = "macos"
    ))]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn guarded_read_traverses_search_only_intermediate_directory() {
        use std::os::unix::fs::PermissionsExt as _;

        let outer = tempfile::tempdir().unwrap();
        let root = outer.path().join("project");
        let hidden = root.join("exec-only");
        std::fs::create_dir_all(&hidden).unwrap();
        let file = hidden.join("config.json");
        std::fs::write(&file, "{}").unwrap();
        std::fs::set_permissions(&hidden, std::fs::Permissions::from_mode(0o111)).unwrap();

        let result = read_to_string_inside(&root, Path::new("exec-only/config.json"), 64);

        // Restore mode before asserting so tempdir cleanup always removes it.
        let _ = std::fs::set_permissions(&hidden, std::fs::Permissions::from_mode(0o755));
        assert_eq!(result.unwrap(), "{}");
    }

    /// A missing file behind a path that leaves the root and comes back must
    /// not show whether the directory outside the root exists.
    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_missing_file_behind_a_reentering_path_does_not_probe_outside_the_root() {
        for probe_exists in [true, false] {
            let outer = tempfile::tempdir().unwrap();
            let root = outer.path().join("project");
            std::fs::create_dir(&root).unwrap();
            if probe_exists {
                std::fs::create_dir(outer.path().join("probe")).unwrap();
            }
            let path = Path::new("../probe/../project/none.json");
            let free = kind(read_bytes_inside(&root, path, 16));
            let reader = kind(ReadRoot::new(&root).read_bytes(path, 16));
            assert_eq!((free.as_str(), reader.as_str()), ("outside", "outside"));
        }
    }

    /// The working directory of a test is the crate directory.
    #[test]
    #[cfg_attr(miri, ignore = "file system access is blocked by Miri isolation")]
    fn a_missing_file_below_a_relative_root_stays_not_found() {
        for (root, path) in [(".", "src/none.rs"), ("src", "none.rs")] {
            let (root, path) = (Path::new(root), Path::new(path));
            assert!(
                read_bytes_inside(root, path, 16)
                    .unwrap_err()
                    .is_not_found()
            );
            let reader = ReadRoot::new(root);
            assert!(reader.read_bytes(path, 16).unwrap_err().is_not_found());
            assert!(!reader.is_inside(path));
        }
    }
}
