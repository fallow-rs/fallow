//! Hash of the non-source files and workspace facts that import resolution
//! reads, for the graph-cache mode.
//!
//! The graph-cache manifest fingerprints discovered source files only. The
//! resolver also reads `package.json` (`imports`, `exports`, `name`), Deno
//! configs (`name`, `exports`, import maps) and every `tsconfig.json` and
//! `jsconfig.json` next to a source file or above it, plus its `extends` and
//! `references` chain. An edit to one of these files changes import targets
//! without a change to any source file, so the mode must cover them.
//!
//! The resolver also reads `node_modules`, so an install changes import
//! targets too. A walk of `node_modules` costs too much, so the hash reads the
//! lockfile and the install marker that the package manager writes on each
//! install. Bun writes no install marker, so for a Bun project the hash reads
//! the package names at the top level of `node_modules`. Deno writes no
//! install marker either, so the hash reads the entry names of the Deno
//! store in `node_modules/.deno`. The graph cache payload keys the versions of
//! hoisted Bun packages (see `fallow_graph::installed_versions`).

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use fallow_config::WorkspaceInfo;
use fallow_types::discover::{DiscoveredFile, host_path_text};
use rayon::prelude::*;
use rustc_hash::{FxHashSet, FxHasher};

/// Manifests that the resolver loads from the project root and from each
/// workspace root (package maps, Deno names, exports and import maps).
const PACKAGE_MANIFESTS: &[&str] = &["package.json", "deno.json", "deno.jsonc"];

/// Files that the resolver looks up in every ancestor directory of an
/// importing file: the nearest `package.json` (for `imports`) and the nearest
/// owning `tsconfig.json` or `jsconfig.json`.
const NEAREST_CONFIGS: &[&str] = &["package.json", "tsconfig.json", "jsconfig.json"];

/// Lockfiles and install markers that change when a package manager adds,
/// removes or updates a package in `node_modules`. Each path is relative to
/// the project root or to a workspace root.
///
/// The hash reads the content of each file, not the modification time. A
/// fresh install in CI writes the same content with a new time, so a time
/// would make each restored cache miss. `node_modules/.modules.yaml` of pnpm
/// holds an install timestamp, so the hash reads the copy of the lockfile in
/// `node_modules/.pnpm/lock.yaml` instead.
///
/// Yarn Plug'n'Play writes `.pnp.cjs` and `.pnp.data.json` in place of
/// `node_modules`. The resolver turns on PnP resolution when it finds
/// `.pnp.cjs` at the root or above it. A switch of the Yarn linker can keep
/// `yarn.lock` the same, so the hash reads these files too.
const INSTALL_STATE_FILES: &[&str] = &[
    "package-lock.json",
    "npm-shrinkwrap.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "bun.lock",
    "bun.lockb",
    "deno.lock",
    "node_modules/.package-lock.json",
    "node_modules/.pnpm/lock.yaml",
    "node_modules/.yarn-state.yml",
    "node_modules/.yarn-integrity",
    ".pnp.cjs",
    ".pnp.data.json",
];

/// Lockfiles of Bun. Bun writes no install marker in `node_modules`, so a
/// directory with one of these files keys the package names in its
/// `node_modules` (see [`bun_install_listings`]).
const BUN_LOCKFILES: &[&str] = &["bun.lock", "bun.lockb"];

/// The directory in `node_modules` where the isolated linker of Bun puts one
/// `<name>@<version>` directory for each installed package.
const BUN_STORE_DIR: &str = ".bun";

/// The directory in `node_modules` where Deno, with a `nodeModulesDir`
/// setting, puts one `<name>@<version>` directory for each installed npm
/// package. The top-level entries of `node_modules` are links into it.
const DENO_STORE_DIR: &str = ".deno";

/// Hash the workspace `(name, root)` pairs and the content of every resolver
/// input file. Every path is spelled relative to `root`, so a copy of the
/// project under another absolute path hashes the same.
///
/// The second value holds the resolver input files that the hash covers.
pub fn resolution_inputs(
    root: &Path,
    workspaces: &[WorkspaceInfo],
    files: &[DiscoveredFile],
) -> (u64, FxHashSet<PathBuf>) {
    let mut hasher = FxHasher::default();

    let mut workspace_keys: Vec<(&str, String)> = workspaces
        .iter()
        .map(|ws| (ws.name.as_str(), portable_key(root, &ws.root)))
        .collect();
    workspace_keys.sort_unstable();
    workspace_keys.len().hash(&mut hasher);
    for key in &workspace_keys {
        key.hash(&mut hasher);
    }

    let input_files = collect_input_files(root, workspaces, files);
    let mut inputs: Vec<(String, Vec<u8>)> = input_files
        .par_iter()
        .filter_map(|path| {
            let content = input_fingerprint(root, path)?;
            Some((portable_key(root, path), content))
        })
        .collect();
    inputs.sort_unstable();
    inputs.len().hash(&mut hasher);
    for (key, content) in &inputs {
        key.hash(&mut hasher);
        content.hash(&mut hasher);
    }

    let mut entry_targets = package_entry_target_states(root, workspaces);
    entry_targets.sort_unstable();
    entry_targets.len().hash(&mut hasher);
    for target in &entry_targets {
        target.hash(&mut hasher);
    }

    let mut install_states = node_modules_states(root, workspaces);
    install_states.sort_unstable();
    install_states.len().hash(&mut hasher);
    for state in &install_states {
        state.hash(&mut hasher);
    }

    let mut bun_listings = bun_install_listings(root, workspaces);
    bun_listings.sort_unstable();
    bun_listings.len().hash(&mut hasher);
    for listing in &bun_listings {
        listing.hash(&mut hasher);
    }

    let mut deno_listings = deno_store_listings(root, workspaces);
    deno_listings.sort_unstable();
    deno_listings.len().hash(&mut hasher);
    for listing in &deno_listings {
        listing.hash(&mut hasher);
    }

    (hasher.finish(), input_files)
}

/// The first file of `reads` that is not one of `input_files`, the files that
/// [`resolution_inputs`] hashes.
///
/// The resolver can read a tsconfig file that the walk of this module does not
/// find. The `main` field of a package can name the file, or the file is a
/// parent at the end of a long `extends` chain. An edit to such a file does not
/// change the hash. So the caller must not store a result that depends on it.
pub fn first_uncovered<'a>(
    input_files: &FxHashSet<PathBuf>,
    reads: &'a [PathBuf],
) -> Option<&'a PathBuf> {
    let mut unknown = reads
        .iter()
        .filter(|path| !input_files.contains(*path))
        .peekable();
    unknown.peek()?;
    // The resolver can spell a path with the canonical root, or through the
    // link of an installed workspace package.
    let canonical: FxHashSet<PathBuf> = input_files
        .iter()
        .filter_map(|path| dunce::canonicalize(path).ok())
        .collect();
    unknown.find(|path| !dunce::canonicalize(path).is_ok_and(|path| canonical.contains(&path)))
}

/// Return `(path, exists)` for the `node_modules` directory of the project
/// root and of each workspace root.
///
/// The resolver reports a bare import with a query string as unresolved
/// only when the package is installed, so an install changes the result
/// without an edit to a source file or a manifest. Only the existence keys the
/// mode: a modification time changes on every fresh install in CI and would
/// make each restored cache miss. The lockfiles and install markers in
/// [`INSTALL_STATE_FILES`] key an install into an existing `node_modules`.
fn node_modules_states(root: &Path, workspaces: &[WorkspaceInfo]) -> Vec<(String, bool)> {
    let dirs: Vec<&Path> = std::iter::once(root)
        .chain(workspaces.iter().map(|ws| ws.root.as_path()))
        .collect();
    dirs.par_iter()
        .map(|dir| {
            let path = dir.join("node_modules");
            (portable_key(root, &path), path.is_dir())
        })
        .collect()
}

/// Return `(path, package names)` for the `node_modules` directory next to
/// each Bun lockfile at the project root, at a workspace root, or above the
/// root.
///
/// A Bun install into an existing `node_modules` does not change the lockfile
/// when the lockfile already lists the package, for example after a pull of a
/// lockfile change. The names are the top-level entries, the entries of each
/// `@scope` directory, and the `<name>@<version>` entries of the isolated
/// store. The list does not read file content or a modification time, so a
/// fresh install of the same packages keeps the hash. Other dot entries are
/// tool caches such as `.cache`, so the list skips them.
fn bun_install_listings(root: &Path, workspaces: &[WorkspaceInfo]) -> Vec<(String, Vec<String>)> {
    let dirs: FxHashSet<&Path> = std::iter::once(root)
        .chain(workspaces.iter().map(|ws| ws.root.as_path()))
        .chain(fallow_io::audit_snapshot::lookup_ancestors(root).skip(1))
        .collect();
    dirs.into_par_iter()
        .filter(|dir| BUN_LOCKFILES.iter().any(|name| dir.join(name).is_file()))
        .filter_map(|dir| {
            let node_modules = dir.join("node_modules");
            let names = node_modules_package_names(&node_modules)?;
            Some((portable_key(root, &node_modules), names))
        })
        .collect()
}

/// Return `(path, entry names)` for each Deno store `node_modules/.deno` at
/// the project root, at a workspace root, or above the root.
///
/// A Deno install into an existing `node_modules` does not change
/// `deno.lock` when the lockfile already lists the package. Each store entry
/// name holds the package name and version, so the names key an install, a
/// removal and a version change. Dot entries are Deno state files, such as
/// `.deno.lock` and `.setup-cache.bin`, so the list skips them.
fn deno_store_listings(root: &Path, workspaces: &[WorkspaceInfo]) -> Vec<(String, Vec<String>)> {
    let dirs: FxHashSet<&Path> = std::iter::once(root)
        .chain(workspaces.iter().map(|ws| ws.root.as_path()))
        .chain(fallow_io::audit_snapshot::lookup_ancestors(root).skip(1))
        .collect();
    dirs.into_par_iter()
        .filter_map(|dir| {
            let store = dir.join("node_modules").join(DENO_STORE_DIR);
            let mut names: Vec<String> = dir_entry_names(&store)?
                .into_iter()
                .filter(|name| !name.starts_with('.'))
                .collect();
            names.sort_unstable();
            Some((portable_key(root, &store), names))
        })
        .collect()
}

fn node_modules_package_names(node_modules: &Path) -> Option<Vec<String>> {
    let mut names = Vec::new();
    for name in dir_entry_names(node_modules)? {
        let nested = name.starts_with('@') || name == BUN_STORE_DIR;
        if nested {
            for child in dir_entry_names(&node_modules.join(&name)).unwrap_or_default() {
                names.push(format!("{name}/{child}"));
            }
        } else if !name.starts_with('.') {
            names.push(name);
        }
    }
    names.sort_unstable();
    Some(names)
}

fn dir_entry_names(dir: &Path) -> Option<Vec<String>> {
    let entries = std::fs::read_dir(dir).ok()?;
    Some(
        entries
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect(),
    )
}

/// `package.json` fields whose paths the resolver follows for a package
/// import. `exports` is read separately because it nests.
const PACKAGE_ENTRY_FIELDS: &[&str] = &["main", "module", "types", "typings"];

/// Return `(path, exists)` for every static entry path that the project and
/// workspace `package.json` files name.
///
/// The resolver follows an entry that exists on disk (often build output that
/// discovery ignores) and maps an entry that is absent back to source. A build
/// that creates or removes the output changes the import target without an
/// edit to a source file or a manifest, so the existence of each entry keys
/// the mode too.
fn package_entry_target_states(root: &Path, workspaces: &[WorkspaceInfo]) -> Vec<(String, bool)> {
    let package_dirs: Vec<&Path> = std::iter::once(root)
        .chain(workspaces.iter().map(|ws| ws.root.as_path()))
        .collect();
    package_dirs
        .par_iter()
        .flat_map_iter(|dir| package_entry_targets_for_dir(root, dir))
        .collect()
}

fn package_entry_targets_for_dir(root: &Path, dir: &Path) -> Vec<(String, bool)> {
    let Some(content) =
        crate::discover::project_read::read_project_bytes(root, &dir.join("package.json"))
    else {
        return Vec::new();
    };
    let Ok(manifest) = serde_json::from_slice::<serde_json::Value>(&content) else {
        return Vec::new();
    };
    let mut targets = Vec::new();
    for field in PACKAGE_ENTRY_FIELDS {
        if let Some(serde_json::Value::String(target)) = manifest.get(*field) {
            targets.push(target.as_str());
        }
    }
    if let Some(exports) = manifest.get("exports") {
        collect_export_targets(exports, &mut targets);
    }
    let mut states = Vec::with_capacity(targets.len());
    for target in targets {
        if target.contains('*') {
            continue;
        }
        let relative = target.strip_prefix("./").unwrap_or(target);
        if relative.is_empty() || relative.starts_with('/') {
            continue;
        }
        let path = dir.join(relative);
        states.push((portable_key(root, &path), path.exists()));
    }
    states
}

fn collect_export_targets<'a>(value: &'a serde_json::Value, targets: &mut Vec<&'a str>) {
    match value {
        serde_json::Value::String(target) => targets.push(target),
        serde_json::Value::Array(items) => {
            for item in items {
                collect_export_targets(item, targets);
            }
        }
        serde_json::Value::Object(map) => {
            for item in map.values() {
                collect_export_targets(item, targets);
            }
        }
        _ => {}
    }
}

/// The bytes that key the hash for the input file `path`, or `None` when no
/// regular file is at `path`.
///
/// A file in the read scope of `root` keys the hash with its content. This
/// function does not read the content of an input file outside the read
/// scope. Such a file keys the hash with its size and modification time.
/// This covers each input file outside the scope: install state above the
/// root, an ancestor `package.json` or `tsconfig` file, and an `extends`
/// target.
fn input_fingerprint(root: &Path, path: &Path) -> Option<Vec<u8>> {
    if let Some(content) = crate::discover::project_read::read_project_bytes(root, path) {
        return Some(content);
    }
    let metadata = std::fs::metadata(path)
        .ok()
        .filter(std::fs::Metadata::is_file)?;
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_nanos());
    Some(format!("outside-scope:{}:{modified}", metadata.len()).into_bytes())
}

fn collect_input_files(
    root: &Path,
    workspaces: &[WorkspaceInfo],
    files: &[DiscoveredFile],
) -> FxHashSet<PathBuf> {
    let manifest_dirs: Vec<&Path> = std::iter::once(root)
        .chain(workspaces.iter().map(|ws| ws.root.as_path()))
        .collect();
    let manifest_inputs: Vec<PathBuf> = manifest_dirs
        .par_iter()
        .flat_map_iter(|dir| collect_manifest_dir_inputs(dir))
        .collect();

    // The resolver also reads `node_modules` above the root, for example in a
    // monorepo where the project root is one package of the repository.
    let ancestor_dirs: Vec<&Path> = fallow_io::audit_snapshot::lookup_ancestors(root)
        .skip(1)
        .collect();
    let ancestor_inputs: Vec<PathBuf> = ancestor_dirs
        .par_iter()
        .flat_map_iter(|dir| {
            INSTALL_STATE_FILES
                .iter()
                .map(|name| dir.join(name))
                .filter(|path| path.is_file())
        })
        .collect();

    let source_dirs: Vec<PathBuf> = source_dirs_and_ancestors(root, files).into_iter().collect();
    let nearest_inputs: Vec<PathBuf> = source_dirs
        .par_iter()
        .flat_map_iter(|dir| {
            NEAREST_CONFIGS
                .iter()
                .map(|name| dir.join(name))
                .filter(|path| path.is_file())
        })
        .collect();

    let mut inputs: FxHashSet<PathBuf> = manifest_inputs
        .into_iter()
        .chain(ancestor_inputs)
        .chain(nearest_inputs)
        .collect();

    let tsconfigs: Vec<PathBuf> = inputs
        .iter()
        .filter(|path| is_tsconfig_name(path))
        .cloned()
        .collect();
    let linked: Vec<PathBuf> = tsconfigs
        .par_iter()
        .flat_map_iter(|config| fallow_config::tsconfig_linked_files(config))
        .collect();
    inputs.extend(linked);
    inputs
}

fn collect_manifest_dir_inputs(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for name in PACKAGE_MANIFESTS.iter().chain(INSTALL_STATE_FILES) {
        let path = dir.join(name);
        if path.is_file() {
            found.push(path);
        }
    }
    let pnpm_workspace = dir.join("pnpm-workspace.yaml");
    if pnpm_workspace.is_file() {
        found.push(pnpm_workspace);
        for include_rel in fallow_config::pnpm_workspace_include_paths(dir) {
            let path = dir.join(include_rel);
            if path.is_file() {
                found.push(path);
            }
        }
    }
    // The output-path fallback reads every root-level `tsconfig*.json`.
    found.extend(root_level_tsconfigs(dir));
    found
}

/// Every directory that holds a source file, each ancestor of it up to the
/// project root, and each ancestor of the project root itself. Automatic
/// tsconfig discovery and nearest-`package.json` lookup walk the same chain.
fn source_dirs_and_ancestors(root: &Path, files: &[DiscoveredFile]) -> FxHashSet<PathBuf> {
    let mut dirs: FxHashSet<PathBuf> = fallow_io::audit_snapshot::lookup_ancestors(root)
        .map(Path::to_path_buf)
        .collect();
    for file in files {
        let mut dir = file.path.parent();
        while let Some(current) = dir {
            if fallow_types::strip_path_prefix(current, root).is_none()
                || !dirs.insert(current.to_path_buf())
            {
                break;
            }
            dir = current.parent();
        }
    }
    dirs
}

fn root_level_tsconfigs(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| is_tsconfig_name(path) && path.is_file())
        .collect()
}

fn is_tsconfig_name(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with("tsconfig") || name.starts_with("jsconfig"))
        && path.extension().is_some_and(|extension| {
            extension.eq_ignore_ascii_case("json") || extension.eq_ignore_ascii_case("jsonc")
        })
}

/// Spell `path` relative to `root`, with `../` steps for a path outside the
/// root (an ancestor `tsconfig.json`, an `extends` target in a parent repo).
fn portable_key(root: &Path, path: &Path) -> String {
    for (depth, base) in root.ancestors().enumerate() {
        if let Ok(rest) = path.strip_prefix(base) {
            let mut key = "../".repeat(depth);
            key.push_str(&host_path_text(rest));
            return key;
        }
    }
    host_path_text(path)
}

/// Spell `path` relative to `root` for a message. The resolver can report the
/// canonical path of an input.
pub fn display_path(root: &Path, path: &Path) -> String {
    if !path.starts_with(root)
        && let Ok(canonical) = dunce::canonicalize(root)
        && path.starts_with(&canonical)
    {
        return portable_key(&canonical, path);
    }
    portable_key(root, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolution_inputs_hash(
        root: &Path,
        workspaces: &[WorkspaceInfo],
        files: &[DiscoveredFile],
    ) -> u64 {
        resolution_inputs(root, workspaces, files).0
    }

    #[test]
    fn portable_key_spells_inside_and_outside_paths_relative_to_root() {
        let root = Path::new("/repo/app");
        assert_eq!(
            portable_key(root, Path::new("/repo/app/src/a.json")),
            "src/a.json"
        );
        assert_eq!(
            portable_key(root, Path::new("/repo/tsconfig.json")),
            "../tsconfig.json"
        );
        assert_eq!(portable_key(root, Path::new("/repo/app")), "");
    }

    fn write(path: &Path, content: &str) {
        std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
        std::fs::write(path, content).expect("file");
    }

    #[test]
    fn install_markers_of_root_and_workspaces_key_the_hash() {
        let temp = tempfile::tempdir().expect("temp");
        let root = temp.path().join("repo");
        let workspace_root = root.join("packages/ui");
        let workspaces = vec![WorkspaceInfo {
            root: workspace_root.clone(),
            name: "ui".to_string(),
            is_internal_dependency: false,
        }];
        let root_marker = root.join("node_modules/.package-lock.json");
        let workspace_marker = workspace_root.join("node_modules/.yarn-state.yml");
        write(&root_marker, "a@1\n");
        write(&workspace_marker, "b@1\n");
        let initial = resolution_inputs_hash(&root, &workspaces, &[]);

        write(&root_marker, "a@1\n");
        assert_eq!(
            resolution_inputs_hash(&root, &workspaces, &[]),
            initial,
            "a rewrite with the same content must keep the hash"
        );

        write(&root_marker, "a@2\n");
        let root_changed = resolution_inputs_hash(&root, &workspaces, &[]);
        assert_ne!(root_changed, initial);

        write(&workspace_marker, "b@2\n");
        assert_ne!(
            resolution_inputs_hash(&root, &workspaces, &[]),
            root_changed
        );
    }

    #[test]
    fn bun_install_with_the_same_lockfile_keys_the_hash() {
        let temp = tempfile::tempdir().expect("temp");
        let root = temp.path().join("repo");
        write(&root.join("bun.lock"), "{}\n");
        write(&root.join("node_modules/a/package.json"), "{}");
        write(&root.join("node_modules/.cache/tool/data"), "1");
        let initial = resolution_inputs_hash(&root, &[], &[]);

        write(&root.join("node_modules/.cache/tool/other"), "2");
        assert_eq!(
            resolution_inputs_hash(&root, &[], &[]),
            initial,
            "a tool cache in node_modules must keep the hash"
        );

        write(&root.join("node_modules/@scope/b/package.json"), "{}");
        let scoped = resolution_inputs_hash(&root, &[], &[]);
        assert_ne!(scoped, initial, "a scoped package install must change it");

        write(&root.join("node_modules/.bun/c@1.0.0/node_modules/c/x"), "");
        assert_ne!(
            resolution_inputs_hash(&root, &[], &[]),
            scoped,
            "a package in the isolated store must change it"
        );
    }

    #[test]
    fn deno_lockfile_of_root_workspace_and_parent_keys_the_hash() {
        let temp = tempfile::tempdir().expect("temp");
        let root = temp.path().join("repo/app");
        let workspace_root = root.join("packages/ui");
        let workspaces = vec![WorkspaceInfo {
            root: workspace_root.clone(),
            name: "ui".to_string(),
            is_internal_dependency: false,
        }];
        let lockfiles = [
            root.join("deno.lock"),
            workspace_root.join("deno.lock"),
            temp.path().join("repo/deno.lock"),
        ];
        for lockfile in &lockfiles {
            write(lockfile, r#"{"version":"5"}"#);
        }
        let mut previous = resolution_inputs_hash(&root, &workspaces, &[]);
        for lockfile in &lockfiles {
            write(lockfile, r#"{"version":"5","npm":{"ms@2.1.3":{}}}"#);
            let next = resolution_inputs_hash(&root, &workspaces, &[]);
            assert_ne!(next, previous, "{} must key the hash", lockfile.display());
            previous = next;
        }
    }

    #[test]
    fn deno_store_entries_key_the_hash() {
        let temp = tempfile::tempdir().expect("temp");
        let root = temp.path().join("repo");
        let store = root.join("node_modules/.deno");
        write(&store.join("ms@2.1.3/node_modules/ms/package.json"), "{}");
        write(&store.join(".deno.lock"), "");
        let initial = resolution_inputs_hash(&root, &[], &[]);

        write(&store.join(".setup-cache.bin"), "state");
        assert_eq!(
            resolution_inputs_hash(&root, &[], &[]),
            initial,
            "a Deno state file in the store must keep the hash"
        );

        std::fs::rename(store.join("ms@2.1.3"), store.join("ms@2.1.2")).expect("rename");
        let downgraded = resolution_inputs_hash(&root, &[], &[]);
        assert_ne!(downgraded, initial, "a version change must change it");

        write(
            &store.join("chalk@5.6.2/node_modules/chalk/package.json"),
            "{}",
        );
        assert_ne!(
            resolution_inputs_hash(&root, &[], &[]),
            downgraded,
            "a new package in the store must change it"
        );
    }

    #[test]
    fn lockfile_above_the_root_keys_the_hash() {
        let temp = tempfile::tempdir().expect("temp");
        let root = temp.path().join("repo/packages/app");
        std::fs::create_dir_all(&root).expect("root");
        let lockfile = temp.path().join("repo/pnpm-lock.yaml");
        write(&lockfile, "a: 1\n");
        let initial = resolution_inputs_hash(&root, &[], &[]);
        // Change the size because both writes can have the same modification time.
        write(&lockfile, "a: 10\n");
        assert_ne!(resolution_inputs_hash(&root, &[], &[]), initial);
    }

    #[test]
    fn yarn_pnp_manifest_keys_the_hash() {
        let temp = tempfile::tempdir().expect("temp");
        let root = temp.path().join("repo/packages/app");
        std::fs::create_dir_all(&root).expect("root");
        let initial = resolution_inputs_hash(&root, &[], &[]);

        let manifest = temp.path().join("repo/.pnp.cjs");
        write(&manifest, "// pnp v1\n");
        let with_pnp = resolution_inputs_hash(&root, &[], &[]);
        assert_ne!(
            with_pnp, initial,
            "a new PnP manifest above the root must change it"
        );

        write(&root.join(".pnp.data.json"), "{}");
        assert_ne!(
            resolution_inputs_hash(&root, &[], &[]),
            with_pnp,
            "a PnP data file at the root must change it"
        );
    }

    #[test]
    fn tsconfig_names_match_root_level_variants_only() {
        assert!(is_tsconfig_name(Path::new("tsconfig.json")));
        assert!(is_tsconfig_name(Path::new("tsconfig.app.jsonc")));
        assert!(is_tsconfig_name(Path::new("jsconfig.json")));
        assert!(!is_tsconfig_name(Path::new("package.json")));
        assert!(!is_tsconfig_name(Path::new("tsconfig.ts")));
    }

    /// A file in the read scope keys by content. A file above the scope keys
    /// by size and modification time. A missing file gives no key.
    #[test]
    fn input_fingerprint_keys_by_content_in_scope_and_by_size_above_it() {
        let dir = tempfile::tempdir().expect("temp dir");
        let base = dunce::canonicalize(dir.path()).expect("canonical");
        let root = base.join("project");
        let own = root.join("tsconfig.json");
        let above = base.join("tsconfig.base.json");
        write(&own, "{}");
        write(&above, "{}");
        fallow_config::clear_project_scope_bases();

        assert_eq!(input_fingerprint(&root, &own), Some(b"{}".to_vec()));
        let before = input_fingerprint(&root, &above).expect("key above the scope");
        assert!(before.starts_with(b"outside-scope:2:"));
        write(&above, "{ }");
        let after = input_fingerprint(&root, &above).expect("key above the scope");
        assert!(after.starts_with(b"outside-scope:3:"));
        assert_ne!(before, after);
        assert_eq!(input_fingerprint(&root, &root.join("missing.json")), None);
    }

    /// A `package.json` that links out of the root does not key the mode.
    #[test]
    #[cfg(unix)]
    fn a_manifest_that_links_out_of_the_root_is_not_read() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("project");
        let outside = dir.path().join("elsewhere");
        std::fs::create_dir_all(&root).expect("mkdir");
        std::fs::create_dir_all(&outside).expect("mkdir");
        std::fs::write(
            outside.join("package.json"),
            r#"{"main":"./dist/index.js"}"#,
        )
        .expect("write");
        std::os::unix::fs::symlink(outside.join("package.json"), root.join("package.json"))
            .expect("link");
        assert!(package_entry_target_states(&root, &[]).is_empty());
    }

    #[test]
    fn resolution_inputs_hash_tracks_pnpm_workspace_include_files() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        write(
            &root.join("pnpm-workspace.yaml"),
            "packages:\n  - 'packages/*'\ninclude:\n  ./.config/pnpm/catalog.yaml: [catalogs]\n",
        );
        write(
            &root.join(".config/pnpm/catalog.yaml"),
            "catalogs:\n  ui:\n    react: ^18.0.0\n",
        );
        let before = resolution_inputs_hash(root, &[], &[]);
        assert_eq!(before, resolution_inputs_hash(root, &[], &[]));

        write(
            &root.join(".config/pnpm/catalog.yaml"),
            "catalogs:\n  ui:\n    react: ^19.0.0\n",
        );
        let after = resolution_inputs_hash(root, &[], &[]);
        assert_ne!(
            before, after,
            "editing an included pnpm catalog file must invalidate resolution_inputs_hash"
        );
    }

    fn sequential_collect_input_files(
        root: &Path,
        workspaces: &[WorkspaceInfo],
        files: &[DiscoveredFile],
    ) -> FxHashSet<PathBuf> {
        let mut input_files = FxHashSet::default();
        for dir in std::iter::once(root).chain(workspaces.iter().map(|ws| ws.root.as_path())) {
            input_files.extend(collect_manifest_dir_inputs(dir));
        }
        for dir in fallow_io::audit_snapshot::lookup_ancestors(root).skip(1) {
            for name in INSTALL_STATE_FILES {
                let path = dir.join(name);
                if path.is_file() {
                    input_files.insert(path);
                }
            }
        }
        for dir in source_dirs_and_ancestors(root, files) {
            for name in NEAREST_CONFIGS {
                let path = dir.join(name);
                if path.is_file() {
                    input_files.insert(path);
                }
            }
        }
        let tsconfigs: Vec<PathBuf> = input_files
            .iter()
            .filter(|path| is_tsconfig_name(path))
            .cloned()
            .collect();
        for config in tsconfigs {
            input_files.extend(fallow_config::tsconfig_linked_files(&config));
        }
        input_files
    }

    fn hash_sorted<T: Ord + Hash>(hasher: &mut FxHasher, mut items: Vec<T>) {
        items.sort_unstable();
        items.len().hash(hasher);
        for item in &items {
            item.hash(hasher);
        }
    }

    fn sequential_resolution_inputs(
        root: &Path,
        workspaces: &[WorkspaceInfo],
        files: &[DiscoveredFile],
    ) -> (u64, FxHashSet<PathBuf>) {
        let mut hasher = FxHasher::default();
        hash_sorted(
            &mut hasher,
            workspaces
                .iter()
                .map(|ws| (ws.name.as_str(), portable_key(root, &ws.root)))
                .collect(),
        );

        let input_files = sequential_collect_input_files(root, workspaces, files);
        hash_sorted(
            &mut hasher,
            input_files
                .iter()
                .filter_map(|path| Some((portable_key(root, path), input_fingerprint(root, path)?)))
                .collect(),
        );
        hash_sorted(
            &mut hasher,
            std::iter::once(root)
                .chain(workspaces.iter().map(|ws| ws.root.as_path()))
                .flat_map(|dir| package_entry_targets_for_dir(root, dir))
                .collect(),
        );
        hash_sorted(
            &mut hasher,
            std::iter::once(root)
                .chain(workspaces.iter().map(|ws| ws.root.as_path()))
                .map(|dir| {
                    let path = dir.join("node_modules");
                    (portable_key(root, &path), path.is_dir())
                })
                .collect(),
        );

        let dirs: FxHashSet<&Path> = std::iter::once(root)
            .chain(workspaces.iter().map(|ws| ws.root.as_path()))
            .chain(fallow_io::audit_snapshot::lookup_ancestors(root).skip(1))
            .collect();
        hash_sorted(
            &mut hasher,
            dirs.iter()
                .copied()
                .filter(|dir| BUN_LOCKFILES.iter().any(|name| dir.join(name).is_file()))
                .filter_map(|dir| {
                    let node_modules = dir.join("node_modules");
                    Some((
                        portable_key(root, &node_modules),
                        node_modules_package_names(&node_modules)?,
                    ))
                })
                .collect(),
        );
        hash_sorted(
            &mut hasher,
            dirs.into_iter()
                .filter_map(|dir| {
                    let store = dir.join("node_modules").join(DENO_STORE_DIR);
                    let mut names: Vec<String> = dir_entry_names(&store)?
                        .into_iter()
                        .filter(|name| !name.starts_with('.'))
                        .collect();
                    names.sort_unstable();
                    Some((portable_key(root, &store), names))
                })
                .collect(),
        );

        (hasher.finish(), input_files)
    }

    #[test]
    fn parallel_resolution_inputs_matches_sequential_key_and_file_set() {
        let temp = tempfile::tempdir().expect("temp");
        let root = temp.path().join("monorepo");
        write(
            &root.join("package.json"),
            r#"{"name":"root","main":"./dist/index.js","exports":{"./a":"./dist/a.js"}}"#,
        );
        write(&root.join("dist/index.js"), "export {};\n");
        write(
            &root.join("tsconfig.base.json"),
            r#"{"compilerOptions":{}}"#,
        );
        write(
            &root.join("tsconfig.json"),
            r#"{"extends":"./tsconfig.base.json"}"#,
        );
        write(&root.join("bun.lock"), "{}\n");
        write(&root.join("node_modules/pkg/package.json"), "{}");
        write(
            &root.join("node_modules/.deno/ms@2.1.3/node_modules/ms/package.json"),
            "{}",
        );

        let mut workspaces = Vec::new();
        let mut files = Vec::new();
        for i in 0..8 {
            let ws_root = root.join(format!("packages/pkg-{i}"));
            write(
                &ws_root.join("package.json"),
                &format!(r#"{{"name":"@repo/pkg-{i}","main":"./dist/index.js"}}"#),
            );
            write(
                &ws_root.join("tsconfig.json"),
                r#"{"extends":"../../tsconfig.base.json"}"#,
            );
            let nested = ws_root.join(format!("src/feature-{i}/deep/index.ts"));
            write(&nested, "export const x = 1;\n");
            if i % 2 == 0 {
                write(&ws_root.join(format!("src/feature-{i}/package.json")), "{}");
            }
            workspaces.push(WorkspaceInfo {
                root: ws_root,
                name: format!("@repo/pkg-{i}"),
                is_internal_dependency: true,
            });
            files.push(DiscoveredFile {
                id: fallow_types::discover::FileId(i),
                path: nested,
                size_bytes: 20,
            });
        }

        let (seq_hash, seq_files) = sequential_resolution_inputs(&root, &workspaces, &files);
        let (par_hash, par_files) = resolution_inputs(&root, &workspaces, &files);
        assert_eq!(par_hash, seq_hash);
        assert_eq!(par_files, seq_files);
    }
}
