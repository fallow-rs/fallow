pub use fallow_engine::programmatic::review_deltas::*;

use std::path::{Path, PathBuf};

use fallow_engine::programmatic::public_signature_coverage::{
    PublicSignatureSide, compare_public_signatures,
};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::audit_brief::ReviewDeltas;
use crate::check::CheckResult;

/// The review deltas of the head check against the base snapshot, when both
/// exist, with `contract_deltas` always populated on the brief path.
pub(super) fn compute_review_deltas(input: &super::AuditBriefDataInput<'_>) -> ReviewDeltas {
    match (input.check, input.base_snapshot) {
        (Some(check), Some(base)) => {
            let head_public_api = check.public_api_keys.clone().unwrap_or_default();
            let mut deltas = build_review_deltas(
                &boundary_edge_keys(&check.results.boundary_violations),
                &cycle_keys(&check.results.circular_dependencies, &check.config.root),
                &head_public_api,
                check.public_api_signatures.side(),
                base,
            );
            deltas.contract_deltas = Some(check.contract_deltas.clone().unwrap_or_default());
            if let Some(coverage) = deltas.public_api_signature_coverage.as_mut() {
                mark_touched_entry_points(coverage, check, input.opts.root, input.changed_files);
            }
            deltas
        }
        (Some(check), None) => ReviewDeltas {
            contract_deltas: Some(check.contract_deltas.clone().unwrap_or_default()),
            ..ReviewDeltas::default()
        },
        (None, _) => ReviewDeltas {
            contract_deltas: Some(fallow_output::ContractDeltas::default()),
            ..ReviewDeltas::default()
        },
    }
}

/// Build the deltas from head sets vs the base snapshot, sorted for
/// determinism. An addition compares against every base, a removal against
/// the keys that every base exposes. A signature change compares the head
/// signatures of each compared entry point with those of every base.
#[must_use]
fn build_review_deltas(
    head_boundary: &FxHashSet<String>,
    head_cycles: &FxHashSet<String>,
    head_public_api: &FxHashSet<String>,
    head_signatures: Option<&PublicSignatureSide>,
    base: &fallow_engine::audit::audit_run::AuditKeySnapshot,
) -> ReviewDeltas {
    let signatures = compare_public_signatures(
        head_signatures,
        base.public_api_signatures.as_ref(),
        &base.inherited_public_api_signatures,
    );
    ReviewDeltas {
        boundary_introduced: introduced_keys(head_boundary, &base.boundary_edges),
        cycle_introduced: introduced_keys(head_cycles, &base.cycles),
        public_api_added: introduced_keys(head_public_api, &base.public_api),
        public_api_removed: public_api_removals(
            head_public_api,
            base.public_api_removal_base(),
            &base.public_api_consumers,
        ),
        public_api_changed: signatures.changed,
        public_api_signature_coverage: signatures.coverage,
        dependency_added: Vec::new(),
        dependency_major_bumped: Vec::new(),
        workspace_dependency_added: Vec::new(),
        workspace_package_added: Vec::new(),
        contract_deltas: None,
    }
}

/// Mark each skipped entry point that the change touches. An entry point is
/// touched when its file, or a file that it reaches in the module graph, is a
/// changed file. A wildcard subpath has no file, so it is touched when the
/// change has a file in its package.
fn mark_touched_entry_points(
    coverage: &mut fallow_output::PublicApiSignatureCoverage,
    check: &CheckResult,
    root: &Path,
    changed_files: &FxHashSet<PathBuf>,
) {
    let changed = changed_files
        .iter()
        .map(|path| fallow_engine::module_graph::relative_key_path(path, root))
        .collect::<FxHashSet<_>>();
    let reaching = check.impact_closure.as_ref().map(|closure| {
        closure
            .in_diff
            .iter()
            .chain(&closure.affected_not_shown)
            .map(String::as_str)
            .collect::<FxHashSet<_>>()
    });
    let package_roots = check
        .workspaces
        .iter()
        .map(|workspace| fallow_engine::module_graph::relative_key_path(&workspace.root, root))
        .collect::<Vec<_>>();
    let head_wildcard_packages = check
        .public_api_signatures
        .side()
        .map(|side| &side.wildcard_packages);
    for skipped in &mut coverage.entry_points_skipped {
        let path = skipped.entry_point.as_str();
        skipped.touched = if path.contains('*') {
            if let Some(declaring_packages) = head_wildcard_packages.and_then(|map| map.get(path)) {
                changed.iter().any(|file| {
                    let changed_package = package_of(file, &package_roots);
                    declaring_packages
                        .iter()
                        .any(|package| package == changed_package)
                })
            } else {
                let package = package_of(path, &package_roots);
                changed
                    .iter()
                    .any(|file| package_of(file, &package_roots) == package)
            }
        } else {
            changed.contains(path) || reaching.as_ref().is_some_and(|files| files.contains(path))
        };
    }
}

/// The root-relative directory of the package that holds `path`: the longest
/// workspace root that contains it, or the empty root package.
fn package_of<'a>(path: &str, package_roots: &'a [String]) -> &'a str {
    package_roots
        .iter()
        .filter(|package| !package.is_empty() && path.starts_with(&format!("{package}/")))
        .max_by_key(|package| package.len())
        .map_or("", String::as_str)
}

/// Compute the exports-aware public-export key set from a check result's retained
/// graph. Returns an empty set when the graph was not retained (off the brief
/// path) so non-brief base snapshots stay cheap. Reuses the check session's
/// workspaces so the exports-aware entry resolution (R4) does not rescan.
pub(super) fn public_api_keys_from_check(
    check: Option<&CheckResult>,
    root: &Path,
) -> FxHashSet<String> {
    let Some(check) = check else {
        return FxHashSet::default();
    };
    let Some(graph) = check
        .shared_parse
        .as_ref()
        .and_then(|sp| sp.analysis_output.as_ref())
        .and_then(|out| out.graph.as_ref())
    else {
        return FxHashSet::default();
    };
    public_export_keys_for(graph, &check.config, &check.workspaces, root)
}

/// Compute the workspace consumers of each public export from a check
/// result's retained graph. Empty when the graph was not retained.
pub(super) fn public_api_consumers_from_check(
    check: &CheckResult,
    root: &Path,
) -> FxHashMap<String, Vec<String>> {
    check
        .shared_parse
        .as_ref()
        .and_then(|sp| sp.analysis_output.as_ref())
        .and_then(|out| out.graph.as_ref())
        .map_or_default(|graph| {
            public_export_consumers_for(graph, &check.config, &check.workspaces, root)
        })
}

/// Aggregate per-(changed, consumer) coordination gaps into ONE contract anchor
/// per changed file (R1 batch-consolidate), with the distinct-consumer count as
/// the blast and the union of consumed symbols as the contract. Sorted by changed
/// file for deterministic output.
pub(super) fn aggregate_coordination_gaps(
    gaps: &[fallow_engine::module_graph::CoordinationGapPaths],
) -> Vec<fallow_engine::programmatic::decision_surface::CoordinationAnchor> {
    use fallow_engine::programmatic::decision_surface::CoordinationAnchor;
    let mut by_file: FxHashMap<String, (u64, FxHashSet<String>)> = FxHashMap::default();
    for gap in gaps {
        let entry = by_file
            .entry(gap.changed_file.clone())
            .or_insert_with(|| (0, FxHashSet::default()));
        entry.0 += 1;
        for symbol in &gap.consumed_symbols {
            entry.1.insert(symbol.clone());
        }
    }
    let mut anchors: Vec<CoordinationAnchor> = by_file
        .into_iter()
        .map(|(changed_file, (consumer_count, symbols))| {
            let mut consumed_symbols: Vec<String> = symbols.into_iter().collect();
            consumed_symbols.sort_unstable();
            CoordinationAnchor {
                changed_file,
                consumed_symbols,
                consumer_count,
                line: 0,
            }
        })
        .collect();
    anchors.sort_by(|a, b| a.changed_file.cmp(&b.changed_file));
    anchors
}

/// The 1-based declaration line of the first of `symbols` that `rel`
/// exports, else of its first export. `0` when the file has no recorded export.
pub(super) fn resolve_export_line(
    export_lines: Option<&FxHashMap<String, Vec<(String, u32)>>>,
    rel: &str,
    symbols: &[String],
) -> u32 {
    let Some(exports) = export_lines.and_then(|map| map.get(rel)) else {
        return 0;
    };
    exports
        .iter()
        .find(|(name, _)| symbols.iter().any(|s| name == s))
        .or_else(|| exports.first())
        .map_or(0, |(_, line)| *line)
}

/// The 1-based declaration line of the first public export key
/// `<path>::<name>` of `keys`, resolved as [`resolve_export_line`] does. `0`
/// when `keys` is empty.
pub(super) fn first_export_key_line(
    export_lines: Option<&FxHashMap<String, Vec<(String, u32)>>>,
    keys: &[String],
) -> u32 {
    keys.first().map_or(0, |key| {
        let (path, name) = key.split_once("::").unwrap_or((key, ""));
        resolve_export_line(export_lines, path, &[name.to_string()])
    })
}

/// The 1-based declaration line of the first changed signature key of
/// `keys`, as the type checker reported it on the head side. A key names the
/// public export name, which can differ from the local name, so a lookup by
/// name in the export lines of the file can find the wrong declaration.
pub(super) fn first_changed_signature_line(
    head: Option<&fallow_engine::programmatic::public_signature_coverage::PublicSignatureSide>,
    keys: &[String],
) -> u32 {
    keys.first()
        .zip(head)
        .map_or(0, |(key, side)| side.declaration_line(key))
}
