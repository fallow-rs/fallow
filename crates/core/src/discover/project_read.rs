//! Bounded reads of project files for the plugin, CI, hook and
//! infrastructure readers.
//!
//! A cloned repository can commit a symlink where one of these readers reads
//! a file or lists a directory. Each read here goes through the bounded read
//! helper, so a file that resolves outside the read scope of the project (see
//! [`fallow_config::project_scope_base`]), is not a regular file or is too large counts
//! as a missing file. No message names its content.

use std::borrow::Cow;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use dashmap::{DashMap, DashSet};
use fallow_config::PackageJson;
use fallow_io::read_guard::{
    DEFAULT_MAX_READ_BYTES, is_inside_resolved_root, is_inside_root, read_bytes_inside_resolved,
};
use rustc_hash::FxBuildHasher;
use xxhash_rust::xxh3::xxh3_64;

/// The read scope base of `root` (see [`fallow_config::project_scope_base`]).
/// A link below the root may point at a shared file anywhere inside this
/// base, such as a config of the monorepo above a package root.
fn scope_base(root: &Path) -> PathBuf {
    fallow_config::project_scope_base(root)
}

/// The scope base of `root` and its resolved form, or `None` for the
/// resolved form when the base does not resolve. A guarded read resolves its
/// root first, and the readers of all workspace packages read below the same
/// base, so each thread resolves a base once per [`fallow_config::scope_generation`].
fn resolved_scope_base(root: &Path) -> (PathBuf, Option<PathBuf>) {
    let generation = fallow_config::scope_generation();
    if root.is_absolute()
        && let Some(cached) = RESOLVED_ROOTS
            .try_with(|cache| {
                let cache = cache.borrow();
                (cache.0 == generation)
                    .then(|| cache.1.get(root).cloned())
                    .flatten()
            })
            .ok()
            .flatten()
    {
        return cached;
    }
    let base = scope_base(root);
    let known = RESOLVED_BASES
        .try_with(|cache| {
            let cache = cache.borrow();
            (cache.0 == generation)
                .then(|| cache.1.get(&base).cloned())
                .flatten()
        })
        .ok()
        .flatten();
    let resolved = if let Some(resolved) = known {
        resolved
    } else {
        let resolved = fallow_io::read_guard::resolve_root(&base).ok();
        let _ = RESOLVED_BASES.try_with(|cache| {
            let mut cache = cache.borrow_mut();
            if cache.0 != generation {
                cache.1.clear();
                cache.0 = generation;
            }
            cache.1.insert(base.clone(), resolved.clone());
        });
        resolved
    };
    if root.is_absolute() {
        let _ = RESOLVED_ROOTS.try_with(|cache| {
            let mut cache = cache.borrow_mut();
            if cache.0 != generation {
                cache.1.clear();
                cache.0 = generation;
            }
            cache
                .1
                .insert(root.to_path_buf(), (base.clone(), resolved.clone()));
        });
    }
    (base, resolved)
}

type ResolvedRootsCache = (
    u64,
    rustc_hash::FxHashMap<PathBuf, (PathBuf, Option<PathBuf>)>,
);

std::thread_local! {
    /// The resolved form of each scope base that this thread read below, with
    /// the [`fallow_config::scope_generation`] of the entries.
    static RESOLVED_BASES: std::cell::RefCell<(
        u64,
        rustc_hash::FxHashMap<PathBuf, Option<PathBuf>>,
    )> = std::cell::RefCell::default();

    /// The `(base, resolved)` pair for each absolute root on this thread, with
    /// the [`fallow_config::scope_generation`] of the entries.
    static RESOLVED_ROOTS: std::cell::RefCell<ResolvedRootsCache> =
        std::cell::RefCell::default();
}

/// [`fallow_io::read_guard::read_bytes_inside`] below the scope base of
/// `root`.
fn read_inside_scope(root: &Path, path: &Path) -> Option<Vec<u8>> {
    if path.is_absolute() && is_listed_absent(path) {
        return None;
    }
    let (base, resolved) = resolved_scope_base(root);
    read_inside_scope_with_base(&base, resolved.as_deref(), path)
}

fn is_plain_below(base: &Path, path: &Path) -> bool {
    path.starts_with(base)
        && path.components().all(|component| {
            matches!(
                component,
                Component::Normal(_) | Component::RootDir | Component::Prefix(_)
            )
        })
}

/// The guarded read of `path` below the already-resolved scope `base`.
///
/// A non-symlink regular file in a directory known to resolve inside `base`
/// uses one `symlink_metadata` check plus a prechecked bounded read instead of
/// walking every path component and re-stating the file.
fn read_inside_scope_with_base(
    base: &Path,
    resolved: Option<&Path>,
    path: &Path,
) -> Option<Vec<u8>> {
    let joined: Cow<'_, Path> = if path.is_absolute() {
        Cow::Borrowed(path)
    } else {
        Cow::Owned(base.join(path))
    };
    let plain_below = is_plain_below(base, &joined);
    if !path.is_absolute() && plain_below && is_listed_absent(&joined) {
        return None;
    }
    match joined.symlink_metadata() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            record_traced_missing(&joined);
            return None;
        }
        Ok(meta) if !meta.file_type().is_symlink() => {
            if !meta.is_file() || meta.len() > DEFAULT_MAX_READ_BYTES {
                record_traced_missing(&joined);
                return None;
            }
            if plain_below
                && let Some(dir) = joined.parent()
                && dir_inside_scope_cached(base, dir)
            {
                let bytes = fallow_io::read_guard::read_bytes_bounded_prechecked(
                    &joined,
                    DEFAULT_MAX_READ_BYTES,
                )
                .ok();
                if let Some(ref data) = bytes {
                    record_traced_file_bytes(&joined, data);
                } else {
                    record_traced_missing(&joined);
                }
                return bytes;
            }
        }
        Ok(_) | Err(_) => {}
    }
    let Some(resolved) = resolved else {
        record_traced_missing(&joined);
        return None;
    };
    let bytes = read_bytes_inside_resolved(base, resolved, path, DEFAULT_MAX_READ_BYTES).ok();
    if let Some(ref data) = bytes {
        record_traced_file_bytes(&joined, data);
    } else {
        record_traced_missing(&joined);
    }
    bytes
}

/// [`dir_inside_scope`] with a copy of its positive answers on this thread,
/// so a repeated check takes no lock.
fn dir_inside_scope_cached(base: &Path, dir: &Path) -> bool {
    let generation = fallow_config::scope_generation();
    let known = INSIDE_DIRS
        .try_with(|dirs| {
            let dirs = dirs.borrow();
            dirs.0 == generation && dirs.1.get(base).is_some_and(|inside| inside.contains(dir))
        })
        .unwrap_or(false);
    if known {
        return true;
    }
    let inside = dir_inside_scope(base, dir);
    if inside {
        let _ = INSIDE_DIRS.try_with(|dirs| {
            let mut dirs = dirs.borrow_mut();
            if dirs.0 != generation {
                dirs.1.clear();
                dirs.0 = generation;
            }
            dirs.1
                .entry(base.to_path_buf())
                .or_default()
                .insert(dir.to_path_buf());
        });
    }
    inside
}

/// [`Path::canonicalize`] with a copy of each result on this thread for one
/// [`fallow_config::scope_generation`]. The script readers resolve the same
/// package directories for each script of each workspace package.
pub fn canonicalize_cached(path: &Path) -> Option<PathBuf> {
    let generation = fallow_config::scope_generation();
    let known = CANONICAL_PATHS
        .try_with(|paths| {
            let paths = paths.borrow();
            (paths.0 == generation)
                .then(|| paths.1.get(path).cloned())
                .flatten()
        })
        .ok()
        .flatten();
    if let Some(canonical) = known {
        return canonical;
    }
    let canonical = path.canonicalize().ok();
    let _ = CANONICAL_PATHS.try_with(|paths| {
        let mut paths = paths.borrow_mut();
        if paths.0 != generation {
            paths.1.clear();
            paths.0 = generation;
        }
        paths.1.insert(path.to_path_buf(), canonical.clone());
    });
    canonical
}

std::thread_local! {
    /// The results of [`canonicalize_cached`] on this thread.
    static CANONICAL_PATHS: std::cell::RefCell<(
        u64,
        rustc_hash::FxHashMap<PathBuf, Option<PathBuf>>,
    )> = std::cell::RefCell::default();

    /// The directories that this thread found inside each scope base, with
    /// the [`fallow_config::scope_generation`] of the entries.
    static INSIDE_DIRS: std::cell::RefCell<(
        u64,
        rustc_hash::FxHashMap<PathBuf, rustc_hash::FxHashSet<PathBuf>>,
    )> = std::cell::RefCell::default();
}

std::thread_local! {
    static PROJECT_ROOT: std::cell::RefCell<Option<PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

/// Run `resolve` with `project_root` as the project root of the config
/// readers on this thread (see [`config_project_root`]). The plugin registry
/// sets it around each config resolution, so a reader deep in a config walk
/// reads in the scope of the project and not of the config directory.
pub fn with_project_root<T>(project_root: &Path, resolve: impl FnOnce() -> T) -> T {
    let previous = PROJECT_ROOT.with(|root| root.replace(Some(project_root.to_path_buf())));
    let _restore = RestoreProjectRoot(previous);
    resolve()
}

/// Puts the previous project root back when it drops, also when `resolve`
/// of [`with_project_root`] panics.
struct RestoreProjectRoot(Option<PathBuf>);

impl Drop for RestoreProjectRoot {
    fn drop(&mut self) {
        let previous = self.0.take();
        // The thread-local can be gone while the thread ends.
        let _ = PROJECT_ROOT.try_with(|root| *root.borrow_mut() = previous);
    }
}

/// `run` with the project root of this thread (see [`with_project_root`]),
/// for a closure that runs on another thread, such as a bounded parse.
pub fn carry_project_root<T>(run: impl FnOnce() -> T + Send) -> impl FnOnce() -> T + Send {
    let project_root = PROJECT_ROOT.with(|root| root.borrow().clone());
    move || match project_root {
        Some(project_root) => with_project_root(&project_root, run),
        None => run(),
    }
}

/// The project root of a config reader: the root that
/// [`with_project_root`] set on this thread, or `config_dir` when a caller
/// outside a config resolution set none.
pub fn config_project_root(config_dir: &Path) -> PathBuf {
    PROJECT_ROOT
        .with(|root| root.borrow().clone())
        .unwrap_or_else(|| config_dir.to_path_buf())
}

/// The text of the project file `path`, or `None` when it is missing or the
/// read is refused.
pub fn read_project_file(root: &Path, path: &Path) -> Option<String> {
    String::from_utf8(read_inside_scope(root, path)?).ok()
}

/// The bytes of the project file `path`, or `None` when it is missing or the
/// read is refused.
pub fn read_project_bytes(root: &Path, path: &Path) -> Option<Vec<u8>> {
    read_inside_scope(root, path)
}

/// True when the listing of the parent directory of `path` shows that no
/// entry has its name. `false` means that the caller must probe the path.
///
/// The plugin, hook and script readers probe the same few dozen config names
/// in each workspace package, and most of them do not exist. One listing of
/// the directory answers all of those probes, where each probe costs a
/// `lstat` or `stat` call. Listings apply only while a [`ListingScope`] is
/// open, and each directory is listed once per scope and shared across worker
/// threads. So a file system change during one stage is not seen, and a change
/// between two stages is.
///
/// A file system can ignore the case or the Unicode form of a name. So a
/// listed name that is equal to the probed name with the ASCII case ignored,
/// or a listing with a name that is not ASCII, gives `false`.
pub fn is_listed_absent(path: &Path) -> bool {
    // A relative path resolves against the working directory, which a
    // listing key does not capture, and `x` has the parent `""`.
    if !path.is_absolute() || OPEN_LISTING_SCOPES.load(Ordering::Acquire) == 0 {
        return false;
    }
    let (Some(dir), Some(Component::Normal(name))) = (path.parent(), path.components().next_back())
    else {
        return false;
    };
    let Some(name) = name.to_str().filter(|name| name.is_ascii()) else {
        return false;
    };
    let generation = LISTING_EPOCH.load(Ordering::Acquire);
    let local_hit = DIR_LISTINGS
        .try_with(|listings| {
            let mut listings = listings.borrow_mut();
            if listings.0 != generation {
                listings.1.clear();
                listings.0 = generation;
            }
            listings.1.get(dir).map(|listing| listing.lacks(name))
        })
        .ok()
        .flatten();
    if let Some(absent) = local_hit {
        return absent;
    }
    let shared = SHARED_DIR_LISTINGS.get_or_init(RwLock::default);
    let from_shared = shared.read().ok().and_then(|cache| {
        (cache.0 == generation)
            .then(|| cache.1.get(dir).map(Arc::clone))
            .flatten()
    });
    let listing = match from_shared {
        Some(listing) => listing,
        None => {
            let listing = Arc::new(DirListing::read(dir));
            if let Ok(mut cache) = shared.write()
                && OPEN_LISTING_SCOPES.load(Ordering::Acquire) > 0
                && LISTING_EPOCH.load(Ordering::Acquire) == generation
            {
                if cache.0 != generation {
                    cache.1.clear();
                    cache.0 = generation;
                }
                cache
                    .1
                    .entry(dir.to_path_buf())
                    .or_insert_with(|| Arc::clone(&listing));
            }
            listing
        }
    };
    let absent = listing.lacks(name);
    if OPEN_LISTING_SCOPES.load(Ordering::Acquire) > 0
        && LISTING_EPOCH.load(Ordering::Acquire) == generation
    {
        let _ = DIR_LISTINGS.try_with(|listings| {
            let mut listings = listings.borrow_mut();
            if listings.0 != generation {
                listings.1.clear();
                listings.0 = generation;
            }
            listings.1.insert(dir.to_path_buf(), listing);
        });
    }
    absent
}

/// The names in one directory, with the ASCII letters in lower case.
enum DirListing {
    /// The directory does not exist, so no entry exists below it.
    Missing,
    /// The directory holds only names in ASCII.
    Names(rustc_hash::FxHashSet<Box<str>>),
    /// The listing failed, or a name is not ASCII. The listing answers no
    /// probe.
    Unknown,
}

impl DirListing {
    fn read(dir: &Path) -> Self {
        record_traced_dir(dir);
        let entries = match std::fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Self::Missing,
            Err(_) => return Self::Unknown,
        };
        let mut names = rustc_hash::FxHashSet::default();
        for entry in entries {
            let Ok(entry) = entry else {
                return Self::Unknown;
            };
            let file_name = entry.file_name();
            let Some(name) = file_name.to_str().filter(|name| name.is_ascii()) else {
                return Self::Unknown;
            };
            names.insert(name.to_ascii_lowercase().into_boxed_str());
        }
        Self::Names(names)
    }

    fn lacks(&self, name: &str) -> bool {
        match self {
            Self::Missing => true,
            Self::Names(names) => {
                if name.bytes().any(|byte| byte.is_ascii_uppercase()) {
                    !names.contains(name.to_ascii_lowercase().as_str())
                } else {
                    !names.contains(name)
                }
            }
            Self::Unknown => false,
        }
    }
}

/// The count of open [`ListingScope`]s.
static OPEN_LISTING_SCOPES: AtomicUsize = AtomicUsize::new(0);

/// The count of [`ListingScope`]s opened so far. A listing is valid only for
/// the epoch in which it was read.
static LISTING_EPOCH: AtomicU64 = AtomicU64::new(0);

type SharedDirListings = (u64, rustc_hash::FxHashMap<PathBuf, Arc<DirListing>>);

/// Directory listings shared across worker threads for the active
/// [`ListingScope`] epoch.
static SHARED_DIR_LISTINGS: OnceLock<RwLock<SharedDirListings>> = OnceLock::new();

/// The active [`ListingScope`] epoch, or `None` when no scope is open.
pub fn active_listing_epoch() -> Option<u64> {
    if OPEN_LISTING_SCOPES.load(Ordering::Acquire) == 0 {
        return None;
    }
    let epoch = LISTING_EPOCH.load(Ordering::Acquire);
    (OPEN_LISTING_SCOPES.load(Ordering::Acquire) > 0
        && LISTING_EPOCH.load(Ordering::Acquire) == epoch)
        .then_some(epoch)
}

/// A stage of the analysis that may answer probes from directory listings
/// (see [`is_listed_absent`]). Each scope starts a new epoch, so no listing
/// of an earlier stage applies. Outside of all scopes, each probe asks the
/// file system.
#[must_use = "the scope closes when the value drops"]
pub struct ListingScope(());

impl ListingScope {
    /// Open a scope until the returned value drops.
    pub fn open() -> Self {
        LISTING_EPOCH.fetch_add(1, Ordering::AcqRel);
        OPEN_LISTING_SCOPES.fetch_add(1, Ordering::AcqRel);
        Self(())
    }
}

impl Drop for ListingScope {
    fn drop(&mut self) {
        // Close the scope before bumping the epoch so concurrent readers never
        // cache entries under the closed epoch.
        let prev = OPEN_LISTING_SCOPES.fetch_sub(1, Ordering::AcqRel);
        let dropped_epoch = LISTING_EPOCH.fetch_add(1, Ordering::AcqRel);
        if prev == 1 {
            if let Some(shared) = SHARED_DIR_LISTINGS.get()
                && let Ok(mut cache) = shared.write()
                && cache.0 <= dropped_epoch
            {
                cache.1.clear();
            }
            crate::plugins::clear_tsconfig_cache(dropped_epoch);
        }
    }
}

std::thread_local! {
    /// The listing of each directory that this thread probed, with the
    /// listing epoch of the entries.
    static DIR_LISTINGS: std::cell::RefCell<(
        u64,
        rustc_hash::FxHashMap<PathBuf, Arc<DirListing>>,
    )> = std::cell::RefCell::default();
}

/// The entries of the project directory `dir`, or `None` when it is missing
/// or resolves outside the read scope of `root`.
pub fn read_project_dir(root: &Path, dir: &Path) -> Option<std::fs::ReadDir> {
    #[cfg(test)]
    GUARDED_DIR_READS.with(|reads| reads.set(reads.get() + 1));
    record_traced_dir(dir);
    if !is_inside_scope(root, dir) {
        return None;
    }
    std::fs::read_dir(dir).ok()
}

#[cfg(test)]
std::thread_local! {
    static GUARDED_DIR_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The number of [`read_project_dir`] calls on this thread, for tests that
/// check that a scan does not list a directory.
#[cfg(test)]
pub fn guarded_dir_reads_for_test() -> usize {
    GUARDED_DIR_READS.with(std::cell::Cell::get)
}

/// True when `path` resolves inside the read scope of `root`.
pub fn is_inside_scope(root: &Path, path: &Path) -> bool {
    let (base, resolved) = resolved_scope_base(root);
    resolved.is_some_and(|resolved| is_inside_resolved_root(&base, &resolved, path))
}

/// True when `path` is a regular file that resolves inside the read scope of
/// `root`.
pub fn is_project_file(root: &Path, path: &Path) -> bool {
    if is_listed_absent(path) {
        return false;
    }
    let found = path.is_file() && is_inside_scope(root, path);
    if found {
        record_traced_file_exists(path);
    } else {
        record_traced_missing(path);
    }
    found
}

/// [`Path::is_file`] for a probe of a config name that most projects do not
/// have. A name that the listing of its directory lacks costs no `stat` call
/// (see [`is_listed_absent`]).
pub fn is_probed_file(path: &Path) -> bool {
    if is_listed_absent(path) {
        return false;
    }
    let found = path.is_file();
    if found {
        record_traced_file_exists(path);
    } else {
        record_traced_missing(path);
    }
    found
}

/// [`Path::is_dir`] for a probe, see [`is_probed_file`].
pub fn is_probed_dir(path: &Path) -> bool {
    if is_listed_absent(path) {
        return false;
    }
    let found = path.is_dir();
    if found {
        record_traced_dir_exists(path);
    } else {
        record_traced_missing(path);
    }
    found
}

/// [`Path::exists`] for a probe, see [`is_probed_file`].
pub fn probed_exists(path: &Path) -> bool {
    if is_listed_absent(path) {
        return false;
    }
    let found = path.exists();
    if found {
        if path.is_dir() {
            record_traced_dir_exists(path);
        } else {
            record_traced_file_exists(path);
        }
    } else {
        record_traced_missing(path);
    }
    found
}

/// [`is_project_file`] for one candidate of a probe. A missing candidate
/// costs one `lstat` call. A candidate that resolves outside the scope
/// counts as missing, whether its target exists or not.
///
/// A candidate that is not a symlink resolves where its directory resolves,
/// so only the directory needs the scope check, and each directory gets it
/// once per run.
pub fn is_probed_project_file(root: &Path, path: &Path) -> bool {
    if is_listed_absent(path) {
        return false;
    }
    let Ok(meta) = path.symlink_metadata() else {
        record_traced_missing(path);
        return false;
    };
    if meta.file_type().is_symlink() {
        let found = is_inside_scope(root, path) && path.is_file();
        if found {
            record_traced_file_exists(path);
        } else {
            record_traced_missing(path);
        }
        return found;
    }
    if !meta.is_file() {
        record_traced_missing(path);
        return false;
    }
    let Some(dir) = path.parent() else {
        record_traced_missing(path);
        return false;
    };
    let (base, _) = resolved_scope_base(root);
    let found = dir_inside_scope_cached(&base, dir);
    if found {
        record_traced_file_exists(path);
    } else {
        record_traced_missing(path);
    }
    found
}

/// Whether the directory `dir` resolves inside the scope base `base`. A
/// directory that is not a symlink resolves where its parent resolves, so a
/// directory below a checked parent costs one `lstat`. A directory with a
/// `.` or `..` component, or one that is not spelled below the base, gets
/// the full check, because its text parent is not where it resolves.
fn dir_inside_scope(base: &Path, dir: &Path) -> bool {
    fallow_config::dir_inside_scope_base(base, dir, || {
        let plain = dir.components().all(|component| {
            matches!(
                component,
                Component::Normal(_) | Component::RootDir | Component::Prefix(_)
            )
        });
        let parent_below_base = dir
            .parent()
            .filter(|parent| plain && parent.starts_with(base));
        match (parent_below_base, dir.symlink_metadata()) {
            (Some(parent), Ok(meta)) if meta.is_dir() => dir_inside_scope(base, parent),
            _ => is_inside_root(base, dir),
        }
    })
}

/// The bounded reads of one scan of many candidate files under `root`, such
/// as the hook scan. The read scope base of `root` and its resolved form are
/// found once, so a missing candidate costs one `lstat` call. Each read gives
/// the same result as the matching free function with the same `root`.
pub struct ProjectReader {
    base: PathBuf,
    scope: fallow_io::read_guard::ReadRoot,
}

impl ProjectReader {
    /// A reader for the project root `root`.
    pub fn new(root: &Path) -> Self {
        let (base, resolved) = resolved_scope_base(root);
        let scope = match resolved {
            Some(resolved_path) => {
                fallow_io::read_guard::ReadRoot::with_resolved(&base, resolved_path)
            }
            None => fallow_io::read_guard::ReadRoot::new(&base),
        };
        Self { base, scope }
    }

    /// [`read_project_file`] with the root of this reader.
    pub fn read_file(&self, path: &Path) -> Option<String> {
        if path.is_absolute() && is_listed_absent(path) {
            return None;
        }
        let joined: Cow<'_, Path> = if path.is_absolute() {
            Cow::Borrowed(path)
        } else {
            Cow::Owned(self.base.join(path))
        };
        let plain_below = is_plain_below(&self.base, &joined);
        if !path.is_absolute() && plain_below && is_listed_absent(&joined) {
            return None;
        }
        match joined.symlink_metadata() {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                record_traced_missing(&joined);
                return None;
            }
            Ok(meta) if !meta.file_type().is_symlink() => {
                if !meta.is_file() || meta.len() > DEFAULT_MAX_READ_BYTES {
                    record_traced_missing(&joined);
                    return None;
                }
                if plain_below
                    && let Some(dir) = joined.parent()
                    && dir_inside_scope_cached(&self.base, dir)
                {
                    let content = fallow_io::read_guard::read_bytes_bounded_prechecked(
                        &joined,
                        DEFAULT_MAX_READ_BYTES,
                    )
                    .ok()
                    .and_then(|bytes| String::from_utf8(bytes).ok());
                    if let Some(ref text) = content {
                        record_traced_file_bytes(&joined, text.as_bytes());
                    } else {
                        record_traced_missing(&joined);
                    }
                    return content;
                }
            }
            Ok(_) | Err(_) => {}
        }
        let content = self.scope.read_to_string(path, DEFAULT_MAX_READ_BYTES).ok();
        if let Some(ref text) = content {
            record_traced_file_bytes(&joined, text.as_bytes());
        } else {
            record_traced_missing(&joined);
        }
        content
    }

    /// [`read_project_dir`] with the root of this reader.
    pub fn read_dir(&self, dir: &Path) -> Option<std::fs::ReadDir> {
        if dir.is_absolute() && is_listed_absent(dir) {
            return None;
        }
        record_traced_dir(dir);
        if !self.scope.is_inside(dir) {
            return None;
        }
        std::fs::read_dir(dir).ok()
    }

    /// [`is_project_file`] with the root of this reader.
    pub fn is_file(&self, path: &Path) -> bool {
        if is_listed_absent(path) {
            return false;
        }
        let Ok(meta) = path.symlink_metadata() else {
            record_traced_missing(path);
            return false;
        };
        let found = if meta.file_type().is_symlink() {
            path.is_file() && self.scope.is_inside(path)
        } else if !meta.is_file() {
            false
        } else if is_plain_below(&self.base, path)
            && let Some(dir) = path.parent()
            && dir_inside_scope_cached(&self.base, dir)
        {
            true
        } else {
            self.scope.is_inside(path)
        };
        if found {
            record_traced_file_exists(path);
        } else {
            record_traced_missing(path);
        }
        found
    }
}

/// One plugin-stage warning advisory captured for replay on warm cache hits.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TracedWarning {
    /// Optional process-wide dedupe key (matches `plugins::registry::should_warn`).
    pub dedupe_key: Option<String>,
    /// Exact warning text emitted via `tracing::warn!`.
    pub message: String,
}

/// Recorded filesystem accesses during one plugin and script stage run.
struct PluginReadTrace {
    scope_base: PathBuf,
    files: DashMap<PathBuf, Option<u64>, FxBuildHasher>,
    dirs: DashSet<PathBuf, FxBuildHasher>,
    dir_exists: DashSet<PathBuf, FxBuildHasher>,
    file_exists: DashSet<PathBuf, FxBuildHasher>,
    missing: DashSet<PathBuf, FxBuildHasher>,
    warnings: Mutex<Vec<TracedWarning>>,
    poisoned: AtomicBool,
}

/// Extracted path sets and advisories from a completed [`PluginReadTrace`].
pub struct RecordedReadTrace {
    pub files: Vec<(PathBuf, Option<u64>)>,
    pub dirs: Vec<PathBuf>,
    pub dir_exists: Vec<PathBuf>,
    pub file_exists: Vec<PathBuf>,
    pub missing: Vec<PathBuf>,
    pub warnings: Vec<TracedWarning>,
    pub poisoned: bool,
}

static ACTIVE_TRACE_COUNT: AtomicUsize = AtomicUsize::new(0);
static ACTIVE_TRACES: OnceLock<RwLock<Vec<Arc<PluginReadTrace>>>> = OnceLock::new();

/// Guard that records every project read, directory listing, and negative
/// probe while open. Used by the plugin + script stage cache on a miss run.
#[must_use = "the trace closes when the value drops"]
pub struct ReadTraceScope {
    trace: Arc<PluginReadTrace>,
    active: bool,
}

impl ReadTraceScope {
    /// Start recording filesystem accesses for `project_root`.
    pub fn open(project_root: &Path) -> Self {
        let trace = Arc::new(PluginReadTrace {
            scope_base: scope_base(project_root),
            files: DashMap::with_hasher(FxBuildHasher),
            dirs: DashSet::with_hasher(FxBuildHasher),
            dir_exists: DashSet::with_hasher(FxBuildHasher),
            file_exists: DashSet::with_hasher(FxBuildHasher),
            missing: DashSet::with_hasher(FxBuildHasher),
            warnings: Mutex::new(Vec::new()),
            poisoned: AtomicBool::new(false),
        });
        let registry = ACTIVE_TRACES.get_or_init(RwLock::default);
        if let Ok(mut traces) = registry.write() {
            traces.push(Arc::clone(&trace));
        }
        ACTIVE_TRACE_COUNT.fetch_add(1, Ordering::Release);
        Self {
            trace,
            active: true,
        }
    }

    /// Stop recording and return all captured paths and warnings.
    pub fn finish(mut self) -> RecordedReadTrace {
        self.unregister();
        let warnings = self
            .trace
            .warnings
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default();
        RecordedReadTrace {
            files: self
                .trace
                .files
                .iter()
                .map(|entry| (entry.key().clone(), *entry.value()))
                .collect(),
            dirs: self.trace.dirs.iter().map(|entry| entry.clone()).collect(),
            dir_exists: self
                .trace
                .dir_exists
                .iter()
                .map(|entry| entry.clone())
                .collect(),
            file_exists: self
                .trace
                .file_exists
                .iter()
                .map(|entry| entry.clone())
                .collect(),
            missing: self
                .trace
                .missing
                .iter()
                .map(|entry| entry.clone())
                .collect(),
            warnings,
            poisoned: self.trace.poisoned.load(Ordering::Acquire),
        }
    }

    fn unregister(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        ACTIVE_TRACE_COUNT.fetch_sub(1, Ordering::AcqRel);
        if let Some(registry) = ACTIVE_TRACES.get()
            && let Ok(mut traces) = registry.write()
        {
            traces.retain(|entry| !Arc::ptr_eq(entry, &self.trace));
        }
    }
}

impl Drop for ReadTraceScope {
    fn drop(&mut self) {
        self.unregister();
    }
}

fn with_active_traces(path: &Path, record: impl Fn(&PluginReadTrace)) {
    if ACTIVE_TRACE_COUNT.load(Ordering::Relaxed) == 0 {
        return;
    }
    let Some(registry) = ACTIVE_TRACES.get() else {
        return;
    };
    let Ok(traces) = registry.read() else {
        return;
    };
    for trace in traces.iter() {
        if path.starts_with(&trace.scope_base) {
            record(trace);
        }
    }
}

/// Record a file whose content was read during plugin or script analysis, along
/// with the `xxh3_64` hash of the bytes that were actually observed.
pub fn record_traced_file_bytes(path: &Path, bytes: &[u8]) {
    if ACTIVE_TRACE_COUNT.load(Ordering::Relaxed) == 0 {
        return;
    }
    let hash = xxh3_64(bytes);
    with_active_traces(path, |trace| {
        if let Some(mut existing) = trace.files.get_mut(path) {
            match *existing {
                Some(prev) if prev != hash => {
                    trace.poisoned.store(true, Ordering::Release);
                }
                None => *existing = Some(hash),
                Some(_) => {}
            }
        } else {
            trace.files.insert(path.to_path_buf(), Some(hash));
        }
    });
}

/// Record a file whose content was read during plugin or script analysis.
pub fn record_traced_file(path: &Path) {
    with_active_traces(path, |trace| {
        trace.files.entry(path.to_path_buf()).or_insert(None);
    });
}

/// Record a directory whose entry listing was inspected during plugin or script analysis.
pub fn record_traced_dir(dir: &Path) {
    with_active_traces(dir, |trace| {
        trace.dirs.insert(dir.to_path_buf());
    });
}

/// Record a directory whose existence was probed as present.
pub fn record_traced_dir_exists(dir: &Path) {
    with_active_traces(dir, |trace| {
        trace.dir_exists.insert(dir.to_path_buf());
    });
}

/// Record a file whose existence was probed as present.
pub fn record_traced_file_exists(path: &Path) {
    with_active_traces(path, |trace| {
        trace.file_exists.insert(path.to_path_buf());
    });
}

/// Record a path whose probe observed absence.
pub fn record_traced_missing(path: &Path) {
    with_active_traces(path, |trace| {
        trace.missing.insert(path.to_path_buf());
    });
}

/// Record a plugin-stage `tracing::warn!` advisory for replay on warm cache hits.
pub fn record_traced_warning(
    scope_hint: Option<&Path>,
    dedupe_key: Option<String>,
    message: String,
) {
    if ACTIVE_TRACE_COUNT.load(Ordering::Relaxed) == 0 {
        return;
    }
    let Some(registry) = ACTIVE_TRACES.get() else {
        return;
    };
    let Ok(traces) = registry.read() else {
        return;
    };
    let entry = TracedWarning {
        dedupe_key,
        message,
    };
    for trace in traces.iter() {
        let matches = scope_hint.map_or(traces.len() == 1, |hint| {
            hint.starts_with(&trace.scope_base)
        });
        if matches && let Ok(mut warnings) = trace.warnings.lock() {
            warnings.push(entry.clone());
        }
    }
}

/// The `package.json` of the project directory `dir`, or `None` when it is
/// missing or resolves outside the read scope of `root`.
pub fn package_json(root: &Path, dir: &Path) -> Option<PackageJson> {
    let manifest = dir.join("package.json");
    if !is_project_file(root, &manifest) {
        return None;
    }
    let pkg = fallow_config::load_dir_package_json(dir);
    if pkg.is_some() {
        record_traced_file(&manifest);
    }
    pkg
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_file_and_a_dangling_link_read_as_none() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dunce::canonicalize(dir.path()).expect("canonical temp dir");
        std::fs::write(root.join("present.ts"), "x").expect("write");
        assert_eq!(
            read_project_file(&root, &root.join("present.ts")).as_deref(),
            Some("x")
        );
        assert_eq!(read_project_file(&root, &root.join("missing.ts")), None);
        assert_eq!(
            read_project_bytes(&root, &root.join("missing/dir/a.ts")),
            None
        );
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("gone.ts"), root.join("dangling.ts"))
                .expect("symlink");
            assert_eq!(read_project_file(&root, &root.join("dangling.ts")), None);
        }
    }

    /// A guarded read resolves the scope base once per thread, not once per
    /// read. The plugin readers of a monorepo read below one base thousands of
    /// times.
    #[test]
    fn repeated_reads_resolve_the_scope_base_once() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dunce::canonicalize(dir.path()).expect("canonical temp dir");
        std::fs::write(root.join("a.json"), "{}").expect("write");
        std::fs::write(root.join("b.json"), "{}").expect("write");
        // Another test can start a new scope generation, which drops the
        // cache, so only an attempt without a new generation counts.
        for _ in 0..20 {
            let generation = fallow_config::scope_generation();
            assert!(read_project_file(&root, &root.join("a.json")).is_some());
            let before = fallow_io::read_guard::canonicalize_calls();
            assert!(read_project_file(&root, &root.join("b.json")).is_some());
            assert!(is_inside_scope(&root, &root.join("a.json")));
            let calls = fallow_io::read_guard::canonicalize_calls() - before;
            if fallow_config::scope_generation() == generation {
                assert_eq!(calls, 0);
                return;
            }
        }
        panic!("the scope generation changed during each attempt");
    }

    /// A listing answers a probe of a missing name, and a name that the
    /// listing holds goes to the file system.
    #[test]
    fn a_listing_answers_a_missing_name_and_not_a_present_one() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dunce::canonicalize(dir.path()).expect("canonical temp dir");
        std::fs::write(root.join("vite.config.ts"), "export default {}").expect("write");
        let _scope = ListingScope::open();
        assert!(is_listed_absent(&root.join("vitest.config.ts")));
        assert!(is_listed_absent(&root.join("missing/vitest.config.ts")));
        assert!(!is_listed_absent(&root.join("vite.config.ts")));
        assert!(is_probed_file(&root.join("vite.config.ts")));
        assert!(!is_probed_file(&root.join("vitest.config.ts")));
        assert_eq!(
            read_project_file(&root, &root.join("vite.config.ts")).as_deref(),
            Some("export default {}")
        );
        assert_eq!(
            read_project_file(&root, &root.join("vitest.config.ts")),
            None
        );
    }

    /// A file system that ignores case finds `Vite.config.ts` for the probe
    /// `vite.config.ts`, so a listed name that differs only in case sends
    /// the probe to the file system.
    #[test]
    fn a_name_that_differs_only_in_case_goes_to_the_file_system() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dunce::canonicalize(dir.path()).expect("canonical temp dir");
        std::fs::write(root.join("Vite.config.ts"), "").expect("write");
        let _scope = ListingScope::open();
        assert!(!is_listed_absent(&root.join("vite.config.ts")));
        assert_eq!(
            is_probed_file(&root.join("vite.config.ts")),
            root.join("vite.config.ts").is_file()
        );
    }

    /// A file system can find a name in another Unicode form, so a listing
    /// with a name that is not ASCII answers no probe.
    #[test]
    fn a_listing_with_a_name_that_is_not_ascii_answers_no_probe() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dunce::canonicalize(dir.path()).expect("canonical temp dir");
        std::fs::write(root.join("caf\u{e9}.json"), "").expect("write");
        let _scope = ListingScope::open();
        assert!(!is_listed_absent(&root.join("vite.config.ts")));
    }

    /// A relative path resolves against the working directory, so no
    /// listing answers it, also a bare file name with the parent `""`.
    #[test]
    fn a_relative_path_goes_to_the_file_system() {
        let _scope = ListingScope::open();
        assert!(!is_listed_absent(Path::new("Cargo.toml")));
        assert!(!is_listed_absent(Path::new("src/lib.rs")));
        assert_eq!(
            is_probed_file(Path::new("Cargo.toml")),
            Path::new("Cargo.toml").is_file()
        );
    }

    /// A file that appears between two stages is seen by the second stage.
    #[test]
    fn a_new_scope_does_not_use_the_listing_of_an_earlier_scope() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dunce::canonicalize(dir.path()).expect("canonical temp dir");
        let config = root.join("vitest.config.ts");
        {
            let _scope = ListingScope::open();
            assert!(!is_probed_file(&config));
        }
        std::fs::write(&config, "").expect("write");
        let _scope = ListingScope::open();
        assert!(is_probed_file(&config));
    }

    /// A panic in the resolution puts the previous project root back.
    #[test]
    fn a_panic_in_the_resolution_restores_the_previous_root() {
        let outer = Path::new("/outer");
        let inner = Path::new("/inner");
        with_project_root(outer, || {
            let result = std::panic::catch_unwind(|| {
                with_project_root(inner, || panic!("resolution failed"));
            });
            assert!(result.is_err());
            assert_eq!(config_project_root(Path::new("/config")), outer);
        });
        assert_eq!(
            config_project_root(Path::new("/config")),
            Path::new("/config")
        );
    }

    #[test]
    fn a_probed_file_spelled_with_parent_steps_out_of_the_root_is_refused() {
        let dir = tempfile::tempdir().expect("temp dir");
        let sandbox = dunce::canonicalize(dir.path()).expect("canonical temp dir");
        let root = sandbox.join("project");
        std::fs::create_dir_all(root.join("a")).expect("mkdir");
        std::fs::create_dir_all(sandbox.join("elsewhere")).expect("mkdir");
        std::fs::write(sandbox.join("elsewhere/x.ts"), "").expect("write");
        std::fs::write(root.join("a/inside.ts"), "").expect("write");

        assert!(is_probed_project_file(&root, &root.join("a/inside.ts")));
        let stepped_out = root.join("a/../../elsewhere/x.ts");
        assert!(stepped_out.is_file());
        assert!(!is_probed_project_file(&root, &stepped_out));
    }

    #[test]
    #[cfg(unix)]
    fn refuses_files_and_directories_that_link_out_of_the_root() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("project");
        let outside = dir.path().join("elsewhere");
        std::fs::create_dir_all(root.join("own")).expect("mkdir");
        std::fs::create_dir_all(&outside).expect("mkdir");
        std::fs::write(outside.join("package.json"), r#"{"name":"other"}"#).expect("write");
        std::os::unix::fs::symlink(&outside, root.join("linked")).expect("link");
        std::os::unix::fs::symlink(outside.join("package.json"), root.join("own/package.json"))
            .expect("link");

        assert!(read_project_file(&root, &root.join("linked/package.json")).is_none());
        assert!(read_project_dir(&root, &root.join("linked")).is_none());
        assert!(package_json(&root, &root.join("own")).is_none());
        assert!(read_project_dir(&root, &root.join("own")).is_some());
    }

    /// A package root inside a Git work tree may link a shared config of the
    /// work tree, but not a file outside it.
    #[test]
    #[cfg(unix)]
    fn a_link_to_a_shared_config_of_the_work_tree_is_read() {
        let dir = tempfile::tempdir().expect("temp dir");
        let top = dir.path().join("repo");
        let root = top.join("packages/app");
        std::fs::create_dir_all(&root).expect("mkdir");
        std::fs::create_dir(top.join(".git")).expect("mkdir");
        std::fs::write(top.join("jest.base.js"), "module.exports = {};").expect("write");
        std::fs::write(dir.path().join("other.js"), "module.exports = {};").expect("write");
        std::os::unix::fs::symlink("../../jest.base.js", root.join("jest.config.js"))
            .expect("link");
        std::os::unix::fs::symlink(dir.path().join("other.js"), root.join("other.config.js"))
            .expect("link");

        assert!(read_project_file(&root, &root.join("jest.config.js")).is_some());
        assert!(read_project_file(&root, &root.join("other.config.js")).is_none());
    }

    /// A `.git` entry that appears after a run widens the read scope of the
    /// next run.
    #[test]
    #[cfg(unix)]
    fn a_new_run_sees_a_work_tree_that_appeared_later() {
        let dir = tempfile::tempdir().expect("temp dir");
        let top = dir.path().join("repo");
        let root = top.join("packages/app");
        std::fs::create_dir_all(&root).expect("mkdir");
        std::fs::write(top.join("jest.base.js"), "module.exports = {};").expect("write");
        std::os::unix::fs::symlink("../../jest.base.js", root.join("jest.config.js"))
            .expect("link");
        assert!(read_project_file(&root, &root.join("jest.config.js")).is_none());

        std::fs::create_dir(top.join(".git")).expect("mkdir");
        fallow_config::clear_project_scope_bases();
        assert!(read_project_file(&root, &root.join("jest.config.js")).is_some());
    }

    /// A sibling module of a config is read only when it is a regular file
    /// inside the read scope of the config directory.
    #[test]
    #[cfg(unix)]
    fn a_sibling_module_of_a_config_is_a_bounded_project_read() {
        use crate::plugins::config_parser::resolve_sibling_module;
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("project");
        std::fs::create_dir_all(root.join("config")).expect("mkdir");
        std::fs::create_dir_all(dir.path().join("outside")).expect("mkdir");
        std::fs::write(dir.path().join("outside/x.js"), "export default 1;").expect("write");
        std::fs::write(root.join("config/shared.js"), "export default 2;").expect("write");
        std::os::unix::fs::symlink("/dev/zero", root.join("config/zero.js")).expect("link");
        let config = root.join("config/vite.config.js");

        assert!(resolve_sibling_module(&config, "./shared.js").is_some());
        assert!(resolve_sibling_module(&config, "../../outside/x.js").is_none());
        assert!(resolve_sibling_module(&config, "/dev/zero").is_none());
        assert!(resolve_sibling_module(&config, "./zero.js").is_none());
    }

    /// A byte read refuses a link out of the read scope and a device, and
    /// reads a regular file inside it.
    #[test]
    #[cfg(unix)]
    fn byte_reads_refuse_links_out_of_the_scope_and_devices() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("project");
        std::fs::create_dir_all(&root).expect("mkdir");
        std::fs::write(dir.path().join("other.txt"), "other").expect("write");
        std::fs::write(root.join("own.txt"), "own").expect("write");
        std::os::unix::fs::symlink(dir.path().join("other.txt"), root.join("linked.txt"))
            .expect("link");
        std::os::unix::fs::symlink("/dev/zero", root.join("zero.txt")).expect("link");

        assert_eq!(
            read_project_bytes(&root, &root.join("own.txt")),
            Some(b"own".to_vec())
        );
        assert!(read_project_bytes(&root, &root.join("linked.txt")).is_none());
        assert!(read_project_bytes(&root, &root.join("zero.txt")).is_none());
    }

    /// A package of a workspace without Git reads a shared alias file of the
    /// workspace root, and a committed directory link next to the config is
    /// not read.
    #[test]
    #[cfg(unix)]
    fn config_siblings_read_in_the_scope_of_the_project_root() {
        use crate::plugins::config_parser::extract_config_aliases;
        let dir = tempfile::tempdir().expect("temp dir");
        let top = dunce::canonicalize(dir.path())
            .expect("canonical")
            .join("ws");
        let app = top.join("packages/app");
        let outside = dir.path().join("elsewhere");
        std::fs::create_dir_all(&app).expect("mkdir");
        std::fs::create_dir_all(&outside).expect("mkdir");
        std::fs::write(
            top.join("pnpm-workspace.yaml"),
            "packages:\n  - 'packages/*'\n",
        )
        .expect("write");
        let shared = r#"export const aliases = [{ find: "@", replacement: "./src" }];"#;
        std::fs::write(top.join("vite.shared.ts"), shared).expect("write");
        std::fs::write(outside.join("aliases.ts"), shared).expect("write");
        std::os::unix::fs::symlink(&outside, app.join("linked")).expect("link");
        fallow_config::clear_project_scope_bases();
        let aliases_from = |config: &Path, specifier: &str| {
            let source = format!(
                "import {{ aliases }} from \"{specifier}\";\nexport default defineConfig({{ resolve: {{ alias: aliases }} }});"
            );
            with_project_root(&app, || {
                extract_config_aliases(&source, config, &["resolve", "alias"])
            })
        };
        let config = app.join("vite.config.ts");

        assert_eq!(
            aliases_from(&config, "../../vite.shared"),
            vec![("@".to_string(), "./src".to_string())]
        );
        assert!(aliases_from(&config, "./linked/aliases").is_empty());
        // A config inside the linked directory does not make the link
        // target the root of its sibling reads.
        assert!(aliases_from(&app.join("linked/vite.config.ts"), "./aliases").is_empty());
    }

    #[test]
    fn project_reader_matches_free_project_reads_and_shares_listings_across_threads() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dunce::canonicalize(dir.path()).expect("canonical temp dir");
        std::fs::write(root.join("vite.config.ts"), "export default {}").expect("write");
        let reader = ProjectReader::new(&root);
        let _scope = ListingScope::open();

        assert_eq!(
            reader.read_file(&root.join("vite.config.ts")).as_deref(),
            Some("export default {}")
        );
        assert_eq!(reader.read_file(&root.join("missing.config.ts")), None);
        assert!(reader.is_file(&root.join("vite.config.ts")));
        assert!(!reader.is_file(&root.join("missing.config.ts")));

        let absent_on_worker = std::thread::spawn(move || {
            is_listed_absent(&root.join("VITEST.CONFIG.TS"))
                && !is_listed_absent(&root.join("VITE.CONFIG.TS"))
        })
        .join()
        .expect("worker thread");
        assert!(absent_on_worker);
    }
}
