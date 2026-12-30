use fallow_engine::duplication::EngineCloneMetadata;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use fallow_config::WorkspaceDiagnostic;
use fallow_output::duplication_output::{DuplicationGrouping, DuplicationReportPayload};
use fallow_output::json_output::{DuplicationJsonOutputInput, GroupedDuplicationJsonOutputInput};
use fallow_types::duplication::DuplicationReport;

use crate::exit_codes::exit_invalid_input;
use crate::json_style::JsonStyle;
use crate::report::{emit_report_json, sink};

/// The two presentation switches the duplication JSON path carries, paired so
/// they travel as one argument through the render chain.
#[derive(Debug, Clone)]
pub(super) struct DuplicationJsonRender<'a> {
    pub(super) package_baselines: &'a [fallow_output::PackageBaselineStatus],
    /// This run's view of the loaded duplication baseline, for baseline runs.
    pub(super) baseline_staleness: Option<fallow_output::BaselineStaleness>,
    /// Every gate this run evaluated, for the envelope's `gate_outcomes`.
    pub(super) gate_outcomes: Option<fallow_output::GateOutcomes>,
    /// What became of the narrowing requests of this run, for the envelope's
    /// `request_outcomes`. The caller reads the process-wide record, so two
    /// renders of one value agree.
    pub(super) request_outcomes: Option<fallow_output::RequestOutcomes>,
    /// Attach the `_meta` explain block.
    pub(super) explain: bool,
    /// Serialize `instances[].fragment`. Off for a location-only payload.
    pub(super) include_fragments: bool,
}

pub(super) fn api_duplication_json_document(
    report: &DuplicationReport,
    root: &Path,
    elapsed: Duration,
    render: &DuplicationJsonRender<'_>,
    workspace_diagnostics: &[WorkspaceDiagnostic],
) -> Result<serde_json::Value, serde_json::Error> {
    let payload = DuplicationReportPayload::<EngineCloneMetadata>::from_report_with_fragments(
        report,
        render.include_fragments,
    );
    let next_steps = crate::report::suggestions::build_duplication_next_steps(
        &payload,
        root,
        crate::report::suggestions::setup_pointer_applicable(root),
        crate::report::suggestions::due_impact_digest(root),
    );
    let telemetry_run_id = crate::output_runtime::telemetry_analysis_run_id();
    fallow_output::json_output::duplication_with_payload_render_model(
        DuplicationJsonOutputInput {
            package_baselines: render.package_baselines.to_vec(),
            gate_outcomes: render.gate_outcomes.clone(),
            request_outcomes: render.request_outcomes.clone(),
            report,
            root,
            elapsed,
            include_fragments: render.include_fragments,
            meta: render.explain.then(fallow_output::duplication_meta),
            workspace_diagnostics: workspace_diagnostics.to_vec(),
            next_steps,
            baseline_staleness: render.baseline_staleness,
            telemetry_analysis_run_id: telemetry_run_id.as_deref(),
        },
        payload,
    )
}

/// Build the duplication payload once and write the report to the active sink.
pub(super) fn print_duplication_json(
    report: &DuplicationReport,
    root: &Path,
    elapsed: Duration,
    render: &DuplicationJsonRender<'_>,
    workspace_diagnostics: &[WorkspaceDiagnostic],
    json_style: JsonStyle,
) -> ExitCode {
    let payload = DuplicationReportPayload::<EngineCloneMetadata>::from_report_with_fragments(
        report,
        render.include_fragments,
    );
    let next_steps = crate::report::suggestions::build_duplication_next_steps(
        &payload,
        root,
        crate::report::suggestions::setup_pointer_applicable(root),
        crate::report::suggestions::due_impact_digest(root),
    );
    let telemetry_run_id = crate::output_runtime::telemetry_analysis_run_id();
    let input = DuplicationJsonOutputInput {
        package_baselines: render.package_baselines.to_vec(),
        gate_outcomes: render.gate_outcomes.clone(),
        request_outcomes: render.request_outcomes.clone(),
        report,
        root,
        elapsed,
        include_fragments: render.include_fragments,
        meta: render.explain.then(fallow_output::duplication_meta),
        workspace_diagnostics: workspace_diagnostics.to_vec(),
        next_steps,
        baseline_staleness: render.baseline_staleness,
        telemetry_analysis_run_id: telemetry_run_id.as_deref(),
    };

    if matches!(json_style, JsonStyle::Lean(_) | JsonStyle::Summary { .. })
        || crate::requests::run_incomplete()
        || crate::exit_codes::ci_gates_active()
    {
        return match fallow_output::json_output::duplication_with_payload_render_model(
            input, payload,
        ) {
            Ok(output) => emit_report_json(output, "JSON", json_style),
            Err(e) => {
                errln!("Error: failed to serialize duplication report: {e}");
                exit_invalid_input()
            }
        };
    }

    let pretty = matches!(json_style, JsonStyle::Pretty);
    match sink::write_streamed_line(|writer| {
        fallow_output::json_output::write_duplication_json_with_payload(
            writer, input, payload, pretty,
        )
    }) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            errln!("Error: failed to serialize duplication report: {e}");
            exit_invalid_input()
        }
    }
}

pub(super) fn api_grouped_duplication_json_document(
    report: &DuplicationReport,
    grouping: &DuplicationGrouping<EngineCloneMetadata>,
    root: &Path,
    elapsed: Duration,
    render: &DuplicationJsonRender<'_>,
    workspace_diagnostics: &[WorkspaceDiagnostic],
) -> Result<serde_json::Value, serde_json::Error> {
    let payload = DuplicationReportPayload::<EngineCloneMetadata>::from_report_with_fragments(
        report,
        render.include_fragments,
    );
    let next_steps = crate::report::suggestions::build_duplication_next_steps(
        &payload,
        root,
        crate::report::suggestions::setup_pointer_applicable(root),
        crate::report::suggestions::due_impact_digest(root),
    );
    let telemetry_run_id = crate::output_runtime::telemetry_analysis_run_id();
    fallow_output::json_output::grouped_duplication_with_payload_render_model(
        GroupedDuplicationJsonOutputInput {
            package_baselines: render.package_baselines.to_vec(),
            gate_outcomes: render.gate_outcomes.clone(),
            request_outcomes: render.request_outcomes.clone(),
            report,
            grouping,
            root,
            elapsed,
            include_fragments: render.include_fragments,
            meta: render.explain.then(fallow_output::duplication_meta),
            workspace_diagnostics: workspace_diagnostics.to_vec(),
            next_steps,
            baseline_staleness: render.baseline_staleness,
            telemetry_analysis_run_id: telemetry_run_id.as_deref(),
        },
        payload,
    )
}

#[cfg(test)]
mod tests {
    use fallow_output::{RequestName, RequestOutcome, RequestOutcomes};
    use fallow_types::duplication::{
        CloneFamily, CloneGroup, CloneInstance, DuplicationReport, DuplicationStats,
    };

    use super::*;

    fn sample_report(root: &Path) -> DuplicationReport {
        let group = CloneGroup {
            instances: vec![
                CloneInstance {
                    file: root.join("src/a.ts"),
                    start_line: 1,
                    end_line: 6,
                    start_col: 0,
                    end_col: 1,
                    fragment: "function parseCsvRow(line) {\n  return line.split(',');\n}"
                        .to_string(),
                    is_symlink: false,
                    added: None,
                    token_end: None,
                },
                CloneInstance {
                    file: root.join("src/b.ts"),
                    start_line: 10,
                    end_line: 15,
                    start_col: 0,
                    end_col: 1,
                    fragment: "function parseCsvRow(line) {\n  return line.split(',');\n}"
                        .to_string(),
                    is_symlink: false,
                    added: None,
                    token_end: None,
                },
            ],
            token_count: 52,
            line_count: 6,
            similarity: None,
            ..Default::default()
        };
        DuplicationReport {
            clone_groups: vec![group.clone()],
            near_clone_groups: Vec::new(),
            test_harness_profile: None,
            clone_families: vec![CloneFamily {
                files: vec![root.join("src/a.ts"), root.join("src/b.ts")],
                groups: vec![group],
                total_duplicated_lines: 6,
                total_duplicated_tokens: 52,
                suggestions: Vec::new(),
            }],
            mirrored_directories: Vec::new(),
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            stats: DuplicationStats {
                total_files: 2,
                files_with_clones: 2,
                total_lines: 40,
                duplicated_lines: 6,
                total_tokens: 200,
                duplicated_tokens: 52,
                clone_groups: 1,
                clone_families: 1,
                clone_instances: 2,
                duplication_percentage: 15.0,
                clone_groups_below_min_occurrences: 0,
                clone_groups_below_test_minimum: 0,
                clone_groups_ignored: 0,
                near_candidates_skipped: 0,
            },
        }
    }

    #[test]
    fn streamed_duplication_json_matches_dom_document_byte_for_byte() {
        // JSON file tests temporarily set the process-wide telemetry run ID.
        let _guard = crate::report::sink_test_guard();
        let root = Path::new("/project");
        let report = sample_report(root);
        let mut request_outcomes = RequestOutcomes::new();
        request_outcomes.insert(
            RequestName::ChangedSince,
            RequestOutcome::applied(RequestName::ChangedSince, "main"),
        );

        for explain in [false, true] {
            for include_fragments in [true, false] {
                for style in [JsonStyle::Compact, JsonStyle::Pretty] {
                    let render = DuplicationJsonRender {
                        package_baselines: &[],
                        baseline_staleness: None,
                        gate_outcomes: None,
                        request_outcomes: Some(request_outcomes.clone()),
                        explain,
                        include_fragments,
                    };
                    let doc = api_duplication_json_document(
                        &report,
                        root,
                        Duration::from_millis(12),
                        &render,
                        &[],
                    )
                    .expect("dom document");
                    let expected = format!("{}\n", style.serialize(&doc).expect("dom serialize"));

                    let (actual, code) = sink::capture_bytes(|| {
                        print_duplication_json(
                            &report,
                            root,
                            Duration::from_millis(12),
                            &render,
                            &[],
                            style,
                        )
                    });
                    assert_eq!(code, ExitCode::SUCCESS);
                    assert_eq!(
                        actual,
                        expected.as_bytes(),
                        "mismatch for explain={explain}, include_fragments={include_fragments}, style={style:?}"
                    );
                }
            }
        }
    }
}
