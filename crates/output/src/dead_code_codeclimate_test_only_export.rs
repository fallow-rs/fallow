//! CodeClimate findings for test-only exports.

use super::*;

pub(super) fn push_test_and_workspace_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    results: &AnalysisResults,
    root: &Path,
    rules: &RulesConfig,
) {
    push_test_only_export_findings(
        cc_rows,
        &results.test_only_exports,
        root,
        rules.test_only_exports,
    );
    push_test_only_file_findings(
        cc_rows,
        &results.test_only_files,
        root,
        rules.test_only_files,
    );
    push_unconsumed_workspace_export_findings(
        cc_rows,
        &results.unconsumed_workspace_exports,
        root,
        rules.unconsumed_workspace_exports,
    );
    low_signal_test::push_low_signal_test_findings(
        cc_rows,
        &results.low_signal_tests,
        root,
        rules.low_signal_tests,
    );
}

fn push_test_only_export_findings(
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

pub(super) fn push_test_only_file_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    files: &[fallow_types::output_dead_code::TestOnlyFileFinding],
    root: &Path,
    severity: Severity,
) {
    for entry in files {
        let level = finding_codeclimate(entry, severity);
        let file = &entry.file;
        let path = cc_path(&file.path, root);
        let fp = codeclimate_fingerprint_hash(&["fallow/test-only-file", &path]);
        cc_rows.push(dead_code_finding(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/test-only-file",
                description: &file.message(),
                severity: level,
                category: "Bug Risk",
                path: &path,
                begin_line: Some(1),
                fingerprint: &fp,
            },
        ));
    }
}

pub(super) fn push_unconsumed_workspace_export_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    exports: &[fallow_types::output_dead_code::UnconsumedWorkspaceExportFinding],
    root: &Path,
    severity: Severity,
) {
    for entry in exports {
        let level = finding_codeclimate(entry, severity);
        let export = &entry.export;
        let path = cc_path(&export.path, root);
        let fp = codeclimate_fingerprint_hash(&[
            "fallow/unconsumed-workspace-export",
            &path,
            &export.package_name,
            &export.subpath,
        ]);
        cc_rows.push(dead_code_finding(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/unconsumed-workspace-export",
                description: &export.message(),
                severity: level,
                category: "Clarity",
                path: &path,
                begin_line: Some(export.line),
                fingerprint: &fp,
            },
        ));
    }
}
