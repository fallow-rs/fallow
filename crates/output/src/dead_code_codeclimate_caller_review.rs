//! CodeClimate findings for findings that list the inspected callers.

use std::path::Path;

use crate::{CodeClimateFinding, CodeClimateFindingInput, codeclimate_fingerprint_hash};
use fallow_config::{RulesConfig, Severity};
use fallow_types::results::AnalysisResults;

use super::{cc_path, dead_code_finding, finding_codeclimate};

/// Report each finding of the rules that inspect the callers of a declaration.
pub(super) fn push_caller_review_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    results: &AnalysisResults,
    root: &Path,
    rules: &RulesConfig,
) {
    push_absent_component_prop_findings(
        cc_rows,
        &results.absent_component_props,
        root,
        rules.absent_component_props,
    );
    push_constant_parameter_findings(
        cc_rows,
        &results.constant_parameters,
        root,
        rules.constant_parameters,
    );
    push_unused_return_key_findings(
        cc_rows,
        &results.unused_return_keys,
        root,
        rules.unused_return_keys,
    );
    push_unused_argument_key_findings(
        cc_rows,
        &results.unused_argument_keys,
        root,
        rules.unused_argument_keys,
    );
    push_absent_component_slot_findings(
        cc_rows,
        &results.absent_component_slots,
        root,
        rules.absent_component_slots,
    );
    push_absent_component_listener_findings(
        cc_rows,
        &results.absent_component_listeners,
        root,
        rules.absent_component_listeners,
    );
}

fn push_absent_component_prop_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    findings: &[fallow_types::output_dead_code::AbsentComponentPropFinding],
    root: &Path,
    severity: Severity,
) {
    for finding in findings {
        let prop = &finding.prop;
        let path = cc_path(&prop.path, root);
        let fingerprint = codeclimate_fingerprint_hash(&[
            "fallow/absent-component-prop",
            &path,
            &prop.component_name,
            &prop.prop_name,
        ]);
        let description = format!(
            "Optional prop '{}.{}' is absent from inspected callers. {}",
            prop.component_name, prop.prop_name, prop.explanation
        );
        cc_rows.push(dead_code_finding(
            finding.finding_id.as_deref(),
            finding.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/absent-component-prop",
                description: &description,
                severity: finding_codeclimate(finding, severity),
                category: "Clarity",
                path: &path,
                begin_line: Some(prop.line),
                fingerprint: &fingerprint,
            },
        ));
    }
}

fn push_constant_parameter_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    findings: &[fallow_types::results::ConstantParameterFinding],
    root: &Path,
    severity: Severity,
) {
    for finding in findings {
        let parameter = &finding.parameter;
        let path = cc_path(&parameter.path, root);
        let fingerprint = codeclimate_fingerprint_hash(&[
            "fallow/constant-parameter",
            &path,
            &parameter.function_name,
            &parameter.parameter_name,
        ]);
        let description = format!(
            "Parameter '{}' of '{}': {}. {}",
            parameter.label(),
            parameter.function_name,
            parameter.summary(),
            parameter.explanation
        );
        cc_rows.push(dead_code_finding(
            finding.finding_id.as_deref(),
            finding.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/constant-parameter",
                description: &description,
                severity: finding_codeclimate(finding, severity),
                category: "Clarity",
                path: &path,
                begin_line: Some(parameter.line),
                fingerprint: &fingerprint,
            },
        ));
    }
}

fn push_unused_return_key_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    findings: &[fallow_types::results::UnusedReturnKeyFinding],
    root: &Path,
    severity: Severity,
) {
    for finding in findings {
        let key = &finding.key;
        let path = cc_path(&key.path, root);
        let fingerprint = codeclimate_fingerprint_hash(&[
            "fallow/unused-return-key",
            &path,
            &key.function_name,
            &key.key_name,
        ]);
        let description = key.message();
        cc_rows.push(dead_code_finding(
            finding.finding_id.as_deref(),
            finding.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/unused-return-key",
                description: &description,
                severity: finding_codeclimate(finding, severity),
                category: "Clarity",
                path: &path,
                begin_line: Some(key.line),
                fingerprint: &fingerprint,
            },
        ));
    }
}

fn push_unused_argument_key_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    findings: &[fallow_types::results::UnusedArgumentKeyFinding],
    root: &Path,
    severity: Severity,
) {
    for finding in findings {
        let key = &finding.key;
        let path = cc_path(&key.path, root);
        let parameter = key
            .parameter_name
            .clone()
            .unwrap_or_else(|| key.parameter_index.to_string());
        let fingerprint = codeclimate_fingerprint_hash(&[
            "fallow/unused-argument-key",
            &path,
            &key.function_name,
            &parameter,
            &key.key_name,
        ]);
        let description = key.message();
        cc_rows.push(dead_code_finding(
            finding.finding_id.as_deref(),
            finding.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/unused-argument-key",
                description: &description,
                severity: finding_codeclimate(finding, severity),
                category: "Clarity",
                path: &path,
                begin_line: Some(key.line),
                fingerprint: &fingerprint,
            },
        ));
    }
}

fn push_absent_component_slot_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    findings: &[fallow_types::results::AbsentComponentSlotFinding],
    root: &Path,
    severity: Severity,
) {
    for finding in findings {
        let slot = &finding.slot;
        let path = cc_path(&slot.path, root);
        let fingerprint = codeclimate_fingerprint_hash(&[
            "fallow/absent-component-slot",
            &path,
            &slot.component_name,
            &slot.slot_name,
        ]);
        let description = slot.message();
        cc_rows.push(dead_code_finding(
            finding.finding_id.as_deref(),
            finding.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/absent-component-slot",
                description: &description,
                severity: finding_codeclimate(finding, severity),
                category: "Clarity",
                path: &path,
                begin_line: Some(slot.line),
                fingerprint: &fingerprint,
            },
        ));
    }
}

fn push_absent_component_listener_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    findings: &[fallow_types::results::AbsentComponentListenerFinding],
    root: &Path,
    severity: Severity,
) {
    for finding in findings {
        let listener = &finding.listener;
        let path = cc_path(&listener.path, root);
        let fingerprint = codeclimate_fingerprint_hash(&[
            "fallow/absent-component-listener",
            &path,
            &listener.component_name,
            &listener.emit_name,
        ]);
        let description = listener.message();
        cc_rows.push(dead_code_finding(
            finding.finding_id.as_deref(),
            finding.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/absent-component-listener",
                description: &description,
                severity: finding_codeclimate(finding, severity),
                category: "Clarity",
                path: &path,
                begin_line: Some(listener.line),
                fingerprint: &fingerprint,
            },
        ));
    }
}
