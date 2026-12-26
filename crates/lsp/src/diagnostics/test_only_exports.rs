//! Diagnostics for exports that only test-side files use.

use crate::editor::EditorAnalysisResults as AnalysisResults;
use fallow_types::output_dead_code::{EffectiveSeverity, TestOnlyExportFinding};
use ls_types::{Diagnostic, DiagnosticSeverity, NumberOrString, Uri};
use rustc_hash::FxHashMap;

use super::{doc_link_for_code, finding_data};
use crate::position::{PositionMapper, line_range_from_byte_col};

const CODE: &str = "test-only-export";

/// Push one diagnostic on the export line of each test-only export. The
/// severity follows the rule: `error` gives an error, `warn` a warning.
pub fn push_test_only_export_diagnostics(
    map: &mut FxHashMap<Uri, Vec<Diagnostic>>,
    results: &AnalysisResults,
    mapper: &mut PositionMapper,
) {
    for finding in &results.test_only_exports {
        let Some(uri) = Uri::from_file_path(&finding.export.path) else {
            continue;
        };
        let diagnostic = test_only_export_diagnostic(finding, mapper);
        map.entry(uri).or_default().push(diagnostic);
    }
}

/// The diagnostic of one test-only export, on its export line.
#[must_use]
pub fn test_only_export_diagnostic(
    finding: &TestOnlyExportFinding,
    mapper: &mut PositionMapper,
) -> Diagnostic {
    let export = &finding.export;
    let range = line_range_from_byte_col(
        mapper,
        &export.path,
        export.line.saturating_sub(1),
        export.col,
    );
    Diagnostic {
        range,
        severity: Some(match finding.effective_severity {
            Some(EffectiveSeverity::Error) => DiagnosticSeverity::ERROR,
            _ => DiagnosticSeverity::WARNING,
        }),
        source: Some("fallow".to_string()),
        code: Some(NumberOrString::String(CODE.to_string())),
        code_description: doc_link_for_code(CODE),
        message: export.message(),
        data: finding_data(finding.finding_id.as_deref()),
        ..Default::default()
    }
}

/// Push one file-level diagnostic for each test-only file.
pub fn push_test_only_file_diagnostics(
    map: &mut FxHashMap<Uri, Vec<Diagnostic>>,
    results: &AnalysisResults,
) {
    const FILE_CODE: &str = "test-only-file";
    for finding in &results.test_only_files {
        let Some(uri) = Uri::from_file_path(&finding.file.path) else {
            continue;
        };
        let diagnostic = Diagnostic {
            range: ls_types::Range::default(),
            severity: Some(match finding.effective_severity {
                Some(EffectiveSeverity::Error) => DiagnosticSeverity::ERROR,
                _ => DiagnosticSeverity::WARNING,
            }),
            source: Some("fallow".to_string()),
            code: Some(NumberOrString::String(FILE_CODE.to_string())),
            code_description: doc_link_for_code(FILE_CODE),
            message: finding.file.message(),
            data: finding_data(finding.finding_id.as_deref()),
            ..Default::default()
        };
        map.entry(uri).or_default().push(diagnostic);
    }
}

/// Push one diagnostic on the subpath line in `package.json` for each
/// unconsumed workspace export.
pub fn push_unconsumed_workspace_export_diagnostics(
    map: &mut FxHashMap<Uri, Vec<Diagnostic>>,
    results: &AnalysisResults,
    mapper: &mut PositionMapper,
) {
    const WORKSPACE_EXPORT_CODE: &str = "unconsumed-workspace-export";
    for finding in &results.unconsumed_workspace_exports {
        let Some(uri) = Uri::from_file_path(&finding.export.path) else {
            continue;
        };
        let export = &finding.export;
        let range =
            line_range_from_byte_col(mapper, &export.path, export.line.saturating_sub(1), 0);
        let diagnostic = Diagnostic {
            range,
            severity: Some(match finding.effective_severity {
                Some(EffectiveSeverity::Error) => DiagnosticSeverity::ERROR,
                _ => DiagnosticSeverity::WARNING,
            }),
            source: Some("fallow".to_string()),
            code: Some(NumberOrString::String(WORKSPACE_EXPORT_CODE.to_string())),
            code_description: doc_link_for_code(WORKSPACE_EXPORT_CODE),
            message: export.message(),
            data: finding_data(finding.finding_id.as_deref()),
            ..Default::default()
        };
        map.entry(uri).or_default().push(diagnostic);
    }
}

/// Push one diagnostic on the `#imports` key line in `package.json` for each
/// unused package import.
pub fn push_unused_package_import_diagnostics(
    map: &mut FxHashMap<Uri, Vec<Diagnostic>>,
    results: &AnalysisResults,
    mapper: &mut PositionMapper,
) {
    const UNUSED_IMPORT_CODE: &str = "unused-package-import";
    for finding in &results.unused_package_imports {
        let Some(uri) = Uri::from_file_path(&finding.import.path) else {
            continue;
        };
        let import = &finding.import;
        let range =
            line_range_from_byte_col(mapper, &import.path, import.line.saturating_sub(1), 0);
        let diagnostic = Diagnostic {
            range,
            severity: Some(match finding.effective_severity {
                Some(EffectiveSeverity::Error) => DiagnosticSeverity::ERROR,
                _ => DiagnosticSeverity::WARNING,
            }),
            source: Some("fallow".to_string()),
            code: Some(NumberOrString::String(UNUSED_IMPORT_CODE.to_string())),
            code_description: doc_link_for_code(UNUSED_IMPORT_CODE),
            message: import.message(),
            data: finding_data(finding.finding_id.as_deref()),
            ..Default::default()
        };
        map.entry(uri).or_default().push(diagnostic);
    }
}

/// Push one diagnostic on the entry line in `package.json` for each missing
/// package target.
pub fn push_missing_package_target_diagnostics(
    map: &mut FxHashMap<Uri, Vec<Diagnostic>>,
    results: &AnalysisResults,
    mapper: &mut PositionMapper,
) {
    const MISSING_TARGET_CODE: &str = "missing-package-target";
    for finding in &results.missing_package_targets {
        let Some(uri) = Uri::from_file_path(&finding.target.path) else {
            continue;
        };
        let target = &finding.target;
        let range =
            line_range_from_byte_col(mapper, &target.path, target.line.saturating_sub(1), 0);
        let diagnostic = Diagnostic {
            range,
            severity: Some(match finding.effective_severity {
                Some(EffectiveSeverity::Error) => DiagnosticSeverity::ERROR,
                _ => DiagnosticSeverity::WARNING,
            }),
            source: Some("fallow".to_string()),
            code: Some(NumberOrString::String(MISSING_TARGET_CODE.to_string())),
            code_description: doc_link_for_code(MISSING_TARGET_CODE),
            message: target.message(),
            data: finding_data(finding.finding_id.as_deref()),
            ..Default::default()
        };
        map.entry(uri).or_default().push(diagnostic);
    }
}
