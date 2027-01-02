use fallow_engine::duplication::EngineCloneMetadata;
use std::path::Path;
use std::process::ExitCode;

#[cfg(test)]
use fallow_config::Severity;
use fallow_config::{OutputFormat, RulesConfig};
use fallow_output::{
    CodeClimateFinding, CodeClimateFindingKind, CodeClimateLines, CodeClimateLocation,
    CodeClimateSeverity, HealthReport, codeclimate_fingerprint_hash,
};
use fallow_types::duplication::DuplicationReport;
use fallow_types::results::AnalysisResults;

use super::emit_json;
use super::github::report_prefix;
use super::github::{AnnotationLevel, resolve_render_options};
use super::github_annotations::{EnvelopeKind, collect_annotations};
use super::grouping::OwnershipResolver;
use crate::runtime_support::ConfigFlags;
#[path = "codeclimate_saved_grouping.rs"]
mod saved_grouping;
use saved_grouping::{
    annotate_dead_code_owner, annotate_duplication_groups, annotate_health_groups,
    annotate_saved_dead_code, annotate_saved_fallback_grouping, saved_clone_fingerprints,
    saved_clone_group_flags,
};

/// Rebase every finding path onto the repository root.
///
/// CI platforms address files by repo-root-relative path: GitLab's Code
/// Quality widget matches `location.path` against the MR diff, and the review
/// APIs reject a `new_path` that names no file in the diff. The CodeClimate
/// builders emit analysis-root-relative paths, which only coincide with the
/// repo root for a single-package repo.
///
/// The review and sticky-summary formats derive their paths from these findings,
/// so rebasing here covers every CI surface but `github-annotations`, which
/// renders from JSON and applies the same rebase itself.
pub fn rebase_codeclimate_paths(cc_rows: &mut [CodeClimateFinding]) {
    let prefix = report_prefix();
    if prefix.is_empty() {
        return;
    }
    for cc_row in cc_rows {
        cc_row.location.path = fallow_output::apply_path_prefix(prefix, &cc_row.location.path);
        for location in &mut cc_row.other_locations {
            location.path = fallow_output::apply_path_prefix(prefix, &location.path);
        }
    }
}

/// Rebase, then serialize. The single point where CodeClimate findings leave as
/// the CodeClimate wire format; everything upstream keeps analysis-root-relative
/// paths so diff lookups and CODEOWNERS resolution stay in one namespace.
fn emit_codeclimate(mut cc_rows: Vec<CodeClimateFinding>) -> ExitCode {
    rebase_codeclimate_paths(&mut cc_rows);
    emit_json(&cc_rows, "CodeClimate")
}

/// Re-render a stored JSON envelope as a CodeClimate finding array without
/// repeating analysis. Semantic provenance stays in the paired JSON artifact.
///
/// `survivors` are the survivor findings of a mutation report, already
/// filtered to the diff. They follow the analysis findings.
pub fn print_envelope_codeclimate_with_config(
    kind: EnvelopeKind,
    envelope: &serde_json::Value,
    root: &Path,
    report_config: ConfigFlags<'_>,
    resolver: Option<&OwnershipResolver>,
    survivors: &[CodeClimateFinding],
) -> ExitCode {
    let mut cc_rows = match envelope_codeclimate_findings_with_config(
        kind,
        envelope,
        root,
        report_config,
        resolver,
    ) {
        Ok(cc_rows) => cc_rows,
        Err(error) => {
            return crate::emit_known_failure(
                &error,
                crate::exit_codes::INVALID_INPUT,
                OutputFormat::CodeClimate,
                crate::telemetry::FailureReason::Validation,
            );
        }
    };
    cc_rows.extend_from_slice(survivors);
    emit_codeclimate(cc_rows)
}

#[cfg(test)]
fn envelope_codeclimate_findings(
    kind: EnvelopeKind,
    envelope: &serde_json::Value,
    root: &Path,
) -> Vec<CodeClimateFinding> {
    envelope_codeclimate_findings_with_config(kind, envelope, root, ConfigFlags::default(), None)
        .expect("test envelope should reconstruct as CodeClimate findings")
}

/// Reconstruct the typed CodeClimate findings stored in a saved native envelope.
///
/// Paths remain analysis-root-relative here. Presentation renderers apply the
/// repository prefix once at their existing output boundary.
pub fn envelope_codeclimate_findings_with_config(
    kind: EnvelopeKind,
    envelope: &serde_json::Value,
    root: &Path,
    report_config: ConfigFlags<'_>,
    resolver: Option<&OwnershipResolver>,
) -> Result<Vec<CodeClimateFinding>, String> {
    validate_saved_schema(kind, envelope)?;
    match saved_native_codeclimate_findings(kind, envelope, root, report_config, resolver) {
        Ok(cc_rows) => Ok(cc_rows),
        Err(native_error)
            // `architecture` has no legacy schema: it first shipped with its
            // own envelope, so a saved architecture file is never legacy.
            if matches!(
                kind,
                EnvelopeKind::DeadCode
                    | EnvelopeKind::Duplication
                    | EnvelopeKind::Health
                    | EnvelopeKind::Audit
                    | EnvelopeKind::Combined
            ) && saved_schema_is_legacy(kind, envelope) =>
        {
            let cc_rows =
                annotation_codeclimate_findings(kind, envelope, root, report_config, resolver);
            if cc_rows.is_empty() {
                Err(native_error)
            } else {
                Ok(cc_rows)
            }
        }
        Err(error) => Err(error),
    }
}

pub fn annotation_codeclimate_findings(
    kind: EnvelopeKind,
    envelope: &serde_json::Value,
    root: &Path,
    report_config: ConfigFlags<'_>,
    resolver: Option<&OwnershipResolver>,
) -> Vec<CodeClimateFinding> {
    let options = resolve_render_options(root);
    let security_identities: Vec<(Option<u64>, Option<&str>)> = if kind == EnvelopeKind::Security {
        envelope
            .get("security_findings")
            .and_then(serde_json::Value::as_array)
            .map_or_default(|findings| {
                findings
                    .iter()
                    .filter(|finding| fallow_output::wire::security_rule(finding).is_some())
                    .map(|finding| {
                        let raw_col = finding.get("col").and_then(serde_json::Value::as_u64);
                        let finding_id = finding
                            .get("finding_id")
                            .and_then(serde_json::Value::as_str)
                            .filter(|id| !id.is_empty());
                        (raw_col, finding_id)
                    })
                    .collect()
            })
    } else {
        Vec::new()
    };
    let mut cc_rows = collect_annotations(kind, envelope, options.pm)
        .into_iter()
        .enumerate()
        .map(|(index, annotation)| {
            let path = annotation.path;
            let line = annotation.line.unwrap_or(1).clamp(1, u64::from(u32::MAX)) as u32;
            let rule_id = annotation.rule_id;
            let severity = if rule_id == "fallow/runtime-safe-to-delete" {
                CodeClimateSeverity::Critical
            } else if rule_id == "fallow/runtime-review-required" {
                CodeClimateSeverity::Major
            } else if super::sarif::is_dead_code_rule_id(rule_id) {
                super::sarif::envelope_rule_level_with_config(
                    kind,
                    envelope,
                    rule_id,
                    root,
                    report_config,
                )
                .as_deref()
                .map_or_else(
                    || annotation_codeclimate_severity(annotation.level),
                    sarif_level_to_codeclimate,
                )
            } else {
                annotation_codeclimate_severity(annotation.level)
            };
            let fingerprint = if kind == EnvelopeKind::Security {
                let (raw_col, finding_id) =
                    security_identities.get(index).copied().unwrap_or_default();
                security_envelope_fingerprint(
                    rule_id,
                    &path,
                    line,
                    raw_col,
                    finding_id,
                    &annotation.message,
                )
            } else {
                envelope_fingerprint(rule_id, &path, line, &annotation.message)
            };
            CodeClimateFinding {
                kind: CodeClimateFindingKind::Finding,
                check_name: rule_id.to_owned(),
                description: format!("{}: {}", annotation.title, annotation.message),
                categories: vec![
                    if kind == EnvelopeKind::Security {
                        "Security"
                    } else {
                        native_category(rule_id)
                    }
                    .to_owned(),
                ],
                severity,
                fingerprint,
                location: CodeClimateLocation {
                    path,
                    lines: CodeClimateLines {
                        begin: line,
                        end: None,
                    },
                },
                other_locations: Vec::new(),
                owner: None,
                group: None,
                audit: annotation
                    .introduced
                    .map(fallow_output::audit_review_context),
                diff_risk_config_locked: false,
            }
        })
        .collect::<Vec<_>>();
    annotate_saved_fallback_grouping(&mut cc_rows, kind, resolver);
    cc_rows
}

fn saved_native_codeclimate_findings(
    kind: EnvelopeKind,
    envelope: &serde_json::Value,
    root: &Path,
    report_config: ConfigFlags<'_>,
    resolver: Option<&OwnershipResolver>,
) -> Result<Vec<CodeClimateFinding>, String> {
    let rules = super::sarif::saved_report_rules(envelope, root, report_config);
    match kind {
        EnvelopeKind::DeadCode | EnvelopeKind::Architecture => {
            let mut results =
                parse_saved_section::<AnalysisResults>(envelope, "dead-code envelope")?;
            if !saved_schema_is_legacy(kind, envelope) {
                let declared_total = envelope
                    .get("total_findings")
                    .and_then(serde_json::Value::as_u64)
                    .ok_or_else(|| {
                        "saved dead-code envelope is missing a non-negative integer `total_findings`"
                            .to_owned()
                    })?;
                let actual_total = u64::try_from(results.total_findings()).unwrap_or(u64::MAX);
                if declared_total != actual_total {
                    return Err(format!(
                        "saved dead-code envelope declares {declared_total} findings but contains {actual_total}"
                    ));
                }
            }
            // Grouped saved envelopes are flattened in group order. Restore the
            // analyzer's canonical order before building any presentation surface
            // so owner/section grouping cannot reorder otherwise identical findings.
            results.sort();
            let mut cc_rows = fallow_output::build_dead_code_codeclimate(&results, root, &rules);
            annotate_dead_code_owner(&mut cc_rows, resolver);
            Ok(cc_rows)
        }
        EnvelopeKind::Duplication => {
            let report =
                parse_saved_section::<DuplicationReport>(envelope, "duplication envelope")?;
            let mut cc_rows = saved_duplication_codeclimate(envelope, "", &report, root);
            annotate_duplication_groups(&mut cc_rows, &report, root, resolver);
            Ok(cc_rows)
        }
        EnvelopeKind::Health => {
            let report =
                fallow_output::health_report_from_saved_value(envelope).ok_or_else(|| {
                    "saved health envelope is incompatible with this Fallow version".to_owned()
                })?;
            let mut cc_rows = fallow_output::build_health_codeclimate(&report, root);
            annotate_health_groups(&mut cc_rows, resolver);
            Ok(cc_rows)
        }
        EnvelopeKind::Audit => {
            let mut cc_rows = saved_multi_analysis_codeclimate(
                envelope,
                root,
                &rules,
                "/dead_code",
                "/duplication",
                "/complexity",
                resolver,
                &super::sarif::audit_clone_sarif_grades_of(envelope),
            )?;
            if let Some(diff_risk) =
                parse_optional_section::<fallow_output::DiffRiskReport>(envelope, "/diff_risk")?
            {
                cc_rows.extend(fallow_output::audit_output::build_diff_risk_codeclimate(
                    &diff_risk,
                ));
            }
            Ok(cc_rows)
        }
        EnvelopeKind::Combined => saved_multi_analysis_codeclimate(
            envelope,
            root,
            &rules,
            "/check",
            "/duplication",
            "/health",
            resolver,
            &[],
        ),
        EnvelopeKind::Fix => Ok(Vec::new()),
        EnvelopeKind::Security => Ok(annotation_codeclimate_findings(
            kind,
            envelope,
            root,
            report_config,
            resolver,
        )),
    }
}

pub fn validate_saved_schema(
    kind: EnvelopeKind,
    envelope: &serde_json::Value,
) -> Result<(), String> {
    if kind == EnvelopeKind::Security {
        return fallow_output::validate_saved_security_envelope(envelope);
    }
    let label = envelope_schema_label(kind, envelope);
    let Some(value) = envelope.get("schema_version") else {
        if kind == EnvelopeKind::Audit && is_audit_brief_envelope(envelope) {
            return Err(format!(
                "saved {label} envelope is missing required field `schema_version`"
            ));
        }
        // Early Fallow envelopes did not consistently carry a schema version.
        // Their typed shape remains the compatibility check below.
        return Ok(());
    };
    let Some(version) = value.as_u64() else {
        return Err(format!(
            "saved {label} envelope has a non-numeric `schema_version`"
        ));
    };
    let Some(current) = current_schema_version_for(kind, envelope) else {
        return Ok(());
    };
    if version == 0 || version > u64::from(current) {
        return Err(format!(
            "unsupported saved {label} schema version {version}; this Fallow version supports versions 1 through {current}"
        ));
    }
    validate_saved_section_versions(kind, envelope)?;
    if (kind == EnvelopeKind::Audit && is_audit_brief_envelope(envelope))
        || !saved_schema_is_legacy(kind, envelope)
    {
        validate_current_saved_envelope(kind, envelope)?;
    }
    Ok(())
}

/// One embedded section of a multi-analysis envelope.
#[derive(Clone, Copy)]
struct SavedSection {
    /// The key of the section in the envelope.
    name: &'static str,
    /// The kind of the standalone envelope whose `schema_version` the
    /// section carries.
    kind: EnvelopeKind,
    /// The section version when the root version of the envelope stopped
    /// moving for section changes (audit 15, combined 16). A saved section
    /// with an older version cannot come from such an envelope, so only a
    /// version from this one on counts as a legacy section.
    first_decoupled_version: u32,
}

const AUDIT_SECTIONS: &[SavedSection] = &[
    SavedSection {
        name: "dead_code",
        kind: EnvelopeKind::DeadCode,
        first_decoupled_version: 11,
    },
    SavedSection {
        name: "duplication",
        kind: EnvelopeKind::Duplication,
        first_decoupled_version: 10,
    },
    SavedSection {
        name: "complexity",
        kind: EnvelopeKind::Health,
        first_decoupled_version: 13,
    },
];

const COMBINED_SECTIONS: &[SavedSection] = &[
    SavedSection {
        name: "check",
        kind: EnvelopeKind::DeadCode,
        first_decoupled_version: 11,
    },
    SavedSection {
        name: "duplication",
        kind: EnvelopeKind::Duplication,
        first_decoupled_version: 10,
    },
    SavedSection {
        name: "health",
        kind: EnvelopeKind::Health,
        first_decoupled_version: 13,
    },
];

/// The embedded sections of a multi-analysis envelope. The root version of
/// these envelopes does not move for a section change (#5767), so a saved
/// section is checked against its own version.
const fn saved_sections(kind: EnvelopeKind) -> &'static [SavedSection] {
    match kind {
        EnvelopeKind::Audit => AUDIT_SECTIONS,
        EnvelopeKind::Combined => COMBINED_SECTIONS,
        EnvelopeKind::DeadCode
        | EnvelopeKind::Architecture
        | EnvelopeKind::Duplication
        | EnvelopeKind::Health
        | EnvelopeKind::Security
        | EnvelopeKind::Fix => &[],
    }
}

fn validate_saved_section_versions(
    kind: EnvelopeKind,
    envelope: &serde_json::Value,
) -> Result<(), String> {
    for &SavedSection {
        name,
        kind: section_kind,
        ..
    } in saved_sections(kind)
    {
        let Some(value) = envelope
            .get(name)
            .and_then(|section| section.get("schema_version"))
        else {
            continue;
        };
        let label = envelope_kind_label(kind);
        let Some(version) = value.as_u64() else {
            return Err(format!(
                "saved {label} section `{name}` has a non-numeric `schema_version`"
            ));
        };
        let Some(current) = current_schema_version(section_kind) else {
            continue;
        };
        if version == 0 || version > u64::from(current) {
            return Err(format!(
                "unsupported saved {label} section `{name}` schema version {version}; this Fallow version supports versions 1 through {current}"
            ));
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum SavedFieldType {
    Array,
    Boolean,
    Integer,
    Object,
    String,
    UnsignedInteger,
}

impl SavedFieldType {
    const fn label(self) -> &'static str {
        match self {
            Self::Array => "an array",
            Self::Boolean => "a boolean",
            Self::Integer => "an integer",
            Self::Object => "an object",
            Self::String => "a string",
            Self::UnsignedInteger => "a non-negative integer",
        }
    }

    fn matches(self, value: &serde_json::Value) -> bool {
        match self {
            Self::Array => value.is_array(),
            Self::Boolean => value.is_boolean(),
            Self::Integer => value.as_i64().is_some(),
            Self::Object => value.is_object(),
            Self::String => value.is_string(),
            Self::UnsignedInteger => value.as_u64().is_some(),
        }
    }
}

fn require_saved_field<'a>(
    kind: EnvelopeKind,
    object: &'a serde_json::Value,
    field: &str,
    field_type: SavedFieldType,
) -> Result<&'a serde_json::Value, String> {
    let Some(value) = object.get(field) else {
        return Err(format!(
            "saved {} envelope is missing required field `{field}`",
            envelope_kind_label(kind)
        ));
    };
    if !field_type.matches(value) {
        return Err(format!(
            "saved {} envelope field `{field}` must be {}",
            envelope_kind_label(kind),
            field_type.label()
        ));
    }
    Ok(value)
}

fn require_saved_nested_field(
    kind: EnvelopeKind,
    object: &serde_json::Value,
    object_name: &str,
    field: &str,
    field_type: SavedFieldType,
) -> Result<(), String> {
    let Some(value) = object.get(field) else {
        return Err(format!(
            "saved {} envelope is missing required field `{object_name}.{field}`",
            envelope_kind_label(kind)
        ));
    };
    if !field_type.matches(value) {
        return Err(format!(
            "saved {} envelope field `{object_name}.{field}` must be {}",
            envelope_kind_label(kind),
            field_type.label()
        ));
    }
    Ok(())
}

fn validate_current_saved_envelope(
    kind: EnvelopeKind,
    envelope: &serde_json::Value,
) -> Result<(), String> {
    crate::report::ci::saved_type_aware_metadata(envelope)?;
    require_saved_field(kind, envelope, "version", SavedFieldType::String)?;
    require_saved_field(
        kind,
        envelope,
        "elapsed_ms",
        SavedFieldType::UnsignedInteger,
    )?;

    match kind {
        EnvelopeKind::DeadCode | EnvelopeKind::Architecture => {
            validate_current_dead_code_envelope(kind, envelope)?;
        }
        EnvelopeKind::Duplication => validate_current_duplication_payload(envelope)?,
        EnvelopeKind::Health => validate_current_health_payload(envelope)?,
        EnvelopeKind::Audit => {
            validate_current_audit_envelope(kind, envelope)?;
            validate_current_analysis_sections(
                kind,
                envelope,
                &[
                    ("/dead_code", EnvelopeKind::DeadCode),
                    ("/duplication", EnvelopeKind::Duplication),
                    ("/complexity", EnvelopeKind::Health),
                ],
            )?;
        }
        EnvelopeKind::Combined => validate_current_analysis_sections(
            kind,
            envelope,
            &[
                ("/check", EnvelopeKind::DeadCode),
                ("/duplication", EnvelopeKind::Duplication),
                ("/health", EnvelopeKind::Health),
            ],
        )?,
        EnvelopeKind::Security | EnvelopeKind::Fix => {}
    }
    Ok(())
}

fn validate_current_dead_code_envelope(
    kind: EnvelopeKind,
    envelope: &serde_json::Value,
) -> Result<(), String> {
    let declared_total_value = require_saved_field(
        kind,
        envelope,
        "total_findings",
        SavedFieldType::UnsignedInteger,
    )?;
    let declared_total = declared_total_value.as_u64().ok_or_else(|| {
        "saved dead-code envelope field `total_findings` must be a non-negative integer".to_owned()
    })?;
    if envelope
        .get(crate::cli_report::NORMALIZED_GROUPED_DEAD_CODE_MARKER)
        .and_then(serde_json::Value::as_bool)
        != Some(true)
    {
        require_saved_field(kind, envelope, "summary", SavedFieldType::Object)?;
    }
    let results = parse_saved_section::<AnalysisResults>(envelope, "dead-code envelope")?;
    let actual_total = u64::try_from(results.total_findings()).unwrap_or(u64::MAX);
    if declared_total != actual_total {
        return Err(format!(
            "saved dead-code envelope declares {declared_total} findings but contains {actual_total}"
        ));
    }
    Ok(())
}

fn validate_current_analysis_sections(
    parent_kind: EnvelopeKind,
    envelope: &serde_json::Value,
    sections: &[(&str, EnvelopeKind)],
) -> Result<(), String> {
    for &(pointer, section_kind) in sections {
        let Some(section) = envelope.pointer(pointer) else {
            continue;
        };
        if section.is_null() {
            continue;
        }
        let result = match section_kind {
            EnvelopeKind::DeadCode => validate_current_dead_code_section(section),
            EnvelopeKind::Duplication => validate_current_duplication_payload(section),
            EnvelopeKind::Health => validate_current_health_payload(section),
            EnvelopeKind::Architecture
            | EnvelopeKind::Audit
            | EnvelopeKind::Combined
            | EnvelopeKind::Security
            | EnvelopeKind::Fix => {
                return Err("saved analysis section uses an unsupported envelope kind".to_owned());
            }
        };
        result.map_err(|error| {
            format!(
                "saved {} section `{pointer}` is incompatible with this Fallow version: {error}",
                envelope_kind_label(parent_kind)
            )
        })?;
    }
    Ok(())
}

fn validate_current_dead_code_section(section: &serde_json::Value) -> Result<(), String> {
    let version = section
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| "missing a numeric `schema_version`".to_owned())?;
    let expected = u64::from(fallow_output::wire::render_version("dead-code"));
    if !(u64::from(FIRST_STRICT_CHECK_SCHEMA_VERSION)..=expected).contains(&version) {
        return Err(format!(
            "schema version is {version}; expected {FIRST_STRICT_CHECK_SCHEMA_VERSION} through {expected}"
        ));
    }
    validate_current_saved_envelope(EnvelopeKind::DeadCode, section)
}

fn validate_current_duplication_payload(payload: &serde_json::Value) -> Result<(), String> {
    require_saved_field(
        EnvelopeKind::Duplication,
        payload,
        "clone_groups",
        SavedFieldType::Array,
    )?;
    require_saved_field(
        EnvelopeKind::Duplication,
        payload,
        "clone_families",
        SavedFieldType::Array,
    )?;
    require_saved_field(
        EnvelopeKind::Duplication,
        payload,
        "stats",
        SavedFieldType::Object,
    )?;
    parse_saved_section::<DuplicationReport>(payload, "duplication report")?;
    Ok(())
}

fn validate_current_health_payload(payload: &serde_json::Value) -> Result<(), String> {
    require_saved_field(
        EnvelopeKind::Health,
        payload,
        "findings",
        SavedFieldType::Array,
    )?;
    require_saved_field(
        EnvelopeKind::Health,
        payload,
        "summary",
        SavedFieldType::Object,
    )?;
    fallow_output::health_report_from_saved_value(payload)
        .ok_or_else(|| "saved health report is incompatible with this Fallow version".to_owned())?;
    Ok(())
}

fn validate_current_audit_envelope(
    kind: EnvelopeKind,
    envelope: &serde_json::Value,
) -> Result<(), String> {
    let is_brief = is_audit_brief_envelope(envelope);
    let expected_command = if is_brief { "audit-brief" } else { "audit" };
    let label = envelope_schema_label(kind, envelope);
    let command = require_saved_field(kind, envelope, "command", SavedFieldType::String)?;
    if command.as_str() != Some(expected_command) {
        return Err(format!(
            "saved {label} envelope field `command` must be `{expected_command}`"
        ));
    }
    let verdict = require_saved_field(kind, envelope, "verdict", SavedFieldType::String)?;
    if !matches!(verdict.as_str(), Some("pass" | "warn" | "fail")) {
        return Err(format!(
            "saved {label} envelope field `verdict` must be `pass`, `warn`, or `fail`"
        ));
    }
    require_saved_field(
        kind,
        envelope,
        "changed_files_count",
        SavedFieldType::UnsignedInteger,
    )?;
    require_saved_field(kind, envelope, "base_ref", SavedFieldType::String)?;
    if is_brief {
        validate_current_audit_brief_fields(kind, envelope)?;
    }

    let summary = require_saved_field(kind, envelope, "summary", SavedFieldType::Object)?;
    for field in [
        "dead_code_findings",
        "complexity_findings",
        "duplication_clone_groups",
    ] {
        require_saved_nested_field(
            kind,
            summary,
            "summary",
            field,
            SavedFieldType::UnsignedInteger,
        )?;
    }
    require_saved_nested_field(
        kind,
        summary,
        "summary",
        "dead_code_has_errors",
        SavedFieldType::Boolean,
    )?;

    let attribution = require_saved_field(kind, envelope, "attribution", SavedFieldType::Object)?;
    let gate = attribution.get("gate").ok_or_else(|| {
        "saved audit envelope is missing required field `attribution.gate`".to_owned()
    })?;
    if !matches!(gate.as_str(), Some("new-only" | "all")) {
        return Err(
            "saved audit envelope field `attribution.gate` must be `new-only` or `all`".to_owned(),
        );
    }
    for field in [
        "dead_code_introduced",
        "dead_code_inherited",
        "complexity_introduced",
        "complexity_inherited",
        "duplication_introduced",
        "duplication_inherited",
        "styling_introduced",
        "styling_inherited",
        "duplication_demoted",
    ] {
        require_saved_nested_field(
            kind,
            attribution,
            "attribution",
            field,
            SavedFieldType::UnsignedInteger,
        )?;
    }
    Ok(())
}

fn validate_current_audit_brief_fields(
    kind: EnvelopeKind,
    envelope: &serde_json::Value,
) -> Result<(), String> {
    let triage = require_saved_field(kind, envelope, "triage", SavedFieldType::Object)?;
    require_saved_nested_field(
        kind,
        triage,
        "triage",
        "files",
        SavedFieldType::UnsignedInteger,
    )?;
    let risk_class = triage.get("risk_class").ok_or_else(|| {
        "saved audit-brief envelope is missing required field `triage.risk_class`".to_owned()
    })?;
    if !matches!(risk_class.as_str(), Some("low" | "medium" | "high")) {
        return Err(
            "saved audit-brief envelope field `triage.risk_class` must be `low`, `medium`, or `high`"
                .to_owned(),
        );
    }
    let review_effort = triage.get("review_effort").ok_or_else(|| {
        "saved audit-brief envelope is missing required field `triage.review_effort`".to_owned()
    })?;
    if !matches!(
        review_effort.as_str(),
        Some("glance" | "review" | "deep_dive" | "deep-dive")
    ) {
        return Err(
            "saved audit-brief envelope field `triage.review_effort` must be `glance`, `review`, or `deep_dive`"
                .to_owned(),
        );
    }

    let graph_facts = require_saved_field(kind, envelope, "graph_facts", SavedFieldType::Object)?;
    require_saved_nested_field(
        kind,
        graph_facts,
        "graph_facts",
        "exports_added",
        SavedFieldType::UnsignedInteger,
    )?;
    require_saved_nested_field(
        kind,
        graph_facts,
        "graph_facts",
        "api_width_delta",
        SavedFieldType::Integer,
    )?;
    require_saved_nested_field(
        kind,
        graph_facts,
        "graph_facts",
        "boundaries_touched",
        SavedFieldType::Array,
    )?;

    let partition = require_saved_field(kind, envelope, "partition", SavedFieldType::Object)?;
    require_saved_nested_field(kind, partition, "partition", "units", SavedFieldType::Array)?;
    require_saved_nested_field(kind, partition, "partition", "order", SavedFieldType::Array)?;

    if let Some(diff_risk) = envelope.get("diff_risk").filter(|value| !value.is_null()) {
        parse_saved_section::<fallow_output::DiffRiskReport>(diff_risk, "audit-brief diff_risk")?;
    }
    Ok(())
}

// These shapes already enforce complete typed payloads and consistent totals.
// Additive schema bumps must not restore permissive legacy reconstruction.
const FIRST_STRICT_CHECK_SCHEMA_VERSION: u32 = 10;
const FIRST_STRICT_ARCHITECTURE_SCHEMA_VERSION: u32 = 1;

pub fn saved_schema_is_legacy(kind: EnvelopeKind, envelope: &serde_json::Value) -> bool {
    let Some(version) = envelope
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
    else {
        return true;
    };
    let strict_floor = match kind {
        EnvelopeKind::DeadCode => Some(FIRST_STRICT_CHECK_SCHEMA_VERSION),
        EnvelopeKind::Architecture => Some(FIRST_STRICT_ARCHITECTURE_SCHEMA_VERSION),
        _ => current_schema_version_for(kind, envelope),
    };
    strict_floor.is_some_and(|floor| version < u64::from(floor))
        || saved_sections(kind)
            .iter()
            .any(|section| saved_section_is_legacy(*section, envelope))
}

/// A section from a version of its standalone envelope that this Fallow
/// version no longer reads strictly, inside a parent whose root version did
/// not move with it.
fn saved_section_is_legacy(section: SavedSection, envelope: &serde_json::Value) -> bool {
    let Some(value) = envelope.get(section.name) else {
        return false;
    };
    value
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
        .is_some_and(|version| version >= u64::from(section.first_decoupled_version))
        && saved_schema_is_legacy(section.kind, value)
}

fn is_audit_brief_envelope(envelope: &serde_json::Value) -> bool {
    envelope.get("kind").and_then(serde_json::Value::as_str) == Some("audit-brief")
}

fn current_schema_version_for(kind: EnvelopeKind, envelope: &serde_json::Value) -> Option<u32> {
    if kind == EnvelopeKind::Audit && is_audit_brief_envelope(envelope) {
        return Some(fallow_output::wire::render_version("audit-brief"));
    }
    current_schema_version(kind)
}

fn envelope_schema_label(kind: EnvelopeKind, envelope: &serde_json::Value) -> &'static str {
    if kind == EnvelopeKind::Audit && is_audit_brief_envelope(envelope) {
        return "audit-brief";
    }
    envelope_kind_label(kind)
}

fn current_schema_version(kind: EnvelopeKind) -> Option<u32> {
    match kind {
        EnvelopeKind::DeadCode => Some(fallow_output::wire::render_version("dead-code")),
        EnvelopeKind::Architecture => Some(fallow_output::wire::render_version("architecture")),
        EnvelopeKind::Duplication => Some(fallow_output::wire::render_version("duplication")),
        EnvelopeKind::Health => Some(fallow_output::wire::render_version("health")),
        EnvelopeKind::Audit => Some(fallow_output::wire::render_version("audit")),
        EnvelopeKind::Combined => Some(fallow_output::wire::render_version("combined")),
        EnvelopeKind::Security | EnvelopeKind::Fix => None,
    }
}

const fn envelope_kind_label(kind: EnvelopeKind) -> &'static str {
    match kind {
        EnvelopeKind::DeadCode => "dead-code",
        EnvelopeKind::Architecture => "architecture",
        EnvelopeKind::Duplication => "duplication",
        EnvelopeKind::Health => "health",
        EnvelopeKind::Audit => "audit",
        EnvelopeKind::Security => "security",
        EnvelopeKind::Combined => "combined",
        EnvelopeKind::Fix => "fix",
    }
}

fn parse_saved_section<T: serde::de::DeserializeOwned>(
    value: &serde_json::Value,
    label: &str,
) -> Result<T, String> {
    T::deserialize(value)
        .map_err(|error| format!("saved {label} is incompatible with this Fallow version: {error}"))
}

#[expect(
    clippy::too_many_arguments,
    reason = "audit and combined envelopes supply three named native section pointers"
)]
fn saved_multi_analysis_codeclimate(
    envelope: &serde_json::Value,
    root: &Path,
    rules: &RulesConfig,
    dead_code_pointer: &str,
    duplication_pointer: &str,
    health_pointer: &str,
    resolver: Option<&OwnershipResolver>,
    clone_grades: &[fallow_output::CloneGroupSarifGrade],
) -> Result<Vec<CodeClimateFinding>, String> {
    let dead_code = parse_optional_section::<AnalysisResults>(envelope, dead_code_pointer)?;
    let duplication = parse_optional_section::<DuplicationReport>(envelope, duplication_pointer)?;
    let health = match envelope.pointer(health_pointer) {
        Some(value) if !value.is_null() => Some(
            fallow_output::health_report_from_saved_value(value).ok_or_else(|| {
                format!("saved section `{health_pointer}` is incompatible with this Fallow version")
            })?,
        ),
        Some(_) | None => None,
    };

    let mut cc_rows = Vec::new();
    if let Some(results) = dead_code {
        let mut dead_code_findings =
            fallow_output::build_dead_code_codeclimate(&results, root, rules);
        annotate_saved_dead_code(
            &mut dead_code_findings,
            envelope,
            dead_code_pointer,
            resolver,
        );
        cc_rows.extend(dead_code_findings);
    }
    if let Some(report) = duplication {
        let mut duplication_findings =
            saved_duplication_codeclimate(envelope, duplication_pointer, &report, root);
        if let Some(introduced) = saved_clone_group_flags(envelope, duplication_pointer) {
            fallow_output::duplication_output::set_duplication_audit_attribution(
                &mut duplication_findings,
                &report,
                introduced,
            );
        }
        fallow_output::duplication_output::set_duplication_audit_grades(
            &mut duplication_findings,
            &report,
            clone_grades,
        );
        annotate_duplication_groups(&mut duplication_findings, &report, root, resolver);
        cc_rows.extend(duplication_findings);
    }
    if let Some(report) = health {
        let mut health_findings = fallow_output::build_health_codeclimate(&report, root);
        annotate_health_groups(&mut health_findings, resolver);
        cc_rows.extend(health_findings);
    }
    Ok(cc_rows)
}

fn saved_duplication_codeclimate(
    envelope: &serde_json::Value,
    pointer: &str,
    report: &DuplicationReport,
    root: &Path,
) -> Vec<CodeClimateFinding> {
    if let Some(fingerprints) = saved_clone_fingerprints(envelope, pointer)
        && fingerprints.len() == report.clone_groups.len()
    {
        fallow_output::duplication_output::build_duplication_codeclimate_with_fingerprints(
            report,
            root,
            &fingerprints,
        )
    } else {
        fallow_output::duplication_output::build_duplication_codeclimate::<EngineCloneMetadata>(
            report, root,
        )
    }
}

fn parse_optional_section<T: serde::de::DeserializeOwned>(
    envelope: &serde_json::Value,
    pointer: &str,
) -> Result<Option<T>, String> {
    let Some(value) = envelope.pointer(pointer).filter(|value| !value.is_null()) else {
        return Ok(None);
    };
    T::deserialize(value).map(Some).map_err(|error| {
        format!("saved section `{pointer}` is incompatible with this Fallow version: {error}")
    })
}

fn native_category(rule_id: &str) -> &'static str {
    if rule_id == "fallow/code-duplication" {
        "Duplication"
    } else if rule_id.starts_with("fallow/high-") || rule_id == "fallow/complexity" {
        "Complexity"
    } else if rule_id.starts_with("fallow/css-") {
        "Style"
    } else if rule_id.contains("untested") {
        "Coverage"
    } else {
        "Bug Risk"
    }
}

const fn annotation_codeclimate_severity(level: AnnotationLevel) -> CodeClimateSeverity {
    match level {
        AnnotationLevel::Error => CodeClimateSeverity::Major,
        AnnotationLevel::Warning => CodeClimateSeverity::Minor,
        AnnotationLevel::Notice => CodeClimateSeverity::Info,
    }
}

fn sarif_level_to_codeclimate(level: &str) -> CodeClimateSeverity {
    match level {
        "error" => CodeClimateSeverity::Major,
        "warning" => CodeClimateSeverity::Minor,
        _ => CodeClimateSeverity::Info,
    }
}

fn security_envelope_fingerprint(
    rule_id: &str,
    path: &str,
    line: u32,
    raw_col: Option<u64>,
    finding_id: Option<&str>,
    message: &str,
) -> String {
    let line_text = line.to_string();
    let col_text = raw_col.map(|value| value.to_string());
    match (col_text.as_deref(), finding_id.filter(|id| !id.is_empty())) {
        (Some(col_text), Some(id)) => {
            codeclimate_fingerprint_hash(&[rule_id, path, &line_text, col_text, id])
        }
        (None, Some(id)) => codeclimate_fingerprint_hash(&[rule_id, path, &line_text, id]),
        (Some(col_text), None) => {
            codeclimate_fingerprint_hash(&[rule_id, path, &line_text, col_text, message])
        }
        (None, None) => codeclimate_fingerprint_hash(&[rule_id, path, &line_text, message]),
    }
}

fn envelope_fingerprint(rule_id: &str, path: &str, line: u32, message: &str) -> String {
    if rule_id == "fallow/unused-file" {
        return codeclimate_fingerprint_hash(&[rule_id, path]);
    }
    if matches!(
        rule_id,
        "fallow/unused-dependency"
            | "fallow/unused-dev-dependency"
            | "fallow/unused-optional-dependency"
            | "fallow/type-only-dependency"
            | "fallow/test-only-dependency"
            | "fallow/dev-dependency-in-production"
    ) && let Some(subject) = first_quoted_subject(message)
    {
        return codeclimate_fingerprint_hash(&[rule_id, subject]);
    }
    let line = line.to_string();
    if rule_id.starts_with("fallow/css-") {
        return codeclimate_fingerprint_hash(&[rule_id, path, &line, message]);
    }
    if let Some(subject) = first_quoted_subject(message) {
        codeclimate_fingerprint_hash(&[rule_id, path, &line, subject])
    } else {
        codeclimate_fingerprint_hash(&[rule_id, path, &line])
    }
}

fn first_quoted_subject(message: &str) -> Option<&str> {
    let (_, remainder) = message.split_once('\'')?;
    let (subject, _) = remainder.split_once('\'')?;
    (!subject.is_empty()).then_some(subject)
}

/// Print dead-code analysis results in CodeClimate format.
pub(super) fn print_codeclimate(
    results: &AnalysisResults,
    root: &Path,
    rules: &RulesConfig,
) -> ExitCode {
    emit_codeclimate(fallow_output::build_dead_code_codeclimate(
        results, root, rules,
    ))
}

/// Print CodeClimate output with owner properties added to each finding.
///
/// Calls `fallow_output::build_dead_code_codeclimate` to produce the standard CodeClimate findings, then
/// annotates each entry with `"owner": "@team"` by resolving the
/// finding's location path through the `OwnershipResolver`.
pub(super) fn print_grouped_codeclimate(
    results: &AnalysisResults,
    root: &Path,
    rules: &RulesConfig,
    resolver: &OwnershipResolver,
) -> ExitCode {
    let mut cc_rows = fallow_output::build_dead_code_codeclimate(results, root, rules);
    annotate_dead_code_owner(&mut cc_rows, Some(resolver));
    emit_codeclimate(cc_rows)
}

/// Print health analysis results in CodeClimate format.
pub(super) fn print_health_codeclimate(report: &HealthReport, root: &Path) -> ExitCode {
    emit_codeclimate(fallow_output::build_health_codeclimate(report, root))
}

/// Print health CodeClimate output with a per-finding `group` field.
///
/// Mirrors the dead-code grouped CodeClimate pattern
/// (`print_grouped_codeclimate`): build the standard payload first, then
/// post-process each finding to attach a `group` key derived from the
/// `OwnershipResolver`. Lets GitLab Code Quality and other CodeClimate
/// consumers partition findings per team / package without re-parsing the
/// project structure.
pub(super) fn print_grouped_health_codeclimate(
    report: &HealthReport,
    root: &Path,
    resolver: &OwnershipResolver,
) -> ExitCode {
    let mut cc_rows = fallow_output::build_health_codeclimate(report, root);
    annotate_health_groups(&mut cc_rows, Some(resolver));
    emit_codeclimate(cc_rows)
}

/// Print duplication analysis results in CodeClimate format.
pub(super) fn print_duplication_codeclimate(report: &DuplicationReport, root: &Path) -> ExitCode {
    emit_codeclimate(
        fallow_output::duplication_output::build_duplication_codeclimate::<EngineCloneMetadata>(
            report, root,
        ),
    )
}

/// Print duplication CodeClimate output with a per-finding `group` field.
///
/// Mirrors [`print_grouped_health_codeclimate`]: each clone group is attributed
/// to its largest owner ([`super::duplication_grouping::largest_owner`]) and every
/// CodeClimate finding emitted for that clone group's instances carries the same
/// top-level `group` key. Lets GitLab Code Quality and other CodeClimate
/// consumers partition findings per team / package / directory without
/// re-parsing the project structure.
pub(super) fn print_grouped_duplication_codeclimate(
    report: &DuplicationReport,
    root: &Path,
    resolver: &OwnershipResolver,
) -> ExitCode {
    let mut cc_rows = fallow_output::duplication_output::build_duplication_codeclimate::<
        EngineCloneMetadata,
    >(report, root);
    annotate_duplication_groups(&mut cc_rows, report, root, Some(resolver));
    emit_codeclimate(cc_rows)
}

#[cfg(test)]
#[path = "codeclimate_tests.rs"]
mod tests;
