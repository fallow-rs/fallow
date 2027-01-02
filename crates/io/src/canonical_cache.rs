//! Run-scoped directory cache for path canonicalization.
//!
//! `dunce::canonicalize` walks every component of a path from the filesystem
//! root, issuing one `readlink` (Linux) or `getattrlist` (macOS) per component
//! on every call. In a monorepo, thousands of files share the same parent
//! directories.
//!
//! `CanonicalDirCache` caches canonical directory paths across a single
//! analysis pass. On Linux, a non-symlink file in normal form resolves as
//! `canonical_dir(parent).join(file_name)` after a single `lstat` confirms the
//! file exists and is not a symlink. On macOS and Windows (where filesystems
//! may be case-insensitive or use reparse points), file canonicalization
//! delegates to `dunce::canonicalize` so filename case normalization matches.
//! Symlinks, missing paths, and paths with `.` or `..` components always fall
//! back to full `dunce::canonicalize`.
//!
//! Call `begin_canonical_dir_pass` at the start of an analysis, and
//! `join_canonical_dir_pass` in a stage of it. Drop the returned
//! `CanonicalDirPass` guard when the analysis or the stage ends. Two analyses
//! can overlap, for example two calls of the MCP server. Each begin starts a
//! new epoch, and an entry answers only in its own epoch. So an analysis does
//! not see the symlink targets that an earlier analysis stored. When the last
//! guard drops, the shared cache clears.

use std::ffi::OsStr;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use dashmap::DashMap;
use rustc_hash::FxBuildHasher;

/// Number of live [`CanonicalDirPass`] guards. Calls outside a pass check only
/// this atomic counter and bypass the shared map.
static ACTIVE_PASSES: AtomicUsize = AtomicUsize::new(0);

static PASS_CACHE: LazyLock<CanonicalDirCache> = LazyLock::new(CanonicalDirCache::new);

/// Keeps the shared [`CanonicalDirCache`] active until dropped.
///
/// When the last live guard drops, all cached directory entries are cleared.
#[must_use = "cached canonical directories are retained only while the guard is alive"]
pub struct CanonicalDirPass(());

/// Start the canonical directory cache of one analysis, until the returned
/// guard drops. The entries of an analysis that still runs are not used.
pub fn begin_canonical_dir_pass() -> CanonicalDirPass {
    PASS_CACHE.start_epoch();
    join_canonical_dir_pass()
}

/// Use the canonical directory cache of the active analysis in one of its
/// stages, until the returned guard drops. Without an active analysis, the
/// cache starts empty: a lookup that overlaps the drop of the last guard can
/// store an entry after the clear, so the first guard starts a new epoch.
pub fn join_canonical_dir_pass() -> CanonicalDirPass {
    if ACTIVE_PASSES.fetch_add(1, Ordering::SeqCst) == 0 {
        PASS_CACHE.start_epoch();
    }
    CanonicalDirPass(())
}

impl Drop for CanonicalDirPass {
    fn drop(&mut self) {
        if ACTIVE_PASSES.fetch_sub(1, Ordering::SeqCst) == 1 {
            PASS_CACHE.start_epoch();
        }
    }
}

/// Return whether a [`CanonicalDirPass`] is currently active.
#[must_use]
pub fn is_pass_active() -> bool {
    ACTIVE_PASSES.load(Ordering::Acquire) > 0
}

/// Canonicalize `path`, using the active run-scoped directory cache when a
/// [`CanonicalDirPass`] is open.
///
/// # Errors
///
/// Returns the filesystem error when `path` does not exist or cannot be
/// canonicalized.
pub fn canonicalize(path: &Path) -> io::Result<PathBuf> {
    if is_pass_active() {
        PASS_CACHE.canonicalize(path)
    } else {
        dunce::canonicalize(path)
    }
}

/// Canonicalize `path` using already-fetched `symlink_metadata`, reusing the
/// active run-scoped directory cache when a [`CanonicalDirPass`] is open.
///
/// # Errors
///
/// Returns the filesystem error when `path` or its parent cannot be
/// canonicalized.
pub fn canonicalize_with_meta(path: &Path, meta: &std::fs::Metadata) -> io::Result<PathBuf> {
    if is_pass_active() {
        PASS_CACHE.canonicalize_with_meta(path, meta)
    } else {
        dunce::canonicalize(path)
    }
}

/// Canonicalize directory `dir`, reusing the active run-scoped directory cache
/// when a [`CanonicalDirPass`] is open.
///
/// # Errors
///
/// Returns the filesystem error when `dir` does not exist or cannot be
/// canonicalized.
pub fn canonicalize_dir(dir: &Path) -> io::Result<PathBuf> {
    if is_pass_active() {
        PASS_CACHE.canonicalize_dir(dir)
    } else {
        dunce::canonicalize(dir)
    }
}

/// Thread-safe, run-scoped cache mapping directory paths to their canonical
/// paths (`None` for directories known not to exist).
#[derive(Default)]
pub struct CanonicalDirCache {
    dirs: DashMap<PathBuf, CachedDir, FxBuildHasher>,
    epoch: AtomicU64,
}

/// The canonical path of one directory, or `None` when it does not exist.
struct CachedDir {
    /// The epoch in which the lookup started.
    epoch: u64,
    canonical: Option<PathBuf>,
}

impl CanonicalDirCache {
    /// Create an empty directory cache.
    #[must_use]
    pub fn new() -> Self {
        Self {
            dirs: DashMap::with_hasher(FxBuildHasher),
            epoch: AtomicU64::new(0),
        }
    }

    /// Drop all cached directory entries.
    pub fn clear(&self) {
        self.start_epoch();
    }

    /// Drop the entries, and refuse the entry of each lookup that already
    /// started.
    fn start_epoch(&self) {
        self.epoch.fetch_add(1, Ordering::SeqCst);
        self.dirs.clear();
    }

    /// The result for `dir` that a lookup of `epoch` stored.
    fn cached(&self, epoch: u64, dir: &Path) -> Option<io::Result<PathBuf>> {
        let entry = self.dirs.get(dir)?;
        (entry.epoch == epoch).then(|| {
            entry
                .canonical
                .clone()
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
        })
    }

    fn store(&self, epoch: u64, dir: &Path, canonical: Option<PathBuf>) {
        self.dirs
            .insert(dir.to_path_buf(), CachedDir { epoch, canonical });
    }

    /// Return the number of cached directory entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.dirs.len()
    }

    /// Return whether the cache holds no entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.dirs.is_empty()
    }

    /// Canonicalize `path`, resolving non-symlink files via the cached parent
    /// directory.
    ///
    /// # Errors
    ///
    /// Returns the filesystem error when `path` does not exist or cannot be
    /// canonicalized.
    pub fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        if !cfg!(target_os = "linux") {
            return dunce::canonicalize(path);
        }
        let epoch = self.epoch.load(Ordering::SeqCst);
        if let Some(cached) = self.cached(epoch, path) {
            return cached;
        }
        let meta = std::fs::symlink_metadata(path)?;
        #[cfg(all(test, target_os = "linux"))]
        tests::run_after_lstat();
        if meta.is_dir() {
            return self.canonicalize_plain_dir(epoch, path);
        }
        self.canonicalize_with_meta(path, &meta)
    }

    /// Canonicalize `path` when the caller has already fetched its
    /// `symlink_metadata`.
    ///
    /// The metadata can be older than the current epoch, so it never decides a
    /// cache entry. A directory is read again before the cache stores it.
    ///
    /// # Errors
    ///
    /// Returns the filesystem error when `path` or its parent cannot be
    /// canonicalized.
    pub fn canonicalize_with_meta(
        &self,
        path: &Path,
        meta: &std::fs::Metadata,
    ) -> io::Result<PathBuf> {
        if !cfg!(target_os = "linux") || meta.file_type().is_symlink() {
            return dunce::canonicalize(path);
        }
        if meta.is_dir() {
            return self.canonicalize_dir(path);
        }
        let Some((parent, name)) = split_normal(path) else {
            return dunce::canonicalize(path);
        };
        let canonical_parent = self.canonicalize_dir(parent)?;
        Ok(canonical_parent.join(name))
    }

    /// Canonicalize directory `dir`, caching both positive and missing
    /// (`NotFound` / `NotADirectory`) outcomes.
    ///
    /// # Errors
    ///
    /// Returns the filesystem error when `dir` does not exist or cannot be
    /// canonicalized.
    fn canonicalize_dir(&self, dir: &Path) -> io::Result<PathBuf> {
        let epoch = self.epoch.load(Ordering::SeqCst);
        if let Some(cached) = self.cached(epoch, dir) {
            return cached;
        }
        #[cfg(target_os = "linux")]
        if let Some((parent, name)) = split_normal(dir) {
            match std::fs::symlink_metadata(dir) {
                Ok(meta) if !meta.file_type().is_symlink() && meta.is_dir() => {
                    return self.store_child_dir(epoch, dir, parent, name);
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                    ) =>
                {
                    self.store(epoch, dir, None);
                    return Err(error);
                }
                _ => {}
            }
        }
        let result = dunce::canonicalize(dir);
        match &result {
            Ok(canonical) => {
                self.store(epoch, dir, Some(canonical.clone()));
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                self.store(epoch, dir, None);
            }
            Err(_) => {}
        }
        result
    }

    /// Canonicalize a directory that a `symlink_metadata` call of `epoch`
    /// confirmed as a non-symlink directory, without a second `lstat`.
    fn canonicalize_plain_dir(&self, epoch: u64, dir: &Path) -> io::Result<PathBuf> {
        if let Some((parent, name)) = split_normal(dir) {
            return self.store_child_dir(epoch, dir, parent, name);
        }
        let canonical = dunce::canonicalize(dir)?;
        self.store(epoch, dir, Some(canonical.clone()));
        Ok(canonical)
    }

    /// Resolve and store the non-symlink directory `name` in `parent`.
    fn store_child_dir(
        &self,
        epoch: u64,
        dir: &Path,
        parent: &Path,
        name: &OsStr,
    ) -> io::Result<PathBuf> {
        let canonical = self.canonicalize_dir(parent)?.join(name);
        self.store(epoch, dir, Some(canonical.clone()));
        Ok(canonical)
    }
}

/// Split an absolute Unix path in normal form into its parent directory and
/// final component.
///
/// Rejects relative paths, `.` and `..` components, repeated separators, and
/// trailing slashes so joining `canonical_dir(parent)` with `name` matches
/// `dunce::canonicalize(path)`.
fn split_normal(path: &Path) -> Option<(&Path, &OsStr)> {
    if !cfg!(unix) || !path.is_absolute() {
        return None;
    }
    let mut components = path.components();
    let Some(Component::Normal(name)) = components.next_back() else {
        return None;
    };
    let dir = components.as_path();
    if components.any(|c| matches!(c, Component::CurDir | Component::ParentDir)) {
        return None;
    }
    let path_bytes = path.as_os_str().as_encoded_bytes();
    let dir_bytes = dir.as_os_str().as_encoded_bytes();
    let name_bytes = name.as_encoded_bytes();
    let rest = path_bytes.strip_prefix(dir_bytes)?;
    let exact = if dir_bytes == b"/" {
        rest == name_bytes
    } else {
        rest.strip_prefix(b"/") == Some(name_bytes)
    };
    exact.then_some((dir, name))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    thread_local! {
        /// Runs one time, between the `lstat` of a lookup and its store.
        static AFTER_LSTAT: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
            const { std::cell::RefCell::new(None) };
    }

    #[cfg(target_os = "linux")]
    pub(super) fn run_after_lstat() {
        if let Some(action) = AFTER_LSTAT.take() {
            action();
        }
    }

    #[test]
    fn split_normal_accepts_clean_unix_paths_and_rejects_dots_or_extra_slashes() {
        assert_eq!(
            split_normal(Path::new("/a/b/c.ts")),
            Some((Path::new("/a/b"), OsStr::new("c.ts")))
        );
        assert_eq!(
            split_normal(Path::new("/file.ts")),
            Some((Path::new("/"), OsStr::new("file.ts")))
        );
        assert_eq!(split_normal(Path::new("/")), None);
        assert_eq!(split_normal(Path::new("relative/file.ts")), None);
        assert_eq!(split_normal(Path::new("/a/../b.ts")), None);
        assert_eq!(split_normal(Path::new("/a/./b.ts")), None);
        assert_eq!(split_normal(Path::new("/a//b.ts")), None);
        assert_eq!(split_normal(Path::new("/a/b.ts/")), None);
    }

    #[cfg_attr(miri, ignore = "uses the real filesystem")]
    #[test]
    fn cache_matches_dunce_canonicalize_across_plain_symlinks_and_parent_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let real_sub = dir.path().join("real/sub");
        std::fs::create_dir_all(&real_sub).unwrap();
        let file = real_sub.join("mod.ts");
        std::fs::write(&file, "export const x = 1;").unwrap();

        let link_file = real_sub.join("link.ts");
        std::os::unix::fs::symlink(&file, &link_file).unwrap();

        let link_dir = dir.path().join("linked_dir");
        std::os::unix::fs::symlink(&real_sub, &link_dir).unwrap();

        let dangling = dir.path().join("dangling.ts");
        std::os::unix::fs::symlink(dir.path().join("nope.ts"), &dangling).unwrap();

        let cache = CanonicalDirCache::new();
        let probes = [
            file,
            link_file,
            link_dir.join("mod.ts"),
            link_dir.join("link.ts"),
            link_dir.clone(),
            real_sub,
            dir.path().join("real/sub/../sub/mod.ts"),
            link_dir.join("../sub/mod.ts"),
            dangling,
            dir.path().join("missing/file.ts"),
        ];

        for probe in &probes {
            assert_eq!(
                cache.canonicalize(probe).ok(),
                dunce::canonicalize(probe).ok(),
                "mismatch for {}",
                probe.display()
            );
        }
        // Other systems resolve each path in full and keep no entry.
        assert_eq!(cache.is_empty(), !cfg!(target_os = "linux"));
        cache.clear();
        assert!(cache.is_empty());
    }

    #[cfg_attr(miri, ignore = "uses the real filesystem")]
    #[test]
    fn pass_guard_clears_cache_after_last_guard_drops() {
        let dir = tempfile::tempdir().unwrap();
        let target_a = dir.path().join("a");
        let target_b = dir.path().join("b");
        std::fs::create_dir_all(&target_a).unwrap();
        std::fs::create_dir_all(&target_b).unwrap();
        let file_a = target_a.join("index.ts");
        let file_b = target_b.join("index.ts");
        std::fs::write(&file_a, "").unwrap();
        std::fs::write(&file_b, "").unwrap();

        let link = dir.path().join("current");
        std::os::unix::fs::symlink(&target_a, &link).unwrap();

        {
            let _outer = begin_canonical_dir_pass();
            let _inner = join_canonical_dir_pass();
            assert_eq!(
                canonicalize(&link.join("index.ts")).unwrap(),
                dunce::canonicalize(&file_a).unwrap()
            );
        }

        // Retarget symlink between runs: the cleared pass cache must observe the new target.
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&target_b, &link).unwrap();

        {
            let _next = begin_canonical_dir_pass();
            assert_eq!(
                canonicalize(&link.join("index.ts")).unwrap(),
                dunce::canonicalize(&file_b).unwrap()
            );
        }
    }

    #[cfg_attr(miri, ignore = "uses the real filesystem")]
    #[test]
    fn an_overlapping_pass_sees_a_retargeted_directory_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("current");
        let target = |name: &str| dunce::canonicalize(dir.path().join(name)).unwrap();
        for name in ["a", "b"] {
            std::fs::create_dir(dir.path().join(name)).unwrap();
            std::fs::write(dir.path().join(name).join("index.ts"), "").unwrap();
        }

        std::os::unix::fs::symlink("a", &link).unwrap();
        let _first = begin_canonical_dir_pass();
        assert_eq!(canonicalize_dir(&link).unwrap(), target("a"));

        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink("b", &link).unwrap();
        let _second = begin_canonical_dir_pass();
        assert_eq!(canonicalize_dir(&link).unwrap(), target("b"));
        assert_eq!(
            canonicalize(&link.join("index.ts")).unwrap(),
            target("b/index.ts")
        );
    }

    /// Replace the directory `pkg` in `root` with a link to `new`.
    fn replace_pkg_with_link(root: &Path) {
        std::fs::rename(root.join("pkg"), root.join("old")).unwrap();
        std::os::unix::fs::symlink("new", root.join("pkg")).unwrap();
    }

    #[cfg_attr(miri, ignore = "uses the real filesystem")]
    #[test]
    fn metadata_of_an_earlier_epoch_decides_no_entry() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        let pkg = root.join("pkg");
        std::fs::create_dir(&pkg).unwrap();
        std::fs::create_dir(root.join("new")).unwrap();
        std::fs::write(root.join("new/index.ts"), "").unwrap();
        let cache = CanonicalDirCache::new();

        let meta = std::fs::symlink_metadata(&pkg).unwrap();
        replace_pkg_with_link(&root);
        cache.start_epoch();
        cache.canonicalize_with_meta(&pkg, &meta).unwrap();

        assert_eq!(
            cache.canonicalize(&pkg.join("index.ts")).unwrap(),
            root.join("new/index.ts")
        );
    }

    #[cfg(target_os = "linux")]
    #[cfg_attr(miri, ignore = "uses the real filesystem")]
    #[test]
    fn a_lookup_that_spans_two_epochs_stores_no_entry_for_the_second() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        let pkg = root.join("pkg");
        std::fs::create_dir(&pkg).unwrap();
        std::fs::create_dir(root.join("new")).unwrap();
        let cache = std::rc::Rc::new(CanonicalDirCache::new());

        let (shared, project) = (std::rc::Rc::clone(&cache), root.clone());
        AFTER_LSTAT.set(Some(Box::new(move || {
            replace_pkg_with_link(&project);
            shared.start_epoch();
        })));
        cache.canonicalize(&pkg).unwrap();

        assert_eq!(cache.canonicalize(&pkg).unwrap(), root.join("new"));
        assert_eq!(cache.canonicalize_dir(&pkg).unwrap(), root.join("new"));
    }

    #[cfg_attr(miri, ignore = "uses the real filesystem")]
    #[test]
    fn case_mismatched_file_matches_dunce_canonicalize() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        let lower = src.join("utils.ts");
        std::fs::write(&lower, "export const x = 1;").unwrap();
        let upper = src.join("Utils.ts");

        let cache = CanonicalDirCache::new();
        assert_eq!(
            cache.canonicalize(&lower).ok(),
            dunce::canonicalize(&lower).ok()
        );
        assert_eq!(
            cache.canonicalize(&upper).ok(),
            dunce::canonicalize(&upper).ok()
        );
        if let Ok(meta) = std::fs::symlink_metadata(&upper) {
            assert_eq!(
                cache.canonicalize_with_meta(&upper, &meta).ok(),
                dunce::canonicalize(&upper).ok()
            );
        }
        if cfg!(target_os = "linux") {
            assert!(!cache.is_empty());
        }
    }
}
