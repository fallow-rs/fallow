//! Diagnostics for named Vue slots that no inspected caller fills.

use crate::editor::{EditorAnalysisResults, editor_results::AbsentComponentSlotFinding};
use crate::position::{PositionMapper, line_range_from_byte_col};
use ls_types::{Diagnostic, DiagnosticRelatedInformation, Location, NumberOrString, Uri};
use rustc_hash::FxHashMap;

use super::{doc_link_for_code, finding_data, severity_or_warning};

const CODE: &str = "absent-component-slot";

pub fn push_absent_component_slot_diagnostics(
    map: &mut FxHashMap<Uri, Vec<Diagnostic>>,
    results: &EditorAnalysisResults,
    mapper: &mut PositionMapper,
) {
    for finding in &results.absent_component_slots {
        if let Some(uri) = Uri::from_file_path(&finding.slot.path) {
            map.entry(uri)
                .or_default()
                .push(diagnostic(finding, mapper));
        }
    }
}

pub fn diagnostic(finding: &AbsentComponentSlotFinding, mapper: &mut PositionMapper) -> Diagnostic {
    let slot = &finding.slot;
    let related = slot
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
                    "Inspected caller does not fill the slot '{}'",
                    slot.slot_name
                ),
            })
        })
        .collect();
    Diagnostic {
        range: line_range_from_byte_col(mapper, &slot.path, slot.line.saturating_sub(1), slot.col),
        severity: Some(severity_or_warning(finding.effective_severity)),
        source: Some("fallow".to_string()),
        code: Some(NumberOrString::String(CODE.to_string())),
        code_description: doc_link_for_code(CODE),
        message: slot.message(),
        related_information: Some(related),
        data: finding_data(finding.finding_id.as_deref()),
        ..Default::default()
    }
}
