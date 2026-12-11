//! Report `package.json` entries in a build output directory that map to no
//! analyzed source file (issue #6247).
//!
//! A bundler can build `dist/widget-bundle.cjs` from `src/widget.tsx`, for
//! example through a plugin that makes a virtual module. Entry discovery maps
//! an output entry to a source file of the same stem only, so such a source
//! file and its imports show as unused files. Fallow does not run the build,
//! so it cannot find the source. This pass names the entry and the `entry`
//! config option as the fix.
//!
//! The pass runs only when the run reports an unused file and the config has
//! no `entry` pattern. A clean run needs no hint, and a project with `entry`
//! patterns already knows the remedy. An entry that maps only through the
//! source index fallback (`src/index.ts`) counts as unmapped, because that
//! fallback ties no source file to the entry.

use std::path::{Path, PathBuf};

use fallow_config::{
    PackageEntryField, PackageJson, ResolvedConfig, WorkspaceDiagnostic, WorkspaceDiagnosticKind,
    WorkspaceInfo,
};
use fallow_graph::resolve::OUTPUT_DIRS;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::discover::{
    EntryPointSource, is_source_index_fallback, resolve_entry_path_with_tracking,
};
use crate::graph::{ModuleGraph, is_declaration_file_path};
use crate::results::AnalysisResults;

/// The number of entries that one run reports. A package with many unmapped
/// outputs gets the same remedy for each, so a few examples are enough.
const REPORT_LIMIT: usize = 5;

/// The extensions of a script bundle. A build output entry without an
/// extension (a `bin` file) counts as a script too.
const SCRIPT_EXTENSIONS: &[&str] = &["js", "cjs", "mjs", "jsx", "ts", "cts", "mts", "tsx"];

/// Record one `build-output-entry-unmapped` diagnostic for each unmapped
/// output entry of the root package and the workspace packages.
pub(super) fn record_diagnostics(
    graph: &ModuleGraph,
    config: &ResolvedConfig,
    workspaces: &[WorkspaceInfo],
    results: &AnalysisResults,
) {
    // Base audit snapshots read finding keys only, not workspace diagnostics.
    // A project with `entry` patterns already uses the remedy, so the hint
    // would only repeat on each run.
    if config.analysis_snapshot == fallow_config::AnalysisSnapshot::Base
        || results.unused_files.is_empty()
        || !config.entry_patterns.is_empty()
    {
        return;
    }
    fallow_config::record_workspace_diagnostics(
        &config.root,
        diagnostics(graph, config, workspaces, results),
    );
}

fn diagnostics(
    graph: &ModuleGraph,
    config: &ResolvedConfig,
    workspaces: &[WorkspaceInfo],
    results: &AnalysisResults,
) -> Vec<WorkspaceDiagnostic> {
    let canonical_root = dunce::canonicalize(&config.root).unwrap_or_else(|_| config.root.clone());
    let mut graph_paths: Option<FxHashSet<&Path>> = None;
    let mut diagnostics = Vec::new();

    let package_dirs = std::iter::once(config.root.as_path())
        .chain(workspaces.iter().map(|workspace| workspace.root.as_path()));
    // Only a package that holds an unused file gets the hint.
    let has_unused_file = |base: &Path| {
        results
            .unused_files
            .iter()
            .any(|finding| finding.file.path.starts_with(base))
    };
    for base in package_dirs.filter(|base| has_unused_file(base)) {
        let Some(pkg) = fallow_config::load_dir_package_json(base) else {
            continue;
        };
        for (field, entry) in output_script_entries(&pkg) {
            let resolved = resolve_entry_path_with_tracking(
                base,
                &entry,
                &canonical_root,
                EntryPointSource::from(field),
                Some(&mut FxHashMap::default()),
                None,
            );
            let paths = graph_paths.get_or_insert_with(|| {
                graph
                    .modules()
                    .iter()
                    .map(|module| module.path.as_path())
                    .collect()
            });
            if resolved.is_some_and(|entry_point| {
                is_graph_file(paths, &entry_point.path)
                    && !is_source_index_fallback(base, &entry, &canonical_root, &entry_point.path)
            }) {
                continue;
            }
            diagnostics.push(WorkspaceDiagnostic::new(
                &config.root,
                base.join("package.json"),
                WorkspaceDiagnosticKind::BuildOutputEntryUnmapped {
                    field: field_name(field).to_owned(),
                    entry,
                },
            ));
        }
    }

    diagnostics.sort_by(|a, b| a.path.cmp(&b.path));
    diagnostics.truncate(REPORT_LIMIT);
    diagnostics
}

/// The script entries of `pkg` in a build output directory, once each.
///
/// Type declarations and assets such as stylesheets are skipped: a bundler
/// plugin does not hide a module graph behind them.
fn output_script_entries(pkg: &PackageJson) -> Vec<(PackageEntryField, String)> {
    let mut seen = FxHashSet::default();
    pkg.entry_points_by_field()
        .into_iter()
        .filter(|(field, entry)| {
            !matches!(field, PackageEntryField::Types | PackageEntryField::Typings)
                && !entry.contains('*')
                && is_output_script(Path::new(entry))
        })
        .filter(|(_, entry)| seen.insert(entry.clone()))
        .collect()
}

fn is_output_script(path: &Path) -> bool {
    let in_output_dir = path.components().any(|component| {
        component
            .as_os_str()
            .to_str()
            .is_some_and(|name| OUTPUT_DIRS.contains(&name))
    });
    let script = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_none_or(|ext| SCRIPT_EXTENSIONS.contains(&ext));
    in_output_dir && script && !is_declaration_file_path(path)
}

/// Whether the graph holds `path`, as given or in its canonical form. The
/// graph entry lookup uses the same two forms.
fn is_graph_file(paths: &FxHashSet<&Path>, path: &Path) -> bool {
    paths.contains(path)
        || dunce::canonicalize(path)
            .is_ok_and(|canonical: PathBuf| paths.contains(canonical.as_path()))
}

const fn field_name(field: PackageEntryField) -> &'static str {
    match field {
        PackageEntryField::Main => "main",
        PackageEntryField::Module => "module",
        PackageEntryField::Types => "types",
        PackageEntryField::Typings => "typings",
        PackageEntryField::Source => "source",
        PackageEntryField::Browser => "browser",
        PackageEntryField::Bin => "bin",
        PackageEntryField::Exports => "exports",
    }
}
