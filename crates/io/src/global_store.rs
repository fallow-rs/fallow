//! Recognize a package file of a global package store.
//!
//! Two package managers can keep each package in a store outside the project
//! and link it into the `node_modules` of the project:
//!
//! - pnpm, with `enableGlobalVirtualStore` or `virtualStoreType: global`:
//!   `<store>/links/[<scope>/]<name>/<version>/<hash>/node_modules/<name>`.
//! - Bun, with `linker = "isolated"` and `globalStore = true`:
//!   `<cache>/links/<name>@<version>-<hash>/node_modules/<name>`.
//!
//! Such a package is outside the project, but it is an installed dependency,
//! so a guarded read accepts it. A read through a `node_modules` link to any
//! other place outside the project stays refused.

use std::ffi::OsStr;
use std::fs::FileType;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use crate::canonical_cache::{canonicalize, canonicalize_dir};
use crate::path_guard::lexically_normalized;

const NODE_MODULES: &str = "node_modules";

/// The shortest hash of a pnpm store path that counts, and the exact length of
/// a hash that Bun writes.
const HASH_LENGTH: usize = 16;

/// The `links` directory of the store that holds the resolved path `real`, or
/// `None` for a path that is not in a package of a pnpm or Bun store.
#[must_use]
pub fn links_dir(real: &Path) -> Option<PathBuf> {
    let (links, is_store_root) = real
        .ancestors()
        .skip(1)
        .filter(|dir| dir.file_name() == Some(OsStr::new(NODE_MODULES)))
        .find_map(store_layout)?;
    is_store_root(links.parent()?).then(|| links.to_path_buf())
}

/// A check that a directory is the root of a store.
type IsStoreRoot = fn(&Path) -> bool;

/// The `links` directory above the `node_modules` directory of a store entry,
/// with the root check for the package manager that uses this layout.
fn store_layout(modules: &Path) -> Option<(&Path, IsStoreRoot)> {
    if let Some(links) = pnpm_links_dir(modules) {
        return Some((links, is_pnpm_store_root));
    }
    bun_links_dir(modules).map(|links| (links, is_bun_cache_root as IsStoreRoot))
}

fn is_hex(text: &str) -> bool {
    text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn pnpm_links_dir(modules: &Path) -> Option<&Path> {
    let hash = modules.parent()?;
    let is_hash = hash
        .file_name()?
        .to_str()
        .is_some_and(|name| name.len() >= HASH_LENGTH && is_hex(name));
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
fn is_pnpm_store_root(dir: &Path) -> bool {
    let metadata = |name: &str| dir.join(name).symlink_metadata().ok();
    metadata("files").is_some_and(|files| files.is_dir())
        && (metadata("index.db").is_some_and(|index| index.is_file())
            || metadata("index").is_some_and(|index| index.is_dir()))
}

/// Bun names an entry `<name>@<resolution>-<hash>`, with a `+` for each `/` of
/// the name and of the resolution.
fn bun_links_dir(modules: &Path) -> Option<&Path> {
    let entry = modules.parent()?;
    let (package, hash) = entry.file_name()?.to_str()?.rsplit_once('-')?;
    let is_entry =
        hash.len() == HASH_LENGTH && is_hex(hash) && package.rfind('@').is_some_and(|at| at > 0);
    let links = entry.parent()?;
    (is_entry && links.file_name()? == "links").then_some(links)
}

/// True for the layout of a Bun cache. The cache has no index file, so one of
/// the other items that Bun writes there identifies it: a registry manifest
/// `<hash>.npm` (`<hash>-<hash>.npm` for a registry other than the default), or
/// an unpacked package `<name>@<version>@@@<number>`. The
/// unpacked package of a scoped name is in a directory for the scope.
///
/// `bun pm cache prune` removes the unpacked packages and keeps the
/// manifests. An install with a frozen lockfile writes no manifests.
fn is_bun_cache_root(dir: &Path) -> bool {
    let last = LAST_BUN_CACHE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let is_known = last.is_some_and(|cache| {
        cache.root == dir
            && cache
                .item
                .symlink_metadata()
                .is_ok_and(|metadata| is_bun_item(&cache.item, metadata.file_type()))
    });
    if is_known {
        return true;
    }
    let Some(item) = find_bun_item(dir) else {
        return false;
    };
    let root = dir.to_path_buf();
    *LAST_BUN_CACHE
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(BunCache { root, item }));
    true
}

/// A Bun cache, and the item that identified it.
struct BunCache {
    root: PathBuf,
    item: PathBuf,
}

/// The last Bun cache. A cache can hold thousands of entries and each manifest
/// read checks it, so a check of its one item replaces the directory listing.
static LAST_BUN_CACHE: Mutex<Option<Arc<BunCache>>> = Mutex::new(None);

fn find_bun_item(dir: &Path) -> Option<PathBuf> {
    let mut scopes = Vec::new();
    for (path, kind) in typed_entries(dir) {
        if is_bun_item(&path, kind) {
            return Some(path);
        }
        if kind.is_dir() && file_name(&path).starts_with('@') {
            scopes.push(path);
        }
    }
    scopes
        .iter()
        .flat_map(|scope| typed_entries(scope))
        .find(|(path, kind)| kind.is_dir() && is_bun_unpacked_name(file_name(path)))
        .map(|(path, _)| path)
}

fn typed_entries(dir: &Path) -> impl Iterator<Item = (PathBuf, FileType)> {
    let entries = dir.read_dir().into_iter().flatten().flatten();
    entries.filter_map(|entry| Some((entry.path(), entry.file_type().ok()?)))
}

fn file_name(path: &Path) -> &str {
    path.file_name().and_then(OsStr::to_str).unwrap_or_default()
}

fn is_bun_item(path: &Path, kind: FileType) -> bool {
    let name = file_name(path);
    if kind.is_dir() {
        is_bun_unpacked_name(name)
    } else {
        !kind.is_symlink() && is_bun_manifest_name(name)
    }
}

fn is_bun_manifest_name(name: &str) -> bool {
    let is_hash = |text: &str| text.len() == HASH_LENGTH && is_hex(text);
    name.strip_suffix(".npm").is_some_and(|stem| {
        let (name_hash, registry_hash) = stem.split_once('-').unwrap_or((stem, stem));
        is_hash(name_hash) && is_hash(registry_hash)
    })
}

fn is_bun_unpacked_name(name: &str) -> bool {
    name.rsplit_once("@@@").is_some_and(|(package, version)| {
        !package.is_empty()
            && !version.is_empty()
            && version.bytes().all(|byte| byte.is_ascii_digit())
    })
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
/// `path`, or `None` when it accepts no file or the bounded read fails. The
/// open follows no link below the store, so a link that changes after the
/// check cannot move the read to another file.
#[must_use]
pub fn read_linked_package_file(
    resolved_base: &Path,
    path: &Path,
    max_bytes: u64,
) -> Option<Vec<u8>> {
    let target = linked_package_file(resolved_base, path)?;
    let links = links_dir(&target)?;
    crate::read_guard::read_resolved_inside(path, path, &links, &target, max_bytes).ok()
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

    /// Issue #8156: Bun links `node_modules/<name>` through `node_modules/.bun`
    /// to an entry of its cache.
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_bun_cache_is_a_store_only_with_an_item_that_bun_writes() {
        let dir = tempfile::tempdir().unwrap();
        let outer = dunce::canonicalize(dir.path()).unwrap();
        let root = outer.join("project");
        let cache = outer.join("cache");
        let install = |entry: &str, name: &str| {
            let stored = cache.join("links").join(entry);
            write(&stored.join("node_modules").join(name).join("package.json"));
            let local = root.join("node_modules/.bun").join(entry);
            link(&stored, &local);
            link(
                &local.join("node_modules").join(name),
                &root.join("node_modules").join(name),
            );
        };
        install("lib@1.0.0-0123456789abcdef", "lib");
        install(
            "@scope+ui@1.0.0-rc.1+f4eacebf2041cd4f-82478634913774ae",
            "@scope/ui",
        );
        install("git@github+owner+git+98e8ff1-448a96d812b5eff6", "git");
        let refused = [
            ("short@1.0.0-0123456789abcde", "short"),
            ("staged@1.0.0-0123456789abcdef.tmp-1f", "staged"),
            ("bare-0123456789abcdef", "bare"),
            ("@bare-0123456789abcdef", "scope-only"),
        ];
        for (entry, name) in refused {
            install(entry, name);
        }
        let is_read = |name: &str| {
            let manifest = root.join("node_modules").join(name).join("package.json");
            linked_package_file(&root, &manifest).is_some()
        };

        // Names that are close to the items of a Bun cache.
        std::fs::create_dir_all(cache.join("lib@1.0.0")).unwrap();
        std::fs::create_dir_all(cache.join("lib@1.0.0@@@")).unwrap();
        std::fs::create_dir_all(cache.join("0123456789abcdef.npm")).unwrap();
        write(&cache.join("notes.npm"));
        write(&cache.join("lib@1.0.0@@@1"));
        assert!(!is_read("lib"), "no item of a Bun cache");
        std::fs::remove_dir(cache.join("0123456789abcdef.npm")).unwrap();

        for (item, is_dir) in [
            ("11e2af7323ef853b.npm", false),
            ("11e2af7323ef853b-989bedd61b5fc47e.npm", false),
            ("other@1.0.0@@@1", true),
            ("@scope/ui@1.0.0-4c250f62329be383@@@1", true),
        ] {
            let item = cache.join(item);
            if is_dir {
                std::fs::create_dir_all(&item).unwrap();
            } else {
                write(&item);
            }
            for name in ["lib", "@scope/ui", "git"] {
                assert!(is_read(name), "{name} with {}", item.display());
            }
            for (_, name) in refused {
                assert!(!is_read(name), "{name}");
            }
            assert!(!is_bun_cache_root(&outer), "a directory above the cache");
            if is_dir {
                std::fs::remove_dir(&item).unwrap();
            } else {
                std::fs::remove_file(&item).unwrap();
            }
        }
    }
}
