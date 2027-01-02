//! JSON protocol serializers for typed programmatic runtime output.
//!
//! Runtime entry points return typed output from [`crate::programmatic::runtime`]. CLI, MCP,
//! NAPI, and other protocol surfaces call these serializers at their JSON
//! boundary.

use crate::duplication::EngineCloneMetadata;
use fallow_output::ProgrammaticError;
use fallow_output::runtime_output::{
    ArchitectureProgrammaticOutput, AuditProgrammaticOutput, BoundaryViolationsProgrammaticOutput,
    CircularDependenciesProgrammaticOutput, CombinedProgrammaticOutput, DeadCodeProgrammaticOutput,
    DecisionSurfaceProgrammaticOutput, DuplicationProgrammaticOutput,
    FeatureFlagsProgrammaticOutput, HealthJsonReportInput, HealthProgrammaticOutput,
    TraceCloneProgrammaticOutput, TraceDependencyProgrammaticOutput, TraceErrorProgrammaticOutput,
    TraceExportProgrammaticOutput, TraceFileProgrammaticOutput, TraceImportPathProgrammaticOutput,
    serialize_health_report_json,
};
use fallow_output::{
    AUDIT_SCHEMA_VERSION, CheckOutput, GroupByMode, build_decision_surface_output,
    serialize_architecture_json_output, serialize_check_json_output,
    serialize_decision_surface_json_output, serialize_duplication_json_output,
    serialize_feature_flags_json_output, strip_root_prefix,
};
use fallow_types::envelope::{ElapsedMs, SchemaVersion, ToolVersion};
use fallow_types::workspace::{
    WorkspaceDiagnostic, merge_workspace_diagnostics, whole_run_diagnostics,
};
use serde::Serialize;
use std::path::Path;
use std::time::Duration;

type ProgrammaticResult<T> = Result<T, ProgrammaticError>;

/// Serialize typed combined output into the stable JSON compatibility contract.
///
/// # Errors
///
/// Returns a structured error if one of the combined sections cannot serialize.
pub fn serialize_combined_programmatic_json(
    output: CombinedProgrammaticOutput<EngineCloneMetadata>,
) -> ProgrammaticResult<serde_json::Value> {
    let CombinedProgrammaticOutput {
        gate_outcomes: gates,
        exit_code,
        dead_code,
        duplication,
        health,
        root,
        elapsed,
        explain,
        next_steps,
        telemetry_analysis_run_id,
        request_outcomes,
        skipped,
    } = output;
    let workspace_diagnostics =
        combined_workspace_diagnostics(dead_code.as_ref(), health.as_ref(), duplication.as_ref());

    fallow_output::combined_output::combined_render_model(
        fallow_output::combined_output::CombinedJsonOutputInput {
            package_baselines: crate::change_scope::first_package_baselines([
                dead_code
                    .as_ref()
                    .map(|run| run.output.package_baselines.as_slice()),
                duplication
                    .as_ref()
                    .map(|run| run.output.package_baselines.as_slice()),
            ]),
            gate_outcomes: gates,
            grouped_by: None,
            request_outcomes,
            check: dead_code.as_ref().map(|dead_code| {
                fallow_output::combined_output::CombinedCheckJsonSection {
                    results: &dead_code.output.results,
                    root: &dead_code.root,
                    elapsed: Duration::from_millis(dead_code.output.elapsed_ms.0),
                    config_fixable: dead_code.config_fixable,
                    extras: fallow_output::json_output::CheckJsonExtraOutputs {
                        production: dead_code.output.production,
                        baseline: dead_code.output.baseline,
                        regression: dead_code.output.regression.clone(),
                        baseline_staleness: dead_code.output.baseline_staleness,
                        ..fallow_output::json_output::CheckJsonExtraOutputs::default()
                    },
                }
            }),
            duplication: duplication
                .as_ref()
                .map(|duplication| &duplication.output.report),
            health: health.as_ref().map(|health| &health.report),
            health_grouping: None,
            root: &root,
            elapsed,
            explain,
            type_aware: dead_code
                .as_ref()
                .and_then(|section| section.output.meta.as_ref())
                .and_then(|meta| meta.type_aware.clone()),
            health_type_aware: health
                .as_ref()
                .and_then(|section| section.type_aware.clone()),
            workspace_diagnostics,
            next_steps,
            telemetry_analysis_run_id: telemetry_analysis_run_id.as_deref(),
            skipped,
        },
    )
    .and_then(|mut envelope| {
        if let Some(section) = envelope.get_mut("duplication") {
            fallow_output::wire::insert_baseline_staleness(
                section,
                duplication
                    .as_ref()
                    .and_then(|run| run.output.baseline_staleness.as_ref()),
            )?;
        }
        Ok(envelope)
    })
    .map_err(|err| {
        ProgrammaticError::new(format!("failed to serialize combined report: {err}"), 2)
            .with_code("FALLOW_SERIALIZE_COMBINED_REPORT")
            .with_context("combined")
    })
    .map(fallow_output::wire::into_report)
    .map(|report| with_exit_code(report, exit_code))
}

/// Write the exit code of the typed run into its report. The gate entries
/// alone do not show a required comparison that could not run.
fn with_exit_code(mut report: serde_json::Value, exit_code: u8) -> serde_json::Value {
    report["exit_code"] = exit_code.into();
    report
}

/// Union the combined run's workspace diagnostics across its typed sections.
///
/// Each section captured the list as of the moment its own analysis finished,
/// and those lists can differ: a combined run walks the project once per
/// analysis, per-analysis `production` modes can give those walks different
/// file sets, and each walk clears the previous walk's source-discovery
/// entries. No single section therefore holds everything the run recorded, so
/// the root carries the deduplicated union in section order (dead code, then
/// health, then duplication) and a run missing a section (`--skip-analyses dead-code`,
/// `--only-analyses health`, `--only-analyses duplication`) still reports what its remaining analyses
/// recorded.
///
/// Each section carries the diagnostics owned by its run. The combined root
/// unions those values without importing process-global history. The union has
/// `no-source-files-analyzed` only when each analysis has it.
fn combined_workspace_diagnostics(
    dead_code: Option<&DeadCodeProgrammaticOutput>,
    health: Option<&HealthProgrammaticOutput>,
    duplication: Option<&DuplicationProgrammaticOutput<EngineCloneMetadata>>,
) -> Vec<WorkspaceDiagnostic> {
    let merged = merge_workspace_diagnostics(
        dead_code.map_or_else(Vec::new, |dead_code| {
            dead_code.output.workspace_diagnostics.clone()
        }),
        health.map_or_else(Vec::new, |health| health.workspace_diagnostics.clone()),
    );
    let mut merged = merge_workspace_diagnostics(
        merged,
        duplication.map_or_else(Vec::new, |duplication| {
            duplication.output.workspace_diagnostics.clone()
        }),
    );
    let analyses = [
        dead_code.map(|section| section.output.workspace_diagnostics.as_slice()),
        health.map(|section| section.workspace_diagnostics.as_slice()),
        duplication.map(|section| section.output.workspace_diagnostics.as_slice()),
    ];
    merged.retain(whole_run_diagnostics(analyses.into_iter().flatten()));
    merged
}

/// Serialize typed decision-surface output into the stable JSON contract.
///
/// # Errors
///
/// Returns a structured error if the decision-surface payload cannot serialize.
pub fn serialize_decision_surface_programmatic_json(
    output: DecisionSurfaceProgrammaticOutput,
) -> ProgrammaticResult<serde_json::Value> {
    let DecisionSurfaceProgrammaticOutput {
        surface,
        exit_code,
        elapsed: _,
        telemetry_analysis_run_id,
    } = output;
    let payload = build_decision_surface_output(&surface);
    // The programmatic comparison reads only syntactic facts.
    serialize_decision_surface_json_output(payload, None, telemetry_analysis_run_id.as_deref())
        .map_err(|err| {
            ProgrammaticError::new(format!("failed to serialize decision surface: {err}"), 2)
                .with_code("FALLOW_SERIALIZE_DECISION_SURFACE")
                .with_context("decision-surface")
        })
        .map(|report| with_exit_code(fallow_output::wire::into_report(report), exit_code))
}

/// Serialize typed audit output into the stable JSON compatibility contract.
///
/// # Errors
///
/// Returns a structured error if one of the audit sections cannot serialize.
pub fn serialize_audit_programmatic_json(
    output: AuditProgrammaticOutput<EngineCloneMetadata>,
) -> ProgrammaticResult<serde_json::Value> {
    let fallow_output::ReviewBriefSubtractSections {
        dead_code,
        duplication,
        complexity,
        diff_risk: _,
    } = audit_sections(&output)?;
    let workspace_diagnostics = audit_root_diagnostics(&output);
    let gates = output.gate_outcomes;
    let exit_code = output.exit_code;
    fallow_output::audit_output::audit_render_model(
        fallow_output::audit_output::AuditJsonOutputInput {
            gate_outcomes: gates,
            guardrails: None,
            header: fallow_output::audit_output::AuditJsonHeaderInput {
                schema_version: SchemaVersion(AUDIT_SCHEMA_VERSION),
                version: ToolVersion(env!("CARGO_PKG_VERSION").to_string()),
                verdict: output.verdict,
                changed_files_count: u32::try_from(output.changed_files_count).unwrap_or(u32::MAX),
                base_ref: output.base_ref,
                base_description: output.base_description,
                head_sha: output.head_sha,
                elapsed_ms: ElapsedMs(
                    u64::try_from(output.elapsed.as_millis()).unwrap_or(u64::MAX),
                ),
                base_snapshot_skipped: output.base_snapshot_skipped,
                summary: output.summary,
                attribution: output.attribution,
            },
            meta: output
                .dead_code
                .as_ref()
                .and_then(|check| check.output.meta.as_ref())
                .and_then(|meta| meta.type_aware.clone())
                .map(|type_aware| fallow_types::envelope::Meta {
                    type_aware: Some(type_aware),
                    ..Default::default()
                }),
            dead_code,
            duplication,
            complexity,
            diff_risk: output.diff_risk,
            cleared_complexity: output.cleared_complexity,
            workspace_changes: Some(output.workspace_changes),
            workspace_diagnostics,
            next_steps: output.next_steps,
            skipped: output.skipped,
        },
        output.telemetry_analysis_run_id.as_deref(),
    )
    .map_err(|err| {
        ProgrammaticError::new(format!("failed to serialize audit report: {err}"), 2)
            .with_code("FALLOW_SERIALIZE_AUDIT_REPORT")
            .with_context("audit")
    })
    .map(fallow_output::wire::into_report)
    .map(|report| with_exit_code(report, exit_code))
}

/// The root `workspace_diagnostics` of the audit report.
fn audit_root_diagnostics(
    output: &AuditProgrammaticOutput<EngineCloneMetadata>,
) -> Vec<WorkspaceDiagnostic> {
    let dead_code = output.dead_code.as_ref();
    let (duplication, health) = (output.duplication.as_ref(), output.complexity.as_ref());
    let root = dead_code
        .map(|section| section.root.as_path())
        .or_else(|| health.map(|section| section.root.as_path()))
        .or_else(|| duplication.map(|section| section.root.as_path()))
        .unwrap_or_else(|| Path::new(""));
    fallow_output::audit_output::audit_root_diagnostics(
        fallow_output::audit_output::AuditSectionDiagnostics {
            dead_code: dead_code.map(|section| section.output.workspace_diagnostics.as_slice()),
            duplication: duplication.map(|section| section.output.workspace_diagnostics.as_slice()),
            duplication_reuses_files: false,
            health: health.map(|section| section.workspace_diagnostics.as_slice()),
        },
        root,
    )
}

/// Serialize the audit envelope's dead-code sub-result.
///
/// The sub-result is a `CheckOutput` body, so it carries the run's
/// `workspace_diagnostics[]` the way the standalone `dead-code` envelope and
/// the combined `check` section do. The two audit routes agree on everything
/// the dead-code analysis records. The programmatic route serializes the typed
/// output's by-value session snapshot, while the CLI route serializes the same
/// snapshot from `CheckResult`. Neither route rereads process-global diagnostic
/// history while building the envelope, so output is independent of call order
/// and of later analysis walks in the same process.
fn serialize_audit_dead_code(
    output: &DeadCodeProgrammaticOutput,
    base_snapshot: Option<&fallow_output::runtime_output::AuditProgrammaticKeySnapshot>,
) -> ProgrammaticResult<serde_json::Value> {
    let mut json = fallow_output::json_output::serialize_check_json_payload(
        fallow_output::json_output::CheckJsonPayloadInput {
            results: &output.output.results,
            root: &output.root,
            elapsed: Duration::from_millis(output.output.elapsed_ms.0),
            config_fixable: output.config_fixable,
            extras: fallow_output::json_output::CheckJsonExtraOutputs {
                production: output.output.production,
                baseline_staleness: output.output.baseline_staleness,
                ..fallow_output::json_output::CheckJsonExtraOutputs::default()
            },
            workspace_diagnostics: output.output.workspace_diagnostics.clone(),
        },
    )
    .map_err(|err| {
        ProgrammaticError::new(format!("failed to serialize audit dead-code: {err}"), 2)
            .with_code("FALLOW_SERIALIZE_AUDIT_DEAD_CODE")
            .with_context("audit.deadCode")
    })?;
    if let Some(base) = base_snapshot {
        if has_persisted_introduced_flags(&json) {
            crate::audit::audit_keys::annotate_stale_suppressions_json(
                &mut json,
                &output.output.results,
                &output.root,
                &base.dead_code,
            );
        } else {
            crate::audit::audit_keys::annotate_dead_code_json(
                &mut json,
                &output.output.results,
                &output.root,
                &base.dead_code,
            );
        }
    }
    Ok(json)
}

fn serialize_audit_duplication(
    output: &DuplicationProgrammaticOutput<EngineCloneMetadata>,
    base_snapshot: Option<&fallow_output::runtime_output::AuditProgrammaticKeySnapshot>,
) -> ProgrammaticResult<serde_json::Value> {
    let mut json = serde_json::to_value(&output.output.report).map_err(|err| {
        ProgrammaticError::new(format!("failed to serialize audit duplication: {err}"), 2)
            .with_code("FALLOW_SERIALIZE_AUDIT_DUPLICATION")
            .with_context("audit.duplication")
    })?;
    let root_prefix = format!("{}/", output.root.display());
    strip_root_prefix(&mut json, &root_prefix);
    if let Some(base) = base_snapshot
        && !has_persisted_introduced_flags(&json)
    {
        annotate_audit_duplication_json(&mut json, output, &base.duplication);
    }
    fallow_output::wire::insert_baseline_staleness(
        &mut json,
        output.output.baseline_staleness.as_ref(),
    )
    .map_err(|err| {
        ProgrammaticError::new(format!("failed to serialize audit duplication: {err}"), 2)
            .with_code("FALLOW_SERIALIZE_AUDIT_DUPLICATION")
            .with_context("audit.duplication")
    })?;
    Ok(json)
}

fn serialize_audit_complexity(
    output: &HealthProgrammaticOutput,
    base_snapshot: Option<&fallow_output::runtime_output::AuditProgrammaticKeySnapshot>,
) -> ProgrammaticResult<serde_json::Value> {
    let mut json = serde_json::to_value(&output.report).map_err(|err| {
        ProgrammaticError::new(format!("failed to serialize audit complexity: {err}"), 2)
            .with_code("FALLOW_SERIALIZE_AUDIT_COMPLEXITY")
            .with_context("audit.complexity")
    })?;
    let root_prefix = format!("{}/", output.root.display());
    strip_root_prefix(&mut json, &root_prefix);
    if let Some(base) = base_snapshot {
        crate::audit::audit_keys::annotate_health_json(
            &mut json,
            &output.report,
            &output.root,
            &base.health,
        );
    }
    Ok(json)
}

fn has_persisted_introduced_flags(json: &serde_json::Value) -> bool {
    json.as_object().is_some_and(|object| {
        object.values().any(|value| {
            value
                .as_array()
                .is_some_and(|items| items.iter().any(|item| item.get("introduced").is_some()))
        })
    })
}

fn annotate_audit_duplication_json(
    json: &mut serde_json::Value,
    output: &DuplicationProgrammaticOutput<EngineCloneMetadata>,
    base: &rustc_hash::FxHashSet<String>,
) {
    let Some(items) = json
        .get_mut("clone_groups")
        .and_then(serde_json::Value::as_array_mut)
    else {
        return;
    };
    for (item, group) in items.iter_mut().zip(&output.output.report.clone_groups) {
        if let serde_json::Value::Object(map) = item {
            let key = crate::audit::audit_keys::dupe_group_key(&group.group, &output.root);
            map.insert(
                "introduced".to_string(),
                serde_json::json!(!base.contains(&key)),
            );
        }
    }
}

/// Serialize typed dead-code output into the stable JSON compatibility contract.
///
/// # Errors
///
/// Returns a structured error if the output contract cannot be serialized.
pub fn serialize_dead_code_programmatic_json(
    output: DeadCodeProgrammaticOutput,
) -> ProgrammaticResult<serde_json::Value> {
    let DeadCodeProgrammaticOutput {
        grouping,
        exit_code,
        output,
        root,
        config_fixable: _,
        telemetry_analysis_run_id,
    } = output;
    if let Some(grouping) = grouping {
        return super::gates::grouping::serialize_grouped(
            output,
            &root,
            fallow_output::CheckEnvelope::DeadCode,
            &grouping,
            telemetry_analysis_run_id.as_deref(),
        )
        .map(|report| with_exit_code(report, exit_code));
    }
    serialize_check_programmatic_output(
        output,
        &root,
        telemetry_analysis_run_id.as_deref(),
        "dead-code",
        "FALLOW_SERIALIZE_DEAD_CODE_REPORT",
    )
    .map(fallow_output::wire::into_report)
    .map(|report| with_exit_code(report, exit_code))
}

/// Serialize typed circular-dependency output into the JSON compatibility contract.
///
/// # Errors
///
/// Returns a structured error if the output contract cannot be serialized.
pub fn serialize_circular_dependencies_programmatic_json(
    output: CircularDependenciesProgrammaticOutput,
) -> ProgrammaticResult<serde_json::Value> {
    let CircularDependenciesProgrammaticOutput {
        output,
        root,
        telemetry_analysis_run_id,
    } = output;
    serialize_check_programmatic_output(
        output,
        &root,
        telemetry_analysis_run_id.as_deref(),
        "circular-dependencies",
        "FALLOW_SERIALIZE_CIRCULAR_DEPENDENCIES_REPORT",
    )
    .map(fallow_output::wire::into_report)
}

/// Serialize typed `fallow architecture` output into its JSON contract:
/// `kind: "architecture"` with its own `schema_version`.
///
/// # Errors
///
/// Returns a structured error if the output contract cannot be serialized.
pub fn serialize_architecture_programmatic_json(
    output: ArchitectureProgrammaticOutput,
) -> ProgrammaticResult<serde_json::Value> {
    let ArchitectureProgrammaticOutput {
        grouping,
        exit_code,
        output,
        root,
        telemetry_analysis_run_id,
    } = output;
    if let Some(grouping) = grouping {
        return super::gates::grouping::serialize_grouped(
            output,
            &root,
            fallow_output::CheckEnvelope::Architecture,
            &grouping,
            telemetry_analysis_run_id.as_deref(),
        )
        .map(|report| with_exit_code(report, exit_code));
    }
    let mut json = serialize_architecture_json_output(output, telemetry_analysis_run_id.as_deref())
        .map_err(|err| {
            ProgrammaticError::new(format!("failed to serialize architecture report: {err}"), 2)
                .with_code("FALLOW_SERIALIZE_ARCHITECTURE_REPORT")
                .with_context("architecture")
        })?;
    let root_prefix = format!("{}/", root.display());
    strip_root_prefix(&mut json, &root_prefix);
    Ok(with_exit_code(
        fallow_output::wire::into_report(json),
        exit_code,
    ))
}

/// Serialize typed boundary-family output into the JSON compatibility contract.
///
/// # Errors
///
/// Returns a structured error if the output contract cannot be serialized.
pub fn serialize_boundary_violations_programmatic_json(
    output: BoundaryViolationsProgrammaticOutput,
) -> ProgrammaticResult<serde_json::Value> {
    let BoundaryViolationsProgrammaticOutput {
        output,
        root,
        telemetry_analysis_run_id,
    } = output;
    serialize_check_programmatic_output(
        output,
        &root,
        telemetry_analysis_run_id.as_deref(),
        "boundary-violations",
        "FALLOW_SERIALIZE_BOUNDARY_VIOLATIONS_REPORT",
    )
    .map(fallow_output::wire::into_report)
}

fn serialize_check_programmatic_output(
    output: CheckOutput,
    root: &Path,
    telemetry_analysis_run_id: Option<&str>,
    context: &'static str,
    code: &'static str,
) -> ProgrammaticResult<serde_json::Value> {
    let mut json =
        serialize_check_json_output(output, telemetry_analysis_run_id).map_err(|err| {
            ProgrammaticError::new(format!("failed to serialize {context} report: {err}"), 2)
                .with_code(code)
                .with_context(context)
        })?;
    let root_prefix = format!("{}/", root.display());
    strip_root_prefix(&mut json, &root_prefix);
    Ok(json)
}

/// Serialize typed duplication output into the JSON compatibility contract.
///
/// # Errors
///
/// Returns a structured error if the output contract cannot be serialized.
pub fn serialize_duplication_programmatic_json(
    output: DuplicationProgrammaticOutput<EngineCloneMetadata>,
) -> ProgrammaticResult<serde_json::Value> {
    let DuplicationProgrammaticOutput {
        exit_code,
        default_ignore_skips: _,
        output,
        root,
        threshold: _,
        ignored_clone_groups: _,
        telemetry_analysis_run_id,
    } = output;
    let mut json = serialize_duplication_json_output(output, telemetry_analysis_run_id.as_deref())
        .map_err(|err| {
            ProgrammaticError::new(format!("failed to serialize duplication report: {err}"), 2)
                .with_code("FALLOW_SERIALIZE_DUPLICATION_REPORT")
                .with_context("duplication")
        })?;
    let root_prefix = format!("{}/", root.display());
    strip_root_prefix(&mut json, &root_prefix);
    Ok(with_exit_code(
        fallow_output::wire::into_report(json),
        exit_code,
    ))
}

/// Serialize typed feature-flag output into the JSON compatibility contract.
///
/// # Errors
///
/// Returns a structured error if the output contract cannot be serialized.
pub fn serialize_feature_flags_programmatic_json(
    output: FeatureFlagsProgrammaticOutput,
) -> ProgrammaticResult<serde_json::Value> {
    serialize_feature_flags_json_output(output.output, output.telemetry_analysis_run_id.as_deref())
        .map_err(|err| {
            ProgrammaticError::new(
                format!("failed to serialize feature flags report: {err}"),
                2,
            )
            .with_code("FALLOW_SERIALIZE_FEATURE_FLAGS_REPORT")
            .with_context("feature-flags")
        })
        .map(fallow_output::wire::into_report)
}

/// Serialize typed export-trace output into the JSON compatibility contract.
///
/// # Errors
///
/// Returns a structured error if the trace output cannot be serialized.
pub fn serialize_trace_export_programmatic_json(
    output: TraceExportProgrammaticOutput,
) -> ProgrammaticResult<serde_json::Value> {
    serialize_trace_programmatic_output(
        output.output,
        "export trace",
        "FALLOW_SERIALIZE_TRACE_EXPORT",
        "trace_export",
    )
}

/// Serialize typed file-trace output into the JSON compatibility contract.
///
/// # Errors
///
/// Returns a structured error if the trace output cannot be serialized.
pub fn serialize_trace_file_programmatic_json(
    output: TraceFileProgrammaticOutput,
) -> ProgrammaticResult<serde_json::Value> {
    serialize_trace_programmatic_output(
        output.output,
        "file trace",
        "FALLOW_SERIALIZE_TRACE_FILE",
        "trace_file",
    )
}

/// Serialize typed import-path-trace output into the JSON compatibility contract.
///
/// # Errors
///
/// Returns a structured error if the trace output cannot be serialized.
pub fn serialize_trace_import_path_programmatic_json(
    output: TraceImportPathProgrammaticOutput,
) -> ProgrammaticResult<serde_json::Value> {
    serialize_trace_programmatic_output(
        output.output,
        "import path trace",
        "FALLOW_SERIALIZE_TRACE_IMPORT_PATH",
        "trace_import_path",
    )
}

/// Serialize typed dependency-trace output into the JSON compatibility contract.
///
/// # Errors
///
/// Returns a structured error if the trace output cannot be serialized.
pub fn serialize_trace_dependency_programmatic_json(
    output: TraceDependencyProgrammaticOutput,
) -> ProgrammaticResult<serde_json::Value> {
    serialize_trace_programmatic_output(
        output.output,
        "dependency trace",
        "FALLOW_SERIALIZE_TRACE_DEPENDENCY",
        "trace_dependency",
    )
}

/// Serialize typed stack-trace resolution into the JSON compatibility contract.
///
/// # Errors
///
/// Returns a structured error if the trace output cannot be serialized.
pub fn serialize_trace_error_programmatic_json(
    output: TraceErrorProgrammaticOutput,
) -> ProgrammaticResult<serde_json::Value> {
    serialize_trace_programmatic_output(
        output.output,
        "stack-trace resolution",
        "FALLOW_SERIALIZE_TRACE_ERROR",
        "trace_error",
    )
}

/// Serialize typed clone-trace output into the JSON compatibility contract.
///
/// # Errors
///
/// Returns a structured error if the trace output cannot be serialized.
pub fn serialize_trace_clone_programmatic_json(
    output: TraceCloneProgrammaticOutput,
) -> ProgrammaticResult<serde_json::Value> {
    serialize_trace_programmatic_output(
        output.output,
        "clone trace",
        "FALLOW_SERIALIZE_TRACE_CLONE",
        "trace_clone",
    )
}

fn serialize_trace_programmatic_output<T: Serialize>(
    output: T,
    context: &'static str,
    code: &'static str,
    error_context: &'static str,
) -> ProgrammaticResult<serde_json::Value> {
    let report = if error_context == "trace_error" {
        fallow_output::serialize_trace_error_json_output(output, None)
    } else {
        fallow_output::serialize_trace_json_output(output, None)
    };
    report.map_err(|err| {
        ProgrammaticError::new(format!("failed to serialize {context}: {err}"), 2)
            .with_code(code)
            .with_context(error_context)
    })
}

/// Serialize typed health / complexity output into the JSON compatibility contract.
///
/// # Errors
///
/// Returns a structured error if the health output contract cannot be serialized.
pub fn serialize_health_programmatic_json(
    output: HealthProgrammaticOutput,
) -> ProgrammaticResult<serde_json::Value> {
    let HealthProgrammaticOutput {
        type_aware,
        gate_outcomes,
        exit_code,
        report,
        grouping,
        root,
        elapsed,
        split_facts: _,
        explain,
        workspace_diagnostics,
        next_steps,
        telemetry_analysis_run_id,
        request_outcomes,
    } = output;
    let (grouped_by, groups, group_filter) = grouping.map_or((None, None, None), |grouping| {
        (
            group_by_mode_from_label(grouping.mode),
            Some(grouping.groups),
            grouping.filter,
        )
    });
    serialize_health_report_json(HealthJsonReportInput {
        gate_outcomes,
        request_outcomes,
        report,
        root: &root,
        elapsed,
        explain,
        type_aware,
        grouped_by,
        groups,
        group_filter,
        workspace_diagnostics,
        next_steps,
        telemetry_analysis_run_id: telemetry_analysis_run_id.as_deref(),
    })
    .map_err(|err| {
        ProgrammaticError::new(format!("failed to serialize health report: {err}"), 2)
            .with_code("FALLOW_SERIALIZE_HEALTH_REPORT")
            .with_context("health")
    })
    .map(fallow_output::wire::into_report)
    .map(|report| with_exit_code(report, exit_code))
}

pub(super) fn group_by_mode_from_label(label: &str) -> Option<GroupByMode> {
    match label {
        "owner" => Some(GroupByMode::Owner),
        "directory" => Some(GroupByMode::Directory),
        "package" => Some(GroupByMode::Package),
        "section" => Some(GroupByMode::Section),
        _ => None,
    }
}

pub(super) fn audit_sections(
    output: &AuditProgrammaticOutput<EngineCloneMetadata>,
) -> ProgrammaticResult<fallow_output::ReviewBriefSubtractSections> {
    let base_snapshot = output.base_snapshot.as_ref();
    let dead_code = output
        .dead_code
        .as_ref()
        .map(|dead_code| serialize_audit_dead_code(dead_code, base_snapshot))
        .transpose()?;
    let duplication = output
        .duplication
        .as_ref()
        .map(|duplication| serialize_audit_duplication(duplication, base_snapshot))
        .transpose()?;
    let complexity = output
        .complexity
        .as_ref()
        .map(|complexity| serialize_audit_complexity(complexity, base_snapshot))
        .transpose()?;

    Ok(fallow_output::ReviewBriefSubtractSections {
        dead_code,
        duplication,
        complexity,
        diff_risk: output
            .diff_risk
            .has_content()
            .then(|| output.diff_risk.clone()),
    })
}

pub(super) fn render_brief(
    output: AuditProgrammaticOutput<EngineCloneMetadata>,
    brief: fallow_output::StandardReviewBriefOutput,
) -> ProgrammaticResult<serde_json::Value> {
    let exit_code = super::runtime::brief_exit_code(&output);
    let sections = audit_sections(&output)?;
    let header = fallow_output::audit_output::AuditJsonHeaderInput {
        schema_version: SchemaVersion(AUDIT_SCHEMA_VERSION),
        version: ToolVersion(env!("CARGO_PKG_VERSION").to_string()),
        verdict: output.verdict,
        changed_files_count: u32::try_from(output.changed_files_count).unwrap_or(u32::MAX),
        base_ref: output.base_ref,
        base_description: output.base_description,
        head_sha: output.head_sha,
        elapsed_ms: ElapsedMs(u64::try_from(output.elapsed.as_millis()).unwrap_or(u64::MAX)),
        base_snapshot_skipped: output.base_snapshot_skipped,
        summary: output.summary,
        attribution: output.attribution,
    };
    let err = |error: serde_json::Error| ProgrammaticError::new(error.to_string(), 2);
    let mut document = crate::programmatic::brief::render(brief, header, sections).map_err(err)?;
    let type_aware = output
        .dead_code
        .as_ref()
        .and_then(|check| check.output.meta.as_ref())
        .and_then(|meta| meta.type_aware.as_ref());
    document = fallow_output::serialize_review_brief_json_output(document, type_aware, None)
        .map_err(err)?;
    Ok(with_exit_code(
        fallow_output::wire::into_report(document),
        exit_code,
    ))
}

#[cfg(test)]
mod tests {
    use super::{serialize_audit_dead_code, serialize_combined_programmatic_json};
    use crate::duplication::EngineCloneMetadata;
    use fallow_output::duplication_output::DuplicationReportPayload;
    use fallow_output::runtime_output::{
        CombinedProgrammaticOutput, DeadCodeProgrammaticOutput, DuplicationProgrammaticOutput,
        HealthProgrammaticOutput,
    };
    use fallow_output::{
        CHECK_SCHEMA_VERSION, CheckOutputInput, DUPLICATION_SCHEMA_VERSION, DuplicationOutputInput,
        HealthReport, build_check_output, build_duplication_output,
    };
    use fallow_types::duplication::DuplicationReport;
    use fallow_types::results::AnalysisResults;
    use fallow_types::workspace::{WorkspaceDiagnostic, WorkspaceDiagnosticKind};
    use std::path::Path;
    use std::time::Duration;

    fn dead_code_output(
        root: &Path,
        workspace_diagnostics: Vec<WorkspaceDiagnostic>,
    ) -> DeadCodeProgrammaticOutput {
        DeadCodeProgrammaticOutput {
            grouping: None,
            exit_code: 0,
            output: build_check_output(CheckOutputInput {
                schema_version: CHECK_SCHEMA_VERSION,
                version: "0.0.0-test".to_owned(),
                elapsed: Duration::ZERO,
                results: AnalysisResults::default(),
                config_fixable: false,
                meta: None,
                workspace_diagnostics,
                next_steps: Vec::new(),
            }),
            root: root.to_path_buf(),
            config_fixable: false,
            telemetry_analysis_run_id: None,
        }
    }

    /// Issue #2366: the audit envelope's dead-code sub-result carries the run's
    /// workspace diagnostics root-relative, matching what the CLI audit path
    /// reads from the registry, and omits the array when there are none.
    #[test]
    fn audit_dead_code_section_carries_workspace_diagnostics_root_relative_or_omits_them() {
        let root = Path::new("/project");
        let carried = serialize_audit_dead_code(
            &dead_code_output(
                root,
                vec![WorkspaceDiagnostic::new(
                    root,
                    root.join("package.json"),
                    WorkspaceDiagnosticKind::BunLockbOverrideResolutionSkipped,
                )],
            ),
            None,
        )
        .expect("audit dead-code JSON");
        assert_eq!(
            carried["workspace_diagnostics"][0]["kind"],
            "bun-lockb-override-resolution-skipped"
        );
        assert_eq!(carried["workspace_diagnostics"][0]["path"], "package.json");

        let empty = serialize_audit_dead_code(&dead_code_output(root, Vec::new()), None)
            .expect("audit dead-code JSON");
        assert!(
            empty.get("workspace_diagnostics").is_none(),
            "an empty list is omitted from the audit dead-code section: {empty}"
        );
    }

    fn health_output(
        root: &Path,
        workspace_diagnostics: Vec<WorkspaceDiagnostic>,
    ) -> HealthProgrammaticOutput {
        HealthProgrammaticOutput {
            exit_code: 0,
            gate_outcomes: None,
            type_aware: None,
            report: HealthReport::default(),
            grouping: None,
            root: root.to_path_buf(),
            elapsed: Duration::ZERO,
            split_facts: rustc_hash::FxHashMap::default(),
            explain: false,
            workspace_diagnostics,
            next_steps: Vec::new(),
            telemetry_analysis_run_id: None,
            request_outcomes: None,
        }
    }

    fn duplication_output(
        root: &Path,
        workspace_diagnostics: Vec<WorkspaceDiagnostic>,
    ) -> DuplicationProgrammaticOutput<EngineCloneMetadata> {
        DuplicationProgrammaticOutput {
            exit_code: 0,
            default_ignore_skips: None,
            output: build_duplication_output(DuplicationOutputInput {
                gate_outcomes: None,
                request_outcomes: None,
                baseline_staleness: None,
                schema_version: DUPLICATION_SCHEMA_VERSION,
                version: "0.0.0-test".to_owned(),
                elapsed: Duration::ZERO,
                report: DuplicationReportPayload::<EngineCloneMetadata>::from_report(
                    &DuplicationReport::default(),
                ),
                clone_groups_shown: 0,
                clone_groups_omitted: 0,
                clone_families_shown: 0,
                clone_families_omitted: 0,
                grouped_by: None,
                total_findings: None,
                groups: None,
                meta: None,
                workspace_diagnostics,
                next_steps: Vec::new(),
            }),
            root: root.to_path_buf(),
            threshold: None,
            ignored_clone_groups: Vec::new(),
            telemetry_analysis_run_id: None,
        }
    }

    fn combined_output(
        root: &Path,
        dead_code: Option<DeadCodeProgrammaticOutput>,
        health: Option<HealthProgrammaticOutput>,
    ) -> CombinedProgrammaticOutput<EngineCloneMetadata> {
        combined_output_with_duplication(root, dead_code, health, None)
    }

    fn combined_output_with_duplication(
        root: &Path,
        dead_code: Option<DeadCodeProgrammaticOutput>,
        health: Option<HealthProgrammaticOutput>,
        duplication: Option<DuplicationProgrammaticOutput<EngineCloneMetadata>>,
    ) -> CombinedProgrammaticOutput<EngineCloneMetadata> {
        CombinedProgrammaticOutput {
            exit_code: 0,
            gate_outcomes: None,
            dead_code,
            duplication,
            health,
            root: root.to_path_buf(),
            elapsed: Duration::ZERO,
            explain: false,
            next_steps: Vec::new(),
            telemetry_analysis_run_id: None,
            request_outcomes: None,
            skipped: Vec::new(),
        }
    }

    fn bun_lockb_diagnostic(root: &Path) -> WorkspaceDiagnostic {
        WorkspaceDiagnostic::new(
            root,
            root.join("package.json"),
            WorkspaceDiagnosticKind::BunLockbOverrideResolutionSkipped,
        )
    }

    fn large_file_diagnostic(root: &Path, relative: &str) -> WorkspaceDiagnostic {
        WorkspaceDiagnostic::new(
            root,
            root.join(relative),
            WorkspaceDiagnosticKind::SkippedLargeFile {
                size_bytes: 6_000_000,
            },
        )
    }

    fn root_kinds(document: &serde_json::Value) -> Vec<String> {
        document["workspace_diagnostics"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|diagnostic| diagnostic["kind"].as_str().unwrap_or_default().to_owned())
            .collect()
    }

    /// Issue #2366: the programmatic combined envelope (MCP `analyze` in code
    /// mode, NAPI, embedders) carries the run's workspace diagnostics on the
    /// combined root, root-relative, and omits the array when there are none.
    #[test]
    fn combined_programmatic_root_carries_workspace_diagnostics_or_omits_them() {
        let root = Path::new("/project");
        let carried = serialize_combined_programmatic_json(combined_output(
            root,
            Some(dead_code_output(root, vec![bun_lockb_diagnostic(root)])),
            None,
        ))
        .expect("combined JSON");
        assert_eq!(
            carried["workspace_diagnostics"][0]["kind"],
            "bun-lockb-override-resolution-skipped"
        );
        assert_eq!(carried["workspace_diagnostics"][0]["path"], "package.json");
        assert!(
            carried["dead_code"].is_object(),
            "the check section is present, so the absence check below is not vacuous: {carried}"
        );
        assert!(
            carried["dead_code"].get("workspace_diagnostics").is_none(),
            "the check section is not a second carrier: {carried}"
        );

        let empty = serialize_combined_programmatic_json(combined_output(
            root,
            Some(dead_code_output(root, Vec::new())),
            None,
        ))
        .expect("combined JSON");
        assert!(
            empty.get("workspace_diagnostics").is_none(),
            "an empty list is omitted from the combined root: {empty}"
        );
    }

    /// Issue #2366: a programmatic combined run without a dead-code section
    /// (the `--skip-analyses dead-code` / `--only-analyses health` shape) still reports the
    /// diagnostics, taken from the section that did run.
    #[test]
    fn combined_programmatic_root_carries_workspace_diagnostics_without_a_dead_code_section() {
        let root = Path::new("/project");
        let carried = serialize_combined_programmatic_json(combined_output(
            root,
            None,
            Some(health_output(root, vec![bun_lockb_diagnostic(root)])),
        ))
        .expect("combined JSON");
        assert!(
            carried.get("check").is_none(),
            "this run has no check section: {carried}"
        );
        assert_eq!(
            carried["workspace_diagnostics"][0]["kind"],
            "bun-lockb-override-resolution-skipped"
        );
        assert_eq!(carried["workspace_diagnostics"][0]["path"], "package.json");
    }

    /// Issue #2366: a duplication-only combined run (an embedder driving
    /// `CombinedOptions` with just `duplication`) reports what that section
    /// recorded.
    #[test]
    fn combined_programmatic_root_carries_workspace_diagnostics_from_a_duplication_only_run() {
        let root = Path::new("/project");
        let carried = serialize_combined_programmatic_json(combined_output_with_duplication(
            root,
            None,
            None,
            Some(duplication_output(
                root,
                vec![large_file_diagnostic(root, "src/generated.ts")],
            )),
        ))
        .expect("combined JSON");
        assert!(
            carried.get("check").is_none() && carried.get("health").is_none(),
            "only the duplication section ran: {carried}"
        );
        assert_eq!(root_kinds(&carried), ["skipped-large-file"]);
        assert_eq!(
            carried["workspace_diagnostics"][0]["path"],
            "src/generated.ts"
        );
    }

    /// Issue #2366: sections of one combined run can record different lists,
    /// because each analysis walks the project itself and a per-analysis
    /// `production` mode changes which files that walk sees. The root carries
    /// the union so nothing the run recorded is dropped, deduplicated so a
    /// diagnostic two sections both saw is reported once, and in section order
    /// so a run whose analyses agree matches the standalone `dead-code`
    /// envelope exactly.
    #[test]
    fn combined_programmatic_root_unions_sections_that_recorded_different_diagnostics() {
        let root = Path::new("/project");
        let shared = bun_lockb_diagnostic(root);
        let carried = serialize_combined_programmatic_json(combined_output_with_duplication(
            root,
            Some(dead_code_output(
                root,
                vec![shared.clone(), large_file_diagnostic(root, "src/big.ts")],
            )),
            Some(health_output(root, vec![shared.clone()])),
            Some(duplication_output(
                root,
                vec![shared, large_file_diagnostic(root, "src/other.ts")],
            )),
        ))
        .expect("combined JSON");
        assert_eq!(
            root_kinds(&carried),
            [
                "bun-lockb-override-resolution-skipped",
                "skipped-large-file",
                "skipped-large-file",
            ],
            "the union keeps dead-code order first and drops the repeats: {}",
            carried["workspace_diagnostics"]
        );
        let paths: Vec<&str> = carried["workspace_diagnostics"]
            .as_array()
            .expect("array")
            .iter()
            .map(|diagnostic| diagnostic["path"].as_str().unwrap_or_default())
            .collect();
        assert_eq!(paths, ["package.json", "src/big.ts", "src/other.ts"]);
    }

    /// Issue #2366: a diagnostic only the health or duplication section
    /// recorded still reaches the root when the dead-code section recorded
    /// nothing, the direction that a `production: { deadCode: true }` split
    /// produces on a real project.
    #[test]
    fn combined_programmatic_root_keeps_diagnostics_an_empty_dead_code_section_missed() {
        let root = Path::new("/project");
        let carried = serialize_combined_programmatic_json(combined_output_with_duplication(
            root,
            Some(dead_code_output(root, Vec::new())),
            Some(health_output(
                root,
                vec![large_file_diagnostic(root, "src/big.test.ts")],
            )),
            None,
        ))
        .expect("combined JSON");
        assert_eq!(root_kinds(&carried), ["skipped-large-file"]);
        assert_eq!(
            carried["workspace_diagnostics"][0]["path"],
            "src/big.test.ts"
        );
    }
}
