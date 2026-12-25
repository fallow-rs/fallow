//! Collect the graph, diff and ownership evidence for a programmatic audit brief.
use super::super::audit::{TypedAudit, run_typed_audit_for_brief};
use super::{Compared, Comparison, Purpose, compare};
use crate::programmatic::{
    self as api, AuditOptions, DecisionSurfaceOptions,
    brief::{self, ReviewCheck, ReviewInput, security_scan, weakening},
};
use fallow_output::{DiffIndex, ProgrammaticError};
use rustc_hash::FxHashSet;

/// Run the audit and return the informational brief, including its findings.
///
/// # Errors
///
/// Returns a structured error if the audit, the graph comparison or serialization fails.
pub fn run_audit_brief(mut options: AuditOptions) -> Result<serde_json::Value, ProgrammaticError> {
    // A review brief needs every configured section, even when the caller
    // limits the analyses of the regular report.
    options.dead_code = None;
    options.duplication = None;
    options.health = None;
    options.analysis.gates.only_analyses.clear();
    options.analysis.gates.skip_analyses.clear();
    options.analysis.gates.architecture = api::ArchitectureSelection::All;
    let TypedAudit {
        output,
        base,
        manifests,
    } = run_typed_audit_for_brief(&options)?;
    let decisions = DecisionSurfaceOptions {
        analysis: options.analysis,
        base: options.base,
        max_decisions: None,
    };
    let brief = match compare(&decisions, &base, Purpose::Brief(manifests))? {
        Compared::Changes(comparison) => build(*comparison, &output),
        Compared::NoChanges | Compared::NoBase => brief::assemble(
            ReviewInput {
                review_deltas: Some(fallow_output::ReviewDeltas {
                    contract_deltas: Some(fallow_output::ContractDeltas::default()),
                    ..fallow_output::ReviewDeltas::default()
                }),
                ..ReviewInput::default()
            },
            None,
        ),
    };
    api::runtime_json::render_brief(output, brief)
}

fn build(
    comparison: Comparison,
    output: &fallow_output::runtime_output::AuditProgrammaticOutput<
        crate::duplication::EngineCloneMetadata,
    >,
) -> fallow_output::StandardReviewBriefOutput {
    use crate::module_graph as graph;
    let Comparison {
        head,
        base,
        changed_files,
        mut deltas,
        surface,
    } = comparison;
    let root = &head.root;
    let diff = crate::changed_files::try_get_changed_diff(root, &output.base_ref)
        .ok()
        .map(|text| DiffIndex::from_unified_diff(&text));
    let graph = head.retained.as_ref();
    let partition =
        graph.and_then(|g| graph::partition_order_for_changed_paths(g, root, &changed_files));
    let focus = graph.and_then(|g| graph::focus_facts_for_changed_paths(g, root, &changed_files));
    let mut exports =
        graph.and_then(|g| graph::changed_exports_for_changed_paths(g, root, &changed_files));
    if let (Some(exports), Some(index)) = (&mut exports, &diff) {
        exports.retain(|export| {
            let key = index.key_for_root_relative(&export.file);
            let (start, end) = export.declaration_lines;
            index.range_overlaps_added(&key, start.into(), end.into())
        });
    }
    let (search, test_reach, base_exports) = export_reach_evidence(
        root,
        &output.base_ref,
        graph,
        &changed_files,
        exports.as_deref(),
        diff.as_ref(),
    );
    let churn = api::routing::audit_churn(root, &head.config);
    let paths: FxHashSet<_> = changed_files
        .iter()
        .map(|path| graph::relative_key_path(path, root))
        .collect();
    let ownership = ownership(&head, &paths, partition.as_ref());
    let branching = output
        .base_snapshot
        .as_ref()
        .and(output.complexity.as_ref())
        .map(|_| branching(root, &paths, base.branching, head.branching));
    let weakening_signals = brief_weakening_signals(root, output, &head.config, &changed_files);
    let co_change_gaps = brief::co_change_gaps(
        root,
        &head.config,
        graph,
        churn.as_ref(),
        head.workspace_roots.as_ref(),
        &changed_files,
    );
    deltas.contract_deltas = Some(
        graph.map_or_else(fallow_output::ContractDeltas::default, |g| {
            brief_contract_deltas(
                &head.config,
                &output.base_ref,
                g,
                &changed_files,
                &head.all_unresolved_imports,
                diff.as_ref(),
            )
        }),
    );
    let check = ReviewCheck {
        config: &head.config,
        results: &head.results,
        trace_provenance: &head.provenance,
        impact_closure: &head.impact_closure,
        co_change_gaps: &co_change_gaps,
        brief_churn: &churn,
        brief_mutation_survivors: None,
        partition_order: &partition,
        focus_facts: focus.as_deref(),
        search_gaps: search.as_deref(),
        test_reach: &test_reach,
        test_reach_base_exports: base_exports.as_ref(),
    };
    brief::assemble(
        ReviewInput {
            changed_files_count: output.changed_files_count,
            check: Some(check),
            health: output.complexity.as_ref().map(|h| &h.report),
            review_deltas: Some(deltas),
            weakening_signals,
            routing: Some(head.routing),
            ownership,
            decision_surface: Some(surface),
            critical_entries: None,
            branching,
            cleared_complexity: output.cleared_complexity.clone(),
        },
        diff.as_ref(),
    )
}

type ExportReachEvidence = (
    Option<Vec<crate::module_graph::ExportSearchGapPaths>>,
    Option<crate::module_graph::TestReachPaths>,
    Option<rustc_hash::FxHashMap<String, FxHashSet<String>>>,
);

fn brief_weakening_signals(
    root: &std::path::Path,
    output: &fallow_output::runtime_output::AuditProgrammaticOutput<
        crate::duplication::EngineCloneMetadata,
    >,
    config: &fallow_config::ResolvedConfig,
    changed_files: &FxHashSet<std::path::PathBuf>,
) -> Vec<fallow_output::WeakeningSignal> {
    weakening::brief_signals(
        &output.diff_risk,
        security_scan::compute_security_step_signals(root, &output.base_ref, changed_files).signals,
        weakening::trusted_file_signals(weakening::TrustedScan {
            root,
            base_ref: &output.base_ref,
            config: Some(config),
            changed_files,
            lost_proof_rule: output.diff_risk.lost_proof_rule.as_ref(),
        }),
    )
}

fn brief_contract_deltas(
    config: &fallow_config::ResolvedConfig,
    base_ref: &str,
    graph: &crate::module_graph::RetainedModuleGraph,
    changed_files: &FxHashSet<std::path::PathBuf>,
    unresolved_imports: &[fallow_types::output_dead_code::UnresolvedImportFinding],
    diff_index: Option<&DiffIndex>,
) -> fallow_output::ContractDeltas {
    crate::programmatic::contract_deltas::compute_contract_deltas(
        crate::programmatic::contract_deltas::ContractDeltaInput {
            root: &config.root,
            base_ref,
            graph,
            changed_files,
            unresolved_imports,
            parsed_modules: None,
            diff_index,
            scope_to_diff: false,
            max_file_size_bytes: config.max_file_size_bytes,
        },
    )
}

fn export_reach_evidence(
    root: &std::path::Path,
    base_ref: &str,
    graph: Option<&crate::module_graph::RetainedModuleGraph>,
    changed_files: &FxHashSet<std::path::PathBuf>,
    exports: Option<&[crate::module_graph::ChangedExport]>,
    diff: Option<&DiffIndex>,
) -> ExportReachEvidence {
    use crate::module_graph as mg;
    let search =
        graph.and_then(|g| mg::search_gaps_for_changed_paths(g, root, changed_files, exports?));
    let test_reach = graph.and_then(|g| {
        mg::test_reach_for_changed_paths(g, root, exports?, &|path| {
            crate::test_paths::is_test_code_path_str(root, path)
        })
    });
    let base_exports = test_reach.as_ref().zip(diff).and_then(|(reach, index)| {
        brief::compute_brief_test_reach_base_exports(root, base_ref, reach, index)
    });
    (search, test_reach, base_exports)
}

fn ownership(
    head: &super::DecisionAnalysis,
    paths: &FxHashSet<String>,
    partition: Option<&crate::module_graph::PartitionOrderPaths>,
) -> Option<fallow_output::OwnershipFacts> {
    let owners = api::ownership::load_codeowners(&head.root, &head.config)
        .ok()
        .flatten()?;
    let mut files: Vec<_> = paths.iter().cloned().collect();
    files.sort_unstable();
    let affected = head
        .impact_closure
        .as_ref()
        .map_or(&[][..], |closure| closure.affected_not_shown.as_slice());
    Some(api::ownership::compute_ownership_facts(
        &owners, &files, affected, partition,
    ))
}

fn branching(
    root: &std::path::Path,
    paths: &FxHashSet<String>,
    base: fallow_output::BranchingSnapshot,
    head: fallow_output::BranchingSnapshot,
) -> fallow_output::BranchingReport {
    let restrict = |mut files: fallow_output::BranchingSnapshot| {
        files.retain(|path, _| paths.contains(path));
        files
    };
    fallow_output::BranchingReport::compare(
        &restrict(base),
        &restrict(head),
        fallow_output::DEFAULT_BRANCHING_TOLERANCE,
        &|file| crate::test_paths::is_test_path_str(root, file),
    )
}
