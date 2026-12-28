//! Diagnostics for writes that run outside their transaction.

use crate::editor::EditorAnalysisResults as AnalysisResults;
use fallow_types::output_dead_code::EffectiveSeverity;
use ls_types::{Diagnostic, DiagnosticSeverity, NumberOrString, Uri};
use rustc_hash::FxHashMap;

use super::{doc_link_for_code, finding_data};
use crate::position::{PositionMapper, line_range_from_byte_col};

const CODE: &str = "write-outside-transaction";

/// Push one diagnostic on each write that uses the outer client.
pub fn push_write_outside_transaction_diagnostics(
    map: &mut FxHashMap<Uri, Vec<Diagnostic>>,
    results: &AnalysisResults,
    mapper: &mut PositionMapper,
) {
    for finding in &results.writes_outside_transaction {
        let write = &finding.write;
        let Some(uri) = Uri::from_file_path(&write.path) else {
            continue;
        };
        let line = write.line.saturating_sub(1);
        map.entry(uri).or_default().push(Diagnostic {
            range: line_range_from_byte_col(mapper, &write.path, line, write.col),
            severity: Some(match finding.effective_severity {
                Some(EffectiveSeverity::Error) => DiagnosticSeverity::ERROR,
                _ => DiagnosticSeverity::WARNING,
            }),
            source: Some("fallow".to_string()),
            code: Some(NumberOrString::String(CODE.to_string())),
            code_description: doc_link_for_code(CODE),
            message: write.message(),
            data: finding_data(finding.finding_id.as_deref()),
            ..Default::default()
        });
    }
}
