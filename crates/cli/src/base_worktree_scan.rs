//! Temp-dir scans of the cache sweep: the enumeration of cache entries, and
//! the marker file that limits the per-audit scans to one per interval.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use fallow_engine::repo_refs::{REUSABLE_CACHE_DIR_SUFFIX, parse_worktree_gitdir};
use rustc_hash::FxHashSet;

use super::{
    REUSABLE_LAST_USED_SUFFIX, REUSABLE_LOCK_SUFFIX, REUSABLE_OVERLAYS_SUFFIX, REUSABLE_SHA_SUFFIX,
    REUSABLE_SIZE_SUFFIX, open_or_create_owned_sidecar, sidecar_metadata_is_trusted,
};

/// Minimum time between two temp-dir scans of the per-audit sweep.
///
/// The scans visit every `fallow-audit-base-cache-*` entry in the temp dir.
/// On a long-lived host the entries of deleted repos stay until they age out,
/// and tens of thousands of them make each audit pay seconds of IO. The
/// requested root's own entry is swept on every audit; the scans run at most
/// once per interval. `fallow audit-cache prune` always scans.
const FULL_SWEEP_INTERVAL: Duration = Duration::from_hours(1);

/// Which candidates a cache sweep visits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SweepScope {
    /// Every pass, including the temp-dir scans for legacy SHA-suffixed and
    /// cross-repo entries.
    All,
    /// Only the passes that need no temp-dir scan: the requested root's own
    /// entry and the git-registered legacy entries of this repo.
    OwnedOnly,
}

/// Path of the marker whose mtime records the last full per-audit sweep of
/// `scan_root`. The name carries the effective uid, so users that share a
/// temp dir each keep their own interval.
pub fn full_sweep_marker_path(scan_root: &Path) -> PathBuf {
    #[cfg(unix)]
    let name = format!(
        "fallow-audit-cache-sweep-{}.stamp",
        rustix::process::geteuid().as_raw()
    );
    #[cfg(not(unix))]
    let name = String::from("fallow-audit-cache-sweep.stamp");
    scan_root.join(name)
}

/// Decide the scope of a per-audit sweep and claim the interval.
///
/// Returns [`SweepScope::OwnedOnly`] only when a trusted marker shows a full
/// sweep less than [`FULL_SWEEP_INTERVAL`] ago. Every other state (no marker,
/// an old marker, a marker from the future, a marker of another user) gives
/// [`SweepScope::All`] and stamps the marker before the sweep starts, so
/// concurrent audits do not all scan. A marker that cannot be written never
/// stops the sweep.
pub(super) fn claim_full_sweep(scan_root: &Path, now: SystemTime) -> SweepScope {
    let marker = full_sweep_marker_path(scan_root);
    let recent = std::fs::symlink_metadata(&marker)
        .ok()
        .filter(sidecar_metadata_is_trusted)
        .and_then(|metadata| metadata.modified().ok())
        .and_then(|stamped| now.duration_since(stamped).ok())
        .is_some_and(|elapsed| elapsed < FULL_SWEEP_INTERVAL);
    if recent {
        return SweepScope::OwnedOnly;
    }
    if let Err(err) = open_or_create_owned_sidecar(&marker).and_then(|file| file.set_modified(now))
    {
        tracing::debug!(
            path = %marker.display(),
            error = %err,
            "failed to stamp the audit cache sweep marker; the next audit scans again",
        );
    }
    SweepScope::All
}

const GLOBAL_CACHE_PREFIX: &str = "fallow-audit-base-cache-";

/// Parsed naming shape of a reusable audit base-snapshot cache directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReusableCacheName<'a> {
    /// Current shared format: `<common16>-scope-<scope16>`.
    Scope { repo_hash: &'a str },
    /// Pre-upgrade per-worktree format: `<toplevel16>-root-<root16>`.
    RootOwned { repo_hash: &'a str },
    /// Legacy SHA-keyed format: `<toplevel16>-<sha16>`.
    LegacySha { repo_hash: &'a str },
}

fn parse_reusable_cache_name(path: &Path) -> Option<ReusableCacheName<'_>> {
    let name = path.file_name()?.to_str()?;
    let suffix = name.strip_prefix(GLOBAL_CACHE_PREFIX)?;
    parse_reusable_cache_suffix(suffix)
}

fn parse_reusable_cache_suffix(suffix: &str) -> Option<ReusableCacheName<'_>> {
    fn is_hex16(part: &str) -> bool {
        part.len() == 16 && part.bytes().all(|byte| byte.is_ascii_hexdigit())
    }
    if let Some((repo_hash, scope_hash)) = suffix.split_once("-scope-") {
        return (is_hex16(repo_hash) && is_hex16(scope_hash))
            .then_some(ReusableCacheName::Scope { repo_hash });
    }
    if let Some((repo_hash, root_hash)) = suffix.split_once("-root-") {
        return (is_hex16(repo_hash) && is_hex16(root_hash))
            .then_some(ReusableCacheName::RootOwned { repo_hash });
    }
    let (repo_hash, sha_prefix) = suffix.split_once('-')?;
    (is_hex16(repo_hash) && is_hex16(sha_prefix))
        .then_some(ReusableCacheName::LegacySha { repo_hash })
}

/// Enumerate every reusable cache entry in the temp dir, regardless of repo
/// hash, for the cross-repo GC pass. Only names matching the three shapes
/// fallow has ever minted are accepted: `<repo16>-<sha16>` (legacy),
/// `<repo16>-root-<root16>` (pre-upgrade), and `<common16>-scope-<scope16>`
/// (current). Sidecar entries fold back to their owning cache path like the
/// repo-scoped scan.
pub(super) fn scan_all_reusable_cache_paths(scan_root: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(scan_root) else {
        return Vec::new();
    };
    let mut seen: FxHashSet<PathBuf> = FxHashSet::default();
    let mut paths = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let cache_name = strip_cache_sidecar_suffix(name);
        let Some(hash_suffix) = cache_name.strip_prefix(GLOBAL_CACHE_PREFIX) else {
            continue;
        };
        if !cache_hash_suffix_is_valid(hash_suffix) {
            continue;
        }
        let path = scan_root.join(cache_name);
        if seen.insert(path.clone()) {
            paths.push(path);
        }
    }
    paths
}

fn cache_hash_suffix_is_valid(suffix: &str) -> bool {
    parse_reusable_cache_suffix(suffix).is_some()
}

/// Collect the 16-hex canonical toplevel hashes of every live Git worktree
/// sharing `repo_root`'s common repository, so pre-upgrade `<toplevel16>-root-*`
/// and `<toplevel16>-<sha16>` entries from sibling worktrees can be reclaimed
/// under this repository's sweep.
fn same_repo_toplevel_hashes(repo_root: &Path) -> FxHashSet<String> {
    let mut hashes = FxHashSet::default();
    if let Some(toplevel) = super::git_toplevel(repo_root) {
        hashes.insert(format!("{:016x}", super::canonical_root_hash(&toplevel)));
    }
    if let Some(output) = super::git_stdout(repo_root, &["worktree", "list", "--porcelain"]) {
        for line in output.lines() {
            let Some(wt) = line.strip_prefix("worktree ") else {
                continue;
            };
            let path = Path::new(wt);
            if !super::is_reusable_audit_worktree_path(path) {
                hashes.insert(format!("{:016x}", super::canonical_root_hash(path)));
            }
        }
    }
    hashes
}

/// Return whether `owner` lies inside a Git worktree whose common Git
/// directory resolves to `repo_common_dir`, using bounded filesystem reads only.
///
/// Stops at the nearest ancestor containing any `.git` entry so a broken or
/// symlinked inner `.git` never walks upward into an unrelated outer repository.
#[expect(
    clippy::filetype_is_file,
    reason = "a Git worktree backlink `.git` must be a regular file, not a symlink or special file"
)]
pub(super) fn owner_belongs_to_common_dir(owner: &Path, repo_common_dir: &Path) -> bool {
    const GIT_FILE_MAX_BYTES: u64 = 64 * 1024;

    let Some(top) = owner
        .ancestors()
        .find(|ancestor| ancestor.join(".git").symlink_metadata().is_ok())
    else {
        return false;
    };
    let dotgit = top.join(".git");
    let Ok(meta) = std::fs::symlink_metadata(&dotgit) else {
        return false;
    };
    let common = if meta.file_type().is_dir() {
        dunce::canonicalize(&dotgit).ok()
    } else if meta.file_type().is_file() {
        let Ok(text) =
            fallow_types::read_guard::read_to_string_bounded(&dotgit, GIT_FILE_MAX_BYTES)
        else {
            return false;
        };
        let Some(gitdir) = parse_worktree_gitdir(&text) else {
            return false;
        };
        let resolved_gitdir = if gitdir.is_absolute() {
            gitdir
        } else {
            top.join(gitdir)
        };
        let commondir_path = resolved_gitdir.join("commondir");
        match fallow_types::read_guard::read_to_string_bounded(&commondir_path, GIT_FILE_MAX_BYTES)
        {
            Ok(common_rel) => {
                let trimmed = common_rel.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    dunce::canonicalize(resolved_gitdir.join(trimmed)).ok()
                }
            }
            Err(error) if error.is_not_found() => dunce::canonicalize(resolved_gitdir).ok(),
            Err(_) => None,
        }
    } else {
        None
    };
    common.as_deref() == Some(repo_common_dir)
}

/// Classifies scanned reusable cache entries relative to one repository's
/// `git_common_dir` and live worktree toplevels.
pub(super) struct SameRepoScopeMatcher {
    common_dir: Option<PathBuf>,
    common_hash_hex: Option<String>,
    toplevel_hashes: FxHashSet<String>,
}

impl SameRepoScopeMatcher {
    pub(super) fn new(repo_root: &Path) -> Self {
        let common_dir = super::git_common_dir(repo_root);
        let common_hash_hex = common_dir
            .as_deref()
            .map(|dir| format!("{:016x}", super::canonical_root_hash(dir)));
        let toplevel_hashes = same_repo_toplevel_hashes(repo_root);
        Self {
            common_dir,
            common_hash_hex,
            toplevel_hashes,
        }
    }

    pub(super) fn is_same_repo_scope(&self, path: &Path) -> bool {
        matches!(
            parse_reusable_cache_name(path),
            Some(ReusableCacheName::Scope { repo_hash })
                if self.common_hash_hex.as_deref() == Some(repo_hash)
        )
    }

    pub(super) fn is_same_repo_legacy(&self, path: &Path) -> bool {
        match parse_reusable_cache_name(path) {
            Some(
                ReusableCacheName::RootOwned { repo_hash }
                | ReusableCacheName::LegacySha { repo_hash },
            ) => {
                self.toplevel_hashes.contains(repo_hash)
                    || self.common_dir.as_deref().is_some_and(|common| {
                        super::read_last_used_owner(path)
                            .is_some_and(|owner| owner_belongs_to_common_dir(&owner, common))
                    })
            }
            _ => false,
        }
    }
}

pub(super) fn scan_cache_paths_with_hex_suffix(prefix: &str, scan_root: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(scan_root) else {
        return Vec::new();
    };
    let mut seen: FxHashSet<PathBuf> = FxHashSet::default();
    let mut paths = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let cache_name = strip_cache_sidecar_suffix(name);
        let Some(hash_suffix) = cache_name.strip_prefix(prefix) else {
            continue;
        };
        if hash_suffix.len() != 16 || !hash_suffix.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            continue;
        }
        let path = scan_root.join(cache_name);
        if seen.insert(path.clone()) {
            paths.push(path);
        }
    }
    paths
}

/// Strip a known reusable-cache sidecar suffix so a sidecar entry maps to its
/// owning cache directory name. Cache dir names end in a hex SHA prefix and
/// never contain these suffixes, so the mapping is unambiguous.
fn strip_cache_sidecar_suffix(name: &str) -> &str {
    for suffix in [
        REUSABLE_LAST_USED_SUFFIX,
        REUSABLE_SHA_SUFFIX,
        REUSABLE_LOCK_SUFFIX,
        REUSABLE_OVERLAYS_SUFFIX,
        REUSABLE_SIZE_SUFFIX,
        REUSABLE_CACHE_DIR_SUFFIX,
    ] {
        if let Some(stripped) = name.strip_suffix(suffix) {
            return stripped;
        }
    }
    name
}

/// Recursive byte count of the regular files under `root`.
///
/// A plain walk that does not honor `.gitignore` inside the snapshot so
/// `node_modules` is included. On Unix, each directory is opened with
/// `O_DIRECTORY | O_NOFOLLOW` and file sizes are read with `statat`, so open
/// file descriptors stay bounded by tree depth instead of breadth and symlink
/// swaps cannot redirect the walk. Returns `None` when `root` itself is
/// absent, a symlink, or unreadable, or when descriptor exhaustion makes the
/// scan incomplete.
#[cfg(unix)]
pub(super) fn directory_size_bytes(root: &Path) -> Option<u64> {
    use std::ffi::CString;

    use rustix::fs::{Dir, Mode, OFlags, open, openat};
    use rustix::io::Errno;

    let root_fd = open(
        root,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        Mode::empty(),
    )
    .ok()?;
    let mut root_dir = Dir::new(root_fd).ok()?;
    let mut total: u64 = 0;
    let mut stack: Vec<(Dir, Vec<CString>)> = Vec::new();
    let root_subdirs = scan_dir_size(&mut root_dir, &mut total)?;
    if !root_subdirs.is_empty() {
        stack.push((root_dir, root_subdirs));
    }
    while let Some(frame) = stack.last_mut() {
        let Some(name) = frame.1.pop() else {
            stack.pop();
            continue;
        };
        let parent_fd = frame.0.fd().ok()?;
        let child_fd = match openat(
            parent_fd,
            &name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::empty(),
        ) {
            Ok(fd) => fd,
            Err(Errno::MFILE | Errno::NFILE) => return None,
            Err(_) => continue,
        };
        let mut child_dir = match Dir::new(child_fd) {
            Ok(dir) => dir,
            Err(Errno::MFILE | Errno::NFILE) => return None,
            Err(_) => continue,
        };
        let child_subdirs = scan_dir_size(&mut child_dir, &mut total)?;
        if !child_subdirs.is_empty() {
            stack.push((child_dir, child_subdirs));
        }
    }
    Some(total)
}

#[cfg(unix)]
fn scan_dir_size(dir: &mut rustix::fs::Dir, total: &mut u64) -> Option<Vec<std::ffi::CString>> {
    use rustix::fs::{AtFlags, FileType, statat};

    let mut subdirs = Vec::new();
    while let Some(entry_result) = dir.next() {
        let Ok(entry) = entry_result else {
            continue;
        };
        let name = entry.file_name();
        if name.to_bytes() == b"." || name.to_bytes() == b".." {
            continue;
        }
        match entry.file_type() {
            FileType::Directory => {
                subdirs.push(name.to_owned());
            }
            FileType::RegularFile => {
                let dir_fd = dir.fd().ok()?;
                if let Ok(stat) = statat(dir_fd, name, AtFlags::SYMLINK_NOFOLLOW)
                    && FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile
                {
                    *total = total.saturating_add(u64::try_from(stat.st_size).unwrap_or(0));
                }
            }
            FileType::Unknown => {
                let dir_fd = dir.fd().ok()?;
                if let Ok(stat) = statat(dir_fd, name, AtFlags::SYMLINK_NOFOLLOW) {
                    match FileType::from_raw_mode(stat.st_mode) {
                        FileType::Directory => subdirs.push(name.to_owned()),
                        FileType::RegularFile => {
                            *total = total.saturating_add(u64::try_from(stat.st_size).unwrap_or(0));
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    Some(subdirs)
}

/// Recursive byte count of the regular files under `root`.
///
/// Uses an explicit path stack so at most one `ReadDir` handle stays open at
/// a time, and skips symlinks and Windows reparse points. Returns `None` when
/// `root` itself is absent, a reparse point, or unreadable.
#[cfg(not(unix))]
pub(super) fn directory_size_bytes(root: &Path) -> Option<u64> {
    if !is_real_dir(root) {
        return None;
    }
    let root_entries = std::fs::read_dir(root).ok()?;
    let mut total: u64 = 0;
    let mut stack: Vec<PathBuf> = Vec::new();
    collect_dir_size_entries(root_entries, &mut stack, &mut total);
    while let Some(dir) = stack.pop() {
        if let Ok(entries) = std::fs::read_dir(&dir) {
            collect_dir_size_entries(entries, &mut stack, &mut total);
        }
    }
    Some(total)
}

#[cfg(not(unix))]
#[expect(
    clippy::filetype_is_file,
    reason = "regular-file sizing intentionally skips symlinks, directories, and special files"
)]
fn collect_dir_size_entries(entries: std::fs::ReadDir, stack: &mut Vec<PathBuf>, total: &mut u64) {
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            let child = entry.path();
            if is_real_dir(&child) {
                stack.push(child);
            }
        } else if file_type.is_file()
            && let Ok(metadata) = entry.metadata()
        {
            *total = total.saturating_add(metadata.len());
        }
    }
}

/// True when `path` is a real directory, not a symlink or Windows reparse point.
#[cfg(not(unix))]
fn is_real_dir(path: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        meta.file_type().is_dir() && (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0)
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_dir()
    }
}

/// Maximum number of top-level subdirectories kept open simultaneously while
/// sharding second-level entries for parallel removal.
#[cfg(unix)]
const MAX_SHARDED_LEVEL1_DIRS: usize = 32;

#[cfg(unix)]
type RemovalWorkItem = (std::sync::Arc<rustix::fd::OwnedFd>, std::ffi::CString, bool);

/// Queue second-level children of a top-level subdirectory onto `work`.
#[cfg(unix)]
fn collect_level2_removal_work(
    child_fd: &std::sync::Arc<rustix::fd::OwnedFd>,
    work: &mut Vec<RemovalWorkItem>,
) {
    use rustix::fs::Dir;

    let Ok(sub) = Dir::read_from(&**child_fd) else {
        return;
    };
    for sub_entry in sub.flatten() {
        let sub_name = sub_entry.file_name();
        if sub_name.to_bytes() == b"." || sub_name.to_bytes() == b".." {
            continue;
        }
        let sub_name_owned = sub_name.to_owned();
        let sub_is_dir = entry_is_dir_at(&**child_fd, &sub_name_owned, sub_entry.file_type());
        work.push((std::sync::Arc::clone(child_fd), sub_name_owned, sub_is_dir));
    }
}

/// Remove a temporary worktree directory in parallel across its top-level and
/// second-level entries without following symlinks or directory junctions.
#[cfg(unix)]
pub(super) fn remove_dir_all_parallel(path: &Path) {
    use std::ffi::CString;
    use std::sync::Arc;

    use rayon::prelude::*;
    use rustix::fs::{AtFlags, Dir, Mode, OFlags, open, openat, unlinkat};

    let Ok(root_fd) = open(
        path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        Mode::empty(),
    ) else {
        let _ = std::fs::remove_file(path).or_else(|_| std::fs::remove_dir(path));
        return;
    };
    let root_fd = Arc::new(root_fd);
    let mut work: Vec<RemovalWorkItem> = Vec::new();
    let mut level1_dirs: Vec<(CString, Arc<rustix::fd::OwnedFd>)> = Vec::new();

    if let Ok(dir) = Dir::read_from(&*root_fd) {
        for entry in dir.flatten() {
            let name = entry.file_name();
            if name.to_bytes() == b"." || name.to_bytes() == b".." {
                continue;
            }
            let name_owned = name.to_owned();
            let is_dir = entry_is_dir_at(&root_fd, &name_owned, entry.file_type());
            if is_dir
                && level1_dirs.len() < MAX_SHARDED_LEVEL1_DIRS
                && let Ok(child_fd) = openat(
                    &*root_fd,
                    &name_owned,
                    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
                    Mode::empty(),
                )
            {
                let child_fd = Arc::new(child_fd);
                collect_level2_removal_work(&child_fd, &mut work);
                level1_dirs.push((name_owned, child_fd));
            } else {
                work.push((Arc::clone(&root_fd), name_owned, is_dir));
            }
        }
    }

    if work.len() > 1 {
        work.into_par_iter().for_each(|(parent_fd, name, is_dir)| {
            remove_entry_at(&parent_fd, &name, is_dir);
        });
    } else {
        for (parent_fd, name, is_dir) in work {
            remove_entry_at(&parent_fd, &name, is_dir);
        }
    }
    for (name, child_fd) in level1_dirs {
        drop(child_fd);
        let _ = unlinkat(&*root_fd, &name, AtFlags::REMOVEDIR);
    }
    drop(root_fd);
    if std::fs::remove_dir(path).is_err()
        && std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_dir())
    {
        // Backstop for entries left behind by descriptor pressure or concurrent
        // writes. `std::fs::remove_dir_all` does not follow symlinks on Unix.
        let _ = std::fs::remove_dir_all(path);
    }
}

#[cfg(unix)]
fn entry_is_dir_at<Fd: rustix::fd::AsFd>(
    parent_fd: Fd,
    name: &std::ffi::CStr,
    file_type: rustix::fs::FileType,
) -> bool {
    use rustix::fs::{AtFlags, FileType, statat};

    match file_type {
        FileType::Directory => true,
        FileType::Unknown => statat(parent_fd, name, AtFlags::SYMLINK_NOFOLLOW)
            .is_ok_and(|stat| FileType::from_raw_mode(stat.st_mode) == FileType::Directory),
        _ => false,
    }
}

#[cfg(unix)]
fn remove_entry_at(parent_fd: &rustix::fd::OwnedFd, name: &std::ffi::CStr, is_dir: bool) {
    use std::ffi::CString;

    use rustix::fs::{AtFlags, Dir, Mode, OFlags, openat, unlinkat};

    if !is_dir {
        let _ = unlinkat(parent_fd, name, AtFlags::empty());
        return;
    }
    let Ok(dir_fd) = openat(
        parent_fd,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        Mode::empty(),
    ) else {
        // The entry is no longer a real directory (for example a symlink swap
        // or a file): unlink the entry itself without following symlinks.
        let _ = unlinkat(parent_fd, name, AtFlags::empty());
        return;
    };
    let Ok(mut root_dir) = Dir::new(dir_fd) else {
        return;
    };

    // Depth-first removal with openat and unlinkat keeps open file descriptors
    // bounded by depth and never follows symlinks inside the tree.
    let mut stack: Vec<(Dir, Vec<CString>, Option<CString>)> = Vec::new();
    let subdirs = unlink_files_and_collect_subdirs(&mut root_dir);
    stack.push((root_dir, subdirs, None));

    while let Some((current_dir, subdirs, dir_name)) = stack.last_mut() {
        if let Some(child_name) = subdirs.pop() {
            let Ok(current_fd) = current_dir.fd() else {
                stack.pop();
                continue;
            };
            if let Ok(child_fd) = openat(
                current_fd,
                &child_name,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
                Mode::empty(),
            ) && let Ok(mut child_dir) = Dir::new(child_fd)
            {
                let child_subdirs = unlink_files_and_collect_subdirs(&mut child_dir);
                stack.push((child_dir, child_subdirs, Some(child_name)));
            } else {
                let _ = unlinkat(current_fd, &child_name, AtFlags::empty());
            }
            continue;
        }
        let finished_name = dir_name.take();
        stack.pop();
        if let (Some(finished_name), Some((parent_dir, _, _))) = (finished_name, stack.last())
            && let Ok(parent_fd) = parent_dir.fd()
        {
            let _ = unlinkat(parent_fd, &finished_name, AtFlags::REMOVEDIR);
        }
    }
    let _ = unlinkat(parent_fd, name, AtFlags::REMOVEDIR);
}

#[cfg(unix)]
fn unlink_files_and_collect_subdirs(dir: &mut rustix::fs::Dir) -> Vec<std::ffi::CString> {
    use rustix::fs::{AtFlags, unlinkat};

    let mut subdirs = Vec::new();
    while let Some(entry_result) = dir.next() {
        let Ok(entry) = entry_result else {
            continue;
        };
        let name = entry.file_name();
        if name.to_bytes() == b"." || name.to_bytes() == b".." {
            continue;
        }
        let name_owned = name.to_owned();
        let Ok(dir_fd) = dir.fd() else {
            return subdirs;
        };
        if entry_is_dir_at(dir_fd, &name_owned, entry.file_type()) {
            subdirs.push(name_owned);
        } else {
            let _ = unlinkat(dir_fd, &name_owned, AtFlags::empty());
        }
    }
    subdirs
}

/// Remove a temporary worktree directory in parallel across its top-level and
/// second-level entries without following symlinks or directory junctions.
#[cfg(not(unix))]
pub(super) fn remove_dir_all_parallel(path: &Path) {
    use rayon::prelude::*;

    if !is_real_dir(path) {
        let _ = std::fs::remove_file(path).or_else(|_| std::fs::remove_dir(path));
        return;
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        let _ = std::fs::remove_dir_all(path);
        return;
    };
    let mut work: Vec<PathBuf> = Vec::new();
    for entry in entries.flatten() {
        let entry_path = entry.path();
        if is_real_dir(&entry_path)
            && let Ok(children) = std::fs::read_dir(&entry_path)
        {
            for child in children.flatten() {
                work.push(child.path());
            }
        } else {
            work.push(entry_path);
        }
    }
    if work.len() > 1 {
        work.into_par_iter().for_each(|target| {
            if is_real_dir(&target) {
                let _ = std::fs::remove_dir_all(&target);
            } else {
                let _ = std::fs::remove_file(&target).or_else(|_| std::fs::remove_dir(&target));
            }
        });
    }
    let _ = std::fs::remove_dir_all(path);
}

#[cfg(all(test, unix))]
mod parallel_remove_tests {
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn remove_dir_all_parallel_does_not_follow_symlinks() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let external = tmp.path().join("external");
        std::fs::create_dir_all(&external).expect("create external");
        let sentinel = external.join("keep.txt");
        std::fs::write(&sentinel, "do not delete").expect("write sentinel");

        let worktree = tmp.path().join("worktree");
        let nested = worktree.join("packages/app");
        std::fs::create_dir_all(&nested).expect("create nested");
        std::fs::write(nested.join("index.ts"), "export const a = 1;").expect("write file");
        symlink(&external, worktree.join("node_modules")).expect("top-level symlink");
        symlink(&external, nested.join("node_modules")).expect("nested symlink");

        remove_dir_all_parallel(&worktree);

        assert!(!worktree.exists(), "worktree directory should be removed");
        assert!(
            sentinel.exists(),
            "symlinked external directory contents must remain intact"
        );
    }

    #[test]
    fn remove_dir_all_parallel_does_not_traverse_symlinked_root() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let external = tmp.path().join("external");
        std::fs::create_dir_all(&external).expect("create external");
        let sentinel = external.join("keep.txt");
        std::fs::write(&sentinel, "do not delete").expect("write sentinel");

        let link_root = tmp.path().join("link-root");
        symlink(&external, &link_root).expect("root symlink");

        remove_dir_all_parallel(&link_root);

        assert!(
            !link_root.exists(),
            "root symlink itself should be unlinked"
        );
        assert!(
            sentinel.exists(),
            "target of symlinked root must remain intact"
        );
    }

    #[test]
    fn remove_dir_all_parallel_handles_more_than_sharded_level1_limit() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let worktree = tmp.path().join("wide-worktree");
        for i in 0..(MAX_SHARDED_LEVEL1_DIRS + 8) {
            let dir = worktree.join(format!("dir-{i:02}/nested"));
            std::fs::create_dir_all(&dir).expect("create nested dir");
            std::fs::write(dir.join("file.txt"), "payload").expect("write file");
        }

        remove_dir_all_parallel(&worktree);

        assert!(
            !worktree.exists(),
            "wide worktree exceeding level-1 shard cap must be removed completely"
        );
    }
}
