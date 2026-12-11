use super::*;

fn suppressed_test_results(root: &Path) -> AnalysisResults {
    use fallow_types::extract::MemberKind;
    use fallow_types::results::{SuppressedSemanticGroup, SuppressionOrigin, UnusedMember};

    let make_stale = |line: u32| StaleSuppression {
        path: root.join("src/box.ts"),
        line,
        col: 0,
        origin: SuppressionOrigin::Comment {
            issue_kind: Some("unused-class-member".to_string()),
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
    };
    let make_member = |name: &str, line: u32| {
        SuppressedSemanticCandidate::ClassMember(UnusedMember {
            path: root.join("src/box.ts"),
            parent_name: "Box".to_string(),
            member_name: name.to_string(),
            kind: MemberKind::ClassMethod,
            line,
            col: 0,
        })
    };

    AnalysisResults {
        suppression_count: 7,
        semantic_reachable_files: [root.join("src/main.ts"), root.join("src/api.test.ts")]
            .into_iter()
            .collect(),
        semantic_test_side_files: std::iter::once(root.join("src/api.test.ts")).collect(),
        suppressed_semantic_groups: vec![
            SuppressedSemanticGroup {
                stale_entry: make_stale(1),
                candidates: vec![make_member("live", 2)],
            },
            SuppressedSemanticGroup {
                stale_entry: make_stale(5),
                candidates: vec![make_member("hook", 6)],
            },
            SuppressedSemanticGroup {
                stale_entry: make_stale(9),
                candidates: vec![make_member("dead", 10)],
            },
            SuppressedSemanticGroup {
                stale_entry: make_stale(13),
                candidates: vec![make_member("halfLive", 14), make_member("halfDead", 15)],
            },
            SuppressedSemanticGroup {
                stale_entry: make_stale(19),
                candidates: vec![make_member("unowned", 20)],
            },
            SuppressedSemanticGroup {
                stale_entry: make_stale(23),
                candidates: vec![SuppressedSemanticCandidate::TestOnlyExport {
                    path: root.join("src/api.ts"),
                    export_name: "testOnly".to_string(),
                    line: 24,
                    col: 0,
                }],
            },
            SuppressedSemanticGroup {
                stale_entry: make_stale(27),
                candidates: vec![SuppressedSemanticCandidate::TestOnlyExport {
                    path: root.join("src/api.ts"),
                    export_name: "prodUsed".to_string(),
                    line: 28,
                    col: 0,
                }],
            },
        ],
        ..AnalysisResults::default()
    }
}

struct SuppressedQueryReply<'a> {
    query_id: usize,
    status: SemanticCompleteness,
    assertion: &'a str,
    reason_code: Option<SemanticGapReason>,
    evidence_path: Option<&'a str>,
    contract: Option<serde_json::Value>,
}

fn build_suppressed_query_response(
    queries: &[SemanticQuery],
    reply: SuppressedQueryReply<'_>,
) -> SemanticQueryResponse {
    let symbol = match &queries[reply.query_id] {
        SemanticQuery::SymbolUse { symbol, .. } => symbol.clone(),
        _ => unreachable!("expected symbol-use query"),
    };
    let evidence: Vec<serde_json::Value> = reply
        .evidence_path
        .map(|p| {
            vec![serde_json::json!({
                "path": p,
                "line": 1,
                "col": 1,
                "role": "property-access",
                "source": "checker",
                "namespace": "value",
                "via": []
            })]
        })
        .unwrap_or_default();
    let contract_relations = reply.contract.into_iter().collect::<Vec<_>>();
    let data = if reply.status == SemanticCompleteness::Unavailable {
        serde_json::json!({})
    } else {
        serde_json::json!({
            "symbol": symbol,
            "selected_project": "tsconfig.json",
            "owning_projects": ["tsconfig.json"],
            "total_reference_count": evidence.len(),
            "contract_relations": contract_relations,
            "framework_contract_relations": [],
            "closed_world_eligible": reply.assertion == "confirmed-no-static-references",
            "edit_blockers": [],
            "edit_guard": {
                "start": 0,
                "end": 0,
                "declaration_sha256": "0000"
            }
        })
    };
    SemanticQueryResponse {
        query_id: reply.query_id,
        operation: SemanticOperation::SymbolUse,
        status: reply.status,
        assertion: reply.assertion.to_string(),
        reason_code: reply.reason_code,
        total_evidence_count: evidence.len(),
        truncated: false,
        evidence,
        omissions: Vec::new(),
        actions: Vec::new(),
        data,
    }
}

fn suppressed_test_semantic_response(queries: &[SemanticQuery]) -> SemanticResponse {
    let contract = serde_json::json!({
        "relation": "abstract-implementation",
        "declaration": {
            "path": "node_modules/pkg/base.d.ts",
            "namespace": "value",
            "declaration_kind": "class_method",
            "exported_name": "hook",
            "local_name": "hook",
            "owner": "Base",
            "line": 1,
            "col": 0
        },
        "optional": false
    });
    let replies = [
        SuppressedQueryReply {
            query_id: 0,
            status: SemanticCompleteness::Complete,
            assertion: "confirmed-used",
            reason_code: None,
            evidence_path: Some("src/main.ts"),
            contract: None,
        },
        SuppressedQueryReply {
            query_id: 1,
            status: SemanticCompleteness::Complete,
            assertion: "contract-preserved",
            reason_code: None,
            evidence_path: None,
            contract: Some(contract),
        },
        SuppressedQueryReply {
            query_id: 2,
            status: SemanticCompleteness::Complete,
            assertion: "confirmed-no-static-references",
            reason_code: None,
            evidence_path: None,
            contract: None,
        },
        SuppressedQueryReply {
            query_id: 3,
            status: SemanticCompleteness::Complete,
            assertion: "confirmed-used",
            reason_code: None,
            evidence_path: Some("src/main.ts"),
            contract: None,
        },
        SuppressedQueryReply {
            query_id: 4,
            status: SemanticCompleteness::Complete,
            assertion: "confirmed-no-static-references",
            reason_code: None,
            evidence_path: None,
            contract: None,
        },
        SuppressedQueryReply {
            query_id: 5,
            status: SemanticCompleteness::Unavailable,
            assertion: "unavailable",
            reason_code: Some(SemanticGapReason::NoProject),
            evidence_path: None,
            contract: None,
        },
        SuppressedQueryReply {
            query_id: 6,
            status: SemanticCompleteness::Complete,
            assertion: "confirmed-used",
            reason_code: None,
            evidence_path: Some("src/api.test.ts"),
            contract: None,
        },
        SuppressedQueryReply {
            query_id: 7,
            status: SemanticCompleteness::Complete,
            assertion: "confirmed-used",
            reason_code: None,
            evidence_path: Some("src/main.ts"),
            contract: None,
        },
    ];
    SemanticResponse {
        protocol_version: PROTOCOL_VERSION,
        operation: OPERATION.to_string(),
        sidecar_version: "3.56.0".to_string(),
        backend: "typescript-go".to_string(),
        backend_version: "7.0.2".to_string(),
        selected_tsconfigs: vec!["tsconfig.json".to_string()],
        projects: Vec::new(),
        results: replies
            .into_iter()
            .map(|r| build_suppressed_query_response(queries, r))
            .collect(),
        warnings: Vec::new(),
        elapsed_ms: 1,
        phase_timings_ms: SemanticPhaseTimings {
            project_setup: 0,
            diagnostics: 0,
            semantic_queries: 1,
        },
    }
}

#[test]
fn suppressed_groups_emit_type_aware_stale_only_when_all_refuted_without_d4_accounting() {
    use fallow_types::results::StaleSuppressionEvidence;

    let root = std::env::temp_dir().join("project");
    let mut results = suppressed_test_results(&root);
    let batch = build_dead_code_queries(&root, &results, &[], true, false, None).expect("queries");
    assert_eq!(batch.queries.len(), 8);
    let response = suppressed_test_semantic_response(&batch.queries);
    let request = SemanticRequest {
        protocol_version: PROTOCOL_VERSION,
        operation: OPERATION,
        root: root.to_string_lossy().into_owned(),
        projects: Vec::new(),
        evidence_limit: EVIDENCE_LIMIT,
        scope_files: None,
        queries: batch.queries,
    };
    let outcome = apply_dead_code_response(
        &root,
        &mut results,
        DeadCodeReconciliation {
            request: &request,
            targets: &batch.targets,
            capacity: batch.capacity,
        },
        response,
        vec![SemanticCapability::SymbolUse],
    )
    .expect("reconcile");

    let stale_lines: Vec<u32> = results.stale_suppressions.iter().map(|s| s.line).collect();
    assert_eq!(stale_lines, vec![1, 5, 27]);
    for entry in &results.stale_suppressions {
        assert_eq!(entry.evidence, Some(StaleSuppressionEvidence::TypeAware));
        assert!(entry.actions.iter().all(|a| !a.is_auto_fixable()));
    }
    assert_eq!(results.suppression_count, 4);
    assert_eq!(results.suppressed_semantic_groups.len(), 1);
    assert_eq!(results.suppressed_semantic_groups[0].stale_entry.line, 19);

    let meta = &outcome.type_aware.meta;
    assert_eq!(meta.candidate_count, 0);
    assert_eq!(meta.confirmed_used_count, 0);
    assert_eq!(meta.contract_preserved_count, 0);
    assert_eq!(meta.no_static_references_count, 0);
    assert_eq!(meta.unresolved_count, 0);
    assert_eq!(meta.abstained_count, 0);
    assert!(meta.queries.is_empty());
    assert!(meta.candidate_decisions.is_empty());
    assert_eq!(
        meta.identity.as_ref().map(|i| i.completeness),
        Some(SemanticCompleteness::Complete)
    );
}

#[test]
fn project_metadata_isolates_suppressed_queries_while_preserving_real_failures() {
    let root = std::env::temp_dir().join("project");
    let mut results = suppressed_test_results(&root);
    let batch = build_dead_code_queries(&root, &results, &[], true, false, None).expect("queries");
    let mut response = suppressed_test_semantic_response(&batch.queries);
    response.projects = vec![
        // Healthy project whose sidecar counters were inflated and status
        // flipped to `unavailable` only by suppressed queries.
        SemanticProjectResponse {
            config: "tsconfig.json".to_string(),
            effective_config_hash: "sha256:aaa".to_string(),
            source: TypeAwareProjectSource::Auto,
            status: TypeAwareProjectStatus::Unavailable,
            candidate_count: 8,
            confirmed_used_count: 3,
            contract_preserved_count: 1,
            no_static_references_count: 2,
            fix_eligible_count: 2,
            unresolved_count: 1,
            abstained_count: 1,
            reason_code: None,
            blocking_diagnostic_count: 0,
            source_file_count: 20,
            program_reused: true,
            program_reused_from_previous_snapshot: None,
            snapshot_revision: None,
            invalidation_kind: None,
        },
        // Project with genuine setup blocking diagnostics (must stay unavailable).
        SemanticProjectResponse {
            config: "tsconfig.broken.json".to_string(),
            effective_config_hash: "sha256:bbb".to_string(),
            source: TypeAwareProjectSource::Auto,
            status: TypeAwareProjectStatus::Unavailable,
            candidate_count: 3,
            confirmed_used_count: 0,
            contract_preserved_count: 0,
            no_static_references_count: 0,
            fix_eligible_count: 0,
            unresolved_count: 0,
            abstained_count: 3,
            reason_code: Some(SemanticGapReason::BlockingDiagnostics),
            blocking_diagnostic_count: 2,
            source_file_count: 5,
            program_reused: false,
            program_reused_from_previous_snapshot: None,
            snapshot_revision: None,
            invalidation_kind: None,
        },
    ];
    let request = SemanticRequest {
        protocol_version: PROTOCOL_VERSION,
        operation: OPERATION,
        root: root.to_string_lossy().into_owned(),
        projects: Vec::new(),
        evidence_limit: EVIDENCE_LIMIT,
        scope_files: None,
        queries: batch.queries,
    };
    let outcome = apply_dead_code_response(
        &root,
        &mut results,
        DeadCodeReconciliation {
            request: &request,
            targets: &batch.targets,
            capacity: batch.capacity,
        },
        response,
        vec![SemanticCapability::SymbolUse],
    )
    .expect("reconcile");

    let projects = &outcome.type_aware.meta.projects;
    assert_eq!(projects.len(), 2);
    assert_eq!(projects[0].status, TypeAwareProjectStatus::Complete);
    assert_eq!(projects[0].candidate_count, 0);
    assert_eq!(projects[0].confirmed_used_count, 0);
    assert_eq!(projects[0].contract_preserved_count, 0);
    assert_eq!(projects[0].no_static_references_count, 0);
    assert_eq!(projects[0].fix_eligible_count, 0);
    assert_eq!(projects[0].unresolved_count, 0);
    assert_eq!(projects[0].abstained_count, 0);
    assert_eq!(projects[0].reason_code, None);

    assert_eq!(projects[1].status, TypeAwareProjectStatus::Unavailable);
    assert_eq!(projects[1].blocking_diagnostic_count, 2);
    assert_eq!(
        projects[1].reason_code,
        Some(SemanticGapReason::BlockingDiagnostics)
    );
    assert_eq!(projects[1].candidate_count, 0);
    assert_eq!(projects[1].abstained_count, 0);
}

fn edit_blocked_replay_results(root: &Path) -> (AnalysisResults, usize, usize, String) {
    use fallow_types::extract::MemberKind;
    use fallow_types::output_dead_code::UnusedClassMemberFinding;
    use fallow_types::results::{SuppressedSemanticGroup, SuppressionOrigin, UnusedMember};

    std::fs::create_dir_all(root.join("src")).expect("create src");
    let source = "export class Box {\n  blockedDead(): void {}\n  live(): void {}\n}\n";
    std::fs::write(root.join("src/box.ts"), source).expect("write box.ts");
    let start = source.find("blockedDead").expect("method start");
    let end = source[start..].find('}').expect("method end") + start + 1;
    let digest = digest_hex(Sha256::digest(&source.as_bytes()[start..end]));

    let results = AnalysisResults {
        unused_class_members: vec![UnusedClassMemberFinding::with_actions(UnusedMember {
            path: root.join("src/box.ts"),
            parent_name: "Box".to_string(),
            member_name: "blockedDead".to_string(),
            kind: MemberKind::ClassMethod,
            line: 2,
            col: 2,
        })],
        semantic_reachable_files: std::iter::once(root.join("src/main.ts")).collect(),
        suppressed_semantic_groups: vec![SuppressedSemanticGroup {
            stale_entry: StaleSuppression {
                path: root.join("src/box.ts"),
                line: 3,
                col: 0,
                origin: SuppressionOrigin::Comment {
                    issue_kind: Some("unused-class-member".to_string()),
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
            candidates: vec![SuppressedSemanticCandidate::ClassMember(UnusedMember {
                path: root.join("src/box.ts"),
                parent_name: "Box".to_string(),
                member_name: "live".to_string(),
                kind: MemberKind::ClassMethod,
                line: 3,
                col: 2,
            })],
        }],
        ..AnalysisResults::default()
    };
    (results, start, end, digest)
}

fn edit_blocked_replay_response(
    queries: &[SemanticQuery],
    start: usize,
    end: usize,
    digest: &str,
) -> SemanticResponse {
    let unsuppressed_symbol = match &queries[0] {
        SemanticQuery::SymbolUse { symbol, .. } => symbol.clone(),
        _ => unreachable!("expected unsuppressed symbol-use query"),
    };
    let mut blocked_reply = build_suppressed_query_response(
        queries,
        SuppressedQueryReply {
            query_id: 0,
            status: SemanticCompleteness::Complete,
            assertion: "confirmed-no-static-references",
            reason_code: None,
            evidence_path: None,
            contract: None,
        },
    );
    blocked_reply.data = serde_json::json!({
        "symbol": unsuppressed_symbol,
        "selected_project": "tsconfig.json",
        "owning_projects": ["tsconfig.json"],
        "total_reference_count": 0,
        "contract_relations": [],
        "framework_contract_relations": [],
        "closed_world_eligible": true,
        "edit_blockers": ["out-of-scope-dynamic-behavior"],
        "edit_guard": {
            "start": start,
            "end": end,
            "declaration_sha256": digest
        }
    });
    let suppressed_reply = build_suppressed_query_response(
        queries,
        SuppressedQueryReply {
            query_id: 1,
            status: SemanticCompleteness::Complete,
            assertion: "confirmed-used",
            reason_code: None,
            evidence_path: Some("src/main.ts"),
            contract: None,
        },
    );
    SemanticResponse {
        protocol_version: PROTOCOL_VERSION,
        operation: OPERATION.to_string(),
        sidecar_version: env!("CARGO_PKG_VERSION").to_string(),
        backend: BACKEND_FAMILY.to_string(),
        backend_version: BACKEND_VERSION.to_string(),
        selected_tsconfigs: vec!["tsconfig.json".to_string()],
        projects: vec![SemanticProjectResponse {
            config: "tsconfig.json".to_string(),
            effective_config_hash: "sha256:aaa".to_string(),
            source: TypeAwareProjectSource::Auto,
            status: TypeAwareProjectStatus::Complete,
            candidate_count: 2,
            confirmed_used_count: 1,
            contract_preserved_count: 0,
            no_static_references_count: 1,
            fix_eligible_count: 0,
            unresolved_count: 0,
            abstained_count: 0,
            reason_code: None,
            blocking_diagnostic_count: 0,
            source_file_count: 2,
            program_reused: true,
            program_reused_from_previous_snapshot: None,
            snapshot_revision: None,
            invalidation_kind: None,
        }],
        results: vec![blocked_reply, suppressed_reply],
        warnings: Vec::new(),
        elapsed_ms: 1,
        phase_timings_ms: SemanticPhaseTimings {
            project_setup: 0,
            diagnostics: 0,
            semantic_queries: 1,
        },
    }
}

#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn project_metadata_replay_withholds_fix_eligible_when_edit_blockers_present() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dunce::canonicalize(dir.path()).expect("canonical root");
    let (mut results, start, end, digest) = edit_blocked_replay_results(&root);
    let batch = build_dead_code_queries(&root, &results, &[], true, false, None).expect("queries");
    assert_eq!(batch.queries.len(), 2);
    let response = edit_blocked_replay_response(&batch.queries, start, end, &digest);
    let request = SemanticRequest {
        protocol_version: PROTOCOL_VERSION,
        operation: OPERATION,
        root: root.to_string_lossy().into_owned(),
        projects: Vec::new(),
        evidence_limit: EVIDENCE_LIMIT,
        scope_files: Some(vec!["src/box.ts".to_string(), "src/main.ts".to_string()]),
        queries: batch.queries,
    };

    let outcome = apply_dead_code_response(
        &root,
        &mut results,
        DeadCodeReconciliation {
            request: &request,
            targets: &batch.targets,
            capacity: batch.capacity,
        },
        response,
        vec![SemanticCapability::SymbolUse],
    )
    .expect("reconcile");

    assert_eq!(outcome.type_aware.meta.fix_eligible_count, 0);
    assert_eq!(outcome.type_aware.meta.projects.len(), 1);
    assert_eq!(outcome.type_aware.meta.projects[0].candidate_count, 1);
    assert_eq!(
        outcome.type_aware.meta.projects[0].no_static_references_count,
        1
    );
    assert_eq!(
        outcome.type_aware.meta.projects[0].fix_eligible_count, 0,
        "replayed project metadata must not count an edit-blocked method as fix-eligible"
    );
}
