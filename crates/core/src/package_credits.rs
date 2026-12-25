//! Package usage credits that the graph build does not record from import
//! edges: workspace package imports, package path references, and
//! `node_modules/.bin` paths in source.

use rustc_hash::FxHashSet;

use crate::discover::FileId;
use crate::{extract, graph, resolve, scripts};

fn record_graph_package_usage(
    graph: &mut graph::ModuleGraph,
    package_name: &str,
    file_id: FileId,
    is_type_only: bool,
) {
    graph
        .package_usage
        .entry(package_name.to_owned())
        .or_default()
        .push(file_id);
    if is_type_only {
        graph
            .type_only_package_usage
            .entry(package_name.to_owned())
            .or_default()
            .push(file_id);
    }
}

/// Package targets already carry their own usage credit. Plain internal
/// edges and imports of missing build outputs need workspace lookup.
const fn credits_workspace_package(target: &resolve::ResolveResult) -> bool {
    matches!(
        target,
        resolve::ResolveResult::InternalModule(_)
            | resolve::ResolveResult::CommonJsInternalModule(_)
            | resolve::ResolveResult::Unresolvable(_)
    )
}

pub fn credit_workspace_package_usage(
    graph: &mut graph::ModuleGraph,
    resolved: &[resolve::ResolvedModule],
    workspaces: &[fallow_config::WorkspaceInfo],
) {
    if workspaces.is_empty() {
        return;
    }

    let workspace_names: FxHashSet<&str> = workspaces.iter().map(|ws| ws.name.as_str()).collect();
    let by_root: fallow_types::AncestorIndex<&str> = workspaces
        .iter()
        .map(|ws| (ws.root.as_path(), ws.name.as_str()))
        .collect();
    let owner_of_path = |path: &std::path::Path| by_root.nearest(path).copied();
    let owners: Vec<_> = graph
        .modules()
        .iter()
        .map(|module| owner_of_path(&module.path))
        .collect();
    let owner = |id: FileId| owners.get(id.0 as usize).copied().flatten();

    for module in resolved {
        let importer = owner(module.file_id);
        for edge in module.all_resolved_source_edges() {
            let source = edge.source_specifier();
            if !credits_workspace_package(edge.target()) || !resolve::is_bare_specifier(source) {
                continue;
            }

            // A path alias can use a different scope and directory name from
            // the package it reaches, so the workspace that owns the target
            // file names the package. An edge inside one workspace uses no
            // package.
            let target = edge.target().internal_file_id().and_then(owner);
            let name = match (importer, target) {
                (Some(from), Some(to)) if from == to => continue,
                (_, Some(to)) => to,
                (_, None) => {
                    let package = resolve::extract_package_name(source);
                    let Some(&name) = workspace_names.get(package.as_str()) else {
                        continue;
                    };
                    // A missing build output still uses its package. A failed
                    // alias that points into another workspace does not.
                    if module.missing_export_targets.iter().any(|missing| {
                        missing.specifier == source
                            && points_into_other_workspace(&missing.paths, name, owner_of_path)
                    }) {
                        continue;
                    }
                    name
                }
            };
            record_graph_package_usage(graph, name, module.file_id, edge.is_type_only());
        }
    }
}

/// Whether one of `paths` belongs to a workspace other than `name` and none
/// belongs to `name`. A path outside every workspace decides nothing.
fn points_into_other_workspace<'a>(
    paths: &[std::path::PathBuf],
    name: &str,
    owner_of_path: impl Fn(&std::path::Path) -> Option<&'a str>,
) -> bool {
    let mut elsewhere = false;
    for path in paths {
        match owner_of_path(path) {
            Some(owner) if owner == name => return false,
            Some(_) => elsewhere = true,
            None => {}
        }
    }
    elsewhere
}

/// Credit the package behind each package path and module augmentation in
/// source. A module in `excluded` gives no credit. See [`crate::production_scope`].
pub fn credit_package_path_references(
    graph: &mut graph::ModuleGraph,
    modules: &[extract::ModuleInfo],
    excluded: &FxHashSet<FileId>,
) {
    for module in modules.iter().filter(|m| !excluded.contains(&m.file_id)) {
        for package_name in module.package_path_references() {
            record_graph_package_usage(graph, package_name, module.file_id, false);
        }
        // A module augmentation credits the package as a type-only use. The
        // unlisted-dependency check reports a package only at a resolved
        // import site, so an undeclared augmented package stays unreported.
        for package_name in module.type_package_references() {
            record_graph_package_usage(graph, package_name, module.file_id, true);
        }
    }
}

/// Credit the package behind each `node_modules/.bin/<name>` path, each static
/// process-spawning call and each stylesheet with a preprocessor.
///
/// The persisted graph cache does not hold these credits: the bin map comes
/// from `node_modules`, which the cache manifest does not track, and the other
/// credits need the reachability of the finished graph. Each run applies them
/// to a built or a loaded graph.
pub fn credit_tool_packages(
    graph: &mut graph::ModuleGraph,
    modules: &[extract::ModuleInfo],
    binaries: &scripts::DependencyBinaries,
    workspaces: &[fallow_config::WorkspaceInfo],
    excluded: &FxHashSet<FileId>,
) {
    credit_bin_path_references(graph, modules, binaries, excluded);
    crate::command_credits::credit_command_invocation_packages(
        graph, modules, binaries, workspaces, excluded,
    );
    credit_style_preprocessors(graph, modules, excluded);
}

/// Credit `less` and `stylus` for each reachable stylesheet that they compile.
///
/// The stylesheet is a module, a `<style lang>` block of a component, or an
/// imported file without a graph node: Fallow does not index `.styl` files. The
/// bundler loads the package at build time, so the credit also goes to
/// `asset_package_usage`. A production file then does not need the package in
/// `dependencies`.
fn credit_style_preprocessors(
    graph: &mut graph::ModuleGraph,
    modules: &[extract::ModuleInfo],
    excluded: &FxHashSet<FileId>,
) {
    let package_of_path = |path: &std::path::Path| {
        fallow_extract::style_preprocessor::package_of_syntax(path.extension()?.to_str()?)
    };
    let mut uses: Vec<(&'static str, FileId)> = Vec::new();
    for module in modules {
        let id = module.file_id;
        let Some(node) = graph.module(id).filter(|node| node.is_reachable()) else {
            continue;
        };
        if excluded.contains(&id) {
            continue;
        }
        let blocks = module
            .style_preprocessor_packages()
            .iter()
            .filter_map(|name| fallow_extract::style_preprocessor::package_of_syntax(name));
        let imported = graph
            .external_files_of(id)
            .iter()
            .filter_map(|path| package_of_path(path));
        uses.extend(
            package_of_path(&node.path)
                .into_iter()
                .chain(blocks)
                .chain(imported)
                .map(|package| (package, id)),
        );
    }
    for (package, id) in uses {
        record_graph_package_usage(graph, package, id, false);
        graph
            .asset_package_usage
            .entry(package.to_owned())
            .or_default()
            .push(id);
    }
}

/// Credit the package behind each `node_modules/.bin/<name>` path in source.
pub fn credit_bin_path_references(
    graph: &mut graph::ModuleGraph,
    modules: &[extract::ModuleInfo],
    binaries: &scripts::DependencyBinaries,
    excluded: &FxHashSet<FileId>,
) {
    for module in modules.iter().filter(|m| !excluded.contains(&m.file_id)) {
        for binary in module.bin_path_references() {
            if let Some(package_name) = binaries.package_for(binary) {
                record_graph_package_usage(graph, &package_name, module.file_id, false);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use fallow_types::extract::{ImportInfo, ImportedName};

    use super::*;

    #[test]
    fn commonjs_internal_import_credits_workspace_package_usage() {
        let workspace = fallow_config::WorkspaceInfo {
            root: PathBuf::from("/repo/packages/shared"),
            name: "@repo/shared".to_string(),
            is_internal_dependency: true,
        };
        let resolved = vec![crate::resolve::ResolvedModule {
            file_id: FileId(0),
            resolved_imports: vec![crate::resolve::ResolvedImport {
                info: ImportInfo::new(
                    "@repo/shared".to_string(),
                    ImportedName::Namespace,
                    "shared".to_string(),
                )
                .with_spans(
                    oxc_span::Span::new(0, 20),
                    oxc_span::Span::new(8, 20),
                    oxc_span::Span::default(),
                ),
                target: crate::resolve::ResolveResult::CommonJsInternalModule(FileId(1)),
            }],
            ..crate::resolve::ResolvedModule::default()
        }];
        let mut graph = crate::graph::ModuleGraph::build(&[], &[], &[]);
        credit_workspace_package_usage(&mut graph, &resolved, &[workspace]);

        assert_eq!(
            graph.package_usage.get("@repo/shared"),
            Some(&vec![FileId(0)])
        );
    }
}
