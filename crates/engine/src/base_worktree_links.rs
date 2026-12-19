//! Links that make a base snapshot look like a checkout of the base commit
//! with its dependencies installed. A compiler then resolves each path of
//! the snapshot with its own rules.
//!
//! - A `node_modules` directory of the checkout that holds a link to a
//!   workspace package gets a real directory in the snapshot. In it, the
//!   link of a workspace package points to the package in the snapshot,
//!   which holds the base version. Each other entry links to the checkout
//!   entry.
//! - A path that Git ignores in a workspace package, such as the build
//!   output `dist/index.d.ts`, is not in the snapshot. The snapshot gets a
//!   link to the checkout path.

use std::ffi::OsStr;
use std::fs;
use std::path::{Component, Path, PathBuf};

use fallow_types::audit_cache::{AuditIgnoredPackageFingerprint, AuditWorkspaceLinkFingerprint};
use fallow_types::source_fingerprint::SourceFingerprint;
use rustc_hash::{FxHashMap, FxHashSet};
use xxhash_rust::xxh3::Xxh3;

/// Maximum entries hashed across all linked workspace packages for one cache
/// key. When exceeded, the fingerprint marks `incomplete` and the caller skips
/// base snapshot caching.
const MAX_IGNORED_OUTPUT_ENTRIES: u64 = 65_536;
/// Maximum directory nesting walked below an ignored output link.
const MAX_IGNORED_WALK_DEPTH: usize = 64;

/// Directories below a workspace package that a listing of ignored paths
/// skips. The overlay slots share the dependency and generated context, and
/// `.fallow` holds the cache of fallow.
const SKIPPED_IGNORED_DIRS: &[&str] =
    &["node_modules", ".nuxt", ".astro", ".svelte-kit", ".fallow"];

/// One entry of a `node_modules` directory that fallow manages in a base
/// snapshot. The paths of the entries are relative to that directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManagedEntry {
    /// A scope directory, such as `@acme`, that holds a workspace link.
    Directory(PathBuf),
    /// A link to `target`.
    Link { relative: PathBuf, target: PathBuf },
}

/// The entries of the managed directory that replaces the link of the
/// checkout `node_modules` directory `source`. `root` is the resolved
/// analysis root of the checkout, and `worktree` is the resolved analysis
/// root of the snapshot. `packages` holds the workspace package directories,
/// relative to `root`.
///
/// A workspace link whose package the snapshot does not have, such as a
/// package that only the head adds, gets no entry. The base commit has no
/// such package. `head_only` names such packages outside `root` (see
/// [`shared_entries`]).
///
/// The result is `None` when no entry is a workspace link. The snapshot then
/// links the whole directory, as before.
pub fn workspace_entries(
    source: &Path,
    root: &Path,
    worktree: &Path,
    packages: &FxHashSet<PathBuf>,
    head_only: &FxHashSet<PathBuf>,
) -> Option<Vec<ManagedEntry>> {
    managed_entries(source, &|entry| {
        if is_head_only(entry, head_only) {
            LinkTarget::Omitted
        } else {
            workspace_target(entry, root, worktree, packages)
        }
    })
}

/// The entries of the managed directory that replaces the link of `source`, a
/// `node_modules` directory outside the analysis root. Each entry links to the
/// checkout, and a link to a package of `head_only` gets no entry. `head_only`
/// holds the resolved directories of the workspace packages that the base
/// commit does not have. `None` when `source` links no such package.
pub fn shared_entries(source: &Path, head_only: &FxHashSet<PathBuf>) -> Option<Vec<ManagedEntry>> {
    if head_only.is_empty() {
        return None;
    }
    managed_entries(source, &|entry| {
        if is_head_only(entry, head_only) {
            LinkTarget::Omitted
        } else {
            LinkTarget::Checkout
        }
    })
}

fn is_head_only(entry: &Path, head_only: &FxHashSet<PathBuf>) -> bool {
    !head_only.is_empty()
        && dunce::canonicalize(entry).is_ok_and(|target| head_only.contains(&target))
}

fn managed_entries(
    source: &Path,
    target_of: &dyn Fn(&Path) -> LinkTarget,
) -> Option<Vec<ManagedEntry>> {
    let mut plan = Vec::new();
    let mut found = false;
    for entry in fs::read_dir(source).ok()?.flatten() {
        let name = PathBuf::from(entry.file_name());
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() && is_scope(&entry.file_name()) {
            let children: Vec<_> = fs::read_dir(&path)
                .map(|children| children.flatten().collect())
                .unwrap_or_default();
            let targets: Vec<_> = children
                .iter()
                .map(|child| {
                    let is_link = child.file_type().is_ok_and(|kind| kind.is_symlink());
                    if is_link {
                        target_of(&child.path())
                    } else {
                        LinkTarget::Checkout
                    }
                })
                .collect();
            if targets.iter().all(|target| *target == LinkTarget::Checkout) {
                plan.push(ManagedEntry::Link {
                    relative: name,
                    target: path,
                });
                continue;
            }
            found = true;
            plan.push(ManagedEntry::Directory(name.clone()));
            for (child, target) in children.iter().zip(targets) {
                if let Some(target) = target.resolve(child.path()) {
                    plan.push(ManagedEntry::Link {
                        relative: name.join(child.file_name()),
                        target,
                    });
                }
            }
            continue;
        }
        let target = if file_type.is_symlink() {
            target_of(&path)
        } else {
            LinkTarget::Checkout
        };
        found |= target != LinkTarget::Checkout;
        if let Some(target) = target.resolve(path) {
            plan.push(ManagedEntry::Link {
                relative: name,
                target,
            });
        }
    }
    found.then_some(plan)
}

fn is_scope(name: &OsStr) -> bool {
    name.to_str().is_some_and(|name| name.starts_with('@'))
}

/// Where an entry of a managed `node_modules` directory points.
#[derive(Debug, PartialEq, Eq)]
enum LinkTarget {
    /// The entry of the checkout.
    Checkout,
    /// A directory of the snapshot that holds the base version.
    Snapshot(PathBuf),
    /// A workspace package that the snapshot does not have: no entry.
    Omitted,
}

impl LinkTarget {
    fn resolve(self, checkout: PathBuf) -> Option<PathBuf> {
        match self {
            Self::Checkout => Some(checkout),
            Self::Snapshot(target) => Some(target),
            Self::Omitted => None,
        }
    }
}

/// The target of the link `entry` in a managed directory. A link to a
/// directory of the analysis root outside each `node_modules` directory
/// points to the same directory of the snapshot when the snapshot has it.
/// A link to a workspace package of `packages` that the snapshot does not
/// have is omitted. Each other link points to the checkout entry.
///
/// A link whose text leaves the analysis root, or points into a
/// `node_modules` directory, such as a pnpm link into `.pnpm`, is not
/// resolved. So a directory without a workspace link costs one `readlink`
/// for each link.
fn workspace_target(
    entry: &Path,
    root: &Path,
    worktree: &Path,
    packages: &FxHashSet<PathBuf>,
) -> LinkTarget {
    let Some(relative) = workspace_link_relative(entry, root) else {
        return LinkTarget::Checkout;
    };
    let target = worktree.join(&relative);
    if fs::symlink_metadata(&target).is_ok_and(|metadata| metadata.file_type().is_dir()) {
        LinkTarget::Snapshot(target)
    } else if packages.contains(&relative) {
        LinkTarget::Omitted
    } else {
        LinkTarget::Checkout
    }
}

/// The path relative to `root` that the symlink `entry` targets inside `root`
/// and outside every `node_modules` directory, or `None` when the link leaves
/// `root` or points into `node_modules`.
fn workspace_link_relative(entry: &Path, root: &Path) -> Option<PathBuf> {
    let text = fs::read_link(entry).ok()?;
    let parent = entry.parent()?;
    let lexical = normalize(&parent.join(text));
    if !lexical
        .strip_prefix(root)
        .is_ok_and(|inside| !in_dependencies(inside))
    {
        return None;
    }
    let real = dunce::canonicalize(entry).ok()?;
    let relative = real.strip_prefix(root).ok()?;
    if in_dependencies(relative) {
        return None;
    }
    Some(relative.to_path_buf())
}

/// Collect workspace package symlinks from a canonical `node_modules`
/// directory `source` at slot path `slot`, relative to the resolved analysis
/// root `root`.
fn collect_workspace_links_in(
    slot: &str,
    source: &Path,
    root: &Path,
    out: &mut Vec<AuditWorkspaceLinkFingerprint>,
) {
    let Ok(entries) = fs::read_dir(source) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name();
        if file_type.is_dir() && is_scope(&name) {
            collect_scoped_workspace_links(slot, &name, &entry.path(), root, out);
        } else if file_type.is_symlink() {
            let link = name.to_string_lossy().into_owned();
            push_workspace_link(slot, link, &entry.path(), root, out);
        }
    }
}

/// The directories of the checkout at `top` that the `node_modules` entries
/// of `dirs` link, as forward-slash paths relative to `top`. Each directory
/// of `dirs` is resolved and inside `top`. A linked package can link other
/// packages, so the result has those packages too. The result is sorted.
pub fn linked_package_dirs<'p>(top: &Path, dirs: impl Iterator<Item = &'p Path>) -> Vec<String> {
    let mut packages = std::collections::BTreeSet::new();
    let mut visited = FxHashSet::default();
    let mut queue: Vec<PathBuf> = dirs.map(Path::to_path_buf).collect();
    while let Some(dir) = queue.pop() {
        if !visited.insert(dir.clone()) {
            continue;
        }
        let mut links = Vec::new();
        collect_workspace_links_in("", &dir.join("node_modules"), top, &mut links);
        for link in links {
            if packages.insert(link.target.clone()) {
                queue.extend(lookup_dirs(&link.target).map(|relative| top.join(relative)));
            }
        }
    }
    packages.into_iter().collect()
}

/// The directories whose `node_modules` a lookup from the package directory
/// `package` reads, relative to the Git top level and without that directory.
pub fn lookup_dirs(package: &str) -> impl Iterator<Item = &Path> {
    Path::new(package)
        .ancestors()
        .filter(|dir| !dir.as_os_str().is_empty())
}

fn collect_scoped_workspace_links(
    slot: &str,
    scope_name: &OsStr,
    scope_dir: &Path,
    root: &Path,
    out: &mut Vec<AuditWorkspaceLinkFingerprint>,
) {
    let Ok(children) = fs::read_dir(scope_dir) else {
        return;
    };
    let scope_prefix = scope_name.to_string_lossy();
    for child in children.flatten() {
        if child.file_type().is_ok_and(|kind| kind.is_symlink()) {
            let link = format!("{scope_prefix}/{}", child.file_name().to_string_lossy());
            push_workspace_link(slot, link, &child.path(), root, out);
        }
    }
}

fn push_workspace_link(
    slot: &str,
    link: String,
    entry: &Path,
    root: &Path,
    out: &mut Vec<AuditWorkspaceLinkFingerprint>,
) {
    if let Some(relative) = workspace_link_relative(entry, root)
        && !relative.as_os_str().is_empty()
        && real_directories(root, &relative)
    {
        out.push(AuditWorkspaceLinkFingerprint {
            slot: slot.to_owned(),
            link,
            target: normalize_path_key(&relative),
        });
    }
}

fn in_dependencies(relative: &Path) -> bool {
    relative
        .components()
        .any(|part| part.as_os_str() == "node_modules")
}

/// `path` without `.` and with each `..` applied to the name before it.
fn normalize(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                result.pop();
            }
            other => result.push(other),
        }
    }
    result
}

/// Create the managed directory `destination` with a marker and the links
/// of `entries`. The caller creates it under a staging name and renames it
/// into place, so an interrupted run leaves no partial directory there.
pub fn create_managed_directory(
    destination: &Path,
    entries: &[ManagedEntry],
) -> std::io::Result<()> {
    fs::create_dir(destination)?;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination.join(crate::base_worktree_context::GENERATED_COPY_MARKER))?;
    for entry in entries {
        match entry {
            ManagedEntry::Directory(relative) => fs::create_dir(destination.join(relative))?,
            ManagedEntry::Link { relative, target } => {
                symlink_entry(target, &destination.join(relative))?;
            }
        }
    }
    Ok(())
}

/// Link `destination` to the file or directory `target`.
fn symlink_entry(target: &Path, destination: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        if !fs::metadata(target).is_ok_and(|metadata| metadata.is_dir()) {
            return std::os::windows::fs::symlink_file(target, destination);
        }
    }
    crate::repo_refs::symlink_dependency_dir(target, destination)
}

/// A link of the snapshot to a path that Git ignores in the checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IgnoredOutputLink {
    /// The path relative to the analysis root.
    pub relative: PathBuf,
    /// The resolved checkout path.
    pub target: PathBuf,
    /// The workspace package that holds the path, relative to the analysis
    /// root.
    pub package: PathBuf,
}

/// The paths that Git ignores in the workspace packages `packages` of the
/// checkout at `root`, and that the snapshot at `worktree` does not have.
///
/// `root` is the resolved analysis root, `worktree` is the analysis root of
/// the snapshot, and each package is a non-empty path relative to `root`.
/// The caller names only the packages that a workspace link of a managed
/// directory points to, so a checkout without such a link runs no Git
/// process.
///
/// Git lists an ignored directory as one path. When the snapshot has that
/// directory from the base commit, each missing path below it gets a link,
/// and the base files stay. A path is left out when the snapshot does not
/// have its package, when it is below a skipped directory, or when its
/// resolved path is outside `scope`, the read scope base of the checkout. A
/// link of an earlier run stays in the result when `previous` names it, so
/// the caller replaces it.
pub fn ignored_output_links(
    root: &Path,
    worktree: &Path,
    packages: &[PathBuf],
    scope: &Path,
    previous: &FxHashSet<PathBuf>,
) -> Vec<IgnoredOutputLink> {
    let packages: Vec<&PathBuf> = packages
        .iter()
        .filter(|package| real_directories(worktree, package))
        .collect();
    if packages.is_empty() {
        return Vec::new();
    }
    let Some(stdout) = git_ignored_paths(root, &packages) else {
        return Vec::new();
    };
    let finder = IgnoredFinder {
        root,
        worktree,
        scope,
        previous,
    };
    let mut links = Vec::new();
    for line in stdout.split(|byte| *byte == 0) {
        let Ok(line) = std::str::from_utf8(line) else {
            continue;
        };
        let relative = PathBuf::from(line.trim_end_matches('/'));
        let Some(package) = packages
            .iter()
            .find(|package| relative.starts_with(package) && relative != ***package)
        else {
            continue;
        };
        let Some(parent) = relative.parent() else {
            continue;
        };
        if parent != package.as_path() && !real_directories(worktree, parent) {
            continue;
        }
        finder.collect(relative, package, &mut links);
    }
    links
}

/// The context of [`ignored_output_links`] for one listing.
struct IgnoredFinder<'a> {
    root: &'a Path,
    worktree: &'a Path,
    scope: &'a Path,
    previous: &'a FxHashSet<PathBuf>,
}

impl IgnoredFinder<'_> {
    /// Add the link for the ignored path `relative` of `package`. When the
    /// snapshot has `relative` as a real directory, add the links for the
    /// missing paths below it instead.
    fn collect(&self, relative: PathBuf, package: &Path, links: &mut Vec<IgnoredOutputLink>) {
        if is_skipped_or_unsafe_ignored_path(&relative) {
            return;
        }
        match fs::symlink_metadata(self.worktree.join(&relative)) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Ok(metadata)
                if metadata.file_type().is_symlink() && self.previous.contains(&relative) => {}
            Ok(metadata) if metadata.file_type().is_dir() => {
                let checkout = self.root.join(&relative);
                let is_checkout_dir = fs::symlink_metadata(&checkout)
                    .is_ok_and(|metadata| metadata.file_type().is_dir());
                if is_checkout_dir && let Ok(children) = fs::read_dir(&checkout) {
                    for child in children.flatten() {
                        self.collect(relative.join(child.file_name()), package, links);
                    }
                }
                return;
            }
            _ => return,
        }
        let Ok(target) = dunce::canonicalize(self.root.join(&relative)) else {
            return;
        };
        if target.starts_with(self.scope) {
            links.push(IgnoredOutputLink {
                relative,
                target,
                package: package.to_path_buf(),
            });
        }
    }
}

/// True when each directory from `worktree` down to `relative` is a real
/// directory, not a link. The base commit controls the snapshot, so a
/// tracked link must not move a new link outside the snapshot.
fn real_directories(worktree: &Path, relative: &Path) -> bool {
    let mut current = worktree.to_path_buf();
    relative.components().all(|component| {
        let Component::Normal(name) = component else {
            return false;
        };
        current.push(name);
        fs::symlink_metadata(&current).is_ok_and(|metadata| metadata.file_type().is_dir())
    })
}

/// Run `git ls-files` for ignored entries below `packages` in `root`.
fn git_ignored_paths(root: &Path, packages: &[&PathBuf]) -> Option<Vec<u8>> {
    let output = crate::git_env::git_command(root)
        .args([
            "--literal-pathspecs",
            "ls-files",
            "-z",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
            "--no-empty-directory",
            "--",
        ])
        .args(packages)
        .output()
        .ok()?;
    output.status.success().then_some(output.stdout)
}

fn is_skipped_or_unsafe_ignored_path(relative: &Path) -> bool {
    relative.components().any(|part| {
        SKIPPED_IGNORED_DIRS
            .iter()
            .any(|dir| part.as_os_str() == *dir)
    }) || crate::repo_refs::validate_materialized_path(relative).is_err()
}

/// Fingerprint workspace links and Git-ignored outputs inside linked workspace
/// packages that a base snapshot shares with the checkout at `root`.
///
/// `root` is the resolved analysis root, and `node_modules_slots` holds
/// `(slot_relative, canonical_source)` pairs for the root and workspace
/// `node_modules` directories. Returns empty lists without running Git when no
/// `node_modules` directory links a workspace package.
pub fn fingerprint_ignored_outputs(
    root: &Path,
    node_modules_slots: &[(PathBuf, PathBuf)],
) -> (
    Vec<AuditWorkspaceLinkFingerprint>,
    Vec<AuditIgnoredPackageFingerprint>,
) {
    let mut links = Vec::new();
    for (slot_relative, source) in node_modules_slots {
        let slot = normalize_path_key(slot_relative);
        collect_workspace_links_in(&slot, source, root, &mut links);
    }
    links.sort_by(|left, right| {
        (&left.slot, &left.link, &left.target).cmp(&(&right.slot, &right.link, &right.target))
    });
    links.dedup();
    if links.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let mut linked: Vec<PathBuf> = links
        .iter()
        .map(|entry| PathBuf::from(&entry.target))
        .collect();
    linked.sort();
    linked.dedup();
    let scope = fallow_config::project_scope_base(root);
    let ignored =
        fingerprint_ignored_outputs_for_packages(root, &linked, &scope, MAX_IGNORED_OUTPUT_ENTRIES);
    (links, ignored)
}

fn fingerprint_ignored_outputs_for_packages(
    root: &Path,
    packages: &[PathBuf],
    scope: &Path,
    entry_limit: u64,
) -> Vec<AuditIgnoredPackageFingerprint> {
    let package_refs: Vec<&PathBuf> = packages.iter().collect();
    let Some(stdout) = git_ignored_paths(root, &package_refs) else {
        return Vec::new();
    };
    let mut by_package: FxHashMap<&Path, Vec<PathBuf>> = FxHashMap::default();
    for line in stdout.split(|byte| *byte == 0) {
        let Ok(line) = std::str::from_utf8(line) else {
            continue;
        };
        if line.is_empty() {
            continue;
        }
        let relative = PathBuf::from(line.trim_end_matches('/'));
        if is_skipped_or_unsafe_ignored_path(&relative) {
            continue;
        }
        if let Some(package) = packages
            .iter()
            .find(|package| relative.starts_with(package) && relative != **package)
        {
            by_package
                .entry(package.as_path())
                .or_default()
                .push(relative);
        }
    }

    let mut remaining_budget = entry_limit;
    let mut result = Vec::with_capacity(packages.len());
    for package in packages {
        let mut paths = by_package.remove(package.as_path()).unwrap_or_default();
        paths.sort_by_key(|path| normalize_path_key(path));
        paths.dedup();
        let mut walker = IgnoredOutputWalker::new(root, scope, &mut remaining_budget);
        for relative in &paths {
            walker.visit_top_level(relative);
            if walker.incomplete {
                break;
            }
        }
        let incomplete = walker.incomplete;
        result.push(AuditIgnoredPackageFingerprint {
            package: normalize_path_key(package),
            entry_count: walker.entry_count,
            digest: format!("{:016x}", walker.hasher.digest()),
            incomplete,
        });
        if incomplete {
            break;
        }
    }
    result
}

fn normalize_path_key(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

struct IgnoredOutputWalker<'a> {
    root: &'a Path,
    scope: &'a Path,
    hasher: Xxh3,
    entry_count: u64,
    remaining_budget: &'a mut u64,
    visited_dirs: FxHashSet<PathBuf>,
    incomplete: bool,
}

impl<'a> IgnoredOutputWalker<'a> {
    fn new(root: &'a Path, scope: &'a Path, remaining_budget: &'a mut u64) -> Self {
        Self {
            root,
            scope,
            hasher: Xxh3::new(),
            entry_count: 0,
            remaining_budget,
            visited_dirs: FxHashSet::default(),
            incomplete: false,
        }
    }

    fn take_budget(&mut self) -> bool {
        if *self.remaining_budget == 0 {
            self.incomplete = true;
            return false;
        }
        *self.remaining_budget -= 1;
        self.entry_count += 1;
        true
    }

    fn hash_bytes(&mut self, bytes: &[u8]) {
        let len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        self.hasher.update(&len.to_le_bytes());
        self.hasher.update(bytes);
    }

    fn hash_path(&mut self, path: &Path) {
        self.hash_bytes(normalize_path_key(path).as_bytes());
    }

    fn hash_source(&mut self, metadata: &fs::Metadata) {
        let source = SourceFingerprint::from_metadata(metadata);
        self.hasher.update(&source.mtime_ns.to_le_bytes());
        self.hasher.update(&source.ctime_ns.to_le_bytes());
        self.hasher.update(&source.file_size.to_le_bytes());
    }

    fn visit_top_level(&mut self, relative: &Path) {
        if self.incomplete {
            return;
        }
        let full = self.root.join(relative);
        let target = match dunce::canonicalize(&full) {
            Ok(target) => target,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
            Err(_) => {
                self.incomplete = true;
                return;
            }
        };
        if !target.starts_with(self.scope) {
            return;
        }
        let Ok(metadata) = fs::metadata(&target) else {
            self.incomplete = true;
            return;
        };
        if !self.take_budget() {
            return;
        }
        if metadata.is_dir() {
            self.hasher.update(b"D");
            self.hash_path(relative);
            self.hash_path(&target);
            if self.visited_dirs.insert(target.clone()) {
                self.walk_dir(relative, &target, 0);
            }
        } else {
            self.hash_leaf_entry(relative, &target, &metadata);
        }
    }

    #[expect(
        clippy::filetype_is_file,
        reason = "regular files are tagged separately from special files for cache-key fingerprinting"
    )]
    fn hash_leaf_entry(&mut self, relative: &Path, target: &Path, metadata: &fs::Metadata) {
        let tag = if metadata.file_type().is_file() {
            b"F"
        } else {
            b"O"
        };
        self.hasher.update(tag);
        self.hash_path(relative);
        self.hash_path(target);
        self.hash_source(metadata);
    }

    fn walk_dir(&mut self, relative: &Path, dir_path: &Path, depth: usize) {
        if self.incomplete {
            return;
        }
        if depth >= MAX_IGNORED_WALK_DEPTH {
            self.incomplete = true;
            return;
        }
        let Ok(entries) = fs::read_dir(dir_path) else {
            // A directory with execute-only permissions (0111) rejects listing
            // while still allowing direct file reads inside it.
            self.incomplete = true;
            return;
        };
        let mut children = Vec::new();
        for entry in entries {
            let Ok(entry) = entry else {
                self.incomplete = true;
                return;
            };
            if u64::try_from(children.len()).unwrap_or(u64::MAX) >= *self.remaining_budget {
                self.incomplete = true;
                return;
            }
            children.push(entry.file_name());
        }
        children.sort();
        for name in children {
            if self.incomplete {
                break;
            }
            self.visit_child(relative, dir_path, &name, depth);
        }
    }

    #[expect(
        clippy::filetype_is_file,
        reason = "regular files are tagged separately from special files for cache-key fingerprinting"
    )]
    fn visit_child(&mut self, parent_rel: &Path, parent_dir: &Path, name: &OsStr, depth: usize) {
        if !self.take_budget() {
            return;
        }
        let child_rel = parent_rel.join(name);
        let child_path = parent_dir.join(name);
        let Ok(metadata) = fs::symlink_metadata(&child_path) else {
            self.incomplete = true;
            return;
        };
        let file_type = metadata.file_type();
        if file_type.is_dir() {
            self.hasher.update(b"D");
            self.hash_path(&child_rel);
            if self.visited_dirs.insert(child_path.clone()) {
                self.walk_dir(&child_rel, &child_path, depth + 1);
            }
        } else if file_type.is_symlink() {
            self.visit_symlink(&child_rel, &child_path, parent_dir, &metadata, depth);
        } else {
            let tag = if file_type.is_file() { b"F" } else { b"O" };
            self.hasher.update(tag);
            self.hash_path(&child_rel);
            self.hash_source(&metadata);
        }
    }

    fn visit_symlink(
        &mut self,
        relative: &Path,
        path: &Path,
        parent_dir: &Path,
        link_metadata: &fs::Metadata,
        depth: usize,
    ) {
        self.hasher.update(b"L");
        self.hash_path(relative);
        self.hash_source(link_metadata);
        if let Ok(link_target) = fs::read_link(path) {
            self.hash_bytes(link_target.as_os_str().as_encoded_bytes());
        } else {
            self.incomplete = true;
            return;
        }
        let target = match dunce::canonicalize(path) {
            Ok(target) => target,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                self.hasher.update(b"X");
                return;
            }
            Err(_) => {
                self.incomplete = true;
                return;
            }
        };
        if !target.starts_with(self.scope) {
            self.hasher.update(b"X");
            return;
        }
        self.hasher.update(b"I");
        self.hash_path(&target);
        match fs::metadata(&target) {
            Ok(target_meta) if target_meta.is_dir() => {
                self.hasher.update(b"D");
                if !parent_dir.starts_with(&target) && self.visited_dirs.insert(target.clone()) {
                    self.walk_dir(relative, &target, depth + 1);
                }
            }
            Ok(target_meta) => {
                self.hasher.update(b"F");
                self.hash_source(&target_meta);
            }
            Err(_) => {
                self.incomplete = true;
            }
        }
    }
}

/// Create the link of `link` in the snapshot at `worktree`. A link of an
/// earlier run at the same path is replaced.
pub fn apply_ignored_output_link(worktree: &Path, link: &IgnoredOutputLink) -> bool {
    let destination = worktree.join(&link.relative);
    if let Ok(metadata) = fs::symlink_metadata(&destination)
        && crate::repo_refs::remove_symlink(&destination, &metadata).is_err()
    {
        return true;
    }
    symlink_entry(&link.target, &destination).is_ok()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_directory_without_a_workspace_link_keeps_its_single_link() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = dunce::canonicalize(temp.path()).unwrap();
        let worktree = root.join("snapshot");
        fs::create_dir_all(root.join("node_modules/.pnpm/dep@1/node_modules/dep")).unwrap();
        fs::create_dir_all(root.join("node_modules/@scope/real")).unwrap();
        std::os::unix::fs::symlink(
            ".pnpm/dep@1/node_modules/dep",
            root.join("node_modules/dep"),
        )
        .unwrap();
        fs::create_dir_all(&worktree).unwrap();

        assert_eq!(
            workspace_entries(
                &root.join("node_modules"),
                &root,
                &worktree,
                &FxHashSet::default(),
                &FxHashSet::default()
            ),
            None
        );
    }

    /// A workspace link points to the package of the snapshot. A workspace
    /// package that only the head has gets no entry, and a link to another
    /// directory that the snapshot does not have points to the checkout.
    #[test]
    fn a_workspace_link_points_to_the_package_of_the_snapshot() {
        let temp = tempfile::tempdir().expect("temp dir");
        let base = dunce::canonicalize(temp.path()).unwrap();
        let root = base.join("repo");
        let worktree = base.join("snapshot");
        let modules = root.join("node_modules");
        fs::create_dir_all(root.join("packages/sib")).unwrap();
        fs::create_dir_all(root.join("packages/new")).unwrap();
        fs::create_dir_all(root.join("tools/local")).unwrap();
        fs::create_dir_all(modules.join("dep")).unwrap();
        fs::create_dir_all(modules.join("@acme")).unwrap();
        fs::create_dir_all(worktree.join("packages/sib")).unwrap();
        std::os::unix::fs::symlink("../packages/sib", modules.join("sib")).unwrap();
        std::os::unix::fs::symlink("../../packages/sib", modules.join("@acme/sib")).unwrap();
        std::os::unix::fs::symlink("../../packages/new", modules.join("@acme/new")).unwrap();
        std::os::unix::fs::symlink("../packages/new", modules.join("new")).unwrap();
        std::os::unix::fs::symlink("../tools/local", modules.join("local")).unwrap();
        let packages: FxHashSet<PathBuf> = ["packages/sib", "packages/new"]
            .into_iter()
            .map(PathBuf::from)
            .collect();

        let mut plan =
            workspace_entries(&modules, &root, &worktree, &packages, &FxHashSet::default())
                .expect("a workspace link");
        plan.sort_by(|left, right| format!("{left:?}").cmp(&format!("{right:?}")));

        let link = |relative: &str, target: PathBuf| ManagedEntry::Link {
            relative: PathBuf::from(relative),
            target,
        };
        let mut expected = vec![
            ManagedEntry::Directory(PathBuf::from("@acme")),
            link("@acme/sib", worktree.join("packages/sib")),
            link("dep", modules.join("dep")),
            link("local", modules.join("local")),
            link("sib", worktree.join("packages/sib")),
        ];
        expected.sort_by(|left, right| format!("{left:?}").cmp(&format!("{right:?}")));
        assert_eq!(plan, expected);

        let destination = worktree.join("node_modules");
        create_managed_directory(&destination, &plan).unwrap();
        assert_eq!(
            fs::read_link(destination.join("@acme/sib")).unwrap(),
            worktree.join("packages/sib")
        );
        crate::base_worktree_context::remove_overlay_entry(&worktree, Path::new("node_modules"))
            .unwrap();
        assert!(fs::symlink_metadata(&destination).is_err());
        assert!(
            root.join("packages/sib").is_dir(),
            "cleanup keeps the checkout"
        );
    }

    #[test]
    fn a_tracked_link_in_the_snapshot_stops_an_ignored_output_link() {
        let temp = tempfile::tempdir().expect("temp dir");
        let worktree = temp.path().join("snapshot");
        fs::create_dir_all(worktree.join("packages/real/dist")).unwrap();
        fs::create_dir_all(temp.path().join("outside")).unwrap();
        fs::create_dir_all(worktree.join("packages/linked")).unwrap();
        std::os::unix::fs::symlink(
            temp.path().join("outside"),
            worktree.join("packages/linked/lib"),
        )
        .unwrap();

        assert!(real_directories(&worktree, Path::new("packages/real/dist")));
        assert!(!real_directories(
            &worktree,
            Path::new("packages/linked/lib")
        ));
        assert!(!real_directories(&worktree, Path::new("packages/missing")));
    }

    fn git(root: &Path, args: &[&str]) {
        let output = crate::git_fixture::fixture_git_command_with_identity(
            root,
            crate::git_fixture::FixtureIdentity::RepositoryConfig,
        )
        .args(args)
        .output()
        .expect("git command starts");
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn linked_workspace_fixture(parent: &Path) -> PathBuf {
        let repo = parent.join("repo");
        fs::create_dir_all(repo.join("packages/sib/dist")).unwrap();
        fs::create_dir_all(repo.join("packages/sib/src")).unwrap();
        fs::create_dir_all(repo.join("node_modules")).unwrap();
        fs::write(repo.join(".gitignore"), "node_modules\ndist\n.fallow\n").unwrap();
        fs::write(
            repo.join("package.json"),
            r#"{"name":"root","private":true,"workspaces":["packages/*"]}"#,
        )
        .unwrap();
        fs::write(
            repo.join("packages/sib/package.json"),
            r#"{"name":"sib","types":"dist/index.d.ts"}"#,
        )
        .unwrap();
        fs::write(
            repo.join("packages/sib/src/index.ts"),
            "export const value = 1;\n",
        )
        .unwrap();
        fs::write(
            repo.join("packages/sib/dist/index.d.ts"),
            "export declare function make(): number;\n",
        )
        .unwrap();
        std::os::unix::fs::symlink("../packages/sib", repo.join("node_modules/sib")).unwrap();
        git(&repo, &["init", "-b", "main"]);
        git(&repo, &["config", "user.name", "Test User"]);
        git(&repo, &["config", "user.email", "test@example.com"]);
        git(&repo, &["config", "commit.gpgsign", "false"]);
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "initial"]);
        dunce::canonicalize(repo).unwrap()
    }

    #[test]
    fn ignored_output_fingerprint_tracks_changes_and_stays_stable_without_them() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = linked_workspace_fixture(temp.path());
        let slots = vec![(PathBuf::from("node_modules"), root.join("node_modules"))];

        let (links, first) = fingerprint_ignored_outputs(&root, &slots);
        let (unchanged_links, unchanged) = fingerprint_ignored_outputs(&root, &slots);
        assert_eq!(links, unchanged_links);
        assert_eq!(first, unchanged);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].package, "packages/sib");
        assert!(!first[0].incomplete);

        // Editing an untracked non-ignored file must not change the fingerprint.
        fs::write(root.join("packages/sib/src/scratch.ts"), "export {};\n").unwrap();
        assert_eq!(first, fingerprint_ignored_outputs(&root, &slots).1);

        // Package-level skipped directories (`packages/sib/node_modules`) stay
        // out of the ignored-output fingerprint.
        fs::create_dir_all(root.join("packages/sib/node_modules/pkg")).unwrap();
        fs::write(
            root.join("packages/sib/node_modules/pkg/index.d.ts"),
            "export {};\n",
        )
        .unwrap();
        assert_eq!(first, fingerprint_ignored_outputs(&root, &slots).1);

        // A nested `node_modules` inside an already-linked ignored directory is
        // reachable through the `dist` symlink and must invalidate the key.
        fs::create_dir_all(root.join("packages/sib/dist/node_modules/dep")).unwrap();
        fs::write(
            root.join("packages/sib/dist/node_modules/dep/index.d.ts"),
            "export declare const n: number;\n",
        )
        .unwrap();
        let nested_dep = fingerprint_ignored_outputs(&root, &slots).1;
        assert_ne!(first, nested_dep);

        // Mutating an ignored build output changes the fingerprint.
        fs::write(
            root.join("packages/sib/dist/index.d.ts"),
            "export declare function make(): string | number;\n",
        )
        .unwrap();
        let mutated = fingerprint_ignored_outputs(&root, &slots).1;
        assert_ne!(nested_dep, mutated);

        // Adding and removing an ignored file both change the fingerprint.
        fs::write(
            root.join("packages/sib/dist/extra.d.ts"),
            "export declare const extra: number;\n",
        )
        .unwrap();
        let added = fingerprint_ignored_outputs(&root, &slots).1;
        assert_ne!(mutated, added);
        fs::remove_file(root.join("packages/sib/dist/extra.d.ts")).unwrap();
        assert_eq!(mutated, fingerprint_ignored_outputs(&root, &slots).1);
    }

    #[test]
    fn ignored_output_fingerprint_handles_symlink_cycles_ancestors_and_entry_cap() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = linked_workspace_fixture(temp.path());
        fs::write(
            root.join(".gitignore"),
            "node_modules\ndist\n.fallow\na-link\n",
        )
        .unwrap();
        fs::create_dir_all(root.join("packages/sib/dist/subdir")).unwrap();
        fs::write(
            root.join("packages/sib/dist/subdir/sub.d.ts"),
            "export {};\n",
        )
        .unwrap();
        // `a-link` sorts before `dist` and points to `dist/subdir`; walking
        // `a-link` must not mark `dist` as visited and skip `dist/index.d.ts`.
        std::os::unix::fs::symlink("dist/subdir", root.join("packages/sib/a-link")).unwrap();
        std::os::unix::fs::symlink("..", root.join("packages/sib/dist/loop")).unwrap();
        fs::write(root.join("packages/sib/dist/a.d.ts"), "export {};\n").unwrap();
        fs::write(root.join("packages/sib/dist/b.d.ts"), "export {};\n").unwrap();
        let slots = vec![(PathBuf::from("node_modules"), root.join("node_modules"))];

        let (_, first) = fingerprint_ignored_outputs(&root, &slots);
        let (_, second) = fingerprint_ignored_outputs(&root, &slots);
        assert_eq!(first, second, "symlink cycle traversal must stay stable");
        assert!(!first[0].incomplete);

        fs::write(
            root.join("packages/sib/dist/index.d.ts"),
            "export declare function make(): string | boolean;\n",
        )
        .unwrap();
        let (_, after_dist_edit) = fingerprint_ignored_outputs(&root, &slots);
        assert_ne!(
            first, after_dist_edit,
            "a-link pointing into dist/subdir must not suppress walking dist/index.d.ts"
        );

        let scope = fallow_config::project_scope_base(&root);
        let packages = vec![PathBuf::from("packages/sib")];
        let capped = fingerprint_ignored_outputs_for_packages(&root, &packages, &scope, 2);
        assert_eq!(capped.len(), 1);
        assert!(
            capped[0].incomplete,
            "exceeding entry cap must mark incomplete"
        );
    }

    #[test]
    fn ignored_output_fingerprint_marks_unreadable_directory_incomplete() {
        use std::os::unix::fs::PermissionsExt as _;

        if rustix::process::geteuid().as_raw() == 0 {
            return;
        }
        let temp = tempfile::tempdir().expect("temp dir");
        let root = linked_workspace_fixture(temp.path());
        let types_dir = root.join("packages/sib/dist/types");
        fs::create_dir_all(&types_dir).unwrap();
        fs::write(
            types_dir.join("index.d.ts"),
            "export declare const hidden: number;\n",
        )
        .unwrap();
        fs::set_permissions(&types_dir, fs::Permissions::from_mode(0o111)).unwrap();

        let slots = vec![(PathBuf::from("node_modules"), root.join("node_modules"))];
        let (_, ignored) = fingerprint_ignored_outputs(&root, &slots);
        fs::set_permissions(&types_dir, fs::Permissions::from_mode(0o755)).unwrap();

        assert_eq!(ignored.len(), 1);
        assert!(
            ignored[0].incomplete,
            "execute-only unreadable directory must disable cache reuse"
        );
    }

    #[test]
    fn workspace_links_fingerprint_detects_swapped_scoped_targets() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = linked_workspace_fixture(temp.path());
        fs::create_dir_all(root.join("packages/alt/dist")).unwrap();
        fs::write(
            root.join("packages/alt/package.json"),
            r#"{"name":"alt","types":"dist/index.d.ts"}"#,
        )
        .unwrap();
        fs::write(
            root.join("packages/alt/dist/index.d.ts"),
            "export declare function make(): string;\n",
        )
        .unwrap();
        let scope_dir = root.join("node_modules/@acme");
        fs::create_dir_all(&scope_dir).unwrap();
        std::os::unix::fs::symlink("../../packages/sib", scope_dir.join("a")).unwrap();
        std::os::unix::fs::symlink("../../packages/alt", scope_dir.join("b")).unwrap();
        let slots = vec![(PathBuf::from("node_modules"), root.join("node_modules"))];

        let (before_links, before_ignored) = fingerprint_ignored_outputs(&root, &slots);
        fs::remove_file(scope_dir.join("a")).unwrap();
        fs::remove_file(scope_dir.join("b")).unwrap();
        std::os::unix::fs::symlink("../../packages/alt", scope_dir.join("a")).unwrap();
        std::os::unix::fs::symlink("../../packages/sib", scope_dir.join("b")).unwrap();
        let (after_links, after_ignored) = fingerprint_ignored_outputs(&root, &slots);

        assert_eq!(before_ignored, after_ignored);
        assert_ne!(
            before_links, after_links,
            "swapping @acme/a and @acme/b targets must change workspace_links"
        );
    }
}
