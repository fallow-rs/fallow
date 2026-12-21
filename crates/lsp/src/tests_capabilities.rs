//! Server capability and analysis-complete notification tests.

use super::*;

#[test]
fn server_capabilities_advertise_pull_diagnostics() {
    let caps = build_server_capabilities(true);
    let provider = caps.diagnostic_provider.expect(
        "diagnostic_provider must be advertised for clients that can refresh pulled diagnostics",
    );
    match provider {
        DiagnosticServerCapabilities::Options(opts) => {
            assert_eq!(opts.identifier.as_deref(), Some("fallow"));
            assert!(
                opts.inter_file_dependencies,
                "fallow diagnostics span files; clients must re-pull related files on changes"
            );
            assert!(
                !opts.workspace_diagnostics,
                "no workspace/diagnostic handler is registered"
            );
        }
        DiagnosticServerCapabilities::RegistrationOptions(_) => {
            panic!("dynamic registration not supported");
        }
    }
}

#[test]
fn server_capabilities_omit_pull_diagnostics_when_not_refreshable() {
    let caps = build_server_capabilities(false);
    assert!(caps.diagnostic_provider.is_none());
    assert!(caps.text_document_sync.is_some());
    assert!(caps.code_action_provider.is_some());
    assert!(caps.code_lens_provider.is_some());
    assert!(caps.hover_provider.is_some());
}

#[test]
fn analysis_complete_params_counts_each_boundary_rule() {
    let mut results = AnalysisResults {
        boundary_violations: vec![BoundaryViolationFinding::with_actions(BoundaryViolation {
            from_path: "/ui.ts".into(),
            to_path: "/data.ts".into(),
            from_zone: "ui".to_string(),
            to_zone: "data".to_string(),
            import_specifier: "../data".to_string(),
            line: 1,
            col: 0,
            via_path: None,
            reason: fallow_types::results::BoundaryViolationReason::DisallowedZone,
            public_files: vec![],
        })],
        boundary_coverage_violations: vec![
            crate::editor::editor_results::BoundaryCoverageViolationFinding::with_actions(
                crate::editor::editor_results::BoundaryCoverageViolation {
                    path: "/unzoned.ts".into(),
                    line: 2,
                    col: 0,
                },
            ),
        ],
        boundary_call_violations: vec![
            crate::editor::editor_results::BoundaryCallViolationFinding::with_actions(
                crate::editor::editor_results::BoundaryCallViolation {
                    path: "/domain.ts".into(),
                    line: 3,
                    col: 0,
                    zone: "domain".to_string(),
                    callee: "console.log".to_string(),
                    pattern: "console.*".to_string(),
                },
            ),
        ],
        ..AnalysisResults::default()
    };

    let params = analysis_complete_params_for_test(&results, &DuplicationReport::default());

    assert_eq!(params.boundary_violations, 1);
    assert_eq!(params.boundary_coverage_violations, 1);
    assert_eq!(params.boundary_call_violations, 1);
    assert_eq!(params.total_findings, 3);

    results.boundary_call_violations.clear();
    let params = analysis_complete_params_for_test(&results, &DuplicationReport::default());
    assert_eq!(params.boundary_violations, 1);
    assert_eq!(params.boundary_coverage_violations, 1);
    assert_eq!(params.boundary_call_violations, 0);
    assert_eq!(params.total_findings, 2);
}

#[test]
fn analysis_complete_changed_since_scope_is_additive_and_structured() {
    let results = AnalysisResults::default();
    let duplication = DuplicationReport::default();
    let legacy = analysis_complete_params_for_test(&results, &duplication);
    let legacy_json = serde_json::to_value(&legacy).expect("legacy completion serializes");
    assert!(
        legacy_json.get("changedSinceScope").is_none(),
        "omitted scope status must preserve the legacy payload"
    );
    assert!(legacy_json.get("packageBaselines").is_none());
    let _: protocol::AnalysisCompleteParams =
        serde_json::from_value(legacy_json).expect("legacy completion remains accepted");

    let packages = vec![fallow_output::PackageBaselineStatus {
        workspace_root: "packages/web".to_owned(),
        reference: "main".to_owned(),
    }];
    let package_params = protocol::analysis_complete_params(
        protocol::AnalysisCompleteInput::new(&results, &duplication)
            .with_package_baselines(&packages),
    );
    let package_json = serde_json::to_value(package_params).expect("package status serializes");
    assert_eq!(
        package_json["packageBaselines"][0]["workspace_root"],
        "packages/web"
    );
    assert_eq!(package_json["packageBaselines"][0]["reference"], "main");

    let applied_status = protocol::ChangedSinceScopeStatus {
        requested_ref: "origin/main".to_string(),
        state: protocol::ChangedSinceScopeState::Applied,
        reason: None,
    };
    let applied = protocol::analysis_complete_params_with_scope_for_test(
        &results,
        &duplication,
        Some(&applied_status),
    );
    let applied_json = serde_json::to_value(applied).expect("applied completion serializes");
    assert_eq!(
        applied_json["changedSinceScope"]["requestedRef"],
        "origin/main"
    );
    assert_eq!(applied_json["changedSinceScope"]["state"], "applied");
    assert!(applied_json["changedSinceScope"].get("reason").is_none());

    let dropped_status = protocol::ChangedSinceScopeStatus {
        requested_ref: "missing-ref".to_string(),
        state: protocol::ChangedSinceScopeState::Dropped,
        reason: Some("git ref was not found".to_string()),
    };
    let dropped = protocol::analysis_complete_params_with_scope_for_test(
        &results,
        &duplication,
        Some(&dropped_status),
    );
    let dropped_json = serde_json::to_value(dropped).expect("dropped completion serializes");
    assert_eq!(dropped_json["changedSinceScope"]["state"], "dropped");
    assert_eq!(
        dropped_json["changedSinceScope"]["reason"],
        "git ref was not found"
    );
}

#[test]
fn default_client_capabilities_do_not_support_workspace_diagnostic_refresh() {
    assert!(!client_supports_workspace_diagnostic_refresh(
        &ClientCapabilities::default()
    ));
}

#[test]
fn client_capabilities_support_workspace_diagnostic_refresh() {
    let capabilities: ClientCapabilities = serde_json::from_value(json!({
        "workspace": {
            "diagnostics": {
                "refreshSupport": true
            }
        }
    }))
    .expect("workspace.diagnostics.refreshSupport should deserialize");

    assert!(client_supports_workspace_diagnostic_refresh(&capabilities));
}

#[test]
fn default_client_capabilities_do_not_support_code_lens_refresh() {
    assert!(!client_supports_code_lens_refresh(
        &ClientCapabilities::default()
    ));
}

#[test]
fn client_capabilities_support_code_lens_refresh() {
    let capabilities: ClientCapabilities = serde_json::from_value(json!({
        "workspace": {
            "codeLens": {
                "refreshSupport": true
            }
        }
    }))
    .expect("workspace.codeLens.refreshSupport should deserialize");

    assert!(client_supports_code_lens_refresh(&capabilities));
}

#[tokio::test(flavor = "current_thread")]
async fn unadvertised_refresh_requests_are_not_sent() {
    let (service, mut socket) = initialized_backend(json!({})).await;
    let backend = service.inner();
    backend.client_pulls.store(true, Ordering::SeqCst);

    backend.spawn_code_lens_refresh();
    backend.spawn_diagnostic_refresh();
    backend
        .refresh_diagnostics()
        .await
        .expect("refresh_diagnostics ok");

    let messages = drain_client_messages(&mut socket).await;
    assert_eq!(count_method(&messages, "workspace/codeLens/refresh"), 0);
    assert_eq!(count_method(&messages, "workspace/diagnostic/refresh"), 0);
}

#[tokio::test(flavor = "current_thread")]
async fn advertised_code_lens_refresh_is_sent_independently_of_diagnostics() {
    let (service, mut socket) = initialized_backend(json!({
        "workspace": { "codeLens": { "refreshSupport": true } }
    }))
    .await;
    let backend = service.inner();
    backend.client_pulls.store(true, Ordering::SeqCst);

    backend.spawn_code_lens_refresh();
    backend.spawn_diagnostic_refresh();

    let messages = drain_client_messages(&mut socket).await;
    assert_eq!(count_method(&messages, "workspace/codeLens/refresh"), 1);
    assert_eq!(count_method(&messages, "workspace/diagnostic/refresh"), 0);
}
