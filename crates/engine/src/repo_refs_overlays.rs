//! The dependency and generated-context overlays of a base view: links and
//! copies of the host checkout context inside the base worktree.

use std::fs;
use std::path::{Path, PathBuf};

use super::{canonical_context_directory, validate_materialized_path};
use crate::base_worktree_context::{
    AUDIT_MATERIALIZED_CONTEXT_DIRS, apply_overlay_slot, base_has_slot_parent, remove_overlay_entry,
};
use crate::base_worktree_links::{
    IgnoredOutputLink, ManagedEntry, apply_ignored_output_link, fingerprint_ignored_outputs,
    ignored_output_links, linked_package_dirs, lookup_dirs, shared_entries, workspace_entries,
};

const AUDIT_LOCKFILES: &[&str] = &[
    "package-lock.json",
    "npm-shrinkwrap.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "bun.lock",
    "bun.lockb",
];

#[derive(Debug)]
pub(super) struct AuditMaterializedContextSlot {
    pub(super) kind: &'static str,
    pub(super) relative: PathBuf,
    pub(super) source: PathBuf,
}

pub(super) fn audit_materialized_context_slots(
    root: &Path,
    workspace_patterns: &[String],
) -> Vec<AuditMaterializedContextSlot> {
    let canonical_root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut slots = AUDIT_MATERIALIZED_CONTEXT_DIRS
        .iter()
        .map(|&kind| AuditMaterializedContextSlot {
            kind,
            relative: PathBuf::from(kind),
            source: canonical_root.join(kind),
        })
        .collect::<Vec<_>>();

    for workspace in
        crate::discover::discover_workspace_packages_with_patterns(root, workspace_patterns)
    {
        let Ok(canonical_workspace) = dunce::canonicalize(&workspace.root) else {
            continue;
        };
        let Ok(relative_workspace) = canonical_workspace.strip_prefix(&canonical_root) else {
            continue;
        };
        if relative_workspace.as_os_str().is_empty() {
            continue;
        }
        for &kind in AUDIT_MATERIALIZED_CONTEXT_DIRS {
            slots.push(AuditMaterializedContextSlot {
                kind,
                relative: relative_workspace.join(kind),
                source: canonical_workspace.join(kind),
            });
        }
    }

    slots.sort_by(|left, right| left.relative.cmp(&right.relative));
    slots.dedup_by(|left, right| left.relative == right.relative);
    slots
}

/// The `node_modules` directories of the directories above the analysis root
/// `root`, up to the Git top level. `relative` is relative to the top level.
/// Empty when the root is the top level or is not in a Git checkout.
///
/// npm, Yarn and Bun install the packages of a workspace member in the
/// `node_modules` of the workspace root. When the analysis root is the
/// member, the base view needs that directory too.
fn ancestor_dependency_slots(root: &Path) -> Vec<AuditMaterializedContextSlot> {
    let root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let inside = root_inside_checkout(&root);
    inside
        .ancestors()
        .skip(1)
        .zip(root.ancestors().skip(1))
        .map(|(relative, dir)| AuditMaterializedContextSlot {
            kind: "node_modules",
            relative: relative.join("node_modules"),
            source: dir.join("node_modules"),
        })
        .collect()
}

/// The dependency directories that a base view needs beyond the slots of the
/// analysis root.
#[derive(Default)]
pub(super) struct OuterDependencies {
    /// The `node_modules` directories above the analysis root.
    pub(super) ancestors: Vec<AuditMaterializedContextSlot>,
    /// The `node_modules` directories of the linked packages.
    pub(super) linked: Vec<AuditMaterializedContextSlot>,
    /// The directories of the linked packages, relative to the Git top level.
    packages: Vec<String>,
}

pub(super) fn outer_dependencies(
    root: &Path,
    slots: &[AuditMaterializedContextSlot],
) -> OuterDependencies {
    let ancestors = ancestor_dependency_slots(root);
    let (packages, linked) = linked_dependency_slots(root, slots, &ancestors);
    OuterDependencies {
        ancestors,
        linked,
        packages,
    }
}

impl OuterDependencies {
    /// The resolved directories of the linked workspace packages that the base
    /// view at `view` does not have. A lookup in the base view must not find
    /// such a package, because it would hide an installed package of the same
    /// name. Another linked directory, such as an ignored tool folder, is not
    /// in the result. Empty for an analysis root at the Git top level.
    ///
    /// The discovery of the workspace runs only when a linked directory is
    /// absent.
    fn head_only_packages(&self, view: &Path) -> rustc_hash::FxHashSet<PathBuf> {
        let Some(top) = self.ancestors.last().and_then(|slot| slot.source.parent()) else {
            return rustc_hash::FxHashSet::default();
        };
        let mut absent: rustc_hash::FxHashSet<PathBuf> = self
            .packages
            .iter()
            .filter(|package| !view.join(package).is_dir())
            .map(|package| top.join(package))
            .collect();
        if !absent.is_empty() {
            let members: rustc_hash::FxHashSet<PathBuf> =
                crate::discover::discover_workspace_packages(top)
                    .into_iter()
                    .filter_map(|workspace| dunce::canonicalize(workspace.root).ok())
                    .collect();
            absent.retain(|package| members.contains(package));
        }
        absent
    }
}

/// The directories of the linked packages, and the `node_modules` directories
/// that a lookup from them reads and that `slots` and `ancestors` do not have.
/// `relative` is relative to the
/// Git top level.
///
/// A package that the analysis links, such as a shared tsconfig preset, can
/// have its own installed packages. Without its `node_modules`, the base view
/// finds another version above the package, or none.
fn linked_dependency_slots(
    root: &Path,
    slots: &[AuditMaterializedContextSlot],
    ancestors: &[AuditMaterializedContextSlot],
) -> (Vec<String>, Vec<AuditMaterializedContextSlot>) {
    let root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let top = ancestors
        .last()
        .and_then(|slot| slot.source.parent())
        .unwrap_or(&root);
    let known: rustc_hash::FxHashSet<&Path> = slots
        .iter()
        .chain(ancestors)
        .filter(|slot| slot.kind == "node_modules")
        .filter_map(|slot| slot.source.parent())
        .collect();
    let packages = linked_package_dirs(top, known.iter().copied());
    let mut linked: Vec<PathBuf> = packages
        .iter()
        .flat_map(|package| lookup_dirs(package))
        .map(Path::to_path_buf)
        .filter(|dir| !known.contains(top.join(dir).as_path()))
        .collect();
    linked.sort();
    linked.dedup();
    let linked = linked
        .into_iter()
        .map(|dir| AuditMaterializedContextSlot {
            kind: "node_modules",
            source: top.join(&dir).join("node_modules"),
            relative: dir.join("node_modules"),
        })
        .filter(|slot| slot.source.is_dir())
        .collect();
    (packages, linked)
}

/// The lockfile paths that the context of `root` depends on: each known name
/// at the root, and each existing lockfile above it. The lockfile of a
/// workspace member is in a directory of `ancestors`.
pub(super) fn lockfile_paths(
    root: &Path,
    ancestors: &[AuditMaterializedContextSlot],
) -> Vec<PathBuf> {
    let above = ancestors
        .iter()
        .filter_map(|slot| slot.source.parent())
        .flat_map(|dir| AUDIT_LOCKFILES.iter().map(move |name| dir.join(name)))
        .filter(|path| path.symlink_metadata().is_ok());
    AUDIT_LOCKFILES
        .iter()
        .map(|name| root.join(name))
        .chain(above)
        .collect()
}

/// Fingerprint workspace links and Git-ignored outputs inside workspace
/// packages linked from the `node_modules` slots of `slots`.
pub(super) fn fingerprint_ignored_workspace_outputs(
    root: &Path,
    slots: &[AuditMaterializedContextSlot],
) -> (
    Vec<fallow_types::audit_cache::AuditWorkspaceLinkFingerprint>,
    Vec<fallow_types::audit_cache::AuditIgnoredPackageFingerprint>,
) {
    let canonical_root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let node_modules_slots: Vec<(PathBuf, PathBuf)> = slots
        .iter()
        .filter(|slot| slot.kind == "node_modules")
        .filter_map(|slot| {
            canonical_context_directory(&slot.source)
                .ok()
                .map(|source| (slot.relative.clone(), source))
        })
        .collect();
    fingerprint_ignored_outputs(&canonical_root, &node_modules_slots)
}

/// Share dependency and generated context from the host checkout with a base view.
///
/// `repo_root` is the analysis root of the checkout, and `worktree_path` is
/// the top of the base view, which stands for the Git top level of the
/// checkout. `workspace_patterns` are the `workspaces.patterns` of the
/// resolved config.
pub fn materialize_base_dependency_context(
    repo_root: &Path,
    worktree_path: &Path,
    workspace_patterns: &[String],
) {
    let _ = sync_with(
        repo_root,
        worktree_path,
        workspace_patterns,
        &[],
        IgnoredOutputs::Link,
    );
}

/// Share dependency context with a base view that runs commands, such as the
/// tests of mutation testing. Such a view gets no link to an ignored path of
/// the checkout, because a command that writes that path, such as a build
/// that writes `dist`, would change the checkout.
pub fn materialize_executable_base_dependency_context(
    repo_root: &Path,
    worktree_path: &Path,
    workspace_patterns: &[String],
) {
    let _ = sync_with(
        repo_root,
        worktree_path,
        workspace_patterns,
        &[],
        IgnoredOutputs::Skip,
    );
}

/// Relative overlay paths that `repo_root` would materialize into `worktree_path`.
/// Callers persist these before applying overlays so a crash mid-sync still leaves
/// a cleanup record for the next run.
#[must_use]
pub fn planned_base_dependency_overlays(
    repo_root: &Path,
    worktree_path: &Path,
    workspace_patterns: &[String],
) -> Vec<PathBuf> {
    let plan = OverlayPlan::new(
        repo_root,
        worktree_path,
        workspace_patterns,
        &[],
        IgnoredOutputs::Link,
    );
    plan.slots
        .into_iter()
        // A real directory already on disk is either in the previous overlay
        // record or tracked by the base commit. Skip it so a tracked directory
        // never enters the pre-mutation overlay record.
        .filter(|planned| {
            !fs::symlink_metadata(worktree_path.join(&planned.relative))
                .is_ok_and(|metadata| metadata.file_type().is_dir())
        })
        .map(|planned| planned.relative)
        .chain(plan.ignored.into_iter().map(|link| link.relative))
        .collect()
}

/// Synchronize host dependency and generated-context overlays on `worktree_path`.
///
/// Removes stale entries from `previous_overlays` that the current host does not
/// supply before applying the current host's slots. Returns all relative overlay
/// paths remaining on disk (applied slots plus any stale overlay whose removal
/// failed, so the next run retries cleanup).
#[must_use]
pub fn sync_base_dependency_context(
    repo_root: &Path,
    worktree_path: &Path,
    workspace_patterns: &[String],
    previous_overlays: &[PathBuf],
) -> Vec<PathBuf> {
    sync_with(
        repo_root,
        worktree_path,
        workspace_patterns,
        previous_overlays,
        IgnoredOutputs::Link,
    )
}

/// Whether a base view gets links to the paths that Git ignores in its
/// linked workspace packages.
#[derive(Clone, Copy, PartialEq, Eq)]
enum IgnoredOutputs {
    /// A view that only analysis reads.
    Link,
    /// A view that runs commands.
    Skip,
}

fn sync_with(
    repo_root: &Path,
    worktree_path: &Path,
    workspace_patterns: &[String],
    previous_overlays: &[PathBuf],
    ignored_outputs: IgnoredOutputs,
) -> Vec<PathBuf> {
    let started = std::time::Instant::now();
    let previous_set: rustc_hash::FxHashSet<&Path> =
        previous_overlays.iter().map(PathBuf::as_path).collect();
    let plan = OverlayPlan::new(
        repo_root,
        worktree_path,
        workspace_patterns,
        previous_overlays,
        ignored_outputs,
    );
    let active_relatives: rustc_hash::FxHashSet<&Path> = plan
        .slots
        .iter()
        .map(|planned| planned.relative.as_path())
        .chain(plan.ignored.iter().map(|link| link.relative.as_path()))
        .collect();
    let mut surviving = Vec::new();

    for previous in previous_overlays {
        if active_relatives.contains(previous.as_path()) {
            continue;
        }
        if remove_overlay_entry(worktree_path, previous).is_err() {
            surviving.push(previous.clone());
        }
    }

    let mut links = Vec::new();
    let mut managed_entries = 0;
    for planned in &plan.slots {
        let was_previous = previous_set.contains(planned.relative.as_path());
        managed_entries += planned.entries.as_ref().map_or(0, Vec::len);
        if apply_overlay_slot(
            worktree_path,
            planned.kind,
            &planned.relative,
            &planned.source,
            was_previous,
            planned.entries.as_deref(),
        ) {
            links.push(fallow_config::SnapshotLink {
                snapshot: plan.top.join(&planned.relative),
                checkout: planned.source.clone(),
            });
            surviving.push(planned.relative.clone());
        }
    }
    // One pair for each package keeps the relation small: the companion
    // gets it in an environment variable, which the system limits in size.
    let mut linked_packages = rustc_hash::FxHashSet::default();
    let ignored_count = plan.ignored.len();
    for link in plan.ignored {
        if apply_ignored_output_link(worktree_path, &link) {
            linked_packages.insert(link.package);
            surviving.push(link.relative);
        }
    }
    let mut linked_packages: Vec<PathBuf> = linked_packages.into_iter().collect();
    linked_packages.sort();
    for package in linked_packages {
        if let Ok(checkout) = dunce::canonicalize(plan.root.join(&package)) {
            links.push(fallow_config::SnapshotLink {
                snapshot: plan.base_root.join(&package),
                checkout,
            });
        }
    }
    tracing::debug!(
        managed_entries,
        ignored_outputs = ignored_count,
        links = links.len(),
        elapsed_us = started.elapsed().as_micros(),
        "applied the base snapshot overlays",
    );
    register_snapshot_checkout(&plan.root, &plan.scope, &plan.top, links);

    surviving.sort();
    surviving.dedup();
    surviving
}

/// The overlays that the checkout at `repo_root` supplies to a base view.
/// Each relative path of the plan is relative to the top of the base view.
struct OverlayPlan {
    /// The resolved analysis root of the checkout.
    root: PathBuf,
    /// The read scope base of the checkout.
    scope: PathBuf,
    /// The resolved top of the base view.
    top: PathBuf,
    /// The resolved analysis root of the base view.
    base_root: PathBuf,
    /// Each context slot that the base view gets.
    slots: Vec<PlannedSlot>,
    /// Each path that Git ignores in a linked workspace package and that the
    /// base view does not have.
    ignored: Vec<IgnoredOutputLink>,
}

/// A context slot with its resolved checkout directory.
struct PlannedSlot {
    kind: &'static str,
    /// The path of the slot, relative to the top of the base view.
    relative: PathBuf,
    source: PathBuf,
    /// The entries of a managed `node_modules` directory, or `None` for one
    /// link to `source` (see [`workspace_entries`]).
    entries: Option<Vec<ManagedEntry>>,
}

impl OverlayPlan {
    fn new(
        repo_root: &Path,
        worktree_path: &Path,
        workspace_patterns: &[String],
        previous: &[PathBuf],
        ignored_outputs: IgnoredOutputs,
    ) -> Self {
        let root = dunce::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
        let scope = fallow_config::project_scope_base(&root);
        let top =
            dunce::canonicalize(worktree_path).unwrap_or_else(|_| worktree_path.to_path_buf());
        let inside = root_inside_checkout(&root);
        let base_root = top.join(&inside);
        let mut plan = Self {
            root,
            scope,
            top,
            base_root,
            slots: Vec::new(),
            ignored: Vec::new(),
        };
        // A root that only the head has gets an empty base view.
        if !fs::symlink_metadata(&plan.base_root).is_ok_and(|metadata| metadata.is_dir()) {
            return plan;
        }
        let all_slots = audit_materialized_context_slots(repo_root, workspace_patterns);
        let outer = if ignored_outputs == IgnoredOutputs::Skip {
            OuterDependencies::default()
        } else {
            outer_dependencies(&plan.root, &all_slots)
        };
        // For a root at the top level, `packages` gives the same answer.
        let head_only = outer.head_only_packages(&plan.top);
        let packages: rustc_hash::FxHashSet<PathBuf> = all_slots
            .iter()
            .filter(|slot| slot.kind == "node_modules")
            .filter_map(|slot| slot.relative.parent())
            .filter(|parent| !parent.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .collect();
        plan.slots = all_slots
            .into_iter()
            .filter_map(|slot| {
                let source = canonical_context_directory(&slot.source).ok()?;
                if !base_has_slot_parent(&plan.base_root, slot.kind, &slot.relative) {
                    return None;
                }
                let relative = inside.join(&slot.relative);
                validate_materialized_path(&relative).ok()?;
                let entries = (slot.kind == "node_modules")
                    .then(|| {
                        workspace_entries(
                            &source,
                            &plan.root,
                            &plan.base_root,
                            &packages,
                            &head_only,
                        )
                    })
                    .flatten();
                Some(PlannedSlot {
                    kind: slot.kind,
                    relative,
                    source,
                    entries,
                })
            })
            .collect();
        if ignored_outputs == IgnoredOutputs::Skip {
            return plan;
        }
        let linked = outer.linked.into_iter().filter(|slot| {
            base_has_slot_parent(&plan.top, slot.kind, &slot.relative)
                && validate_materialized_path(&slot.relative).is_ok()
        });
        let shared: Vec<PlannedSlot> = outer
            .ancestors
            .into_iter()
            .chain(linked)
            .filter_map(|slot| {
                let source = canonical_context_directory(&slot.source).ok()?;
                Some(PlannedSlot {
                    kind: slot.kind,
                    entries: shared_entries(&source, &head_only),
                    relative: slot.relative,
                    source,
                })
            })
            .collect();
        plan.slots.extend(shared);
        plan.ignored = plan.ignored_outputs(&inside, previous);
        plan
    }

    /// The ignored paths of the packages that a managed slot links. `inside` is
    /// the analysis root relative to the top, and `previous` has the overlays of
    /// an earlier run.
    fn ignored_outputs(&self, inside: &Path, previous: &[PathBuf]) -> Vec<IgnoredOutputLink> {
        let mut linked: Vec<PathBuf> = self
            .slots
            .iter()
            .filter_map(|planned| planned.entries.as_deref())
            .flatten()
            .filter_map(|entry| match entry {
                ManagedEntry::Link { target, .. } => target.strip_prefix(&self.base_root).ok(),
                ManagedEntry::Directory(_) => None,
            })
            .filter(|package| !package.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .collect();
        linked.sort();
        linked.dedup();
        let previous: rustc_hash::FxHashSet<PathBuf> = previous
            .iter()
            .filter_map(|path| path.strip_prefix(inside).ok())
            .map(Path::to_path_buf)
            .collect();
        ignored_output_links(&self.root, &self.base_root, &linked, &self.scope, &previous)
            .into_iter()
            .map(|link| IgnoredOutputLink {
                relative: inside.join(&link.relative),
                ..link
            })
            .collect()
    }
}

/// The path of the resolved analysis root `root` below the Git top level of
/// its checkout, or an empty path when the root is the top level or is not
/// in a Git checkout.
fn root_inside_checkout(root: &Path) -> PathBuf {
    if fs::symlink_metadata(root.join(".git")).is_ok() {
        return PathBuf::new();
    }
    super::git_toplevel(root)
        .and_then(|top| root.strip_prefix(top).ok().map(Path::to_path_buf))
        .unwrap_or_default()
}

/// Record the checkout relation of the base view at `snapshot` (see
/// [`fallow_config::register_snapshot_checkout`]). The type-aware checker of
/// the base pass then reads the overlay targets in the checkout, at their
/// paths in the base view. `root` is the resolved analysis root of the
/// checkout, and `scope` is its read scope base.
///
/// A link whose resolved target is outside the read scope base of the
/// checkout (see [`fallow_config::project_scope_base`]), such as a
/// `node_modules` link to a shared store, is left out. So the base pass reads
/// no directory that the head pass may not read.
fn register_snapshot_checkout(
    root: &Path,
    scope: &Path,
    snapshot: &Path,
    mut links: Vec<fallow_config::SnapshotLink>,
) {
    links.retain(|link| link.checkout.starts_with(scope));
    // The tree pair covers only the read scope base of the checkout, so the
    // base pass maps no checkout path above that base into the snapshot.
    let tree = fallow_io::audit_snapshot::snapshot_root(snapshot).and_then(|top| {
        let checkout_top = fallow_config::project_checkout_top(root)?;
        let inside = scope.strip_prefix(checkout_top).ok()?;
        Some(fallow_config::SnapshotLink {
            snapshot: top.join(inside),
            checkout: scope.to_path_buf(),
        })
    });
    fallow_config::register_snapshot_checkout(
        snapshot,
        fallow_config::SnapshotCheckout { links, tree },
    );
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::super::TemporaryBaseWorktree;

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

    fn committed_repo(parent: &Path) -> std::path::PathBuf {
        let repo = parent.join("repo");
        fs::create_dir_all(&repo).expect("create repo");
        fs::write(repo.join(".gitignore"), "node_modules\n").expect("write gitignore");
        fs::write(repo.join("index.ts"), "export const a = 1;\n").expect("write source");
        git(&repo, &["init", "-b", "main"]);
        git(&repo, &["config", "user.name", "Test User"]);
        git(&repo, &["config", "user.email", "test@example.com"]);
        git(&repo, &["config", "commit.gpgsign", "false"]);
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "initial"]);
        repo
    }

    /// A workspace with a linked package `sib` whose `dist` Git ignores.
    #[cfg(unix)]
    fn workspace_repo(parent: &Path) -> std::path::PathBuf {
        let repo = parent.join("repo");
        fs::create_dir_all(repo.join("packages/sib/dist")).expect("create package");
        fs::write(repo.join(".gitignore"), "node_modules\ndist\n").expect("write gitignore");
        fs::write(
            repo.join("package.json"),
            r#"{"name": "root", "private": true, "workspaces": ["packages/*"]}"#,
        )
        .expect("write manifest");
        fs::write(
            repo.join("packages/sib/package.json"),
            r#"{"name": "sib", "types": "dist/index.d.ts"}"#,
        )
        .expect("write package manifest");
        fs::write(repo.join("packages/sib/dist/index.d.ts"), "export {};\n")
            .expect("write build output");
        fs::create_dir_all(repo.join("node_modules")).expect("create node_modules");
        std::os::unix::fs::symlink("../packages/sib", repo.join("node_modules/sib"))
            .expect("link package");
        git(&repo, &["init", "-b", "main"]);
        git(&repo, &["config", "user.name", "Test User"]);
        git(&repo, &["config", "user.email", "test@example.com"]);
        git(&repo, &["config", "commit.gpgsign", "false"]);
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "initial"]);
        repo
    }

    /// An analysis snapshot links the ignored build output of a linked
    /// workspace package. An exact snapshot runs tests, so it gets no such
    /// link: a build in the snapshot must not write into the checkout.
    #[cfg(unix)]
    #[test]
    fn only_an_analysis_snapshot_links_ignored_build_output() {
        let temp = tempfile::tempdir().expect("temp dir");
        let repo = workspace_repo(temp.path());

        let analysis =
            TemporaryBaseWorktree::create(&repo, "HEAD", &[]).expect("analysis snapshot");
        let exact =
            TemporaryBaseWorktree::create_exact(&repo, "HEAD", &[]).expect("exact snapshot");

        assert!(
            fs::symlink_metadata(analysis.path().join("packages/sib/dist"))
                .is_ok_and(|metadata| metadata.file_type().is_symlink())
        );
        assert!(
            fs::symlink_metadata(exact.path().join("packages/sib/dist")).is_err(),
            "the exact snapshot has no link into the checkout"
        );
        assert_eq!(
            fs::read_link(exact.path().join("node_modules/sib")).expect("package link"),
            dunce::canonicalize(exact.path())
                .expect("resolve snapshot")
                .join("packages/sib")
        );
    }

    /// A `node_modules` link of the checkout to a directory outside the
    /// checkout gives the base pass no read access there, because the head
    /// pass has none either.
    #[cfg(unix)]
    #[test]
    fn a_dependency_directory_outside_the_checkout_is_not_recorded() {
        let temp = tempfile::tempdir().expect("temp dir");
        let repo = committed_repo(temp.path());
        let store = temp.path().join("store");
        fs::create_dir_all(store.join("dep")).expect("create store");
        std::os::unix::fs::symlink(&store, repo.join("node_modules")).expect("link store");

        let worktree =
            TemporaryBaseWorktree::create(&repo, "HEAD", &[]).expect("temporary worktree");

        let relation = fallow_config::snapshot_checkout(worktree.path())
            .expect("the snapshot records its checkout relation");
        assert_eq!(
            relation.links,
            Vec::new(),
            "the store is outside the checkout"
        );
        assert!(relation.tree.is_some());
    }

    /// The programmatic base snapshot records its checkout relation while it
    /// exists, so the type-aware companion of its base pass reads the linked
    /// `node_modules` of the checkout.
    #[test]
    fn a_temporary_base_worktree_records_its_checkout_until_drop() {
        let temp = tempfile::tempdir().expect("temp dir");
        let repo = committed_repo(temp.path());
        fs::create_dir_all(repo.join("node_modules/dep")).expect("create dependency");
        let checkout = dunce::canonicalize(&repo).expect("resolve repo");

        let worktree =
            TemporaryBaseWorktree::create(&repo, "HEAD", &[]).expect("temporary worktree");
        let snapshot = dunce::canonicalize(worktree.path()).expect("resolve snapshot");

        let relation = fallow_config::snapshot_checkout(worktree.path())
            .expect("the snapshot records its checkout relation");
        assert_eq!(
            relation.links,
            vec![fallow_config::SnapshotLink {
                snapshot: snapshot.join("node_modules"),
                checkout: checkout.join("node_modules"),
            }]
        );
        assert_eq!(
            relation.tree,
            Some(fallow_config::SnapshotLink { snapshot, checkout })
        );

        let path = worktree.path().to_path_buf();
        drop(worktree);
        fs::create_dir_all(&path).expect("recreate the snapshot path");
        assert_eq!(
            fallow_config::snapshot_checkout(&path),
            None,
            "the relation ends with the snapshot"
        );
        fs::remove_dir_all(&path).expect("remove the snapshot path");
    }
}
