//! The checkout of an audit base snapshot.
//!
//! An audit analyzes its base in a snapshot directory below the temp dir
//! (see [`crate::audit_snapshot`]). The snapshot links its
//! `node_modules` directories (and copies or links its generated context) to
//! the checkout of the user. A reader that follows such a link must read the
//! link target in the checkout, and must see the target at its path in the
//! snapshot, the same as the head pass sees it in the checkout. The registry
//! below records these pairs for each snapshot, while the snapshot exists.
//!
//! The head pass reads an installed package inside its checkout, so the read
//! guards allow it. In the snapshot, the same package resolves outside the
//! snapshot. [`checkout_path`](crate::snapshot_checkout::checkout_path) gives
//! the guards the answer of the head pass, so both sides of an audit read the
//! same installed packages (issue #6984).

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};

use rustc_hash::FxHashMap;

/// A directory of a base snapshot and the directory of the checkout that it
/// stands for. Both paths are resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotLink {
    /// The path in the snapshot.
    pub snapshot: PathBuf,
    /// The path in the checkout.
    pub checkout: PathBuf,
}

/// The relation of one base snapshot to the checkout of the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotCheckout {
    /// Each dependency or generated-context directory of the snapshot that
    /// links to (or copies) a directory of the checkout, and each workspace
    /// package directory of the snapshot that links an ignored path of the
    /// checkout. A reader may read the checkout path.
    pub links: Vec<SnapshotLink>,
    /// The directory of the snapshot that stands for the read scope base of
    /// the checkout, and that base. A tracked file of the checkout has its
    /// base version at the same relative path in the snapshot. This pair
    /// gives no read access.
    pub tree: Option<SnapshotLink>,
}

/// The checkout relation of each registered snapshot directory, by the
/// resolved directory. Parallel manifest reads of the base pass ask it, so a
/// reader clones the `Arc` and releases the lock before it reads a path.
static CHECKOUTS: OnceLock<RwLock<FxHashMap<PathBuf, Arc<SnapshotCheckout>>>> = OnceLock::new();

/// The relation of the registered directory that holds the resolved path
/// `root`, up to the snapshot directory.
fn relation_of(root: &Path) -> Option<Arc<SnapshotCheckout>> {
    let checkouts = CHECKOUTS.get()?;
    let snapshot = crate::audit_snapshot::snapshot_root(root)?;
    let checkouts = checkouts.read().ok()?;
    root.ancestors()
        .take_while(|dir| dir.starts_with(snapshot))
        .find_map(|dir| checkouts.get(dir).cloned())
}

/// Whether the resolved root `canonical_root` is in a registered audit
/// snapshot, so that [`checkout_path`] can accept a path outside the root.
/// Without one, a reader does not resolve a path that leaves its root.
pub(crate) fn has_checkout_for(canonical_root: &Path) -> bool {
    CHECKOUTS.get().is_some() && relation_of(dunce::simplified(canonical_root)).is_some()
}

/// Record the checkout relation of the directory `dir` of an audit snapshot.
/// A later call for the same directory replaces the relation. A directory
/// outside every audit snapshot is not recorded. The owner of the snapshot
/// calls [`forget_snapshot_checkout`] before it removes the snapshot.
pub fn register_snapshot_checkout(dir: &Path, checkout: SnapshotCheckout) {
    let Ok(dir) = dunce::canonicalize(dir) else {
        return;
    };
    if crate::audit_snapshot::snapshot_root(&dir).is_none() {
        return;
    }
    if let Ok(mut checkouts) = CHECKOUTS.get_or_init(RwLock::default).write() {
        checkouts.insert(dir, Arc::new(checkout));
    }
}

/// Forget the checkout relation of the snapshot directory `dir` and of each
/// registered directory below it.
pub fn forget_snapshot_checkout(dir: &Path) {
    let Some(checkouts) = CHECKOUTS.get() else {
        return;
    };
    let resolved = dunce::canonicalize(dir).ok();
    if let Ok(mut checkouts) = checkouts.write() {
        checkouts.retain(|key, _| {
            !(key.starts_with(dir) || resolved.as_deref().is_some_and(|dir| key.starts_with(dir)))
        });
    }
}

/// The checkout relation of the registered snapshot directory that holds
/// `root`. `None` when `root` is outside every audit snapshot, or when no
/// registered directory holds it.
#[must_use]
pub fn snapshot_checkout(root: &Path) -> Option<SnapshotCheckout> {
    CHECKOUTS.get()?;
    let root = dunce::canonicalize(root).ok()?;
    relation_of(&root).map(Arc::unwrap_or_clone)
}

/// The resolved snapshot root directory and shared checkout relation for
/// `root`, when `root` lies inside a registered audit snapshot.
#[must_use]
pub fn snapshot_checkout_arc(root: &Path) -> Option<(PathBuf, Arc<SnapshotCheckout>)> {
    CHECKOUTS.get()?;
    let root = dunce::canonicalize(root).ok()?;
    let snapshot_top = crate::audit_snapshot::snapshot_root(&root)?.to_path_buf();
    let relation = relation_of(&root)?;
    Some((snapshot_top, relation))
}

impl SnapshotCheckout {
    /// Map a resolved checkout path `real` back to its path in the base
    /// snapshot when a recorded overlay link leads to `real`, or when the
    /// snapshot holds a base version of `real`. Returns `None` when `real` is
    /// already inside `snapshot_top` or does not map into the snapshot.
    #[must_use]
    pub fn map_checkout_path(&self, snapshot_top: &Path, real: &Path) -> Option<PathBuf> {
        let real = dunce::simplified(real);
        if real.starts_with(snapshot_top) {
            return None;
        }
        for link in &self.links {
            if let Ok(relative) = real.strip_prefix(&link.checkout) {
                let mapped = link.snapshot.join(relative);
                if dunce::canonicalize(&mapped).ok().as_deref() == Some(real) {
                    return Some(mapped);
                }
            }
        }
        if let Some(tree) = &self.tree
            && let Ok(relative) = real.strip_prefix(&tree.checkout)
            && let Ok(base) = dunce::canonicalize(tree.snapshot.join(relative))
            && base.starts_with(&tree.snapshot)
        {
            return Some(base);
        }
        None
    }
}

/// Where a path of a base snapshot that resolves outside the snapshot may be
/// read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckoutPath {
    /// An installed package or a generated file. The snapshot has no version
    /// of its own, so the base pass reads the file of the checkout.
    Shared {
        /// The resolved directory of the checkout that stands for the read
        /// root. The file is below it.
        root: PathBuf,
        /// The resolved path in the checkout.
        path: PathBuf,
    },
    /// A file of the checkout that the snapshot holds in its base version,
    /// such as a workspace package that a `node_modules` link points to.
    BaseVersion(PathBuf),
}

/// The readable place of `target` for a read below `canonical_root`.
///
/// `canonical_root` is the resolved root of a guarded read, and `target` is
/// a resolved path outside it. The result is `None` when:
///
/// - `canonical_root` is not in a registered audit snapshot, so a project
///   outside every snapshot keeps its read scope;
/// - the directory of the checkout that `canonical_root` stands for does not
///   hold `target`, so the base pass reads no path that the head pass may not
///   read;
/// - no link of the snapshot leads to `target` and the snapshot has no base
///   version of it.
#[must_use]
pub fn checkout_path(canonical_root: &Path, target: &Path) -> Option<CheckoutPath> {
    CHECKOUTS.get()?;
    // `std::fs::canonicalize` gives verbatim paths on Windows. The registry
    // holds simplified paths.
    let canonical_root = dunce::simplified(canonical_root);
    let target = dunce::simplified(target);
    let relation = relation_of(canonical_root)?;
    let tree = relation.tree.as_ref()?;
    let root = match canonical_root.strip_prefix(&tree.snapshot) {
        Ok(inside) => tree.checkout.join(inside),
        Err(_) if tree.snapshot.starts_with(canonical_root) => tree.checkout.clone(),
        Err(_) => return None,
    };
    if !target.starts_with(&root) {
        return None;
    }
    let shared = || CheckoutPath::Shared {
        root: root.clone(),
        path: target.to_path_buf(),
    };
    // The snapshot links this directory as a whole, so it has no version of
    // its own. The check saves a failed lookup for each installed manifest.
    if relation
        .links
        .iter()
        .any(|link| link.checkout.ends_with("node_modules") && target.starts_with(&link.checkout))
    {
        return Some(shared());
    }
    if let Ok(inside) = target.strip_prefix(&tree.checkout)
        && let Ok(base) = dunce::canonicalize(tree.snapshot.join(inside))
        && base.starts_with(canonical_root)
    {
        return Some(CheckoutPath::BaseVersion(base));
    }
    relation
        .links
        .iter()
        .any(|link| target.starts_with(&link.checkout))
        .then(shared)
}

/// The path of the checkout that `path`, a path in a registered audit
/// snapshot, stands for. The result keeps the links of `path`, so it names the
/// lookup and not the file that the lookup gives. `None` when `path` is outside
/// the directory of the snapshot that stands for the checkout.
#[must_use]
pub fn path_in_checkout(path: &Path) -> Option<PathBuf> {
    CHECKOUTS.get()?;
    let place = |path: &Path| {
        let relation = relation_of(path)?;
        let tree = relation.tree.as_ref()?;
        let inside = path.strip_prefix(&tree.snapshot).ok()?;
        Some(tree.checkout.join(inside))
    };
    // The registry has resolved directories. The snapshot of an audit has such
    // a path already, so the common case makes no system call.
    place(path).or_else(|| {
        let snapshot = crate::audit_snapshot::snapshot_root(path)?;
        let resolved = dunce::canonicalize(snapshot).ok()?;
        place(&resolved.join(path.strip_prefix(snapshot).ok()?))
    })
}

/// True when the base pass reads `target`, a resolved path outside
/// `canonical_root`, from the checkout (see [`CheckoutPath::Shared`]).
#[must_use]
pub fn is_shared_with_checkout(canonical_root: &Path, target: &Path) -> bool {
    matches!(
        checkout_path(canonical_root, target),
        Some(CheckoutPath::Shared { .. })
    )
}

/// True when the resolved path `target` is below `canonical_root`, or is
/// shared with the checkout (see [`is_shared_with_checkout`]).
#[must_use]
pub fn is_inside_or_shared(canonical_root: &Path, target: &Path) -> bool {
    target.starts_with(canonical_root) || is_shared_with_checkout(canonical_root, target)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::DirBuilderExt as _;

    /// A new audit snapshot. Only a directory in the temp dir is one.
    fn snapshot_fixture() -> (tempfile::TempDir, PathBuf) {
        let parent = std::env::temp_dir().join(crate::audit_snapshot::snapshot_dir_name());
        // An audit refuses this directory when other users have access to it.
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&parent)
            .expect("snapshot directory of the user");
        let snapshot = tempfile::Builder::new()
            .prefix(crate::audit_snapshot::SNAPSHOT_NAME_PREFIX)
            .tempdir_in(parent)
            .expect("snapshot");
        let path = dunce::canonicalize(snapshot.path()).expect("resolved snapshot");
        (snapshot, path)
    }

    fn relation(checkout: &Path) -> SnapshotCheckout {
        SnapshotCheckout {
            links: vec![SnapshotLink {
                snapshot: PathBuf::from("/snapshot/node_modules"),
                checkout: checkout.join("node_modules"),
            }],
            tree: None,
        }
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_directory_outside_every_snapshot_is_not_recorded() {
        let dir = tempfile::tempdir().expect("temp dir");
        register_snapshot_checkout(dir.path(), relation(Path::new("/checkout")));
        assert_eq!(snapshot_checkout(dir.path()), None);
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_snapshot_directory_gives_its_relation_until_it_is_forgotten() {
        let (_snapshot, snapshot) = snapshot_fixture();
        let package = snapshot.join("packages").join("app");
        std::fs::create_dir_all(&package).expect("snapshot");
        let (_other, other) = snapshot_fixture();
        let expected = relation(Path::new("/checkout"));

        register_snapshot_checkout(&snapshot, expected.clone());

        assert_eq!(snapshot_checkout(&snapshot), Some(expected.clone()));
        assert_eq!(snapshot_checkout(&package), Some(expected));
        assert_eq!(snapshot_checkout(&other), None);

        forget_snapshot_checkout(&snapshot);
        assert_eq!(snapshot_checkout(&package), None);
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_snapshot_reads_shared_packages_and_its_own_version_of_tracked_files() {
        let temp = tempfile::tempdir().expect("temp dir");
        let temp = dunce::canonicalize(temp.path()).expect("resolved temp dir");
        let checkout = temp.join("checkout");
        let (_snapshot, snapshot) = snapshot_fixture();
        for dir in ["node_modules/pkg", "packages/lib", "packages/new"] {
            std::fs::create_dir_all(checkout.join(dir)).expect("checkout");
        }
        std::fs::create_dir_all(snapshot.join("packages/lib")).expect("snapshot");
        std::os::unix::fs::symlink(checkout.join("node_modules"), snapshot.join("node_modules"))
            .expect("link");
        register_snapshot_checkout(
            &snapshot,
            SnapshotCheckout {
                links: vec![SnapshotLink {
                    snapshot: snapshot.join("node_modules"),
                    checkout: checkout.join("node_modules"),
                }],
                tree: Some(SnapshotLink {
                    snapshot: snapshot.clone(),
                    checkout: checkout.clone(),
                }),
            },
        );

        let package = checkout.join("node_modules/pkg");
        assert_eq!(
            checkout_path(&snapshot, &package),
            Some(CheckoutPath::Shared {
                root: checkout.clone(),
                path: package.clone(),
            })
        );
        assert_eq!(
            checkout_path(&snapshot, &checkout.join("packages/lib")),
            Some(CheckoutPath::BaseVersion(snapshot.join("packages/lib")))
        );
        // Only the head has this package.
        assert_eq!(
            checkout_path(&snapshot, &checkout.join("packages/new")),
            None
        );
        // The head pass of `packages/lib` may not read the root install.
        assert_eq!(
            checkout_path(&snapshot.join("packages/lib"), &package),
            None
        );
        assert_eq!(checkout_path(&snapshot, &temp.join("elsewhere")), None);
        assert_eq!(checkout_path(&checkout, &package), None);

        forget_snapshot_checkout(&snapshot);
        assert_eq!(checkout_path(&snapshot, &package), None);
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn map_checkout_path_anchors_linked_ignored_outputs_and_base_files_in_snapshot() {
        let temp = tempfile::tempdir().expect("temp dir");
        let temp = dunce::canonicalize(temp.path()).expect("resolved temp dir");
        let checkout = temp.join("checkout");
        let (_snapshot, snapshot) = snapshot_fixture();
        std::fs::create_dir_all(checkout.join("packages/types/dist/src")).expect("checkout dist");
        std::fs::create_dir_all(checkout.join("packages/types/src")).expect("checkout src");
        std::fs::create_dir_all(checkout.join("packages/head-only/src")).expect("head-only");
        std::fs::create_dir_all(snapshot.join("packages/types/src")).expect("snapshot src");
        let checkout_dts = checkout.join("packages/types/dist/src/index.d.ts");
        let checkout_src = checkout.join("packages/types/src/index.ts");
        let head_only_src = checkout.join("packages/head-only/src/index.ts");
        let snapshot_src = snapshot.join("packages/types/src/index.ts");
        std::fs::write(
            &checkout_dts,
            "export declare const enum Kind { Open = 1 }\n",
        )
        .unwrap();
        std::fs::write(&checkout_src, "export const enum Kind { Open = 1 }\n").unwrap();
        std::fs::write(&head_only_src, "export const added = 1;\n").unwrap();
        std::fs::write(&snapshot_src, "export const enum Kind { Open = 1 }\n").unwrap();
        std::os::unix::fs::symlink(
            checkout.join("packages/types/dist"),
            snapshot.join("packages/types/dist"),
        )
        .expect("link ignored output");

        let relation = SnapshotCheckout {
            links: vec![SnapshotLink {
                snapshot: snapshot.join("packages/types"),
                checkout: checkout.join("packages/types"),
            }],
            tree: Some(SnapshotLink {
                snapshot: snapshot.clone(),
                checkout: checkout.clone(),
            }),
        };

        assert_eq!(
            relation.map_checkout_path(&snapshot, &checkout_dts),
            Some(snapshot.join("packages/types/dist/src/index.d.ts")),
            "linked ignored build output maps back into the snapshot"
        );
        assert_eq!(
            relation.map_checkout_path(&snapshot, &checkout_src),
            Some(snapshot_src.clone()),
            "tracked file maps to its base version in the snapshot"
        );
        assert_eq!(
            relation.map_checkout_path(&snapshot, &head_only_src),
            None,
            "head-only file does not map into the snapshot"
        );
        assert_eq!(
            relation.map_checkout_path(&snapshot, &snapshot_src),
            None,
            "path already inside the snapshot needs no remapping"
        );
    }
}
