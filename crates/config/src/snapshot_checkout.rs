//! The checkout of an audit base snapshot.
//!
//! An audit analyzes its base in a snapshot directory below the temp dir
//! (see [`fallow_types::audit_snapshot`]). The snapshot links its
//! `node_modules` directories (and copies or links its generated context) to
//! the checkout of the user. A reader that follows such a link must read the
//! link target in the checkout, and must see the target at its path in the
//! snapshot, the same as the head pass sees it in the checkout. The registry
//! below records these pairs for each snapshot, while the snapshot exists.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use rustc_hash::FxHashMap;

/// A path of a base snapshot and the path of the checkout that it stands
/// for. Both paths are resolved. Most pairs are directories, and the link
/// to an ignored file is a pair of files.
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
    /// links to (or copies) a directory of the checkout, and each link of
    /// the snapshot to a path that Git ignores in a workspace package of the
    /// checkout. A reader may read the checkout path.
    pub links: Vec<SnapshotLink>,
    /// The directory of the snapshot that stands for the read scope base of
    /// the checkout, and that base. A tracked file of the checkout has its
    /// base version at the same relative path in the snapshot. This pair
    /// gives no read access.
    pub tree: Option<SnapshotLink>,
}

/// The checkout relation of each registered snapshot directory, by the
/// resolved directory.
static CHECKOUTS: OnceLock<Mutex<FxHashMap<PathBuf, SnapshotCheckout>>> = OnceLock::new();

/// Record the checkout relation of the directory `dir` of an audit snapshot.
/// A later call for the same directory replaces the relation. A directory
/// outside every audit snapshot is not recorded. The owner of the snapshot
/// calls [`forget_snapshot_checkout`] before it removes the snapshot.
pub fn register_snapshot_checkout(dir: &Path, checkout: SnapshotCheckout) {
    let Ok(dir) = dunce::canonicalize(dir) else {
        return;
    };
    if fallow_types::audit_snapshot::snapshot_root(&dir).is_none() {
        return;
    }
    if let Ok(mut checkouts) = CHECKOUTS.get_or_init(Mutex::default).lock() {
        checkouts.insert(dir, checkout);
    }
}

/// Forget the checkout relation of the snapshot directory `dir` and of each
/// registered directory below it.
pub fn forget_snapshot_checkout(dir: &Path) {
    let Some(checkouts) = CHECKOUTS.get() else {
        return;
    };
    let resolved = dunce::canonicalize(dir).ok();
    if let Ok(mut checkouts) = checkouts.lock() {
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
    let checkouts = CHECKOUTS.get()?;
    let root = dunce::canonicalize(root).ok()?;
    let snapshot = fallow_types::audit_snapshot::snapshot_root(&root)?;
    let checkouts = checkouts.lock().ok()?;
    root.ancestors()
        .take_while(|dir| dir.starts_with(snapshot))
        .find_map(|dir| checkouts.get(dir).cloned())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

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
    fn a_directory_outside_every_snapshot_is_not_recorded() {
        let dir = tempfile::tempdir().expect("temp dir");
        register_snapshot_checkout(dir.path(), relation(Path::new("/checkout")));
        assert_eq!(snapshot_checkout(dir.path()), None);
    }

    #[test]
    fn a_snapshot_directory_gives_its_relation_until_it_is_forgotten() {
        let temp = tempfile::tempdir().expect("temp dir");
        let snapshot = temp
            .path()
            .join(fallow_types::audit_snapshot::snapshot_dir_name())
            .join(format!(
                "{}relation-test",
                fallow_types::audit_snapshot::SNAPSHOT_NAME_PREFIX
            ));
        let package = snapshot.join("packages").join("app");
        std::fs::create_dir_all(&package).expect("snapshot");
        let other = snapshot.with_file_name(format!(
            "{}other",
            fallow_types::audit_snapshot::SNAPSHOT_NAME_PREFIX
        ));
        std::fs::create_dir_all(&other).expect("other snapshot");
        let expected = relation(Path::new("/checkout"));

        register_snapshot_checkout(&snapshot, expected.clone());

        assert_eq!(snapshot_checkout(&snapshot), Some(expected.clone()));
        assert_eq!(snapshot_checkout(&package), Some(expected));
        assert_eq!(snapshot_checkout(&other), None);

        forget_snapshot_checkout(&snapshot);
        assert_eq!(snapshot_checkout(&package), None);
    }
}
