//! Host context that a detached base snapshot shares with the checkout.
//!
//! The snapshot links the dependency and generated directories of the root and
//! of each workspace package. It copies the `tsconfig.json` of `.svelte-kit`
//! instead, because the relative paths of that file must resolve in the base.

use std::fs;
use std::io::Write as _;
use std::path::{Component, Path};

/// Host directories of the root and of each workspace package that detached
/// audit base views share. pnpm links workspace dependencies into the
/// `node_modules` of each package, not into the root `node_modules`. The base
/// view links each directory, except `.svelte-kit`, of which it gets a copy
/// of the `tsconfig.json`.
pub const AUDIT_MATERIALIZED_CONTEXT_DIRS: &[&str] =
    &["node_modules", ".nuxt", ".astro", SVELTE_KIT_DIR];
pub const SVELTE_KIT_DIR: &str = ".svelte-kit";
const TSCONFIG_FILE: &str = "tsconfig.json";
/// Marks a directory of a base view that holds files copied from the checkout.
pub const GENERATED_COPY_MARKER: &str = ".fallow-base-copy";
/// New content of a copy before the rename that puts it in place.
const STAGING_FILE: &str = ".fallow-base-copy.tmp";
/// The suffix of the staging name of a managed directory. The staging
/// directory of `node_modules` is `.node_modules.fallow-base-staging`.
const STAGING_DIRECTORY_SUFFIX: &str = ".fallow-base-staging";

const NODE_MODULES_MARKERS: &[&str] = &[".package-lock.json", ".modules.yaml", ".yarn-state.yml"];
const NUXT_MARKERS: &[&str] = &[
    "tsconfig.json",
    "tsconfig.app.json",
    "imports.d.ts",
    "components.d.ts",
    "types/nitro-routes.d.ts",
    "types/nitro-imports.d.ts",
];
const ASTRO_MARKERS: &[&str] = &["types.d.ts", "content.d.ts", "env.d.ts"];
const SVELTE_KIT_MARKERS: &[&str] = &["tsconfig.json", "ambient.d.ts", "non-ambient.d.ts"];
pub const AUDIT_CONTEXT_FILE_MAX_BYTES: u64 = 16 * 1024 * 1024;

pub fn context_markers(name: &str) -> &'static [&'static str] {
    match name {
        "node_modules" => NODE_MODULES_MARKERS,
        ".nuxt" => NUXT_MARKERS,
        ".astro" => ASTRO_MARKERS,
        SVELTE_KIT_DIR => SVELTE_KIT_MARKERS,
        _ => &[],
    }
}

/// Copy the generated `tsconfig.json` of a `.svelte-kit` directory into a real
/// directory of the base view.
///
/// The `paths` of that file are relative to its own directory. Through a link,
/// they resolve to the source files of the checkout, outside the base root,
/// so the base view must get a copy. A marker file shows that the directory
/// holds a copy of an earlier run. A directory that the base commit tracks has
/// no marker and stays as it is.
///
/// Returns `Ok(true)` when `destination_dir` is a Fallow-managed overlay copy
/// (with `.fallow-base-copy`), and `Ok(false)` when a tracked directory or
/// non-overlay entry was left untouched.
#[expect(
    clippy::filetype_is_file,
    reason = "the copy reads and trusts only regular files, never a link, a pipe or a device"
)]
pub fn copy_generated_tsconfig(source_dir: &Path, destination_dir: &Path) -> std::io::Result<bool> {
    let marker = destination_dir.join(GENERATED_COPY_MARKER);
    match fs::symlink_metadata(destination_dir) {
        Ok(metadata) if metadata.file_type().is_dir() => {
            if !fs::symlink_metadata(&marker).is_ok_and(|metadata| metadata.file_type().is_file()) {
                return Ok(false);
            }
        }
        Ok(metadata) if metadata.file_type().is_symlink() => {
            crate::repo_refs::remove_symlink(destination_dir, &metadata)?;
            fs::create_dir(destination_dir)?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir(destination_dir)?;
        }
        Ok(_) => return Ok(false),
        Err(error) => return Err(error),
    }
    replace_without_following(destination_dir, &marker, b"")?;

    let source = source_dir.join(TSCONFIG_FILE);
    let destination = destination_dir.join(TSCONFIG_FILE);
    let is_small_regular_file = fs::symlink_metadata(&source).is_ok_and(|metadata| {
        metadata.file_type().is_file() && metadata.len() <= AUDIT_CONTEXT_FILE_MAX_BYTES
    });
    if !is_small_regular_file {
        return match fs::remove_file(&destination) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(true),
        };
    }
    replace_without_following(destination_dir, &destination, &fs::read(&source)?)?;
    Ok(true)
}

/// Apply a single active host context slot onto `worktree_path`, returning
/// `true` when an overlay remains on disk (either newly applied or a previous
/// overlay left behind because replacement failed).
///
/// With `entries`, the slot gets a managed directory with these entries
/// instead of one link to `source` (see
/// [`crate::base_worktree_links::workspace_entries`]). A directory at the
/// slot counts as managed only when the overlay record of an earlier run
/// names it (`was_previous`) and it holds the marker. The base commit
/// controls the snapshot, so a marker alone proves nothing.
pub fn apply_overlay_slot(
    worktree_path: &Path,
    kind: &str,
    relative: &Path,
    source: &Path,
    was_previous: bool,
    entries: Option<&[crate::base_worktree_links::ManagedEntry]>,
) -> bool {
    if crate::repo_refs::create_safe_parent_directories(worktree_path, relative).is_err() {
        return was_previous;
    }
    let destination = worktree_path.join(relative);
    if kind == SVELTE_KIT_DIR {
        return match copy_generated_tsconfig(source, &destination) {
            Ok(managed) => managed,
            Err(_) => was_previous,
        };
    }
    let owned_directory = match fs::symlink_metadata(&destination) {
        Ok(metadata)
            if metadata.file_type().is_dir()
                && was_previous
                && is_managed_directory(&destination) =>
        {
            true
        }
        Ok(metadata) if metadata.file_type().is_dir() => return false,
        Ok(metadata) if metadata.file_type().is_symlink() => {
            match crate::repo_refs::remove_symlink(&destination, &metadata) {
                Ok(()) => false,
                Err(_) => return true,
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Ok(_) | Err(_) => return was_previous,
    };
    match entries {
        Some(entries) => replace_with_managed_directory(&destination, entries, owned_directory),
        None => {
            // `remove_dir_all` removes a link and does not follow it.
            if owned_directory && fs::remove_dir_all(&destination).is_err() {
                return true;
            }
            crate::repo_refs::symlink_dependency_dir(source, &destination).is_ok()
        }
    }
}

/// Build the managed directory under a staging name beside `destination`,
/// then rename it into place. An interrupted run leaves only the staging
/// directory, which the next run removes. Returns `true` when an overlay
/// remains at `destination`.
fn replace_with_managed_directory(
    destination: &Path,
    entries: &[crate::base_worktree_links::ManagedEntry],
    owned_directory: bool,
) -> bool {
    let (Some(parent), Some(name)) = (destination.parent(), destination.file_name()) else {
        return owned_directory;
    };
    let mut staging_name = std::ffi::OsString::from(".");
    staging_name.push(name);
    staging_name.push(STAGING_DIRECTORY_SUFFIX);
    let staging = parent.join(staging_name);
    match fs::symlink_metadata(&staging) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Ok(metadata) if metadata.file_type().is_dir() && is_managed_directory(&staging) => {
            if fs::remove_dir_all(&staging).is_err() {
                return owned_directory;
            }
        }
        Ok(metadata) if metadata.file_type().is_dir() => {
            // An empty staging directory can come from an interruption before
            // the marker write. Git never tracks an empty directory.
            if fs::remove_dir(&staging).is_err() {
                return owned_directory;
            }
        }
        Ok(_) | Err(_) => return owned_directory,
    }
    if crate::base_worktree_links::create_managed_directory(&staging, entries).is_err() {
        let _ = fs::remove_dir_all(&staging);
        return owned_directory;
    }
    if owned_directory && fs::remove_dir_all(destination).is_err() {
        let _ = fs::remove_dir_all(&staging);
        return true;
    }
    if fs::rename(&staging, destination).is_err() {
        let _ = fs::remove_dir_all(&staging);
        return false;
    }
    true
}

/// True when `directory` is a real directory with a regular marker file.
#[expect(
    clippy::filetype_is_file,
    reason = "only a regular marker file proves the directory is a Fallow-managed overlay"
)]
fn is_managed_directory(directory: &Path) -> bool {
    fs::symlink_metadata(directory.join(GENERATED_COPY_MARKER))
        .is_ok_and(|metadata| metadata.file_type().is_file())
}

/// Remove a previously applied overlay at `relative` inside `worktree_path`
/// without following any symlink.
///
/// Symlinks are unlinked directly (using `remove_dir` for directory symlinks
/// on Windows). Directories are removed only when they contain a regular
/// `.fallow-base-copy` marker file, so tracked base directories stay intact.
#[expect(
    clippy::filetype_is_file,
    reason = "only a regular marker file proves the directory is a Fallow-managed overlay copy"
)]
pub fn remove_overlay_entry(worktree_path: &Path, relative: &Path) -> std::io::Result<()> {
    if crate::repo_refs::validate_materialized_path(relative).is_err() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "refusing to clean unsafe overlay path `{}`",
                relative.display()
            ),
        ));
    }
    if let Some(parent) = relative.parent() {
        let mut current = worktree_path.to_path_buf();
        for component in parent.components() {
            let Component::Normal(segment) = component else {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "refusing to traverse non-normal overlay parent",
                ));
            };
            current.push(segment);
            match fs::symlink_metadata(&current) {
                Ok(metadata) if metadata.file_type().is_dir() => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Ok(_) => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        format!(
                            "refusing to clean overlay through non-directory parent `{}`",
                            current.display()
                        ),
                    ));
                }
                Err(error) => return Err(error),
            }
        }
    }

    let target = worktree_path.join(relative);
    let metadata = match fs::symlink_metadata(&target) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    if metadata.file_type().is_symlink() {
        return crate::repo_refs::remove_symlink(&target, &metadata);
    }
    if metadata.file_type().is_dir() {
        let marker = target.join(GENERATED_COPY_MARKER);
        if fs::symlink_metadata(&marker).is_ok_and(|meta| meta.file_type().is_file()) {
            return fs::remove_dir_all(&target);
        }
    }
    Ok(())
}

/// Write `contents` to `destination` through a new file in the same directory
/// and a rename. The base commit controls the files in the directory, so
/// `destination` can be a link to a file outside the base view. A rename
/// replaces that link and never writes through it.
fn replace_without_following(
    directory: &Path,
    destination: &Path,
    contents: &[u8],
) -> std::io::Result<()> {
    let staging = directory.join(STAGING_FILE);
    match fs::remove_file(&staging) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staging)?;
    file.write_all(contents)?;
    drop(file);
    fs::rename(&staging, destination)
}

/// A workspace `node_modules` or `.svelte-kit` gets its context only when the
/// base has that package directory. A package that exists only in the
/// checkout has no base files that could use it.
pub fn base_has_slot_parent(worktree_path: &Path, kind: &str, relative: &Path) -> bool {
    if kind != "node_modules" && kind != SVELTE_KIT_DIR {
        return true;
    }
    match relative.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => {
            fs::symlink_metadata(worktree_path.join(parent))
                .is_ok_and(|metadata| metadata.file_type().is_dir())
        }
        _ => true,
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn copy_replaces_a_tracked_link_and_leaves_its_target_unchanged() {
        let root =
            std::env::temp_dir().join(format!("fallow-base-context-link-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let source = root.join("checkout");
        let destination = root.join("base");
        let outside = root.join("outside.txt");
        fs::create_dir_all(&source).unwrap();
        fs::create_dir_all(&destination).unwrap();
        fs::write(source.join(TSCONFIG_FILE), b"{\"compilerOptions\":{}}").unwrap();
        fs::write(&outside, b"keep").unwrap();
        // A base commit can track both the marker and a link in place of the
        // generated file.
        fs::write(destination.join(GENERATED_COPY_MARKER), b"").unwrap();
        std::os::unix::fs::symlink(&outside, destination.join(TSCONFIG_FILE)).unwrap();

        assert!(copy_generated_tsconfig(&source, &destination).unwrap());

        assert_eq!(fs::read(&outside).unwrap(), b"keep");
        let copied = destination.join(TSCONFIG_FILE);
        assert!(
            !fs::symlink_metadata(&copied)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read(&copied).unwrap(), b"{\"compilerOptions\":{}}");
        assert!(!destination.join(STAGING_FILE).exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn sync_cleans_stale_symlinks_and_managed_copies_without_touching_tracked_dirs() {
        let temp = tempfile::tempdir().expect("temp dir");
        let host_a = temp.path().join("host-a");
        let host_b = temp.path().join("host-b");
        let worktree = temp.path().join("shared-base");
        fs::create_dir_all(host_a.join("node_modules/pkg")).unwrap();
        fs::write(
            host_a.join("node_modules/pkg/index.js"),
            "export const a = 1;",
        )
        .unwrap();
        fs::create_dir_all(host_a.join(".nuxt")).unwrap();
        fs::create_dir_all(host_a.join(".svelte-kit")).unwrap();
        fs::write(host_a.join(".svelte-kit/tsconfig.json"), r#"{"a":1}"#).unwrap();
        fs::create_dir_all(&host_b).unwrap();
        fs::create_dir_all(&worktree).unwrap();

        let overlays_a =
            crate::repo_refs::sync_base_dependency_context(&host_a, &worktree, &[], &[]);
        assert!(worktree.join("node_modules").is_dir());
        assert!(worktree.join(".nuxt").is_dir());
        assert!(worktree.join(".svelte-kit/tsconfig.json").is_file());
        assert!(overlays_a.contains(&std::path::PathBuf::from("node_modules")));
        assert!(overlays_a.contains(&std::path::PathBuf::from(".nuxt")));
        assert!(overlays_a.contains(&std::path::PathBuf::from(".svelte-kit")));

        // Host B has none of those slots; sync must remove every stale overlay
        // without deleting Host A's real files.
        let overlays_b =
            crate::repo_refs::sync_base_dependency_context(&host_b, &worktree, &[], &overlays_a);
        assert!(
            overlays_b.is_empty(),
            "stale overlays cleared: {overlays_b:?}"
        );
        assert!(fs::symlink_metadata(worktree.join("node_modules")).is_err());
        assert!(fs::symlink_metadata(worktree.join(".nuxt")).is_err());
        assert!(fs::symlink_metadata(worktree.join(".svelte-kit")).is_err());
        assert!(
            host_a.join("node_modules/pkg/index.js").is_file(),
            "cleaning symlinks must never touch host targets"
        );

        // A tracked `.svelte-kit` without the marker must never be removed.
        fs::create_dir_all(worktree.join(".svelte-kit")).unwrap();
        fs::write(
            worktree.join(".svelte-kit/tsconfig.json"),
            r#"{"tracked":true}"#,
        )
        .unwrap();
        remove_overlay_entry(&worktree, Path::new(".svelte-kit")).unwrap();
        assert!(worktree.join(".svelte-kit/tsconfig.json").is_file());
    }

    fn workspace_plan(target: &Path) -> Vec<crate::base_worktree_links::ManagedEntry> {
        vec![crate::base_worktree_links::ManagedEntry::Link {
            relative: std::path::PathBuf::from("sib"),
            target: target.to_path_buf(),
        }]
    }

    /// The base commit can track a `node_modules` directory with a file
    /// named like the marker. Without a record of an earlier run, the
    /// directory is not an overlay and stays.
    #[test]
    fn a_tracked_directory_with_a_marker_stays() {
        let temp = tempfile::tempdir().expect("temp dir");
        let worktree = temp.path().join("base");
        let tracked = worktree.join("node_modules");
        fs::create_dir_all(tracked.join("kept")).unwrap();
        fs::write(tracked.join(GENERATED_COPY_MARKER), "").unwrap();
        let plan = workspace_plan(temp.path());

        let applied = apply_overlay_slot(
            &worktree,
            "node_modules",
            Path::new("node_modules"),
            temp.path(),
            false,
            Some(&plan),
        );

        assert!(!applied);
        assert!(tracked.join("kept").is_dir());
        assert!(fs::symlink_metadata(tracked.join("sib")).is_err());
    }

    /// A managed directory appears at its place only when it is complete.
    /// The staging directory of an interrupted run goes away, with or without
    /// a marker when empty, and an overlay of an earlier run is replaced.
    #[test]
    fn a_managed_directory_replaces_the_staging_of_an_interrupted_run() {
        let temp = tempfile::tempdir().expect("temp dir");
        let worktree = temp.path().join("base");
        let staging = worktree.join(".node_modules.fallow-base-staging");
        let plan = workspace_plan(temp.path());

        // An empty staging directory left before the marker write goes away.
        fs::create_dir_all(&staging).unwrap();
        assert!(apply_overlay_slot(
            &worktree,
            "node_modules",
            Path::new("node_modules"),
            temp.path(),
            false,
            Some(&plan),
        ));
        assert!(is_managed_directory(&worktree.join("node_modules")));
        assert!(fs::symlink_metadata(&staging).is_err());

        // A marked staging directory also goes away, and a previous overlay is
        // replaced.
        fs::create_dir_all(&staging).unwrap();
        fs::write(staging.join(GENERATED_COPY_MARKER), "").unwrap();
        assert!(apply_overlay_slot(
            &worktree,
            "node_modules",
            Path::new("node_modules"),
            temp.path(),
            true,
            Some(&plan),
        ));
        let destination = worktree.join("node_modules");
        assert!(is_managed_directory(&destination));
        assert_eq!(fs::read_link(destination.join("sib")).unwrap(), temp.path());
        assert!(fs::symlink_metadata(&staging).is_err());
    }

    #[test]
    fn remove_overlay_entry_refuses_symlinked_parent_directory() {
        let temp = tempfile::tempdir().expect("temp dir");
        let worktree = temp.path().join("shared-base");
        let outside = temp.path().join("outside");
        fs::create_dir_all(&worktree).unwrap();
        fs::create_dir_all(outside.join("app/.svelte-kit")).unwrap();
        fs::write(outside.join("app/.svelte-kit/.fallow-base-copy"), "").unwrap();
        std::os::unix::fs::symlink(&outside, worktree.join("packages")).unwrap();

        let err = remove_overlay_entry(&worktree, Path::new("packages/app/.svelte-kit"))
            .expect_err("must refuse symlinked parent");
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
        assert!(outside.join("app/.svelte-kit/.fallow-base-copy").is_file());
    }

    #[test]
    fn sync_retains_previous_overlay_in_surviving_when_replace_fails() {
        use std::os::unix::fs::PermissionsExt as _;

        if rustix::process::geteuid().as_raw() == 0 {
            return;
        }
        let temp = tempfile::tempdir().expect("temp dir");
        let host_a = temp.path().join("host-a");
        let host_b = temp.path().join("host-b");
        let worktree = temp.path().join("shared-base");
        fs::create_dir_all(host_a.join(".svelte-kit")).unwrap();
        fs::write(host_a.join(".svelte-kit/tsconfig.json"), r#"{"a":1}"#).unwrap();
        fs::create_dir_all(host_b.join(".svelte-kit")).unwrap();
        fs::write(host_b.join(".svelte-kit/tsconfig.json"), r#"{"b":2}"#).unwrap();
        fs::create_dir_all(&worktree).unwrap();

        let overlays_a =
            crate::repo_refs::sync_base_dependency_context(&host_a, &worktree, &[], &[]);
        assert_eq!(overlays_a, vec![std::path::PathBuf::from(".svelte-kit")]);

        // Make destination `.svelte-kit` read-only so replacing fails during Host B's sync.
        let dest = worktree.join(".svelte-kit");
        fs::set_permissions(&dest, fs::Permissions::from_mode(0o555)).unwrap();
        let overlays_b =
            crate::repo_refs::sync_base_dependency_context(&host_b, &worktree, &[], &overlays_a);
        fs::set_permissions(&dest, fs::Permissions::from_mode(0o755)).unwrap();

        assert!(
            overlays_b.contains(&std::path::PathBuf::from(".svelte-kit")),
            "failed replacement must retain previously applied overlay for later cleanup: {overlays_b:?}"
        );
    }
}
