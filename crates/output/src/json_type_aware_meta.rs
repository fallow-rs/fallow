//! Type-aware `_meta` field and metric definitions for `--explain` and MCP JSON output.

/// Explain the semantic fields of a dead-code report.
pub fn add_type_aware_explanations(meta: &mut fallow_types::envelope::Meta) {
    add_type_aware_field_definitions(meta);
    add_type_aware_metric_definitions(meta);
}

fn add_type_aware_field_definitions(meta: &mut fallow_types::envelope::Meta) {
    meta.field_definitions.extend([
        (
            "type_aware.executed".to_owned(),
            "Whether the semantic companion executed at least one query.".to_owned(),
        ),
        (
            "type_aware.protocol_version".to_owned(),
            "Version of Fallow's backend-neutral type-aware sidecar protocol.".to_owned(),
        ),
        (
            "type_aware.backend".to_owned(),
            "Semantic backend capability identifier.".to_owned(),
        ),
        (
            "type_aware.sidecar_version".to_owned(),
            "Version of the sidecar package that executed the query; omitted when no semantic query was needed.".to_owned(),
        ),
        (
            "type_aware.backend_version".to_owned(),
            "Compiler or semantic engine version that executed the query; omitted when no semantic query was needed.".to_owned(),
        ),
        (
            "type_aware.selected_tsconfigs".to_owned(),
            "Sorted project configs selected for candidate files. The <inferred> marker denotes a TypeScript inferred project.".to_owned(),
        ),
        (
            "type_aware.warnings".to_owned(),
            "Bounded semantic warnings. Affected candidates remain findings.".to_owned(),
        ),
        (
            "type_aware.projects".to_owned(),
            "Per-project status, selection source, diagnostic count, and candidate outcomes.".to_owned(),
        ),
        (
            "type_aware.projects[].blocking_diagnostics".to_owned(),
            "Bounded sample of up to 5 structural TypeScript diagnostics (kind, optional file and line, code, message) when a project is blocked by diagnostics.".to_owned(),
        ),
        (
            "type_aware.projects[].unresolved_requests".to_owned(),
            "Bounded summary (count, causes, up to 5 sorted samples) of unresolved non-side-effect module requests in project-local files.".to_owned(),
        ),
        (
            "type_aware.queries[].input_gaps".to_owned(),
            "Unresolved types that can hide a use or a type from a query, as a count for each kind. Absent when the query has no gap. A gap changes the query status only when typeAware.unresolvedTypes is incomplete.".to_owned(),
        ),
        (
            "type_aware.candidate_decisions".to_owned(),
            "Per-candidate Fallow decision with bounded checker evidence, contract relations, owning projects, and guarded-edit eligibility.".to_owned(),
        ),
        (
            "type_aware.phase_timings_ms".to_owned(),
            "Semantic project setup, diagnostics, and batched symbol-scan durations in milliseconds.".to_owned(),
        ),
        (
            "type_aware.abstention_reasons".to_owned(),
            "Stable reason-code counts summing to unresolved_count + abstained_count.".to_owned(),
        ),
    ]);
}

fn add_type_aware_metric_definitions(meta: &mut fallow_types::envelope::Meta) {
    meta.metrics.extend([
        (
            "type_aware.protocol_version".to_owned(),
            type_aware_metric(
                "Type-aware Protocol Version",
                "Version of Fallow's backend-neutral semantic sidecar protocol.",
                "[1, infinity)",
                "must match the protocol version supported by this Fallow build",
            ),
        ),
        (
            "type_aware.candidate_count".to_owned(),
            type_aware_metric(
                "Type-aware Candidate Count",
                "Dead-code candidates sent to the semantic sidecar after normal Fallow filtering, including class members, exports, and types.",
                "[0, infinity)",
                "context only",
            ),
        ),
        (
            "type_aware.confirmed_used_count".to_owned(),
            type_aware_metric(
                "Type-aware Confirmed Used Count",
                "Candidates whose exact declaration has a checker-resolved static reference, including imports, re-exports, type references, and property or element access, and was removed from the findings.",
                "[0, candidate_count]",
                "higher means semantic analysis removed more syntactic false positives",
            ),
        ),
        (
            "type_aware.contract_preserved_count".to_owned(),
            type_aware_metric(
                "Type-aware Contract Preserved Count",
                "Candidates removed from findings because their declarations satisfy an interface, abstract member, or override contract.",
                "[0, candidate_count]",
                "higher means semantic contract evidence removed more syntactic false positives",
            ),
        ),
        (
            "type_aware.no_static_references_count".to_owned(),
            type_aware_metric(
                "Type-aware No Static References Count",
                "Candidates retained after complete analysis found no checker-resolved static references.",
                "[0, candidate_count]",
                "these remain findings; only an eligible class method can receive a guarded fix",
            ),
        ),
        (
            "type_aware.fix_eligible_count".to_owned(),
            type_aware_metric(
                "Type-aware Fix Eligible Count",
                "Class-method candidates whose complete closed-world evidence and declaration guard permit a guarded fix.",
                "[0, type_aware.no_static_references_count]",
                "higher means more retained findings can be removed safely by fallow fix",
            ),
        ),
        (
            "type_aware.unresolved_count".to_owned(),
            type_aware_metric(
                "Type-aware Unresolved Count",
                "Candidates retained because semantic analysis could not resolve the declaration, owning project, or bounded request capacity.",
                "[0, candidate_count]",
                "lower means more candidates were resolved cleanly",
            ),
        ),
        (
            "type_aware.abstained_count".to_owned(),
            type_aware_metric(
                "Type-aware Abstained Count",
                "Candidates resolved and scanned but retained without semantic proof because dynamic behavior, dispatch, declaration structure, or non-crediting evidence prevented a closed-world claim.",
                "[0, candidate_count]",
                "lower means more resolved candidates produced a conclusive semantic proof",
            ),
        ),
        (
            "type_aware.warning_count".to_owned(),
            type_aware_metric(
                "Type-aware Warning Count",
                "Bounded semantic warnings returned by the sidecar.",
                "[0, 20]",
                "zero means the selected projects produced no semantic warnings",
            ),
        ),
        (
            "type_aware.elapsed_ms".to_owned(),
            type_aware_metric(
                "Type-aware Elapsed Time",
                "Semantic pass duration reported by the sidecar in milliseconds.",
                "[0, infinity)",
                "lower is faster",
            ),
        ),
    ]);
    add_type_aware_phase_metric_definitions(meta);
    add_type_aware_project_metric_definitions(meta);
    add_type_aware_abstention_metric_definitions(meta);
}

fn add_type_aware_phase_metric_definitions(meta: &mut fallow_types::envelope::Meta) {
    meta.metrics.extend([
        (
            "type_aware.phase_timings_ms.project_setup".to_owned(),
            type_aware_metric(
                "Type-aware Project Setup Time",
                "Milliseconds spent constructing TypeScript projects and selecting snapshots.",
                "[0, elapsed_ms]",
                "lower is faster",
            ),
        ),
        (
            "type_aware.phase_timings_ms.diagnostics".to_owned(),
            type_aware_metric(
                "Type-aware Diagnostics Time",
                "Milliseconds spent collecting structural diagnostics before scanning.",
                "[0, elapsed_ms]",
                "lower is faster",
            ),
        ),
        (
            "type_aware.phase_timings_ms.symbol_scan".to_owned(),
            type_aware_metric(
                "Type-aware Symbol Scan Time",
                "Milliseconds spent on batched symbol lookup and exact declaration matching.",
                "[0, elapsed_ms]",
                "lower is faster",
            ),
        ),
    ]);
}

fn add_type_aware_project_metric_definitions(meta: &mut fallow_types::envelope::Meta) {
    meta.metrics.extend([
        (
            "type_aware.projects[].candidate_count".to_owned(),
            type_aware_metric(
                "Project Candidate Count",
                "Candidates assigned to one selected TypeScript project.",
                "[0, type_aware.candidate_count]",
                "context only",
            ),
        ),
        (
            "type_aware.projects[].confirmed_used_count".to_owned(),
            type_aware_metric(
                "Project Confirmed Used Count",
                "Project candidates confirmed as used and removed from findings.",
                "[0, project candidate_count]",
                "higher means the project supplied more exact semantic proof",
            ),
        ),
        (
            "type_aware.projects[].contract_preserved_count".to_owned(),
            type_aware_metric(
                "Project Contract Preserved Count",
                "Project candidates removed because they satisfy an inherited or implemented contract.",
                "[0, project candidate_count]",
                "higher means this project supplied more exact contract evidence",
            ),
        ),
        (
            "type_aware.projects[].no_static_references_count".to_owned(),
            type_aware_metric(
                "Project No Static References Count",
                "Project candidates retained after complete analysis found no static references.",
                "[0, project candidate_count]",
                "these remain findings unless a guarded class-member fix is eligible",
            ),
        ),
        (
            "type_aware.projects[].fix_eligible_count".to_owned(),
            type_aware_metric(
                "Project Fix Eligible Count",
                "Project class-method candidates eligible for a guarded semantic fix.",
                "[0, project no_static_references_count]",
                "higher means more retained findings have complete deletion evidence",
            ),
        ),
        (
            "type_aware.projects[].unresolved_count".to_owned(),
            type_aware_metric(
                "Project Unresolved Count",
                "Project candidates retained because declaration or owning-project resolution could not complete.",
                "[0, project candidate_count]",
                "these candidates remain findings",
            ),
        ),
        (
            "type_aware.projects[].abstained_count".to_owned(),
            type_aware_metric(
                "Project Abstained Count",
                "Project candidates resolved and scanned but retained without semantic proof.",
                "[0, project candidate_count]",
                "lower means more resolved candidates produced a conclusive semantic proof",
            ),
        ),
        (
            "type_aware.projects[].blocking_diagnostic_count".to_owned(),
            type_aware_metric(
                "Project Blocking Diagnostic Count",
                "Structural diagnostics that prevented exact semantic scanning for the project.",
                "[0, infinity)",
                "nonzero means the project is unavailable",
            ),
        ),
        (
            "type_aware.projects[].source_file_count".to_owned(),
            type_aware_metric(
                "Project Source File Count",
                "Source files loaded into the TypeScript program for this project.",
                "[1, infinity)",
                "context for project cost and scope",
            ),
        ),
    ]);
}

const UNRESOLVED_RANGE: &str = "[0, type_aware.unresolved_count]";
const ABSTAINED_RANGE: &str = "[0, type_aware.abstained_count]";
const COMBINED_RANGE: &str = "[0, type_aware.unresolved_count + type_aware.abstained_count]";

const ABSTENTION_REASON_METRICS: &[(&str, &str, &str, &str, &str)] = &[
    (
        "type_aware.abstention_reasons.no_project",
        "No-project Reason Count",
        "Candidates not contained by a selected TypeScript project.",
        UNRESOLVED_RANGE,
        "lower means project selection covered more candidates",
    ),
    (
        "type_aware.abstention_reasons.ambiguous_project",
        "Ambiguous-project Reason Count",
        "Candidates contained by multiple explicit TypeScript projects with conflicting declaration identities.",
        UNRESOLVED_RANGE,
        "zero means project ownership was unambiguous",
    ),
    (
        "type_aware.abstention_reasons.blocking_diagnostics",
        "Blocking-diagnostics Reason Count",
        "Candidates retained because structural TypeScript diagnostics blocked scanning.",
        UNRESOLVED_RANGE,
        "lower means more candidate projects were structurally safe",
    ),
    (
        "type_aware.abstention_reasons.svelte_virtual_module_exports",
        "Svelte Virtual-module Export Reason Count",
        "Candidates retained because the type checker could not resolve named Svelte virtual-module exports.",
        UNRESOLVED_RANGE,
        "zero means no candidate depended on unavailable Svelte virtual-module exports",
    ),
    (
        "type_aware.abstention_reasons.unresolved_types",
        "Unresolved-types Reason Count",
        "Candidates retained because unresolved imports (when typeAware.unresolvedTypes is incomplete) or error-typed member accesses can hide a use.",
        UNRESOLVED_RANGE,
        "zero means no retained candidate depends on unresolved imports or error-typed member accesses",
    ),
    (
        "type_aware.abstention_reasons.unknown_symbol",
        "Unknown-symbol Reason Count",
        "Candidates whose exact declaration identity could not be resolved.",
        UNRESOLVED_RANGE,
        "lower means syntactic and semantic declaration identities agree more often",
    ),
    (
        "type_aware.abstention_reasons.unsupported_syntax",
        "Unsupported-syntax Reason Count",
        "Candidates using declaration syntax unsupported by the semantic backend.",
        COMBINED_RANGE,
        "lower means the semantic backend covers more candidate syntax",
    ),
    (
        "type_aware.abstention_reasons.capacity",
        "Capacity Reason Count",
        "Candidates retained because the bounded semantic request reached capacity.",
        UNRESOLVED_RANGE,
        "zero means every requested candidate fit in the semantic batch",
    ),
    (
        "type_aware.abstention_reasons.incomplete_project_coverage",
        "Incomplete-project-coverage Reason Count",
        "Candidates retained because at least one owning or loading project was unavailable.",
        UNRESOLVED_RANGE,
        "zero means every project covering the candidates completed cleanly",
    ),
    (
        "type_aware.abstention_reasons.framework_contract_provenance",
        "Framework-contract-provenance Reason Count",
        "Candidates retained because external framework package provenance could not be verified.",
        UNRESOLVED_RANGE,
        "zero means every matching framework contract resolved to its package",
    ),
    (
        "type_aware.abstention_reasons.evidence_limit",
        "Evidence-limit Reason Count",
        "Candidates retained because semantic evidence reached the per-query limit before a crediting reference was found.",
        ABSTAINED_RANGE,
        "zero means evidence truncation did not block a decision",
    ),
    (
        "type_aware.abstention_reasons.dynamic_behavior",
        "Dynamic-behavior Reason Count",
        "Candidates retained because dynamic imports, namespace escapes, or require calls prevented a closed-world claim.",
        ABSTAINED_RANGE,
        "lower means fewer dynamic runtime patterns obstructed static proof",
    ),
    (
        "type_aware.abstention_reasons.virtual_dispatch",
        "Virtual-dispatch Reason Count",
        "Candidates retained because interface, inherited, or structural dispatch may reach the member.",
        ABSTAINED_RANGE,
        "lower means fewer members were exposed to polymorphic dispatch",
    ),
    (
        "type_aware.abstention_reasons.dynamic_member_access",
        "Dynamic-member-access Reason Count",
        "Candidates retained because computed or reflective member access may address the declaration.",
        ABSTAINED_RANGE,
        "lower means fewer computed member reads obstructed static proof",
    ),
    (
        "type_aware.abstention_reasons.decorated_declaration",
        "Decorated-declaration Reason Count",
        "Candidates retained because a decorator on the declaration or owner class may consume it at runtime.",
        ABSTAINED_RANGE,
        "zero means no candidate was blocked by decorators",
    ),
    (
        "type_aware.abstention_reasons.optional_contract",
        "Optional-contract Reason Count",
        "Candidates retained because an optional inherited or interface contract makes deletion unsafe.",
        ABSTAINED_RANGE,
        "zero means no candidate matched an optional contract",
    ),
    (
        "type_aware.abstention_reasons.accessor_pair",
        "Accessor-pair Reason Count",
        "Candidates retained because a paired getter or setter must be edited atomically.",
        ABSTAINED_RANGE,
        "zero means no candidate belonged to a paired accessor",
    ),
    (
        "type_aware.abstention_reasons.overload_set",
        "Overload-set Reason Count",
        "Candidates retained because the declaration participates in a method overload set.",
        ABSTAINED_RANGE,
        "zero means no candidate belonged to an overload set",
    ),
    (
        "type_aware.abstention_reasons.abstract_declaration",
        "Abstract-declaration Reason Count",
        "Candidates retained because the declaration itself defines an abstract contract.",
        ABSTAINED_RANGE,
        "zero means no candidate was an abstract declaration",
    ),
    (
        "type_aware.abstention_reasons.non_crediting_evidence",
        "Non-crediting-evidence Reason Count",
        "Candidates retained because checker references came only from unreachable files or re-export declarations.",
        ABSTAINED_RANGE,
        "zero means every checker reference came from a reachable consumer read",
    ),
    (
        "type_aware.abstention_reasons.other",
        "Other Reason Count",
        "Candidates retained for another semantic gap not covered by a dedicated bucket.",
        COMBINED_RANGE,
        "zero means every retained candidate mapped to a specific reason bucket",
    ),
];

fn add_type_aware_abstention_metric_definitions(meta: &mut fallow_types::envelope::Meta) {
    meta.metrics.extend(ABSTENTION_REASON_METRICS.iter().map(
        |&(key, name, description, range, interpretation)| {
            (
                key.to_owned(),
                type_aware_metric(name, description, range, interpretation),
            )
        },
    ));
}

fn type_aware_metric(
    name: &str,
    description: &str,
    range: &str,
    interpretation: &str,
) -> fallow_types::envelope::MetaMetric {
    fallow_types::envelope::MetaMetric {
        name: Some(name.to_owned()),
        description: Some(description.to_owned()),
        range: Some(range.to_owned()),
        interpretation: Some(interpretation.to_owned()),
    }
}

/// Explain exact symbol traces and impact reports.
pub fn attach_semantic_explain_meta(value: &mut serde_json::Value, explain: bool) {
    if !explain {
        return;
    }
    let Some(root) = value.as_object_mut() else {
        return;
    };
    let meta = root
        .entry("_meta")
        .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    let Some(meta) = meta.as_object_mut() else {
        return;
    };
    meta.entry("docs").or_insert_with(|| {
        serde_json::Value::String("https://fallow.tools/docs/analysis/type-aware/".to_string())
    });
    meta.entry("field_definitions").or_insert_with(|| {
        serde_json::json!({
            "semantic": "Authoritative checker-backed evidence. When present, trust semantic.identity, semantic.status, and semantic.references over the syntactic root trace fields. The proof covers only the lane named by semantic.target.namespace, so when the root trace lists a reference the proof does not, the root evidence is wider rather than stale.",
            "semantic.identity": "Compatibility identity for the selected effective TypeScript projects and semantic capabilities.",
            "semantic.status": "Whether checker-backed evidence is complete, partial, or unavailable.",
            "semantic.references": "Bounded exact TypeScript checker references for the requested module export or class member.",
            "identity": "Compatibility identity for this exact-symbol semantic impact query.",
            "status": "Whether exact-symbol impact evidence is complete, partial, or unavailable.",
            "direct_consumers": "Files that import or re-export this exact module export.",
            "affected_files": "Transitively affected project files derived from the exact consumer graph.",
            "targeted_tests": "Test entry points with a proven dependency path to the exact symbol."
        })
    });
    meta.entry("metrics").or_insert_with(|| {
        serde_json::json!({
            "semantic.total_reference_count": {
                "name": "Exact reference count",
                "description": "Checker-resolved references before evidence bounding.",
                "range": "[0, infinity)",
                "interpretation": "Zero is meaningful only when semantic.status is complete."
            },
            "total_direct_consumer_count": {
                "name": "Direct consumer count",
                "description": "Exact module consumers before evidence bounding.",
                "range": "[0, infinity)",
                "interpretation": "Higher means a wider immediate change surface."
            },
            "total_affected_file_count": {
                "name": "Affected file count",
                "description": "Transitive exact-symbol impact files before evidence bounding.",
                "range": "[0, infinity)",
                "interpretation": "Higher means a wider downstream change surface."
            },
            "total_targeted_test_count": {
                "name": "Targeted test count",
                "description": "Tests with a proven dependency path to the exact symbol.",
                "range": "[0, infinity)",
                "interpretation": "Use these tests first, then retain the normal project verification gates."
            }
        })
    });
}
