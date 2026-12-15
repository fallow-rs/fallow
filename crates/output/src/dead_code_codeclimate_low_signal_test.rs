//! CodeClimate findings for low-signal tests.

use super::*;

pub(super) fn push_low_signal_test_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    tests: &[fallow_types::output_dead_code::LowSignalTestFinding],
    root: &Path,
    severity: Severity,
) {
    for entry in tests {
        let level = finding_codeclimate(entry, severity);
        let test = &entry.test;
        let path = cc_path(&test.path, root);
        let title_key = test.identity_title_key();
        let fp = codeclimate_fingerprint_hash(&[
            "fallow/low-signal-test",
            &path,
            test.category.as_str(),
            &title_key,
        ]);
        cc_rows.push(dead_code_finding(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/low-signal-test",
                description: &test.message(),
                severity: level,
                category: "Bug Risk",
                path: &path,
                begin_line: Some(test.line),
                fingerprint: &fp,
            },
        ));
    }
}
