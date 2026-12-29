//! Decisions that combine evidence from multiple analysis sections.
use super::super::audit::AuditBase;
use crate::duplication::EngineCloneMetadata;
use fallow_output::runtime_output::{
    AuditProgrammaticOutput, DeadCodeProgrammaticOutput, DuplicationProgrammaticOutput,
    HealthProgrammaticOutput,
};
use fallow_output::{AuditVerdict, GateName, GateOutcome, GateOutcomes, GateStatus};

fn merged_parse_error(
    dead_code: Option<&DeadCodeProgrammaticOutput>,
    duplication: Option<&DuplicationProgrammaticOutput<EngineCloneMetadata>>,
    health: Option<&HealthProgrammaticOutput>,
) -> Option<GateOutcome> {
    let sections = [
        dead_code.and_then(|section| section.output.gate_outcomes.as_ref()),
        duplication.and_then(|section| section.output.gate_outcomes.as_ref()),
        health.and_then(|section| section.gate_outcomes.as_ref()),
    ];
    if !sections
        .into_iter()
        .flatten()
        .any(|gates| gates.get(&GateName::ParseError).is_some())
    {
        return None;
    }
    let root = dead_code
        .map(|check| &check.root)
        .or_else(|| duplication.map(|section| &section.root))
        .or_else(|| health.map(|section| &section.root))?;
    let diagnostics = dead_code
        .into_iter()
        .flat_map(|section| &section.output.workspace_diagnostics)
        .chain(
            duplication
                .into_iter()
                .flat_map(|section| &section.output.workspace_diagnostics),
        )
        .chain(
            health
                .into_iter()
                .flat_map(|section| &section.workspace_diagnostics),
        )
        .cloned()
        .collect::<Vec<_>>();
    super::parse_error_outcome(true, true, &super::parse_degraded_files(root, &diagnostics))
}

pub(in crate::programmatic::runtime) fn combined_gates(
    settings: &super::GateOptions,
    dead_code: Option<&DeadCodeProgrammaticOutput>,
    duplication: Option<&DuplicationProgrammaticOutput<EngineCloneMetadata>>,
    health: Option<&HealthProgrammaticOutput>,
) -> Option<GateOutcomes> {
    let mut gates = dead_code
        .and_then(|run| run.output.gate_outcomes.clone())
        .unwrap_or_default();
    if let Some(duplication) = duplication.and_then(|run| run.output.gate_outcomes.as_ref()) {
        gates.insert_if(
            GateName::DuplicationThreshold,
            duplication.get(&GateName::DuplicationThreshold).cloned(),
        );
        gates.insert_if(
            GateName::DuplicationFindings,
            duplication.get(&GateName::DuplicationFindings).cloned(),
        );
        if let Some(stale) = duplication.get(&GateName::ErrorSeverityFindings) {
            let mut merged = stale.clone();
            if let Some(errors) = gates.get(&GateName::ErrorSeverityFindings) {
                merged.observed =
                    Some(errors.observed.unwrap_or_default() + stale.observed.unwrap_or_default());
            }
            gates.insert(GateName::ErrorSeverityFindings, merged);
        }
    }
    if let Some(rows) = health.and_then(|section| section.gate_outcomes.as_ref()) {
        for name in [GateName::HealthFindings, GateName::HealthCoverageGaps] {
            gates.insert_if(name, rows.get(&name).cloned());
        }
        if let Some(outcome) = rows.get(&GateName::TypeAwareRequire)
            && gates
                .get(&GateName::TypeAwareRequire)
                .is_none_or(|existing| existing.status != GateStatus::Fail)
        {
            gates.insert(GateName::TypeAwareRequire, outcome.clone());
        }
        let name = GateName::TypeAwareUnresolvedTypes;
        if let Some(mut note) = rows.get(&name).cloned() {
            let dead_code = gates.get(&name).and_then(|own| own.observed);
            note.observed = note
                .observed
                .map(|count| count + dead_code.unwrap_or_default());
            gates.insert(name, note);
        }
    }
    gates.insert_if(
        GateName::ParseError,
        merged_parse_error(dead_code, duplication, health),
    );
    let baselines = [
        dead_code.and_then(|section| section.output.baseline_staleness),
        duplication.and_then(|section| section.output.baseline_staleness),
        health.and_then(|section| section.report.summary.baseline_staleness),
    ];
    gates.insert_if(
        GateName::StaleBaseline,
        super::merged_stale_baseline_outcome(&baselines, settings.fail_on_stale_baseline),
    );
    super::finish(gates, settings.report_only)
}

pub(in crate::programmatic::runtime) fn audit_gates(
    settings: &super::GateOptions,
    output: &AuditProgrammaticOutput<EngineCloneMetadata>,
    base: AuditBase,
) -> Option<GateOutcomes> {
    let check = output.dead_code.as_ref().map(|section| &section.output);
    let loaded_any_baseline = check.is_some_and(|run| run.baseline_staleness.is_some())
        || output
            .duplication
            .as_ref()
            .is_some_and(|run| run.output.baseline_staleness.is_some())
        || output
            .complexity
            .as_ref()
            .is_some_and(|run| run.report.summary.baseline_staleness.is_some());
    let semantic = check
        .and_then(|run| run.meta.as_ref())
        .and_then(|meta| meta.type_aware.as_ref());
    let status = match (base, output.verdict) {
        (AuditBase::Missing, _) => GateStatus::Skipped,
        (AuditBase::Compared, AuditVerdict::Pass) => GateStatus::Pass,
        (AuditBase::Compared, AuditVerdict::Warn) => GateStatus::Warn,
        (AuditBase::Compared, AuditVerdict::Fail) => GateStatus::Fail,
    };
    super::audit_gate_outcomes(
        super::AuditGateInputs {
            verdict: status,
            loaded_any_baseline,
            type_aware_meta: semantic,
            type_aware_sidecar_missing: check
                .and_then(|out| out.gate_outcomes.as_ref())
                .is_some_and(|gates| gates.get(&GateName::TypeAwareFallback).is_some()),
            parse_error: merged_parse_error(
                output.dead_code.as_ref(),
                output.duplication.as_ref(),
                output.complexity.as_ref(),
            ),
            guardrail_weakening: None,
            growth: None,
        },
        settings.report_only,
    )
    .map(|gates| super::apply_findings_gate(gates, settings.findings_gate))
}
