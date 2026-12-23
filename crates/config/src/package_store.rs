//! The global virtual store of pnpm that a project uses.
//!
//! With a global virtual store, each dependency link of a project goes to an
//! entry outside the project:
//!
//! ```text
//! <store>/v11/links/@types/node/26.6.12/<64 hex digits>/node_modules/@types/node
//! <store>/v11/links/@/typescript/7.0.2/<64 hex digits>/node_modules/typescript
//! ```
//!
//! The type-aware companion reads the types of the dependencies, so its read
//! scope must include these entries and nothing else of the store or the
//! file system.

use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use rustc_hash::FxHashMap;

/// The file in the `node_modules` directory of an install that names the
/// virtual store. pnpm writes it on each install.
const MODULES_STATE: &str = ".modules.yaml";

/// The file in the root directory of a pnpm workspace.
const PNPM_WORKSPACE: &str = "pnpm-workspace.yaml";

/// The size limit for [`MODULES_STATE`]. It lists each hoisted package.
const MAX_MODULES_STATE_BYTES: u64 = 64 * 1024 * 1024;

const ENTRY_HASH_LENGTH: usize = 64;

/// The resolved `links` directory of the pnpm global virtual store that the
/// install of `root` uses, or `None`.
///
/// `node_modules/.modules.yaml` of `root` decides, or that file of the pnpm
/// workspace root of `root`. A repository can commit that file, so its text
/// gives no access on its own. The store counts only when these conditions
/// are true:
///
/// - It is outside the project (see [`StorePlace`]). A repository can
///   commit a store, and the user owns each file of a clone. The files of a
///   store in the project are in the read scope as project files.
/// - No other user can change it
///   ([`fallow_io::read_scope::is_private_store`]). So the result on Windows
///   is `None`.
///
/// An audit base snapshot has the install of the checkout. So a store in the
/// checkout is outside the snapshot, and the result names it without the
/// owner rule: the head pass reads the same files as project files.
#[must_use]
pub fn pnpm_package_store(root: &Path) -> Option<PathBuf> {
    let root = dunce::canonicalize(root).ok()?;
    let base = crate::project_scope_base(&root);
    let workspace_root = root
        .ancestors()
        .take_while(|dir| dir.starts_with(&base))
        .find(|dir| dir.join(PNPM_WORKSPACE).is_file());
    let modules = std::iter::once(root.as_path())
        .chain(workspace_root)
        .map(|dir| dir.join("node_modules"))
        .find(|modules| modules.join(MODULES_STATE).is_file())?;
    // The `node_modules` directory of a base snapshot can hold a link to the
    // state file of the checkout, and a relative store path starts there.
    let state_file = dunce::canonicalize(modules.join(MODULES_STATE)).ok()?;
    let modules = state_file.parent()?;
    if !fallow_io::snapshot_checkout::is_inside_or_shared(&base, modules) {
        return None;
    }
    let state =
        fallow_io::read_guard::read_bytes_inside(modules, &state_file, MAX_MODULES_STATE_BYTES)
            .ok()?;
    let state = crate::yaml::parse(std::str::from_utf8(&state).ok()?).ok()?;
    let links = state.root().get("virtualStoreDir")?.as_str()?.to_owned();
    let links = dunce::canonicalize(modules.join(links)).ok()?;
    let version = links.parent()?;
    let is_global =
        links.file_name()? == "links" && is_store_version(version.file_name()?.to_str()?);
    let is_allowed = match place_of(&links, &root, &base) {
        StorePlace::Project => false,
        StorePlace::CheckoutOfSnapshot => true,
        StorePlace::Outside => is_private_store(&links),
    };
    (is_global && is_allowed).then_some(links)
}

/// Where a package store is, seen from an analysis root.
enum StorePlace {
    /// In the scope base of the root.
    Project,
    /// In the checkout of the audit base snapshot that holds the root.
    CheckoutOfSnapshot,
    Outside,
}

fn place_of(links: &Path, root: &Path, base: &Path) -> StorePlace {
    let checkout = fallow_io::snapshot_checkout::snapshot_checkout(root)
        .and_then(|snapshot| snapshot.tree)
        .map(|tree| tree.checkout);
    if links.starts_with(base) {
        StorePlace::Project
    } else if checkout.is_some_and(|dir| links.starts_with(dir)) {
        StorePlace::CheckoutOfSnapshot
    } else {
        StorePlace::Outside
    }
}

/// [`fallow_io::read_scope::is_private_store`], with one check for each store
/// in a process. So the companion and the check of its response use the same
/// result. A process that runs for a long time, such as the LSP server, sees a
/// change of the owner or the mode only after a restart.
fn is_private_store(links: &Path) -> bool {
    static CHECKED: Mutex<Option<FxHashMap<PathBuf, bool>>> = Mutex::new(None);
    let mut checked = CHECKED.lock().unwrap_or_else(PoisonError::into_inner);
    *checked
        .get_or_insert_default()
        .entry(links.to_path_buf())
        .or_insert_with(|| fallow_io::read_scope::is_private_store(links))
}

/// The name of a versioned store directory, such as `v11`.
fn is_store_version(name: &str) -> bool {
    name.strip_prefix('v').is_some_and(|digits| {
        !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
    })
}

/// True when the resolved `path` is below the `node_modules` directory of an
/// entry of the store `links` from [`pnpm_package_store`]:
/// `<links>/<scope>/<name>/<version>/<64 hex digits>/node_modules/<path>`.
/// The scope of a package without one is `@`.
///
/// The companion has the same rule in `read-scope.mjs`.
#[must_use]
pub fn is_store_entry_path(links: &Path, path: &Path) -> bool {
    let Ok(rest) = path.strip_prefix(links) else {
        return false;
    };
    let mut names = rest.components().map(|component| match component {
        Component::Normal(name) => name.to_str(),
        _ => None,
    });
    let mut next = || names.next().flatten();
    let (Some(scope), Some(_name), Some(_version), Some(hash), Some(modules), Some(_file)) =
        (next(), next(), next(), next(), next(), next())
    else {
        return false;
    };
    scope.starts_with('@')
        && hash.len() == ENTRY_HASH_LENGTH
        && hash
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        && modules == "node_modules"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str) -> String {
        format!("{name}/1.0.0/{}/node_modules", "0a".repeat(32))
    }

    #[test]
    fn only_a_path_below_the_modules_of_an_entry_is_an_entry_path() {
        let links = Path::new("/store/v11/links");
        let allows = |path: &str| is_store_entry_path(links, &links.join(path));
        assert!(allows(&format!("{}/dep/index.d.ts", entry("@/dep"))));
        assert!(allows(&format!(
            "{}/@types/node/index.d.ts",
            entry("@types/node")
        )));
        for path in [
            entry("@/dep"),
            format!("{}/dep/index.d.ts", entry("dep")),
            format!(
                "@/dep/1.0.0/{}/node_modules/dep/index.d.ts",
                "0a".repeat(31)
            ),
            format!(
                "@/dep/1.0.0/{}/node_modules/dep/index.d.ts",
                "0G".repeat(32)
            ),
            format!("@/dep/1.0.0/{}/other/dep/index.d.ts", "0a".repeat(32)),
            format!("@/../../../{}/x", entry("a")),
        ] {
            assert!(!allows(&path), "{path}");
        }
        assert!(!is_store_entry_path(
            links,
            &Path::new("/other/v11/links")
                .join(entry("@/dep"))
                .join("dep/index.d.ts"),
        ));
    }

    #[cfg(unix)]
    mod store {
        use std::os::unix::fs::{PermissionsExt, symlink};

        use super::*;

        struct Layout {
            _dir: tempfile::TempDir,
            base: PathBuf,
            root: PathBuf,
            links: PathBuf,
        }

        /// A project that uses the store `store`, a path from the directory
        /// that holds the project.
        fn layout(store: &str) -> Layout {
            let dir = tempfile::tempdir().expect("temp dir");
            let base = dunce::canonicalize(dir.path()).expect("canonical");
            let root = base.join("project");
            let links = base.join(store).join("links");
            std::fs::create_dir_all(&links).expect("mkdir");
            std::fs::create_dir_all(root.join("node_modules")).expect("mkdir");
            std::fs::create_dir(root.join(".git")).expect("mkdir");
            for dir in links.ancestors().take_while(|dir| *dir != base) {
                chmod(dir, 0o755);
            }
            name_store(&root, &links);
            Layout {
                _dir: dir,
                base,
                root,
                links,
            }
        }

        fn chmod(dir: &Path, mode: u32) {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode)).expect("chmod");
        }

        fn name_store(root: &Path, links: &Path) {
            std::fs::write(
                root.join("node_modules/.modules.yaml"),
                serde_json::json!({ "virtualStoreDir": links }).to_string(),
            )
            .expect("write state");
        }

        #[test]
        #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
        fn only_the_root_and_its_workspace_root_name_the_store() {
            let layout = layout("store/v11");
            let package = layout.root.join("packages/app");
            std::fs::create_dir_all(&package).expect("mkdir");
            assert_eq!(pnpm_package_store(&layout.root), Some(layout.links.clone()));
            assert_eq!(pnpm_package_store(&package), None, "no workspace");
            std::fs::write(layout.root.join("pnpm-workspace.yaml"), "").expect("write");
            assert_eq!(pnpm_package_store(&package), Some(layout.links));
        }

        #[test]
        #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
        fn a_store_that_a_repository_commits_does_not_count() {
            let layout = layout("project/store/v11");
            assert!(fallow_io::read_scope::is_private_store(&layout.links));
            assert_eq!(pnpm_package_store(&layout.root), None);
            let package = layout.root.join("packages/app");
            std::fs::create_dir_all(package.join("node_modules")).expect("mkdir");
            name_store(&package, &layout.links);
            assert_eq!(pnpm_package_store(&package), None, "above the root");
        }

        #[test]
        #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
        fn a_store_that_another_user_can_replace_does_not_count() {
            for shared in [
                "home/store/v11/links",
                "home/store/v11",
                "home/store",
                "home",
            ] {
                let layout = layout("home/store/v11");
                chmod(&layout.base.join(shared), 0o777);
                assert_eq!(pnpm_package_store(&layout.root), None, "{shared}");
            }
            let layout = layout("home/store/v11");
            chmod(&layout.base.join("home"), 0o1777);
            assert_eq!(
                pnpm_package_store(&layout.root),
                Some(layout.links),
                "a sticky directory"
            );
        }

        #[test]
        #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
        fn a_committed_state_file_cannot_name_another_directory() {
            let layout = layout("store/private");
            assert_eq!(pnpm_package_store(&layout.root), None, "no store version");
            name_store(&layout.root, &layout.base.join("store"));
            assert_eq!(pnpm_package_store(&layout.root), None, "no links directory");
        }

        /// A base snapshot of the project, with a `node_modules` directory that
        /// links each entry of the checkout. An audit makes such a directory
        /// when the project has workspace links.
        fn snapshot_of(layout: &Layout) -> PathBuf {
            use fallow_io::audit_snapshot::snapshot_dir_name;
            use fallow_io::snapshot_checkout::{
                SnapshotCheckout, SnapshotLink, register_snapshot_checkout,
            };

            let snapshot = layout
                .base
                .join(snapshot_dir_name())
                .join("fallow-audit-base-store-test");
            let link = SnapshotLink {
                snapshot: snapshot.join("node_modules"),
                checkout: layout.root.join("node_modules"),
            };
            std::fs::create_dir_all(&link.snapshot).expect("mkdir");
            symlink(
                link.checkout.join(".modules.yaml"),
                link.snapshot.join(".modules.yaml"),
            )
            .expect("link");
            register_snapshot_checkout(
                &snapshot,
                SnapshotCheckout {
                    links: vec![link],
                    tree: Some(SnapshotLink {
                        snapshot: snapshot.clone(),
                        checkout: layout.root.clone(),
                    }),
                },
            );
            snapshot
        }

        #[test]
        #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
        fn a_base_snapshot_uses_the_relative_store_path_of_the_checkout() {
            let layout = layout("home/store/v11");
            name_store(&layout.root, Path::new("../../home/store/v11/links"));
            assert_eq!(pnpm_package_store(&layout.root), Some(layout.links.clone()));
            let snapshot = snapshot_of(&layout);
            assert_eq!(pnpm_package_store(&snapshot), Some(layout.links));
        }

        #[test]
        #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
        fn a_base_snapshot_uses_a_store_in_the_checkout() {
            let layout = layout("project/store/v11");
            assert_eq!(pnpm_package_store(&layout.root), None, "project files");
            let snapshot = snapshot_of(&layout);
            assert_eq!(pnpm_package_store(&snapshot), Some(layout.links));
        }

        #[test]
        #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
        fn a_node_modules_link_out_of_the_project_names_no_store() {
            let layout = layout("store/v11");
            let modules = layout.root.join("node_modules");
            let elsewhere = layout.root.with_file_name("elsewhere");
            std::fs::rename(&modules, &elsewhere).expect("move");
            symlink(&elsewhere, &modules).expect("link");
            assert_eq!(pnpm_package_store(&layout.root), None);
        }
    }
}
