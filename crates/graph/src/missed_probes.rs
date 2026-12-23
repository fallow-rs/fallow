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

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use dashmap::DashSet;
use fallow_types::discover::DiscoveredFile;
use rustc_hash::{FxBuildHasher, FxHashSet};

use crate::crossed_paths::{CrossedPaths, CrossedRecorder, Found};
use crate::installed_versions::PARALLEL_MIN;
use crate::resolve::{extract_package_name, is_bare_specifier};

thread_local! {
    static CURRENT: RefCell<Option<Arc<Active>>> = const { RefCell::new(None) };
    /// True while the current task records paths inside installed packages.
    static INSTALLED: Cell<bool> = const { Cell::new(false) };
}

struct InstalledGuard(bool);

impl Drop for InstalledGuard {
    fn drop(&mut self) {
        INSTALLED.set(self.0);
    }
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
    /// Root-relative missed paths of [`MissRecorder::in_installed_scope`].
    installed_paths: DashSet<PathBuf, FxBuildHasher>,
    /// Absolute missed paths of [`MissRecorder::in_installed_scope`] outside
    /// the project root.
    outside_paths: DashSet<PathBuf, FxBuildHasher>,
    /// Absolute found paths of the same scope in `node_modules` directories:
    /// each one outside the project root, and each link.
    outside_found: DashSet<PathBuf, FxBuildHasher>,
    /// Read package manifests below `node_modules`, spelled as
    /// [`crate::installed_versions::manifest_key`] gives them.
    package_manifests: DashSet<String, FxBuildHasher>,
    /// Requested packages with a dot in the name, such as `foo.css` for
    /// `foo.css/theme`.
    dotted_packages: DashSet<String, FxBuildHasher>,
    crossed: CrossedRecorder,
}

/// Collects the missed paths below one project root until [`Self::finish`].
#[derive(Default)]
pub(crate) struct MissRecorder(Option<Arc<Active>>);

impl MissRecorder {
    /// Start to record the missed paths below `root`, where discovery found
    /// `files`.
    pub(crate) fn start(root: &Path, files: &[DiscoveredFile]) -> Self {
        let mut scopes = vec![root.to_path_buf()];
        if let Ok(canonical) = dunce::canonicalize(root)
            && canonical != root
        {
            scopes.push(canonical);
        }
        Self(Some(Arc::new(Active {
            scopes,
            paths: DashSet::with_hasher(FxBuildHasher),
            installed_paths: DashSet::with_hasher(FxBuildHasher),
            outside_paths: DashSet::with_hasher(FxBuildHasher),
            outside_found: DashSet::with_hasher(FxBuildHasher),
            package_manifests: DashSet::with_hasher(FxBuildHasher),
            dotted_packages: DashSet::with_hasher(FxBuildHasher),
            crossed: CrossedRecorder::new(root, files),
        })))
    }

    /// Bind one task, including a task with recording disabled. Rayon can
    /// execute unrelated work on this thread while a parallel iterator waits.
    pub(crate) fn in_scope<T>(&self, task: impl FnOnce() -> T) -> T {
        let _guard = ScopeGuard(CURRENT.replace(self.0.clone()));
        task()
    }

    /// Like [`Self::in_scope`], and also record each path inside a package and
    /// outside the project root. A build step or a manual edit can change what
    /// is there without a change to an install marker.
    pub(crate) fn in_installed_scope<T>(&self, task: impl FnOnce() -> T) -> T {
        let _guard = InstalledGuard(INSTALLED.replace(true));
        self.in_scope(task)
    }

    /// False when this run records nothing.
    pub(crate) const fn is_recording(&self) -> bool {
        self.0.is_some()
    }

    /// Stop, with the same `files` as [`Self::start`].
    pub(crate) fn finish(self, files: &[DiscoveredFile]) -> RecordedProbes {
        let Some(active) = self.0 else {
            return RecordedProbes::default();
        };
        let discovered: FxHashSet<&Path> = files
            .iter()
            .filter_map(|file| file.path.strip_prefix(&active.scopes[0]).ok())
            .collect();
        let mut key = ProbeKey::default();
        let paths = active
            .paths
            .iter()
            .filter_map(|path| key.record(&active.scopes[0], &path))
            .collect();
        let installed_paths: Vec<String> = active
            .installed_paths
            .iter()
            .filter_map(|path| key.record_installed(&active.scopes[0], &path))
            .collect();
        let mut missed = MissedProbes {
            key,
            crossed: active.crossed.finish(&discovered),
            ..MissedProbes::from_paths(paths)
        };
        // The cache key lists each discovered file. Nothing can exist below
        // one until it leaves that list.
        missed
            .dirs
            .retain(|entry| !discovered.contains(Path::new(&entry.dir)));
        let extensions = crate::resolve::build_extensions(&[]);
        for entry in &mut missed.dirs {
            if is_below_node_modules(Path::new(&entry.dir)) {
                let scope = entry
                    .dir
                    .rsplit('/')
                    .next()
                    .filter(|name| name.starts_with('@'));
                drop_extension_probes(&mut entry.names, &extensions, |name| match scope {
                    Some(scope) => active.dotted_packages.contains(&format!("{scope}/{name}")),
                    None => active.dotted_packages.contains(name),
                });
            }
        }
        // The extension filter above is for imports, so these paths join after
        // it.
        missed.add_paths(installed_paths);
        missed.outside = OutsideProbes::new(
            &active.scopes[0],
            active.outside_paths.iter().map(|path| path.clone()),
            active.outside_found.iter().map(|path| path.clone()),
        );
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
    /// The directories and links on the way to each found path.
    pub(crate) crossed: CrossedPaths,
    outside: OutsideProbes,
}

/// What the lookup of a preset package learned outside the project root, and
/// each link that it crossed in a `node_modules` directory.
///
/// A graph cache file from a clone can hold any path. So a stored path is
/// relative to the root or an ancestor of it, and it must be a `package.json`
/// or have a `node_modules` component. A run that missed another path outside
/// the root stores no graph.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct OutsideProbes {
    /// The number of ancestors of the root. A root at another depth has other
    /// directories to look in, so its lookups are not the recorded ones.
    root_depth: usize,
    /// Sorted.
    missed: Vec<OutsidePath>,
    /// Sorted by path.
    found: Vec<(OutsidePath, FoundState)>,
    #[serde(skip)]
    uncacheable: bool,
}

/// The number of steps up from the project root, and the path from there.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
struct OutsidePath(usize, String);

impl OutsidePath {
    fn new(root: &Path, path: &Path) -> Option<Self> {
        root.ancestors().enumerate().find_map(|(up, base)| {
            let key = Self(up, portable(path.strip_prefix(base).ok()?)?);
            key.is_allowed().then_some(key)
        })
    }

    fn is_allowed(&self) -> bool {
        let relative = Path::new(&self.1);
        is_plain_relative(&self.1)
            && (is_below_node_modules(relative) || relative.ends_with("package.json"))
    }

    fn below(&self, root: &Path) -> Option<PathBuf> {
        Some(root.ancestors().nth(self.0)?.join(&self.1))
    }
}

/// What is at a found path.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum FoundState {
    Dir,
    File,
    /// The aliases of a config start at its real directory. So a link counts
    /// with the end of its chain, which another link can change.
    Link {
        real: String,
        is_dir: bool,
    },
}

impl FoundState {
    /// The state of `path` now. `None` when nothing is there, or when the real
    /// path is not UTF-8.
    fn read(real_root: &Path, path: &Path) -> Option<Self> {
        let metadata = path.symlink_metadata().ok()?;
        if !metadata.is_symlink() {
            return Some(if metadata.is_dir() {
                Self::Dir
            } else {
                Self::File
            });
        }
        let real = dunce::canonicalize(path).ok()?;
        // Relative to the root where possible, so a moved project keeps it.
        let (up, rest) = real_root
            .ancestors()
            .enumerate()
            .find_map(|(up, base)| Some((up, real.strip_prefix(base).ok()?)))
            .unwrap_or((0, &real));
        Some(Self::Link {
            real: "../".repeat(up) + &portable(rest)?,
            is_dir: real.is_dir(),
        })
    }
}

impl OutsideProbes {
    fn new(
        root: &Path,
        missed: impl Iterator<Item = PathBuf>,
        found: impl Iterator<Item = PathBuf>,
    ) -> Self {
        let mut probes = Self {
            root_depth: root.ancestors().count(),
            ..Self::default()
        };
        for path in missed {
            if let Some(key) = OutsidePath::new(root, &path) {
                probes.missed.push(key);
            } else {
                probes.refuse(&path);
            }
        }
        let real_root = real_root(root);
        for path in found {
            if let (Some(key), Some(state)) = (
                OutsidePath::new(root, &path),
                FoundState::read(&real_root, &path),
            ) {
                probes.found.push((key, state));
            } else {
                probes.refuse(&path);
            }
        }
        probes.missed.sort_unstable();
        probes.found.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        probes
    }

    fn refuse(&mut self, path: &Path) {
        tracing::debug!(path = %path.display(), "Cannot represent this path in the graph cache");
        self.uncacheable = true;
    }

    /// True when a missed path exists now, or a found path has another state.
    fn changed(&self, root: &Path) -> bool {
        if self.missed.is_empty() && self.found.is_empty() {
            return false;
        }
        let real_root = real_root(root);
        self.root_depth != root.ancestors().count()
            || self
                .missed
                .iter()
                .any(|key| key.below(root).is_none_or(|path| path.metadata().is_ok()))
            || self.found.iter().any(|(key, state)| {
                key.below(root)
                    .and_then(|path| FoundState::read(&real_root, &path))
                    .as_ref()
                    != Some(state)
            })
    }

    fn has_plain_paths(&self) -> bool {
        !self.uncacheable
            && self.missed.iter().all(OutsidePath::is_allowed)
            && self.found.iter().all(|(key, _)| key.is_allowed())
    }
}

fn real_root(root: &Path) -> PathBuf {
    dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf())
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

    fn add_paths(&mut self, mut paths: Vec<String>) {
        if paths.is_empty() {
            return;
        }
        paths.extend(self.paths());
        self.dirs = Self::from_paths(paths).dirs;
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

    /// True when a missed path exists now, below `root` or outside it.
    #[must_use]
    pub(crate) fn any_exists(&self, root: &Path) -> bool {
        if self.outside.changed(root) {
            return true;
        }
        let check = |entry: &MissedDir| {
            let dir = root.join(&entry.dir);
            // A missing directory holds none of the names, and the creation
            // of the directory itself is a separate missed path when a
            // resolution step checked it. A file in its place holds no names.
            dir.metadata().is_ok_and(|metadata| metadata.is_dir())
                && entry
                    .names
                    .iter()
                    .any(|name| dir.join(name).metadata().is_ok())
        };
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
            && self.crossed.has_plain_paths()
            && self.outside.has_plain_paths()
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

/// Drop `<package>.ts` and the like from the sorted missed names in a
/// `node_modules` directory.
///
/// For an import of a missing package, the resolver checks the package
/// directory and then one file for each extension. No install and no link
/// makes such a file, and the check of each name costs a system call on a warm
/// run. A name with further extensions, such as `x.ts` with `x.ts.js`, was
/// itself imported. `.js` is a usual end of a package name, as in `chart.js`,
/// so those names stay. A name that `is_requested` accepts stays too: for
/// `foo.css/theme`, the resolver checks only the directory `foo.css`.
fn drop_extension_probes(
    names: &mut Vec<String>,
    extensions: &[String],
    is_requested: impl Fn(&str) -> bool,
) {
    let missed = std::mem::take(names);
    let is_missed = |name: &str| {
        missed
            .binary_search_by(|other| other.as_str().cmp(name))
            .is_ok()
    };
    let is_extension_probe = |name: &str| {
        extensions
            .iter()
            .filter(|extension| *extension != ".js")
            .any(|extension| name.strip_suffix(extension.as_str()).is_some_and(is_missed))
            && !is_missed(&format!("{name}.js"))
            && !is_requested(name)
    };
    *names = missed
        .iter()
        .filter(|name| !is_extension_probe(name))
        .cloned()
        .collect();
}

/// Report that the resolver looks for `specifier`.
pub(crate) fn note_request(specifier: &str) {
    if !specifier.contains('.') || !is_bare_specifier(specifier) {
        return;
    }
    let package = extract_package_name(specifier);
    if !package.contains('.') {
        return;
    }
    CURRENT.with_borrow(|current| {
        if let Some(active) = current
            && !active.dotted_packages.contains(&package)
        {
            active.dotted_packages.insert(package);
        }
    });
}

/// Report that a resolution step found nothing at `path`.
///
/// A path inside a package below `node_modules` is not recorded: the graph
/// cache key reads the lockfiles and install markers that a package manager
/// writes on each install, and these cover the content of the packages. The
/// directory of a missing package is recorded, because `npm link`,
/// `yarn link` and a manual link change no lockfile and no marker. A link or
/// a file above such a path is recorded, because a repair of it is not an
/// install.
pub(crate) fn note(path: &Path) {
    CURRENT.with_borrow(|current| {
        let Some(active) = current else { return };
        if !path.is_absolute() {
            return;
        }
        let Some(relative) = active
            .scopes
            .iter()
            .find_map(|scope| path.strip_prefix(scope).ok())
            .filter(|relative| !relative.as_os_str().is_empty())
        else {
            if INSTALLED.get() {
                active.outside_paths.insert(path.to_path_buf());
            }
            return;
        };
        if is_below_node_modules(relative) {
            active.crossed.note_lost(&active.scopes, path);
        }
        if INSTALLED.get() {
            active.installed_paths.insert(relative.to_path_buf());
            return;
        }
        if covered_by_install(relative) && !is_package_directory(relative) {
            return;
        }
        if !active.paths.contains(relative) {
            active.paths.insert(relative.to_path_buf());
        }
    });
}

/// Report that a resolution step found `path`.
pub(crate) fn note_found(path: &Path, found: Found) {
    CURRENT.with_borrow(|current| {
        if let Some(active) = current
            && path.is_absolute()
        {
            if !INSTALLED.get() {
                active.crossed.note(&active.scopes, path, found);
                return;
            }
            let is_inside = |path: &Path| active.scopes.iter().any(|scope| path.starts_with(scope));
            if is_inside(path) {
                active.crossed.keep(&active.scopes, path);
            }
            for part in path
                .ancestors()
                .take_while(|part| is_below_node_modules(part))
            {
                if !is_inside(part) || part.is_symlink() {
                    active.outside_found.insert(part.to_path_buf());
                }
            }
        }
    });
}

/// Report `path` when `result` failed because the path leads to nothing.
///
/// A path below a file or through a link loop gives another error than "not
/// found", and it can exist later. The second lookup is the check of
/// [`MissedProbes::any_exists`], so an unreadable file is not a miss.
pub(crate) fn note_if_missing<T>(path: &Path, result: &io::Result<T>) {
    if let Err(error) = result
        && (is_not_found(error) || path.metadata().is_err())
    {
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
        let path = self.record_installed(root, relative)?;
        let relative = Path::new(&path);
        (!is_below_node_modules(relative) || is_package_directory(relative)).then_some(path)
    }

    /// Like [`Self::record`], and also accept a path inside a package.
    fn record_installed(&mut self, root: &Path, relative: &Path) -> Option<String> {
        if self.uncacheable {
            return None;
        }
        let Some(path) = self.normalize(root, relative) else {
            tracing::debug!(path = %relative.display(), "Cannot represent this path in the graph cache");
            self.uncacheable = true;
            return None;
        };
        Some(path)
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
pub(crate) fn portable(relative: &Path) -> Option<String> {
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

/// True when `relative` is the place of a package in a `node_modules`
/// directory of the project: `node_modules/<name>` or
/// `node_modules/@<scope>/<name>`. A `node_modules` directory inside a
/// package belongs to the install.
fn is_package_directory(relative: &Path) -> bool {
    let mut below = relative
        .components()
        .skip_while(|component| component.as_os_str() != "node_modules")
        .skip(1);
    let Some(Component::Normal(first)) = below.next() else {
        return false;
    };
    let first = first.as_encoded_bytes();
    if first.starts_with(b".") {
        return false;
    }
    if first.starts_with(b"@") && !matches!(below.next(), Some(Component::Normal(_))) {
        return false;
    }
    below.next().is_none()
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
        let recorder = MissRecorder::start(&root, &[]);
        recorder.in_scope(|| {
            note(&root.join("src/util"));
            note(&root.join("src/util"));
            note(&root.join("node_modules/pkg/index.js"));
            note(&temp.path().join("outside.ts"));
            note(Path::new("relative.ts"));
        });
        let missed: Vec<String> = recorder.finish(&[]).missed.paths().collect();
        assert_eq!(missed, vec!["src/util".to_string()]);
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn records_the_missing_packages_of_the_project_and_nothing_inside_a_package() {
        use oxc_resolver::FileSystem as _;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for dir in ["src", "node_modules/@scope/keep", "node_modules/there"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        std::fs::write(root.join("node_modules/there/package.json"), "{}").unwrap();
        let importer = root.join("src/a.ts");
        std::fs::write(&importer, "").unwrap();
        let recorder = MissRecorder::start(root, &[]);
        recorder.in_scope(|| {
            let resolver = crate::read_trace::Resolver::new_with_file_system(
                crate::read_trace::ProbeFs::new(false),
                oxc_resolver::ResolveOptions {
                    extensions: vec![".ts".into(), ".d.ts".into(), ".js".into()],
                    ..Default::default()
                },
            );
            for specifier in [
                "chart",
                "chart.js",
                "deep/sub",
                "@scope/x",
                "@other/x/sub",
                "there/lost",
            ] {
                assert!(resolver.resolve_file(&importer, specifier).is_err());
            }
        });
        let missed: Vec<String> = recorder
            .finish(&[])
            .missed
            .paths()
            .filter(|path| path.starts_with("node_modules/"))
            .collect();
        assert_eq!(
            missed,
            [
                "node_modules/chart",
                "node_modules/chart.js",
                "node_modules/chart.js.js",
                "node_modules/deep",
                "node_modules/@other/x",
                "node_modules/@scope/x",
                "node_modules/@scope/x.js",
            ]
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn concurrent_runs_on_one_root_record_only_their_own_tasks() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let first = MissRecorder::start(root, &[]);
        let second = MissRecorder::start(root, &[]);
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
            let probes = recorder.finish(&[]);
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
            let recorder = MissRecorder::start(root, &[]);
            recorder.in_scope(|| note(&root.join(path)));
            let project = crate::resolve::ResolvedProject {
                missed_probes: recorder.finish(&[]).missed,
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
            let recorder = MissRecorder::start(root, &[]);
            recorder.in_scope(|| note(&dir.join("bin/../missing")));
            recorder.finish(&[]).missed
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
    fn a_path_below_a_file_is_a_miss_and_an_existing_path_is_not() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let file = root.join("file.ts");
        std::fs::write(&file, "").unwrap();
        let recorder = MissRecorder::start(root, &[]);
        recorder.in_scope(|| {
            let below_file = file.join("child.ts");
            note_if_missing(&below_file, &std::fs::metadata(&below_file));
            let absent = root.join("absent.ts");
            note_if_missing(&absent, &std::fs::metadata(&absent));
            let denied: io::Result<()> = Err(io::ErrorKind::PermissionDenied.into());
            note_if_missing(&file, &denied);
        });
        let missed: Vec<String> = recorder.finish(&[]).missed.paths().collect();
        assert_eq!(missed, ["absent.ts", "file.ts/child.ts"]);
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
        let recorder = MissRecorder::start(root, &[]);
        recorder.in_scope(|| {
            let fs = crate::read_trace::ProbeFs::new(false);
            let absent = root.join("absent.ts");
            assert!(fs.metadata(&absent).is_err());
        });
        let missed: Vec<String> = recorder.finish(&[]).missed.paths().collect();
        assert_eq!(missed, vec!["absent.ts".to_string()]);
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn records_read_package_manifests_below_node_modules() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        std::fs::create_dir_all(&root).unwrap();
        let recorder = MissRecorder::start(&root, &[]);
        recorder.in_scope(|| {
            let found: io::Result<()> = Ok(());
            let lost: io::Result<()> = Err(io::ErrorKind::NotFound.into());
            note_read(&root.join("node_modules/a/package.json"), &found);
            note_read(&root.join("node_modules/a/package.json"), &found);
            note_read(&temp.path().join("node_modules/b/package.json"), &found);
            note_read(&root.join("package.json"), &found);
            note_read(&root.join("node_modules/c/package.json"), &lost);
        });
        let recorded = recorder.finish(&[]);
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
}
