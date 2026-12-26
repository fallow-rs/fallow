//! The module graph build of an analysis run, with the entry files that
//! `includeEntryExports` covers.

pub mod import_elision_configs;
mod visibility_scope;

use std::path::{Path, PathBuf};

use rustc_hash::{FxHashMap, FxHashSet};

use crate::discover::{CategorizedEntryPoints, DiscoveredFile, FileId};
use crate::graph::{DeclarationSeeding, ModuleGraph, ReachabilityRoots};
use crate::resolve::{ResolvedModule, ResolvedProject};
use fallow_config::{ResolvedConfig, WorkspaceInfo};
use fallow_types::extract::ImportedName;

/// The entry points whose exports need a consumer, because
/// `includeEntryExports` is on for their path.
///
/// The graph seeds every declaration file as an entry point, so a
/// declaration file is a member too when the option covers it.
///
/// The graph build runs before the dead-code pass binds
/// `workspaces.settings`, so this function binds the keys first. The bind is
/// idempotent.
pub fn consumer_checked_entries(
    config: &ResolvedConfig,
    entry_points: &CategorizedEntryPoints,
    files: &[DiscoveredFile],
    workspaces: &[WorkspaceInfo],
) -> FxHashSet<FileId> {
    if !config.include_entry_exports() && !config.workspace_settings.any_include_entry_exports() {
        return FxHashSet::default();
    }
    config.workspace_settings.bind(&config.root, workspaces);
    let path_to_id: FxHashMap<&Path, FileId> = files
        .iter()
        .map(|file| (file.path.as_path(), file.id))
        .collect();
    let entry_ids = entry_points.all.iter().filter_map(|entry| {
        let id = path_to_id.get(entry.path.as_path()).copied().or_else(|| {
            dunce::canonicalize(&entry.path)
                .ok()
                .and_then(|path| path_to_id.get(path.as_path()).copied())
        })?;
        config.include_entry_exports_for(&entry.path).then_some(id)
    });
    let declaration_ids = files
        .iter()
        .filter(|file| {
            crate::graph::is_declaration_file_path(&file.path)
                && config.include_entry_exports_for(&file.path)
        })
        .map(|file| file.id);
    entry_ids.chain(declaration_ids).collect()
}

/// The fixture-only and fixture-like entry files whose exports need a
/// consumer: a module outside the fixture directories that is not such an
/// entry file imports a name from the file, or a file that is already in the
/// set does.
///
/// A plugin fixture pattern makes each file below `fixtures/` an entry point,
/// so a test can load it by path. A file that no module imports is such input
/// data, and each export of it stays used. A file that a test imports by name
/// is a module of the project, so an export of it with no importer is unused.
/// A `tsc -p` project seeds its files in the same way (issue #5673): a type
/// test that only another type test imports keeps public exports.
///
/// Only a static ES import that names a binding and a re-export count. A
/// side-effect import names no export. A file that a dynamic import, an
/// import pattern or a `require()` loads is left out, together with the
/// files that only it imports, because the graph does not follow the member
/// reads of such a module object.
pub fn imported_fixture_entries(
    config: &ResolvedConfig,
    project: &ResolvedProject,
    entry_points: &CategorizedEntryPoints,
    files: &[DiscoveredFile],
) -> FxHashSet<FileId> {
    let fixture_paths = entry_points.fixture_only();
    let fixture_like_paths = entry_points.fixture_like_only();
    if fixture_paths.is_empty() && fixture_like_paths.is_empty() {
        return FxHashSet::default();
    }
    let path_to_id: FxHashMap<&Path, FileId> = files
        .iter()
        .map(|file| (file.path.as_path(), file.id))
        .collect();
    let untracked = crate::graph::untracked_load_targets(&project.modules);
    let fixtures: FxHashSet<FileId> = fixture_paths
        .iter()
        .chain(fixture_like_paths)
        .filter_map(|path| path_to_id.get(path.as_path()).copied())
        .filter(|id| !untracked.contains(id))
        .collect();
    if fixtures.is_empty() {
        return FxHashSet::default();
    }
    let modules: FxHashMap<FileId, &ResolvedModule> = project
        .modules
        .iter()
        .map(|module| (module.file_id, module))
        .collect();
    let mut checked = FxHashSet::default();
    let mut queue = Vec::new();
    let mut visit = |module: &ResolvedModule, queue: &mut Vec<FileId>| {
        for target in named_import_targets(module) {
            if fixtures.contains(&target) && checked.insert(target) {
                queue.push(target);
            }
        }
    };
    for module in &project.modules {
        if !fixtures.contains(&module.file_id)
            && !crate::discover::is_below_fixture_dir(&module.path, &config.root)
        {
            visit(module, &mut queue);
        }
    }
    while let Some(id) = queue.pop() {
        if let Some(module) = modules.get(&id) {
            visit(module, &mut queue);
        }
    }
    checked
}

/// The members of `checked` that only a plugin fixture pattern seeds. A tool
/// can load such a file by path, so its default export counts as used. A
/// fixture-like file has no such loader.
fn fixture_only_ids(
    checked: &FxHashSet<FileId>,
    entry_points: &CategorizedEntryPoints,
    files: &[DiscoveredFile],
) -> FxHashSet<FileId> {
    if entry_points.fixture_like_only().is_empty() {
        return checked.clone();
    }
    let fixture_only: FxHashSet<&Path> = entry_points
        .fixture_only()
        .iter()
        .map(PathBuf::as_path)
        .collect();
    files
        .iter()
        .filter(|file| checked.contains(&file.id) && fixture_only.contains(file.path.as_path()))
        .map(|file| file.id)
        .collect()
}

/// The project files that `module` imports a binding from with a static ES
/// import, or re-exports names from.
fn named_import_targets(module: &ResolvedModule) -> impl Iterator<Item = FileId> + '_ {
    let imports = module
        .resolved_imports
        .iter()
        .filter(|import| {
            !import.target.is_commonjs_require()
                && !matches!(import.info.imported_name(), ImportedName::SideEffect)
        })
        .filter_map(|import| import.target.internal_file_id());
    let re_exports = module
        .re_exports
        .iter()
        .filter_map(|re_export| re_export.target.internal_file_id());
    imports.chain(re_exports)
}

/// Inputs for building the module graph of an analysis run.
pub struct ModuleGraphBuildInput<'a> {
    pub config: &'a ResolvedConfig,
    pub entry_points: &'a CategorizedEntryPoints,
    pub files: &'a [DiscoveredFile],
    pub workspaces: &'a [WorkspaceInfo],
    pub declaration_seeding: &'a DeclarationSeeding,
    pub extra_consumer_checked: &'a FxHashSet<FileId>,
}

/// Build the module graph from the resolved modules of `project`.
///
/// The build first clears each JSDoc visibility tag that `keepExportTags`
/// does not keep (see [`visibility_scope`]).
pub fn build_module_graph(
    project: &mut ResolvedProject,
    input: &ModuleGraphBuildInput<'_>,
) -> ModuleGraph {
    let ModuleGraphBuildInput {
        config,
        entry_points,
        files,
        workspaces,
        declaration_seeding,
        extra_consumer_checked,
    } = *input;
    visibility_scope::apply(&mut project.modules, &config.keep_export_tags);
    let mut consumer_checked = consumer_checked_entries(config, entry_points, files, workspaces);
    consumer_checked.extend(extra_consumer_checked.iter().copied());
    let fixtures = imported_fixture_entries(config, project, entry_points, files);
    consumer_checked.extend(fixtures.iter().copied());
    let mut graph = ModuleGraph::build_with_declaration_seeding(
        &project.modules,
        &project.replaced_module_targets,
        &ReachabilityRoots {
            all: &entry_points.all,
            runtime: &entry_points.runtime,
            test: &entry_points.test,
            consumer_checked: &consumer_checked,
        },
        files,
        declaration_seeding,
    );
    graph.set_fixture_entries(&fixture_only_ids(&fixtures, entry_points, files));
    import_elision_configs::read_decorator_metadata_options(&mut graph, &config.root);
    graph.log_re_export_cycles();
    graph
}
