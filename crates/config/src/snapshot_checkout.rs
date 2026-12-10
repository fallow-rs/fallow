//! The checkout of an audit base snapshot.
//!
//! An audit analyzes its base in a snapshot directory below the temp dir
//! (see [`fallow_types::audit_snapshot`]). The snapshot links its
//! `node_modules` directories to the checkout of the user. The read scope of
//! the snapshot root does not hold these link targets, so a reader that
//! follows a link must also accept the read scope of the checkout. That scope
//! is the scope of the head pass, so the base pass reads no file that the
//! head pass may not read.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use rustc_hash::FxHashMap;

/// The checkout of each registered snapshot directory, by the resolved
/// snapshot directory.
static CHECKOUTS: OnceLock<Mutex<FxHashMap<PathBuf, PathBuf>>> = OnceLock::new();

/// Record that the directory `linked` in an audit snapshot links its
/// dependency directories to the checkout at `checkout`. A directory outside
/// every audit snapshot is not recorded.
pub fn register_snapshot_checkout(linked: &Path, checkout: &Path) {
    let Ok(linked) = dunce::canonicalize(linked) else {
        return;
    };
    if fallow_types::audit_snapshot::snapshot_root(&linked).is_none() {
        return;
    }
    if let Ok(mut checkouts) = CHECKOUTS.get_or_init(Mutex::default).lock() {
        checkouts.insert(linked, checkout.to_path_buf());
    }
}

/// The read scope base of the checkout (see
/// [`crate::project_scope_base`]) whose dependency directories the audit
/// snapshot of `root` links to. `None` when `root` is outside every audit
/// snapshot, or when no registered snapshot directory holds `root`.
#[must_use]
pub fn snapshot_checkout_scope(root: &Path) -> Option<PathBuf> {
    let checkouts = CHECKOUTS.get()?;
    let root = dunce::canonicalize(root).ok()?;
    let snapshot = fallow_types::audit_snapshot::snapshot_root(&root)?;
    let checkout = {
        let checkouts = checkouts.lock().ok()?;
        root.ancestors()
            .take_while(|dir| dir.starts_with(snapshot))
            .find_map(|dir| checkouts.get(dir).cloned())?
    };
    Some(crate::project_scope_base(&checkout))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_directory_outside_every_snapshot_has_no_checkout_scope() {
        let dir = tempfile::tempdir().expect("temp dir");
        let checkout = tempfile::tempdir().expect("checkout");
        register_snapshot_checkout(dir.path(), checkout.path());
        assert_eq!(snapshot_checkout_scope(dir.path()), None);
    }

    #[test]
    fn a_snapshot_root_and_its_subdirectories_get_the_checkout_scope() {
        let temp = tempfile::tempdir().expect("temp dir");
        let snapshot = temp
            .path()
            .join(fallow_types::audit_snapshot::snapshot_dir_name())
            .join(format!(
                "{}scope-test",
                fallow_types::audit_snapshot::SNAPSHOT_NAME_PREFIX
            ));
        let package = snapshot.join("packages").join("app");
        std::fs::create_dir_all(&package).expect("snapshot");
        let other = snapshot.with_file_name(format!(
            "{}other",
            fallow_types::audit_snapshot::SNAPSHOT_NAME_PREFIX
        ));
        std::fs::create_dir_all(&other).expect("other snapshot");
        let checkout = tempfile::tempdir().expect("checkout");
        std::fs::create_dir(checkout.path().join(".git")).expect("git dir");
        let checkout = dunce::canonicalize(checkout.path()).expect("resolve checkout");

        register_snapshot_checkout(&snapshot, &checkout);

        assert_eq!(snapshot_checkout_scope(&snapshot), Some(checkout.clone()));
        assert_eq!(snapshot_checkout_scope(&package), Some(checkout));
        assert_eq!(snapshot_checkout_scope(&other), None);
    }
}
