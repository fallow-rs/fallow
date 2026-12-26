//! Shared dead-code CodeClimate finding construction.

#[path = "dead_code_codeclimate_component_health.rs"]
mod component_health;

use std::path::Path;

use crate::{
    CodeClimateFinding, CodeClimateFindingInput, CodeClimateSeverity, build_codeclimate_finding,
    codeclimate_fingerprint_hash, normalize_uri,
};
use fallow_config::{RulesConfig, Severity};
use fallow_types::envelope::AuditIntroduced;
use fallow_types::identity::dead_code_finding_id;
use fallow_types::output_dead_code::{
    EffectiveSeverity, GatedFinding, ReachabilityCaveat, caveat_suffix,
};
use fallow_types::results::AnalysisResults;

#[path = "dead_code_codeclimate_caller_review.rs"]
mod caller_review;
#[path = "dead_code_codeclimate_catalog.rs"]
mod catalog_findings;
#[path = "dead_code_codeclimate_component_io.rs"]
mod component_io;
#[path = "dead_code_codeclimate_low_signal_test.rs"]
mod low_signal_test;
#[path = "dead_code_codeclimate_namespace_escape.rs"]
mod namespace_escape;
#[path = "dead_code_codeclimate_test_only_export.rs"]
mod test_only_export;
use caller_review::{push_absent_component_prop_findings, push_constant_parameter_findings};
use catalog_findings::{
    push_empty_catalog_group_findings, push_misconfigured_dependency_override_findings,
    push_unresolved_catalog_reference_findings, push_unused_catalog_entry_findings,
    push_unused_dependency_override_findings,
};
use component_io::{
    push_unused_component_input_findings, push_unused_component_output_findings,
    push_unused_svelte_event_findings,
};

fn severity_to_codeclimate(s: Severity) -> CodeClimateSeverity {
    match s {
        Severity::Error => CodeClimateSeverity::Major,
        Severity::Warn => CodeClimateSeverity::Minor,
        Severity::Off => unreachable!(),
    }
}

/// The CodeClimate severity for one finding: its gate severity when the
/// finding carries one, otherwise the configured rule severity (a saved report
/// from an older version has no gate severity).
///
/// A saved finding exists, so its rule was on when it was reported. When the
/// config at render time sets the rule `off`, the severity is `minor`.
fn gate_codeclimate(effective: Option<EffectiveSeverity>, rule: Severity) -> CodeClimateSeverity {
    match effective {
        Some(EffectiveSeverity::Error) => CodeClimateSeverity::Major,
        Some(EffectiveSeverity::Warn) => CodeClimateSeverity::Minor,
        None => match rule {
            Severity::Off => CodeClimateSeverity::Minor,
            Severity::Error | Severity::Warn => severity_to_codeclimate(rule),
        },
    }
}

fn finding_codeclimate(finding: &impl GatedFinding, rule: Severity) -> CodeClimateSeverity {
    gate_codeclimate(finding.effective_severity(), rule)
}

fn cc_path(path: &Path, root: &Path) -> String {
    normalize_uri(
        &path
            .strip_prefix(root)
            .unwrap_or(path)
            .display()
            .to_string(),
    )
}

/// The caveat parenthetical a CodeClimate `description` ends with, or an empty
/// string when the verdict rests on a fully analyzed run.
///
/// `description` is the one field GitLab renders inline on the MR diff, and it
/// is also what `CiFinding` carries into the PR-comment and review-comment
/// bodies. Those bodies offer a mutation, so the sentence that offers it has to
/// say when the evidence behind it is incomplete. The suffix is the same
/// parenthetical the human report and the SARIF message already use, so one
/// finding reads identically across every surface.
///
/// Deliberately NOT part of the fingerprint: `codeclimate_fingerprint_hash` is
/// fed rule id plus location by every call site in this file, never the
/// description, so a finding that gains or loses a caveat keeps its identity
/// and no previously resolved review thread reopens.
fn cc_caveat_suffix(caveats: &[ReachabilityCaveat]) -> String {
    caveat_suffix(caveats).unwrap_or_default()
}

/// Build one dead-code finding with its stable fingerprint.
///
/// When the finding has a `finding_id`, the fingerprint is the FNV-1a 64 hash
/// of that id plus `discriminator`, as 16 lowercase hex digits. The id holds
/// no line and no column, so a line shift keeps the fingerprint. The hash
/// covers the full id, not only the hex part of the id, so the `~k` tiebreak
/// suffix keeps two findings with the same base id apart. The 16-hex form is
/// the form that GitLab Code Quality and the review marker regex accept.
/// `discriminator` separates the findings of one finding that emits one finding
/// per location (duplicate exports, unlisted-dependency import sites). See
/// [`location_discriminators`].
///
/// A finding without an id (a saved report from an older version) keeps the
/// location fingerprint.
///
/// `introduced` is the audit flag of the finding. An audit sets it when it
/// compares the run with a base snapshot. The finding then carries the
/// attribution for the inline review comment.
fn dead_code_finding(
    finding_id: Option<&str>,
    introduced: Option<AuditIntroduced>,
    discriminator: &[&str],
    input: CodeClimateFindingInput<'_>,
) -> CodeClimateFinding {
    let mut cc_row = build_codeclimate_finding(input);
    cc_row.audit = introduced.map(|AuditIntroduced(introduced)| audit_review_context(introduced));
    if let Some(id) = finding_id {
        let mut parts = Vec::with_capacity(discriminator.len() + 1);
        parts.push(id);
        parts.extend_from_slice(discriminator);
        cc_row.fingerprint = codeclimate_fingerprint_hash(&parts);
    }
    cc_row
}

/// The audit facts of an inline review comment for a finding that an audit
/// compared with the base snapshot. `introduced` is the audit flag.
pub const fn audit_review_context(introduced: bool) -> crate::AuditReviewContext {
    crate::AuditReviewContext {
        attribution: if introduced {
            crate::AuditFindingAttribution::Introduced
        } else {
            crate::AuditFindingAttribution::Inherited
        },
        gate_exemption: None,
        gate: None,
    }
}

/// The discriminator of each location of one finding, in input order.
///
/// A location is named by what it is, not by where it is. The only content a
/// location carries next to the finding id is its path: the engine reports
/// one unlisted-dependency import site per file, and every location of a
/// duplicate export has the same export name, which the id already holds. So
/// the discriminator is the path. Only locations with the same path (the same
/// content) also get a position: the first by line keeps the bare path, the
/// next one gets `~1`, and so on. A location added to or removed from another
/// file, or after this one in the same file, never changes it.
fn location_discriminators(locations: &[(String, u32, u32)]) -> Vec<Vec<String>> {
    locations
        .iter()
        .enumerate()
        .map(|(index, (path, line, col))| {
            let earlier = locations
                .iter()
                .enumerate()
                .filter(|(other, (other_path, other_line, other_col))| {
                    other_path == path && (other_line, other_col, *other) < (line, col, index)
                })
                .count();
            if earlier == 0 {
                vec![path.clone()]
            } else {
                vec![path.clone(), format!("~{earlier}")]
            }
        })
        .collect()
}

/// Push CodeClimate findings for unused dependencies with a shared structure.
fn push_dep_cc_findings<'a, I>(
    cc_rows: &mut Vec<CodeClimateFinding>,
    deps: I,
    root: &Path,
    rule_id: &str,
    location_label: &str,
    severity: Severity,
) where
    I: IntoIterator<
        Item = (
            &'a fallow_types::results::UnusedDependency,
            &'a [ReachabilityCaveat],
            Option<EffectiveSeverity>,
            Option<&'a str>,
            Option<AuditIntroduced>,
        ),
    >,
{
    for (dep, caveats, effective, finding_id, introduced) in deps {
        let level = gate_codeclimate(effective, severity);
        let path = cc_path(&dep.path, root);
        let line = if dep.line > 0 { Some(dep.line) } else { None };
        let fp = codeclimate_fingerprint_hash(&[rule_id, &dep.package_name]);
        let workspace_context = if dep.used_in_workspaces.is_empty() {
            String::new()
        } else {
            let workspaces = dep
                .used_in_workspaces
                .iter()
                .map(|path| cc_path(path, root))
                .collect::<Vec<_>>()
                .join(", ");
            format!("; imported in other workspaces: {workspaces}")
        };
        cc_rows.push(dead_code_finding(
            finding_id,
            introduced,
            &[],
            CodeClimateFindingInput {
                check_name: rule_id,
                description: &format!(
                    "Package '{}' is in {location_label} but never imported{workspace_context}{}",
                    dep.package_name,
                    cc_caveat_suffix(caveats)
                ),
                severity: level,
                category: "Bug Risk",
                path: &path,
                begin_line: line,
                fingerprint: &fp,
            },
        ));
    }
}

fn push_unused_file_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    files: &[fallow_types::output_dead_code::UnusedFileFinding],
    root: &Path,
    severity: Severity,
) {
    if files.is_empty() {
        return;
    }
    for entry in files {
        let level = finding_codeclimate(entry, severity);
        let path = cc_path(&entry.file.path, root);
        let fp = codeclimate_fingerprint_hash(&["fallow/unused-file", &path]);
        cc_rows.push(dead_code_finding(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/unused-file",
                description: &format!(
                    "File is not reachable from any entry point{}",
                    cc_caveat_suffix(&entry.reachability_caveats)
                ),
                severity: level,
                category: "Bug Risk",
                path: &path,
                begin_line: None,
                fingerprint: &fp,
            },
        ));
    }
}

/// Push CodeClimate findings for unused exports or unused types.
///
/// `direct_label` / `re_export_label` let the same helper produce the right
/// prose for both `unused-export` (Export / Re-export) and `unused-type`
/// (Type export / Type re-export) rule ids.
struct UnusedExportFindingsInput<'a, I> {
    cc_rows: &'a mut Vec<CodeClimateFinding>,
    exports: I,
    root: &'a Path,
    rule_id: &'a str,
    direct_label: &'a str,
    re_export_label: &'a str,
    severity: Severity,
}

fn push_unused_export_findings<'a, I>(input: UnusedExportFindingsInput<'a, I>)
where
    I: IntoIterator<
        Item = (
            &'a fallow_types::results::UnusedExport,
            &'a [ReachabilityCaveat],
            Option<EffectiveSeverity>,
            Option<&'a str>,
            Option<AuditIntroduced>,
        ),
    >,
{
    for (export, caveats, effective, finding_id, introduced) in input.exports {
        let level = gate_codeclimate(effective, input.severity);
        let path = cc_path(&export.path, input.root);
        let kind = if export.is_re_export {
            input.re_export_label
        } else {
            input.direct_label
        };
        let line_str = export.line.to_string();
        let fp =
            codeclimate_fingerprint_hash(&[input.rule_id, &path, &line_str, &export.export_name]);
        input.cc_rows.push(dead_code_finding(
            finding_id,
            introduced,
            &[],
            CodeClimateFindingInput {
                check_name: input.rule_id,
                description: &format!(
                    "{kind} '{}' is never imported by other modules{}",
                    export.export_name,
                    cc_caveat_suffix(caveats)
                ),
                severity: level,
                category: "Bug Risk",
                path: &path,
                begin_line: Some(export.line),
                fingerprint: &fp,
            },
        ));
    }
}

fn push_private_type_leak_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    leaks: &[fallow_types::output_dead_code::PrivateTypeLeakFinding],
    root: &Path,
    severity: Severity,
) {
    if leaks.is_empty() {
        return;
    }
    for entry in leaks {
        let level = finding_codeclimate(entry, severity);
        let leak = &entry.leak;
        let path = cc_path(&leak.path, root);
        let line_str = leak.line.to_string();
        let fp = codeclimate_fingerprint_hash(&[
            "fallow/private-type-leak",
            &path,
            &line_str,
            &leak.export_name,
            &leak.type_name,
        ]);
        cc_rows.push(dead_code_finding(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/private-type-leak",
                description: &format!(
                    "Export '{}' references private type '{}'",
                    leak.export_name, leak.type_name
                ),
                severity: level,
                category: "Bug Risk",
                path: &path,
                begin_line: Some(leak.line),
                fingerprint: &fp,
            },
        ));
    }
}

fn push_deprecated_export_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    findings: &[fallow_types::output_dead_code::DeprecatedExportInUseFinding],
    root: &Path,
    severity: Severity,
) {
    for entry in findings {
        let level = finding_codeclimate(entry, severity);
        let export = &entry.export;
        let path = cc_path(&export.path, root);
        let line_str = export.line.to_string();
        let fp = codeclimate_fingerprint_hash(&[
            "fallow/deprecated-export-in-use",
            &path,
            &line_str,
            &export.export_name,
        ]);
        cc_rows.push(dead_code_finding(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/deprecated-export-in-use",
                description: &export.description(),
                severity: level,
                category: "Compatibility",
                path: &path,
                begin_line: Some(export.line),
                fingerprint: &fp,
            },
        ));
    }
}

fn push_type_only_dep_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    deps: &[fallow_types::output_dead_code::TypeOnlyDependencyFinding],
    root: &Path,
    severity: Severity,
) {
    if deps.is_empty() {
        return;
    }
    for entry in deps {
        let level = finding_codeclimate(entry, severity);
        let dep = &entry.dep;
        let path = cc_path(&dep.path, root);
        let line = if dep.line > 0 { Some(dep.line) } else { None };
        let fp = codeclimate_fingerprint_hash(&["fallow/type-only-dependency", &dep.package_name]);
        cc_rows.push(dead_code_finding(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/type-only-dependency",
                description: &format!(
                    "Package '{}' is only imported via type-only imports (consider moving to devDependencies)",
                    dep.package_name
                ),
                severity: level,
                category: "Bug Risk",
                path: &path,
                begin_line: line,
                fingerprint: &fp,
            },
        ));
    }
}

fn push_test_only_dep_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    deps: &[fallow_types::output_dead_code::TestOnlyDependencyFinding],
    root: &Path,
    severity: Severity,
) {
    if deps.is_empty() {
        return;
    }
    for entry in deps {
        let level = finding_codeclimate(entry, severity);
        let dep = &entry.dep;
        let path = cc_path(&dep.path, root);
        let line = if dep.line > 0 { Some(dep.line) } else { None };
        let fp = codeclimate_fingerprint_hash(&["fallow/test-only-dependency", &dep.package_name]);
        cc_rows.push(dead_code_finding(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/test-only-dependency",
                description: &format!(
                    "Package '{}' is only imported by test files (consider moving to devDependencies)",
                    dep.package_name
                ),
                severity: level,
                category: "Bug Risk",
                path: &path,
                begin_line: line,
                fingerprint: &fp,
            },
        ));
    }
}

fn push_dev_dep_in_prod_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    deps: &[fallow_types::output_dead_code::DevDependencyInProductionFinding],
    root: &Path,
    severity: Severity,
) {
    if deps.is_empty() {
        return;
    }
    for entry in deps {
        let level = finding_codeclimate(entry, severity);
        let dep = &entry.dep;
        let path = cc_path(&dep.path, root);
        let line = if dep.line > 0 { Some(dep.line) } else { None };
        let fp = codeclimate_fingerprint_hash(&[
            "fallow/dev-dependency-in-production",
            &dep.package_name,
        ]);
        cc_rows.push(dead_code_finding(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/dev-dependency-in-production",
                description: &format!(
                    "devDependency '{}' is imported by production code at runtime (consider moving to dependencies)",
                    dep.package_name
                ),
                severity: level,
                category: "Bug Risk",
                path: &path,
                begin_line: line,
                fingerprint: &fp,
            },
        ));
    }
}

/// Push CodeClimate findings for unused enum or class members.
///
/// `entity_label` is `"Enum"` or `"Class"` so the rendered description reads
/// "Enum member ..." or "Class member ..." accordingly.
fn push_unused_member_findings<'a, I>(
    cc_rows: &mut Vec<CodeClimateFinding>,
    members: I,
    root: &Path,
    rule_id: &str,
    entity_label: &str,
    severity: Severity,
) where
    I: IntoIterator<
        Item = (
            &'a fallow_types::results::UnusedMember,
            &'a [ReachabilityCaveat],
            Option<EffectiveSeverity>,
            Option<&'a str>,
            Option<AuditIntroduced>,
        ),
    >,
{
    for (member, caveats, effective, finding_id, introduced) in members {
        let level = gate_codeclimate(effective, severity);
        let path = cc_path(&member.path, root);
        let line_str = member.line.to_string();
        let fp = codeclimate_fingerprint_hash(&[
            rule_id,
            &path,
            &line_str,
            &member.parent_name,
            &member.member_name,
        ]);
        cc_rows.push(dead_code_finding(
            finding_id,
            introduced,
            &[],
            CodeClimateFindingInput {
                check_name: rule_id,
                description: &format!(
                    "{entity_label} member '{}.{}' is never referenced{}",
                    member.parent_name,
                    member.member_name,
                    cc_caveat_suffix(caveats)
                ),
                severity: level,
                category: "Bug Risk",
                path: &path,
                begin_line: Some(member.line),
                fingerprint: &fp,
            },
        ));
    }
}

fn push_unresolved_import_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    imports: &[fallow_types::output_dead_code::UnresolvedImportFinding],
    root: &Path,
    severity: Severity,
) {
    if imports.is_empty() {
        return;
    }
    for entry in imports {
        let level = finding_codeclimate(entry, severity);
        let import = &entry.import;
        let path = cc_path(&import.path, root);
        let line_str = import.line.to_string();
        let fp = codeclimate_fingerprint_hash(&[
            "fallow/unresolved-import",
            &path,
            &line_str,
            &import.specifier,
        ]);
        cc_rows.push(dead_code_finding(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/unresolved-import",
                description: &format!("Import '{}' could not be resolved", import.specifier),
                severity: level,
                category: "Bug Risk",
                path: &path,
                begin_line: Some(import.line),
                fingerprint: &fp,
            },
        ));
    }
}

fn push_unlisted_dep_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    deps: &[fallow_types::output_dead_code::UnlistedDependencyFinding],
    root: &Path,
    severity: Severity,
) {
    if deps.is_empty() {
        return;
    }
    for entry in deps {
        let level = finding_codeclimate(entry, severity);
        let dep = &entry.dep;
        let sites: Vec<(String, u32, u32)> = dep
            .imported_from
            .iter()
            .map(|site| (cc_path(&site.path, root), site.line, site.col))
            .collect();
        let discriminators = location_discriminators(&sites);
        for ((path, line, _), discriminator) in sites.iter().zip(&discriminators) {
            let line_str = line.to_string();
            let discriminator: Vec<&str> = discriminator.iter().map(String::as_str).collect();
            let fp = codeclimate_fingerprint_hash(&[
                "fallow/unlisted-dependency",
                path,
                &line_str,
                &dep.package_name,
            ]);
            cc_rows.push(dead_code_finding(
                entry.finding_id.as_deref(),
                entry.introduced,
                &discriminator,
                CodeClimateFindingInput {
                    check_name: "fallow/unlisted-dependency",
                    description: &format!(
                        "Package '{}' is imported but not listed in package.json",
                        dep.package_name
                    ),
                    severity: level,
                    category: "Bug Risk",
                    path,
                    begin_line: Some(*line),
                    fingerprint: &fp,
                },
            ));
        }
    }
}

fn push_unlisted_binary_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    binaries: &[fallow_types::output_dead_code::UnlistedBinaryFinding],
    root: &Path,
    severity: Severity,
) {
    for entry in binaries {
        let level = finding_codeclimate(entry, severity);
        let binary = &entry.binary;
        let sites: Vec<(String, u32, u32)> = binary
            .used_in
            .iter()
            .map(|site| (cc_path(&site.path, root), site.line, site.col))
            .collect();
        let discriminators = location_discriminators(&sites);
        for ((path, line, _), discriminator) in sites.iter().zip(&discriminators) {
            let line_str = line.to_string();
            let discriminator: Vec<&str> = discriminator.iter().map(String::as_str).collect();
            let fp = codeclimate_fingerprint_hash(&[
                "fallow/unlisted-binary",
                path,
                &line_str,
                &binary.binary_name,
            ]);
            cc_rows.push(dead_code_finding(
                entry.finding_id.as_deref(),
                entry.introduced,
                &discriminator,
                CodeClimateFindingInput {
                    check_name: "fallow/unlisted-binary",
                    description: &format!(
                        "Binary '{}' is used but no installed or listed package provides it",
                        binary.binary_name
                    ),
                    severity: level,
                    category: "Bug Risk",
                    path,
                    begin_line: Some(*line),
                    fingerprint: &fp,
                },
            ));
        }
    }
}

fn push_boundary_coverage_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    violations: &[fallow_types::output_dead_code::BoundaryCoverageViolationFinding],
    root: &Path,
    severity: Severity,
) {
    if violations.is_empty() {
        return;
    }
    for entry in violations {
        let level = finding_codeclimate(entry, severity);
        let v = &entry.violation;
        let path = cc_path(&v.path, root);
        let fp = codeclimate_fingerprint_hash(&["fallow/boundary-coverage", &path]);
        let line = if v.line > 0 { Some(v.line) } else { None };
        cc_rows.push(dead_code_finding(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/boundary-coverage",
                description: &format!("Boundary coverage: {path} matches no configured zone"),
                severity: level,
                category: "Bug Risk",
                path: &path,
                begin_line: line,
                fingerprint: &fp,
            },
        ));
    }
}

fn push_boundary_call_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    violations: &[fallow_types::output_dead_code::BoundaryCallViolationFinding],
    root: &Path,
    severity: Severity,
) {
    if violations.is_empty() {
        return;
    }
    for entry in violations {
        let level = finding_codeclimate(entry, severity);
        let v = &entry.violation;
        let path = cc_path(&v.path, root);
        let fp =
            codeclimate_fingerprint_hash(&["fallow/boundary-call-violation", &path, &v.callee]);
        let line = if v.line > 0 { Some(v.line) } else { None };
        cc_rows.push(dead_code_finding(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/boundary-call-violation",
                description: &format!(
                    "Boundary call: `{}` matches forbidden pattern `{}` in zone '{}'",
                    v.callee, v.pattern, v.zone
                ),
                severity: level,
                category: "Bug Risk",
                path: &path,
                begin_line: line,
                fingerprint: &fp,
            },
        ));
    }
}

fn push_policy_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    violations: &[fallow_types::output_dead_code::PolicyViolationFinding],
    root: &Path,
) {
    use fallow_types::results::PolicyViolationSeverity;

    for entry in violations {
        let v = &entry.violation;
        let path = cc_path(&v.path, root);
        let rule = format!("{}/{}", v.pack, v.rule_id);
        let fp =
            codeclimate_fingerprint_hash(&["fallow/policy-violation", &path, &rule, &v.matched]);
        let line = if v.line > 0 { Some(v.line) } else { None };
        // Severity comes from the EFFECTIVE per-finding value, not the
        // policy-violation master, so a severity: "error" rule under a warn
        // master maps to blocker-level just like the exit-code gate.
        let level = severity_to_codeclimate(match v.severity {
            PolicyViolationSeverity::Error => Severity::Error,
            PolicyViolationSeverity::Warn => Severity::Warn,
        });
        let message = match &v.message {
            Some(message) => format!(
                "Policy violation: `{}` is banned by `{rule}`. {message}",
                v.matched
            ),
            None => format!("Policy violation: `{}` is banned by `{rule}`", v.matched),
        };
        cc_rows.push(dead_code_finding(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/policy-violation",
                description: &message,
                severity: level,
                category: "Bug Risk",
                path: &path,
                begin_line: line,
                fingerprint: &fp,
            },
        ));
    }
}

fn push_invalid_client_export_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    findings: &[fallow_types::output_dead_code::InvalidClientExportFinding],
    root: &Path,
    severity: Severity,
) {
    if findings.is_empty() {
        return;
    }
    for entry in findings {
        let level = finding_codeclimate(entry, severity);
        let e = &entry.export;
        let path = cc_path(&e.path, root);
        let fp =
            codeclimate_fingerprint_hash(&["fallow/invalid-client-export", &path, &e.export_name]);
        let line = if e.line > 0 { Some(e.line) } else { None };
        let message = format!(
            "Export `{}` is not allowed in a \"{}\" file (Next.js server-only / route-config name)",
            e.export_name, e.directive
        );
        cc_rows.push(dead_code_finding(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/invalid-client-export",
                description: &message,
                severity: level,
                category: "Bug Risk",
                path: &path,
                begin_line: line,
                fingerprint: &fp,
            },
        ));
    }
}

fn push_mixed_client_server_barrel_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    findings: &[fallow_types::output_dead_code::MixedClientServerBarrelFinding],
    root: &Path,
    severity: Severity,
) {
    if findings.is_empty() {
        return;
    }
    for entry in findings {
        let level = finding_codeclimate(entry, severity);
        let b = &entry.barrel;
        let path = cc_path(&b.path, root);
        let fp = codeclimate_fingerprint_hash(&[
            "fallow/mixed-client-server-barrel",
            &path,
            &b.client_origin,
            &b.server_origin,
        ]);
        let line = if b.line > 0 { Some(b.line) } else { None };
        let message = format!(
            "Barrel re-exports both a \"use client\" module (`{}`) and a server-only module (`{}`); one import drags the other's directive across the boundary",
            b.client_origin, b.server_origin
        );
        cc_rows.push(dead_code_finding(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/mixed-client-server-barrel",
                description: &message,
                severity: level,
                category: "Bug Risk",
                path: &path,
                begin_line: line,
                fingerprint: &fp,
            },
        ));
    }
}

fn push_misplaced_directive_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    findings: &[fallow_types::output_dead_code::MisplacedDirectiveFinding],
    root: &Path,
    severity: Severity,
) {
    if findings.is_empty() {
        return;
    }
    for entry in findings {
        let level = finding_codeclimate(entry, severity);
        let d = &entry.directive_site;
        let path = cc_path(&d.path, root);
        let fp = codeclimate_fingerprint_hash(&[
            "fallow/misplaced-directive",
            &path,
            &d.line.to_string(),
            &d.directive,
        ]);
        let line = if d.line > 0 { Some(d.line) } else { None };
        let message = format!(
            "Directive `\"{}\"` is not in the leading position, so the RSC bundler ignores it; move it to the top of the file",
            d.directive
        );
        cc_rows.push(dead_code_finding(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/misplaced-directive",
                description: &message,
                severity: level,
                category: "Bug Risk",
                path: &path,
                begin_line: line,
                fingerprint: &fp,
            },
        ));
    }
}

fn push_unprovided_inject_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    findings: &[fallow_types::output_dead_code::UnprovidedInjectFinding],
    root: &Path,
    severity: Severity,
) {
    if findings.is_empty() {
        return;
    }
    for entry in findings {
        let level = finding_codeclimate(entry, severity);
        let i = &entry.inject;
        let path = cc_path(&i.path, root);
        let fp = codeclimate_fingerprint_hash(&[
            "fallow/unprovided-inject",
            &path,
            &i.line.to_string(),
            &i.key_name,
        ]);
        let line = if i.line > 0 { Some(i.line) } else { None };
        let message = format!(
            "inject(`{}`) has no matching provide(`{}`) in this project; at runtime it returns undefined (provide the key or remove this inject)",
            i.key_name, i.key_name
        );
        cc_rows.push(dead_code_finding(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/unprovided-inject",
                description: &message,
                severity: level,
                category: "Bug Risk",
                path: &path,
                begin_line: line,
                fingerprint: &fp,
            },
        ));
    }
}

fn push_unrendered_component_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    findings: &[fallow_types::output_dead_code::UnrenderedComponentFinding],
    root: &Path,
    severity: Severity,
) {
    if findings.is_empty() {
        return;
    }
    for entry in findings {
        let level = finding_codeclimate(entry, severity);
        let c = &entry.component;
        let path = cc_path(&c.path, root);
        let fp = codeclimate_fingerprint_hash(&[
            "fallow/unrendered-component",
            &path,
            &c.line.to_string(),
            &c.component_name,
        ]);
        let line = if c.line > 0 { Some(c.line) } else { None };
        let message = format!(
            "component `{}` is reachable but rendered nowhere in this project (render it somewhere or remove it)",
            c.component_name
        );
        cc_rows.push(dead_code_finding(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/unrendered-component",
                description: &message,
                severity: level,
                category: "Bug Risk",
                path: &path,
                begin_line: line,
                fingerprint: &fp,
            },
        ));
    }
}

fn push_unused_component_prop_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    findings: &[fallow_types::output_dead_code::UnusedComponentPropFinding],
    root: &Path,
    severity: Severity,
) {
    if findings.is_empty() {
        return;
    }
    for entry in findings {
        let level = finding_codeclimate(entry, severity);
        let p = &entry.prop;
        let path = cc_path(&p.path, root);
        let fp = codeclimate_fingerprint_hash(&[
            "fallow/unused-component-prop",
            &path,
            &p.line.to_string(),
            &p.prop_name,
        ]);
        let line = if p.line > 0 { Some(p.line) } else { None };
        let message = format!(
            "prop `{}` is declared but referenced nowhere in component `{}` (remove it or use it)",
            p.prop_name, p.component_name
        );
        cc_rows.push(dead_code_finding(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/unused-component-prop",
                description: &message,
                severity: level,
                category: "Bug Risk",
                path: &path,
                begin_line: line,
                fingerprint: &fp,
            },
        ));
    }
}

fn push_unused_component_emit_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    findings: &[fallow_types::output_dead_code::UnusedComponentEmitFinding],
    root: &Path,
    severity: Severity,
) {
    if findings.is_empty() {
        return;
    }
    for entry in findings {
        let level = finding_codeclimate(entry, severity);
        let e = &entry.emit;
        let path = cc_path(&e.path, root);
        let fp = codeclimate_fingerprint_hash(&[
            "fallow/unused-component-emit",
            &path,
            &e.line.to_string(),
            &e.emit_name,
        ]);
        let line = if e.line > 0 { Some(e.line) } else { None };
        let message = format!(
            "emit `{}` is declared but emitted nowhere in component `{}` (remove it or emit it)",
            e.emit_name, e.component_name
        );
        cc_rows.push(dead_code_finding(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/unused-component-emit",
                description: &message,
                severity: level,
                category: "Bug Risk",
                path: &path,
                begin_line: line,
                fingerprint: &fp,
            },
        ));
    }
}

fn push_unused_effect_layer_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    findings: &[fallow_types::output_dead_code::UnusedEffectLayerFinding],
    root: &Path,
    severity: Severity,
) {
    for entry in findings {
        let level = finding_codeclimate(entry, severity);
        let f = &entry.layer;
        let path = cc_path(&f.path, root);
        let fp = codeclimate_fingerprint_hash(&[
            "fallow/unused-effect-layer",
            &path,
            &f.line.to_string(),
            &f.name,
        ]);
        let line = if f.line > 0 { Some(f.line) } else { None };
        let message = format!(
            "layer `{}` is composed only into layers that nothing uses ({}); compose it into a live layer or remove it",
            f.name,
            f.dead_consumers.join(", ")
        );
        cc_rows.push(dead_code_finding(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/unused-effect-layer",
                description: &message,
                severity: level,
                category: "Bug Risk",
                path: &path,
                begin_line: line,
                fingerprint: &fp,
            },
        ));
    }
}

fn push_duplicate_export_alias_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    findings: &[fallow_types::output_dead_code::DuplicateExportAliasFinding],
    root: &Path,
    severity: Severity,
) {
    for entry in findings {
        let level = finding_codeclimate(entry, severity);
        let f = &entry.alias;
        let path = cc_path(&f.path, root);
        let names = f.export_names.join(",");
        let fp = codeclimate_fingerprint_hash(&[
            "fallow/duplicate-export-alias",
            &path,
            &f.local_name,
            &names,
        ]);
        let line = if f.line > 0 { Some(f.line) } else { None };
        let message = format!(
            "`{}` is exported under {} names ({}); keep one name or add the names to ignoreExports",
            f.local_name,
            f.export_names.len(),
            f.export_names.join(", ")
        );
        cc_rows.push(dead_code_finding(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/duplicate-export-alias",
                description: &message,
                severity: level,
                category: "Duplication",
                path: &path,
                begin_line: line,
                fingerprint: &fp,
            },
        ));
    }
}

fn push_unused_tagged_error_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    findings: &[fallow_types::output_dead_code::UnusedTaggedErrorFinding],
    root: &Path,
    severity: Severity,
) {
    for entry in findings {
        let level = finding_codeclimate(entry, severity);
        let f = &entry.error;
        let path = cc_path(&f.path, root);
        let fp = codeclimate_fingerprint_hash(&[
            "fallow/unused-tagged-error",
            &path,
            &f.line.to_string(),
            &f.name,
        ]);
        let line = if f.line > 0 { Some(f.line) } else { None };
        let message = format!(
            "tagged error `{}` (tag `{}`) is never constructed or failed with; fail with it or remove it",
            f.name, f.tag
        );
        cc_rows.push(dead_code_finding(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/unused-tagged-error",
                description: &message,
                severity: level,
                category: "Bug Risk",
                path: &path,
                begin_line: line,
                fingerprint: &fp,
            },
        ));
    }
}

fn push_unproduced_catch_tag_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    findings: &[fallow_types::output_dead_code::UnproducedCatchTagFinding],
    root: &Path,
    severity: Severity,
) {
    for entry in findings {
        let level = finding_codeclimate(entry, severity);
        let f = &entry.catch_tag;
        let path = cc_path(&f.path, root);
        let fp = codeclimate_fingerprint_hash(&[
            "fallow/unproduced-catch-tag",
            &path,
            &f.line.to_string(),
            &f.tag,
        ]);
        let line = if f.line > 0 { Some(f.line) } else { None };
        let message = format!(
            "catchTag handler for `{}` never runs: no code produces {}",
            f.tag,
            f.candidate_classes.join(", ")
        );
        cc_rows.push(dead_code_finding(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/unproduced-catch-tag",
                description: &message,
                severity: level,
                category: "Bug Risk",
                path: &path,
                begin_line: line,
                fingerprint: &fp,
            },
        ));
    }
}

fn push_unused_server_action_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    findings: &[fallow_types::output_dead_code::UnusedServerActionFinding],
    root: &Path,
    severity: Severity,
) {
    if findings.is_empty() {
        return;
    }
    for entry in findings {
        let level = finding_codeclimate(entry, severity);
        let a = &entry.action;
        let path = cc_path(&a.path, root);
        let fp = codeclimate_fingerprint_hash(&[
            "fallow/unused-server-action",
            &path,
            &a.line.to_string(),
            &a.action_name,
        ]);
        let line = if a.line > 0 { Some(a.line) } else { None };
        let message = format!(
            "server action `{}` is exported from a \"use server\" file but no code in this project references it (wire it to a consumer or remove it)",
            a.action_name
        );
        cc_rows.push(dead_code_finding(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/unused-server-action",
                description: &message,
                severity: level,
                category: "Bug Risk",
                path: &path,
                begin_line: line,
                fingerprint: &fp,
            },
        ));
    }
}

fn push_unused_load_data_key_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    findings: &[fallow_types::output_dead_code::UnusedLoadDataKeyFinding],
    root: &Path,
    severity: Severity,
) {
    if findings.is_empty() {
        return;
    }
    for entry in findings {
        let level = finding_codeclimate(entry, severity);
        let k = &entry.key;
        let path = cc_path(&k.path, root);
        let fp = codeclimate_fingerprint_hash(&[
            "fallow/unused-load-data-key",
            &path,
            &k.line.to_string(),
            &k.key_name,
        ]);
        let line = if k.line > 0 { Some(k.line) } else { None };
        let message = format!(
            "Route data return key `{}` is read by no consumer (no data.<key>, page.data.<key> or useLoaderData() read); delete the key or wire a consumer",
            k.key_name
        );
        cc_rows.push(dead_code_finding(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/unused-load-data-key",
                description: &message,
                severity: level,
                category: "Bug Risk",
                path: &path,
                begin_line: line,
                fingerprint: &fp,
            },
        ));
    }
}

fn push_route_collision_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    findings: &[fallow_types::output_dead_code::RouteCollisionFinding],
    root: &Path,
    severity: Severity,
) {
    if findings.is_empty() {
        return;
    }
    for entry in findings {
        let level = finding_codeclimate(entry, severity);
        let c = &entry.collision;
        let path = cc_path(&c.path, root);
        let fp = codeclimate_fingerprint_hash(&["fallow/route-collision", &path, &c.url]);
        let line = if c.line > 0 { Some(c.line) } else { None };
        let message = format!(
            "Route file resolves to `{}`, also owned by {} other file(s); Next.js fails the build because a URL can have only one owner",
            c.url,
            c.conflicting_paths.len()
        );
        cc_rows.push(dead_code_finding(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/route-collision",
                description: &message,
                severity: level,
                category: "Bug Risk",
                path: &path,
                begin_line: line,
                fingerprint: &fp,
            },
        ));
    }
}

fn push_dynamic_segment_name_conflict_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    findings: &[fallow_types::output_dead_code::DynamicSegmentNameConflictFinding],
    root: &Path,
    severity: Severity,
) {
    if findings.is_empty() {
        return;
    }
    for entry in findings {
        let level = finding_codeclimate(entry, severity);
        let c = &entry.conflict;
        let path = cc_path(&c.path, root);
        let fp = codeclimate_fingerprint_hash(&[
            "fallow/dynamic-segment-name-conflict",
            &path,
            &c.position,
        ]);
        let line = if c.line > 0 { Some(c.line) } else { None };
        let message = format!(
            "Dynamic segments at `{}` use different slug names ({}); Next.js requires one consistent name per dynamic path",
            c.position,
            c.conflicting_segments.join(", ")
        );
        cc_rows.push(dead_code_finding(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/dynamic-segment-name-conflict",
                description: &message,
                severity: level,
                category: "Bug Risk",
                path: &path,
                begin_line: line,
                fingerprint: &fp,
            },
        ));
    }
}

fn push_stale_suppression_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    suppressions: &[fallow_types::results::StaleSuppression],
    root: &Path,
    rules: &RulesConfig,
) {
    if suppressions.is_empty() {
        return;
    }
    for s in suppressions {
        let severity = if s.missing_reason {
            rules.require_suppression_reason
        } else {
            rules.stale_suppressions
        };
        let level = finding_codeclimate(s, severity);
        let path = cc_path(&s.path, root);
        let line_str = s.line.to_string();
        let check_name = if s.missing_reason {
            "fallow/missing-suppression-reason"
        } else {
            "fallow/stale-suppression"
        };
        let fp = codeclimate_fingerprint_hash(&[check_name, &path, &line_str]);
        cc_rows.push(dead_code_finding(
            s.finding_id.as_deref(),
            // The audit sets this flag with `set_stale_suppression_audit_attribution`.
            None,
            &[],
            CodeClimateFindingInput {
                check_name,
                description: &s.display_message(),
                severity: level,
                category: "Bug Risk",
                path: &path,
                begin_line: Some(s.line),
                fingerprint: &fp,
            },
        ));
    }
}

/// Build CodeClimate findings from dead-code results. Use
/// [`crate::codeclimate_findings_to_value`] to serialize them.
#[must_use]
pub fn build_dead_code_codeclimate(
    results: &AnalysisResults,
    root: &Path,
    rules: &RulesConfig,
) -> Vec<CodeClimateFinding> {
    CodeClimateBuilder {
        cc_rows: Vec::new(),
        results,
        root,
        rules,
    }
    .build()
}

struct CodeClimateBuilder<'a> {
    cc_rows: Vec<CodeClimateFinding>,
    results: &'a AnalysisResults,
    root: &'a Path,
    rules: &'a RulesConfig,
}

impl CodeClimateBuilder<'_> {
    fn build(mut self) -> Vec<CodeClimateFinding> {
        self.push_file_and_export_findings();
        self.push_private_type_leak_findings();
        push_deprecated_export_findings(
            &mut self.cc_rows,
            &self.results.deprecated_exports_in_use,
            self.root,
            self.rules.deprecated_exports_in_use,
        );
        self.push_package_dependency_findings();
        self.push_type_test_dependency_findings();
        self.push_member_findings();
        self.push_import_and_duplicate_findings();
        self.push_graph_findings();
        self.push_boundary_findings();
        self.push_suppression_and_catalog_findings();
        self.push_override_findings();
        self.push_prop_drilling_findings();
        self.push_component_shape_findings();
        self.cc_rows
    }

    fn push_file_and_export_findings(&mut self) {
        push_unused_file_findings(
            &mut self.cc_rows,
            &self.results.unused_files,
            self.root,
            self.rules.unused_files,
        );
        push_unused_export_findings(UnusedExportFindingsInput {
            cc_rows: &mut self.cc_rows,
            exports: self.results.unused_exports.iter().map(|e| {
                (
                    &e.export,
                    e.reachability_caveats.as_slice(),
                    e.effective_severity,
                    e.finding_id.as_deref(),
                    e.introduced,
                )
            }),
            root: self.root,
            rule_id: "fallow/unused-export",
            direct_label: "Export",
            re_export_label: "Re-export",
            severity: self.rules.unused_exports,
        });
        push_unused_export_findings(UnusedExportFindingsInput {
            cc_rows: &mut self.cc_rows,
            exports: self.results.unused_types.iter().map(|e| {
                (
                    &e.export,
                    e.reachability_caveats.as_slice(),
                    e.effective_severity,
                    e.finding_id.as_deref(),
                    e.introduced,
                )
            }),
            root: self.root,
            rule_id: "fallow/unused-type",
            direct_label: "Type export",
            re_export_label: "Type re-export",
            severity: self.rules.unused_types,
        });
    }

    fn push_private_type_leak_findings(&mut self) {
        push_private_type_leak_findings(
            &mut self.cc_rows,
            &self.results.private_type_leaks,
            self.root,
            self.rules.private_type_leaks,
        );
    }

    fn push_package_dependency_findings(&mut self) {
        push_dep_cc_findings(
            &mut self.cc_rows,
            self.results.unused_dependencies.iter().map(|f| {
                (
                    &f.dep,
                    f.reachability_caveats.as_slice(),
                    f.effective_severity,
                    f.finding_id.as_deref(),
                    f.introduced,
                )
            }),
            self.root,
            "fallow/unused-dependency",
            "dependencies",
            self.rules.unused_dependencies,
        );
        push_dep_cc_findings(
            &mut self.cc_rows,
            self.results.unused_dev_dependencies.iter().map(|f| {
                (
                    &f.dep,
                    f.reachability_caveats.as_slice(),
                    f.effective_severity,
                    f.finding_id.as_deref(),
                    f.introduced,
                )
            }),
            self.root,
            "fallow/unused-dev-dependency",
            "devDependencies",
            self.rules.unused_dev_dependencies,
        );
        push_dep_cc_findings(
            &mut self.cc_rows,
            self.results.unused_optional_dependencies.iter().map(|f| {
                (
                    &f.dep,
                    f.reachability_caveats.as_slice(),
                    f.effective_severity,
                    f.finding_id.as_deref(),
                    f.introduced,
                )
            }),
            self.root,
            "fallow/unused-optional-dependency",
            "optionalDependencies",
            self.rules.unused_optional_dependencies,
        );
    }

    fn push_type_test_dependency_findings(&mut self) {
        push_type_only_dep_findings(
            &mut self.cc_rows,
            &self.results.type_only_dependencies,
            self.root,
            self.rules.type_only_dependencies,
        );
        push_test_only_dep_findings(
            &mut self.cc_rows,
            &self.results.test_only_dependencies,
            self.root,
            self.rules.test_only_dependencies,
        );
        push_dev_dep_in_prod_findings(
            &mut self.cc_rows,
            &self.results.dev_dependencies_in_production,
            self.root,
            self.rules.dev_dependencies_in_production,
        );
    }

    fn push_member_findings(&mut self) {
        push_unused_member_findings(
            &mut self.cc_rows,
            self.results.unused_enum_members.iter().map(|m| {
                (
                    &m.member,
                    m.reachability_caveats.as_slice(),
                    m.effective_severity,
                    m.finding_id.as_deref(),
                    m.introduced,
                )
            }),
            self.root,
            "fallow/unused-enum-member",
            "Enum",
            self.rules.unused_enum_members,
        );
        push_unused_member_findings(
            &mut self.cc_rows,
            self.results.unused_class_members.iter().map(|m| {
                (
                    &m.member,
                    m.reachability_caveats.as_slice(),
                    m.effective_severity,
                    m.finding_id.as_deref(),
                    m.introduced,
                )
            }),
            self.root,
            "fallow/unused-class-member",
            "Class",
            self.rules.unused_class_members,
        );
        push_unused_member_findings(
            &mut self.cc_rows,
            self.results.unused_store_members.iter().map(|m| {
                (
                    &m.member,
                    m.reachability_caveats.as_slice(),
                    m.effective_severity,
                    m.finding_id.as_deref(),
                    m.introduced,
                )
            }),
            self.root,
            "fallow/unused-store-member",
            "Store",
            self.rules.unused_store_members,
        );
        push_unused_member_findings(
            &mut self.cc_rows,
            self.results.unused_namespace_members.iter().map(|m| {
                (
                    &m.member,
                    m.reachability_caveats.as_slice(),
                    m.effective_severity,
                    m.finding_id.as_deref(),
                    m.introduced,
                )
            }),
            self.root,
            "fallow/unused-namespace-member",
            "Namespace",
            self.rules.unused_namespace_members,
        );
        push_unused_member_findings(
            &mut self.cc_rows,
            self.results.unused_protected_class_members.iter().map(|m| {
                (
                    &m.member,
                    m.reachability_caveats.as_slice(),
                    m.effective_severity,
                    m.finding_id.as_deref(),
                    m.introduced,
                )
            }),
            self.root,
            "fallow/unused-protected-class-member",
            "Protected class",
            self.rules.unused_protected_class_members,
        );
        namespace_escape::push_namespace_escape_findings(
            &mut self.cc_rows,
            &self.results.namespace_escapes,
            self.root,
            self.rules.namespace_escapes,
        );
        self.push_test_and_workspace_findings();
    }

    fn push_test_and_workspace_findings(&mut self) {
        test_only_export::push_test_only_export_findings(
            &mut self.cc_rows,
            &self.results.test_only_exports,
            self.root,
            self.rules.test_only_exports,
        );
        test_only_export::push_test_only_file_findings(
            &mut self.cc_rows,
            &self.results.test_only_files,
            self.root,
            self.rules.test_only_files,
        );
        test_only_export::push_unconsumed_workspace_export_findings(
            &mut self.cc_rows,
            &self.results.unconsumed_workspace_exports,
            self.root,
            self.rules.unconsumed_workspace_exports,
        );
        low_signal_test::push_low_signal_test_findings(
            &mut self.cc_rows,
            &self.results.low_signal_tests,
            self.root,
            self.rules.low_signal_tests,
        );
    }

    fn push_import_and_duplicate_findings(&mut self) {
        push_unresolved_import_findings(
            &mut self.cc_rows,
            &self.results.unresolved_imports,
            self.root,
            self.rules.unresolved_imports,
        );
        push_unlisted_dep_findings(
            &mut self.cc_rows,
            &self.results.unlisted_dependencies,
            self.root,
            self.rules.unlisted_dependencies,
        );
        push_unlisted_binary_findings(
            &mut self.cc_rows,
            &self.results.unlisted_binaries,
            self.root,
            self.rules.unlisted_binaries,
        );
        push_duplicate_export_findings(
            &mut self.cc_rows,
            &self.results.duplicate_exports,
            self.root,
            self.rules.duplicate_exports,
        );
    }

    fn push_graph_findings(&mut self) {
        push_circular_dep_findings(
            &mut self.cc_rows,
            &self.results.circular_dependencies,
            self.root,
            self.rules.circular_dependencies,
        );
        push_re_export_cycle_findings(
            &mut self.cc_rows,
            &self.results.re_export_cycles,
            self.root,
            self.rules.re_export_cycle,
        );
        push_package_cycle_findings(
            &mut self.cc_rows,
            &self.results.package_cycles,
            self.root,
            self.rules.package_cycle,
        );
    }

    fn push_boundary_findings(&mut self) {
        self.push_architecture_boundary_findings();
        self.push_client_server_boundary_findings();
        self.push_component_boundary_findings();
        self.push_framework_route_findings();
    }

    fn push_architecture_boundary_findings(&mut self) {
        push_boundary_violation_findings(
            &mut self.cc_rows,
            &self.results.boundary_violations,
            self.root,
            self.rules.boundary_violation,
        );
        push_boundary_coverage_findings(
            &mut self.cc_rows,
            &self.results.boundary_coverage_violations,
            self.root,
            self.rules.boundary_coverage,
        );
        push_boundary_call_findings(
            &mut self.cc_rows,
            &self.results.boundary_call_violations,
            self.root,
            self.rules.boundary_call_violation,
        );
        push_policy_findings(
            &mut self.cc_rows,
            &self.results.policy_violations,
            self.root,
        );
    }

    fn push_client_server_boundary_findings(&mut self) {
        push_invalid_client_export_findings(
            &mut self.cc_rows,
            &self.results.invalid_client_exports,
            self.root,
            self.rules.invalid_client_export,
        );
        push_mixed_client_server_barrel_findings(
            &mut self.cc_rows,
            &self.results.mixed_client_server_barrels,
            self.root,
            self.rules.mixed_client_server_barrel,
        );
        push_misplaced_directive_findings(
            &mut self.cc_rows,
            &self.results.misplaced_directives,
            self.root,
            self.rules.misplaced_directive,
        );
    }

    fn push_component_boundary_findings(&mut self) {
        push_unprovided_inject_findings(
            &mut self.cc_rows,
            &self.results.unprovided_injects,
            self.root,
            self.rules.unprovided_injects,
        );
        push_unrendered_component_findings(
            &mut self.cc_rows,
            &self.results.unrendered_components,
            self.root,
            self.rules.unrendered_components,
        );
        push_absent_component_prop_findings(
            &mut self.cc_rows,
            &self.results.absent_component_props,
            self.root,
            self.rules.absent_component_props,
        );
        push_constant_parameter_findings(
            &mut self.cc_rows,
            &self.results.constant_parameters,
            self.root,
            self.rules.constant_parameters,
        );
        push_unused_component_prop_findings(
            &mut self.cc_rows,
            &self.results.unused_component_props,
            self.root,
            self.rules.unused_component_props,
        );
        push_unused_component_emit_findings(
            &mut self.cc_rows,
            &self.results.unused_component_emits,
            self.root,
            self.rules.unused_component_emits,
        );
        push_unused_component_input_findings(
            &mut self.cc_rows,
            &self.results.unused_component_inputs,
            self.root,
            self.rules.unused_component_inputs,
        );
        push_unused_component_output_findings(
            &mut self.cc_rows,
            &self.results.unused_component_outputs,
            self.root,
            self.rules.unused_component_outputs,
        );
        push_unused_svelte_event_findings(
            &mut self.cc_rows,
            &self.results.unused_svelte_events,
            self.root,
            self.rules.unused_svelte_events,
        );
        push_unused_effect_layer_findings(
            &mut self.cc_rows,
            &self.results.unused_effect_layers,
            self.root,
            self.rules.unused_effect_layers,
        );
        push_duplicate_export_alias_findings(
            &mut self.cc_rows,
            &self.results.duplicate_export_aliases,
            self.root,
            self.rules.duplicate_export_aliases,
        );
        push_unused_tagged_error_findings(
            &mut self.cc_rows,
            &self.results.unused_tagged_errors,
            self.root,
            self.rules.unused_tagged_errors,
        );
        push_unproduced_catch_tag_findings(
            &mut self.cc_rows,
            &self.results.unproduced_catch_tags,
            self.root,
            self.rules.unproduced_catch_tags,
        );
    }

    fn push_framework_route_findings(&mut self) {
        push_unused_server_action_findings(
            &mut self.cc_rows,
            &self.results.unused_server_actions,
            self.root,
            self.rules.unused_server_actions,
        );
        push_unused_load_data_key_findings(
            &mut self.cc_rows,
            &self.results.unused_load_data_keys,
            self.root,
            self.rules.unused_load_data_keys,
        );
        push_route_collision_findings(
            &mut self.cc_rows,
            &self.results.route_collisions,
            self.root,
            self.rules.route_collision,
        );
        push_dynamic_segment_name_conflict_findings(
            &mut self.cc_rows,
            &self.results.dynamic_segment_name_conflicts,
            self.root,
            self.rules.dynamic_segment_name_conflict,
        );
    }

    fn push_suppression_and_catalog_findings(&mut self) {
        push_stale_suppression_findings(
            &mut self.cc_rows,
            &self.results.stale_suppressions,
            self.root,
            self.rules,
        );
        push_unused_catalog_entry_findings(
            &mut self.cc_rows,
            &self.results.unused_catalog_entries,
            self.root,
            self.rules.unused_catalog_entries,
        );
        push_empty_catalog_group_findings(
            &mut self.cc_rows,
            &self.results.empty_catalog_groups,
            self.root,
            self.rules.empty_catalog_groups,
        );
        push_unresolved_catalog_reference_findings(
            &mut self.cc_rows,
            &self.results.unresolved_catalog_references,
            self.root,
            self.rules.unresolved_catalog_references,
        );
    }

    fn push_override_findings(&mut self) {
        push_unused_dependency_override_findings(
            &mut self.cc_rows,
            &self.results.unused_dependency_overrides,
            self.root,
            self.rules.unused_dependency_overrides,
        );
        push_misconfigured_dependency_override_findings(
            &mut self.cc_rows,
            &self.results.misconfigured_dependency_overrides,
            self.root,
            self.rules.misconfigured_dependency_overrides,
        );
    }
}

#[path = "dead_code_codeclimate_duplicates.rs"]
mod dead_code_codeclimate_duplicates;
use dead_code_codeclimate_duplicates::push_duplicate_export_findings;

#[path = "dead_code_codeclimate_boundary.rs"]
mod boundary_render;
use boundary_render::push_boundary_violation_findings;

#[path = "dead_code_codeclimate_cycles.rs"]
mod cycles;
use cycles::{
    push_circular_dep_findings, push_package_cycle_findings, push_re_export_cycle_findings,
};

#[cfg(test)]
#[path = "dead_code_codeclimate_tests.rs"]
mod tests;
