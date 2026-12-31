//! Diagnostics for keys of object arguments that the called function never reads.

use crate::editor::{EditorAnalysisResults, editor_results::UnusedArgumentKeyFinding};
use crate::position::{PositionMapper, line_range_from_byte_col};
use ls_types::{Diagnostic, DiagnosticRelatedInformation, Location, NumberOrString, Uri};
use rustc_hash::FxHashMap;

use super::{doc_link_for_code, finding_data, severity_or_warning};

const CODE: &str = "unused-argument-key";

pub fn push_unused_argument_key_diagnostics(
    map: &mut FxHashMap<Uri, Vec<Diagnostic>>,
    results: &EditorAnalysisResults,
    mapper: &mut PositionMapper,
) {
    for finding in &results.unused_argument_keys {
        if let Some(uri) = Uri::from_file_path(&finding.key.path) {
            map.entry(uri)
                .or_default()
                .push(diagnostic(finding, mapper));
        }
    }
}

pub fn diagnostic(finding: &UnusedArgumentKeyFinding, mapper: &mut PositionMapper) -> Diagnostic {
    let key = &finding.key;
    let related = key
        .argument_fields
        .iter()
        .filter_map(|field| {
            let range = line_range_from_byte_col(
                mapper,
                &field.path,
                field.line.saturating_sub(1),
                field.col,
            );
            Some(DiagnosticRelatedInformation {
                location: Location {
                    uri: Uri::from_file_path(&field.path)?,
                    range,
                },
                message: format!("This call passes '{}'", key.key_name),
            })
        })
        .collect();
    Diagnostic {
        range: line_range_from_byte_col(mapper, &key.path, key.line.saturating_sub(1), key.col),
        severity: Some(severity_or_warning(finding.effective_severity)),
        source: Some("fallow".to_string()),
        code: Some(NumberOrString::String(CODE.to_string())),
        code_description: doc_link_for_code(CODE),
        message: key.message(),
        related_information: Some(related),
        data: finding_data(finding.finding_id.as_deref()),
        ..Default::default()
    }
}
