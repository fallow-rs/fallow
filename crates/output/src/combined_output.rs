//! Combined JSON output assembly shared by CLI and programmatic consumers.

use std::path::Path;
use std::time::Duration;

use fallow_types::envelope::{ElapsedMs, SchemaVersion, ToolVersion};
use fallow_types::output::NextStep;
use fallow_types::results::AnalysisResults;
use fallow_types::workspace::WorkspaceDiagnostic;

use crate::duplication_output::CloneMetadata;
use crate::{
    COMBINED_SCHEMA_VERSION, CombinedMeta, CombinedOutput, DUPLICATION_SCHEMA_VERSION,
    HEALTH_SCHEMA_VERSION, HealthReport, check_meta, duplication_meta,
    harmonize_dead_code_health_suppress_line_actions, health_meta, insert_section_schema_version,
    retain_reported_rules, serialize_combined_json_output, strip_root_prefix,
};
use crate::{
    CheckJsonExtraOutputs, CheckJsonPayloadInput, DuplicationReportPayload,
    serialize_check_json_payload,
};

/// Dead-code section inputs for a bare combined JSON report.
pub struct CombinedCheckJsonSection<'a> {
    /// Typed dead-code results serialized into the `check` section.
    pub results: &'a AnalysisResults,
    /// Project root; its prefix is stripped from paths inside the section.
    pub root: &'a Path,
    /// Dead-code analysis wall time, emitted as the section's `elapsed_ms`.
    pub elapsed: Duration,
    /// Whether duplicate-export findings can be auto-fixed through config;
    /// propagated onto their fix actions.
    pub config_fixable: bool,
    /// Caller-computed baseline and regression sections.
    pub extras: CheckJsonExtraOutputs,
}

/// Inputs for bare `fallow --format json` output assembly.
pub struct CombinedJsonOutputInput<'a, M: CloneMetadata> {
    /// Applied refs for exact workspace package roots.
    pub package_baselines: Vec<crate::PackageBaselineStatus>,
    /// Every gate this run evaluated, absent when it evaluated none. The
    /// programmatic route runs no CLI-layer gate and leaves this `None`.
    pub gate_outcomes: Option<crate::GateOutcomes>,
    /// Every narrowing or shaping request this run received, absent when it
    /// was asked for nothing. The programmatic route resolves no CLI flag and
    /// leaves this `None`; an entry whose `status` is not `applied` means the
    /// report is wider than what was asked for.
    pub request_outcomes: Option<crate::RequestOutcomes>,

    /// Dead-code section; `None` omits `check` from the envelope.
    pub check: Option<CombinedCheckJsonSection<'a>>,
    /// Duplication section; `None` omits `duplication` from the envelope.
    pub duplication: Option<&'a DuplicationReportPayload<M>>,
    /// Health section; `None` omits `health` from the envelope.
    pub health: Option<&'a HealthReport>,
    /// Project root; its prefix is stripped from paths in every section.
    pub root: &'a Path,
    /// Total wall time across sections, emitted as the root `elapsed_ms`.
    pub elapsed: Duration,
    /// Emit per-section explain metadata under `meta`.
    pub explain: bool,
    /// Type-aware pass metadata, merged into the check section's meta even
    /// when `explain` is off.
    pub type_aware: Option<fallow_types::envelope::TypeAwareMeta>,
    /// Type-aware metadata of the health section, emitted as
    /// `_meta.health.type_aware`. It carries the type-coupling report, also
    /// when the run has no dead-code section.
    pub health_type_aware: Option<fallow_types::envelope::TypeAwareMeta>,
    /// Workspace, source-discovery, and analysis-stage diagnostics for the
    /// run: the same list the standalone envelopes carry, emitted on the
    /// combined root and omitted when empty. The root is the only carrier, so
    /// a run that skips a section still reports them (issue #2366).
    pub workspace_diagnostics: Vec<WorkspaceDiagnostic>,
    /// Suggested follow-up commands for the consumer.
    pub next_steps: Vec<NextStep>,
    /// Analysis run id stamped into telemetry metadata when present.
    pub telemetry_analysis_run_id: Option<&'a str>,
    /// Each analysis that the run skips, with the reason. The CLI leaves it
    /// empty.
    pub skipped: Vec<crate::SkippedAnalysis>,
}

/// Stream bare combined JSON directly to `writer` without cloning analysis
/// results or building intermediate `serde_json::Value` trees.
///
/// # Errors
///
/// Returns a serde error when any typed section cannot serialize or writing
/// fails.
pub fn write_combined_json<M: CloneMetadata, W: std::io::Write>(
    writer: W,
    input: CombinedJsonOutputInput<'_, M>,
    duplication_baseline_staleness: Option<&crate::BaselineStaleness>,
    pretty: bool,
) -> Result<(), serde_json::Error> {
    crate::wire_stream::write_combined_wire_json(
        writer,
        input,
        duplication_baseline_staleness,
        pretty,
    )
}

/// Build and serialize bare combined JSON through the API output boundary.
///
/// # Errors
///
/// Returns a serde error when any typed section cannot be converted to JSON.
pub fn serialize_combined_json<M: CloneMetadata>(
    input: CombinedJsonOutputInput<'_, M>,
) -> Result<serde_json::Value, serde_json::Error> {
    combined_render_model(input).map(crate::wire::into_report)
}

/// Build the input for live renderers before the final JSON projection.
///
/// # Errors
/// Returns an error if the model cannot serialize.
pub fn combined_render_model<M: CloneMetadata>(
    input: CombinedJsonOutputInput<'_, M>,
) -> Result<serde_json::Value, serde_json::Error> {
    let mut check_results = input.check.as_ref().map(|section| section.results.clone());
    let mut health_report = input.health.cloned();
    harmonize_dead_code_health_suppress_line_actions(
        check_results.as_mut(),
        health_report.as_mut(),
    );

    let check = if let Some(section) = input.check {
        if let Some(results) = check_results.as_ref() {
            Some(serialize_combined_check_json(section, results)?)
        } else {
            None
        }
    } else {
        None
    };
    let duplication = serialize_combined_duplication_json(input.duplication, input.root)?;
    let health = serialize_combined_health_json(health_report.as_ref(), input.root)?;

    let mut meta = input.explain.then(|| {
        combined_meta_for_output(check.is_some(), duplication.is_some(), health.is_some())
    });
    if let Some(type_aware) = input.type_aware {
        let combined_meta = meta.get_or_insert(CombinedMeta {
            check: None,
            duplication: None,
            health: None,
            telemetry: None,
        });
        let check_meta = combined_meta
            .check
            .get_or_insert_with(fallow_types::envelope::Meta::default);
        check_meta.type_aware = Some(type_aware);
    }
    if let Some(type_aware) = input.health_type_aware {
        meta.get_or_insert(CombinedMeta {
            check: None,
            duplication: None,
            health: None,
            telemetry: None,
        })
        .health
        .get_or_insert_with(fallow_types::envelope::Meta::default)
        .type_aware = Some(type_aware);
    }
    if let (Some(results), Some(check_meta)) = (
        check_results.as_ref(),
        meta.as_mut().and_then(|meta| meta.check.as_mut()),
    ) {
        retain_reported_rules(check_meta, [results]);
    }

    let output = CombinedOutput {
        package_baselines: input.package_baselines,
        schema_version: SchemaVersion(COMBINED_SCHEMA_VERSION),
        version: ToolVersion(env!("CARGO_PKG_VERSION").to_string()),
        elapsed_ms: ElapsedMs(elapsed_ms_for_output(input.elapsed)),
        gate_outcomes: input.gate_outcomes,
        request_outcomes: input.request_outcomes,
        meta,
        check,
        duplication,
        health,
        workspace_diagnostics: input.workspace_diagnostics,
        next_steps: input.next_steps,
        skipped: input.skipped,
    };

    let mut value = serialize_combined_json_output(output, input.telemetry_analysis_run_id)?;
    if let Some(diagnostics) = value.get_mut("workspace_diagnostics") {
        strip_root_prefix(diagnostics, &format!("{}/", input.root.display()));
    }
    Ok(value)
}

fn serialize_combined_check_json(
    section: CombinedCheckJsonSection<'_>,
    results: &AnalysisResults,
) -> Result<serde_json::Value, serde_json::Error> {
    serialize_check_json_payload(CheckJsonPayloadInput {
        results,
        root: section.root,
        elapsed: section.elapsed,
        config_fixable: section.config_fixable,
        extras: section.extras,
        workspace_diagnostics: Vec::new(),
    })
}

/// Build a combined duplication section without adding a nested root envelope.
///
/// # Errors
///
/// Returns a serde error when the typed duplication payload cannot be
/// serialized.
pub fn serialize_combined_duplication_json<M: CloneMetadata>(
    duplication: Option<&DuplicationReportPayload<M>>,
    root: &Path,
) -> Result<Option<serde_json::Value>, serde_json::Error> {
    let Some(payload) = duplication else {
        return Ok(None);
    };
    let mut json = serde_json::to_value(payload)?;
    let root_prefix = format!("{}/", root.display());
    strip_root_prefix(&mut json, &root_prefix);
    insert_section_schema_version(&mut json, DUPLICATION_SCHEMA_VERSION);
    Ok(Some(json))
}

/// Build a combined health section without adding a nested root envelope.
///
/// # Errors
///
/// Returns a serde error when the typed health payload cannot be serialized.
pub fn serialize_combined_health_json(
    health: Option<&HealthReport>,
    root: &Path,
) -> Result<Option<serde_json::Value>, serde_json::Error> {
    let Some(report) = health else {
        return Ok(None);
    };
    let mut json = serde_json::to_value(report)?;
    let root_prefix = format!("{}/", root.display());
    strip_root_prefix(&mut json, &root_prefix);
    insert_section_schema_version(&mut json, HEALTH_SCHEMA_VERSION);
    Ok(Some(json))
}

fn elapsed_ms_for_output(elapsed: Duration) -> u64 {
    u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
}

fn combined_meta_for_output(
    include_check: bool,
    include_duplication: bool,
    include_health: bool,
) -> CombinedMeta {
    CombinedMeta {
        check: include_check.then(check_meta),
        duplication: include_duplication.then(duplication_meta),
        health: include_health.then(health_meta),
        telemetry: None,
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use crate::{
        ComplexityViolation, ExceededThreshold, FindingSeverity, HealthFinding, HealthReport,
    };
    use fallow_types::output_dead_code::UnusedExportFinding;
    use fallow_types::output_health::{HealthFindingAction, HealthFindingActionType};
    use fallow_types::results::{AnalysisResults, UnusedExport};
    use fallow_types::workspace::{WorkspaceDiagnostic, WorkspaceDiagnosticKind};

    use super::{CombinedCheckJsonSection, combined_render_model};
    type CombinedJsonOutputInput<'a> =
        super::CombinedJsonOutputInput<'a, crate::duplication_output::TestMetadata>;

    #[test]
    fn combined_json_root_contains_stable_envelope_fields() {
        let root = combined_render_model(CombinedJsonOutputInput {
            package_baselines: Vec::new(),
            gate_outcomes: None,
            request_outcomes: None,
            check: None,
            duplication: None,
            health: None,
            root: std::path::Path::new("."),
            elapsed: Duration::from_millis(42),
            explain: false,
            type_aware: None,
            health_type_aware: None,
            workspace_diagnostics: Vec::new(),
            next_steps: Vec::new(),
            telemetry_analysis_run_id: None,
            skipped: Vec::new(),
        })
        .expect("combined JSON root");

        assert_eq!(
            root.get("kind").and_then(serde_json::Value::as_str),
            Some("combined")
        );
        assert_eq!(
            root.get("elapsed_ms").and_then(serde_json::Value::as_u64),
            Some(42)
        );
        assert!(root.get("schema_version").is_some());
        assert!(root.get("version").is_some());
    }

    #[test]
    fn combined_json_harmonizes_dead_code_and_health_suppress_actions_before_serialization() {
        let root = std::path::Path::new("/project");
        let path = root.join("src/shared.ts");
        let mut results = AnalysisResults::default();
        results
            .unused_exports
            .push(UnusedExportFinding::with_actions(UnusedExport {
                path: path.clone(),
                export_name: "value".to_string(),
                is_type_only: false,
                line: 7,
                col: 0,
                span_start: 0,
                is_re_export: false,
                deprecated: false,
                deprecated_reason: None,
            }));
        let health = HealthReport {
            findings: vec![HealthFinding::new(
                ComplexityViolation {
                    path,
                    name: "expensive".to_string(),
                    line: 7,
                    col: 0,
                    cyclomatic: 22,
                    standard_cyclomatic: None,
                    cognitive: 18,
                    line_count: 40,
                    param_count: 1,
                    react_hook_count: 0,
                    react_jsx_max_depth: 0,
                    react_prop_count: 0,
                    react_hook_profile: None,
                    exceeded: ExceededThreshold::Both,
                    effective_severity: None,
                    severity: FindingSeverity::High,
                    crap: None,
                    mutation: None,
                    coverage_pct: None,
                    coverage_tier: None,
                    coverage_source: None,
                    inherited_from: None,
                    component_rollup: None,
                    contributions: Vec::new(),
                    effective_thresholds: None,
                    threshold_source: None,
                    override_comment_line: None,
                    max_file_lines: None,
                },
                vec![HealthFindingAction {
                    kind: HealthFindingActionType::SuppressLine,
                    auto_fixable: false,
                    description: "Suppress with an inline comment above the function declaration"
                        .to_string(),
                    note: None,
                    comment: Some("// fallow-ignore-next-line complexity".to_string()),
                    placement: Some("above-function-declaration".to_string()),
                    target_path: None,
                }],
                None,
            )],
            ..HealthReport::default()
        };

        let output = combined_render_model(CombinedJsonOutputInput {
            package_baselines: Vec::new(),
            gate_outcomes: None,
            request_outcomes: None,
            check: Some(CombinedCheckJsonSection {
                results: &results,
                root,
                elapsed: Duration::ZERO,
                config_fixable: false,
                extras: crate::CheckJsonExtraOutputs::default(),
            }),
            duplication: None,
            health: Some(&health),
            root,
            elapsed: Duration::ZERO,
            explain: false,
            type_aware: None,
            health_type_aware: None,
            workspace_diagnostics: Vec::new(),
            next_steps: Vec::new(),
            telemetry_analysis_run_id: None,
            skipped: Vec::new(),
        })
        .expect("combined JSON");

        assert_eq!(
            output["check"]["unused_exports"][0]["actions"][1]["comment"],
            "// fallow-ignore-next-line unused-export, complexity"
        );
        assert_eq!(
            output["health"]["findings"][0]["actions"][0]["comment"],
            "// fallow-ignore-next-line unused-export, complexity"
        );
    }

    #[test]
    fn combined_json_sections_carry_their_own_schema_version() {
        let duplication =
            crate::DuplicationReportPayload::<crate::duplication_output::TestMetadata>::from_report(
                &fallow_types::duplication::DuplicationReport::default(),
            );
        let health = HealthReport::default();
        let output = combined_render_model(CombinedJsonOutputInput {
            package_baselines: Vec::new(),
            gate_outcomes: None,
            request_outcomes: None,
            check: None,
            duplication: Some(&duplication),
            health: Some(&health),
            root: std::path::Path::new("."),
            elapsed: Duration::ZERO,
            explain: false,
            type_aware: None,
            health_type_aware: None,
            workspace_diagnostics: Vec::new(),
            next_steps: Vec::new(),
            telemetry_analysis_run_id: None,
            skipped: Vec::new(),
        })
        .expect("combined JSON");

        assert_eq!(
            output["duplication"]["schema_version"],
            crate::DUPLICATION_SCHEMA_VERSION
        );
        assert_eq!(
            output["health"]["schema_version"],
            crate::HEALTH_SCHEMA_VERSION
        );
    }

    fn combined_json_with_diagnostics(
        root: &std::path::Path,
        include_check: bool,
        workspace_diagnostics: Vec<WorkspaceDiagnostic>,
    ) -> serde_json::Value {
        let results = AnalysisResults::default();
        combined_render_model(CombinedJsonOutputInput {
            package_baselines: Vec::new(),
            gate_outcomes: None,
            request_outcomes: None,
            check: include_check.then(|| CombinedCheckJsonSection {
                results: &results,
                root,
                elapsed: Duration::ZERO,
                config_fixable: false,
                extras: crate::CheckJsonExtraOutputs::default(),
            }),
            duplication: None,
            health: None,
            root,
            elapsed: Duration::ZERO,
            explain: false,
            type_aware: None,
            health_type_aware: None,
            workspace_diagnostics,
            next_steps: Vec::new(),
            telemetry_analysis_run_id: None,
            skipped: Vec::new(),
        })
        .expect("combined JSON")
    }

    fn malformed_yaml_diagnostic(root: &std::path::Path) -> WorkspaceDiagnostic {
        WorkspaceDiagnostic::new(
            root,
            root.join("pnpm-workspace.yaml"),
            WorkspaceDiagnosticKind::MalformedPnpmWorkspaceYaml {
                error: "could not find expected ':'".to_owned(),
            },
        )
    }

    /// Issue #2366: the combined root carries the diagnostics it is given,
    /// root-relative like the standalone envelopes, and omits the array when
    /// there are none. The `check` section never grows its own copy, so the
    /// document has exactly one carrier.
    #[test]
    fn combined_root_carries_workspace_diagnostics_root_relative_or_omits_them() {
        let root = std::path::Path::new("/project");
        let output =
            combined_json_with_diagnostics(root, true, vec![malformed_yaml_diagnostic(root)]);
        assert_eq!(
            output["workspace_diagnostics"][0]["kind"],
            "malformed-pnpm-workspace-yaml"
        );
        assert_eq!(
            output["workspace_diagnostics"][0]["path"],
            "pnpm-workspace.yaml"
        );
        assert!(
            output["check"].is_object(),
            "the check section is present, so the absence check below is not vacuous: {output}"
        );
        assert!(
            output["check"].get("workspace_diagnostics").is_none(),
            "the check section is not a second carrier: {output}"
        );

        let empty = combined_json_with_diagnostics(root, true, Vec::new());
        assert!(
            empty.get("workspace_diagnostics").is_none(),
            "an empty list is omitted from the combined root: {empty}"
        );
    }

    /// Issue #2366: the carrier does not depend on which sections ran, so a
    /// combined run without a `check` section (`--skip-analyses dead-code`, `--only-analyses health`,
    /// `--only-analyses duplication`) still reports the diagnostics.
    #[test]
    fn combined_root_carries_workspace_diagnostics_without_a_check_section() {
        let root = std::path::Path::new("/project");
        let output =
            combined_json_with_diagnostics(root, false, vec![malformed_yaml_diagnostic(root)]);
        assert!(
            output.get("check").is_none(),
            "this run has no check section: {output}"
        );
        assert_eq!(
            output["workspace_diagnostics"][0]["kind"],
            "malformed-pnpm-workspace-yaml"
        );
        assert_eq!(
            output["workspace_diagnostics"][0]["path"],
            "pnpm-workspace.yaml"
        );
    }

    #[test]
    fn streaming_combined_json_matches_wire_projection_byte_for_byte() {
        use fallow_types::output_dead_code::UnusedFileFinding;
        use fallow_types::results::{AnalysisResults, UnusedFile};
        let root = std::path::Path::new("/project");
        let mut results = AnalysisResults::default();
        results
            .unused_files
            .push(UnusedFileFinding::with_actions(UnusedFile {
                path: root.join("src/unused.ts"),
            }));
        let health = HealthReport::default();
        let make_input = || CombinedJsonOutputInput {
            package_baselines: Vec::new(),
            gate_outcomes: None,
            request_outcomes: None,
            check: Some(CombinedCheckJsonSection {
                results: &results,
                root,
                elapsed: Duration::from_millis(5),
                config_fixable: false,
                extras: crate::CheckJsonExtraOutputs::default(),
            }),
            duplication: None,
            health: Some(&health),
            root,
            elapsed: Duration::from_millis(9),
            explain: true,
            type_aware: None,
            health_type_aware: None,
            workspace_diagnostics: vec![malformed_yaml_diagnostic(root)],
            next_steps: Vec::new(),
            telemetry_analysis_run_id: Some("run-1"),
            skipped: Vec::new(),
        };
        let expected = crate::wire::into_report(
            combined_render_model(make_input()).expect("combined render model"),
        );
        for pretty in [false, true] {
            let mut streamed = Vec::new();
            super::write_combined_json(&mut streamed, make_input(), None, pretty)
                .expect("stream combined JSON");
            let actual = String::from_utf8(streamed).expect("utf8");
            let reference = if pretty {
                serde_json::to_string_pretty(&expected)
            } else {
                serde_json::to_string(&expected)
            }
            .expect("reference JSON");
            assert_eq!(actual, reference, "pretty={pretty}");
        }
    }
}
