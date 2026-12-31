//! Exports that only test-side files use (issue #5252).
//!
//! The pass runs the unused-export rules a second time, with the references
//! from test-side files left out. An export that this run reports, and that
//! a test-side file references in its namespace, is test-only. The pass uses
//! `ignoreExportsUsedInFile.testOnlyExports` for same-file references.
//! Entry exports, declarations re-exported by kept entry points or `@public`
//! barrels, `publicPackages` surfaces, `keepExportTags`, `ignoreExports` and
//! plugin `usedExports` rules keep the export as they do in a production run.
//! Only a `test-only-export` marker suppresses this finding.

use fallow_config::Severity;
use rayon::prelude::*;
use rustc_hash::FxHashSet;

use crate::discover::FileId;
use crate::graph::{ExportNamespace, ExportSymbol, ModuleGraph, ModuleNode};
use crate::plugins::{ConfigExportCredit, is_export_ignored};
use crate::suppress::SuppressionContext;

use super::super::public_packages::{SurfaceDeclarations, plain_star_modules};
use super::namespace_escapes::export_index;
use super::{
    ReferenceView, UnusedExportInput, UnusedExportModuleContext, config_credited_exports,
    export_name_str, find_unused_exports_for_module, matchers_for_module,
    with_unused_export_context,
};

/// Whether `export` receives public-surface credit from a kept entry point,
/// a plugin/ignore-credited entry export, or a visibility-tagged barrel export
/// when `references` excludes test-side files.
///
/// During graph construction, an entry point or `@public` barrel adds a
/// synthetic re-export reference only when the forwarded binding has no
/// consumer in that namespace. A test that imports through the entry supplies
/// that consumer, so removing test-side references drops the only reference
/// unless the kept surface restores the credit that a production run gives.
pub(super) fn export_has_kept_entry_credit(
    ctx: &UnusedExportModuleContext<'_>,
    module: &ModuleNode,
    export: &ExportSymbol,
    export_str: &str,
    references: ReferenceView<'_>,
) -> bool {
    let ReferenceView::Without(test_side) = references else {
        return false;
    };
    ctx.kept_entry_surface
        .get_or_init(|| build_kept_entry_surface(ctx, test_side))
        .contains_export(module, export_str, export.is_type_only)
}

fn build_kept_entry_surface(
    ctx: &UnusedExportModuleContext<'_>,
    test_side: &FxHashSet<FileId>,
) -> SurfaceDeclarations {
    let mut kept_entries = FxHashSet::default();
    let mut credited_entries = Vec::new();
    for module in ctx.graph.modules() {
        if !module.is_entry_point() || test_side.contains(&module.file_id) {
            continue;
        }
        let (matching_ignore, matching_plugin) = matchers_for_module(
            &module.path,
            &ctx.config.root,
            ctx.ignore_matchers,
            ctx.plugin_matchers,
        );
        if !module.is_consumer_checked()
            && !ctx.config.include_entry_exports_for(&module.path)
            && matching_plugin.is_empty()
        {
            kept_entries.insert(module.file_id);
            continue;
        }
        if !module.re_exports.is_empty() {
            credited_entries.push((module, matching_ignore, matching_plugin));
        }
    }
    let mut surface = SurfaceDeclarations::from_entries(ctx.graph, &kept_entries);
    for (module, matching_ignore, matching_plugin) in credited_entries {
        add_credited_entry_re_exports(
            ctx,
            module,
            &matching_ignore,
            &matching_plugin,
            &mut surface,
        );
    }
    add_public_barrel_re_exports(ctx.graph, test_side, &kept_entries, &mut surface);
    surface
}

/// Credit declarations forwarded by a plugin-matched or consumer-checked entry
/// point for the export names kept by plugin `usedExports`, `ignoreExports`,
/// or config-file credits.
fn add_credited_entry_re_exports(
    ctx: &UnusedExportModuleContext<'_>,
    module: &ModuleNode,
    matching_ignore: &[&[String]],
    matching_plugin: &[&[&str]],
    surface: &mut SurfaceDeclarations,
) {
    let config_credited = config_credited_exports(module, ctx.config, ctx.config_export_credit);
    if matching_ignore.is_empty() && matching_plugin.is_empty() && config_credited.is_empty() {
        return;
    }
    let credits_name = |name: &str| {
        is_export_ignored(name, matching_ignore, matching_plugin)
            || ConfigExportCredit::credits(&config_credited, name)
    };
    let mut has_plain_star = false;
    for re in &module.re_exports {
        if re.imports_star() {
            has_plain_star |= re.exports_star();
            continue;
        }
        let exported = re.exported_name(ctx.graph);
        if !credits_name(exported) {
            continue;
        }
        credit_forwarded_name(
            ctx.graph,
            module.file_id,
            exported,
            re.is_type_only,
            surface,
        );
    }
    if !has_plain_star {
        return;
    }
    for star_id in plain_star_modules(ctx.graph, module.file_id) {
        if star_id == module.file_id {
            continue;
        }
        let Some(star_mod) = ctx.graph.module(star_id) else {
            continue;
        };
        for export in &star_mod.exports {
            let name = export_name_str(&export.name);
            if credits_name(name) {
                credit_forwarded_name(
                    ctx.graph,
                    module.file_id,
                    name,
                    export.is_type_only,
                    surface,
                );
            }
        }
    }
}

fn credit_forwarded_name(
    graph: &ModuleGraph,
    barrel_id: FileId,
    exported: &str,
    is_type_only: bool,
    surface: &mut SurfaceDeclarations,
) {
    for namespace in [ExportNamespace::Value, ExportNamespace::Type] {
        if namespace == ExportNamespace::Value && is_type_only {
            continue;
        }
        if graph
            .resolve_export_origin(barrel_id, exported, namespace)
            .is_some_and(|origin| origin.file_id() != barrel_id)
        {
            surface.add_re_export_chain(graph, barrel_id, exported, namespace);
        }
    }
}

fn add_public_barrel_re_exports(
    graph: &ModuleGraph,
    test_side: &FxHashSet<FileId>,
    kept_entries: &FxHashSet<FileId>,
    surface: &mut SurfaceDeclarations,
) {
    for module in graph.modules() {
        if !module.is_reachable()
            || test_side.contains(&module.file_id)
            || kept_entries.contains(&module.file_id)
            || module.re_exports.is_empty()
        {
            continue;
        }
        for export in &module.exports {
            if !export.visibility.suppresses_unused() {
                continue;
            }
            let name = export_name_str(&export.name);
            credit_forwarded_name(graph, module.file_id, name, export.is_type_only, surface);
        }
    }
}

/// An export that only test-side files use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestOnlyCandidate {
    /// The file that declares the export.
    pub file: FileId,
    /// The index of the export in the exports of its module.
    pub export_index: usize,
    /// The test-side files that reference the export, sorted by id.
    pub importers: Vec<FileId>,
}

/// Find the exports of production files that only test-side files
/// use. Empty in a production run, because its graph has no test-side file.
pub fn find_test_only_export_candidates(input: UnusedExportInput<'_>) -> Vec<TestOnlyCandidate> {
    let config = input.config;
    if config.production() {
        return Vec::new();
    }
    let graph = input.graph;
    let test_side = crate::test_side::test_side_files(graph, config);
    if test_side.is_empty() {
        return Vec::new();
    }
    let asked: Vec<(&ModuleNode, FxHashSet<usize>)> = graph
        .modules()
        .iter()
        .filter(|module| module.is_reachable() && !test_side.contains(&module.file_id))
        .filter(|module| {
            config
                .resolve_rules_for_path(&module.path)
                .test_only_exports
                != Severity::Off
        })
        .filter_map(|module| {
            let only: FxHashSet<usize> = module
                .exports
                .iter()
                .enumerate()
                .filter(|(_, export)| {
                    let namespace = if export.is_type_only {
                        if !config.test_only_exports.include_types {
                            return false;
                        }
                        ExportNamespace::Type
                    } else {
                        ExportNamespace::Value
                    };
                    export
                        .references_in(namespace)
                        .any(|reference| test_side.contains(&reference.from_file))
                })
                .map(|(index, _)| index)
                .collect();
            (!only.is_empty()).then_some((module, only))
        })
        .collect();
    if asked.is_empty() {
        return Vec::new();
    }

    // The caller checks the `test-only-export` suppressions. A check of the
    // `unused-export` suppressions here would mark them as consumed.
    let no_suppressions = SuppressionContext::empty();
    let input = UnusedExportInput {
        suppressions: &no_suppressions,
        ..input
    };
    let test_side = &test_side;
    let mut candidates: Vec<TestOnlyCandidate> = with_unused_export_context(
        input,
        ReferenceView::Without(test_side),
        None,
        None,
        |ctx| {
            asked
                .par_iter()
                .flat_map_iter(|(module, only)| {
                    let (exports, types, _, _) =
                        find_unused_exports_for_module(module, ctx, Some(only));
                    // Effect schemas can be reported as unused types but are runtime values.
                    let type_exports = types.into_iter().filter(|finding| finding.is_type_only);
                    exports
                        .into_iter()
                        .chain(type_exports)
                        .filter_map(move |finding| {
                            let index = export_index(
                                module,
                                &finding.export_name,
                                finding.is_type_only,
                                finding.span_start,
                            )?;
                            let mut importers: Vec<FileId> = module.exports[index]
                                .references
                                .iter()
                                .map(|reference| reference.from_file)
                                .filter(|file| test_side.contains(file))
                                .collect();
                            importers.sort_unstable_by_key(|file| file.0);
                            importers.dedup();
                            Some(TestOnlyCandidate {
                                file: module.file_id,
                                export_index: index,
                                importers,
                            })
                        })
                })
                .collect()
        },
    );
    drop_forwarding_barrels(graph, &mut candidates);
    candidates.sort_unstable_by_key(|candidate| (candidate.file.0, candidate.export_index));
    candidates
}

/// Drop each re-export of a barrel whose forwarded export is a candidate too.
/// A test that imports through a barrel references both the barrel entry and
/// the declaration, and the finding on the declaration is the actionable one.
fn drop_forwarding_barrels(
    graph: &crate::graph::ModuleGraph,
    candidates: &mut Vec<TestOnlyCandidate>,
) {
    let reported: FxHashSet<(FileId, &str, bool)> = candidates
        .iter()
        .filter_map(|candidate| {
            let module = graph.module(candidate.file)?;
            let export = module.exports.get(candidate.export_index)?;
            Some((
                candidate.file,
                export_name_str(&export.name),
                export.is_type_only,
            ))
        })
        .collect();
    candidates.retain(|candidate| {
        let Some(module) = graph.module(candidate.file) else {
            return true;
        };
        let Some(export) = module.exports.get(candidate.export_index) else {
            return true;
        };
        let name = export_name_str(&export.name);
        // An intermediate `export *` has no named slot. Resolve through it
        // so a suppressed type declaration cannot resurface on the barrel.
        if export.is_type_only
            && let Some(origin) =
                graph.resolve_export_origin(candidate.file, name, ExportNamespace::Type)
            && origin.file_id() != candidate.file
            && reported.contains(&(
                origin.file_id(),
                export_name_str(&origin.export().name),
                true,
            ))
        {
            return false;
        }
        !module.re_exports.iter().any(|edge| {
            edge.exported_name(graph) == name
                && reported.contains(&(
                    edge.source_file,
                    edge.imported_name(graph),
                    export.is_type_only,
                ))
        })
    });
}
