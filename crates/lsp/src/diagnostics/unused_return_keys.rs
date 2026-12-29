//! Diagnostics for keys that no caller reads on a returned object.

use crate::editor::{EditorAnalysisResults, editor_results::UnusedReturnKeyFinding};
use crate::position::{PositionMapper, line_range_from_byte_col};
use ls_types::{Diagnostic, NumberOrString, Uri};
use rustc_hash::FxHashMap;

use super::{doc_link_for_code, finding_data, severity_or_warning};

const CODE: &str = "unused-return-key";

pub fn push_unused_return_key_diagnostics(
    map: &mut FxHashMap<Uri, Vec<Diagnostic>>,
    results: &EditorAnalysisResults,
    mapper: &mut PositionMapper,
) {
    for finding in &results.unused_return_keys {
        if let Some(uri) = Uri::from_file_path(&finding.key.path) {
            map.entry(uri)
                .or_default()
                .push(diagnostic(finding, mapper));
        }
    }
}

pub fn diagnostic(finding: &UnusedReturnKeyFinding, mapper: &mut PositionMapper) -> Diagnostic {
    let key = &finding.key;
    Diagnostic {
        range: line_range_from_byte_col(mapper, &key.path, key.line.saturating_sub(1), key.col),
        severity: Some(severity_or_warning(finding.effective_severity)),
        source: Some("fallow".to_string()),
        code: Some(NumberOrString::String(CODE.to_string())),
        code_description: doc_link_for_code(CODE),
        message: key.message(),
        data: finding_data(finding.finding_id.as_deref()),
        ..Default::default()
    }
}
