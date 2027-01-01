//! Diagnostics for emitted Vue events that no inspected caller listens to.

use crate::editor::{EditorAnalysisResults, editor_results::AbsentComponentListenerFinding};
use crate::position::{PositionMapper, line_range_from_byte_col};
use ls_types::{Diagnostic, DiagnosticRelatedInformation, Location, NumberOrString, Uri};
use rustc_hash::FxHashMap;

use super::{doc_link_for_code, finding_data, severity_or_warning};

const CODE: &str = "absent-component-listener";

pub fn push_absent_component_listener_diagnostics(
    map: &mut FxHashMap<Uri, Vec<Diagnostic>>,
    results: &EditorAnalysisResults,
    mapper: &mut PositionMapper,
) {
    for finding in &results.absent_component_listeners {
        if let Some(uri) = Uri::from_file_path(&finding.listener.path) {
            map.entry(uri)
                .or_default()
                .push(diagnostic(finding, mapper));
        }
    }
}

pub fn diagnostic(
    finding: &AbsentComponentListenerFinding,
    mapper: &mut PositionMapper,
) -> Diagnostic {
    let listener = &finding.listener;
    let related = listener
        .inspected_call_sites
        .iter()
        .filter_map(|caller| {
            Some(DiagnosticRelatedInformation {
                location: Location {
                    uri: Uri::from_file_path(&caller.path)?,
                    range: line_range_from_byte_col(
                        mapper,
                        &caller.path,
                        caller.line.saturating_sub(1),
                        caller.col,
                    ),
                },
                message: format!(
                    "Inspected caller does not listen to '{}'",
                    listener.emit_name
                ),
            })
        })
        .collect();
    Diagnostic {
        range: line_range_from_byte_col(
            mapper,
            &listener.path,
            listener.line.saturating_sub(1),
            listener.col,
        ),
        severity: Some(severity_or_warning(finding.effective_severity)),
        source: Some("fallow".to_string()),
        code: Some(NumberOrString::String(CODE.to_string())),
        code_description: doc_link_for_code(CODE),
        message: listener.message(),
        related_information: Some(related),
        data: finding_data(finding.finding_id.as_deref()),
        ..Default::default()
    }
}
