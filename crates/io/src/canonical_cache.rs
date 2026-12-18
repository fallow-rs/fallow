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
//! Call `begin_canonical_dir_pass` at the start of an analysis pass and drop
//! the returned `CanonicalDirPass` guard when the pass ends. When the last
//! active guard drops, the shared cache clears so watch and LSP modes never
//! observe stale symlink targets across runs.

use std::ffi::OsStr;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicUsize, Ordering};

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

/// Activate the shared run-scoped canonical directory cache until the returned
/// guard drops.
pub fn begin_canonical_dir_pass() -> CanonicalDirPass {
    ACTIVE_PASSES.fetch_add(1, Ordering::SeqCst);
    CanonicalDirPass(())
}

impl Drop for CanonicalDirPass {
    fn drop(&mut self) {
        if ACTIVE_PASSES.fetch_sub(1, Ordering::SeqCst) == 1 {
            PASS_CACHE.clear();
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
    dirs: DashMap<PathBuf, Option<PathBuf>, FxBuildHasher>,
}

impl CanonicalDirCache {
    /// Create an empty directory cache.
    #[must_use]
    pub fn new() -> Self {
        Self {
            dirs: DashMap::with_hasher(FxBuildHasher),
        }
    }

    /// Remove all cached directory entries.
    pub fn clear(&self) {
        self.dirs.clear();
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
        if let Some(entry) = self.dirs.get(path) {
            return entry
                .value()
                .clone()
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound));
        }
        let meta = std::fs::symlink_metadata(path)?;
        self.canonicalize_with_meta(path, &meta)
    }

    /// Canonicalize `path` when the caller has already fetched its
    /// `symlink_metadata`.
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
            return self.canonicalize_plain_dir(path);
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
        if let Some(entry) = self.dirs.get(dir) {
            return entry
                .value()
                .clone()
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound));
        }
        #[cfg(target_os = "linux")]
        if let Some((parent, name)) = split_normal(dir) {
            match std::fs::symlink_metadata(dir) {
                Ok(meta) if !meta.file_type().is_symlink() && meta.is_dir() => {
                    let canonical = self.canonicalize_dir(parent)?.join(name);
                    self.dirs.insert(dir.to_path_buf(), Some(canonical.clone()));
                    return Ok(canonical);
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                    ) =>
                {
                    self.dirs.insert(dir.to_path_buf(), None);
                    return Err(error);
                }
                _ => {}
            }
        }
        let result = dunce::canonicalize(dir);
        match &result {
            Ok(canonical) => {
                self.dirs.insert(dir.to_path_buf(), Some(canonical.clone()));
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                self.dirs.insert(dir.to_path_buf(), None);
            }
            Err(_) => {}
        }
        result
    }

    /// Canonicalize a directory that `symlink_metadata` already confirmed is a
    /// non-symlink directory, avoiding a duplicate `lstat`.
    fn canonicalize_plain_dir(&self, dir: &Path) -> io::Result<PathBuf> {
        if let Some(entry) = self.dirs.get(dir) {
            return entry
                .value()
                .clone()
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound));
        }
        #[cfg(target_os = "linux")]
        if let Some((parent, name)) = split_normal(dir) {
            let canonical = self.canonicalize_dir(parent)?.join(name);
            self.dirs.insert(dir.to_path_buf(), Some(canonical.clone()));
            return Ok(canonical);
        }
        let result = dunce::canonicalize(dir);
        if let Ok(canonical) = &result {
            self.dirs.insert(dir.to_path_buf(), Some(canonical.clone()));
        }
        result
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_normal_accepts_clean_unix_paths_and_rejects_dots_or_extra_slashes() {
        if !cfg!(unix) {
            return;
        }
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

    #[cfg(unix)]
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
        assert!(!cache.is_empty());
        cache.clear();
        assert!(cache.is_empty());
    }

    #[cfg(unix)]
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
            let _inner = begin_canonical_dir_pass();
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

    #[cfg(unix)]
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
