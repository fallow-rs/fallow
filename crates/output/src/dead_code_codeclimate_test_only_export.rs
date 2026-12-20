//! CodeClimate findings for test-only exports.

use super::*;

pub(super) fn push_test_only_export_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    exports: &[fallow_types::output_dead_code::TestOnlyExportFinding],
    root: &Path,
    severity: Severity,
) {
    for entry in exports {
        let level = finding_codeclimate(entry, severity);
        let export = &entry.export;
        let path = cc_path(&export.path, root);
        let parts = [
            "fallow/test-only-export",
            &path,
            &export.export_name,
            "type",
        ];
        let fp = codeclimate_fingerprint_hash(if export.is_type_only {
            &parts
        } else {
            &parts[..3]
        });
        cc_rows.push(dead_code_finding(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/test-only-export",
                description: &export.message(),
                severity: level,
                category: "Bug Risk",
                path: &path,
                begin_line: Some(export.line),
                fingerprint: &fp,
            },
        ));
    }
}
