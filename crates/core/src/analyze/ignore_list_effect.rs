//! Which entries of `ignoreExports`, `duplication.ignore`, `health.ignore`,
//! `overrides[].files`, `entry`, `supportEntry` and `dynamicallyLoaded`
//! match a file or an export of the module graph (issues #5167, #5227 and
//! #8147). The dead-code envelope reports each entry that matches nothing.

use fallow_config::{IgnoreExportName, ResolvedConfig};
use rustc_hash::FxHashSet;

use crate::graph::{ModuleGraph, ModuleNode};

/// Write the answer of this pass to `config.ignore_list_effect`.
///
/// An `ignoreExports` file glob has an effect when it matches the
/// root-relative path of a module. An export name has an effect when a module
/// that its `file` glob matches declares or re-exports the name. A module with
/// an `export *` can forward any name, so it gives every name of its rules an
/// effect: the check never reports a name that a star re-export can supply.
///
/// Each other glob has an effect when it matches a module or any other
/// project file, see [`ResolvedConfig::path_glob_effect`]. A `dynamicallyLoaded`
/// glob can name data files, which are not in the graph. Other analyses (for example security
/// and styling) also apply the overrides, so a project file outside the graph
/// counts too. Production runs report only `overrides[].files`, so they check
/// only those globs.
pub(super) fn record(graph: &ModuleGraph, config: &ResolvedConfig) {
    let override_globs: Vec<String> = config
        .override_globs()
        .iter()
        .map(|glob| glob.pattern.to_owned())
        .collect();
    let effect = &config.ignore_list_effect;

    if config.production() {
        let mut path_hits = config
            .path_glob_effect(
                &[&override_globs],
                graph.modules().iter().map(|module| module.path.as_path()),
            )
            .into_iter();
        effect
            .override_files
            .record(path_hits.next().unwrap_or_default());
        return;
    }

    let names = config.ignore_export_names();
    let mut file_hits = vec![false; config.compiled_ignore_exports.len()];
    let mut name_hits = vec![false; names.len()];

    if !config.compiled_ignore_exports.is_empty() {
        for module in graph.modules() {
            let rel = module
                .path
                .strip_prefix(&config.root)
                .unwrap_or(&module.path);
            let lossy = rel.to_string_lossy();
            let normalized =
                fallow_config::normalize_match_path(std::path::Path::new(lossy.as_ref()));
            let matched_rules: Vec<usize> = config
                .compiled_ignore_exports
                .iter()
                .enumerate()
                .filter(|(_, rule)| rule.matcher.is_match_normalized(&normalized))
                .map(|(index, _)| index)
                .collect();
            if matched_rules.is_empty() {
                continue;
            }
            for &rule in &matched_rules {
                file_hits[rule] = true;
            }
            mark_declared_names(graph, module, &names, &matched_rules, &mut name_hits);
        }
    }

    let mut path_hits = config
        .path_glob_effect(
            &[
                &config.duplication.ignore,
                &config.health.ignore,
                &override_globs,
                &config.entry_patterns,
                &config.support_entry_patterns,
                &config.dynamically_loaded,
            ],
            graph.modules().iter().map(|module| module.path.as_path()),
        )
        .into_iter();
    effect.ignore_export_files.record(file_hits);
    effect.ignore_export_names.record(name_hits);
    for record in [
        &effect.duplication_ignore,
        &effect.health_ignore,
        &effect.override_files,
        &effect.entry_files,
        &effect.support_entry_files,
        &effect.dynamically_loaded_files,
    ] {
        record.record(path_hits.next().unwrap_or_default());
    }
}

fn mark_declared_names(
    graph: &ModuleGraph,
    module: &ModuleNode,
    names: &[IgnoreExportName<'_>],
    matched_rules: &[usize],
    hits: &mut [bool],
) {
    let any_pending = hits
        .iter()
        .zip(names)
        .any(|(hit, name)| !*hit && matched_rules.contains(&name.rule));
    if !any_pending {
        return;
    }
    if module.re_exports.iter().any(|edge| edge.exports_star()) {
        for (hit, name) in hits.iter_mut().zip(names) {
            if !*hit && matched_rules.contains(&name.rule) {
                *hit = true;
            }
        }
        return;
    }
    let declared: FxHashSet<&str> = module
        .exports
        .iter()
        .map(|export| match &export.name {
            fallow_types::extract::ExportName::Named(name) => name.as_str(),
            fallow_types::extract::ExportName::Default => "default",
        })
        .chain(
            module
                .re_exports
                .iter()
                .map(|edge| edge.exported_name(graph)),
        )
        .collect();
    for (hit, name) in hits.iter_mut().zip(names) {
        if !*hit && matched_rules.contains(&name.rule) && declared.contains(name.export) {
            *hit = true;
        }
    }
}
