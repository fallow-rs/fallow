use super::*;
use fallow_types::output_dead_code::{
    DuplicateExportFinding, UnusedExportFinding, UnusedTypeFinding,
};
use fallow_types::results::TOTAL_FINDING_RESULT_KEYS;

fn owned_document(input: CheckJsonOutputInput<'_>) -> serde_json::Value {
    let mut output = crate::build_check_output(CheckOutputInput {
        schema_version: input.envelope.schema_version(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        elapsed: input.elapsed,
        results: input.results.clone(),
        config_fixable: input.config_fixable,
        meta: input.meta,
        workspace_diagnostics: input.workspace_diagnostics,
        next_steps: input.next_steps,
    });
    input.extras.apply(&mut output);
    let mut document = match input.envelope {
        CheckEnvelope::DeadCode => {
            crate::serialize_check_json_output(output, input.telemetry_analysis_run_id)
        }
        CheckEnvelope::Architecture => {
            crate::serialize_architecture_json_output(output, input.telemetry_analysis_run_id)
        }
    }
    .expect("owned JSON");
    strip_json_root_prefix(&mut document, input.root);
    document
}

fn every_check_finding() -> AnalysisResults {
    let fixture = include_str!("../../cli/src/report/human/check_summary_footer_fixture.json")
        .replace("\"/", "\"/project/src/");
    let mut rows: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(&fixture).expect("one row per finding family");
    for key in TOTAL_FINDING_RESULT_KEYS {
        assert!(rows.contains_key(*key), "missing fixture for {key}");
    }
    for row in rows.values_mut() {
        *row = serde_json::Value::Array(vec![row.take()]);
    }
    let mut results: AnalysisResults = serde_json::from_value(rows.into()).expect("typed findings");
    let export = results.unused_exports[0].export.clone();
    let mut ty = results.unused_types[0].export.clone();
    ty.line = export.line;
    results.unused_exports[0] = UnusedExportFinding::with_actions(export);
    results.unused_types[0] = UnusedTypeFinding::with_actions(ty);
    results.duplicate_exports[0] =
        DuplicateExportFinding::with_actions(results.duplicate_exports[0].export.clone());
    results.shared_state = Some(
        serde_json::from_value(serde_json::json!({
            "version": 1, "complete": true, "truncated": false, "globals": [],
            "imported_writes": [{
                "id": "/project/identity", "binding": "state", "operation": "assign",
                "writer": {"path": "/project/src/a.ts", "line": 1, "column": 1, "offset": 0},
                "declaration": {"path": "/project/src/b.ts", "line": 1, "column": 1, "offset": 0},
                "property": ["/project/literal"], "actions": []
            }]
        }))
        .expect("shared state"),
    );
    results.unused_load_data_keys_global_abstain = true;
    results.cascade_hidden = 2;
    results.entry_point_summary = Some(fallow_types::results::EntryPointSummary {
        total: 1,
        by_source: vec![("package exports".into(), 1)],
    });
    results
}

fn extras() -> CheckJsonExtraOutputs {
    use crate::{
        GateName, GateOutcome, GateOutcomes, GateStatus, RequestName, RequestOutcome,
        RequestOutcomes,
    };
    use fallow_types::envelope::RegressionStatus;

    let mut requests = RequestOutcomes::new();
    requests.insert(
        RequestName::SarifFile,
        RequestOutcome::not_applied(
            RequestName::SarifFile,
            "/project/file.sarif",
            "write-failed",
            "Cannot write /project/file.sarif",
        ),
    );
    let mut gates = GateOutcomes::new();
    gates.insert(
        GateName::Regression,
        GateOutcome::measured(GateStatus::Pass, true, 0.0, 0.5),
    );
    CheckJsonExtraOutputs {
        production: true,
        package_baselines: vec![crate::PackageBaselineStatus {
            workspace_root: "/project/packages/ui".into(),
            reference: "main".into(),
        }],
        request_outcomes: Some(requests),
        gate_outcomes: Some(gates),
        baseline: Some(BaselineMatch {
            entries: 3,
            matched: 1,
        }),
        baseline_deltas: Some(BaselineDeltas::default()),
        baseline_staleness: Some(
            serde_json::from_value(serde_json::json!({
                "baseline_entries": 3, "matched_entries": 1, "stale_entries": 2,
                "current_findings": 4, "change_scoped": false, "stale": true,
                "warning": "partial", "gate_trips": true, "moved_entries": 0
            }))
            .expect("baseline verdict"),
        ),
        regression: Some(RegressionResult {
            status: RegressionStatus::Skipped,
            baseline_total: None,
            current_total: None,
            delta: None,
            tolerance: None,
            tolerance_kind: None,
            exceeded: false,
            reason: Some("See /project/baseline.json".into()),
        }),
        finding_id_query: Some(crate::FindingIdQuery::new(
            vec!["dc1:unused-file:0123456789abcdef".into()],
            |_| true,
            |_| false,
            [],
            "af1:0123456789abcdef".into(),
        )),
    }
}

#[test]
fn direct_check_json_matches_the_owned_document_byte_for_byte() {
    use fallow_types::output::NextStep;
    use fallow_types::workspace::WorkspaceDiagnosticKind;

    let root = Path::new("/project");
    let results = every_check_finding();
    let diagnostic = WorkspaceDiagnostic::new(
        root,
        root.join("src/a.ts"),
        WorkspaceDiagnosticKind::SourceReadFailure {
            error: "See /project/file.ts".into(),
        },
    );
    for envelope in [CheckEnvelope::DeadCode, CheckEnvelope::Architecture] {
        for explain in [false, true] {
            let input = || CheckJsonOutputInput {
                envelope,
                results: &results,
                root,
                elapsed: Duration::from_millis(17),
                config_fixable: true,
                meta: explain.then(crate::check_meta),
                extras: extras(),
                workspace_diagnostics: vec![diagnostic.clone(), diagnostic.clone()],
                next_steps: vec![NextStep {
                    id: "trace".into(),
                    command: "fallow trace /project/src/f.ts".into(),
                    reason:
                        "See (/project/src/f.ts), https://example.org/project/a#b and x/project/c"
                            .into(),
                }],
                telemetry_analysis_run_id: Some("test-id"),
            };
            let expected = owned_document(input());
            assert_eq!(
                serialize_check_json(input()).expect("borrowed value"),
                crate::wire::into_report(expected.clone())
            );
            assert_eq!(
                expected["shared_state"]["imported_writes"][0]["property"][0],
                "/project/literal"
            );
            assert_eq!(
                expected["duplicate_exports"][0]["actions"][0]["auto_fixable"],
                true
            );
            for lean in [false, true] {
                for pretty in [false, true] {
                    let mut reference = expected.clone();
                    if lean {
                        crate::apply_lean_profile(&mut reference, None);
                    }
                    let reference = crate::wire::into_report(reference);
                    let reference = if pretty {
                        serde_json::to_string_pretty(&reference)
                    } else {
                        serde_json::to_string(&reference)
                    }
                    .expect("reference JSON");
                    let actual = render_check_json(input(), pretty, lean).expect("direct JSON");
                    assert_eq!(
                        actual, reference,
                        "{envelope:?}, explain={explain}, pretty={pretty}, lean={lean}"
                    );
                }
            }
        }
    }
}

#[test]
fn empty_check_omits_optional_arrays_and_preserves_existing_telemetry_order() {
    let results = AnalysisResults::default();
    for run_id in [None, Some("second")] {
        let input = || CheckJsonOutputInput {
            envelope: CheckEnvelope::DeadCode,
            results: &results,
            root: Path::new("/project"),
            elapsed: Duration::ZERO,
            config_fixable: false,
            extras: CheckJsonExtraOutputs::default(),
            workspace_diagnostics: Vec::new(),
            next_steps: Vec::new(),
            meta: Some(Meta {
                telemetry: Some(fallow_types::envelope::TelemetryMeta {
                    analysis_run_id: Some("first".into()),
                }),
                field_definitions: [
                    ("path".into(), r"See C:\project\src\a.ts".into()),
                    ("shared_state".into(), "/project/literal".into()),
                ]
                .into(),
                ..Default::default()
            }),
            telemetry_analysis_run_id: run_id,
        };
        let mut expected = owned_document(input());
        for lean in [false, true] {
            if lean {
                crate::apply_lean_profile(&mut expected, None);
            }
            assert_eq!(
                render_check_json(input(), false, lean).expect("direct JSON"),
                crate::wire::into_report(expected.clone()).to_string()
            );
        }
    }
}
