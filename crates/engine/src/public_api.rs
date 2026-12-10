//! Public API graph helpers owned by the engine boundary.

use std::path::{Component, Path, PathBuf};

use fallow_config::{
    PackageEntryField, PackageJson, ResolvedConfig, TsconfigOutputMap, TsconfigOutputResolution,
    WorkspaceInfo,
};
use fallow_types::discover::FileId;
use fallow_types::extract::ImportedName;
use rustc_hash::{FxHashMap, FxHashSet};

use fallow_graph::resolve::{OUTPUT_DIRS, directory_index_entry, output_entry_to_source_path};

use crate::{
    discover::{EntryPoint, EntryPointSource, SOURCE_EXTENSIONS},
    module_graph::RetainedModuleGraph,
};

/// Compute the exports-aware public API entry-point set for a project graph.
#[must_use]
pub fn public_api_package_entry_points(
    graph: &RetainedModuleGraph,
    config: &ResolvedConfig,
    root_pkg: Option<&PackageJson>,
    workspaces: &[WorkspaceInfo],
) -> FxHashSet<FileId> {
    collect_public_api_entry_points(graph, config, root_pkg, workspaces).files
}

/// The published entry points of a project graph, with the facts that the
/// signature comparison of the review brief reads.
#[derive(Debug, Default)]
pub struct PublicApiEntryPoints {
    /// The source path of each resolved entry point, sorted, without
    /// duplicates. [`public_api_entry_paths_for_graph`] returns the same list.
    pub paths: Vec<PathBuf>,
    /// The paths of `paths` that only the `bin` field of a manifest names and
    /// that have a JavaScript extension. Such a file runs as a command, so no
    /// consumer imports it.
    pub bin_scripts: FxHashSet<PathBuf>,
    /// The target of each `exports` subpath with a `*`, as a root-relative
    /// path with `/` separators, mapped to the sorted root-relative directories
    /// of the manifests that declare it (`""` for the root package). The
    /// resolver gives such a target no source file.
    pub wildcard_targets: std::collections::BTreeMap<String, Vec<String>>,
}

/// The published entry points of a project graph with their origin facts.
#[must_use]
pub fn public_api_entry_points_for_graph(
    graph: &RetainedModuleGraph,
    config: &ResolvedConfig,
    workspaces: &[WorkspaceInfo],
) -> PublicApiEntryPoints {
    let root_pkg = fallow_config::load_dir_package_json(&config.root);
    let collected = collect_public_api_entry_points(graph, config, root_pkg.as_ref(), workspaces);
    let modules = graph.as_graph().modules();
    let path_of = |file_id: &FileId| {
        modules
            .get(file_id.0 as usize)
            .map(|module| module.path.clone())
    };
    let mut paths = collected
        .files
        .iter()
        .filter_map(path_of)
        .collect::<Vec<_>>();
    paths.sort();
    paths.dedup();
    let bin_scripts = collected
        .bin_manifest_files
        .difference(&collected.non_bin_manifest_files)
        .filter_map(path_of)
        .filter(|path| is_javascript_path(path))
        .collect();
    let wildcard_targets = collected
        .wildcard_targets
        .into_iter()
        .map(|(target, packages)| (target, packages.into_iter().collect()))
        .collect();
    PublicApiEntryPoints {
        paths,
        bin_scripts,
        wildcard_targets,
    }
}

fn is_javascript_path(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| matches!(extension, "js" | "mjs" | "cjs" | "jsx"))
}

/// The entry points that the manifests of a project name.
struct EntryPointCollector<'a> {
    project_root: &'a Path,
    canonical_project_root: PathBuf,
    files: FxHashSet<FileId>,
    /// The files that a manifest `bin` field names.
    bin_manifest_files: FxHashSet<FileId>,
    /// The files that a manifest field other than `bin` names.
    non_bin_manifest_files: FxHashSet<FileId>,
    /// Each `exports` wildcard target mapped to the root-relative directories
    /// of the manifests that declare it (`""` for the root package).
    wildcard_targets: std::collections::BTreeMap<String, std::collections::BTreeSet<String>>,
}

impl EntryPointCollector<'_> {
    fn add_manifest_entry(&mut self, file_id: FileId, is_bin: bool) {
        self.files.insert(file_id);
        if is_bin {
            self.bin_manifest_files.insert(file_id);
        } else {
            self.non_bin_manifest_files.insert(file_id);
        }
    }

    /// Record a fallback source-index entry for a package without `exports`.
    /// This fallback is not a manifest field, so a file that only `bin` names
    /// keeps its `bin`-only origin.
    fn add_fallback_entry(&mut self, file_id: FileId) {
        self.files.insert(file_id);
    }

    fn relative_to_project(&self, path: &Path) -> Option<PathBuf> {
        path.strip_prefix(self.project_root)
            .ok()
            .map(Path::to_path_buf)
            .or_else(|| {
                dunce::canonicalize(path)
                    .ok()?
                    .strip_prefix(&self.canonical_project_root)
                    .ok()
                    .map(Path::to_path_buf)
            })
    }

    /// Record the root-relative target of an `exports` wildcard subpath and
    /// the declaring package root.
    fn add_wildcard_target(&mut self, package_root: &Path, entry: &str) {
        let package_relative = self
            .relative_to_project(package_root)
            .unwrap_or_default()
            .to_string_lossy()
            .replace('\\', "/");
        let target = package_root.join(entry.trim_start_matches("./"));
        let relative = target
            .strip_prefix(self.project_root)
            .ok()
            .map(Path::to_path_buf)
            .or_else(|| {
                let canonical_package = dunce::canonicalize(package_root).ok()?;
                let target = canonical_package.join(entry.trim_start_matches("./"));
                target
                    .strip_prefix(&self.canonical_project_root)
                    .ok()
                    .map(Path::to_path_buf)
            });
        if let Some(relative) = relative {
            self.wildcard_targets
                .entry(relative.to_string_lossy().replace('\\', "/"))
                .or_default()
                .insert(package_relative);
        }
    }
}

fn collect_public_api_entry_points<'a>(
    graph: &RetainedModuleGraph,
    config: &'a ResolvedConfig,
    root_pkg: Option<&PackageJson>,
    workspaces: &[WorkspaceInfo],
) -> EntryPointCollector<'a> {
    let graph = graph.as_graph();
    let path_to_file_id = graph_path_to_file_id(graph);
    let mut collector = EntryPointCollector {
        project_root: &config.root,
        canonical_project_root: dunce::canonicalize(&config.root)
            .unwrap_or_else(|_| config.root.clone()),
        files: FxHashSet::default(),
        bin_manifest_files: FxHashSet::default(),
        non_bin_manifest_files: FxHashSet::default(),
        wildcard_targets: std::collections::BTreeMap::new(),
    };
    if let Some(pkg) = root_pkg {
        add_package_public_api_entry_points(
            &mut collector,
            graph,
            &path_to_file_id,
            &config.root,
            pkg,
        );
        add_exportless_package_source_indexes(&mut collector, graph, &config.root, pkg);
    }
    add_workspace_public_api_entry_points(
        &mut collector,
        graph,
        &path_to_file_id,
        workspaces,
        &config.public_packages,
    );
    collector
}

/// Compute public export keys for a retained project graph.
#[must_use]
pub fn public_export_keys_for_graph(
    graph: &RetainedModuleGraph,
    config: &ResolvedConfig,
    workspaces: &[WorkspaceInfo],
    root: &Path,
) -> FxHashSet<String> {
    let root_pkg = fallow_config::load_dir_package_json(&config.root);
    let public_entries =
        public_api_package_entry_points(graph, config, root_pkg.as_ref(), workspaces);
    graph.public_export_keys(&public_entries, root)
}

/// Workspace consumers of each public export of a retained project graph,
/// keyed like [`public_export_keys_for_graph`].
///
/// A consumer is a file of another package that imports the export name from
/// the entry point module, for example through the package specifier. A file
/// inside the same package can import the declaration directly, so it does not
/// depend on the public surface. Namespace imports and re-exports do not
/// name the export, so they do not count. A key with no workspace consumer is
/// absent. Each consumer list holds root-relative paths, sorted.
#[must_use]
pub fn public_export_consumers_for_graph(
    graph: &RetainedModuleGraph,
    config: &ResolvedConfig,
    workspaces: &[WorkspaceInfo],
    root: &Path,
) -> FxHashMap<String, Vec<String>> {
    let root_pkg = fallow_config::load_dir_package_json(&config.root);
    let public_entries =
        public_api_package_entry_points(graph, config, root_pkg.as_ref(), workspaces);
    let graph = graph.as_graph();
    let modules = graph.modules();
    let public_keys = graph.public_export_keys(&public_entries, root);
    let package_of = |file: FileId| -> Option<&Path> {
        let path = &modules.get(file.0 as usize)?.path;
        workspaces
            .iter()
            .map(|workspace| workspace.root.as_path())
            .filter(|package_root| path.starts_with(package_root))
            .max_by_key(|package_root| package_root.as_os_str().len())
    };
    let mut consumers: FxHashMap<String, Vec<String>> = FxHashMap::default();
    for entry in &public_entries {
        let Some(entry_module) = modules.get(entry.0 as usize) else {
            continue;
        };
        let entry_rel = relative_key(&entry_module.path, root);
        let entry_package = package_of(*entry);
        let importers = graph
            .reverse_deps
            .get(entry.0 as usize)
            .map_or(&[][..], Vec::as_slice);
        for importer in importers {
            if package_of(*importer) == entry_package {
                continue;
            }
            let Some(importer_module) = modules.get(importer.0 as usize) else {
                continue;
            };
            let importer_rel = relative_key(&importer_module.path, root);
            let names = graph
                .outgoing_edge_summaries(*importer)
                .filter(|edge| edge.target == *entry)
                .flat_map(|edge| edge.symbols)
                .filter_map(|symbol| match &symbol.imported_name {
                    ImportedName::Named(name) => Some(name.as_str()),
                    ImportedName::Default => Some("default"),
                    ImportedName::Namespace | ImportedName::SideEffect => None,
                });
            for name in names {
                let key = format!("{entry_rel}::{name}");
                if public_keys.contains(&key) {
                    consumers.entry(key).or_default().push(importer_rel.clone());
                }
            }
        }
    }
    for files in consumers.values_mut() {
        files.sort_unstable();
        files.dedup();
    }
    consumers
}

fn relative_key(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// Resolve exports-aware package entry points to their source paths for
/// semantic API-surface queries.
#[must_use]
pub fn public_api_entry_paths_for_graph(
    graph: &RetainedModuleGraph,
    config: &ResolvedConfig,
    workspaces: &[WorkspaceInfo],
) -> Vec<PathBuf> {
    public_api_entry_points_for_graph(graph, config, workspaces).paths
}

fn graph_path_to_file_id(graph: &fallow_graph::graph::ModuleGraph) -> FxHashMap<PathBuf, FileId> {
    graph
        .modules()
        .iter()
        .map(|module| (module.path.clone(), module.file_id))
        .collect()
}

fn add_workspace_public_api_entry_points(
    collector: &mut EntryPointCollector<'_>,
    graph: &fallow_graph::graph::ModuleGraph,
    path_to_file_id: &FxHashMap<PathBuf, FileId>,
    workspaces: &[WorkspaceInfo],
    public_packages: &[String],
) {
    for workspace in workspaces
        .iter()
        .filter(|workspace| fallow_config::workspace_is_public(&workspace.name, public_packages))
    {
        let Some(pkg) = fallow_config::load_dir_package_json(&workspace.root) else {
            continue;
        };
        add_package_public_api_entry_points(
            collector,
            graph,
            path_to_file_id,
            &workspace.root,
            &pkg,
        );
        add_exportless_package_source_indexes(collector, graph, &workspace.root, &pkg);
    }
}

fn add_package_public_api_entry_points(
    collector: &mut EntryPointCollector<'_>,
    graph: &fallow_graph::graph::ModuleGraph,
    path_to_file_id: &FxHashMap<PathBuf, FileId>,
    package_root: &Path,
    package_json: &PackageJson,
) {
    if package_json.private.unwrap_or(false) {
        return;
    }

    let output_map = TsconfigOutputMap::from_project(package_root);
    let resolver = graph.package_entry_resolver(package_root);
    let file_id_for =
        |path: &Path| resolver.file_id(path, |candidate| path_to_file_id.get(candidate).copied());
    let canonical_project_root = collector.canonical_project_root.clone();
    for (field, entry) in package_json.entry_points_by_field() {
        if field == PackageEntryField::Exports
            && entry.contains('*')
            && !entry_has_parent_dir(&entry)
        {
            collector.add_wildcard_target(package_root, &entry);
            continue;
        }
        let Some(entry_point) = resolve_public_api_entry_path(
            package_root,
            &entry,
            &canonical_project_root,
            EntryPointSource::PackageJsonExports,
            &output_map,
            &|path| file_id_for(path).is_some(),
        ) else {
            continue;
        };

        if let Some(file_id) = file_id_for(&entry_point.path) {
            collector.add_manifest_entry(file_id, field == PackageEntryField::Bin);
        }
    }
}

/// Resolve a package entry to a source path.
///
/// `is_discovered` returns `true` for a path in the graph. A `lib/` entry
/// outside the graph maps to `src/`, the same as a missing `lib/` entry.
fn resolve_public_api_entry_path(
    base: &Path,
    entry: &str,
    canonical_root: &Path,
    source: EntryPointSource,
    output_map: &TsconfigOutputMap,
    is_discovered: &dyn Fn(&Path) -> bool,
) -> Option<EntryPoint> {
    if entry.contains('*') || entry_has_parent_dir(entry) {
        return None;
    }

    match output_map.resolve_source_for_entry(entry, SOURCE_EXTENSIONS) {
        TsconfigOutputResolution::Resolved(source_path) => {
            return validated_entry_point(&source_path, canonical_root, source);
        }
        TsconfigOutputResolution::ConfiguredButUnresolved => {}
        TsconfigOutputResolution::ConfiguredWithoutSource => {
            // The tsconfig claims the output but names no file, so a bundler
            // can own it. Only an analyzed source file under `src/` counts.
            if let Some(source_path) =
                output_entry_to_source_path(base, entry, SOURCE_EXTENSIONS, is_discovered)
                    .filter(|source_path| is_discovered(source_path))
            {
                return validated_entry_point(&source_path, canonical_root, source);
            }
        }
        TsconfigOutputResolution::Unconfigured => {
            if let Some(source_path) =
                output_entry_to_source_path(base, entry, SOURCE_EXTENSIONS, is_discovered)
            {
                return validated_entry_point(&source_path, canonical_root, source);
            }

            if is_entry_in_output_dir(entry)
                && let Some(source_path) = try_source_index_fallback(base)
            {
                return validated_entry_point(&source_path, canonical_root, source);
            }
        }
    }

    resolve_entry_via_filesystem_probe(base, entry, canonical_root, source)
}

fn resolve_entry_via_filesystem_probe(
    base: &Path,
    entry: &str,
    canonical_root: &Path,
    source: EntryPointSource,
) -> Option<EntryPoint> {
    let resolved = base.join(entry);

    if resolved.is_file() {
        return validated_entry_point(&resolved, canonical_root, source);
    }

    for ext in SOURCE_EXTENSIONS {
        let with_ext = resolved.with_extension(ext);
        if with_ext.is_file() {
            return validated_entry_point(&with_ext, canonical_root, source);
        }
    }

    if let Some(index_entry) = directory_index_entry(&resolved, SOURCE_EXTENSIONS) {
        return validated_entry_point(&index_entry, canonical_root, source);
    }

    if is_package_root_index_entry(entry)
        && let Some(source_path) = try_source_index_fallback(base)
    {
        return validated_entry_point(&source_path, canonical_root, source);
    }

    None
}

fn entry_has_parent_dir(entry: &str) -> bool {
    Path::new(entry)
        .components()
        .any(|component| matches!(component, Component::ParentDir))
}

fn validated_entry_point(
    candidate: &Path,
    canonical_root: &Path,
    source: EntryPointSource,
) -> Option<EntryPoint> {
    let canonical_candidate = dunce::canonicalize(candidate).ok()?;
    canonical_candidate
        .starts_with(canonical_root)
        .then(|| EntryPoint {
            path: candidate.to_path_buf(),
            source,
        })
}

fn is_package_root_index_entry(entry: &str) -> bool {
    let mut components = Path::new(entry)
        .components()
        .filter(|component| !matches!(component, Component::CurDir));

    let Some(Component::Normal(file_name)) = components.next() else {
        return false;
    };
    if components.next().is_some() {
        return false;
    }

    file_name
        .to_str()
        .is_some_and(|name| name == "index" || name.starts_with("index."))
}

fn is_entry_in_output_dir(entry: &str) -> bool {
    Path::new(entry).components().any(|component| {
        if let Component::Normal(name) = component
            && let Some(name) = name.to_str()
        {
            return OUTPUT_DIRS.contains(&name);
        }
        false
    })
}

fn try_source_index_fallback(base: &Path) -> Option<PathBuf> {
    for ext in SOURCE_EXTENSIONS {
        let candidate = base.join("src").join(format!("index.{ext}"));
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn add_exportless_package_source_indexes(
    collector: &mut EntryPointCollector<'_>,
    graph: &fallow_graph::graph::ModuleGraph,
    package_root: &Path,
    package_json: &PackageJson,
) {
    if package_json.private.unwrap_or(false) || package_json.exports.is_some() {
        return;
    }

    let mut roots = vec![package_root.to_path_buf()];
    if let Ok(canonical) = dunce::canonicalize(package_root) {
        roots.push(canonical);
    }

    for module in graph.modules() {
        if roots
            .iter()
            .any(|root| is_source_index_under_package(&module.path, root))
        {
            collector.add_fallback_entry(module.file_id);
        }
    }
}

fn is_source_index_under_package(path: &Path, package_root: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(package_root) else {
        return false;
    };

    if !matches!(
        relative.components().next(),
        Some(std::path::Component::Normal(segment)) if segment == "src"
    ) {
        return false;
    }

    path.file_stem()
        .and_then(|stem| stem.to_str())
        .is_some_and(|stem| stem == "index")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::AnalysisSession;

    fn fixture_root() -> PathBuf {
        std::path::PathBuf::from(
            std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
        )
        .join("../../tests/fixtures/public-package-members")
    }

    fn public_entry_paths(session: &AnalysisSession) -> Vec<PathBuf> {
        let artifacts = session
            .analyze_dead_code_with_artifacts(false, true)
            .expect("analysis succeeds");
        let graph = artifacts.graph.expect("retained graph");
        public_api_entry_paths_for_graph(&graph, session.config(), session.workspaces())
    }

    #[test]
    fn workspace_public_entries_require_public_packages_selection() {
        let root = fixture_root();
        let unselected = AnalysisSession::load_with_config(&root, None, |config| {
            config.public_packages.clear();
        })
        .expect("unselected session loads");

        assert!(public_entry_paths(&unselected).is_empty());

        let selected = AnalysisSession::load_with_config(&root, None, |config| {
            config.public_packages = vec!["@workspace/public-lib".to_string()];
        })
        .expect("selected session loads");
        let selected_paths = public_entry_paths(&selected);

        assert_eq!(selected_paths.len(), 1);
        assert!(selected_paths[0].ends_with("packages/public-lib/src/index.ts"));
    }

    #[test]
    fn package_output_entries_resolve_through_tsconfig_with_outputs_present_or_absent() {
        let directory = tempfile::tempdir().expect("temporary project directory");
        let root = directory.path();
        std::fs::create_dir_all(root.join("source")).expect("source directory");
        std::fs::create_dir_all(root.join("distribution")).expect("output directory");
        std::fs::write(
            root.join("package.json"),
            r#"{
                "name": "configured-output-package",
                "exports": {
                    ".": {
                        "types": "./distribution/index.d.ts",
                        "import": "./distribution/index.js"
                    }
                }
            }"#,
        )
        .expect("package manifest");
        std::fs::write(
            root.join("tsconfig.build.json"),
            r#"{
                "compilerOptions": {
                    "rootDir": "./source",
                    "outDir": "./distribution"
                },
                "include": ["source"]
            }"#,
        )
        .expect("TypeScript config");
        std::fs::write(
            root.join("source/index.ts"),
            "export const publicValue = 1;\n",
        )
        .expect("source entry");
        std::fs::write(
            root.join("source/internal.ts"),
            "export const internalValue = 1;\n",
        )
        .expect("unrelated source file");
        std::fs::write(
            root.join("distribution/index.js"),
            "export const publicValue = 1;\n",
        )
        .expect("generated JavaScript entry");
        std::fs::write(
            root.join("distribution/index.d.ts"),
            "export declare const publicValue: 1;\n",
        )
        .expect("generated declaration entry");

        let with_outputs = AnalysisSession::load_with_config(root, None, |_| {})
            .expect("project with outputs loads");
        let expected = root.join("source/index.ts");
        assert_eq!(
            public_entry_paths(&with_outputs),
            vec![expected.clone()],
            "configured output entries should resolve to their source entry, without exposing unrelated source files"
        );

        std::fs::remove_dir_all(root.join("distribution")).expect("remove generated outputs");
        let without_outputs = AnalysisSession::load_with_config(root, None, |_| {})
            .expect("project without outputs loads");
        assert_eq!(
            public_entry_paths(&without_outputs),
            vec![expected],
            "configured output entries should still resolve when build artifacts are absent"
        );
    }

    #[test]
    fn out_dir_without_root_dir_resolves_public_subpaths_and_bin() {
        let directory = tempfile::tempdir().expect("temporary project directory");
        let root = directory.path();
        std::fs::create_dir_all(root.join("src")).expect("source directory");
        std::fs::write(
            root.join("package.json"),
            r#"{
                "name": "out-dir-only-package",
                "main": "./dist/index.js",
                "bin": "./dist/cli.js",
                "exports": {
                    ".": "./dist/index.js",
                    "./browser": "./dist/browser.js"
                }
            }"#,
        )
        .expect("package manifest");
        std::fs::write(
            root.join("tsconfig.json"),
            r#"{"compilerOptions":{"outDir":"./dist"},"include":["src"]}"#,
        )
        .expect("TypeScript config");
        for name in ["index.ts", "browser.ts", "cli.ts", "internal.ts"] {
            std::fs::write(
                root.join("src").join(name),
                format!("export const {} = 1;\n", name.trim_end_matches(".ts")),
            )
            .expect("source module");
        }

        let session = AnalysisSession::load_with_config(root, None, |_| {})
            .expect("outDir-only package loads");
        let entries = public_entry_paths(&session);
        for entry in ["src/index.ts", "src/browser.ts", "src/cli.ts"] {
            assert!(
                entries.iter().any(|path| path.ends_with(entry)),
                "public output entry {entry} should map to its source, public entries: {entries:?}"
            );
        }
        assert!(
            !entries.iter().any(|path| path.ends_with("src/internal.ts")),
            "mapping public outputs must not expose unrelated source files, public entries: {entries:?}"
        );
    }

    #[test]
    fn declaration_dir_without_out_dir_resolves_package_types_entries() {
        for with_output in [true, false] {
            let directory = tempfile::tempdir().expect("temporary project directory");
            let root = directory.path();
            std::fs::create_dir_all(root.join("source")).expect("source directory");
            std::fs::write(
                root.join("package.json"),
                r#"{
                    "name":"declaration-only-package",
                    "types":"./types/index.d.ts",
                    "exports":{".":{"types":"./types/index.d.ts"}}
                }"#,
            )
            .expect("package manifest");
            std::fs::write(
                root.join("tsconfig.build.json"),
                r#"{
                    "compilerOptions": {
                        "rootDir":"./source",
                        "declarationDir":"./types"
                    }
                }"#,
            )
            .expect("TypeScript config");
            std::fs::write(
                root.join("source/index.ts"),
                "export const publicValue = 1;\n",
            )
            .expect("source entry");
            std::fs::write(
                root.join("source/internal.ts"),
                "export const internalValue = 1;\n",
            )
            .expect("unrelated source file");
            if with_output {
                std::fs::create_dir_all(root.join("types")).expect("types directory");
                std::fs::write(
                    root.join("types/index.d.ts"),
                    "export declare const publicValue: 1;\n",
                )
                .expect("generated declaration entry");
            }

            let session = AnalysisSession::load_with_config(root, None, |_| {})
                .expect("declaration-only project loads");
            assert_eq!(
                public_entry_paths(&session),
                vec![root.join("source/index.ts")],
                "declarationDir should resolve with output present={with_output}"
            );
        }
    }

    #[test]
    fn lib_public_entry_maps_to_source_only_when_lib_is_missing() {
        for with_lib in [false, true] {
            let directory = tempfile::tempdir().expect("temporary project directory");
            let root = directory.path();
            std::fs::create_dir_all(root.join("src")).expect("source directory");
            std::fs::write(
                root.join("package.json"),
                r#"{"name":"lib-output-package","exports":{".":"./lib/index.mjs","./package.json":"./package.json"}}"#,
            )
            .expect("package manifest");
            std::fs::write(root.join("src/index.ts"), "export const value = 1;\n")
                .expect("source entry");
            if with_lib {
                std::fs::create_dir_all(root.join("lib")).expect("lib directory");
                std::fs::write(root.join("lib/index.mjs"), "export const value = 1;\n")
                    .expect("hand-written lib entry");
            }

            let session =
                AnalysisSession::load_with_config(root, None, |_| {}).expect("project loads");
            let entries = public_entry_paths(&session);
            assert_eq!(
                entries.iter().any(|path| path.ends_with("src/index.ts")),
                !with_lib,
                "src/index.ts is a public entry only when lib/ is missing (with_lib={with_lib}), entries: {entries:?}"
            );
            assert_eq!(
                entries.iter().any(|path| path.ends_with("lib/index.mjs")),
                with_lib,
                "a lib/ file on disk stays the public entry (with_lib={with_lib}), entries: {entries:?}"
            );
        }
    }

    /// A `noEmit` tsconfig claims `dist/` but maps no file. A bundler emits
    /// `dist/core.mjs` from `src/core/index.ts`.
    #[test]
    fn configured_output_without_source_maps_public_entry_to_src() {
        let directory = tempfile::tempdir().expect("temporary project directory");
        let root = directory.path();
        std::fs::create_dir_all(root.join("src/core")).expect("source directory");
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"bundled-package","exports":{"./core":{"types":"./dist/core/index.d.ts","import":"./dist/core.mjs"}}}"#,
        )
        .expect("package manifest");
        std::fs::write(
            root.join("tsconfig.json"),
            r#"{"compilerOptions":{"rootDir":"./src","outDir":"./dist","noEmit":true}}"#,
        )
        .expect("TypeScript config");
        std::fs::write(root.join("src/core/index.ts"), "export const value = 1;\n")
            .expect("source entry");
        std::fs::write(root.join("src/internal.ts"), "export const value = 1;\n")
            .expect("unrelated source file");

        let session = AnalysisSession::load_with_config(root, None, |_| {}).expect("project loads");
        let entries = public_entry_paths(&session);
        assert!(
            entries
                .iter()
                .any(|path| path.ends_with("src/core/index.ts")),
            "the bundled output maps to its source directory index, entries: {entries:?}"
        );
        assert!(
            !entries.iter().any(|path| path.ends_with("src/internal.ts")),
            "an unrelated source file must not become a public entry, entries: {entries:?}"
        );
    }

    #[test]
    fn ignored_lib_public_entry_on_disk_maps_to_source() {
        let directory = tempfile::tempdir().expect("temporary project directory");
        let root = directory.path();
        std::fs::create_dir_all(root.join("src")).expect("source directory");
        std::fs::create_dir_all(root.join("lib")).expect("lib directory");
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"lib-output-package","exports":{".":"./lib/index.mjs"}}"#,
        )
        .expect("package manifest");
        std::fs::write(
            root.join(".fallowrc.json"),
            r#"{"ignorePatterns":["lib/**"]}"#,
        )
        .expect("fallow config");
        std::fs::write(root.join("src/index.ts"), "export const value = 1;\n")
            .expect("source entry");
        std::fs::write(root.join("lib/index.mjs"), "export const value = 1;\n")
            .expect("ignored build output");

        let session = AnalysisSession::load_with_config(root, None, |_| {}).expect("project loads");
        let entries = public_entry_paths(&session);
        assert!(
            entries.iter().any(|path| path.ends_with("src/index.ts")),
            "a lib/ entry outside the discovered file set maps to src/, entries: {entries:?}"
        );
    }

    #[test]
    fn ambiguous_configured_output_does_not_use_legacy_public_entry_guess() {
        for with_output in [true, false] {
            let directory = tempfile::tempdir().expect("temporary project directory");
            let root = directory.path();
            for source_dir in ["source", "src"] {
                std::fs::create_dir_all(root.join(source_dir)).expect("source directory");
                std::fs::write(
                    root.join(source_dir).join("index.ts"),
                    "export const value = 1;\n",
                )
                .expect("source entry");
            }
            std::fs::write(
                root.join("package.json"),
                r#"{"name":"ambiguous-output-package","exports":{".":"./dist/index.js","./runtime":"./runtime.ts"}}"#,
            )
            .expect("package manifest");
            std::fs::write(root.join("runtime.ts"), "export const runtime = 1;\n")
                .expect("independent runtime export");
            for (config_name, source_dir) in [
                ("tsconfig.source.json", "source"),
                ("tsconfig.src.json", "src"),
            ] {
                std::fs::write(
                    root.join(config_name),
                    format!(
                        r#"{{"compilerOptions":{{"rootDir":"./{source_dir}","outDir":"./dist"}}}}"#
                    ),
                )
                .expect("TypeScript config");
            }
            if with_output {
                std::fs::create_dir_all(root.join("dist")).expect("output directory");
                std::fs::write(root.join("dist/index.js"), "export const value = 1;\n")
                    .expect("generated output");
            }

            let session = AnalysisSession::load_with_config(root, None, |_| {})
                .expect("ambiguous project loads");
            let entries = public_entry_paths(&session);
            assert!(
                !entries.iter().any(|path| path.ends_with("src/index.ts")),
                "an ambiguous configured map must not expose the legacy src guess with output present={with_output}, entries: {entries:?}"
            );
            assert!(
                !entries.iter().any(|path| path.ends_with("source/index.ts")),
                "an ambiguous configured map must not expose either source candidate, entries: {entries:?}"
            );
        }

        let legacy = tempfile::tempdir().expect("legacy project directory");
        std::fs::create_dir_all(legacy.path().join("src")).expect("legacy source directory");
        std::fs::write(
            legacy.path().join("package.json"),
            r#"{"name":"legacy-output-package","main":"./dist/index.js"}"#,
        )
        .expect("package manifest");
        std::fs::write(
            legacy.path().join("src/index.ts"),
            "export const value = 1;\n",
        )
        .expect("legacy source entry");
        let session = AnalysisSession::load_with_config(legacy.path(), None, |_| {})
            .expect("legacy project loads");
        assert!(
            public_entry_paths(&session)
                .iter()
                .any(|path| path.ends_with("src/index.ts")),
            "the legacy dist/src convention should still resolve without a matching config"
        );
    }

    #[test]
    fn public_entry_points_classify_bin_scripts_and_wildcard_subpaths() {
        let directory = tempfile::tempdir().expect("temporary project directory");
        let root = directory.path();
        std::fs::create_dir_all(root.join("src")).expect("src directory");
        std::fs::create_dir_all(root.join("bin")).expect("bin directory");
        std::fs::write(
            root.join("package.json"),
            r#"{
                "name": "cli-and-lib",
                "exports": {
                    ".": "./src/index.ts",
                    "./shared": "./bin/shared.js",
                    "./*": "./src/*.ts"
                },
                "bin": {
                    "only-js": "./bin/cli.js",
                    "shared": "./bin/shared.js",
                    "typed": "./bin/typed.ts"
                }
            }"#,
        )
        .expect("package manifest");
        std::fs::write(root.join("src/index.ts"), "export const a = 1;\n").expect("index");
        std::fs::write(root.join("bin/cli.js"), "console.log(1);\n").expect("cli");
        std::fs::write(root.join("bin/shared.js"), "export const b = 2;\n").expect("shared");
        std::fs::write(root.join("bin/typed.ts"), "export const c = 3;\n").expect("typed");

        let session = AnalysisSession::load_with_config(root, None, |_| {}).expect("project loads");
        let artifacts = session
            .analyze_dead_code_with_artifacts(false, true)
            .expect("analysis succeeds");
        let graph = artifacts.graph.expect("retained graph");
        let entry_points =
            public_api_entry_points_for_graph(&graph, session.config(), session.workspaces());

        assert!(entry_points.bin_scripts.contains(&root.join("bin/cli.js")));
        assert!(
            !entry_points
                .bin_scripts
                .contains(&root.join("bin/shared.js")),
            "a file that exports also names is not bin-only"
        );
        assert!(
            !entry_points
                .bin_scripts
                .contains(&root.join("bin/typed.ts")),
            "a TypeScript bin file is not a JS-only bin script"
        );
        assert_eq!(
            entry_points.wildcard_targets,
            std::collections::BTreeMap::from([("src/*.ts".to_string(), vec![String::new()])])
        );
    }

    #[test]
    fn bin_source_index_without_exports_stays_bin_only() {
        let directory = tempfile::tempdir().expect("temporary project directory");
        let root = directory.path();
        std::fs::create_dir_all(root.join("src/cli")).expect("cli directory");
        std::fs::write(
            root.join("package.json"),
            r#"{"name": "cli-only", "bin": "./src/cli/index.js"}"#,
        )
        .expect("package manifest");
        std::fs::write(root.join("src/cli/index.js"), "console.log(1);\n").expect("cli");
        std::fs::write(root.join("src/index.js"), "export const x = 1;\n").expect("lib");

        let session = AnalysisSession::load_with_config(root, None, |_| {}).expect("project loads");
        let artifacts = session
            .analyze_dead_code_with_artifacts(false, true)
            .expect("analysis succeeds");
        let graph = artifacts.graph.expect("retained graph");
        let entry_points =
            public_api_entry_points_for_graph(&graph, session.config(), session.workspaces());

        assert!(
            entry_points
                .bin_scripts
                .contains(&root.join("src/cli/index.js")),
            "source-index fallback must not erase a bin-only origin"
        );
        assert!(
            !entry_points
                .bin_scripts
                .contains(&root.join("src/index.js")),
            "an unmentioned source index is not a bin script"
        );
    }

    #[test]
    fn wildcard_target_records_its_declaring_manifest_package() {
        let directory = tempfile::tempdir().expect("temporary project directory");
        let root = directory.path();
        std::fs::create_dir_all(root.join("src")).expect("src directory");
        std::fs::create_dir_all(root.join("packages/nested/features")).expect("nested dir");
        std::fs::write(
            root.join("package.json"),
            r#"{
                "name": "root-pkg",
                "workspaces": ["packages/*"],
                "exports": {
                    ".": "./src/index.ts",
                    "./features/*": "./packages/nested/features/*.js"
                }
            }"#,
        )
        .expect("root manifest");
        std::fs::write(
            root.join("packages/nested/package.json"),
            r#"{"name": "nested", "private": true}"#,
        )
        .expect("nested manifest");
        std::fs::write(root.join("src/index.ts"), "export const root = 1;\n").expect("root");
        std::fs::write(
            root.join("packages/nested/features/a.js"),
            "export const a = 1;\n",
        )
        .expect("feature");

        let session = AnalysisSession::load_with_config(root, None, |_| {}).expect("project loads");
        let artifacts = session
            .analyze_dead_code_with_artifacts(false, true)
            .expect("analysis succeeds");
        let graph = artifacts.graph.expect("retained graph");
        let entry_points =
            public_api_entry_points_for_graph(&graph, session.config(), session.workspaces());

        assert_eq!(
            entry_points.wildcard_targets,
            std::collections::BTreeMap::from([(
                "packages/nested/features/*.js".to_string(),
                vec![String::new()],
            )])
        );
    }
}
