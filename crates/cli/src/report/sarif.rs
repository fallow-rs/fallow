use std::collections::BTreeMap;
use std::path::Path;
use std::process::ExitCode;

use serde::Deserialize;

use fallow_config::{RulesConfig, Severity};
use fallow_output::{
    SarifDocument, SarifDocumentInput, SarifResultInput, SarifRuleInput, build_sarif_document,
    build_sarif_result, build_sarif_rule,
};
use fallow_types::duplication::DuplicationReport;
use fallow_types::results::{AnalysisResults, SecurityFinding};

use super::emit_json;
use super::github::{AnnotationLevel, resolve_render_options};
use super::github_annotations::{EnvelopeKind, collect_annotations};
use super::grouping::{self, OwnershipResolver};
use super::mutation_evidence::MutationEvidence;
use crate::explain;
use crate::runtime_support::ConfigFlags;

/// Build a SARIF rule definition with optional `fullDescription` and `helpUri`
/// sourced from the centralized explain module.
pub(super) fn sarif_rule(id: &str, fallback_short: &str, level: &str) -> serde_json::Value {
    let def = explain::rule_by_id(id);
    let short_description = def.map_or(fallback_short, |def| def.short);
    let full_description = def.map(|def| def.full);
    let help_uri = def.map(explain::rule_docs_url);
    build_sarif_rule(SarifRuleInput {
        id,
        short_description,
        level,
        full_description,
        help_uri: help_uri.as_deref(),
    })
}

#[must_use]
pub fn api_sarif_document(
    results: &AnalysisResults,
    root: &Path,
    rules: &RulesConfig,
) -> serde_json::Value {
    dead_code_sarif_document(results, root, rules).to_value()
}

/// The dead-code SARIF document, with the rule definitions of the explain
/// module.
#[must_use]
pub fn dead_code_sarif_document<'a>(
    results: &'a AnalysisResults,
    root: &'a Path,
    rules: &'a RulesConfig,
) -> SarifDocument<'a> {
    fallow_output::dead_code_sarif_document(results, root, rules, &sarif_rule)
}

/// The duplication input of a multi-run SARIF document, with the rule
/// definitions of the explain module.
#[must_use]
pub fn api_duplication_sarif_input<'a>(
    report: &'a DuplicationReport,
    root: &'a Path,
) -> fallow_output::DuplicationSarifInput<'a> {
    fallow_output::DuplicationSarifInput {
        report,
        root,
        rule_builder: &sarif_rule,
        audit: None,
    }
}

/// The audit grade of each clone group of a `fallow audit --format json`
/// envelope, read from its `duplication` section and its gate. Empty when the
/// envelope has no duplication section. The SARIF, CodeClimate and GitHub
/// annotation renders of a saved audit take the level of each clone instance
/// from it.
pub fn audit_clone_sarif_grades_of(
    envelope: &serde_json::Value,
) -> Vec<fallow_output::CloneGroupSarifGrade> {
    let Some(duplication) = envelope.get("duplication") else {
        return Vec::new();
    };
    let gate = envelope
        .pointer("/attribution/gate")
        .and_then(serde_json::Value::as_str);
    fallow_output::audit_clone_sarif_grades(
        duplication,
        fallow_output::audit_gate_is_new_only(gate),
    )
}

/// Attach semantic provenance to a SARIF run without manufacturing findings.
pub fn annotate_type_aware_sarif(
    sarif: &mut serde_json::Value,
    type_aware: Option<&fallow_types::envelope::TypeAwareMeta>,
) {
    let Some(type_aware) = type_aware else {
        return;
    };
    let value = serde_json::to_value(type_aware).unwrap_or(serde_json::Value::Null);
    annotate_type_aware_sarif_value(sarif, &value);
}

fn annotate_type_aware_sarif_value(sarif: &mut serde_json::Value, type_aware: &serde_json::Value) {
    let Some(run) = sarif
        .get_mut("runs")
        .and_then(serde_json::Value::as_array_mut)
        .and_then(|runs| runs.first_mut())
        .and_then(serde_json::Value::as_object_mut)
    else {
        return;
    };
    let properties = run
        .entry("properties")
        .or_insert_with(|| serde_json::json!({}));
    if let Some(properties) = properties.as_object_mut() {
        properties.insert("typeAware".to_string(), type_aware.clone());
    }
    let mut grouped_queries = std::collections::BTreeMap::<String, Vec<&serde_json::Value>>::new();
    for query in type_aware
        .get("queries")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter(|query| query.get("status").and_then(serde_json::Value::as_str) != Some("complete"))
    {
        let key = serde_json::json!([
            query.get("capability"),
            query.get("status"),
            query.get("assertion"),
            query.get("reason_code"),
            query.get("actions"),
            query.get("omissions"),
        ])
        .to_string();
        grouped_queries.entry(key).or_default().push(query);
    }
    let notifications = grouped_queries
        .into_values()
        .map(|queries| {
            let query = queries[0];
            let capability = query
                .get("capability")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("unknown");
            let status = query
                .get("status")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("unavailable");
            let assertion = query
                .get("assertion")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("no-safe-assertion");
            let query_ids = queries
                .iter()
                .filter_map(|query| query.get("query_id").and_then(serde_json::Value::as_u64))
                .collect::<Vec<_>>();
            let query_count = queries.len();
            let suffix = if query_count > 1 {
                format!(" ({query_count} queries)")
            } else {
                String::new()
            };
            serde_json::json!({
                "level": "warning",
                "message": {
                    "text": format!(
                        "Type-aware {capability} was {status}: {assertion}{suffix}"
                    )
                },
                "properties": {
                    "capability": capability,
                    "status": status,
                    "queryIds": query_ids,
                    "queryCount": query_count,
                    "reasonCode": query.get("reason_code"),
                    "actions": query.get("actions"),
                    "omissions": query.get("omissions")
                }
            })
        })
        .collect::<Vec<_>>();
    if notifications.is_empty() {
        return;
    }
    let invocations = run
        .entry("invocations")
        .or_insert_with(|| serde_json::json!([{"executionSuccessful": true}]));
    if let Some(invocation) = invocations
        .as_array_mut()
        .and_then(|invocations| invocations.first_mut())
        .and_then(serde_json::Value::as_object_mut)
    {
        invocation.insert(
            "toolExecutionNotifications".to_string(),
            serde_json::Value::Array(notifications),
        );
    }
}

/// Add the config entries that had no effect (unmatched `ignoreDependencies`
/// and `ignoreFindings` patterns, redundant `entry`, `ignoreDependencies` and
/// `ignorePatterns` entries, `overrides` rules with no effect, and
/// `overrides[].files` globs that matched no file) to the first
/// run as SARIF configuration notifications.
///
/// SARIF keeps findings in `results` and facts about the tool configuration in
/// `invocations[].toolConfigurationNotifications`. An unmatched pattern is a
/// fact about the configuration, not a finding, so it goes there. The entries
/// carry the same `kind`, payload and message as `workspace_diagnostics[]` in
/// the JSON output.
pub fn annotate_config_pattern_sarif(
    sarif: &mut serde_json::Value,
    diagnostics: &[fallow_config::WorkspaceDiagnostic],
) {
    let notifications = diagnostics
        .iter()
        .filter_map(|diagnostic| {
            let properties = if let Some((setting, pattern)) =
                diagnostic.kind.unmatched_config_pattern()
            {
                serde_json::json!({ "setting": setting, "pattern": pattern })
            } else if let Some((rule, flag, rules)) = diagnostic.kind.requested_rule_off() {
                let mut properties =
                    serde_json::json!({ "setting": "rules", "rule": rule, "flag": flag });
                if !rules.is_empty() {
                    properties["rules"] = serde_json::json!(rules);
                }
                properties
            } else if let Some((package, findings)) = diagnostic.kind.public_package_candidate() {
                serde_json::json!({
                    "setting": "publicPackages",
                    "package": package,
                    "findings": findings,
                })
            } else if let Some((pattern, files, rules, reason)) =
                diagnostic.kind.unmatched_override_glob()
            {
                serde_json::json!({
                    "setting": "overrides",
                    "pattern": pattern,
                    "files": files,
                    "rules": rules,
                    "reason": reason,
                })
            } else {
                let (rule, files, reason) = diagnostic.kind.ineffective_override()?;
                serde_json::json!({
                    "setting": "overrides",
                    "rule": rule,
                    "files": files,
                    "reason": reason,
                })
            };
            Some(serde_json::json!({
                "level": "note",
                "descriptor": { "id": diagnostic.kind.id() },
                "message": { "text": diagnostic.message },
                "properties": properties
            }))
        })
        .collect::<Vec<_>>();
    if notifications.is_empty() {
        return;
    }
    let Some(run) = sarif
        .get_mut("runs")
        .and_then(serde_json::Value::as_array_mut)
        .and_then(|runs| runs.first_mut())
        .and_then(serde_json::Value::as_object_mut)
    else {
        return;
    };
    let invocations = run
        .entry("invocations")
        .or_insert_with(|| serde_json::json!([{"executionSuccessful": true}]));
    if let Some(invocation) = invocations
        .as_array_mut()
        .and_then(|invocations| invocations.first_mut())
        .and_then(serde_json::Value::as_object_mut)
    {
        invocation.insert(
            "toolConfigurationNotifications".to_string(),
            serde_json::Value::Array(notifications),
        );
    }
}

/// Re-render a stored JSON envelope as SARIF without repeating analysis.
/// `quiet` removes the stderr note about default rule levels. `mutation` adds
/// the run of the survived mutants after the analysis runs.
#[expect(
    clippy::too_many_arguments,
    reason = "the saved render passes its parsed context without rebuilding it"
)]
pub fn print_envelope_sarif_with_config(
    kind: EnvelopeKind,
    envelope: &serde_json::Value,
    root: &Path,
    report_config: ConfigFlags<'_>,
    resolver: Option<&OwnershipResolver>,
    quiet: bool,
    mutation: Option<&MutationEvidence>,
) -> ExitCode {
    let mut sarif =
        envelope_sarif_document_with_context(kind, envelope, root, report_config, resolver);
    if !quiet && !saved_report_config_found(root, report_config) {
        note_default_rule_levels(&sarif, root);
    }
    super::sarif_mutation::append_mutation_run(&mut sarif, mutation, root);
    emit_json(&sarif, "SARIF")
}

/// Say on stderr when the default rules set a SARIF rule default level that
/// differs from the saved level of one of its findings.
///
/// Without a config, the dead-code rule default levels come from the default
/// rules. The saved findings keep their own level, so a difference shows that
/// the original run used other rules.
fn note_default_rule_levels(sarif: &serde_json::Value, root: &Path) {
    let runs = sarif
        .get("runs")
        .and_then(serde_json::Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let mut defaults = BTreeMap::new();
    for rule in runs
        .iter()
        .filter_map(|run| run.pointer("/tool/driver/rules"))
        .filter_map(serde_json::Value::as_array)
        .flatten()
    {
        if let (Some(id), Some(level)) = (
            rule.get("id").and_then(serde_json::Value::as_str),
            rule.pointer("/defaultConfiguration/level")
                .and_then(serde_json::Value::as_str),
        ) {
            defaults.insert(id, level);
        }
    }
    let changed: std::collections::BTreeSet<&str> = runs
        .iter()
        .filter_map(|run| run.get("results").and_then(serde_json::Value::as_array))
        .flatten()
        .filter_map(|result| {
            let id = result.get("ruleId")?.as_str()?;
            let level = result.get("level")?.as_str()?;
            (is_dead_code_rule_id(id) && defaults.get(id).is_some_and(|found| *found != level))
                .then_some(id)
        })
        .collect();
    if changed.is_empty() {
        return;
    }
    eprintln!(
        "note: no fallow config found for {}, so the default rules set the SARIF rule default \
         levels. They differ from the saved finding levels for {}. Pass --config with the \
         config of the original run.",
        root.display(),
        changed.into_iter().collect::<Vec<_>>().join(", ")
    );
}

#[cfg(test)]
fn envelope_sarif_document(
    kind: EnvelopeKind,
    envelope: &serde_json::Value,
    root: &Path,
) -> serde_json::Value {
    envelope_sarif_document_with_config(kind, envelope, root, ConfigFlags::default())
}

#[cfg(test)]
fn envelope_sarif_document_with_config(
    kind: EnvelopeKind,
    envelope: &serde_json::Value,
    root: &Path,
    report_config: ConfigFlags<'_>,
) -> serde_json::Value {
    envelope_sarif_document_with_context(kind, envelope, root, report_config, None)
}

fn envelope_sarif_document_with_context(
    kind: EnvelopeKind,
    envelope: &serde_json::Value,
    root: &Path,
    report_config: ConfigFlags<'_>,
    resolver: Option<&OwnershipResolver>,
) -> serde_json::Value {
    if let Some(results) = saved_dead_code_results(kind, envelope) {
        let rules = saved_report_rules(envelope, root, report_config);
        let mut sarif = api_sarif_document(&results, root, &rules);
        if let Some(type_aware) = envelope_type_aware(envelope) {
            annotate_type_aware_sarif_value(&mut sarif, type_aware);
        }
        annotate_config_pattern_sarif(
            &mut sarif,
            &super::config_pattern_text::envelope_diagnostics(envelope),
        );
        annotate_saved_sarif_grouping(&mut sarif, kind, resolver);
        return sarif;
    }
    if kind == EnvelopeKind::Duplication
        && let Ok(report) = DuplicationReport::deserialize(envelope)
    {
        let sarif = resolver.map_or_else(
            || fallow_output::build_duplication_sarif(&report, root, &sarif_rule),
            |resolver| {
                fallow_output::build_grouped_duplication_sarif(
                    &report,
                    root,
                    &sarif_rule,
                    |group| super::duplication_grouping::largest_owner(group, root, resolver),
                )
            },
        );
        return sarif;
    }
    if kind == EnvelopeKind::Health
        && let Some(report) = fallow_output::health_report_from_saved_value(envelope)
    {
        let mut sarif = api_health_sarif_document(&report, root);
        if let Some(type_aware) = envelope_type_aware(envelope) {
            annotate_type_aware_sarif_value(&mut sarif, type_aware);
        }
        annotate_saved_sarif_grouping(&mut sarif, kind, resolver);
        return sarif;
    }
    if kind == EnvelopeKind::Audit
        && let Some(mut sarif) = saved_audit_sarif(envelope, root, report_config)
    {
        annotate_saved_sarif_grouping(&mut sarif, kind, resolver);
        return sarif;
    }
    if kind == EnvelopeKind::Combined
        && let Some(mut sarif) = saved_combined_sarif(envelope, root, report_config)
    {
        annotate_saved_sarif_grouping(&mut sarif, kind, resolver);
        return sarif;
    }
    if kind == EnvelopeKind::Security
        && let Some(sarif) = saved_security_sarif(envelope, root)
    {
        return sarif;
    }

    let mut sarif = annotation_sarif_document(kind, envelope, root, report_config);
    annotate_saved_sarif_grouping(&mut sarif, kind, resolver);
    sarif
}

fn saved_security_sarif(envelope: &serde_json::Value, root: &Path) -> Option<serde_json::Value> {
    let findings = Vec::<SecurityFinding>::deserialize(envelope.get("security_findings")?).ok()?;
    Some(crate::security::build_security_sarif(
        &findings,
        envelope.get("gate"),
        root,
    ))
}

fn annotation_sarif_document(
    kind: EnvelopeKind,
    envelope: &serde_json::Value,
    root: &Path,
    report_config: ConfigFlags<'_>,
) -> serde_json::Value {
    let options = resolve_render_options(root);
    let annotations = collect_annotations(kind, envelope, options.pm);
    let mut sarif = envelope_sarif_base_with_config(kind, envelope, root, report_config);
    let rule_order = sarif_rule_ids(&sarif);
    let mut rules = sarif_rules_by_id(&sarif);
    let mut results = Vec::with_capacity(annotations.len());
    let mut sources = fallow_output::SarifSourceSnippetCache::with_root(root);

    for annotation in annotations {
        let rule_id = annotation.rule_id;
        let fallback_level = annotation_level(annotation.level);
        let level = if is_dead_code_rule_id(rule_id) {
            rules
                .get(rule_id)
                .and_then(|rule| {
                    rule.pointer("/defaultConfiguration/level")
                        .and_then(serde_json::Value::as_str)
                })
                .unwrap_or(fallback_level)
        } else {
            fallback_level
        }
        .to_string();
        rules
            .entry(rule_id.to_owned())
            .or_insert_with(|| sarif_rule(rule_id, &annotation.title, &level));

        let uri = options.rebase.apply(&annotation.path);
        let region = annotation.line.map(|line| {
            let line = line.clamp(1, u64::from(u32::MAX)) as u32;
            let col = annotation.col.unwrap_or(1).clamp(1, u64::from(u32::MAX)) as u32;
            (line, col)
        });
        let message = format!("{}: {}", annotation.title, annotation.message);
        let mut result = build_sarif_result(SarifResultInput {
            rule_id,
            level: &level,
            message: &message,
            uri: &uri,
            region,
            snippet: None,
        });
        // The fingerprint above hashes the byte column. Only the shown column
        // counts UTF-16 code units.
        if let Some((line, col)) = region
            && let Some(start) =
                result.pointer_mut("/locations/0/physicalLocation/region/startColumn")
        {
            *start =
                serde_json::json!(sources.start_column(Path::new(&annotation.path), line, col - 1));
        }
        if let Some(end_line) = annotation.end_line
            && let Some(region) = result
                .pointer_mut("/locations/0/physicalLocation/region")
                .and_then(serde_json::Value::as_object_mut)
        {
            let start_line = region
                .get("startLine")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(1);
            region.insert(
                "endLine".to_string(),
                serde_json::json!(end_line.clamp(start_line, u64::from(u32::MAX)) as u32),
            );
        }
        results.push(result);
    }

    if let Some(driver) = sarif.pointer_mut("/runs/0/tool/driver") {
        let mut ordered_rules = Vec::with_capacity(rules.len());
        for id in rule_order {
            if let Some(rule) = rules.remove(&id) {
                ordered_rules.push(rule);
            }
        }
        ordered_rules.extend(rules.into_values());
        driver["rules"] = serde_json::Value::Array(ordered_rules);
    }
    fallow_output::ensure_unique_result_fingerprints(&mut results);
    if let Some(run_results) = sarif.pointer_mut("/runs/0/results") {
        *run_results = serde_json::Value::Array(results);
    }
    if let Some(type_aware) = envelope_type_aware(envelope) {
        annotate_type_aware_sarif_value(&mut sarif, type_aware);
    }
    sarif
}

fn saved_audit_sarif(
    envelope: &serde_json::Value,
    root: &Path,
    report_config: ConfigFlags<'_>,
) -> Option<serde_json::Value> {
    let rules = saved_report_rules(envelope, root, report_config);
    let mut dead_code = parse_optional_section::<AnalysisResults>(envelope, "/dead_code")
        .ok()?
        .map(|results| api_sarif_document(&results, root, &rules));
    if let Some(sarif) = dead_code.as_mut() {
        if let Some(type_aware) = envelope_type_aware(envelope) {
            annotate_type_aware_sarif_value(sarif, type_aware);
        }
        annotate_config_pattern_sarif(
            sarif,
            &super::config_pattern_text::envelope_diagnostics(envelope),
        );
    }
    let duplication = parse_optional_section::<DuplicationReport>(envelope, "/duplication").ok()?;
    let health = match envelope.pointer("/complexity") {
        Some(value) => Some(api_health_sarif_document(
            &fallow_output::health_report_from_saved_value(value)?,
            root,
        )),
        None => None,
    };
    // A malformed diff-risk section drops only that run. The section is newer
    // than the others, so it must not cost the dead-code, duplication and
    // health runs of a saved report.
    let diff_risk = parse_optional_section::<fallow_output::DiffRiskReport>(envelope, "/diff_risk")
        .ok()
        .flatten();
    let clone_grades = audit_clone_sarif_grades_of(envelope);
    let selected_runs = saved_audit_selected_runs(
        envelope,
        fallow_output::audit_output::AuditSarifSelectedRuns {
            dead_code: dead_code.is_some(),
            duplication: duplication.is_some(),
            health: health.is_some(),
        },
        diff_risk.as_ref().is_some_and(|report| !report.is_empty()),
    );
    Some(fallow_output::audit_output::build_audit_sarif(
        fallow_output::audit_output::AuditSarifOutputInput {
            dead_code: dead_code.as_ref(),
            duplication: duplication
                .as_ref()
                .map(|report| fallow_output::DuplicationSarifInput {
                    audit: Some(&clone_grades),
                    ..api_duplication_sarif_input(report, root)
                }),
            health: health.as_ref(),
            diff_risk: diff_risk.as_ref(),
            selected_runs,
        },
    ))
}

/// Determine which sub-analyses belong in the SARIF runs of a saved audit.
///
/// A skipped comparison never synthesizes clean runs. When any analysis or
/// diff-risk section is present, only the present sections contribute runs.
/// When all sections are absent, the envelope must prove a clean zero-file
/// comparison before fallback runs are added.
fn saved_audit_selected_runs(
    envelope: &serde_json::Value,
    present: fallow_output::audit_output::AuditSarifSelectedRuns,
    has_diff_risk: bool,
) -> fallow_output::audit_output::AuditSarifSelectedRuns {
    if envelope
        .pointer("/gate_outcomes/audit-verdict/status")
        .and_then(serde_json::Value::as_str)
        == Some("skipped")
    {
        return fallow_output::audit_output::AuditSarifSelectedRuns::default();
    }
    if present.dead_code || present.duplication || present.health || has_diff_risk {
        return present;
    }
    saved_empty_audit_selected_runs(envelope).unwrap_or_default()
}

fn saved_empty_audit_selected_runs(
    envelope: &serde_json::Value,
) -> Option<fallow_output::audit_output::AuditSarifSelectedRuns> {
    if envelope.get("changed_files_count")?.as_u64() != Some(0) {
        return None;
    }
    if envelope.get("verdict")?.as_str() != Some("pass") {
        return None;
    }
    if let Some(gate) = envelope.pointer("/gate_outcomes/audit-verdict")
        && gate.get("status").and_then(serde_json::Value::as_str) != Some("pass")
    {
        return None;
    }
    let summary = envelope.get("summary")?.as_object()?;
    for required_zero in [
        "dead_code_findings",
        "complexity_findings",
        "duplication_clone_groups",
    ] {
        if summary.get(required_zero)?.as_u64() != Some(0) {
            return None;
        }
    }
    if summary.get("dead_code_has_errors")?.as_bool() != Some(false) {
        return None;
    }
    for optional_zero in [
        "invalid_suppression_marker_findings",
        "invalid_threshold_override_findings",
    ] {
        if let Some(value) = summary.get(optional_zero)
            && value.as_u64() != Some(0)
        {
            return None;
        }
    }
    let optional_bool = |field: &str| match summary.get(field) {
        None => Some(false),
        Some(value) => value.as_bool(),
    };
    Some(fallow_output::audit_output::AuditSarifSelectedRuns {
        dead_code: !optional_bool("dead_code_skipped")?,
        duplication: !optional_bool("duplication_skipped")?,
        health: !optional_bool("complexity_skipped")?,
    })
}

fn saved_combined_sarif(
    envelope: &serde_json::Value,
    root: &Path,
    report_config: ConfigFlags<'_>,
) -> Option<serde_json::Value> {
    let rules = saved_report_rules(envelope, root, report_config);
    let dead_code = parse_optional_section::<AnalysisResults>(envelope, "/check").ok()?;
    let duplication = parse_optional_section::<DuplicationReport>(envelope, "/duplication").ok()?;
    let health = match envelope.pointer("/health") {
        Some(value) => Some(fallow_output::health_report_from_saved_value(value)?),
        None => None,
    };

    let mut combined = SarifDocument::without_runs();
    if let Some(results) = &dead_code {
        let mut sarif = dead_code_sarif_document(results, root, &rules);
        if let Some(type_aware) = envelope_type_aware(envelope) {
            annotate_type_aware_sarif_value(sarif.envelope_mut(), type_aware);
        }
        annotate_config_pattern_sarif(
            sarif.envelope_mut(),
            &super::config_pattern_text::envelope_diagnostics(envelope),
        );
        combined.append_runs(sarif, fallow_output::SARIF_CATEGORY_DEAD_CODE);
    }
    if let Some(report) = &duplication {
        let input = api_duplication_sarif_input(report, root);
        // Code scanning closes the alerts of a category only when an upload has
        // a run for it, so a report without findings gives an empty run.
        let sarif = fallow_output::duplication_run_sarif_document(input).unwrap_or_else(|| {
            fallow_output::duplication_sarif_document(input.report, input.root, input.rule_builder)
        });
        combined.append_runs(sarif, fallow_output::SARIF_CATEGORY_DUPLICATION);
    }
    if let Some(report) = &health {
        combined.append_runs(
            health_sarif_document(report, root),
            fallow_output::SARIF_CATEGORY_HEALTH,
        );
    }
    Some(combined.to_value())
}

/// Write a serialized SARIF document to `--sarif-file`, print its status or
/// error, and record the request outcome.
///
/// A failed write gives the run exit code 2, and the report still prints. A
/// reader that closes its pipe early got what it wanted, as on stdout, so that
/// failure is a warning and does not change the exit code.
pub fn write_sarif_document_to_file(
    sarif_path: &Path,
    quiet: bool,
    document: &impl serde::Serialize,
) {
    match write_sarif_document(sarif_path, document) {
        Ok(()) => {
            if !quiet {
                eprintln!("SARIF output written to {}", sarif_path.display());
            }
            crate::requests::record_sarif_file_applied(sarif_path);
        }
        Err(failure) => {
            let message = failure.message(sarif_path);
            if failure.is_closed_reader() {
                eprintln!("Warning: {message}");
            } else {
                eprintln!("Error: {message}");
                crate::requests::unwritten_report_file();
            }
            crate::requests::record_sarif_file_failure(sarif_path, failure.reason(), message);
        }
    }
}

/// Why a `--sarif-file` write did not happen, with the prose each case needs.
///
/// One source for the stderr line and the envelope message, so a log a human
/// read and a report a script read cannot state different remedies.
enum SarifWriteFailure {
    /// The target file could not be created, with the directory-creation error
    /// when that is what stopped it.
    Create {
        error: String,
        directory_failed: bool,
    },
    /// The document could not be serialized into the created file.
    Serialize { error: String },
    /// The created file did not take all bytes of the document.
    Write { error: String, closed_reader: bool },
}

impl From<serde_json::Error> for SarifWriteFailure {
    /// The document streams to its target, so a write can fail in the middle
    /// of the serialization.
    fn from(error: serde_json::Error) -> Self {
        if error.is_io() {
            return Self::write(&error.into());
        }
        Self::Serialize {
            error: error.to_string(),
        }
    }
}

impl SarifWriteFailure {
    fn write(error: &std::io::Error) -> Self {
        Self::Write {
            error: error.to_string(),
            closed_reader: error.kind() == std::io::ErrorKind::BrokenPipe,
        }
    }

    /// Whether the reader of a pipe closed it before the end of the document.
    const fn is_closed_reader(&self) -> bool {
        matches!(
            self,
            Self::Write {
                closed_reader: true,
                ..
            }
        )
    }

    fn reason(&self) -> &'static str {
        match self {
            Self::Create {
                directory_failed: true,
                ..
            } => "directory-create-failed",
            Self::Create { .. } | Self::Write { .. } => "write-failed",
            Self::Serialize { .. } => "serialize-failed",
        }
    }

    fn message(&self, sarif_path: &Path) -> String {
        let path = sarif_path.display();
        match self {
            Self::Create {
                error,
                directory_failed: true,
            } => format!(
                "failed to create the directory for SARIF file '{path}' ({error}), so nothing \
                 was written there. Anything reading that path, including code scanning, \
                 receives no findings from this run. Create the directory first, or point \
                 --sarif-file at a writable location."
            ),
            Self::Create {
                error,
                directory_failed: false,
            } => format!(
                "failed to write SARIF file '{path}': {error}. Anything reading that path, \
                 including code scanning, receives no findings from this run. Check the \
                 directory exists and is writable."
            ),
            Self::Serialize { error } => format!(
                "failed to serialize SARIF output for '{path}': {error}. The report \
                 is not in that file, so anything reading that path receives no findings from \
                 this run. Rerun, and report this if it persists."
            ),
            Self::Write { error, .. } => format!(
                "failed to write SARIF file '{path}': {error}. The report is not in that \
                 file, so anything reading that path, including code scanning, receives no \
                 findings from this run. Check the available disk space and the directory permissions."
            ),
        }
    }
}

fn write_sarif_document(
    sarif_path: &Path,
    document: &impl serde::Serialize,
) -> Result<(), SarifWriteFailure> {
    let file = fallow_engine::write_guard::stage_file(
        sarif_path,
        fallow_engine::write_guard::WriteTarget::Path,
    )
    .map_err(|e| SarifWriteFailure::Create {
        directory_failed: e.is_directory(),
        error: e.to_string(),
    })?;
    // The document reads source lines while it is written, and the file can
    // be one of those sources. The file gets its new content at the commit.
    stream_sarif(file, document)?
        .commit()
        .map_err(|error| SarifWriteFailure::write(&error))
}

/// Write the document to `target` and return the target when it has all bytes.
fn stream_sarif<W: std::io::Write>(
    target: W,
    document: &impl serde::Serialize,
) -> Result<W, SarifWriteFailure> {
    let mut writer = std::io::BufWriter::new(target);
    fallow_output::write_json(&mut writer, document, true)?;
    writer
        .into_inner()
        .map_err(|error| SarifWriteFailure::write(error.error()))
}

fn parse_optional_section<T: serde::de::DeserializeOwned>(
    envelope: &serde_json::Value,
    pointer: &str,
) -> Result<Option<T>, serde_json::Error> {
    let Some(value) = envelope.pointer(pointer) else {
        return Ok(None);
    };
    T::deserialize(value).map(Some)
}

fn annotate_saved_sarif_grouping(
    sarif: &mut serde_json::Value,
    kind: EnvelopeKind,
    resolver: Option<&OwnershipResolver>,
) {
    let Some(resolver) = resolver else {
        return;
    };
    let property = match kind {
        EnvelopeKind::Health | EnvelopeKind::Duplication => "group",
        _ => "owner",
    };
    fallow_output::annotate_sarif_results(sarif, property, owner_of_uri(resolver));
}

pub(super) fn envelope_rule_level_with_config(
    kind: EnvelopeKind,
    envelope: &serde_json::Value,
    rule_id: &str,
    root: &Path,
    report_config: ConfigFlags<'_>,
) -> Option<String> {
    envelope_sarif_base_with_config(kind, envelope, root, report_config)
        .pointer("/runs/0/tool/driver/rules")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .find(|rule| rule.get("id").and_then(serde_json::Value::as_str) == Some(rule_id))
        .and_then(|rule| {
            rule.pointer("/defaultConfiguration/level")
                .and_then(serde_json::Value::as_str)
        })
        .map(str::to_owned)
}

fn saved_dead_code_results(
    kind: EnvelopeKind,
    envelope: &serde_json::Value,
) -> Option<AnalysisResults> {
    if !kind.is_dead_code_family() {
        return None;
    }
    let mut results = AnalysisResults::deserialize(envelope).ok()?;
    // Grouped saved envelopes are flattened in group order. Match the
    // analyzer's canonical ordering before rendering the typed SARIF path.
    results.sort();
    Some(results)
}

/// Whether `report --from` finds a config for the rules it falls back to.
fn saved_report_config_found(root: &Path, report_config: ConfigFlags<'_>) -> bool {
    report_config.explicit(root).is_some() || report_config.discovered(root).is_some()
}

/// Say on stderr when saved dead-code findings without a severity take their
/// level from the default rules, because no config was found.
///
/// A report from an older version has no `effective_severity`. Its levels then
/// come from the configured rules. Without a config, the default rules can
/// change the level that the original run had.
pub fn note_saved_severity_fallback(
    kind: EnvelopeKind,
    envelope: &serde_json::Value,
    root: &Path,
    report_config: ConfigFlags<'_>,
) {
    let section = match kind {
        EnvelopeKind::DeadCode | EnvelopeKind::Architecture => Some(envelope),
        EnvelopeKind::Audit => envelope.get("dead_code"),
        EnvelopeKind::Combined => envelope.get("check"),
        EnvelopeKind::Duplication
        | EnvelopeKind::Health
        | EnvelopeKind::Security
        | EnvelopeKind::Fix => None,
    };
    let Some(results) = section.and_then(|value| AnalysisResults::deserialize(value).ok()) else {
        return;
    };
    let missing = fallow_engine::dead_code::findings_without_severity(results);
    if missing == 0 || saved_report_config_found(root, report_config) {
        return;
    }
    let (noun, verb) = if missing == 1 {
        ("finding", "carries")
    } else {
        ("findings", "carry")
    };
    eprintln!(
        "note: no fallow config found for {}; {missing} {noun} in the saved report {verb} no \
         severity (saved by an older fallow version), so the default rules set their level. \
         Pass --config with the config of the original run.",
        root.display(),
    );
}

/// The rules that set the levels of a saved report.
///
/// Production mode turns the dev and optional dependency rules off after the
/// config loads. The config of the project does not show a `--production` run,
/// so the saved dead-code section states it.
pub(super) fn saved_report_rules(
    envelope: &serde_json::Value,
    root: &Path,
    report_config: ConfigFlags<'_>,
) -> RulesConfig {
    let mut rules = report_config
        .explicit(root)
        .or_else(|| report_config.discovered(root))
        .map(|config| config.rules)
        .unwrap_or_default();
    let production = ["/production", "/check/production", "/dead_code/production"]
        .into_iter()
        .any(|pointer| envelope.pointer(pointer) == Some(&serde_json::Value::Bool(true)));
    if production {
        rules.unused_dev_dependencies = Severity::Off;
        rules.unused_optional_dependencies = Severity::Off;
    }
    rules
}

fn envelope_sarif_base_with_config(
    kind: EnvelopeKind,
    envelope: &serde_json::Value,
    root: &Path,
    report_config: ConfigFlags<'_>,
) -> serde_json::Value {
    let rules = saved_report_rules(envelope, root, report_config);
    match kind {
        EnvelopeKind::DeadCode | EnvelopeKind::Architecture => {
            api_sarif_document(&AnalysisResults::default(), root, &rules)
        }
        EnvelopeKind::Duplication => {
            fallow_output::build_duplication_sarif(&DuplicationReport::default(), root, &sarif_rule)
        }
        EnvelopeKind::Health => {
            api_health_sarif_document(&fallow_output::HealthReport::default(), root)
        }
        EnvelopeKind::Audit | EnvelopeKind::Combined => {
            let mut document = api_sarif_document(&AnalysisResults::default(), root, &rules);
            merge_sarif_rules(
                &mut document,
                &fallow_output::build_duplication_sarif(
                    &DuplicationReport::default(),
                    root,
                    &sarif_rule,
                ),
            );
            merge_sarif_rules(
                &mut document,
                &api_health_sarif_document(&fallow_output::HealthReport::default(), root),
            );
            document
        }
        EnvelopeKind::Security | EnvelopeKind::Fix => build_sarif_document(
            SarifDocumentInput {
                rules: Vec::new(),
                tool_version: env!("CARGO_PKG_VERSION"),
            },
            |_| {},
        )
        .to_value(),
    }
}

fn merge_sarif_rules(target: &mut serde_json::Value, source: &serde_json::Value) {
    let mut rules = sarif_rules_by_id(target);
    for (id, rule) in sarif_rules_by_id(source) {
        rules.entry(id).or_insert(rule);
    }
    if let Some(driver) = target.pointer_mut("/runs/0/tool/driver") {
        driver["rules"] = serde_json::Value::Array(rules.into_values().collect());
    }
}

fn sarif_rules_by_id(document: &serde_json::Value) -> BTreeMap<String, serde_json::Value> {
    document
        .pointer("/runs/0/tool/driver/rules")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|rule| {
            rule.get("id")
                .and_then(serde_json::Value::as_str)
                .map(|id| (id.to_string(), rule.clone()))
        })
        .collect()
}

fn sarif_rule_ids(document: &serde_json::Value) -> Vec<String> {
    document
        .pointer("/runs/0/tool/driver/rules")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|rule| {
            rule.get("id")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        })
        .collect()
}

pub(super) fn is_dead_code_rule_id(rule_id: &str) -> bool {
    fallow_output::finding_output_contracts()
        .any(|contract| contract.sarif_rule_ids.iter().any(|id| id == rule_id))
        || rule_id == "fallow/missing-suppression-reason"
}

const fn annotation_level(level: AnnotationLevel) -> &'static str {
    match level {
        AnnotationLevel::Error => "error",
        AnnotationLevel::Warning => "warning",
        AnnotationLevel::Notice => "note",
    }
}

fn envelope_type_aware(envelope: &serde_json::Value) -> Option<&serde_json::Value> {
    envelope
        .pointer("/_meta/type_aware")
        .or_else(|| envelope.pointer("/_meta/check/type_aware"))
}

/// Resolves the owner of a result from its URI.
fn owner_of_uri(resolver: &OwnershipResolver) -> impl Fn(&str) -> String + '_ {
    |uri| {
        let decoded = fallow_output::decode_sarif_uri(uri);
        grouping::resolve_owner(Path::new(&decoded), Path::new(""), resolver)
    }
}

pub(super) fn print_sarif(
    results: &AnalysisResults,
    root: &Path,
    rules: &RulesConfig,
    type_aware: Option<&fallow_types::envelope::TypeAwareMeta>,
    workspace_diagnostics: &[fallow_config::WorkspaceDiagnostic],
) -> ExitCode {
    let mut sarif = dead_code_sarif_document(results, root, rules);
    annotate_type_aware_sarif(sarif.envelope_mut(), type_aware);
    annotate_config_pattern_sarif(sarif.envelope_mut(), workspace_diagnostics);
    emit_json(&sarif, "SARIF")
}

/// Print SARIF output with owner properties added to each result.
pub(super) fn print_grouped_sarif(
    results: &AnalysisResults,
    root: &Path,
    rules: &RulesConfig,
    resolver: &OwnershipResolver,
    type_aware: Option<&fallow_types::envelope::TypeAwareMeta>,
    workspace_diagnostics: &[fallow_config::WorkspaceDiagnostic],
) -> ExitCode {
    let mut sarif = dead_code_sarif_document(results, root, rules)
        .with_result_property("owner", owner_of_uri(resolver));
    annotate_type_aware_sarif(sarif.envelope_mut(), type_aware);
    annotate_config_pattern_sarif(sarif.envelope_mut(), workspace_diagnostics);
    emit_json(&sarif, "SARIF")
}

pub(super) fn print_duplication_sarif(report: &DuplicationReport, root: &Path) -> ExitCode {
    let sarif = fallow_output::duplication_sarif_document(report, root, &sarif_rule);
    emit_json(&sarif, "SARIF")
}

pub(super) fn print_grouped_duplication_sarif(
    report: &DuplicationReport,
    root: &Path,
    resolver: &OwnershipResolver,
) -> ExitCode {
    let sarif =
        fallow_output::grouped_duplication_sarif_document(report, root, &sarif_rule, |group| {
            super::duplication_grouping::largest_owner(group, root, resolver)
        });
    emit_json(&sarif, "SARIF")
}

#[must_use]
pub fn api_health_sarif_document(
    report: &fallow_output::HealthReport,
    root: &Path,
) -> serde_json::Value {
    health_sarif_document(report, root).to_value()
}

/// The health SARIF document, with the rule definitions of the explain
/// module.
#[must_use]
pub fn health_sarif_document<'a>(
    report: &'a fallow_output::HealthReport,
    root: &'a Path,
) -> SarifDocument<'a> {
    fallow_output::health_sarif_document(report, root, &sarif_rule)
}

pub(super) fn print_health_sarif(
    report: &fallow_output::HealthReport,
    root: &Path,
    type_aware: Option<&fallow_types::envelope::TypeAwareMeta>,
) -> ExitCode {
    let mut sarif = health_sarif_document(report, root);
    annotate_type_aware_sarif(sarif.envelope_mut(), type_aware);
    emit_json(&sarif, "SARIF")
}

pub(super) fn print_grouped_health_sarif(
    report: &fallow_output::HealthReport,
    root: &Path,
    resolver: &OwnershipResolver,
    type_aware: Option<&fallow_types::envelope::TypeAwareMeta>,
) -> ExitCode {
    let mut sarif =
        health_sarif_document(report, root).with_result_property("group", owner_of_uri(resolver));
    annotate_type_aware_sarif(sarif.envelope_mut(), type_aware);
    emit_json(&sarif, "SARIF")
}

#[cfg(test)]
mod tests {
    use super::*;
    use fallow_types::output_dead_code::UnusedFileFinding;
    use fallow_types::results::UnusedFile;
    use std::path::PathBuf;

    fn rule_by_id<'a>(sarif: &'a serde_json::Value, id: &str) -> &'a serde_json::Value {
        sarif["runs"][0]["tool"]["driver"]["rules"]
            .as_array()
            .expect("SARIF rules")
            .iter()
            .find(|rule| rule["id"] == id)
            .expect("rule id")
    }

    #[test]
    fn config_patterns_become_configuration_notifications_live_and_saved() {
        let root = Path::new("/project");
        let diagnostics = vec![
            fallow_config::WorkspaceDiagnostic::new(
                root,
                root.to_path_buf(),
                fallow_config::WorkspaceDiagnosticKind::IgnoreFindingsPatternUnmatched {
                    pattern: "src/legcy/**".to_owned(),
                },
            ),
            fallow_config::WorkspaceDiagnostic::new(
                root,
                root.join("node_modules"),
                fallow_config::WorkspaceDiagnosticKind::NodeModulesMissing,
            ),
        ];
        let rules = RulesConfig::default();
        let mut live = api_sarif_document(&AnalysisResults::default(), root, &rules);
        annotate_config_pattern_sarif(&mut live, &diagnostics);
        let notifications = &live["runs"][0]["invocations"][0]["toolConfigurationNotifications"];
        assert_eq!(notifications.as_array().map(Vec::len), Some(1), "{live}");
        assert_eq!(notifications[0]["level"], "note");
        assert_eq!(
            notifications[0]["descriptor"]["id"],
            "ignore-findings-pattern-unmatched"
        );
        assert_eq!(notifications[0]["properties"]["setting"], "ignoreFindings");
        assert_eq!(notifications[0]["properties"]["pattern"], "src/legcy/**");

        // `fallow report --from` reads the same entries from the envelope.
        let envelope = serde_json::json!({
            "workspace_diagnostics": diagnostics,
        });
        let mut saved = api_sarif_document(&AnalysisResults::default(), root, &rules);
        annotate_config_pattern_sarif(
            &mut saved,
            &crate::report::config_pattern_text::envelope_diagnostics(&envelope),
        );
        assert_eq!(
            saved["runs"][0]["invocations"],
            live["runs"][0]["invocations"]
        );

        let mut empty = api_sarif_document(&AnalysisResults::default(), root, &rules);
        annotate_config_pattern_sarif(&mut empty, &diagnostics[1..]);
        assert!(empty["runs"][0].get("invocations").is_none());
    }

    #[test]
    fn sarif_rule_uses_fallback_for_unknown_rule() {
        let rule = sarif_rule("fallow/nonexistent", "fallback text", "warning");
        assert_eq!(rule["id"], "fallow/nonexistent");
        assert_eq!(rule["shortDescription"]["text"], "fallback text");
        assert!(rule.get("fullDescription").is_none());
        assert!(rule.get("helpUri").is_none());
    }

    #[test]
    fn saved_ci_rule_ids_have_one_registry_owner() {
        use fallow_types::rules::{RULES, RuleSurface};
        use serde_json::json;

        let registry: serde_json::Value =
            serde_json::from_str(include_str!("../../../../npm/fallow/rule-registry.json"))
                .unwrap();
        let mut ids = std::collections::BTreeSet::new();
        for row in registry["rules"].as_array().unwrap() {
            let id = row["rule_id"].as_str().unwrap();
            assert!(ids.insert(id), "duplicate registry row for {id}");
            for field in ["sarif_rule_ids", "codeclimate_check_names"] {
                for emitted in row[field].as_array().into_iter().flatten() {
                    assert_eq!(emitted, id, "{field} on {id}");
                }
            }
        }
        let mut check = json!({});
        for meta in fallow_types::finding_meta::result_finding_metas() {
            check[meta.result_key] = json!([{
                "path":"a.ts", "file":"a.ts", "effective_severity":"error", "line":2,
                "files":["a.ts"], "edges":[{"path":"a.ts"}], "locations":[{"path":"a.ts"}],
                "hops":[{"file":"a.ts"}], "imported_from":[{"path":"a.ts"}], "used_in":[{"path":"a.ts"}]
            }]);
        }
        check["stale_suppressions"] = json!([{}, {"missing_reason":true}]);
        let mut security = Vec::new();
        let mut styling = Vec::new();
        let mut audit = Vec::new();
        for row in RULES.iter().filter(|row| !row.inventory) {
            assert!(ids.contains(row.rule.report_id()), "{}", row.code);
            if row.surface() == Some(RuleSurface::Security) {
                security.push(json!({"category":row.code,"kind":"tainted-sink"}));
            } else if row.code.starts_with("css-") {
                styling.push(json!({"code":row.code}));
            } else if row.docs_category == "audit" {
                audit.push(json!({"rule":row.code}));
            }
        }
        let audit = json!({
            "dead_code":check,
            "complexity":{
                "findings":[{"exceeded":"both"},{"exceeded":"cognitive"},{"exceeded":"all"},{"exceeded":"file_lines"}],
                "styling_findings":styling, "targets":[{}],
                "runtime_coverage":{"findings":[{"verdict":"safe_to_delete"},{"verdict":"review_required"},
                    {"verdict":"low_traffic"},{"verdict":"coverage_unavailable"},{"verdict":"unknown"}]},
                "coverage_intelligence":{"findings":[{"recommendation":"add-test-or-split-before-merge"},
                    {"recommendation":"delete-after-confirming-owner"},{"recommendation":"review-before-changing"},
                    {"recommendation":"refactor-carefully-keep-behavior"}]}
            },
            "duplication":{"clone_groups":[{"instances":[{"file":"a.ts"},{"file":"b.ts"}]}],
                "range_marker_problems":[{"problem":"unmatched_end","path":"a.ts","line":2}]},
            "diff_risk":{"findings":audit}
        });
        let root = tempfile::tempdir().unwrap();
        for (kind, envelope, expected) in [
            (
                EnvelopeKind::Audit,
                audit,
                "fallow/high-cyclomatic-complexity",
            ),
            (
                EnvelopeKind::Security,
                json!({"security_findings":security}),
                "fallow/dangerous-html",
            ),
        ] {
            let sarif =
                annotation_sarif_document(kind, &envelope, root.path(), ConfigFlags::default());
            let rows = super::super::codeclimate::annotation_codeclimate_findings(
                kind,
                &envelope,
                root.path(),
                ConfigFlags::default(),
                None,
            );
            let results = sarif["runs"][0]["results"].as_array().unwrap();
            assert_eq!(results.len(), rows.len());
            assert!(rows.iter().any(|row| row.check_name == expected));
            for (result, row) in results.iter().zip(rows) {
                assert_eq!(result["ruleId"], row.check_name);
                assert!(ids.contains(row.check_name.as_str()), "{}", row.check_name);
            }
        }
    }

    #[test]
    fn stored_envelope_renders_sarif_with_semantic_provenance() {
        let envelope = serde_json::json!({
            "kind": "dead-code",
            "unused_exports": [{
                "path": "src/dead.ts",
                "line": 7,
                "col": 2,
                "export_name": "dead",
                "is_type_only": false,
                "is_re_export": false
            }],
            "_meta": {
                "type_aware": {
                    "backend": "typescript-go",
                    "queries": [{
                        "query_id": 1,
                        "capability": "symbol-use",
                        "status": "partial",
                        "assertion": "evidence-bounded",
                        "reason_code": "evidence-limit"
                    }, {
                        "query_id": 2,
                        "capability": "symbol-use",
                        "status": "partial",
                        "assertion": "evidence-bounded",
                        "reason_code": "evidence-limit"
                    }]
                }
            }
        });
        let manifest_dir = std::path::PathBuf::from(
            std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
        );
        let root = manifest_dir
            .parent()
            .and_then(Path::parent)
            .expect("workspace root");

        let sarif = envelope_sarif_document(EnvelopeKind::DeadCode, &envelope, root);

        assert_eq!(sarif["version"], "2.1.0");
        assert_eq!(
            sarif["runs"][0]["results"][0]["ruleId"],
            "fallow/unused-export"
        );
        assert_eq!(
            sarif["runs"][0]["properties"]["typeAware"]["backend"],
            "typescript-go"
        );
        assert_eq!(
            sarif["runs"][0]["invocations"][0]["toolExecutionNotifications"][0]["properties"]["reasonCode"],
            "evidence-limit"
        );
        assert_eq!(
            sarif["runs"][0]["invocations"][0]["toolExecutionNotifications"]
                .as_array()
                .map(Vec::len),
            Some(1)
        );
        assert_eq!(
            sarif["runs"][0]["invocations"][0]["toolExecutionNotifications"][0]["properties"]["queryCount"],
            2
        );
        assert_eq!(
            sarif["runs"][0]["invocations"][0]["toolExecutionNotifications"][0]["properties"]["queryIds"],
            serde_json::json!([1, 2])
        );
    }

    #[test]
    fn stored_dead_code_sarif_preserves_native_rule_contract() {
        let root = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            root.path().join(".fallowrc.json"),
            r#"{"rules":{"unused-file":"warn"}}"#,
        )
        .expect("write config");
        let mut results = AnalysisResults::default();
        results
            .unused_files
            .push(UnusedFileFinding::with_actions(UnusedFile {
                path: root.path().join("src/dead.ts"),
            }));
        let rules = RulesConfig {
            unused_files: Severity::Warn,
            ..RulesConfig::default()
        };
        let direct = api_sarif_document(&results, root.path(), &rules);
        let mut envelope = serde_json::to_value(&results).expect("serialize results");
        envelope["kind"] = serde_json::json!("dead-code");
        fallow_output::strip_root_prefix(&mut envelope, &format!("{}/", root.path().display()));

        let saved = envelope_sarif_document(EnvelopeKind::DeadCode, &envelope, root.path());

        assert_eq!(saved["runs"][0]["results"], direct["runs"][0]["results"]);
        assert_eq!(
            saved["runs"][0]["results"][0]["ruleId"],
            direct["runs"][0]["results"][0]["ruleId"]
        );
        assert_eq!(
            saved["runs"][0]["results"][0]["level"],
            direct["runs"][0]["results"][0]["level"]
        );
        assert_eq!(
            sarif_rule_ids(&saved),
            sarif_rule_ids(&direct),
            "saved rendering must preserve the native rule registry order"
        );
        let direct_rule = rule_by_id(&direct, "fallow/unused-file");
        let saved_rule = rule_by_id(&saved, "fallow/unused-file");
        assert_eq!(
            saved_rule["defaultConfiguration"],
            direct_rule["defaultConfiguration"]
        );
        assert_eq!(
            saved_rule["fullDescription"],
            direct_rule["fullDescription"]
        );
        assert_eq!(saved_rule["helpUri"], direct_rule["helpUri"]);
    }

    #[test]
    fn stored_sarif_uses_explicit_report_config() {
        let root = tempfile::tempdir().expect("root");
        std::fs::write(
            root.path().join(".fallowrc.json"),
            r#"{"rules":{"unused-file":"warn"}}"#,
        )
        .expect("write discovered config");
        let explicit = root.path().join("ci.json");
        std::fs::write(&explicit, r#"{"rules":{"unused-file":"error"}}"#)
            .expect("write explicit config");
        let envelope = serde_json::json!({
            "kind": "dead-code",
            "unused_files": [{"path": "src/dead.ts"}]
        });

        let saved = envelope_sarif_document_with_config(
            EnvelopeKind::DeadCode,
            &envelope,
            root.path(),
            ConfigFlags {
                path: Some(&explicit),
                ..ConfigFlags::default()
            },
        );

        assert_eq!(saved["runs"][0]["results"][0]["level"], "error");
    }

    /// A rendered saved report gives `startColumn` in UTF-16 code units, but
    /// the fingerprint keeps the byte column, so the alert of an existing
    /// finding stays open under the same identity (issue #4405).
    #[test]
    fn annotation_sarif_counts_utf16_columns_and_keeps_byte_fingerprints() {
        let line = "/* \u{e9} \u{1f600} */ export const shared = () => 1;";
        let byte_col = line.find("export").expect("token");
        let envelope = serde_json::json!({
            "kind": "duplication",
            "clone_groups": [{
                "instances": [
                    {"file": "src/a.ts", "start_line": 1, "end_line": 1, "start_col": byte_col, "end_col": line.len()},
                    {"file": "src/b.ts", "start_line": 1, "end_line": 1, "start_col": 0, "end_col": 10}
                ],
                "token_count": 10,
                "line_count": 1
            }]
        });
        let with_source = tempfile::tempdir().expect("root");
        std::fs::create_dir_all(with_source.path().join("src")).expect("create src");
        std::fs::write(with_source.path().join("src/a.ts"), format!("{line}\n")).expect("write");
        let without_source = tempfile::tempdir().expect("root");

        let first = |root: &Path| {
            let sarif = annotation_sarif_document(
                EnvelopeKind::Duplication,
                &envelope,
                root,
                ConfigFlags::default(),
            );
            let result = sarif["runs"][0]["results"]
                .as_array()
                .and_then(|results| {
                    results.iter().find(|result| {
                        result.pointer("/locations/0/physicalLocation/artifactLocation/uri")
                            == Some(&serde_json::json!("src/a.ts"))
                    })
                })
                .cloned()
                .expect("result for src/a.ts");
            (
                result
                    .pointer("/locations/0/physicalLocation/region/startColumn")
                    .cloned(),
                result["partialFingerprints"].clone(),
            )
        };
        let (utf16_column, utf16_fingerprints) = first(with_source.path());
        let (byte_column, byte_fingerprints) = first(without_source.path());

        assert_eq!(utf16_column, Some(serde_json::json!(12)));
        assert_eq!(byte_column, Some(serde_json::json!(byte_col + 1)));
        assert_eq!(utf16_fingerprints, byte_fingerprints);
    }

    #[test]
    fn stored_sarif_clamps_invalid_regions() {
        let envelope = serde_json::json!({
            "kind": "dead-code",
            "unused_exports": [{
                "path": "src/dead.ts",
                "line": 0,
                "col": 0,
                "export_name": "dead",
                "is_type_only": false,
                "is_re_export": false
            }]
        });
        let root = PathBuf::from("/project");

        let saved = envelope_sarif_document(EnvelopeKind::DeadCode, &envelope, &root);
        let region = &saved["runs"][0]["results"][0]["locations"][0]["physicalLocation"]["region"];

        assert_eq!(region["startLine"], 1);
        assert_eq!(region["startColumn"], 1);
    }

    #[test]
    fn saved_sarif_decode_preserves_malformed_fallbacks() {
        let root = tempfile::tempdir().expect("root");
        for (kind, envelope) in [
            (
                EnvelopeKind::DeadCode,
                serde_json::json!({"unused_files": false}),
            ),
            (
                EnvelopeKind::Duplication,
                serde_json::json!({"clone_groups": false}),
            ),
            (
                EnvelopeKind::Security,
                serde_json::json!({"security_findings": false}),
            ),
            (EnvelopeKind::Security, serde_json::json!({})),
            (EnvelopeKind::Audit, serde_json::json!({"dead_code": false})),
            (
                EnvelopeKind::Audit,
                serde_json::json!({"duplication": false}),
            ),
            (EnvelopeKind::Combined, serde_json::json!({"check": false})),
            (
                EnvelopeKind::Combined,
                serde_json::json!({"duplication": false}),
            ),
        ] {
            let expected =
                annotation_sarif_document(kind, &envelope, root.path(), ConfigFlags::default());
            assert_eq!(
                envelope_sarif_document(kind, &envelope, root.path()),
                expected
            );
        }
    }

    #[test]
    fn saved_audit_sarif_keeps_other_runs_when_diff_risk_is_malformed() {
        let root = tempfile::tempdir().expect("root");
        let envelope = serde_json::json!({
            "dead_code": serde_json::to_value(AnalysisResults::default()).unwrap(),
            "diff_risk": {"findings": "not-an-array"},
        });
        // The native renderer must keep the valid sections. Before, a bad
        // diff-risk section made it give up on the whole saved report.
        let sarif = saved_audit_sarif(&envelope, root.path(), ConfigFlags::default())
            .expect("a malformed diff-risk section must not drop the saved report");
        let runs = sarif["runs"].as_array().expect("SARIF runs");
        assert_eq!(runs.len(), 1, "only the dead-code run remains: {sarif}");
        assert_ne!(
            runs[0]["automationDetails"]["id"],
            fallow_output::SARIF_CATEGORY_AUDIT_DIFF_RISK,
            "{sarif}"
        );
    }

    #[test]
    fn saved_sarif_optional_section_preserves_absence_and_decode_errors() {
        assert!(
            parse_optional_section::<AnalysisResults>(&serde_json::json!({}), "/check")
                .expect("missing section must deserialize as absence")
                .is_none()
        );
        for value in [
            serde_json::Value::Null,
            serde_json::json!(false),
            serde_json::json!({"unused_files": [{"path": 42}]}),
        ] {
            let expected = serde_json::from_value::<AnalysisResults>(value.clone())
                .unwrap_err()
                .to_string();
            let actual = parse_optional_section::<AnalysisResults>(
                &serde_json::json!({"check": value}),
                "/check",
            )
            .unwrap_err()
            .to_string();
            assert_eq!(actual, expected);
        }
        for kind in [EnvelopeKind::Audit, EnvelopeKind::Combined] {
            let root = tempfile::tempdir().expect("root");
            let empty = envelope_sarif_document(kind, &serde_json::json!({}), root.path());
            assert_eq!(empty["version"], "2.1.0");
            assert!(
                empty["runs"]
                    .as_array()
                    .expect("SARIF runs must be an array")
                    .is_empty()
            );
        }
    }

    #[test]
    fn saved_audit_sarif_emits_zero_result_runs_for_empty_audit_summary() {
        let root = tempfile::tempdir().expect("root");
        let empty_all = serde_json::json!({
            "command": "audit",
            "verdict": "pass",
            "changed_files_count": 0,
            "summary": {
                "dead_code_findings": 0,
                "dead_code_has_errors": false,
                "complexity_findings": 0,
                "duplication_clone_groups": 0,
            }
        });
        let sarif = saved_audit_sarif(&empty_all, root.path(), ConfigFlags::default())
            .expect("empty audit SARIF");
        let ids: Vec<&str> = sarif["runs"]
            .as_array()
            .expect("runs")
            .iter()
            .map(|run| {
                assert_eq!(run["tool"]["driver"]["name"], "fallow");
                assert_eq!(run["results"], serde_json::json!([]));
                run["automationDetails"]["id"].as_str().expect("id")
            })
            .collect();
        assert_eq!(
            ids,
            [
                fallow_output::SARIF_CATEGORY_AUDIT_DEAD_CODE,
                fallow_output::SARIF_CATEGORY_AUDIT_DUPLICATION,
                fallow_output::SARIF_CATEGORY_AUDIT_HEALTH,
            ]
        );

        let empty_duplication_only = serde_json::json!({
            "command": "audit",
            "verdict": "pass",
            "changed_files_count": 0,
            "summary": {
                "dead_code_findings": 0,
                "dead_code_has_errors": false,
                "dead_code_skipped": true,
                "complexity_skipped": true,
                "complexity_findings": 0,
                "duplication_clone_groups": 0,
            }
        });
        let dup_only =
            saved_audit_sarif(&empty_duplication_only, root.path(), ConfigFlags::default())
                .expect("duplication-only empty audit SARIF");
        let runs = dup_only["runs"].as_array().expect("runs");
        assert_eq!(runs.len(), 1);
        assert_eq!(
            runs[0]["automationDetails"]["id"],
            fallow_output::SARIF_CATEGORY_AUDIT_DUPLICATION
        );
        assert_eq!(runs[0]["results"], serde_json::json!([]));
    }

    #[test]
    fn saved_audit_sarif_rejects_skipped_inconsistent_or_malformed_empty_fallback() {
        let root = tempfile::tempdir().expect("root");
        let base_summary = || {
            serde_json::json!({
                "dead_code_findings": 0,
                "dead_code_has_errors": false,
                "complexity_findings": 0,
                "duplication_clone_groups": 0,
            })
        };

        // Skipped shallow-clone comparison must not synthesize clean runs.
        let skipped = serde_json::json!({
            "command": "audit",
            "verdict": "pass",
            "changed_files_count": 0,
            "gate_outcomes": {
                "audit-verdict": { "status": "skipped", "enforced": true }
            },
            "summary": base_summary(),
        });
        let sarif = saved_audit_sarif(&skipped, root.path(), ConfigFlags::default())
            .expect("skipped audit SARIF");
        assert!(
            sarif["runs"].as_array().expect("runs").is_empty(),
            "{sarif}"
        );

        // Failed or non-zero-file envelope missing sections must not synthesize clean runs.
        let inconsistent = serde_json::json!({
            "command": "audit",
            "verdict": "fail",
            "changed_files_count": 1,
            "summary": {
                "dead_code_findings": 1,
                "dead_code_has_errors": true,
                "complexity_findings": 0,
                "duplication_clone_groups": 0,
            }
        });
        let sarif = saved_audit_sarif(&inconsistent, root.path(), ConfigFlags::default())
            .expect("inconsistent audit SARIF");
        assert!(
            sarif["runs"].as_array().expect("runs").is_empty(),
            "{sarif}"
        );

        // Malformed skip flag string must not coerce to false and fabricate a clean run.
        let malformed_skip = serde_json::json!({
            "command": "audit",
            "verdict": "pass",
            "changed_files_count": 0,
            "summary": {
                "dead_code_findings": 0,
                "dead_code_has_errors": false,
                "dead_code_skipped": "true",
                "duplication_skipped": true,
                "complexity_findings": 0,
                "duplication_clone_groups": 0,
            }
        });
        let sarif = saved_audit_sarif(&malformed_skip, root.path(), ConfigFlags::default())
            .expect("malformed skip audit SARIF");
        assert!(
            sarif["runs"].as_array().expect("runs").is_empty(),
            "{sarif}"
        );

        // Legacy diff-risk-only report keeps its diff-risk run without adding other categories.
        let diff_risk_only = serde_json::json!({
            "command": "audit",
            "verdict": "warn",
            "changed_files_count": 1,
            "summary": base_summary(),
            "diff_risk": {
                "findings": [{
                    "rule": "weakened-test",
                    "severity": "warn",
                    "path": "src/index.test.ts",
                    "line": 3,
                    "message": "Test weakened",
                    "evidence": "xit",
                    "introduced": true,
                    "actions": []
                }]
            }
        });
        let sarif = saved_audit_sarif(&diff_risk_only, root.path(), ConfigFlags::default())
            .expect("diff-risk-only audit SARIF");
        let runs = sarif["runs"].as_array().expect("runs");
        assert_eq!(runs.len(), 1, "{sarif}");
        assert_eq!(
            runs[0]["automationDetails"]["id"],
            fallow_output::SARIF_CATEGORY_AUDIT_DIFF_RISK
        );
    }

    /// Takes a number of bytes and then fails, as a pipe with a closed reader.
    struct ClosingPipe {
        left: usize,
    }

    impl std::io::Write for ClosingPipe {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            if self.left == 0 {
                return Err(std::io::ErrorKind::BrokenPipe.into());
            }
            let taken = data.len().min(self.left);
            self.left -= taken;
            Ok(taken)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// The class of a failure must not depend on the buffer that holds the
    /// bytes at that moment. The short document leaves the serializer in one
    /// write, the long one in several.
    #[test]
    fn a_sarif_write_that_fails_early_or_late_is_a_write_failure() {
        let path = Path::new("out.sarif");
        let expected = SarifWriteFailure::write(&std::io::ErrorKind::BrokenPipe.into());
        for entries in [3_000, 20_000] {
            let document = vec!["finding"; entries];
            let size = stream_sarif(Vec::new(), &document)
                .ok()
                .expect("write to memory")
                .len();
            for left in [size - 1, size / 2, 0] {
                let failure = stream_sarif(ClosingPipe { left }, &document)
                    .err()
                    .expect("the pipe closes before the end");
                assert_eq!(failure.reason(), "write-failed", "{left} of {size} bytes");
                assert_eq!(failure.message(path), expected.message(path));
            }
        }
    }
}
