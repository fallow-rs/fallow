//! Diagnostics for missing unique constraints.

use crate::editor::EditorAnalysisResults as AnalysisResults;
use fallow_types::output_dead_code::{EffectiveSeverity, MissingUniqueConstraintFinding};
use ls_types::{Diagnostic, DiagnosticSeverity, NumberOrString, Uri};
use rustc_hash::FxHashMap;

use super::{doc_link_for_code, finding_data};
use crate::position::{PositionMapper, line_range_from_byte_col};

const CODE: &str = "missing-unique-constraint";

/// Push one diagnostic on each create without a unique constraint.
pub fn push_missing_unique_constraint_diagnostics(
    map: &mut FxHashMap<Uri, Vec<Diagnostic>>,
    results: &AnalysisResults,
    mapper: &mut PositionMapper,
) {
    for finding in &results.missing_unique_constraints {
        let Some(uri) = Uri::from_file_path(&finding.create.path) else {
            continue;
        };
        let diagnostic = missing_unique_constraint_diagnostic(finding, mapper);
        map.entry(uri).or_default().push(diagnostic);
    }
}

/// Build the diagnostic for one missing unique constraint finding.
#[must_use]
pub fn missing_unique_constraint_diagnostic(
    finding: &MissingUniqueConstraintFinding,
    mapper: &mut PositionMapper,
) -> Diagnostic {
    let create = &finding.create;
    let range = line_range_from_byte_col(
        mapper,
        &create.path,
        create.line.saturating_sub(1),
        create.col,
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
        message: create.message(),
        data: finding_data(finding.finding_id.as_deref()),
        ..Default::default()
    }
}
