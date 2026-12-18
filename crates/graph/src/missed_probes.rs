//! The paths that import resolution checked and did not find.
//!
//! The persisted graph cache reuses import resolutions. A resolution can
//! depend on a path that did not exist: for `./util`, the resolver tries the
//! extensionless file `util` before `util.ts`. Discovery does not list an
//! extensionless file, a `.json` file or build output in an ignored
//! directory, so a new file at such a path does not change the discovered
//! file set. The graph cache stores the missed paths, and a warm run refuses
//! the cache when one of them exists (#4233).
//!
//! Each resolution run owns a recorder. A worker binds it only for the
//! duration of a synchronous task. Other runs can use the same root and
//! the same Rayon pool without sharing observations.
//!
//! The existence checks follow symlinks, as the resolver does, so a dangling
//! symlink counts as a missing path. Paths outside the project root are not
//! recorded, which includes a workspace package outside the root.
//!
//! The recorder also collects each package manifest below `node_modules` that
//! the resolver read, for [`crate::installed_versions`].

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use dashmap::DashSet;
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};

use crate::installed_versions::PARALLEL_MIN;

/// Minimum missed-probe names in one directory before listing the directory
/// once with `read_dir` beats issuing one `stat` syscall per name.
const READ_DIR_MIN_NAMES: usize = 3;

/// Cached directory entry names used to short-circuit negative existence
/// probes without issuing per-name `stat` syscalls.
///
/// Names are stored ASCII-lowercased so case-insensitive filesystems never
/// get a false negative. Any non-ASCII directory entry or listing error
/// falls back to [`Self::Unknown`], which always probes the filesystem.
#[derive(Debug, Clone)]
pub enum DirEntries {
    /// Directory does not exist or is not a directory.
    Missing,
    /// Complete directory listing where every entry name is ASCII, stored in
    /// lowercase.
    AsciiLower(FxHashSet<Box<str>>),
    /// Directory could not be listed cleanly or holds a non-ASCII name.
    Unknown,
}

impl DirEntries {
    /// Read a complete directory listing from disk.
    #[must_use]
    pub fn read(dir: &Path) -> Self {
        let entries = match std::fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                return Self::Missing;
            }
            Err(_) => return Self::Unknown,
        };
        let mut names = FxHashSet::default();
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
        Self::AsciiLower(names)
    }

    /// True when the listing proves that no entry in this directory can match
    /// `name`, even on a case-insensitive filesystem.
    #[must_use]
    pub fn lacks(&self, name: &str) -> bool {
        if !is_listable_probe_name(name) {
            return false;
        }
        match self {
            Self::Missing => true,
            Self::AsciiLower(names) => {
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

thread_local! {
    static CURRENT: RefCell<Option<Arc<Active>>> = const { RefCell::new(None) };
}

struct ScopeGuard(Option<Arc<Active>>);

impl Drop for ScopeGuard {
    fn drop(&mut self) {
        CURRENT.set(self.0.take());
    }
}

struct Active {
    /// The project root, and its canonical spelling when that differs.
    scopes: Vec<PathBuf>,
    /// Root-relative missed paths.
    paths: DashSet<PathBuf, FxBuildHasher>,
    /// Read package manifests below `node_modules`, spelled as
    /// [`crate::installed_versions::manifest_key`] gives them.
    package_manifests: DashSet<String, FxBuildHasher>,
}

/// Collects the missed paths below one project root until [`Self::finish`].
#[derive(Default)]
pub(crate) struct MissRecorder(Option<Arc<Active>>);

impl MissRecorder {
    /// Start to record the missed paths below `root`.
    pub(crate) fn start(root: &Path) -> Self {
        let mut scopes = vec![root.to_path_buf()];
        if let Ok(canonical) = dunce::canonicalize(root)
            && canonical != root
        {
            scopes.push(canonical);
        }
        Self(Some(Arc::new(Active {
            scopes,
            paths: DashSet::with_hasher(FxBuildHasher),
            package_manifests: DashSet::with_hasher(FxBuildHasher),
        })))
    }

    /// Bind one task, including a task with recording disabled. Rayon can
    /// execute unrelated work on this thread while a parallel iterator waits.
    pub(crate) fn in_scope<T>(&self, task: impl FnOnce() -> T) -> T {
        let _guard = ScopeGuard(CURRENT.replace(self.0.clone()));
        task()
    }

    pub(crate) fn finish(self) -> RecordedProbes {
        let Some(active) = self.0 else {
            return RecordedProbes::default();
        };
        let mut key = ProbeKey::default();
        let paths = active
            .paths
            .iter()
            .filter_map(|path| key.record(&active.scopes[0], &path))
            .collect();
        let missed = MissedProbes {
            key,
            ..MissedProbes::from_paths(paths)
        };
        let mut package_manifests: Vec<String> = active
            .package_manifests
            .iter()
            .map(|key| key.clone())
            .collect();
        package_manifests.sort_unstable();
        RecordedProbes {
            missed,
            package_manifests,
        }
    }
}

/// What one [`MissRecorder`] collected.
#[derive(Debug, Default)]
pub(crate) struct RecordedProbes {
    pub(crate) missed: MissedProbes,
    /// Sorted, spelled as [`crate::installed_versions::manifest_key`] gives
    /// them.
    pub(crate) package_manifests: Vec<String>,
}

/// Root-relative missed paths, grouped by their parent directory.
///
/// A resolver tries many extensions for one specifier in one directory, so
/// the grouping keeps the stored form small. It also lets the check skip
/// each name below a directory that does not exist.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MissedProbes {
    /// Sorted by directory, each with sorted file names.
    dirs: Vec<MissedDir>,
    pub(crate) key: ProbeKey,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct MissedDir {
    /// Root-relative with forward slashes, empty for the root itself.
    dir: String,
    names: Vec<String>,
}

impl MissedProbes {
    pub(crate) fn from_paths(paths: Vec<String>) -> Self {
        let mut by_dir: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for path in paths {
            let (dir, name) = path.rsplit_once('/').unwrap_or(("", path.as_str()));
            by_dir
                .entry(dir.to_string())
                .or_default()
                .push(name.to_string());
        }
        let dirs = by_dir
            .into_iter()
            .map(|(dir, mut names)| {
                names.sort_unstable();
                names.dedup();
                MissedDir { dir, names }
            })
            .collect();
        Self {
            dirs,
            ..Self::default()
        }
    }

    /// The number of missed paths.
    #[must_use]
    pub fn len(&self) -> usize {
        self.dirs.iter().map(|entry| entry.names.len()).sum()
    }

    /// True when no path was missed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.dirs.is_empty()
    }

    /// True when a missed path exists below `root` now.
    #[cfg(test)]
    #[must_use]
    fn any_exists(&self, root: &Path) -> bool {
        self.any_exists_with_listings(root, None)
    }

    /// True when a missed path exists below `root` now, reusing any
    /// pre-populated directory listings before probing the filesystem.
    #[must_use]
    pub(crate) fn any_exists_with_listings(
        &self,
        root: &Path,
        listings: Option<&FxHashMap<PathBuf, DirEntries>>,
    ) -> bool {
        let check = |entry: &MissedDir| check_missed_dir(root, entry, listings);
        if self.dirs.len() < PARALLEL_MIN {
            return self.dirs.iter().any(check);
        }
        use rayon::prelude::*;
        self.dirs.par_iter().any(check)
    }

    /// True when each stored directory and name is a plain path below the
    /// root (see [`is_plain_relative`]) and each name is one component.
    pub(crate) fn has_plain_paths(&self) -> bool {
        self.key.has_plain_paths()
            && self.dirs.iter().all(|entry| {
                (entry.dir.is_empty() || is_plain_relative(&entry.dir))
                    && entry.names.iter().all(|name| {
                        is_plain_relative(name) && Path::new(name).components().count() == 1
                    })
            })
    }

    /// The missed paths, root-relative with forward slashes.
    pub fn paths(&self) -> impl Iterator<Item = String> + '_ {
        self.dirs.iter().flat_map(|entry| {
            entry.names.iter().map(move |name| {
                if entry.dir.is_empty() {
                    name.clone()
                } else {
                    format!("{}/{name}", entry.dir)
                }
            })
        })
    }
}

/// Check whether any missed probe name in `entry` exists on disk.
///
/// Uses a pre-populated [`DirEntries`] listing when available, or streams
/// `read_dir` once with zero per-entry allocations when enough names are
/// checked to beat per-name `stat` calls. Any positive or uncertain listing
/// result falls back to `metadata()` so case-sensitive filesystems and
/// dangling symlinks match resolver semantics.
fn check_missed_dir(
    root: &Path,
    entry: &MissedDir,
    listings: Option<&FxHashMap<PathBuf, DirEntries>>,
) -> bool {
    let dir = if entry.dir.is_empty() {
        root.to_path_buf()
    } else {
        root.join(&entry.dir)
    };
    if let Some(listing) = listings.and_then(|map| map.get(&dir)) {
        return check_names_against_listing(&dir, &entry.names, listing);
    }
    if entry.names.len() < READ_DIR_MIN_NAMES {
        return entry
            .names
            .iter()
            .any(|name| dir.join(name).metadata().is_ok());
    }
    check_names_streaming_read_dir(&dir, &entry.names)
}

/// True when `name` is an ordinary ASCII single-component filename that
/// `read_dir` can match directly (excluding `""`, `"."`, and `".."`).
fn is_listable_probe_name(name: &str) -> bool {
    name.is_ascii() && !name.is_empty() && name != "." && name != ".."
}

/// Stream `std::fs::read_dir(dir)` once and compare entry names against
/// `names` without allocating a hash set of all directory entries.
fn check_names_streaming_read_dir(dir: &Path, names: &[String]) -> bool {
    if names.iter().any(|name| !is_listable_probe_name(name)) {
        return dir.metadata().is_ok()
            && names.iter().any(|name| dir.join(name).metadata().is_ok());
    }
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return false;
        }
        Err(_) => {
            return dir.metadata().is_ok()
                && names.iter().any(|name| dir.join(name).metadata().is_ok());
        }
    };

    const LINEAR_PROBE_MAX: usize = 8;
    let probe_set: Option<FxHashSet<String>> = (names.len() > LINEAR_PROBE_MAX).then(|| {
        let mut set = FxHashSet::with_capacity_and_hasher(names.len(), FxBuildHasher);
        for probe in names {
            set.insert(probe.to_ascii_lowercase());
        }
        set
    });
    let mut lower_buf = String::new();

    for dir_entry in entries {
        let Ok(dir_entry) = dir_entry else {
            return dir.metadata().is_ok()
                && names.iter().any(|name| dir.join(name).metadata().is_ok());
        };
        let file_name = dir_entry.file_name();
        let Some(entry_name) = file_name.to_str().filter(|name| name.is_ascii()) else {
            return dir.metadata().is_ok()
                && names.iter().any(|name| dir.join(name).metadata().is_ok());
        };
        let matched = if let Some(ref set) = probe_set {
            lower_buf.clear();
            lower_buf.push_str(entry_name);
            lower_buf.make_ascii_lowercase();
            set.contains(lower_buf.as_str())
        } else {
            names
                .iter()
                .any(|probe| entry_name.eq_ignore_ascii_case(probe))
        };
        if matched
            && names.iter().any(|probe| {
                entry_name.eq_ignore_ascii_case(probe) && dir.join(probe).metadata().is_ok()
            })
        {
            return true;
        }
    }
    false
}

fn check_names_against_listing(dir: &Path, names: &[String], listing: &DirEntries) -> bool {
    match listing {
        DirEntries::Missing => false,
        DirEntries::AsciiLower(_) => names
            .iter()
            .any(|name| !listing.lacks(name) && dir.join(name).metadata().is_ok()),
        DirEntries::Unknown => {
            dir.metadata().is_ok() && names.iter().any(|name| dir.join(name).metadata().is_ok())
        }
    }
}

/// Report that a resolution step found nothing at `path`.
///
/// A path below `node_modules` is not recorded: the graph cache key reads
/// the lockfiles and install markers that a package manager writes on each
/// install, and these cover the content of `node_modules`.
pub(crate) fn note(path: &Path) {
    CURRENT.with_borrow(|current| {
        let Some(active) = current else { return };
        if !path.is_absolute() {
            return;
        }
        let Some(relative) = active
            .scopes
            .iter()
            .find_map(|scope| project_relative(scope, path))
        else {
            return;
        };
        if !active.paths.contains(relative) {
            active.paths.insert(relative.to_path_buf());
        }
    });
}

/// Report `path` when `result` failed because the path does not exist.
pub(crate) fn note_if_missing<T>(path: &Path, result: &io::Result<T>) {
    if result.as_ref().is_err_and(is_not_found) {
        note(path);
    }
}

/// True when `error` says that the path does not exist.
///
/// The resolver file system on Windows converts a Win32 error through an
/// HRESULT. Its raw OS error is then `0x8007_0002`, not `2`, and `kind()` is
/// not `NotFound`. Without this check, no `metadata` or `symlink_metadata`
/// probe of the resolver on Windows is a miss.
fn is_not_found(error: &io::Error) -> bool {
    if error.kind() == io::ErrorKind::NotFound {
        return true;
    }
    if !cfg!(windows) {
        return false;
    }
    error
        .raw_os_error()
        .and_then(win32_code_of_hresult)
        .is_some_and(|code| io::Error::from_raw_os_error(code).kind() == io::ErrorKind::NotFound)
}

/// The Win32 error code inside an HRESULT of `FACILITY_WIN32`.
fn win32_code_of_hresult(raw: i32) -> Option<i32> {
    const FACILITY_WIN32_MASK: u32 = 0xFFFF_0000;
    const FACILITY_WIN32: u32 = 0x8007_0000;
    let bits = u32::from_ne_bytes(raw.to_ne_bytes());
    if bits & FACILITY_WIN32_MASK != FACILITY_WIN32 {
        return None;
    }
    u16::try_from(bits & 0xFFFF).ok().map(i32::from)
}

/// Report a read of `path`: a missing path as a missed probe, and a read
/// package manifest below `node_modules` for
/// [`crate::installed_versions`].
pub(crate) fn note_read<T>(path: &Path, result: &io::Result<T>) {
    if result.is_ok() {
        note_package_manifest(path);
    } else {
        note_if_missing(path, result);
    }
}

fn note_package_manifest(path: &Path) {
    CURRENT.with_borrow(|current| {
        if let Some(active) = current
            && let Some(key) = crate::installed_versions::manifest_key(&active.scopes, path)
        {
            active.package_manifests.insert(key);
        }
    });
}

/// Dependencies of the normalized paths for missed probes and external targets.
/// A parent step depends on the directory that the resolver crossed, even
/// when no file in that directory belongs to the project.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ProbeKey {
    traversed_dirs: BTreeSet<String>,
    #[serde(skip)]
    uncacheable: bool,
}

impl ProbeKey {
    /// Refuse the graph cache write if a probe has no safe key.
    /// An incomplete key can hide a change on the next run.
    pub(crate) fn record(&mut self, root: &Path, relative: &Path) -> Option<String> {
        if self.uncacheable {
            return None;
        }
        let Some(path) = self.normalize(root, relative) else {
            tracing::debug!(path = %relative.display(), "Cannot represent this path in the graph cache");
            self.uncacheable = true;
            return None;
        };
        (!is_below_node_modules(Path::new(&path))).then_some(path)
    }

    fn normalize(&mut self, root: &Path, relative: &Path) -> Option<String> {
        if is_plain_relative(relative.to_str()?) {
            return portable(relative);
        }

        let mut path = PathBuf::new();
        for component in relative.components() {
            match component {
                Component::Normal(name) => path.push(name),
                Component::CurDir => {}
                Component::ParentDir => {
                    let dir = portable(&path)?;
                    if !is_plain_relative(&dir)
                        || (self.traversed_dirs.insert(dir.clone()) && !plain_directory(root, &dir))
                    {
                        return None;
                    }
                    path.pop();
                }
                Component::Prefix(_) | Component::RootDir => return None,
            }
        }
        let path = portable(&path)?;
        is_plain_relative(&path).then_some(path)
    }

    fn has_plain_paths(&self) -> bool {
        !self.uncacheable && self.traversed_dirs.iter().all(|dir| is_plain_relative(dir))
    }

    pub(crate) fn changed(&self, root: &Path) -> bool {
        self.traversed_dirs
            .iter()
            .any(|dir| !plain_directory(root, dir))
    }
}

/// Check each prefix so a link in an ancestor cannot redirect a parent step.
/// Windows junctions and other reparse points can also redirect the lookup.
fn plain_directory(root: &Path, relative: &str) -> bool {
    let mut path = root.to_path_buf();
    for component in Path::new(relative).components() {
        // On Windows a nested drive prefix can replace the base on push.
        if cfg!(windows) && Path::new(&component).components().next() != Some(component) {
            return false;
        }
        path.push(component);
        let Ok(metadata) = path.symlink_metadata() else {
            return false;
        };
        if !metadata.is_dir() {
            return false;
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
            if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return false;
            }
        }
    }
    let Ok(canonical_root) = dunce::canonicalize(root) else {
        return false;
    };
    dunce::canonicalize(path).is_ok_and(|actual| actual == canonical_root.join(relative))
}

/// Keep only project paths outside the install that the lockfiles cover.
pub(crate) fn project_relative<'a>(root: &Path, path: &'a Path) -> Option<&'a Path> {
    let relative = path.strip_prefix(root).ok()?;
    (!relative.as_os_str().is_empty() && !covered_by_install(relative)).then_some(relative)
}

/// Only Windows uses backslashes as separators. A lossy conversion can
/// turn a probe into a check of another file.
fn portable(relative: &Path) -> Option<String> {
    let text = relative.to_str()?;
    Some(if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text.to_owned()
    })
}

/// A parent step can leave `node_modules`. Check the normalized path in
/// that case before the install markers take responsibility for the probe.
fn covered_by_install(relative: &Path) -> bool {
    is_below_node_modules(relative)
        && !relative
            .components()
            .any(|step| step == Component::ParentDir)
}

fn is_below_node_modules(relative: &Path) -> bool {
    relative
        .components()
        .any(|component| component == Component::Normal("node_modules".as_ref()))
}

/// True when `relative` names a path below the root: it is not empty and
/// has only normal components, so no root, prefix or `..` step.
pub(crate) fn is_plain_relative(relative: &str) -> bool {
    !relative.is_empty()
        && Path::new(relative)
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}

/// True when a path of `found` (root-relative) does not exist below `root`
/// now.
#[must_use]
pub(crate) fn any_missing(root: &Path, found: &[String]) -> bool {
    let check = |relative: &String| root.join(relative).metadata().is_err();
    if found.len() < PARALLEL_MIN {
        return found.iter().any(check);
    }
    use rayon::prelude::*;
    found.par_iter().any(check)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_paths_by_directory() {
        let missed = MissedProbes::from_paths(vec![
            "a/b/c.ts".to_string(),
            "a/b-x".to_string(),
            "a/b".to_string(),
            "a/b/c.ts".to_string(),
            "a/b/a.ts".to_string(),
            "top".to_string(),
        ]);
        assert_eq!(missed.len(), 5);
        let paths: Vec<String> = missed.paths().collect();
        assert_eq!(paths, ["top", "a/b", "a/b-x", "a/b/a.ts", "a/b/c.ts"]);
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn records_missed_paths_below_the_root_only() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        std::fs::create_dir_all(&root).unwrap();
        let recorder = MissRecorder::start(&root);
        recorder.in_scope(|| {
            note(&root.join("src/util"));
            note(&root.join("src/util"));
            note(&root.join("node_modules/pkg/index.js"));
            note(&temp.path().join("outside.ts"));
            note(Path::new("relative.ts"));
        });
        let missed: Vec<String> = recorder.finish().missed.paths().collect();
        assert_eq!(missed, vec!["src/util".to_string()]);
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn concurrent_runs_on_one_root_record_only_their_own_tasks() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let first = MissRecorder::start(root);
        let second = MissRecorder::start(root);
        let task = |recorder: &MissRecorder, name: &str| {
            recorder.in_scope(|| {
                note(&root.join(name));
                MissRecorder::default().in_scope(|| note(&root.join("disabled")));
                note_package_manifest(&root.join("node_modules").join(name).join("package.json"));
            });
        };
        rayon::join(|| task(&first, "first"), || task(&second, "second"));
        note(&root.join("outside"));
        for (recorder, name) in [(first, "first"), (second, "second")] {
            let probes = recorder.finish();
            assert_eq!(probes.missed.paths().collect::<Vec<_>>(), [name]);
            assert_eq!(
                probes.package_manifests,
                [format!("node_modules/{name}/package.json")]
            );
        }
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn unsafe_parent_steps_prevent_a_graph_cache_write() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::fs::write(root.join("file"), "").unwrap();
        for path in ["absent/../missing", "file/../missing", "../outside"] {
            let recorder = MissRecorder::start(root);
            recorder.in_scope(|| note(&root.join(path)));
            let project = crate::resolve::ResolvedProject {
                missed_probes: recorder.finish().missed,
                ..Default::default()
            };
            assert!(
                crate::cache::cache_resolved_project(root, &[], &project).is_none(),
                "{path}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn parent_steps_refuse_a_symlink_in_any_directory_prefix() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let dir = root.join("pkg");
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let probe = || {
            let recorder = MissRecorder::start(root);
            recorder.in_scope(|| note(&dir.join("bin/../missing")));
            recorder.finish().missed
        };
        let original = probe();
        assert_eq!(original.paths().collect::<Vec<_>>(), ["pkg/missing"]);
        assert!(!original.key.changed(root));
        std::fs::rename(&dir, root.join("other")).unwrap();
        assert!(original.key.changed(root));
        std::os::unix::fs::symlink(root.join("other"), dir.as_path()).unwrap();
        assert!(original.key.changed(root));
        assert!(!probe().has_plain_paths());
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn only_windows_treats_backslashes_as_path_separators() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::fs::create_dir(root.join("bin")).unwrap();
        let mut key = ProbeKey::default();
        let path = r"bin\..\dist\missing";
        let expected = if cfg!(windows) { "dist/missing" } else { path };
        assert_eq!(key.record(root, Path::new(path)).as_deref(), Some(expected));
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_missed_path_that_appears_is_seen() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let missed = MissedProbes::from_paths(vec!["src/util".to_string(), "index".to_string()]);
        assert!(!missed.any_exists(root));
        std::fs::create_dir_all(root.join("src")).unwrap();
        assert!(!missed.any_exists(root));
        std::fs::write(root.join("src/util"), "").unwrap();
        assert!(missed.any_exists(root));
        std::fs::remove_file(root.join("src/util")).unwrap();
        std::fs::write(root.join("index"), "").unwrap();
        assert!(missed.any_exists(root));
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn the_parallel_check_sees_one_changed_path() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let paths: Vec<String> = (0..PARALLEL_MIN * 2).map(|i| format!("d{i}/x")).collect();
        let missed = MissedProbes::from_paths(paths.clone());
        assert!(!missed.any_exists(root));
        std::fs::create_dir_all(root.join("d77")).unwrap();
        std::fs::write(root.join("d77/x"), "").unwrap();
        assert!(missed.any_exists(root));
        assert!(any_missing(root, &paths));
        let present: Vec<String> = vec!["d77/x".to_string(); PARALLEL_MIN * 2];
        assert!(!any_missing(root, &present));
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_dangling_symlink_is_a_missing_path() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::os::unix::fs::symlink(root.join("dist/util.js"), root.join("util")).unwrap();
        let missed = MissedProbes::from_paths(vec!["util".to_string()]);
        assert!(!missed.any_exists(root));
        assert!(any_missing(root, &["util".to_string()]));
        std::fs::create_dir_all(root.join("dist")).unwrap();
        std::fs::write(root.join("dist/util.js"), "").unwrap();
        assert!(missed.any_exists(root));
        assert!(!any_missing(root, &["util".to_string()]));
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn only_a_not_found_error_is_a_miss() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let file = root.join("file.ts");
        std::fs::write(&file, "").unwrap();
        let recorder = MissRecorder::start(root);
        recorder.in_scope(|| {
            let below_file = file.join("child.ts");
            note_if_missing(&below_file, &std::fs::metadata(&below_file));
            let absent = root.join("absent.ts");
            note_if_missing(&absent, &std::fs::metadata(&absent));
        });
        let missed: Vec<String> = recorder.finish().missed.paths().collect();
        // Windows reports a path below a file as `ERROR_PATH_NOT_FOUND`, a
        // `NotFound` error, where Unix reports `ENOTDIR`.
        if cfg!(windows) {
            assert_eq!(
                missed,
                vec!["absent.ts".to_string(), "file.ts/child.ts".to_string()]
            );
        } else {
            assert_eq!(missed, vec!["absent.ts".to_string()]);
        }
    }

    #[test]
    fn an_hresult_of_facility_win32_gives_its_win32_code() {
        let hresult = |bits: u32| i32::from_ne_bytes(bits.to_ne_bytes());
        assert_eq!(win32_code_of_hresult(hresult(0x8007_0002)), Some(2));
        assert_eq!(win32_code_of_hresult(hresult(0x8007_0003)), Some(3));
        assert_eq!(win32_code_of_hresult(hresult(0x8004_0002)), None);
        assert_eq!(win32_code_of_hresult(2), None);
    }

    #[cfg(windows)]
    #[test]
    fn a_win32_not_found_hresult_is_a_miss() {
        let not_found =
            io::Error::from_raw_os_error(i32::from_ne_bytes(0x8007_0002_u32.to_ne_bytes()));
        assert_ne!(not_found.kind(), io::ErrorKind::NotFound);
        assert!(is_not_found(&not_found));
        let denied =
            io::Error::from_raw_os_error(i32::from_ne_bytes(0x8007_0005_u32.to_ne_bytes()));
        assert!(!is_not_found(&denied));
    }

    #[cfg(windows)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_resolver_probe_of_a_missing_path_is_a_miss() {
        use oxc_resolver::FileSystem as _;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let recorder = MissRecorder::start(root);
        recorder.in_scope(|| {
            let fs = crate::read_trace::ProbeFs::new(false);
            let absent = root.join("absent.ts");
            assert!(fs.metadata(&absent).is_err());
        });
        let missed: Vec<String> = recorder.finish().missed.paths().collect();
        assert_eq!(missed, vec!["absent.ts".to_string()]);
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn records_read_package_manifests_below_node_modules() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        std::fs::create_dir_all(&root).unwrap();
        let recorder = MissRecorder::start(&root);
        recorder.in_scope(|| {
            let found: io::Result<()> = Ok(());
            let lost: io::Result<()> = Err(io::ErrorKind::NotFound.into());
            note_read(&root.join("node_modules/a/package.json"), &found);
            note_read(&root.join("node_modules/a/package.json"), &found);
            note_read(&temp.path().join("node_modules/b/package.json"), &found);
            note_read(&root.join("package.json"), &found);
            note_read(&root.join("node_modules/c/package.json"), &lost);
        });
        let recorded = recorder.finish();
        assert_eq!(
            recorded.package_manifests,
            vec![
                "../node_modules/b/package.json".to_string(),
                "node_modules/a/package.json".to_string(),
            ]
        );
        assert!(
            recorded.missed.is_empty(),
            "a miss below node_modules is not recorded"
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn dir_listing_path_detects_new_probe_and_handles_multi_name_dirs() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/index.ts"), "").unwrap();

        let missed = MissedProbes::from_paths(vec![
            "src/util".to_string(),
            "src/util.js".to_string(),
            "src/util.json".to_string(),
            "src/util.mjs".to_string(),
        ]);

        // Uncached read_dir path (>= READ_DIR_MIN_NAMES).
        assert!(!missed.any_exists_with_listings(root, None));

        // Pre-populated listing path.
        let mut listings = FxHashMap::default();
        listings.insert(root.join("src"), DirEntries::read(&root.join("src")));
        assert!(!missed.any_exists_with_listings(root, Some(&listings)));

        // Creating one of the missed probes must invalidate both paths.
        std::fs::write(root.join("src/util"), "").unwrap();
        assert!(missed.any_exists_with_listings(root, None));
        let mut fresh_listings = FxHashMap::default();
        fresh_listings.insert(root.join("src"), DirEntries::read(&root.join("src")));
        assert!(missed.any_exists_with_listings(root, Some(&fresh_listings)));
    }
}
