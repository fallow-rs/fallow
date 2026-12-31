//! CodeClimate findings for findings that list the inspected callers.

use std::path::Path;

use crate::{CodeClimateFinding, CodeClimateFindingInput, codeclimate_fingerprint_hash};
use fallow_config::Severity;

use super::{cc_path, dead_code_finding, finding_codeclimate};

pub(super) fn push_absent_component_prop_findings(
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

pub(super) fn push_constant_parameter_findings(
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

pub(super) fn push_unused_return_key_findings(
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

pub(super) fn push_unused_argument_key_findings(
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
