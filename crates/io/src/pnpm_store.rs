//! Recognize a package file of a pnpm global virtual store.
//!
//! With `enableGlobalVirtualStore` or `virtualStoreType: global`, pnpm keeps
//! each package in
//! `<store>/links/[<scope>/]<name>/<version>/<hash>/node_modules/<name>` and
//! links it into the `node_modules` of the project. Such a package is outside
//! the project, but it is an installed dependency, so a guarded read accepts
//! it. A read through a `node_modules` link to any other place outside the
//! project stays refused.

use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

use crate::canonical_cache::{canonicalize, canonicalize_dir};
use crate::path_guard::lexically_normalized;
use crate::read_guard::read_bytes_bounded;

const NODE_MODULES: &str = "node_modules";

/// The shortest hash in a store path that counts.
const MIN_HASH_LENGTH: usize = 16;

/// The `links` directory of the pnpm store that holds the resolved path
/// `real`, or `None` for a path that is not in a package of a pnpm store.
#[must_use]
pub fn links_dir(real: &Path) -> Option<PathBuf> {
    let links = real
        .ancestors()
        .skip(1)
        .filter(|dir| dir.file_name() == Some(OsStr::new(NODE_MODULES)))
        .find_map(links_dir_of_modules)?;
    is_store_root(links.parent()?).then(|| links.to_path_buf())
}

/// The `links` directory above the `node_modules` directory of a store entry.
fn links_dir_of_modules(modules: &Path) -> Option<&Path> {
    let hash = modules.parent()?;
    let is_hash = hash.file_name()?.to_str().is_some_and(|name| {
        name.len() >= MIN_HASH_LENGTH && name.bytes().all(|byte| byte.is_ascii_hexdigit())
    });
    if !is_hash {
        return None;
    }
    let holder = hash.parent()?.parent()?.parent()?;
    let name = holder.file_name()?.to_str()?;
    let links = if name.starts_with('@') {
        holder.parent()?
    } else {
        holder
    };
    (links.file_name()? == "links").then_some(links)
}

/// True for the layout of a pnpm store: a `files` directory beside `index.db`
/// (pnpm 11 and later) or beside an `index` directory (pnpm 10).
fn is_store_root(dir: &Path) -> bool {
    let metadata = |name: &str| dir.join(name).symlink_metadata().ok();
    metadata("files").is_some_and(|files| files.is_dir())
        && (metadata("index.db").is_some_and(|index| index.is_file())
            || metadata("index").is_some_and(|index| index.is_dir()))
}

/// The resolved path of the store file that the absolute `path` names through
/// a `node_modules` directory of the project, or `None` when `path` names no
/// such file.
///
/// The directory that holds the first `node_modules` segment of `path` must
/// resolve inside `resolved_base`, the resolved read scope base of the
/// project. So a path that names the store directly is refused. On Windows,
/// `resolved_base` can have the `\\?\` prefix of `std::fs::canonicalize`,
/// which [`canonicalize_dir`] does not add.
#[must_use]
pub fn linked_package_file(resolved_base: &Path, path: &Path) -> Option<PathBuf> {
    let resolved_base = dunce::simplified(resolved_base);
    let holder = node_modules_holder(&lexically_normalized(path))?;
    if !canonicalize_dir(&holder).is_ok_and(|holder| holder.starts_with(resolved_base)) {
        return None;
    }
    let target = canonicalize(path).ok()?;
    is_package_file(path, &target).then_some(target)
}

/// The content of the store file that [`linked_package_file`] accepts for
/// `path`, or `None` when it accepts no file or the bounded read fails.
#[must_use]
pub fn read_linked_package_file(
    resolved_base: &Path,
    path: &Path,
    max_bytes: u64,
) -> Option<Vec<u8>> {
    linked_package_file(resolved_base, path)?;
    read_bytes_bounded(path, max_bytes).ok()
}

/// True when `target`, the resolved form of `path`, is a file or directory of
/// a store package with the name that `path` ends with. The name check stops
/// a `package.json` link to another file of the store.
#[must_use]
pub fn is_package_file(path: &Path, target: &Path) -> bool {
    target.file_name() == path.file_name() && links_dir(target).is_some()
}

/// The directory that holds the first `node_modules` segment of `path`.
fn node_modules_holder(path: &Path) -> Option<PathBuf> {
    let mut holder = PathBuf::new();
    for component in path.components() {
        if component == Component::Normal(OsStr::new(NODE_MODULES)) {
            return Some(holder);
        }
        holder.push(component);
    }
    None
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    const HASH: &str = "0123456789abcdef0123456789abcdef";

    fn write(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "{}").unwrap();
    }

    fn link(target: &Path, link: &Path) {
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(target, link).unwrap();
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn only_a_store_file_behind_a_project_link_is_accepted() {
        let dir = tempfile::tempdir().unwrap();
        let outer = dunce::canonicalize(dir.path()).unwrap();
        let root = outer.join("project");
        let store = outer.join("store/v11");
        std::fs::create_dir_all(store.join("files")).unwrap();
        write(&store.join("index.db"));
        let modules = |entry: &str| {
            store
                .join("links")
                .join(entry)
                .join(HASH)
                .join("node_modules")
        };
        let plain = modules("@/lib/1.0.0").join("lib");
        let scoped = modules("@scope/lib/1.0.0").join("@scope/lib");
        write(&plain.join("package.json"));
        write(&scoped.join("package.json"));
        write(&outer.join("secret/package.json"));
        link(&plain, &root.join("node_modules/lib"));
        link(&scoped, &root.join("packages/a/node_modules/@scope/lib"));
        link(&outer.join("secret"), &root.join("node_modules/secret"));

        let file = |path: &str| linked_package_file(&root, &root.join(path));
        assert_eq!(
            file("node_modules/lib/package.json"),
            Some(plain.join("package.json"))
        );
        assert_eq!(
            file("packages/a/node_modules/@scope/lib/package.json"),
            Some(scoped.join("package.json"))
        );
        assert_eq!(file("node_modules/secret/package.json"), None);
        assert_eq!(file("node_modules/../../secret/package.json"), None);
        assert_eq!(
            file("node_modules/lib/../../../../../../../../../secret/package.json"),
            None
        );
        assert_eq!(
            linked_package_file(&root, &plain.join("package.json")),
            None
        );

        // A link in the package that leaves the store, or that gives a
        // manifest name to another file of the store.
        link(
            &outer.join("secret/package.json"),
            &plain.join("escape/package.json"),
        );
        link(&store.join("index.db"), &plain.join("index/index.db"));
        write(&plain.join("other.json"));
        link(
            &plain.join("other.json"),
            &plain.join("renamed/package.json"),
        );
        assert_eq!(file("node_modules/lib/escape/package.json"), None);
        assert_eq!(file("node_modules/lib/index/index.db"), None);
        assert_eq!(file("node_modules/lib/renamed/package.json"), None);

        // The same layout without a store index is not a pnpm store.
        std::fs::remove_file(store.join("index.db")).unwrap();
        assert_eq!(file("node_modules/lib/package.json"), None);
    }
}
