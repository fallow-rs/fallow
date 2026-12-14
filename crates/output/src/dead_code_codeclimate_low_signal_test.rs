//! CodeClimate issues for low-signal tests.

use super::*;

pub(super) fn push_low_signal_test_issues(
    issues: &mut Vec<CodeClimateIssue>,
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
        issues.push(dead_code_issue(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateIssueInput {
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
