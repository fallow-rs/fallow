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

use rustc_hash::FxHashSet;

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
/// analysis root of the checkout, and `worktree` is the analysis root of the
/// snapshot.
///
/// The result is `None` when no entry is a workspace link. The snapshot then
/// links the whole directory, as before.
pub fn workspace_entries(source: &Path, root: &Path, worktree: &Path) -> Option<Vec<ManagedEntry>> {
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
                .map(|child| workspace_target(&child.path(), root, worktree))
                .collect();
            if targets.iter().all(Option::is_none) {
                plan.push(ManagedEntry::Link {
                    relative: name,
                    target: path,
                });
                continue;
            }
            found = true;
            plan.push(ManagedEntry::Directory(name.clone()));
            for (child, target) in children.iter().zip(targets) {
                plan.push(ManagedEntry::Link {
                    relative: name.join(child.file_name()),
                    target: target.unwrap_or_else(|| child.path()),
                });
            }
            continue;
        }
        let target = file_type
            .is_symlink()
            .then(|| workspace_target(&path, root, worktree))
            .flatten();
        found |= target.is_some();
        plan.push(ManagedEntry::Link {
            relative: name,
            target: target.unwrap_or(path),
        });
    }
    found.then_some(plan)
}

fn is_scope(name: &OsStr) -> bool {
    name.to_str().is_some_and(|name| name.starts_with('@'))
}

/// The directory of the snapshot that stands for the target of the link
/// `entry`, when that target is a directory of the analysis root outside
/// each `node_modules` directory and the snapshot has it.
///
/// A link whose text leaves the analysis root, or points into a
/// `node_modules` directory, such as a pnpm link into `.pnpm`, is not
/// resolved. So a directory without a workspace link costs one `readlink`
/// for each link.
fn workspace_target(entry: &Path, root: &Path, worktree: &Path) -> Option<PathBuf> {
    let text = fs::read_link(entry).ok()?;
    let lexical = normalize(&entry.parent()?.join(text));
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
    let target = worktree.join(relative);
    fs::symlink_metadata(&target)
        .is_ok_and(|metadata| metadata.file_type().is_dir())
        .then_some(target)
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
/// of `entries`. The marker lets cleanup remove the directory.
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
}

/// The paths that Git ignores in the workspace packages `packages` of the
/// checkout at `root`, and that the snapshot at `worktree` does not have.
///
/// `root` is the resolved analysis root, and each package is a non-empty
/// path relative to it. The caller names only the packages that a workspace
/// link of a managed directory points to, so a checkout without such a link
/// runs no Git process. A path is left out when the snapshot does not have its package, when
/// it is below a skipped directory, or when its resolved path is outside
/// `scope`, the read scope base of the checkout. A link of an earlier run
/// stays in the result when `previous` names it, so the caller replaces it.
pub fn ignored_output_links(
    root: &Path,
    worktree: &Path,
    packages: &[PathBuf],
    scope: &Path,
    previous: &FxHashSet<&Path>,
) -> Vec<IgnoredOutputLink> {
    let packages: Vec<&PathBuf> = packages
        .iter()
        .filter(|package| real_directories(worktree, package))
        .collect();
    if packages.is_empty() {
        return Vec::new();
    }
    let Ok(output) = crate::git_env::git_command(root)
        .args([
            "ls-files",
            "-z",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
            "--no-empty-directory",
            "--",
        ])
        .args(&packages)
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    output
        .stdout
        .split(|byte| *byte == 0)
        .filter_map(|line| std::str::from_utf8(line).ok())
        .map(|line| PathBuf::from(line.trim_end_matches('/')))
        .filter(|relative| {
            !relative.components().any(|part| {
                SKIPPED_IGNORED_DIRS
                    .iter()
                    .any(|dir| part.as_os_str() == *dir)
            })
        })
        .filter_map(|relative| {
            let package = packages
                .iter()
                .find(|package| relative.starts_with(package) && relative != ***package)?;
            crate::repo_refs::validate_materialized_path(&relative).ok()?;
            let parent = relative.parent()?;
            if parent != package.as_path() && !real_directories(worktree, parent) {
                return None;
            }
            match fs::symlink_metadata(worktree.join(&relative)) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Ok(metadata)
                    if metadata.file_type().is_symlink()
                        && previous.contains(relative.as_path()) => {}
                _ => return None,
            }
            let target = dunce::canonicalize(root.join(&relative)).ok()?;
            target
                .starts_with(scope)
                .then_some(IgnoredOutputLink { relative, target })
        })
        .collect()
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
            workspace_entries(&root.join("node_modules"), &root, &worktree),
            None
        );
    }

    #[test]
    fn a_workspace_link_points_to_the_package_of_the_snapshot() {
        let temp = tempfile::tempdir().expect("temp dir");
        let base = dunce::canonicalize(temp.path()).unwrap();
        let root = base.join("repo");
        let worktree = base.join("snapshot");
        let modules = root.join("node_modules");
        fs::create_dir_all(root.join("packages/sib")).unwrap();
        fs::create_dir_all(root.join("packages/new")).unwrap();
        fs::create_dir_all(modules.join("dep")).unwrap();
        fs::create_dir_all(modules.join("@acme")).unwrap();
        fs::create_dir_all(worktree.join("packages/sib")).unwrap();
        std::os::unix::fs::symlink("../packages/sib", modules.join("sib")).unwrap();
        std::os::unix::fs::symlink("../../packages/sib", modules.join("@acme/sib")).unwrap();
        std::os::unix::fs::symlink("../packages/new", modules.join("new")).unwrap();

        let mut plan = workspace_entries(&modules, &root, &worktree).expect("a workspace link");
        plan.sort_by(|left, right| format!("{left:?}").cmp(&format!("{right:?}")));

        let link = |relative: &str, target: PathBuf| ManagedEntry::Link {
            relative: PathBuf::from(relative),
            target,
        };
        let mut expected = vec![
            ManagedEntry::Directory(PathBuf::from("@acme")),
            link("@acme/sib", worktree.join("packages/sib")),
            link("dep", modules.join("dep")),
            link("new", modules.join("new")),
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
}
