use super::*;
use fallow_types::output_dead_code::UnusedExportFinding;
use fallow_types::results::UnusedExport;
use serde_json::json;

fn assert_meta_invariants(meta: &TypeAwareMeta) {
    assert_eq!(
        meta.candidate_count,
        meta.confirmed_used_count
            + meta.contract_preserved_count
            + meta.no_static_references_count
            + meta.unresolved_count
            + meta.abstained_count,
        "global partition invariant violated"
    );
    assert!(
        meta.fix_eligible_count <= meta.no_static_references_count,
        "global fix_eligible_count exceeds no_static_references_count"
    );
    assert_eq!(
        meta.abstention_reasons.total(),
        meta.unresolved_count + meta.abstained_count,
        "abstention_reasons sum must equal unresolved_count + abstained_count"
    );
    for project in &meta.projects {
        assert_eq!(
            project.candidate_count,
            project.confirmed_used_count
                + project.contract_preserved_count
                + project.no_static_references_count
                + project.unresolved_count
                + project.abstained_count,
            "project {} partition invariant violated",
            project.config
        );
        assert!(
            project.fix_eligible_count <= project.no_static_references_count,
            "project {} fix_eligible_count exceeds no_static_references_count",
            project.config
        );
    }
}

fn project_wire(config: &str, status: TypeAwareProjectStatus) -> SemanticProjectResponse {
    let blocking = status == TypeAwareProjectStatus::Unavailable;
    SemanticProjectResponse {
        config: config.to_string(),
        effective_config_hash: format!("sha256:{config}"),
        source: TypeAwareProjectSource::Explicit,
        status,
        reason_code: blocking.then_some(SemanticGapReason::BlockingDiagnostics),
        blocking_diagnostic_count: usize::from(blocking),
        blocking_diagnostics: Vec::new(),
        source_file_count: 4,
        program_reused: true,
        program_reused_from_previous_snapshot: None,
        snapshot_revision: None,
        invalidation_kind: None,
    }
}

fn export_finding(root: &Path, file: &str, name: &str, line: u32) -> UnusedExportFinding {
    UnusedExportFinding::with_actions(UnusedExport {
        path: root.join(file),
        export_name: name.to_string(),
        is_type_only: false,
        line,
        col: 0,
        span_start: 0,
        is_re_export: false,
        deprecated: false,
        deprecated_reason: None,
    })
}

fn export_symbol(file: &str, name: &str, line: u32) -> SemanticSymbol {
    SemanticSymbol {
        path: PathBuf::from(file),
        namespace: SemanticNamespace::Value,
        declaration_kind: "export".to_string(),
        exported_name: name.to_string(),
        local_name: name.to_string(),
        owner: None,
        line,
        col: 0,
    }
}

fn base_decision(
    kind: SemanticCandidateDecisionKind,
    reason_code: Option<SemanticGapReason>,
    total_evidence_count: usize,
) -> SemanticCandidateDecision {
    SemanticCandidateDecision {
        query_id: 0,
        subject: export_symbol("src/lib.ts", "fnA", 1),
        decision: kind,
        status: SemanticCompleteness::Partial,
        owning_projects: vec!["tsconfig.json".to_string()],
        evidence: Vec::new(),
        contract: None,
        framework_contract: None,
        closed_world_eligible: false,
        edit_guard: None,
        edit_blockers: Vec::new(),
        reason_code,
        explanation: "test".to_string(),
        actions: Vec::new(),
        total_evidence_count,
        truncated: false,
        omissions: Vec::new(),
    }
}

const ALL_GAP_REASON_CASES: &[(
    SemanticCandidateDecisionKind,
    Option<SemanticGapReason>,
    usize,
)] = &[
    (
        SemanticCandidateDecisionKind::RetainedUnresolved,
        Some(SemanticGapReason::NoProject),
        0,
    ),
    (
        SemanticCandidateDecisionKind::RetainedUnresolved,
        Some(SemanticGapReason::AmbiguousProject),
        0,
    ),
    (
        SemanticCandidateDecisionKind::RetainedUnresolved,
        Some(SemanticGapReason::BlockingDiagnostics),
        0,
    ),
    (
        SemanticCandidateDecisionKind::RetainedUnresolved,
        Some(SemanticGapReason::SvelteVirtualModuleExports),
        0,
    ),
    (
        SemanticCandidateDecisionKind::RetainedUnresolved,
        Some(SemanticGapReason::UnknownSymbol),
        0,
    ),
    (
        SemanticCandidateDecisionKind::RetainedUnresolved,
        Some(SemanticGapReason::UnsupportedSyntax),
        0,
    ),
    (
        SemanticCandidateDecisionKind::RetainedUnresolved,
        Some(SemanticGapReason::Capacity),
        0,
    ),
    (
        SemanticCandidateDecisionKind::RetainedUnresolved,
        Some(SemanticGapReason::IncompleteProjectCoverage),
        0,
    ),
    (
        SemanticCandidateDecisionKind::RetainedUnresolved,
        Some(SemanticGapReason::FrameworkContractProvenance),
        0,
    ),
    (
        SemanticCandidateDecisionKind::RetainedAbstained,
        Some(SemanticGapReason::EvidenceLimit),
        0,
    ),
    (
        SemanticCandidateDecisionKind::RetainedAbstained,
        Some(SemanticGapReason::DynamicBehavior),
        0,
    ),
    (
        SemanticCandidateDecisionKind::RetainedAbstained,
        Some(SemanticGapReason::VirtualDispatch),
        0,
    ),
    (
        SemanticCandidateDecisionKind::RetainedAbstained,
        Some(SemanticGapReason::DynamicMemberAccess),
        0,
    ),
    (
        SemanticCandidateDecisionKind::RetainedAbstained,
        Some(SemanticGapReason::DecoratedDeclaration),
        0,
    ),
    (
        SemanticCandidateDecisionKind::RetainedAbstained,
        Some(SemanticGapReason::OptionalContract),
        0,
    ),
    (
        SemanticCandidateDecisionKind::RetainedAbstained,
        Some(SemanticGapReason::AccessorPair),
        0,
    ),
    (
        SemanticCandidateDecisionKind::RetainedAbstained,
        Some(SemanticGapReason::OverloadSet),
        0,
    ),
    (
        SemanticCandidateDecisionKind::RetainedAbstained,
        Some(SemanticGapReason::AbstractDeclaration),
        0,
    ),
    (SemanticCandidateDecisionKind::RetainedAbstained, None, 2),
    (
        SemanticCandidateDecisionKind::RetainedUnresolved,
        Some(SemanticGapReason::UnknownEntryPoint),
        0,
    ),
    (
        SemanticCandidateDecisionKind::RetainedUnresolved,
        Some(SemanticGapReason::NoApiEntryPoint),
        0,
    ),
    (
        SemanticCandidateDecisionKind::RetainedAbstained,
        Some(SemanticGapReason::AttachedComment),
        0,
    ),
    (SemanticCandidateDecisionKind::RetainedUnresolved, None, 0),
];

#[test]
fn every_gap_reason_and_none_case_maps_to_exact_abstention_bucket() {
    let mut stats = CandidateDecisionStats::default();
    let mut removed = BTreeSet::new();
    for (index, &(kind, reason, total_evidence)) in ALL_GAP_REASON_CASES.iter().enumerate() {
        let decision = base_decision(kind, reason, total_evidence);
        record_candidate_decision(&decision, index, &mut removed, &mut stats);
    }

    assert!(removed.is_empty());
    let expected = TypeAwareAbstentionCounts {
        no_project: 1,
        ambiguous_project: 1,
        blocking_diagnostics: 1,
        svelte_virtual_module_exports: 1,
        unknown_symbol: 1,
        unsupported_syntax: 1,
        capacity: 1,
        incomplete_project_coverage: 1,
        framework_contract_provenance: 1,
        evidence_limit: 1,
        dynamic_behavior: 1,
        virtual_dispatch: 1,
        dynamic_member_access: 1,
        decorated_declaration: 1,
        optional_contract: 1,
        accessor_pair: 1,
        overload_set: 1,
        abstract_declaration: 1,
        non_crediting_evidence: 1,
        other: 4,
    };
    assert_eq!(stats.abstention_reasons, expected);
    assert_eq!(
        stats.abstention_reasons.total(),
        stats.unresolved + stats.abstained
    );
    assert_eq!(stats.abstention_reasons.total(), ALL_GAP_REASON_CASES.len());
}

fn confirmed_used_wire_result(
    query_id: usize,
    symbol: &SemanticSymbol,
    evidence_path: &str,
    total_evidence_count: usize,
    projects: &[&str],
) -> SemanticQueryResponse {
    let owning_projects: Vec<String> = projects.iter().map(|&p| p.to_string()).collect();
    SemanticQueryResponse {
        query_id,
        operation: SemanticOperation::SymbolUse,
        assertion: "confirmed-used".to_string(),
        status: SemanticCompleteness::Complete,
        reason_code: None,
        actions: Vec::new(),
        evidence: vec![json!({
            "path": evidence_path,
            "line": 2,
            "col": 12,
            "role": "call",
            "source": "checker",
            "namespace": "value",
            "via": []
        })],
        total_evidence_count,
        truncated: total_evidence_count > 1,
        omissions: Vec::new(),
        projects: Some(owning_projects.clone()),
        failed_projects: Vec::new(),
        data: json!({
            "symbol": symbol,
            "selected_project": owning_projects[0],
            "owning_projects": owning_projects,
            "total_reference_count": total_evidence_count,
            "contract_relations": [],
            "framework_contract_relations": [],
            "closed_world_eligible": false,
            "edit_guard": { "start": 0, "end": 1, "declaration_sha256": "unused" },
            "edit_blockers": []
        }),
    }
}

fn unavailable_wire_result(
    query_id: usize,
    reason: SemanticGapReason,
    projects: Vec<String>,
) -> SemanticQueryResponse {
    SemanticQueryResponse {
        query_id,
        operation: SemanticOperation::SymbolUse,
        assertion: "no-confirmed-use".to_string(),
        status: SemanticCompleteness::Unavailable,
        reason_code: Some(reason),
        actions: vec!["Fix project setup.".to_string()],
        evidence: Vec::new(),
        total_evidence_count: 0,
        truncated: false,
        omissions: vec![SemanticOmission {
            reason_code: reason,
            count: 1,
        }],
        projects: Some(projects),
        failed_projects: Vec::new(),
        data: json!({}),
    }
}

fn build_mixed_reconciliation_fixture(
    root: &Path,
) -> (
    AnalysisResults,
    SemanticRequest,
    BTreeMap<usize, QueryTarget>,
    SemanticResponse,
) {
    let results = AnalysisResults {
        semantic_reachable_files: std::iter::once(root.join("src/entry.ts")).collect(),
        unused_exports: vec![
            export_finding(root, "src/lib.ts", "testOnlyRef", 1),
            export_finding(root, "src/shared.ts", "sharedUsed", 2),
            export_finding(root, "src/broken.ts", "brokenSym", 3),
            export_finding(root, "src/orphan.ts", "orphanSym", 4),
        ],
        ..AnalysisResults::default()
    };
    let syms = [
        export_symbol("src/lib.ts", "testOnlyRef", 1),
        export_symbol("src/shared.ts", "sharedUsed", 2),
        export_symbol("src/broken.ts", "brokenSym", 3),
        export_symbol("src/orphan.ts", "orphanSym", 4),
    ];
    let queries = syms
        .iter()
        .enumerate()
        .map(|(id, symbol)| SemanticQuery::SymbolUse {
            id,
            symbol: symbol.clone(),
            framework_contracts: Vec::new(),
        })
        .collect();
    let targets = BTreeMap::from_iter((0..4).map(|i| (i, QueryTarget::UnusedExport(i))));
    let selected_tsconfigs = vec![
        "tsconfig.a.json".to_string(),
        "tsconfig.b.json".to_string(),
        "tsconfig.broken.json".to_string(),
    ];
    let request = SemanticRequest {
        protocol_version: PROTOCOL_VERSION,
        operation: OPERATION,
        root: root.to_string_lossy().into_owned(),
        projects: selected_tsconfigs.clone(),
        evidence_limit: EVIDENCE_LIMIT,
        scope_files: None,
        queries,
    };
    let response = SemanticResponse {
        protocol_version: PROTOCOL_VERSION,
        operation: OPERATION.to_string(),
        sidecar_version: env!("CARGO_PKG_VERSION").to_string(),
        backend: BACKEND_FAMILY.to_string(),
        backend_version: BACKEND_VERSION.to_string(),
        selected_tsconfigs,
        projects: vec![
            project_wire("tsconfig.a.json", TypeAwareProjectStatus::Complete),
            project_wire("tsconfig.b.json", TypeAwareProjectStatus::Complete),
            project_wire("tsconfig.broken.json", TypeAwareProjectStatus::Unavailable),
        ],
        results: vec![
            confirmed_used_wire_result(0, &syms[0], "src/lib.test.ts", 2, &["tsconfig.a.json"]),
            confirmed_used_wire_result(
                1,
                &syms[1],
                "src/entry.ts",
                1,
                &["tsconfig.a.json", "tsconfig.b.json"],
            ),
            unavailable_wire_result(
                2,
                SemanticGapReason::BlockingDiagnostics,
                vec!["tsconfig.broken.json".to_string()],
            ),
            unavailable_wire_result(3, SemanticGapReason::NoProject, Vec::new()),
        ],
        phase_timings_ms: SemanticPhaseTimings {
            project_setup: 1,
            diagnostics: 1,
            semantic_queries: 1,
        },
        warnings: Vec::new(),
        elapsed_ms: 3,
    };
    (results, request, targets, response)
}

#[test]
fn non_crediting_evidence_local_capacity_overlapping_owners_and_unavailable_reconcile_cleanly() {
    let root = std::env::temp_dir().join("fallow-accounting-6171");
    let (mut results, request, targets, response) = build_mixed_reconciliation_fixture(&root);

    validate_response(&request, &response).expect("wire v19 response validates");
    let outcome = apply_dead_code_response(
        &root,
        &mut results,
        DeadCodeReconciliation {
            request: &request,
            targets: &targets,
            capacity: LocalCapacity {
                unrequested_symbol_count: 2,
            },
        },
        response,
        vec![SemanticCapability::SymbolUse],
    )
    .expect("reconcile succeeds");

    let meta = &outcome.type_aware.meta;
    assert_meta_invariants(meta);
    assert_eq!(
        (
            meta.candidate_count,
            meta.confirmed_used_count,
            meta.abstained_count,
            meta.unresolved_count,
        ),
        (6, 1, 1, 4)
    );
    assert_eq!(
        (
            meta.abstention_reasons.non_crediting_evidence,
            meta.abstention_reasons.blocking_diagnostics,
            meta.abstention_reasons.no_project,
            meta.abstention_reasons.capacity,
        ),
        (1, 1, 1, 2)
    );

    let by_config = |cfg: &str| {
        meta.projects
            .iter()
            .find(|p| p.config == cfg)
            .expect("expected project")
    };
    let project_a = by_config("tsconfig.a.json");
    assert_eq!(project_a.status, TypeAwareProjectStatus::Complete);
    assert_eq!(
        (
            project_a.candidate_count,
            project_a.confirmed_used_count,
            project_a.abstained_count,
            project_a.unresolved_count,
        ),
        (2, 1, 1, 0)
    );
    let project_b = by_config("tsconfig.b.json");
    assert_eq!(project_b.status, TypeAwareProjectStatus::Complete);
    assert_eq!(
        (project_b.candidate_count, project_b.confirmed_used_count),
        (1, 1)
    );
    let project_broken = by_config("tsconfig.broken.json");
    assert_eq!(project_broken.status, TypeAwareProjectStatus::Unavailable);
    assert_eq!(
        (
            project_broken.candidate_count,
            project_broken.unresolved_count,
            project_broken.abstained_count,
        ),
        (1, 1, 0)
    );
}

#[test]
fn merge_type_aware_meta_sums_all_abstention_reason_buckets() {
    let mut base = TypeAwareMeta {
        candidate_count: 2,
        unresolved_count: 1,
        abstained_count: 1,
        abstention_reasons: TypeAwareAbstentionCounts {
            ambiguous_project: 1,
            non_crediting_evidence: 1,
            ..TypeAwareAbstentionCounts::default()
        },
        ..TypeAwareMeta::default()
    };
    let overlay = TypeAwareMeta {
        candidate_count: 3,
        unresolved_count: 2,
        abstained_count: 1,
        abstention_reasons: TypeAwareAbstentionCounts {
            ambiguous_project: 1,
            capacity: 1,
            decorated_declaration: 1,
            ..TypeAwareAbstentionCounts::default()
        },
        ..TypeAwareMeta::default()
    };

    merge_type_aware_meta(&mut base, overlay);

    assert_eq!(base.candidate_count, 5);
    assert_eq!(base.unresolved_count, 3);
    assert_eq!(base.abstained_count, 2);
    assert_eq!(base.abstention_reasons.ambiguous_project, 2);
    assert_eq!(base.abstention_reasons.capacity, 1);
    assert_eq!(base.abstention_reasons.non_crediting_evidence, 1);
    assert_eq!(base.abstention_reasons.decorated_declaration, 1);
    assert_eq!(
        base.abstention_reasons.total(),
        base.unresolved_count + base.abstained_count
    );
}

#[test]
fn merge_type_aware_meta_preserves_overlay_projects_and_blocking_diagnostics() {
    use fallow_types::envelope::{TypeAwareBlockingDiagnostic, TypeAwareBlockingDiagnosticKind};

    let sample = TypeAwareBlockingDiagnostic {
        kind: TypeAwareBlockingDiagnosticKind::Bind,
        file: Some("src/options.d.ts".to_string()),
        line: Some(2),
        code: 2300,
        message: "Duplicate identifier 'Options'.".to_string(),
    };
    let mut base = TypeAwareMeta {
        projects: vec![TypeAwareProjectMeta {
            config: "packages/a/tsconfig.json".to_string(),
            status: TypeAwareProjectStatus::Complete,
            reason_code: None,
            candidate_count: 3,
            blocking_diagnostic_count: 0,
            blocking_diagnostics: Vec::new(),
            ..TypeAwareProjectMeta::default()
        }],
        ..TypeAwareMeta::default()
    };
    let overlay = TypeAwareMeta {
        projects: vec![
            TypeAwareProjectMeta {
                config: "packages/a/tsconfig.json".to_string(),
                status: TypeAwareProjectStatus::Unavailable,
                reason_code: Some(SemanticGapReason::BlockingDiagnostics),
                blocking_diagnostic_count: 2,
                blocking_diagnostics: vec![sample.clone()],
                ..TypeAwareProjectMeta::default()
            },
            TypeAwareProjectMeta {
                config: "packages/b/tsconfig.json".to_string(),
                status: TypeAwareProjectStatus::Unavailable,
                reason_code: Some(SemanticGapReason::BlockingDiagnostics),
                blocking_diagnostic_count: 1,
                blocking_diagnostics: vec![sample.clone()],
                ..TypeAwareProjectMeta::default()
            },
        ],
        ..TypeAwareMeta::default()
    };

    merge_type_aware_meta(&mut base, overlay);

    assert_eq!(base.projects.len(), 2);
    assert_eq!(base.projects[0].config, "packages/a/tsconfig.json");
    assert_eq!(base.projects[0].status, TypeAwareProjectStatus::Unavailable);
    assert_eq!(
        base.projects[0].reason_code,
        Some(SemanticGapReason::BlockingDiagnostics)
    );
    assert_eq!(base.projects[0].candidate_count, 3);
    assert_eq!(base.projects[0].blocking_diagnostic_count, 2);
    assert_eq!(base.projects[0].blocking_diagnostics, vec![sample.clone()]);
    assert_eq!(base.projects[1].config, "packages/b/tsconfig.json");
    assert_eq!(base.projects[1].blocking_diagnostics, vec![sample.clone()]);

    // Reverse order: blocked base + complete overlay keeps blocked state and sample.
    let mut blocked_base = TypeAwareMeta {
        projects: vec![TypeAwareProjectMeta {
            config: "packages/a/tsconfig.json".to_string(),
            status: TypeAwareProjectStatus::Unavailable,
            reason_code: Some(SemanticGapReason::BlockingDiagnostics),
            candidate_count: 1,
            blocking_diagnostic_count: 2,
            blocking_diagnostics: vec![sample.clone()],
            ..TypeAwareProjectMeta::default()
        }],
        ..TypeAwareMeta::default()
    };
    let complete_overlay = TypeAwareMeta {
        projects: vec![TypeAwareProjectMeta {
            config: "packages/a/tsconfig.json".to_string(),
            status: TypeAwareProjectStatus::Complete,
            reason_code: None,
            blocking_diagnostic_count: 0,
            blocking_diagnostics: Vec::new(),
            ..TypeAwareProjectMeta::default()
        }],
        ..TypeAwareMeta::default()
    };
    merge_type_aware_meta(&mut blocked_base, complete_overlay);
    assert_eq!(
        blocked_base.projects[0].status,
        TypeAwareProjectStatus::Unavailable
    );
    assert_eq!(
        blocked_base.projects[0].reason_code,
        Some(SemanticGapReason::BlockingDiagnostics)
    );
    assert_eq!(blocked_base.projects[0].blocking_diagnostic_count, 2);
    assert_eq!(blocked_base.projects[0].blocking_diagnostics, vec![sample]);
}

fn symbol_use_validation_response(
    projects: Option<Vec<String>>,
    failed_projects: Vec<String>,
) -> SemanticResponse {
    let partial = !failed_projects.is_empty();
    SemanticResponse {
        protocol_version: PROTOCOL_VERSION,
        operation: OPERATION.to_string(),
        sidecar_version: env!("CARGO_PKG_VERSION").to_string(),
        backend: BACKEND_FAMILY.to_string(),
        backend_version: BACKEND_VERSION.to_string(),
        selected_tsconfigs: vec!["tsconfig.a.json".to_string(), "tsconfig.b.json".to_string()],
        projects: vec![
            project_wire("tsconfig.a.json", TypeAwareProjectStatus::Complete),
            project_wire("tsconfig.b.json", TypeAwareProjectStatus::Complete),
        ],
        results: vec![SemanticQueryResponse {
            query_id: 0,
            operation: SemanticOperation::SymbolUse,
            assertion: if partial {
                "no-confirmed-use"
            } else {
                "confirmed-no-static-references"
            }
            .to_string(),
            status: if partial {
                SemanticCompleteness::Partial
            } else {
                SemanticCompleteness::Complete
            },
            reason_code: partial.then_some(SemanticGapReason::UnknownSymbol),
            actions: if partial {
                vec!["Refresh syntactic findings.".to_string()]
            } else {
                Vec::new()
            },
            evidence: Vec::new(),
            total_evidence_count: 0,
            truncated: false,
            omissions: if partial {
                vec![SemanticOmission {
                    reason_code: SemanticGapReason::UnknownSymbol,
                    count: 1,
                }]
            } else {
                Vec::new()
            },
            projects,
            failed_projects,
            data: json!({}),
        }],
        phase_timings_ms: SemanticPhaseTimings {
            project_setup: 0,
            diagnostics: 0,
            semantic_queries: 0,
        },
        warnings: Vec::new(),
        elapsed_ms: 0,
    }
}

#[test]
fn validate_response_rejects_malformed_symbol_use_projects() {
    let strings = |items: &[&str]| {
        items
            .iter()
            .map(|&item| item.to_string())
            .collect::<Vec<_>>()
    };
    let request = SemanticRequest {
        protocol_version: PROTOCOL_VERSION,
        operation: OPERATION,
        root: ".".to_string(),
        projects: strings(&["tsconfig.a.json", "tsconfig.b.json"]),
        evidence_limit: EVIDENCE_LIMIT,
        scope_files: None,
        queries: vec![SemanticQuery::SymbolUse {
            id: 0,
            symbol: export_symbol("src/a.ts", "a", 1),
            framework_contracts: Vec::new(),
        }],
    };
    let valid = symbol_use_validation_response(
        Some(strings(&["tsconfig.a.json", "tsconfig.b.json"])),
        strings(&["tsconfig.b.json"]),
    );
    assert!(validate_response(&request, &valid).is_ok());

    let invalid_cases = [
        (None, vec![]),
        (
            Some(strings(&["tsconfig.b.json", "tsconfig.a.json"])),
            vec![],
        ),
        (
            Some(strings(&["tsconfig.a.json", "tsconfig.a.json"])),
            vec![],
        ),
        (Some(strings(&["tsconfig.unknown.json"])), vec![]),
        (
            Some(strings(&["tsconfig.a.json", "tsconfig.b.json"])),
            strings(&["tsconfig.b.json", "tsconfig.a.json"]),
        ),
        (
            Some(strings(&["tsconfig.a.json", "tsconfig.b.json"])),
            strings(&["tsconfig.a.json", "tsconfig.a.json"]),
        ),
        (
            Some(strings(&["tsconfig.a.json"])),
            strings(&["tsconfig.b.json"]),
        ),
    ];
    for (projects, failed_projects) in invalid_cases {
        let response = symbol_use_validation_response(projects, failed_projects);
        assert!(validate_response(&request, &response).is_err());
    }

    let trace_request = SemanticRequest {
        protocol_version: PROTOCOL_VERSION,
        operation: OPERATION,
        root: ".".to_string(),
        projects: strings(&["tsconfig.a.json"]),
        evidence_limit: EVIDENCE_LIMIT,
        scope_files: None,
        queries: vec![SemanticQuery::SymbolTrace {
            id: 0,
            symbol: export_symbol("src/a.ts", "a", 1),
        }],
    };
    let mut trace_response = symbol_use_validation_response(None, strings(&["tsconfig.a.json"]));
    trace_response.results[0].operation = SemanticOperation::SymbolTrace;
    assert!(validate_response(&trace_request, &trace_response).is_err());
}

#[test]
fn legacy_seven_key_abstention_counts_deserialize_with_additive_defaults() {
    let legacy = json!({
        "no_project": 1,
        "ambiguous_project": 2,
        "blocking_diagnostics": 3,
        "svelte_virtual_module_exports": 4,
        "unknown_symbol": 5,
        "unsupported_syntax": 6,
        "capacity": 7
    });
    let counts: TypeAwareAbstentionCounts =
        serde_json::from_value(legacy).expect("legacy 7-key abstention_reasons must deserialize");
    assert_eq!(counts.no_project, 1);
    assert_eq!(counts.ambiguous_project, 2);
    assert_eq!(counts.capacity, 7);
    assert_eq!(counts.non_crediting_evidence, 0);
    assert_eq!(counts.other, 0);
    assert_eq!(counts.total(), 28);
}

#[test]
fn suppressed_unknown_symbol_does_not_taint_healthy_sibling_owner_of_shared_query() {
    let projects = vec![
        SemanticProjectResponse {
            config: "tsconfig.a.json".to_string(),
            effective_config_hash: "sha256:a".to_string(),
            source: TypeAwareProjectSource::Explicit,
            status: TypeAwareProjectStatus::Unavailable,
            reason_code: Some(SemanticGapReason::UnknownSymbol),
            blocking_diagnostic_count: 0,
            blocking_diagnostics: Vec::new(),
            source_file_count: 4,
            program_reused: true,
            program_reused_from_previous_snapshot: None,
            snapshot_revision: None,
            invalidation_kind: None,
        },
        SemanticProjectResponse {
            config: "tsconfig.b.json".to_string(),
            effective_config_hash: "sha256:b".to_string(),
            source: TypeAwareProjectSource::Explicit,
            status: TypeAwareProjectStatus::Unavailable,
            reason_code: Some(SemanticGapReason::UnknownSymbol),
            blocking_diagnostic_count: 0,
            blocking_diagnostics: Vec::new(),
            source_file_count: 4,
            program_reused: true,
            program_reused_from_previous_snapshot: None,
            snapshot_revision: None,
            invalidation_kind: None,
        },
    ];
    let results = vec![
        // Unsuppressed shared query owned by [A, B], failed only in B.
        SemanticQueryResponse {
            query_id: 0,
            operation: SemanticOperation::SymbolUse,
            assertion: "no-confirmed-use".to_string(),
            status: SemanticCompleteness::Partial,
            reason_code: Some(SemanticGapReason::UnknownSymbol),
            actions: vec!["Fix B.".to_string()],
            evidence: Vec::new(),
            total_evidence_count: 0,
            truncated: false,
            omissions: vec![SemanticOmission {
                reason_code: SemanticGapReason::UnknownSymbol,
                count: 1,
            }],
            projects: Some(vec![
                "tsconfig.a.json".to_string(),
                "tsconfig.b.json".to_string(),
            ]),
            failed_projects: vec!["tsconfig.b.json".to_string()],
            data: json!({}),
        },
        // Suppressed query failed only in A.
        SemanticQueryResponse {
            query_id: 1,
            operation: SemanticOperation::SymbolUse,
            assertion: "no-confirmed-use".to_string(),
            status: SemanticCompleteness::Unavailable,
            reason_code: Some(SemanticGapReason::UnknownSymbol),
            actions: vec!["Fix A.".to_string()],
            evidence: Vec::new(),
            total_evidence_count: 0,
            truncated: false,
            omissions: vec![SemanticOmission {
                reason_code: SemanticGapReason::UnknownSymbol,
                count: 1,
            }],
            projects: Some(vec!["tsconfig.a.json".to_string()]),
            failed_projects: vec!["tsconfig.a.json".to_string()],
            data: json!({}),
        },
    ];
    let targets = BTreeMap::from([
        (0, QueryTarget::UnusedExport(0)),
        (
            1,
            QueryTarget::SuppressedCandidate {
                group_index: 0,
                candidate_index: 0,
            },
        ),
    ]);
    let mut shared_decision = base_decision(
        SemanticCandidateDecisionKind::RetainedUnresolved,
        Some(SemanticGapReason::UnknownSymbol),
        0,
    );
    shared_decision.owning_projects =
        vec!["tsconfig.a.json".to_string(), "tsconfig.b.json".to_string()];
    shared_decision.omissions = vec![SemanticOmission {
        reason_code: SemanticGapReason::UnknownSymbol,
        count: 1,
    }];

    let metas = project_metadata::build(projects, &results, &targets, &[shared_decision]);
    assert_eq!(metas[0].config, "tsconfig.a.json");
    assert_eq!(metas[0].status, TypeAwareProjectStatus::Complete);
    assert_eq!(metas[0].reason_code, None);
    assert_eq!(metas[1].config, "tsconfig.b.json");
    assert_eq!(metas[1].status, TypeAwareProjectStatus::Unavailable);
    assert_eq!(metas[1].reason_code, Some(SemanticGapReason::UnknownSymbol));
}

fn unknown_symbol_project_wire(config: &str) -> SemanticProjectResponse {
    SemanticProjectResponse {
        config: config.to_string(),
        effective_config_hash: format!("sha256:{config}"),
        source: TypeAwareProjectSource::Explicit,
        status: TypeAwareProjectStatus::Unavailable,
        reason_code: Some(SemanticGapReason::UnknownSymbol),
        blocking_diagnostic_count: 0,
        blocking_diagnostics: Vec::new(),
        source_file_count: 4,
        program_reused: true,
        program_reused_from_previous_snapshot: None,
        snapshot_revision: None,
        invalidation_kind: None,
    }
}

fn confirmed_used_failed_owner_results(root: &Path) -> AnalysisResults {
    use fallow_types::results::{
        StaleSuppression, SuppressedSemanticCandidate, SuppressedSemanticGroup, SuppressionOrigin,
    };

    AnalysisResults {
        semantic_reachable_files: std::iter::once(root.join("src/entry.ts")).collect(),
        unused_exports: vec![export_finding(root, "src/shared.ts", "liveFn", 1)],
        suppression_count: 1,
        suppressed_semantic_groups: vec![SuppressedSemanticGroup {
            stale_entry: StaleSuppression {
                path: root.join("src/other.ts"),
                line: 1,
                col: 0,
                origin: SuppressionOrigin::Comment {
                    finding_kind: Some("unused-export".to_string()),
                    reason: Some("test".to_string()),
                    is_file_level: false,
                    is_range: false,
                    kind_known: true,
                },
                missing_reason: false,
                next_line_kinds: Vec::new(),
                next_line_blank: false,
                evidence: None,
                finding_id: None,
                actions: StaleSuppression::actions_for(false),
                effective_severity: None,
            },
            candidates: vec![SuppressedSemanticCandidate::UnusedExport(UnusedExport {
                path: root.join("src/other.ts"),
                export_name: "suppressedFn".to_string(),
                is_type_only: false,
                line: 2,
                col: 0,
                span_start: 0,
                is_re_export: false,
                deprecated: false,
                deprecated_reason: None,
            })],
        }],
        ..AnalysisResults::default()
    }
}

fn confirmed_used_failed_owner_response(
    live_symbol: &SemanticSymbol,
    selected_tsconfigs: Vec<String>,
) -> SemanticResponse {
    let mut confirmed_partial = confirmed_used_wire_result(
        0,
        live_symbol,
        "src/entry.ts",
        1,
        &["tsconfig.broken.json", "tsconfig.healthy.json"],
    );
    confirmed_partial.status = SemanticCompleteness::Partial;
    confirmed_partial.reason_code = Some(SemanticGapReason::UnknownSymbol);
    confirmed_partial.actions = vec![
        "Refresh the syntactic result and retry with its exact declaration identity.".to_string(),
    ];
    confirmed_partial.omissions = vec![SemanticOmission {
        reason_code: SemanticGapReason::UnknownSymbol,
        count: 1,
    }];
    confirmed_partial.failed_projects = vec!["tsconfig.broken.json".to_string()];
    confirmed_partial.data["selected_project"] = json!("tsconfig.healthy.json");

    let mut suppressed_failed = unavailable_wire_result(
        1,
        SemanticGapReason::UnknownSymbol,
        vec!["tsconfig.healthy.json".to_string()],
    );
    suppressed_failed.failed_projects = vec!["tsconfig.healthy.json".to_string()];

    SemanticResponse {
        protocol_version: PROTOCOL_VERSION,
        operation: OPERATION.to_string(),
        sidecar_version: env!("CARGO_PKG_VERSION").to_string(),
        backend: BACKEND_FAMILY.to_string(),
        backend_version: BACKEND_VERSION.to_string(),
        selected_tsconfigs,
        projects: vec![
            unknown_symbol_project_wire("tsconfig.broken.json"),
            unknown_symbol_project_wire("tsconfig.healthy.json"),
        ],
        results: vec![confirmed_partial, suppressed_failed],
        phase_timings_ms: SemanticPhaseTimings {
            project_setup: 1,
            diagnostics: 1,
            semantic_queries: 1,
        },
        warnings: Vec::new(),
        elapsed_ms: 3,
    }
}

#[test]
fn confirmed_used_with_failed_owner_preserves_unavailable_when_suppressed_query_runs() {
    let root = std::env::temp_dir().join("fallow-owner-failed-confirmed-used-6203");
    let live_symbol = export_symbol("src/shared.ts", "liveFn", 1);
    let suppressed_symbol = export_symbol("src/other.ts", "suppressedFn", 2);
    let mut results = confirmed_used_failed_owner_results(&root);
    let selected_tsconfigs = vec![
        "tsconfig.broken.json".to_string(),
        "tsconfig.healthy.json".to_string(),
    ];
    let request = SemanticRequest {
        protocol_version: PROTOCOL_VERSION,
        operation: OPERATION,
        root: root.to_string_lossy().into_owned(),
        projects: selected_tsconfigs.clone(),
        evidence_limit: EVIDENCE_LIMIT,
        scope_files: None,
        queries: vec![
            SemanticQuery::SymbolUse {
                id: 0,
                symbol: live_symbol.clone(),
                framework_contracts: Vec::new(),
            },
            SemanticQuery::SymbolUse {
                id: 1,
                symbol: suppressed_symbol,
                framework_contracts: Vec::new(),
            },
        ],
    };
    let targets = BTreeMap::from([
        (0, QueryTarget::UnusedExport(0)),
        (
            1,
            QueryTarget::SuppressedCandidate {
                group_index: 0,
                candidate_index: 0,
            },
        ),
    ]);
    let response = confirmed_used_failed_owner_response(&live_symbol, selected_tsconfigs);

    validate_response(&request, &response).expect("wire v19 response validates");
    let outcome = apply_dead_code_response(
        &root,
        &mut results,
        DeadCodeReconciliation {
            request: &request,
            targets: &targets,
            capacity: LocalCapacity::default(),
        },
        response,
        vec![SemanticCapability::SymbolUse],
    )
    .expect("reconcile succeeds");

    assert!(results.unused_exports.is_empty());
    assert_eq!(results.suppressed_semantic_groups.len(), 1);
    let meta = &outcome.type_aware.meta;
    assert_meta_invariants(meta);
    assert_eq!(
        meta.identity.as_ref().map(|identity| identity.completeness),
        Some(SemanticCompleteness::Partial)
    );
    let broken = meta
        .projects
        .iter()
        .find(|project| project.config == "tsconfig.broken.json")
        .expect("broken project");
    assert_eq!(broken.status, TypeAwareProjectStatus::Unavailable);
    assert_eq!(broken.reason_code, Some(SemanticGapReason::UnknownSymbol));
    assert_eq!(
        (broken.candidate_count, broken.confirmed_used_count),
        (1, 1)
    );
    let healthy = meta
        .projects
        .iter()
        .find(|project| project.config == "tsconfig.healthy.json")
        .expect("healthy project");
    assert_eq!(healthy.status, TypeAwareProjectStatus::Complete);
    assert_eq!(healthy.reason_code, None);
    assert_eq!(
        (healthy.candidate_count, healthy.confirmed_used_count),
        (1, 1)
    );
}

#[test]
fn out_of_scope_contract_still_rejects_mismatched_wire_projects() {
    let root = std::env::temp_dir().join("fallow-owner-check-6171");
    let query = SemanticQuery::SymbolUse {
        id: 0,
        symbol: export_symbol("src/lib.ts", "fnA", 1),
        framework_contracts: Vec::new(),
    };
    let result = SemanticQueryResponse {
        query_id: 0,
        operation: SemanticOperation::SymbolUse,
        assertion: "contract-preserved".to_string(),
        status: SemanticCompleteness::Complete,
        reason_code: None,
        actions: Vec::new(),
        evidence: Vec::new(),
        total_evidence_count: 0,
        truncated: false,
        omissions: Vec::new(),
        projects: Some(vec!["tsconfig.b.json".to_string()]),
        failed_projects: Vec::new(),
        data: json!({
            "symbol": export_symbol("src/lib.ts", "fnA", 1),
            "selected_project": "tsconfig.a.json",
            "owning_projects": ["tsconfig.a.json"],
            "total_reference_count": 0,
            "contract_relations": [],
            "framework_contract_relations": [{
                "framework": "angular",
                "package": "@angular/core",
                "relation": "implements",
                "declaration": {
                    "path": "../../../outside/node_modules/@angular/core/index.d.ts",
                    "namespace": "value",
                    "declaration_kind": "class_method",
                    "exported_name": "fnA",
                    "local_name": "fnA",
                    "owner": "Base",
                    "line": 1,
                    "col": 0
                }
            }],
            "closed_world_eligible": false,
            "edit_guard": { "start": 0, "end": 1, "declaration_sha256": "unused" },
            "edit_blockers": []
        }),
    };
    let scope = super::super::response_path::ResponseScope::new(&root);
    let error = decode_candidate_decision(
        &root,
        &scope,
        &query,
        &result,
        false,
        &mut FxHashMap::default(),
    )
    .expect_err("mismatched projects vs owning_projects must fail before scope fallback");
    assert!(
        error
            .to_string()
            .contains("inconsistent symbol or project identity")
    );
}
