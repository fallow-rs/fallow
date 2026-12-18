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
use rustc_hash::FxHashSet;

use super::workspace_index::WorkspaceRootIndex;
use crate::discover::{
    EntryPoint, EntryPointSource, LazyTsconfigOutputMap, is_source_index_fallback,
    resolve_entry_path_with_discovered_and_output_map,
};
use crate::graph::{ModuleGraph, is_declaration_file_path};
use crate::results::AnalysisResults;

/// The number of entries that one run reports. A package with many unmapped
/// outputs gets the same remedy for each, so a few examples are enough.
const REPORT_LIMIT: usize = 5;

/// The extensions of a script bundle. A build output entry without an
/// extension (a `bin` file) counts as a script too.
const SCRIPT_EXTENSIONS: &[&str] = &["js", "cjs", "mjs", "jsx", "ts", "cts", "mts", "tsx"];

/// Collect `build-output-entry-unmapped` diagnostics without recording them.
///
/// Used when the caller computes diagnostics on a worker thread and records
/// them in deterministic order on the main thread.
pub(super) fn collect_diagnostics(
    graph: &ModuleGraph,
    config: &ResolvedConfig,
    workspaces: &[WorkspaceInfo],
    results: &AnalysisResults,
) -> Vec<WorkspaceDiagnostic> {
    // Base audit snapshots read finding keys only, not workspace diagnostics.
    // A project with `entry` patterns already uses the remedy, so the hint
    // would only repeat on each run.
    if config.analysis_snapshot == fallow_config::AnalysisSnapshot::Base
        || results.unused_files.is_empty()
        || !config.entry_patterns.is_empty()
    {
        return Vec::new();
    }
    diagnostics(graph, config, workspaces, results)
}

/// Record precomputed `build-output-entry-unmapped` diagnostics on the calling
/// thread.
pub(super) fn record_diagnostics(config: &ResolvedConfig, diagnostics: Vec<WorkspaceDiagnostic>) {
    if !diagnostics.is_empty() {
        fallow_config::record_workspace_diagnostics(&config.root, diagnostics);
    }
}

fn diagnostics(
    graph: &ModuleGraph,
    config: &ResolvedConfig,
    workspaces: &[WorkspaceInfo],
    results: &AnalysisResults,
) -> Vec<WorkspaceDiagnostic> {
    let mut package_dirs: Vec<&Path> = workspaces
        .iter()
        .map(|workspace| workspace.root.as_path())
        .collect();
    package_dirs.sort_unstable();
    package_dirs.dedup();
    package_dirs.insert(0, config.root.as_path());
    let package_index = WorkspaceRootIndex::from_roots(package_dirs.iter().copied());

    // Only a package that owns a reported unused file gets the hint. A file
    // belongs to the deepest package directory that holds it, so an orphan in
    // a workspace does not make the root package look affected.
    let owners: FxHashSet<&Path> = results
        .unused_files
        .iter()
        .map(|finding| finding.file.path.as_path())
        .filter(|path| !config.ignore_findings.is_ignored_path(&config.root, path))
        .filter_map(|path| package_index.deepest_ancestor(path))
        .collect();
    if owners.is_empty() {
        return Vec::new();
    }

    let graph_paths: FxHashSet<&Path> = graph
        .modules()
        .iter()
        .map(|module| module.path.as_path())
        .collect();
    let is_discovered = |path: &Path| is_graph_file(&graph_paths, path);

    let mut diagnostics = Vec::new();
    for base in package_dirs.into_iter().filter(|dir| owners.contains(dir)) {
        let Some(pkg) = fallow_config::load_dir_package_json(base) else {
            continue;
        };
        let entries = output_script_entries(&pkg);
        if entries.is_empty() {
            continue;
        }
        // Entry discovery checks each package against its own canonical
        // directory, so a file behind a link out of the package is no entry.
        let canonical_base = dunce::canonicalize(base).unwrap_or_else(|_| base.to_path_buf());
        let output_map = LazyTsconfigOutputMap::new(base);
        let resolve = |entry: &str, field: PackageEntryField| {
            resolve_entry_path_with_discovered_and_output_map(
                base,
                entry,
                &canonical_base,
                EntryPointSource::from(field),
                &is_discovered,
                &output_map,
            )
        };
        // The `source` field names the source of the package build.
        let declared_source = pkg
            .source
            .as_deref()
            .and_then(|source| resolve(source, PackageEntryField::Source))
            .map(|entry_point| entry_point.path);
        for (field, entry) in entries {
            let resolved =
                resolve(&entry, field).filter(|entry_point| is_discovered(&entry_point.path));
            if is_mapped(resolved, declared_source.as_deref(), |path| {
                is_source_index_fallback(base, &entry, &canonical_base, path)
            }) {
                continue;
            }
            diagnostics.push(WorkspaceDiagnostic::new(
                &config.root,
                manifest_path(base),
                WorkspaceDiagnosticKind::BuildOutputEntryUnmapped {
                    field: field_name(field).to_owned(),
                    entry,
                },
            ));
            if diagnostics.len() == REPORT_LIMIT {
                return diagnostics;
            }
        }
    }
    diagnostics
}

/// Whether an output entry resolved to an analyzed file that a name,
/// a tsconfig output mapping or the `source` field of the package ties to
/// it. The source index fallback alone is a guess and does not count.
fn is_mapped(
    resolved: Option<EntryPoint>,
    declared_source: Option<&Path>,
    is_index_fallback: impl Fn(&Path) -> bool,
) -> bool {
    resolved.is_some_and(|entry_point| {
        declared_source == Some(entry_point.path.as_path()) || !is_index_fallback(&entry_point.path)
    })
}

/// The manifest file that `load_dir_package_json` reads in `dir`:
/// `package.json`, else `deno.json` or `deno.jsonc`.
fn manifest_path(dir: &Path) -> PathBuf {
    ["package.json", "deno.json", "deno.jsonc"]
        .iter()
        .map(|name| dir.join(name))
        .find(|path| path.is_file())
        .unwrap_or_else(|| dir.join("package.json"))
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
