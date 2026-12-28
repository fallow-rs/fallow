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
    push_unused_package_import_findings(
        cc_rows,
        &results.unused_package_imports,
        root,
        rules.unused_package_imports,
    );
    push_missing_package_target_findings(
        cc_rows,
        &results.missing_package_targets,
        root,
        rules.missing_package_targets,
    );
    low_signal_test::push_low_signal_test_findings(
        cc_rows,
        &results.low_signal_tests,
        root,
        rules.low_signal_tests,
    );
    write_outside_transaction::push_write_outside_transaction_findings(
        cc_rows,
        &results.writes_outside_transaction,
        root,
        rules.writes_outside_transaction,
    );
    missing_unique_constraint::push_missing_unique_constraint_findings(
        cc_rows,
        &results.missing_unique_constraints,
        root,
        rules.missing_unique_constraints,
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

fn push_unused_package_import_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    imports: &[fallow_types::output_dead_code::UnusedPackageImportFinding],
    root: &Path,
    severity: Severity,
) {
    for entry in imports {
        let level = finding_codeclimate(entry, severity);
        let import = &entry.import;
        let path = cc_path(&import.path, root);
        let fp = codeclimate_fingerprint_hash(&[
            "fallow/unused-package-import",
            &path,
            &import.package_name,
            &import.specifier,
        ]);
        cc_rows.push(dead_code_finding(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/unused-package-import",
                description: &import.message(),
                severity: level,
                category: "Clarity",
                path: &path,
                begin_line: Some(import.line),
                fingerprint: &fp,
            },
        ));
    }
}

fn push_missing_package_target_findings(
    cc_rows: &mut Vec<CodeClimateFinding>,
    targets: &[fallow_types::output_dead_code::MissingPackageTargetFinding],
    root: &Path,
    severity: Severity,
) {
    for entry in targets {
        let level = finding_codeclimate(entry, severity);
        let target = &entry.target;
        let path = cc_path(&target.path, root);
        let fp = codeclimate_fingerprint_hash(&[
            "fallow/missing-package-target",
            &path,
            &target.package_name,
            &target.field,
            &target.specifier,
            &target.target,
        ]);
        cc_rows.push(dead_code_finding(
            entry.finding_id.as_deref(),
            entry.introduced,
            &[],
            CodeClimateFindingInput {
                check_name: "fallow/missing-package-target",
                description: &target.message(),
                severity: level,
                category: "Bug Risk",
                path: &path,
                begin_line: Some(target.line),
                fingerprint: &fp,
            },
        ));
    }
}
