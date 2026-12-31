//! Binary name → npm package name resolution.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};

use dashmap::DashMap;
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};

use super::bin_paths::{NodeModulesBinPath, NodeModulesPath};

/// Known binary-name → package-name mappings where they diverge.
///
/// A binary can come from more than one package, for example `run-p` from
/// `npm-run-all` and from its fork `npm-run-all2`. Script analysis credits
/// every candidate, unless `node_modules` shows which candidate installs the
/// binary. Without `node_modules`, this table is the only source that maps a
/// binary to a package whose name is different.
static BINARY_TO_PACKAGE: &[(&str, &[&str])] = &[
    ("tsc", &["typescript"]),
    ("tsserver", &["typescript"]),
    ("tsgo", &["@typescript/native-preview"]),
    ("ng", &["@angular/cli"]),
    ("nuxi", &["nuxt"]),
    ("run-s", &["npm-run-all", "npm-run-all2"]),
    ("run-p", &["npm-run-all", "npm-run-all2"]),
    ("run-s2", &["npm-run-all2"]),
    ("run-p2", &["npm-run-all2"]),
    ("sb", &["storybook"]),
    ("biome", &["@biomejs/biome"]),
    ("oxlint", &["oxlint"]),
    ("ember", &["ember-cli"]),
    ("nest", &["@nestjs/cli"]),
    ("cap", &["@capacitor/cli"]),
    ("cucumber-js", &["@cucumber/cucumber", "cucumber"]),
    ("depcruise", &["dependency-cruiser"]),
    ("depcruise-baseline", &["dependency-cruiser"]),
    ("depcruise-fmt", &["dependency-cruiser"]),
    ("dependency-cruise", &["dependency-cruiser"]),
    ("cz", &["commitizen"]),
    ("git-cz", &["commitizen", "git-cz"]),
    ("flow", &["flow-bin"]),
    ("ncu", &["npm-check-updates"]),
    ("dotenv", &["dotenv-cli"]),
    ("dotenvx", &["@dotenvx/dotenvx"]),
    ("npmPkgJsonLint", &["npm-package-json-lint"]),
    ("i18next", &["i18next-parser"]),
    ("lingui", &["@lingui/cli"]),
    ("lunaria", &["@lunariajs/core"]),
    ("manypkg", &["@manypkg/cli"]),
    ("rstest", &["@rstest/core"]),
    ("sls", &["serverless", "osls"]),
    ("napi", &["@napi-rs/cli"]),
    ("napi-raw", &["@napi-rs/cli"]),
    ("taplo", &["@taplo/cli"]),
    ("tombi", &["tombi", "@tombi-toml/cli", "@tombi-toml/tombi"]),
    ("oxnode", &["@oxc-node/cli"]),
    ("openapi-ts", &["@hey-api/openapi-ts"]),
    ("ut", &["utoo"]),
    ("utx", &["utoo"]),
    ("vp", &["vite-plus"]),
    ("vpr", &["vite-plus"]),
    ("vpx", &["vite-plus"]),
    ("cross-env-shell", &["cross-env"]),
    ("start-test", &["start-server-and-test"]),
    ("server-test", &["start-server-and-test"]),
    ("percy", &["@percy/cli"]),
    ("chokidar", &["chokidar-cli"]),
    (
        "conventional-changelog",
        &["conventional-changelog", "conventional-changelog-cli"],
    ),
    ("firebase", &["firebase-tools"]),
];

/// Binary names that several packages can ship. Each maps to the package
/// that most likely provides it, but only when neither `node_modules` nor the
/// bin map names the provider, because a workspace package or another
/// dependency can ship a binary with the same name.
static FALLBACK_BINARY_TO_PACKAGE: &[(&str, &str)] = &[
    ("ec", "editorconfig-checker"),
    ("email", "react-email"),
    ("figma", "@figma/code-connect"),
];

/// The package that the fallback table maps `binary` to.
fn fallback_package(binary: &str) -> Option<&'static str> {
    FALLBACK_BINARY_TO_PACKAGE
        .iter()
        .find(|(bin, _)| *bin == binary)
        .map(|&(_, package)| package)
}

/// The packages that the static table maps `binary` to.
fn static_candidates(binary: &str) -> Option<&'static [&'static str]> {
    BINARY_TO_PACKAGE
        .iter()
        .find(|(bin, _)| *bin == binary)
        .map(|&(_, packages)| packages)
}

/// A script uses the command in its own directory before the project command.
fn installed_package(
    binary: &str,
    root: &Path,
    bin_map: &FxHashMap<String, String>,
) -> Option<String> {
    let mapped = bin_map.get(binary);
    let Some(command) = super::bin_paths::installed_bin(&[root], binary) else {
        return mapped.cloned();
    };
    let Some(target) = command.shim_target else {
        return command.package.or_else(|| mapped.cloned());
    };
    if mapped.is_some() && mapped == command.package.as_ref() {
        return command.package;
    }

    // The shim can name a store package or a workspace folder instead of
    // the dependency that the script declares.
    if let Some(script) = trace_canonicalize_shim_target(root, &target) {
        let owns_script = |name: &str| {
            is_package_directory_name(name) && package_contains_script(&[root], name, &script)
        };
        if mapped.is_some_and(|name| owns_script(name)) {
            return mapped.cloned();
        }
        if let Ok(manifest) =
            fallow_config::PackageJson::load_inside(root, Path::new("package.json"))
            && let Some(name) = all_dependency_names(&[&manifest])
                .into_iter()
                .rev()
                .find(|name| owns_script(name))
        {
            return Some(name);
        }
    }

    command
        .package
        .filter(|name| {
            is_package_directory_name(name)
                && crate::discover::project_read::is_probed_dir(
                    &root.join("node_modules").join(name),
                )
        })
        .or_else(|| mapped.cloned())
}

#[derive(Clone)]
enum PackageBinField {
    None,
    Single,
    Map(Vec<String>),
    Other,
}

impl<'de> serde::Deserialize<'de> for PackageBinField {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = PackageBinField;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a string or map for package.json bin")
            }
            fn visit_str<E: serde::de::Error>(self, _: &str) -> Result<Self::Value, E> {
                Ok(PackageBinField::Single)
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                let mut keys = Vec::with_capacity(map.size_hint().unwrap_or(0));
                while let Some((key, _)) = map.next_entry::<String, serde::de::IgnoredAny>()? {
                    keys.push(key);
                }
                Ok(PackageBinField::Map(keys))
            }
            fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<Self::Value, E> {
                Ok(PackageBinField::Other)
            }
            fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<Self::Value, E> {
                Ok(PackageBinField::Other)
            }
            fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<Self::Value, E> {
                Ok(PackageBinField::Other)
            }
            fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Self::Value, E> {
                Ok(PackageBinField::Other)
            }
            fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(PackageBinField::Other)
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error> {
                while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
                Ok(PackageBinField::Other)
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}

struct PackageJsonBin {
    bin: Option<PackageBinField>,
}

impl<'de> serde::Deserialize<'de> for PackageJsonBin {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = PackageJsonBin;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a package.json object")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                let mut bin = None;
                while let Some(key) = map.next_key::<std::borrow::Cow<'de, str>>()? {
                    if key == "bin" {
                        bin = Some(map.next_value::<PackageBinField>()?);
                    } else {
                        let _ = map.next_value::<serde::de::IgnoredAny>()?;
                    }
                }
                Ok(PackageJsonBin { bin })
            }
        }
        deserializer.deserialize_map(Visitor)
    }
}

type BinFields = DashMap<PathBuf, PackageBinField, FxBuildHasher>;

/// Holds installed `bin` fields for the plugin and script stage.
/// The isolation test uses this guard to keep the first map alive while a second snapshot starts.
/// The guard exposes no map entries.
pub struct BinScanGuard {
    _fields: Option<Arc<BinFields>>,
}

impl Default for BinScanGuard {
    fn default() -> Self {
        Self {
            _fields: shared_bin_fields(),
        }
    }
}

/// Workspace scans in one immutable CLI snapshot share fields from hoisted packages.
/// The last scan or stage guard releases the fields.
fn shared_bin_fields() -> Option<Arc<BinFields>> {
    static SCANS: Mutex<(u64, Weak<BinFields>)> = Mutex::new((0, Weak::new()));

    if !fallow_config::is_snapshot_manifest_read_pass_active() {
        return None;
    }
    let epoch = crate::discover::project_read::active_listing_epoch()?;
    let mut scans = SCANS.lock().ok()?;
    if scans.0 == epoch
        && let Some(fields) = scans.1.upgrade()
    {
        return Some(fields);
    }
    let fields = Arc::new(BinFields::with_hasher(FxBuildHasher));
    *scans = (epoch, Arc::downgrade(&fields));
    drop(scans);
    Some(fields)
}

fn package_bin_field(path: PathBuf, fields: Option<&BinFields>) -> Option<PackageBinField> {
    let fields = fields.filter(|_| path.is_absolute());
    if let Some(fields) = fields
        && let Some(hit) = fields.get(&path)
    {
        crate::discover::project_read::record_traced_file(&path);
        return Some(hit.clone());
    }

    let Ok(content) = fallow_io::read_guard::read_to_string_bounded(
        &path,
        fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
    ) else {
        crate::discover::project_read::record_traced_missing(&path);
        return None;
    };
    crate::discover::project_read::record_traced_file_bytes(&path, content.as_bytes());
    let bin = if content.contains("\"bin\"") {
        serde_json::from_str::<PackageJsonBin>(&content)
            .ok()?
            .bin
            .unwrap_or(PackageBinField::None)
    } else {
        PackageBinField::None
    };
    if let Some(fields) = fields {
        fields.insert(path, bin.clone());
    }
    Some(bin)
}

type NodeModulesDirEntry = (PathBuf, Option<FxHashSet<std::ffi::OsString>>);

fn read_node_modules_dir(root: &Path) -> Option<NodeModulesDirEntry> {
    let nm_dir = root.join("node_modules");
    crate::discover::project_read::record_traced_dir(&nm_dir);
    match std::fs::read_dir(&nm_dir) {
        Ok(entries) => {
            let names: FxHashSet<std::ffi::OsString> = entries
                .filter_map(Result::ok)
                .map(|entry| entry.file_name())
                .collect();
            (!names.is_empty()).then_some((nm_dir, Some(names)))
        }
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => Some((nm_dir, None)),
        Err(_) => None,
    }
}

fn record_bin_field(
    map: &mut FxHashMap<String, String>,
    node_modules_roots: &[&Path],
    dep_name: &str,
    bin: Option<PackageBinField>,
) {
    let mut record = |name: String| {
        use std::collections::hash_map::Entry;
        match map.entry(name) {
            Entry::Vacant(slot) => {
                slot.insert(dep_name.to_string());
            }
            Entry::Occupied(mut slot) => {
                if slot.get() != dep_name
                    && prefer_bin_owner(node_modules_roots, slot.key(), dep_name, slot.get())
                {
                    slot.insert(dep_name.to_string());
                }
            }
        }
    };

    match bin {
        Some(PackageBinField::Single) => {
            let bin_name = dep_name.rsplit('/').next().unwrap_or(dep_name);
            record(bin_name.to_string());
        }
        Some(PackageBinField::Map(keys)) => {
            for bin_name in keys {
                record(bin_name);
            }
        }
        Some(PackageBinField::None | PackageBinField::Other) | None => {}
    }
}

fn normalize_link_target(pkg_dir: &Path, target: &Path) -> PathBuf {
    let joined = if target.is_absolute() {
        target.to_path_buf()
    } else {
        pkg_dir
            .parent()
            .map_or_else(|| target.to_path_buf(), |parent| parent.join(target))
    };
    let mut normalized = PathBuf::new();
    for component in joined.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

/// Build a reverse map from binary names to package names by reading each
/// dependency's `package.json` from `node_modules/` and extracting `bin`.
///
/// When packages share a command, prefer the package that the first installed
/// link or shim names. Otherwise use the lexicographically last package name.
/// Dependency order can vary between processes.
///
/// Probes each provided `node_modules/` root in order and stops at the first
/// existing `package.json` for a dependency. A dependency name that is not a
/// package directory name (see [`is_package_directory_name`]) is skipped. A
/// package can be a link to a store outside the project, so the manifest read
/// checks only that the file is a regular file within the size limit.
#[must_use]
pub fn build_bin_to_package_map(
    node_modules_roots: &[&Path],
    dep_names: &[String],
) -> FxHashMap<String, String> {
    let fields = shared_bin_fields();
    let existing_nm_dirs: Vec<NodeModulesDirEntry> = node_modules_roots
        .iter()
        .filter_map(|root| read_node_modules_dir(root))
        .collect();
    if existing_nm_dirs.is_empty() {
        return FxHashMap::default();
    }

    let mut seen = FxHashSet::default();
    let mut map = FxHashMap::default();

    for dep_name in dep_names
        .iter()
        .filter(|name| seen.insert(name.as_str()) && is_package_directory_name(name))
    {
        let top_segment = std::ffi::OsStr::new(dep_name.split('/').next().unwrap_or(dep_name));
        let bin = existing_nm_dirs.iter().find_map(|(nm_dir, entries)| {
            if let Some(names) = entries
                && !names.contains(top_segment)
            {
                return None;
            }
            package_bin_field(
                nm_dir.join(dep_name).join("package.json"),
                fields.as_deref(),
            )
        });
        record_bin_field(&mut map, node_modules_roots, dep_name, bin);
    }

    map
}

fn trace_canonicalize(path: &Path) -> Option<PathBuf> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            crate::discover::project_read::record_traced_symlink(path);
        }
        Ok(meta) if meta.is_dir() => {
            crate::discover::project_read::record_traced_dir_exists(path);
        }
        Ok(meta) if meta.is_file() => {
            crate::discover::project_read::record_traced_file_exists(path);
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            crate::discover::project_read::record_traced_missing(path);
        }
        _ => {}
    }
    path.canonicalize().ok()
}

/// Check the first installed copy of a package in the command search order.
fn package_contains_script(roots: &[&Path], name: &str, script: &Path) -> bool {
    roots
        .iter()
        .find_map(|root| trace_canonicalize(&root.join("node_modules").join(name)))
        .is_some_and(|dir| script.starts_with(dir))
}

/// Canonicalize a shim target from `node_modules/.bin/<cmd>`.
///
/// The shim file itself is already traced by content hash, and each
/// `node_modules/<pkg>` link checked against the target is traced by
/// `package_contains_script`. When the lexically normalized shim target lies
/// outside the project scope and resolves into a verified global store (pnpm
/// global virtual store or Bun global store), skip recording the out-of-scope
/// store path in the project-scoped trace. Paths that stay inside the project
/// scope (such as `$basedir/../pkg/bin.js`) are still traced so relinking that
/// `node_modules` entry invalidates the cache.
fn trace_canonicalize_shim_target(root: &Path, path: &Path) -> Option<PathBuf> {
    let scope_base = fallow_config::project_scope_base(root);
    let normalized = fallow_io::path_guard::lexically_normalized(path);
    if !normalized.starts_with(&scope_base)
        && let Ok(canonical) = path.canonicalize()
        && fallow_io::global_store::links_dir(&canonical).is_some()
    {
        return Some(canonical);
    }
    trace_canonicalize(path)
}

/// Prefer the package that contains the script, then the name in the command.
fn prefer_bin_owner(roots: &[&Path], binary: &str, candidate: &str, current: &str) -> bool {
    let Some(command) = super::bin_paths::installed_bin(roots, binary) else {
        return candidate > current;
    };
    let script = command.shim_target.as_deref().and_then(|target| {
        roots
            .first()
            .and_then(|root| trace_canonicalize_shim_target(root, target))
    });
    let rank = |name: &str| {
        let owns_script = script
            .as_ref()
            .is_some_and(|target| package_contains_script(roots, name, target));
        (owns_script, command.package.as_deref() == Some(name))
    };
    (rank(candidate), candidate) > (rank(current), current)
}

/// True when `name` names one package directory below `node_modules`: `name`
/// or `@scope/name`, with no empty, `.` or `..` segment and no drive or root
/// part. A manifest can declare any string as a dependency name, so a name
/// must pass this check before it is joined into a path.
fn is_package_directory_name(name: &str) -> bool {
    if !crate::resolve::is_valid_package_name(name) || name.contains(':') {
        return false;
    }
    let segments: Vec<&str> = name.split('/').collect();
    let expected = if name.starts_with('@') { 2 } else { 1 };
    segments.len() == expected
        && segments
            .iter()
            .all(|segment| !segment.is_empty() && *segment != "." && *segment != "..")
}

/// The binary names that a `bin` field declares: the unscoped package name
/// for the string form, the keys for the object form.
pub(super) fn bin_names<'a>(package: &'a str, bin: &'a serde_json::Value) -> Vec<&'a str> {
    match bin {
        serde_json::Value::String(_) => vec![package.rsplit('/').next().unwrap_or(package)],
        serde_json::Value::Object(obj) => obj.keys().map(String::as_str).collect(),
        _ => Vec::new(),
    }
}

/// The bin map of a project: the `bin` fields that `node_modules` holds for
/// declared dependencies, plus the `bin` fields of declared workspace packages.
///
/// Each dependency is looked up only in the project root `node_modules` and in
/// the workspaces that declare it. When multiple workspaces declare the same
/// dependency with different installed versions (pnpm), every distinct version
/// contributes its binaries; identical symlinks to the same store directory are
/// read once.
#[must_use]
pub fn project_bin_map(
    project_root: &Path,
    root_pkg: Option<&fallow_config::PackageJson>,
    workspace_packages: &[(&Path, &fallow_config::PackageJson)],
    declared: &FxHashSet<String>,
) -> FxHashMap<String, String> {
    let mut map = build_project_bin_to_package_map(project_root, root_pkg, workspace_packages);
    add_workspace_binaries(
        &mut map,
        workspace_packages.iter().map(|(_, pkg)| *pkg),
        declared,
    );
    map
}

fn collect_ancestor_nm_indices(
    ws_root: &Path,
    project_root: &Path,
    root_nm_idx: Option<usize>,
    root_to_idx: &FxHashMap<&Path, Option<usize>>,
    out: &mut Vec<usize>,
) {
    out.clear();
    for ancestor in ws_root.ancestors() {
        if ancestor == project_root || !ancestor.starts_with(project_root) {
            break;
        }
        if let Some(Some(idx)) = root_to_idx.get(ancestor).copied()
            && Some(idx) != root_nm_idx
            && !out.contains(&idx)
        {
            out.push(idx);
        }
    }
}

fn index_workspace_deps(
    pkg: &fallow_config::PackageJson,
    ancestor_indices: &[usize],
    seen_deps: &mut FxHashSet<String>,
    dep_names: &mut Vec<String>,
    dep_ws_indices: &mut FxHashMap<String, Vec<usize>>,
) {
    for dep in pkg.all_dependency_names() {
        if !is_package_directory_name(&dep) {
            continue;
        }
        if seen_deps.insert(dep.clone()) {
            dep_names.push(dep.clone());
        }
        if ancestor_indices.is_empty() {
            continue;
        }
        let indices = dep_ws_indices.entry(dep).or_default();
        for &idx in ancestor_indices {
            if !indices.contains(&idx) {
                indices.push(idx);
            }
        }
    }
}

fn build_project_bin_to_package_map(
    project_root: &Path,
    root_pkg: Option<&fallow_config::PackageJson>,
    workspace_packages: &[(&Path, &fallow_config::PackageJson)],
) -> FxHashMap<String, String> {
    let fields = shared_bin_fields();
    let mut nm_dirs: Vec<NodeModulesDirEntry> = Vec::new();
    let mut all_nm_roots: Vec<&Path> = Vec::new();
    let mut root_to_idx: FxHashMap<&Path, Option<usize>> = FxHashMap::default();

    let root_nm_idx = read_node_modules_dir(project_root).map(|entry| {
        let idx = nm_dirs.len();
        nm_dirs.push(entry);
        all_nm_roots.push(project_root);
        idx
    });
    root_to_idx.insert(project_root, root_nm_idx);

    let mut seen_deps: FxHashSet<String> = FxHashSet::default();
    let mut dep_names: Vec<String> = Vec::new();
    let mut dep_ws_indices: FxHashMap<String, Vec<usize>> = FxHashMap::default();

    if let Some(pkg) = root_pkg {
        index_workspace_deps(
            pkg,
            &[],
            &mut seen_deps,
            &mut dep_names,
            &mut dep_ws_indices,
        );
    }

    for &(ws_root, _) in workspace_packages {
        root_to_idx.entry(ws_root).or_insert_with(|| {
            read_node_modules_dir(ws_root).map(|entry| {
                let idx = nm_dirs.len();
                nm_dirs.push(entry);
                all_nm_roots.push(ws_root);
                idx
            })
        });
    }

    let mut ancestor_indices: Vec<usize> = Vec::new();
    for &(ws_root, ws_pkg) in workspace_packages {
        collect_ancestor_nm_indices(
            ws_root,
            project_root,
            root_nm_idx,
            &root_to_idx,
            &mut ancestor_indices,
        );
        index_workspace_deps(
            ws_pkg,
            &ancestor_indices,
            &mut seen_deps,
            &mut dep_names,
            &mut dep_ws_indices,
        );
    }

    if nm_dirs.is_empty() {
        return FxHashMap::default();
    }

    scan_project_dep_bins(
        &dep_names,
        root_nm_idx,
        &dep_ws_indices,
        &nm_dirs,
        &all_nm_roots,
        fields.as_deref(),
    )
}

fn scan_project_dep_bins(
    dep_names: &[String],
    root_nm_idx: Option<usize>,
    dep_ws_indices: &FxHashMap<String, Vec<usize>>,
    nm_dirs: &[NodeModulesDirEntry],
    all_nm_roots: &[&Path],
    fields: Option<&BinFields>,
) -> FxHashMap<String, String> {
    let mut map = FxHashMap::default();
    let mut matching_indices: Vec<usize> = Vec::new();
    let mut seen_targets: FxHashSet<PathBuf> = FxHashSet::default();

    for dep_name in dep_names {
        let top_segment = std::ffi::OsStr::new(dep_name.split('/').next().unwrap_or(dep_name));
        matching_indices.clear();
        for idx in root_nm_idx
            .into_iter()
            .chain(dep_ws_indices.get(dep_name).into_iter().flatten().copied())
        {
            if let Some(names) = &nm_dirs[idx].1
                && !names.contains(top_segment)
            {
                continue;
            }
            matching_indices.push(idx);
        }
        if matching_indices.is_empty() {
            continue;
        }

        let check_symlinks = matching_indices.len() > 1;
        if check_symlinks {
            seen_targets.clear();
        }
        for &idx in &matching_indices {
            let pkg_dir = nm_dirs[idx].0.join(dep_name);
            if check_symlinks && let Ok(target) = std::fs::read_link(&pkg_dir) {
                crate::discover::project_read::record_traced_symlink(&pkg_dir);
                if !seen_targets.insert(normalize_link_target(&pkg_dir, &target)) {
                    continue;
                }
            }
            let bin = package_bin_field(pkg_dir.join("package.json"), fields);
            record_bin_field(&mut map, all_nm_roots, dep_name, bin);
        }
    }

    map
}

/// Add the `bin` fields of workspace packages to `map`.
///
/// The package manager links the binaries of a workspace package only into
/// the packages that declare it, so a package that no manifest declares adds
/// nothing. An entry that `node_modules` already supplies keeps priority.
/// This lets a script that calls a workspace binary credit its package when
/// `node_modules` is absent.
fn add_workspace_binaries<'a>(
    map: &mut FxHashMap<String, String>,
    packages: impl IntoIterator<Item = &'a fallow_config::PackageJson>,
    declared: &FxHashSet<String>,
) {
    for pkg in packages {
        let (Some(name), Some(bin)) = (pkg.name.as_deref(), pkg.bin.as_ref()) else {
            continue;
        };
        if !declared.contains(name) {
            continue;
        }
        for bin_name in bin_names(name, bin) {
            map.entry(bin_name.to_string())
                .or_insert_with(|| name.to_string());
        }
    }
}

/// Resolve a binary name to the npm packages that can provide it.
///
/// The static table wins over `node_modules`, because an unrelated package
/// can also ship a binary with a well-known name. When the table has more than
/// one candidate, the installed package selects one of them. Without a table
/// entry, `node_modules` decides, and the binary name is the fallback.
///
/// A path into a `node_modules/.bin` directory (`./node_modules/.bin/tool`,
/// `../../node_modules/.bin/tool`) resolves the same as the bare binary name.
/// The `.bin` link of that directory wins. A direct file path inside a
/// package (`node_modules/<package>/...`, `node_modules/@scope/<package>/...`)
/// credits that package directly.
#[must_use]
pub fn resolve_binary_to_packages(
    binary: &str,
    root: &Path,
    bin_map: &FxHashMap<String, String>,
) -> Vec<String> {
    match NodeModulesPath::parse(binary) {
        Some(NodeModulesPath::Bin(bin_path)) => {
            if let Some(pkg_name) = bin_path.linked_package(root) {
                return vec![pkg_name];
            }
            let resolved_name =
                if bin_path.raw_name != bin_path.name && bin_map.contains_key(bin_path.raw_name) {
                    bin_path.raw_name
                } else {
                    bin_path.name
                };
            resolve_binary_name(resolved_name, root, bin_map)
        }
        Some(NodeModulesPath::Package(pkg_path)) => vec![pkg_path.package_name()],
        None => resolve_binary_name(binary, root, bin_map),
    }
}

/// The name of `binary` without a `node_modules/.bin/` directory, so
/// `./node_modules/.bin/tsx` and `tsx` give the same name.
pub(super) fn binary_name(binary: &str) -> &str {
    NodeModulesBinPath::parse(binary).map_or(binary, |bin_path| bin_path.name)
}

fn resolve_binary_name(
    binary: &str,
    root: &Path,
    bin_map: &FxHashMap<String, String>,
) -> Vec<String> {
    let Some(candidates) = static_candidates(binary) else {
        let installed = installed_package(binary, root, bin_map)
            .or_else(|| fallback_package(binary).map(str::to_string));
        return vec![installed.unwrap_or_else(|| binary.to_string())];
    };
    if candidates.len() > 1
        && let Some(pkg_name) = installed_package(binary, root, bin_map)
        && candidates.contains(&pkg_name.as_str())
    {
        return vec![pkg_name];
    }
    candidates.iter().map(|pkg| (*pkg).to_string()).collect()
}

/// Gather sorted, deduped dependency names across the root and workspace
/// manifests.
#[must_use]
pub fn all_dependency_names(manifests: &[&fallow_config::PackageJson]) -> Vec<String> {
    let mut names: Vec<String> = manifests
        .iter()
        .flat_map(|pkg| pkg.all_dependency_names())
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// Credit each npm alias whose aliased package `used` already holds.
///
/// A script binary resolves to the package that ships it, for example `tsc`
/// to `typescript`. A project that installs that package as
/// `"@typescript/native": "npm:typescript@7"` declares only the alias, so the
/// alias is the dependency in use.
///
/// When the manifest that declares the alias also declares the aliased
/// package under its own name, and that name is not itself an alias, the
/// plain declaration provides the binary and the alias gets no credit. This
/// keeps a side-by-side alias such as `"typescript-5": "npm:typescript@5"`
/// reportable. A plain declaration in another workspace does not block the
/// credit, because that workspace does not install the binary for the alias.
///
/// A `catalog:` reference gets its spec from the catalogs in the project root
/// of `config`, so an alias that a pnpm or Bun catalog defines counts the same
/// as an inline alias.
pub fn credit_npm_aliases(
    used: &mut FxHashSet<String>,
    manifests: &[&fallow_config::PackageJson],
    config: &fallow_config::ResolvedConfig,
) {
    let catalogs = load_catalog_data(&config.root, manifests);
    credit_npm_aliases_with_catalogs(used, manifests, catalogs.as_ref());
}

/// True when a dependency of a manifest has a `catalog:` spec.
fn has_catalog_reference(manifests: &[&fallow_config::PackageJson]) -> bool {
    manifests
        .iter()
        .flat_map(|pkg| {
            [
                &pkg.dependencies,
                &pkg.dev_dependencies,
                &pkg.optional_dependencies,
                &pkg.peer_dependencies,
            ]
        })
        .flatten()
        .flat_map(|deps| deps.values())
        .any(|spec| spec.trim_start().starts_with("catalog:"))
}

/// The catalogs that `catalog:` references in the manifests read from.
///
/// When no manifest has a `catalog:` reference, the function reads no file
/// and gives `None`.
fn load_catalog_data(
    root: &Path,
    manifests: &[&fallow_config::PackageJson],
) -> Option<fallow_config::PnpmCatalogData> {
    if !has_catalog_reference(manifests) {
        return None;
    }
    fallow_config::read_root_catalogs(root)
}

/// [`credit_npm_aliases`] with the catalogs already loaded.
fn credit_npm_aliases_with_catalogs(
    used: &mut FxHashSet<String>,
    manifests: &[&fallow_config::PackageJson],
    catalogs: Option<&fallow_config::PnpmCatalogData>,
) {
    let mut credited: Vec<String> = Vec::new();
    for pkg in manifests {
        let aliases = pkg.npm_aliases_with_catalogs(catalogs);
        if aliases.is_empty() {
            continue;
        }
        let declared: FxHashSet<String> = pkg.all_dependency_names().into_iter().collect();
        let is_alias = |name: &str| aliases.iter().any(|(alias, _)| alias == name);
        credited.extend(
            aliases
                .iter()
                .filter(|(_, target)| used.contains(target))
                .filter(|(_, target)| !declared.contains(target) || is_alias(target))
                .map(|(alias, _)| alias.clone()),
        );
    }
    used.extend(credited);
}

/// Resolve a binary only when it is known to belong to a declared dependency.
#[must_use]
pub fn resolve_known_dependency_binary(
    binary: &str,
    root: &Path,
    bin_map: &FxHashMap<String, String>,
    declared_packages: &FxHashSet<String>,
) -> Option<String> {
    if let Some(pkg) = static_candidates(binary)
        .into_iter()
        .flatten()
        .find(|pkg| declared_packages.contains(**pkg))
    {
        return Some((*pkg).to_string());
    }

    let bin_link = root.join("node_modules/.bin").join(binary);
    match std::fs::read_link(&bin_link) {
        Ok(target) => {
            crate::discover::project_read::record_traced_symlink(&bin_link);
            if let Some(pkg_name) = extract_package_from_bin_path(&target)
                && declared_packages.contains(&pkg_name)
            {
                return Some(pkg_name);
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            crate::discover::project_read::record_traced_missing(&bin_link);
        }
        Err(_) => {}
    }

    if let Some(pkg_name) = bin_map.get(binary)
        && declared_packages.contains(pkg_name)
    {
        return Some(pkg_name.clone());
    }

    if declared_packages.contains(binary) {
        return Some(binary.to_string());
    }
    fallback_package(binary)
        .filter(|pkg| declared_packages.contains(*pkg))
        .map(str::to_string)
}

/// The binary names that the declared dependencies of a project provide.
///
/// Script analysis builds the bin map once. Source analysis uses the same map
/// to resolve a `node_modules/.bin/<name>` path in code.
#[derive(Debug, Clone, Default)]
pub struct DependencyBinaries {
    root: PathBuf,
    bin_map: FxHashMap<String, String>,
    declared_packages: FxHashSet<String>,
}

impl DependencyBinaries {
    #[must_use]
    pub const fn new(
        root: PathBuf,
        bin_map: FxHashMap<String, String>,
        declared_packages: FxHashSet<String>,
    ) -> Self {
        Self {
            root,
            bin_map,
            declared_packages,
        }
    }

    /// Every dependency name the root and workspace manifests declare.
    #[must_use]
    pub const fn declared_packages(&self) -> &FxHashSet<String> {
        &self.declared_packages
    }

    /// The project root used to resolve `node_modules/.bin` symlinks.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Map from binary name to owning package name from `node_modules/.bin` and
    /// declared manifest `bin` fields.
    #[must_use]
    pub const fn bin_map(&self) -> &FxHashMap<String, String> {
        &self.bin_map
    }

    /// The declared dependency that provides `binary`, if one does.
    #[must_use]
    pub fn package_for(&self, binary: &str) -> Option<String> {
        resolve_known_dependency_binary(binary, &self.root, &self.bin_map, &self.declared_packages)
    }
}

/// Extract a package name from a `node_modules/.bin` symlink target path.
///
/// Typical symlink targets:
/// - `../webpack/bin/webpack.js` → `webpack`
/// - `../@babel/cli/bin/babel.js` → `@babel/cli`
pub fn extract_package_from_bin_path(target: &std::path::Path) -> Option<String> {
    let target_str = target.to_string_lossy();
    // A direct link can point into a dependency that the outer package bundles.
    // Absolute paths and hidden stores can put the package after another prefix.
    let mut parts = target_str.split(['/', '\\']);
    let mut first = parts.find(|part| *part != "..")?;
    if (first.is_empty()
        || first.starts_with('.')
        || first.ends_with(':')
        || first == "node_modules")
        && let Some((_, package)) = super::bin_paths::split_package_dir_segment(&target_str)
    {
        parts = package.split(['/', '\\']);
        first = parts.next()?;
    }
    if first.starts_with('@')
        && let Some(name) = parts.next()
    {
        return Some(format!("{first}/{name}"));
    }
    Some(first.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_map() -> FxHashMap<String, String> {
        FxHashMap::default()
    }

    fn declared(packages: &[&str]) -> FxHashSet<String> {
        packages.iter().map(|pkg| (*pkg).to_string()).collect()
    }

    #[test]
    fn tsserver_maps_to_typescript() {
        let pkg = resolve_binary_to_packages("tsserver", Path::new("/nonexistent"), &empty_map());
        assert_eq!(pkg, ["typescript"]);
    }

    #[test]
    fn run_p_maps_to_npm_run_all_and_its_fork() {
        let pkg = resolve_binary_to_packages("run-p", Path::new("/nonexistent"), &empty_map());
        assert_eq!(pkg, ["npm-run-all", "npm-run-all2"]);
    }

    #[test]
    fn installed_fork_selects_one_static_candidate() {
        let mut map = FxHashMap::default();
        map.insert("run-p".to_string(), "npm-run-all2".to_string());
        let pkg = resolve_binary_to_packages("run-p", Path::new("/nonexistent"), &map);
        assert_eq!(pkg, ["npm-run-all2"]);
    }

    #[cfg(unix)]
    #[test]
    fn bin_link_selects_one_static_candidate() {
        let dir = tempfile::tempdir().unwrap();
        let bin_dir = dir.path().join("node_modules/.bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        std::os::unix::fs::symlink("../npm-run-all2/bin/run-s/index.js", bin_dir.join("run-s"))
            .unwrap();
        let pkg = resolve_binary_to_packages("run-s", dir.path(), &empty_map());
        assert_eq!(pkg, ["npm-run-all2"]);
    }

    #[test]
    fn unrelated_installed_package_does_not_override_static_candidates() {
        let mut map = FxHashMap::default();
        map.insert("run-p".to_string(), "wrong-package".to_string());
        let pkg = resolve_binary_to_packages("run-p", Path::new("/nonexistent"), &map);
        assert_eq!(pkg, ["npm-run-all", "npm-run-all2"]);
    }

    #[test]
    fn divergent_binaries_resolve_without_node_modules() {
        let cases = [
            ("ember", "ember-cli"),
            ("nest", "@nestjs/cli"),
            ("cap", "@capacitor/cli"),
            ("cucumber-js", "@cucumber/cucumber"),
            ("depcruise", "dependency-cruiser"),
            ("cz", "commitizen"),
            ("git-cz", "commitizen"),
            ("tsgo", "@typescript/native-preview"),
            ("flow", "flow-bin"),
            ("ncu", "npm-check-updates"),
            ("dotenv", "dotenv-cli"),
            ("dotenvx", "@dotenvx/dotenvx"),
            ("npmPkgJsonLint", "npm-package-json-lint"),
            ("i18next", "i18next-parser"),
            ("lingui", "@lingui/cli"),
            ("manypkg", "@manypkg/cli"),
            ("napi", "@napi-rs/cli"),
            ("napi-raw", "@napi-rs/cli"),
            ("taplo", "@taplo/cli"),
            ("tombi", "@tombi-toml/cli"),
            ("oxnode", "@oxc-node/cli"),
            ("ut", "utoo"),
            ("utx", "utoo"),
            ("ec", "editorconfig-checker"),
        ];
        for (binary, package) in cases {
            let pkg = resolve_binary_to_packages(binary, Path::new("/nonexistent"), &empty_map());
            assert!(
                pkg.iter().any(|candidate| candidate == package),
                "{binary} must resolve to {package}, got {pkg:?}"
            );
        }
    }

    #[test]
    fn tombi_maps_to_all_published_packages_and_prefers_installed() {
        let pkg = resolve_binary_to_packages("tombi", Path::new("/nonexistent"), &empty_map());
        assert_eq!(pkg, ["tombi", "@tombi-toml/cli", "@tombi-toml/tombi"]);

        let mut map = FxHashMap::default();
        map.insert("tombi".to_string(), "tombi".to_string());
        let installed = resolve_binary_to_packages("tombi", Path::new("/nonexistent"), &map);
        assert_eq!(installed, ["tombi"]);

        for candidate in ["tombi", "@tombi-toml/cli", "@tombi-toml/tombi"] {
            let known = resolve_known_dependency_binary(
                "tombi",
                Path::new("/nonexistent"),
                &empty_map(),
                &declared(&[candidate]),
            );
            assert_eq!(known.as_deref(), Some(candidate));
        }
    }

    #[test]
    fn known_dependency_binary_accepts_declared_fork() {
        let pkg = resolve_known_dependency_binary(
            "run-p",
            Path::new("/nonexistent"),
            &empty_map(),
            &declared(&["npm-run-all2"]),
        );
        assert_eq!(pkg.as_deref(), Some("npm-run-all2"));
    }

    #[test]
    fn bin_map_resolves_divergent_binary() {
        let mut map = FxHashMap::default();
        map.insert("attw".to_string(), "@arethetypeswrong/cli".to_string());
        let pkg = resolve_binary_to_packages("attw", Path::new("/nonexistent"), &map);
        assert_eq!(pkg, ["@arethetypeswrong/cli"]);
    }

    #[test]
    fn installed_provider_of_a_fallback_binary_wins() {
        let mut map = FxHashMap::default();
        map.insert("email".to_string(), "@acme/mailer".to_string());
        let pkg = resolve_binary_to_packages("email", Path::new("/nonexistent"), &map);
        assert_eq!(pkg, ["@acme/mailer"]);
        let pkg = resolve_binary_to_packages("email", Path::new("/nonexistent"), &empty_map());
        assert_eq!(pkg, ["react-email"]);
        let known = resolve_known_dependency_binary(
            "email",
            Path::new("/nonexistent"),
            &map,
            &declared(&["@acme/mailer", "react-email"]),
        );
        assert_eq!(known.as_deref(), Some("@acme/mailer"));
    }

    #[test]
    fn bin_map_does_not_override_static_table() {
        let mut map = FxHashMap::default();
        map.insert("tsc".to_string(), "wrong-package".to_string());
        let pkg = resolve_binary_to_packages("tsc", Path::new("/nonexistent"), &map);
        assert_eq!(pkg, ["typescript"]);
    }

    #[test]
    fn unknown_binary_returns_identity() {
        let pkg =
            resolve_binary_to_packages("some-random-tool", Path::new("/nonexistent"), &empty_map());
        assert_eq!(pkg, ["some-random-tool"]);
    }

    #[test]
    fn known_dependency_binary_accepts_declared_identity() {
        let pkg = resolve_known_dependency_binary(
            "envinfo",
            Path::new("/nonexistent"),
            &empty_map(),
            &declared(&["envinfo"]),
        );
        assert_eq!(pkg.as_deref(), Some("envinfo"));
    }

    #[test]
    fn known_dependency_binary_accepts_static_mapping_when_declared() {
        let pkg = resolve_known_dependency_binary(
            "tsc",
            Path::new("/nonexistent"),
            &empty_map(),
            &declared(&["typescript"]),
        );
        assert_eq!(pkg.as_deref(), Some("typescript"));
    }

    #[test]
    fn known_dependency_binary_accepts_bin_map_when_declared() {
        let mut map = FxHashMap::default();
        map.insert("attw".to_string(), "@arethetypeswrong/cli".to_string());
        let pkg = resolve_known_dependency_binary(
            "attw",
            Path::new("/nonexistent"),
            &map,
            &declared(&["@arethetypeswrong/cli"]),
        );
        assert_eq!(pkg.as_deref(), Some("@arethetypeswrong/cli"));
    }

    #[test]
    fn known_dependency_binary_rejects_identity_fallback_when_not_declared() {
        let pkg = resolve_known_dependency_binary(
            "some-random-tool",
            Path::new("/nonexistent"),
            &empty_map(),
            &FxHashSet::default(),
        );
        assert_eq!(pkg, None);
    }

    fn credit(used: &[&str], dev_dependencies: &str) -> FxHashSet<String> {
        let pkg = workspace_package(&format!(r#"{{"devDependencies": {dev_dependencies}}}"#));
        let mut used = declared(used);
        credit_npm_aliases_with_catalogs(&mut used, &[&pkg], None);
        used
    }

    #[test]
    fn npm_alias_is_credited_when_another_manifest_declares_the_target_plainly() {
        let root = workspace_package(r#"{"devDependencies": {"typescript": "^5.0.0"}}"#);
        let ws = workspace_package(
            r#"{"devDependencies": {"@typescript/native": "npm:typescript@~7.0.2"}}"#,
        );
        let mut used = declared(&["typescript"]);
        credit_npm_aliases_with_catalogs(&mut used, &[&root, &ws], None);
        assert_eq!(used, declared(&["typescript", "@typescript/native"]));
    }

    #[test]
    fn npm_alias_of_a_used_package_is_credited() {
        let used = credit(
            &["typescript"],
            r#"{"@typescript/native": "npm:typescript@~7.0.2", "idle": "npm:left-pad@1"}"#,
        );
        assert_eq!(used, declared(&["typescript", "@typescript/native"]));
    }

    #[test]
    fn npm_alias_is_credited_when_the_target_name_is_another_alias() {
        let used = credit(
            &["typescript"],
            r#"{"@typescript/native": "npm:typescript@7", "typescript": "npm:@typescript/typescript6@6"}"#,
        );
        assert!(used.contains("@typescript/native"));
    }

    #[test]
    fn npm_alias_is_not_credited_when_the_target_is_declared_plainly() {
        let used = credit(
            &["typescript"],
            r#"{"typescript": "^7.0.2", "typescript-5": "npm:typescript@5"}"#,
        );
        assert_eq!(used, declared(&["typescript"]));
    }

    fn credit_with_catalog(
        used: &[&str],
        dev_dependencies: &str,
        catalog: &str,
    ) -> FxHashSet<String> {
        let pkg = workspace_package(&format!(r#"{{"devDependencies": {dev_dependencies}}}"#));
        let catalogs = fallow_config::parse_pnpm_catalog_data(catalog).expect("valid YAML");
        let mut used = declared(used);
        credit_npm_aliases_with_catalogs(&mut used, &[&pkg], Some(&catalogs));
        used
    }

    #[test]
    fn npm_alias_from_a_catalog_is_credited() {
        let used = credit_with_catalog(
            &["typescript"],
            r#"{"@typescript/native": "catalog:", "typescript": "catalog:"}"#,
            "catalog:\n  \"@typescript/native\": npm:typescript@~7.0.2\n  typescript: npm:@typescript/typescript6@~6.0.2\n",
        );
        assert_eq!(used, declared(&["typescript", "@typescript/native"]));
    }

    #[test]
    fn npm_alias_from_a_named_catalog_is_credited() {
        let used = credit_with_catalog(
            &["vite"],
            r#"{"vite-next": "catalog:tools"}"#,
            "catalogs:\n  tools:\n    vite-next: npm:vite@^7.0.0\n",
        );
        assert_eq!(used, declared(&["vite", "vite-next"]));
    }

    #[test]
    fn npm_alias_from_a_catalog_is_not_credited_when_the_target_is_declared_plainly() {
        let used = credit_with_catalog(
            &["typescript"],
            r#"{"typescript": "catalog:", "typescript-5": "catalog:"}"#,
            "catalog:\n  typescript: ^7.0.2\n  typescript-5: npm:typescript@5\n",
        );
        assert_eq!(used, declared(&["typescript"]));
    }

    #[test]
    fn npm_alias_from_a_bun_catalog_in_the_root_package_json_is_credited() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("package.json"),
            r#"{"workspaces": {"packages": ["packages/*"], "catalogs": {"tools": {"vite-next": "npm:vite@^7.0.0"}}}}"#,
        )
        .unwrap();
        let pkg = workspace_package(r#"{"devDependencies": {"vite-next": "catalog:tools"}}"#);
        let catalogs = load_catalog_data(root.path(), &[&pkg]);
        let mut used = declared(&["vite"]);
        credit_npm_aliases_with_catalogs(&mut used, &[&pkg], catalogs.as_ref());
        assert_eq!(used, declared(&["vite", "vite-next"]));
    }

    #[test]
    fn pnpm_workspace_catalog_takes_precedence_over_the_root_package_json() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("pnpm-workspace.yaml"),
            "catalog:\n  vite-next: ^7.0.0\n",
        )
        .unwrap();
        std::fs::write(
            root.path().join("package.json"),
            r#"{"workspaces": {"catalog": {"vite-next": "npm:vite@^7.0.0"}}}"#,
        )
        .unwrap();
        let pkg = workspace_package(r#"{"devDependencies": {"vite-next": "catalog:"}}"#);
        let catalogs = load_catalog_data(root.path(), &[&pkg]);
        let mut used = declared(&["vite"]);
        credit_npm_aliases_with_catalogs(&mut used, &[&pkg], catalogs.as_ref());
        assert_eq!(used, declared(&["vite"]));
    }

    #[test]
    fn catalog_files_are_not_read_without_a_catalog_reference() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("pnpm-workspace.yaml"),
            "catalog:\n  vite-next: npm:vite@^7.0.0\n",
        )
        .unwrap();
        let pkg = workspace_package(r#"{"devDependencies": {"vite-next": "^7.0.0"}}"#);
        assert!(load_catalog_data(root.path(), &[&pkg]).is_none());
    }

    /// A catalog file that links out of the project is not read.
    #[cfg(unix)]
    #[test]
    fn catalog_file_that_links_out_of_the_project_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let outside = dir.path().join("outside.yaml");
        std::fs::write(&outside, "catalog:\n  vite-next: npm:vite@^7.0.0\n").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("pnpm-workspace.yaml")).unwrap();
        let pkg = workspace_package(r#"{"devDependencies": {"vite-next": "catalog:"}}"#);
        assert!(load_catalog_data(&root, &[&pkg]).is_none());
    }

    /// A named pipe in place of the catalog file does not block the run.
    #[cfg(unix)]
    #[test]
    fn catalog_file_that_is_a_named_pipe_is_not_read() {
        let root = tempfile::tempdir().unwrap();
        let fifo = root.path().join("pnpm-workspace.yaml");
        let status = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(status.success());
        let root_path = root.path().to_path_buf();
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let pkg = workspace_package(r#"{"devDependencies": {"vite-next": "catalog:"}}"#);
            let _ = send.send(load_catalog_data(&root_path, &[&pkg]).is_none());
        });
        let not_read = receive.recv_timeout(std::time::Duration::from_secs(10));
        assert_eq!(not_read, Ok(true));
    }

    #[test]
    fn bin_path_simple_package() {
        let path = std::path::Path::new("../eslint/bin/eslint.js");
        assert_eq!(
            extract_package_from_bin_path(path),
            Some("eslint".to_string())
        );
    }

    #[test]
    fn bin_path_keeps_the_package_that_bundles_the_command() {
        let path = Path::new("../outer/node_modules/inner/cli.js");
        assert_eq!(
            extract_package_from_bin_path(path).as_deref(),
            Some("outer")
        );
    }

    #[test]
    fn bin_path_scoped_package() {
        let path = std::path::Path::new("../@angular/cli/bin/ng");
        assert_eq!(
            extract_package_from_bin_path(path),
            Some("@angular/cli".to_string())
        );
    }

    #[test]
    fn bin_path_no_parent_dots() {
        let path = std::path::Path::new("webpack/bin/webpack.js");
        assert_eq!(
            extract_package_from_bin_path(path),
            Some("webpack".to_string())
        );
    }

    #[test]
    fn bin_path_only_dots() {
        let path = std::path::Path::new("../../..");
        assert_eq!(extract_package_from_bin_path(path), None);
    }

    #[test]
    fn bin_map_object_form() {
        let dir = tempfile::tempdir().unwrap();
        let nm = dir.path().join("node_modules/my-cli");
        std::fs::create_dir_all(&nm).unwrap();
        std::fs::write(
            nm.join("package.json"),
            r#"{"name": "my-cli", "bin": {"mycli": "./bin/cli.js", "mc": "./bin/short.js"}}"#,
        )
        .unwrap();

        let map = build_bin_to_package_map(&[dir.path()], &["my-cli".to_string()]);
        assert_eq!(&map["mycli"], "my-cli");
        assert_eq!(&map["mc"], "my-cli");
        assert!(!map.contains_key("my-cli"));
    }

    #[test]
    fn bin_map_string_form_unscoped() {
        let dir = tempfile::tempdir().unwrap();
        let nm = dir.path().join("node_modules/publint");
        std::fs::create_dir_all(&nm).unwrap();
        std::fs::write(
            nm.join("package.json"),
            r#"{"name": "publint", "bin": "./cli.js"}"#,
        )
        .unwrap();

        let map = build_bin_to_package_map(&[dir.path()], &["publint".to_string()]);
        assert_eq!(&map["publint"], "publint");
    }

    #[test]
    fn bin_map_string_form_scoped() {
        let dir = tempfile::tempdir().unwrap();
        let nm = dir.path().join("node_modules/@scope/my-tool");
        std::fs::create_dir_all(&nm).unwrap();
        std::fs::write(
            nm.join("package.json"),
            r#"{"name": "@scope/my-tool", "bin": "./cli.js"}"#,
        )
        .unwrap();

        let map = build_bin_to_package_map(&[dir.path()], &["@scope/my-tool".to_string()]);
        assert_eq!(&map["my-tool"], "@scope/my-tool");
    }

    #[test]
    fn bin_map_missing_node_modules() {
        let map = build_bin_to_package_map(&[Path::new("/nonexistent")], &["foo".to_string()]);
        assert!(map.is_empty());
    }

    #[test]
    fn bin_map_no_bin_field() {
        let dir = tempfile::tempdir().unwrap();
        let nm = dir.path().join("node_modules/lodash");
        std::fs::create_dir_all(&nm).unwrap();
        std::fs::write(
            nm.join("package.json"),
            r#"{"name": "lodash", "main": "index.js"}"#,
        )
        .unwrap();

        let map = build_bin_to_package_map(&[dir.path()], &["lodash".to_string()]);
        assert!(map.is_empty());
    }

    #[test]
    fn bin_map_workspace_fallback() {
        let root = tempfile::tempdir().unwrap();
        let ws = tempfile::tempdir().unwrap();
        let ws_nm = ws.path().join("node_modules/my-ws-tool");
        std::fs::create_dir_all(&ws_nm).unwrap();
        std::fs::write(
            ws_nm.join("package.json"),
            r#"{"name": "my-ws-tool", "bin": {"wstool": "./cli.js"}}"#,
        )
        .unwrap();

        let map = build_bin_to_package_map(&[root.path(), ws.path()], &["my-ws-tool".to_string()]);
        assert_eq!(&map["wstool"], "my-ws-tool");
    }

    #[test]
    fn bin_map_skips_a_dependency_name_that_is_not_a_package_directory() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("project");
        std::fs::create_dir_all(root.join("node_modules")).unwrap();
        let other = base.path().join("other");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(
            other.join("package.json"),
            r#"{"name": "other", "bin": {"othertool": "./cli.js"}}"#,
        )
        .unwrap();

        let map = build_bin_to_package_map(&[root.as_path()], &["../../other".to_string()]);

        assert!(map.is_empty(), "{map:?}");
    }

    #[test]
    #[cfg(unix)]
    fn bin_map_resolves_a_package_linked_from_outside_the_project() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("project");
        std::fs::create_dir_all(root.join("node_modules")).unwrap();
        let store = base.path().join("store/linked");
        std::fs::create_dir_all(&store).unwrap();
        std::fs::write(
            store.join("package.json"),
            r#"{"name": "linked", "bin": {"linkedtool": "./cli.js"}}"#,
        )
        .unwrap();
        std::os::unix::fs::symlink(&store, root.join("node_modules/linked")).unwrap();

        let map = build_bin_to_package_map(&[root.as_path()], &["linked".to_string()]);

        assert_eq!(map.get("linkedtool").map(String::as_str), Some("linked"));
    }

    fn workspace_package(json: &str) -> fallow_config::PackageJson {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn workspace_bin_object_form_maps_each_name() {
        let pkg = workspace_package(
            r#"{"name": "@scope/tool", "bin": {"my-tool": "./a.js", "tool-alias": "./b.js"}}"#,
        );
        let mut map = empty_map();
        add_workspace_binaries(&mut map, [&pkg], &declared(&["@scope/tool"]));
        assert_eq!(map.get("my-tool").map(String::as_str), Some("@scope/tool"));
        assert_eq!(
            map.get("tool-alias").map(String::as_str),
            Some("@scope/tool")
        );
    }

    #[test]
    fn workspace_bin_string_form_uses_unscoped_name() {
        let pkg = workspace_package(r#"{"name": "@eggjs/scripts", "bin": "./bin/cli.js"}"#);
        let mut map = empty_map();
        add_workspace_binaries(&mut map, [&pkg], &declared(&["@eggjs/scripts"]));
        assert_eq!(
            map.get("scripts").map(String::as_str),
            Some("@eggjs/scripts")
        );
    }

    #[test]
    fn undeclared_workspace_package_bins_are_skipped() {
        let pkg = workspace_package(r#"{"name": "@scope/tool", "bin": {"my-tool": "./a.js"}}"#);
        let mut map = empty_map();
        add_workspace_binaries(&mut map, [&pkg], &declared(&["other"]));
        assert!(map.is_empty());
    }

    #[test]
    fn node_modules_bin_entry_wins_over_workspace_bin() {
        let pkg = workspace_package(r#"{"name": "@scope/tool", "bin": {"my-tool": "./a.js"}}"#);
        let mut map = empty_map();
        map.insert("my-tool".to_string(), "installed-tool".to_string());
        add_workspace_binaries(&mut map, [&pkg], &declared(&["@scope/tool"]));
        assert_eq!(
            map.get("my-tool").map(String::as_str),
            Some("installed-tool")
        );
    }

    #[test]
    fn bin_fields_distinguish_absent_and_null_within_one_scan() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("package.json");
        let fields = BinFields::with_hasher(FxBuildHasher);
        assert!(package_bin_field(path.clone(), Some(&fields)).is_none());
        assert!(fields.is_empty(), "a read error must allow a retry");

        std::fs::write(&path, "{}").unwrap();
        assert!(matches!(
            package_bin_field(path.clone(), Some(&fields)),
            Some(PackageBinField::None)
        ));
        std::fs::write(&path, r#"{"bin":null}"#).unwrap();
        assert!(matches!(
            package_bin_field(path.clone(), Some(&fields)),
            Some(PackageBinField::None)
        ));

        let fresh = BinFields::with_hasher(FxBuildHasher);
        assert!(matches!(
            package_bin_field(path, Some(&fresh)),
            Some(PackageBinField::Other)
        ));
    }

    #[test]
    fn build_bin_map_missing_bin_key_stops_root_search() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        std::fs::create_dir_all(first.join("node_modules/pkg")).unwrap();
        std::fs::create_dir_all(second.join("node_modules/pkg")).unwrap();
        std::fs::write(
            first.join("node_modules/pkg/package.json"),
            r#"{"name": "pkg", "version": "2.0.0"}"#,
        )
        .unwrap();
        std::fs::write(
            second.join("node_modules/pkg/package.json"),
            r#"{"name": "pkg", "version": "1.0.0", "bin": {"tool": "./cli.js"}}"#,
        )
        .unwrap();

        let map = build_bin_to_package_map(&[first.as_path(), second.as_path()], &["pkg".into()]);
        assert!(!map.contains_key("tool"));
    }

    #[test]
    fn project_bin_map_keeps_differing_workspace_versions_and_skips_undeclaring_workspaces() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let ws_a = root.join("packages/a");
        let ws_b = root.join("packages/b");
        let ws_c = root.join("packages/c");

        std::fs::create_dir_all(ws_a.join("node_modules/tool")).unwrap();
        std::fs::create_dir_all(ws_b.join("node_modules/tool")).unwrap();
        std::fs::create_dir_all(ws_c.join("node_modules/tool")).unwrap();

        std::fs::write(
            ws_a.join("node_modules/tool/package.json"),
            r#"{"name": "tool", "version": "1.0.0"}"#,
        )
        .unwrap();
        std::fs::write(
            ws_b.join("node_modules/tool/package.json"),
            r#"{"name": "tool", "version": "2.0.0", "bin": {"tool-v2": "./cli.js"}}"#,
        )
        .unwrap();
        std::fs::write(
            ws_c.join("node_modules/tool/package.json"),
            r#"{"name": "tool", "version": "3.0.0", "bin": {"tool-stray": "./cli.js"}}"#,
        )
        .unwrap();

        let pkg_a = workspace_package(r#"{"name": "a", "dependencies": {"tool": "1.0.0"}}"#);
        let pkg_b = workspace_package(r#"{"name": "b", "dependencies": {"tool": "2.0.0"}}"#);
        let pkg_c = workspace_package(r#"{"name": "c"}"#);

        let workspaces = [
            (ws_a.as_path(), &pkg_a),
            (ws_b.as_path(), &pkg_b),
            (ws_c.as_path(), &pkg_c),
        ];
        let map = project_bin_map(root, None, &workspaces, &declared(&["tool"]));
        assert_eq!(map.get("tool-v2").map(String::as_str), Some("tool"));
        assert!(!map.contains_key("tool-stray"));
    }

    #[test]
    fn project_bin_map_finds_dependency_hoisted_to_ancestor_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let apps = root.join("apps");
        let web = apps.join("web");

        std::fs::create_dir_all(apps.join("node_modules/my-tool-pkg")).unwrap();
        std::fs::create_dir_all(&web).unwrap();
        std::fs::write(
            apps.join("node_modules/my-tool-pkg/package.json"),
            r#"{"name": "my-tool-pkg", "version": "1.0.0", "bin": {"mytool": "./cli.js"}}"#,
        )
        .unwrap();

        let apps_pkg = workspace_package(r#"{"name": "apps"}"#);
        let web_pkg =
            workspace_package(r#"{"name": "web", "devDependencies": {"my-tool-pkg": "1.0.0"}}"#);

        let workspaces = [(apps.as_path(), &apps_pkg), (web.as_path(), &web_pkg)];
        let map = project_bin_map(root, None, &workspaces, &declared(&["my-tool-pkg"]));
        assert_eq!(map.get("mytool").map(String::as_str), Some("my-tool-pkg"));
    }

    #[test]
    fn build_bin_map_null_bin_stops_root_search() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        std::fs::create_dir_all(first.join("node_modules/pkg")).unwrap();
        std::fs::create_dir_all(second.join("node_modules/pkg")).unwrap();
        std::fs::write(
            first.join("node_modules/pkg/package.json"),
            r#"{"name": "pkg", "bin": null}"#,
        )
        .unwrap();
        std::fs::write(
            second.join("node_modules/pkg/package.json"),
            r#"{"name": "pkg", "bin": {"tool": "./cli.js"}}"#,
        )
        .unwrap();

        let map = build_bin_to_package_map(&[first.as_path(), second.as_path()], &["pkg".into()]);
        assert!(!map.contains_key("tool"));
    }

    #[test]
    fn shared_bin_follows_the_installed_command_in_either_dependency_order() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("node_modules/pkg-a")).unwrap();
        std::fs::create_dir_all(root.join("node_modules/pkg-b")).unwrap();
        std::fs::write(
            root.join("node_modules/pkg-a/package.json"),
            r#"{"name": "pkg-a", "bin": {"shared": "./a.js"}}"#,
        )
        .unwrap();
        std::fs::write(
            root.join("node_modules/pkg-b/package.json"),
            r#"{"name": "pkg-b", "bin": {"shared": "./b.js"}}"#,
        )
        .unwrap();

        let check = |expected: &str| {
            for names in [
                vec!["pkg-a".into(), "pkg-b".into(), "pkg-a".into()],
                vec!["pkg-a".into(), "pkg-b".into()],
                vec!["pkg-b".into(), "pkg-a".into()],
            ] {
                let map = build_bin_to_package_map(&[root], &names);
                assert_eq!(map["shared"], expected);
            }
        };
        check("pkg-b");

        let command = root.join("node_modules/.bin/shared");
        std::fs::create_dir_all(command.parent().unwrap()).unwrap();
        std::fs::write(
            &command,
            "#!/bin/sh\n# cmd-shim-target=/project/node_modules/.pnpm/pkg-a@1/node_modules/pkg-a/a.js\n",
        )
        .unwrap();
        check("pkg-a");
        std::fs::write(&command, r#"exec node "$basedir/../pkg-a/a.js" "$@""#).unwrap();
        check("pkg-a");
        std::fs::write(
            &command,
            "# cmd-shim-target=/project/node_modules/other/a.js\n",
        )
        .unwrap();
        check("pkg-b");

        #[cfg(unix)]
        {
            let store = root.join("node_modules/.pnpm/real@1/node_modules");
            std::fs::create_dir_all(&store).unwrap();
            let alias = root.join("node_modules/pkg-a");
            let real = store.join("real");
            std::fs::rename(&alias, &real).unwrap();
            std::os::unix::fs::symlink(&real, &alias).unwrap();
            std::fs::write(real.join("a.js"), "").unwrap();
            std::fs::write(
                &command,
                r#"exec node "$basedir/../.pnpm/real@1/node_modules/real/a.js" "$@""#,
            )
            .unwrap();
            check("pkg-a");

            std::fs::remove_file(&command).unwrap();
            std::os::unix::fs::symlink("../pkg-a/a.js", command).unwrap();
            check("pkg-a");
        }
    }

    #[test]
    fn build_bin_map_duplicate_bin_key_keeps_last() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        std::fs::write(
            root.join("node_modules/pkg/package.json"),
            r#"{"name": "pkg", "bin": {"first": "./a.js"}, "bin": {"second": "./b.js"}}"#,
        )
        .unwrap();

        let map = build_bin_to_package_map(&[root], &["pkg".into()]);
        assert!(!map.contains_key("first"));
        assert_eq!(map.get("second").map(String::as_str), Some("pkg"));
    }

    #[cfg(unix)]
    #[test]
    fn build_bin_map_unreadable_node_modules_falls_back_to_direct_probe() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let nm = root.join("node_modules");
        std::fs::create_dir_all(nm.join("pkg")).unwrap();
        std::fs::write(
            nm.join("pkg/package.json"),
            r#"{"name": "pkg", "bin": {"exec-only": "./cli.js"}}"#,
        )
        .unwrap();

        std::fs::set_permissions(&nm, std::fs::Permissions::from_mode(0o111)).unwrap();
        let map = build_bin_to_package_map(&[root], &["pkg".into()]);
        std::fs::set_permissions(&nm, std::fs::Permissions::from_mode(0o755)).unwrap();

        assert_eq!(map.get("exec-only").map(String::as_str), Some("pkg"));
    }
}
