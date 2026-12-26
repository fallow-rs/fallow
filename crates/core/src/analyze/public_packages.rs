//! The `publicPackages` filter: drop the dead-code findings on the public
//! surface of the selected workspace packages. Also the
//! `public-package-candidate` hint for a package that looks published but
//! that `publicPackages` does not list.

use std::path::Path;

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use fallow_config::{
    PackageJson, ResolvedConfig, RulesConfig, Severity, WorkspaceDiagnostic,
    WorkspaceDiagnosticKind, WorkspaceInfo,
};

use super::{
    PostDetectionInput, add_exportless_package_source_indexes, add_package_public_api_entry_points,
    graph_file_ids_by_path,
};
use crate::discover::FileId;
use crate::graph::{EffectiveExportResolution, ExportNamespace, ModuleGraph, ModuleNode};
use crate::results::{AnalysisResults, UnusedExport, UnusedMember};

/// Direct declarations and intermediate re-export slots exposed through entry
/// points or public re-exports, split by value and type namespace.
pub(super) struct SurfaceDeclarations {
    value: FxHashMap<FileId, FxHashSet<String>>,
    types: FxHashMap<FileId, FxHashSet<String>>,
}

impl SurfaceDeclarations {
    /// Resolve all declarations and intermediate barrel re-exports exposed
    /// through `entry_points` in the value and type namespaces.
    pub(super) fn from_entries(graph: &ModuleGraph, entry_points: &FxHashSet<FileId>) -> Self {
        let mut surface = Self {
            value: FxHashMap::default(),
            types: FxHashMap::default(),
        };
        if entry_points.is_empty() {
            return surface;
        }
        for namespace in [ExportNamespace::Value, ExportNamespace::Type] {
            for origin in graph.public_export_origins_in_namespace(entry_points, namespace) {
                surface.insert(namespace, origin.file_id(), origin.export_name().to_owned());
            }
            surface.add_entry_re_export_chains(graph, entry_points, namespace);
        }
        surface
    }

    /// Record one declaration or re-export slot on the surface in `namespace`.
    pub(super) fn insert(
        &mut self,
        namespace: ExportNamespace,
        file_id: FileId,
        export_name: String,
    ) {
        let map = match namespace {
            ExportNamespace::Value => &mut self.value,
            ExportNamespace::Type => &mut self.types,
        };
        map.entry(file_id).or_default().insert(export_name);
    }

    /// Follow the re-export chain starting from `(barrel_id, exported_name)`
    /// and record each intermediate barrel slot and origin on the surface.
    pub(super) fn add_re_export_chain(
        &mut self,
        graph: &ModuleGraph,
        barrel_id: FileId,
        exported_name: &str,
        namespace: ExportNamespace,
    ) {
        let mut visited = FxHashSet::default();
        self.follow_re_export_edges(graph, barrel_id, exported_name, namespace, &mut visited);
    }

    fn add_entry_re_export_chains(
        &mut self,
        graph: &ModuleGraph,
        entry_points: &FxHashSet<FileId>,
        namespace: ExportNamespace,
    ) {
        let mut visited_roots = FxHashSet::default();
        let mut visited_links = FxHashSet::default();
        let mut root_stack: Vec<FileId> = entry_points.iter().copied().collect();
        while let Some(current_root) = root_stack.pop() {
            if !visited_roots.insert(current_root) {
                continue;
            }
            for barrel_id in plain_star_modules(graph, current_root) {
                self.add_barrel_re_export_chains(
                    graph,
                    (current_root, barrel_id),
                    namespace,
                    &mut visited_links,
                    &mut root_stack,
                );
            }
        }
    }

    fn add_barrel_re_export_chains(
        &mut self,
        graph: &ModuleGraph,
        (current_root, barrel_id): (FileId, FileId),
        namespace: ExportNamespace,
        visited_links: &mut FxHashSet<(FileId, String)>,
        root_stack: &mut Vec<FileId>,
    ) {
        let Some(barrel) = graph.module(barrel_id) else {
            return;
        };
        for re in &barrel.re_exports {
            if namespace == ExportNamespace::Value && re.is_type_only {
                continue;
            }
            let exported = re.exported_name(graph);
            if !re.imports_star() {
                if !same_export_origin(
                    graph,
                    (current_root, exported),
                    (barrel_id, exported),
                    namespace,
                ) {
                    continue;
                }
                if barrel_id != current_root {
                    self.insert(namespace, barrel_id, exported.to_owned());
                }
                self.follow_re_export_chain(
                    graph,
                    re.source_file,
                    re.imported_name(graph),
                    namespace,
                    visited_links,
                );
            } else if !re.exports_star() {
                let exposed = barrel_id == current_root
                    || matches!(
                        graph.resolve_export(current_root, exported, namespace),
                        EffectiveExportResolution::Unique(_)
                    );
                if !exposed {
                    continue;
                }
                if barrel_id != current_root {
                    self.insert(namespace, barrel_id, exported.to_owned());
                }
                root_stack.push(re.source_file);
            }
        }
    }

    fn follow_re_export_chain(
        &mut self,
        graph: &ModuleGraph,
        start_file: FileId,
        start_name: &str,
        namespace: ExportNamespace,
        visited: &mut FxHashSet<(FileId, String)>,
    ) {
        let mut stack = vec![(start_file, start_name.to_owned())];
        while let Some((file_id, name)) = stack.pop() {
            if !visited.insert((file_id, name.clone())) {
                continue;
            }
            self.insert(namespace, file_id, name.clone());
            push_next_re_export_edges(graph, file_id, &name, namespace, &mut stack);
        }
    }

    fn follow_re_export_edges(
        &mut self,
        graph: &ModuleGraph,
        barrel_id: FileId,
        exported_name: &str,
        namespace: ExportNamespace,
        visited: &mut FxHashSet<(FileId, String)>,
    ) {
        let mut stack = Vec::new();
        push_next_re_export_edges(graph, barrel_id, exported_name, namespace, &mut stack);
        while let Some((file_id, name)) = stack.pop() {
            if !visited.insert((file_id, name.clone())) {
                continue;
            }
            self.insert(namespace, file_id, name.clone());
            push_next_re_export_edges(graph, file_id, &name, namespace, &mut stack);
        }
    }

    fn contains_any(&self, file_id: FileId, name: &str) -> bool {
        self.value
            .get(&file_id)
            .is_some_and(|names| names.contains(name))
            || self
                .types
                .get(&file_id)
                .is_some_and(|names| names.contains(name))
    }

    /// Whether the export `(name, is_type_only)` of `module` is on the surface.
    ///
    /// A type-only export matches only the type namespace. A value export
    /// matches the value namespace, or the type namespace when `module` has no
    /// separate type-only export with the same name (such as a class or enum
    /// re-exported with `export type`).
    pub(super) fn contains_export(
        &self,
        module: &ModuleNode,
        name: &str,
        is_type_only: bool,
    ) -> bool {
        let in_types = self
            .types
            .get(&module.file_id)
            .is_some_and(|names| names.contains(name));
        if is_type_only {
            return in_types;
        }
        let in_values = self
            .value
            .get(&module.file_id)
            .is_some_and(|names| names.contains(name));
        if in_values {
            return true;
        }
        in_types
            && !module
                .exports
                .iter()
                .any(|export| export.is_type_only && export.name.matches_str(name))
    }
}

/// Push the next re-export targets of `(file_id, name)` in `namespace`.
fn push_next_re_export_edges(
    graph: &ModuleGraph,
    file_id: FileId,
    name: &str,
    namespace: ExportNamespace,
    stack: &mut Vec<(FileId, String)>,
) {
    let Some(module) = graph.module(file_id) else {
        return;
    };
    for re in &module.re_exports {
        if namespace == ExportNamespace::Value && re.is_type_only {
            continue;
        }
        if !re.imports_star() && re.exported_name(graph) == name {
            stack.push((re.source_file, re.imported_name(graph).to_owned()));
        } else if re.imports_star()
            && re.exports_star()
            && same_export_origin(graph, (file_id, name), (re.source_file, name), namespace)
        {
            stack.push((re.source_file, name.to_owned()));
        }
    }
}

/// Whether `(left_file, left_name)` and `(right_file, right_name)` resolve to
/// the same unique declaration in `namespace`.
fn same_export_origin(
    graph: &ModuleGraph,
    (left_file, left_name): (FileId, &str),
    (right_file, right_name): (FileId, &str),
    namespace: ExportNamespace,
) -> bool {
    let Some(left) = graph.resolve_export_origin(left_file, left_name, namespace) else {
        return false;
    };
    let Some(right) = graph.resolve_export_origin(right_file, right_name, namespace) else {
        return false;
    };
    left.file_id() == right.file_id() && left.export().name == right.export().name
}

/// `root` and every module reachable from `root` through plain `export *` edges.
fn plain_star_modules(graph: &ModuleGraph, root: FileId) -> Vec<FileId> {
    let mut visited = FxHashSet::default();
    let mut ordered = Vec::new();
    let mut stack = vec![root];
    while let Some(file_id) = stack.pop() {
        if !visited.insert(file_id) {
            continue;
        }
        ordered.push(file_id);
        let Some(module) = graph.module(file_id) else {
            continue;
        };
        for re in &module.re_exports {
            if re.imports_star() && re.exports_star() {
                stack.push(re.source_file);
            }
        }
    }
    ordered
}

/// The entry points of one or more packages, and every declaration that an
/// entry point exports or re-exports in the value or the type namespace.
struct PublicSurface<'a> {
    graph: &'a ModuleGraph,
    path_to_file_id: &'a FxHashMap<&'a Path, FileId>,
    entry_points: FxHashSet<FileId>,
    declarations: SurfaceDeclarations,
}

impl PublicSurface<'_> {
    /// Whether the export `name` of the file at `path` is on the surface. A
    /// member is on the surface when its parent is.
    fn contains(&self, path: &Path, name: &str) -> bool {
        self.path_to_file_id
            .get(path)
            .is_some_and(|&file_id| self.contains_file(file_id, name))
    }

    /// Whether the export `(name, is_type_only)` of the file at `path` is on
    /// the surface in its namespace.
    fn contains_export(&self, path: &Path, name: &str, is_type_only: bool) -> bool {
        let Some(&file_id) = self.path_to_file_id.get(path) else {
            return false;
        };
        if self.entry_points.contains(&file_id) {
            return true;
        }
        self.graph.module(file_id).is_some_and(|module| {
            self.declarations
                .contains_export(module, name, is_type_only)
        })
    }

    /// Whether the export `name` of the file `file_id` is on the surface.
    fn contains_file(&self, file_id: FileId, name: &str) -> bool {
        self.entry_points.contains(&file_id) || self.declarations.contains_any(file_id, name)
    }

    /// Drop each finding on the surface.
    fn retain_off_surface(&self, results: &mut AnalysisResults) {
        results
            .unused_exports
            .retain(|e| !self.contains(&e.export.path, &e.export.export_name));
        results
            .unused_types
            .retain(|e| !self.contains(&e.export.path, &e.export.export_name));
        results.test_only_exports.retain(|e| {
            !self.contains_export(&e.export.path, &e.export.export_name, e.export.is_type_only)
        });
        results
            .unused_enum_members
            .retain(|e| !self.contains(&e.member.path, &e.member.parent_name));
        results
            .unused_class_members
            .retain(|e| !self.contains(&e.member.path, &e.member.parent_name));
        results
            .unused_protected_class_members
            .retain(|e| !self.contains(&e.member.path, &e.member.parent_name));
        results
            .unused_namespace_members
            .retain(|e| !self.contains(&e.member.path, &e.member.parent_name));
    }

    /// The number of `findings` on the surface.
    fn count_on_surface(&self, findings: &[(FileId, &str)]) -> usize {
        findings
            .iter()
            .filter(|&&(file_id, name)| self.contains_file(file_id, name))
            .count()
    }
}

/// Finds the entry points of packages, and builds their [`PublicSurface`].
pub(super) struct SurfaceBuilder<'a> {
    graph: &'a ModuleGraph,
    path_to_file_id: FxHashMap<&'a Path, FileId>,
    index_modules: Vec<&'a crate::graph::ModuleNode>,
    canonical_project_root: std::path::PathBuf,
}

impl<'a> SurfaceBuilder<'a> {
    pub(super) fn new(graph: &'a ModuleGraph, config: &ResolvedConfig) -> Self {
        Self {
            graph,
            path_to_file_id: graph_file_ids_by_path(graph),
            index_modules: super::index_modules(graph),
            canonical_project_root: dunce::canonicalize(&config.root)
                .unwrap_or_else(|_| config.root.clone()),
        }
    }

    /// Add the entry points of the package at `root` to `entry_points`.
    /// A package with `private: true` has no entry points. A caller that wants
    /// the surface of a private package passes a manifest without the flag.
    pub(super) fn add_entry_points(
        &self,
        entry_points: &mut FxHashSet<FileId>,
        root: &Path,
        pkg: &PackageJson,
    ) {
        add_package_public_api_entry_points(
            entry_points,
            self.graph,
            &self.path_to_file_id,
            root,
            pkg,
            &self.canonical_project_root,
        );
        add_exportless_package_source_indexes(entry_points, &self.index_modules, root, pkg);
    }

    fn surface(&self, entry_points: FxHashSet<FileId>) -> PublicSurface<'_> {
        let declarations = SurfaceDeclarations::from_entries(self.graph, &entry_points);
        PublicSurface {
            graph: self.graph,
            path_to_file_id: &self.path_to_file_id,
            entry_points,
            declarations,
        }
    }
}

/// Drop the findings on the public surface of the `publicPackages` workspaces.
///
/// The surface is each entry point of a public package plus every declaration
/// that an entry point exports or re-exports, also for a `private: true`
/// manifest. An export on the surface is
/// used, and a class or enum on the surface keeps all of its members. Code in
/// a public package that the surface cannot reach stays reported.
pub(super) fn filter_public_workspace_results(input: &mut PostDetectionInput<'_, '_>) {
    let (graph, config, workspaces) = (input.graph, input.config, input.workspaces);
    if config.public_packages.is_empty() || workspaces.is_empty() {
        return;
    }
    let builder = SurfaceBuilder::new(graph, config);
    let mut entry_points = FxHashSet::default();
    for workspace in workspaces.iter().filter(|workspace| {
        fallow_config::workspace_is_public(&workspace.name, &config.public_packages)
    }) {
        let Some(mut pkg) = fallow_config::load_dir_package_json(&workspace.root) else {
            continue;
        };
        // `publicPackages` names the package explicitly, so a `private: true`
        // manifest does not remove its surface.
        pkg.private = None;
        builder.add_entry_points(&mut entry_points, &workspace.root, &pkg);
    }
    if entry_points.is_empty() {
        return;
    }
    builder
        .surface(entry_points)
        .retain_off_surface(input.results);
}

/// A finding that a public surface can cover: the file and the export name,
/// or the parent name of a member.
struct SurfaceFinding<'a> {
    path: &'a Path,
    name: &'a str,
}

/// Collect one `public-package-candidate` hint for each workspace package that
/// looks published and that `publicPackages` does not list (issue #5335),
/// without recording them into the workspace diagnostic registry.
///
/// A package looks published when its manifest is not `"private": true` and
/// has an `exports`, `main` or `module` field. It gets the hint only when at
/// least one reported finding is on its public surface. A finding counts when
/// its rule is not `off` for its file and `ignoreFindings` does not cover it.
/// A baseline applies later, so it does not change the count. The engine
/// narrows the hints to the run scope. The hint changes no finding.
///
/// The caller computes these diagnostics on a worker thread and records them
/// in deterministic order on the main thread.
pub(super) fn collect_candidate_diagnostics(
    graph: &ModuleGraph,
    config: &ResolvedConfig,
    workspaces: &[WorkspaceInfo],
    results: &AnalysisResults,
) -> Vec<WorkspaceDiagnostic> {
    // Base audit snapshots read finding keys only, not workspace diagnostics.
    if config.analysis_snapshot == fallow_config::AnalysisSnapshot::Base {
        return Vec::new();
    }
    candidate_diagnostics(graph, config, workspaces, results)
}

/// Record precomputed `public-package-candidate` hints on the calling thread.
pub(super) fn record_candidate_diagnostics(
    config: &ResolvedConfig,
    diagnostics: Vec<WorkspaceDiagnostic>,
) {
    if !diagnostics.is_empty() {
        fallow_config::record_workspace_diagnostics(config, diagnostics);
    }
}

/// The hints that [`collect_candidate_diagnostics`] collects, sorted by path.
fn candidate_diagnostics(
    graph: &ModuleGraph,
    config: &ResolvedConfig,
    workspaces: &[WorkspaceInfo],
    results: &AnalysisResults,
) -> Vec<WorkspaceDiagnostic> {
    if workspaces.is_empty() {
        return Vec::new();
    }
    let findings = reported_surface_findings(config, results);
    if findings.is_empty() {
        return Vec::new();
    }
    let builder = SurfaceBuilder::new(graph, config);
    let candidates = CandidateFindings::new(&builder, &findings);
    // Each package reads its manifest and walks its own surface, so the
    // packages run in parallel. The sort below fixes the order. A worker
    // keeps the tracing dispatcher of the caller, which can silence warnings.
    let dispatch = tracing::dispatcher::get_default(Clone::clone);
    let mut diagnostics: Vec<WorkspaceDiagnostic> = workspaces
        .par_iter()
        .filter(|workspace| {
            !fallow_config::workspace_is_public(&workspace.name, &config.public_packages)
                && candidates.has_finding_under(&workspace.root)
        })
        .filter_map(|workspace| {
            tracing::dispatcher::with_default(&dispatch, || {
                candidate_diagnostic(&builder, config, workspace, &candidates.by_file)
            })
        })
        .collect();
    diagnostics.sort_by(|a, b| a.path.cmp(&b.path));
    diagnostics
}

/// The `public-package-candidate` hint of one workspace package, or `None`
/// when the package does not look published or has no finding on its surface.
fn candidate_diagnostic(
    builder: &SurfaceBuilder<'_>,
    config: &ResolvedConfig,
    workspace: &WorkspaceInfo,
    findings: &[(FileId, &str)],
) -> Option<WorkspaceDiagnostic> {
    let pkg = fallow_config::load_dir_package_json(&workspace.root)?;
    if !looks_published(&pkg) {
        return None;
    }
    let mut entry_points = FxHashSet::default();
    builder.add_entry_points(&mut entry_points, &workspace.root, &pkg);
    if entry_points.is_empty() {
        return None;
    }
    let count = builder.surface(entry_points).count_on_surface(findings);
    (count > 0).then(|| {
        WorkspaceDiagnostic::new(
            &config.root,
            workspace.root.clone(),
            WorkspaceDiagnosticKind::PublicPackageCandidate {
                package: workspace.name.clone(),
                findings: u32::try_from(count).unwrap_or(u32::MAX),
            },
        )
    })
}

/// Default Node entry files that make a package importable without a `main`
/// or `exports` field in `package.json`.
const DEFAULT_ENTRY_FILES: &[&str] = &["index.js", "index.json", "index.node"];

fn has_import_entry(pkg: &PackageJson) -> bool {
    pkg.exports.is_some() || pkg.main.is_some() || pkg.module.is_some()
}

/// Whether the manifest is not `"private": true` and names an entry in
/// `exports`, `main` or `module`.
fn looks_published(pkg: &PackageJson) -> bool {
    !pkg.private.unwrap_or(false) && has_import_entry(pkg)
}

/// Whether a workspace package stays in the repository and may use
/// dependencies declared in ancestor manifests.
///
/// A package with `"private": true` is never published. A package without
/// `"private": true` also stays in the repository when its manifest offers no
/// entry point, publish allowlist, or `publishConfig`, and its directory has
/// no default Node entry file.
pub(super) fn stays_in_repository(pkg: &PackageJson, dir: &Path) -> bool {
    if pkg.private == Some(true) {
        return true;
    }
    let offers_something = has_import_entry(pkg)
        || pkg.types.is_some()
        || pkg.typings.is_some()
        || pkg.source.is_some()
        || pkg.svelte.is_some()
        || pkg.style.is_some()
        || pkg.sass.is_some()
        || pkg.browser.is_some()
        || pkg.bin.is_some()
        || pkg.publish_config.is_some()
        || !pkg.files.is_empty()
        || DEFAULT_ENTRY_FILES
            .iter()
            .any(|name| dir.join(name).is_file());
    !offers_something
}

/// The reported surface findings, indexed once for the check of each
/// workspace package.
struct CandidateFindings<'a> {
    /// The paths of the findings, sorted by component and without duplicates.
    sorted_paths: Vec<&'a Path>,
    /// The file and the name of each finding in a graph module.
    by_file: Vec<(FileId, &'a str)>,
}

impl<'a> CandidateFindings<'a> {
    fn new(builder: &SurfaceBuilder<'_>, findings: &[SurfaceFinding<'a>]) -> Self {
        let mut sorted_paths: Vec<&Path> = findings.iter().map(|finding| finding.path).collect();
        sorted_paths.sort_unstable();
        sorted_paths.dedup();
        let by_file = findings
            .iter()
            .filter_map(|finding| {
                let file_id = *builder.path_to_file_id.get(finding.path)?;
                Some((file_id, finding.name))
            })
            .collect();
        Self {
            sorted_paths,
            by_file,
        }
    }

    /// Whether a finding is in a file under the package directory `root`. A
    /// package whose entry re-exports a file outside its own directory is
    /// rare, so this check lets the hint skip the surface walk of each package
    /// with no finding.
    fn has_finding_under(&self, root: &Path) -> bool {
        self.has_path_under(root)
            || dunce::canonicalize(root).is_ok_and(|canonical| self.has_path_under(&canonical))
    }

    /// The paths under `root` are one contiguous run in component order, and
    /// `root` sorts before each of them.
    fn has_path_under(&self, root: &Path) -> bool {
        let start = self.sorted_paths.partition_point(|path| *path < root);
        self.sorted_paths
            .get(start)
            .is_some_and(|path| path.starts_with(root))
    }
}

/// The findings of the kinds that a public surface covers, without each
/// finding whose rule is `off` for its file or that `ignoreFindings` covers.
/// The engine removes those findings after this pass.
fn reported_surface_findings<'a>(
    config: &ResolvedConfig,
    results: &'a AnalysisResults,
) -> Vec<SurfaceFinding<'a>> {
    let reported = |path: &Path, rule: fn(&RulesConfig) -> Severity| {
        rule(&config.resolve_rules_for_path(path)) != Severity::Off
            && !config.ignore_findings.is_ignored_path(&config.root, path)
    };
    let export = |export: &'a UnusedExport, rule: fn(&RulesConfig) -> Severity| {
        reported(&export.path, rule).then_some(SurfaceFinding {
            path: &export.path,
            name: &export.export_name,
        })
    };
    let member = |member: &'a UnusedMember, rule: fn(&RulesConfig) -> Severity| {
        reported(&member.path, rule).then_some(SurfaceFinding {
            path: &member.path,
            name: &member.parent_name,
        })
    };
    let exports = (results.unused_exports.iter())
        .filter_map(|e| export(&e.export, |rules| rules.unused_exports))
        .chain(
            (results.unused_types.iter())
                .filter_map(|e| export(&e.export, |rules| rules.unused_types)),
        );
    let members = (results.unused_enum_members.iter())
        .filter_map(|e| member(&e.member, |rules| rules.unused_enum_members))
        .chain(
            (results.unused_class_members.iter())
                .filter_map(|e| member(&e.member, |rules| rules.unused_class_members)),
        )
        .chain(
            (results.unused_protected_class_members.iter())
                .filter_map(|e| member(&e.member, |rules| rules.unused_protected_class_members)),
        )
        .chain(
            (results.unused_namespace_members.iter())
                .filter_map(|e| member(&e.member, |rules| rules.unused_namespace_members)),
        );
    exports.chain(members).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn findings_at(paths: &[&'static str]) -> CandidateFindings<'static> {
        let mut sorted_paths: Vec<&Path> = paths.iter().map(|path| Path::new(*path)).collect();
        sorted_paths.sort_unstable();
        CandidateFindings {
            sorted_paths,
            by_file: Vec::new(),
        }
    }

    #[test]
    fn has_path_under_matches_components_not_bytes() {
        // In byte order `a-b/` sorts between `a` and `a/`, in component order
        // it sorts after every path under `a/`.
        let findings = findings_at(&["/p/packages/a-b/src/x.ts", "/p/packages/c/src/y.ts"]);
        assert!(!findings.has_path_under(Path::new("/p/packages/a")));
        assert!(findings.has_path_under(Path::new("/p/packages/a-b")));
        assert!(findings.has_path_under(Path::new("/p/packages/c")));
        assert!(!findings.has_path_under(Path::new("/p/packages/b")));
        assert!(!findings.has_path_under(Path::new("/p/packages/d")));

        let findings = findings_at(&["/p/packages/a-b/src/x.ts", "/p/packages/a/src/z.ts"]);
        assert!(findings.has_path_under(Path::new("/p/packages/a")));
        assert!(findings.has_path_under(Path::new("/p/packages/a/src")));
        assert!(!findings.has_path_under(Path::new("/p/packages/a/lib")));
    }
}
