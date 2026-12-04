//! Reads a saved duplication baseline file.

use std::process::ExitCode;

use fallow_config::OutputFormat;
use fallow_engine::saved_file::{json_error_position as position, read_saved_file};

use crate::baseline::DuplicationBaselineData;
use crate::error::emit_input_error;

/// The loaded baseline, the command that saved it when the file names one other
/// than `dupes`, and whether another command saved the file.
///
/// Every field of this format has a serde default, so a foreign JSON object
/// loads as zero clone groups and is otherwise indistinguishable from a
/// baseline saved on a project with no duplication. The file's own `kind`
/// answers when it carries one, and the keys answer for a baseline saved before
/// that member existed.
pub(super) fn read_duplication_baseline(
    root: &std::path::Path,
    path: &std::path::Path,
    output: OutputFormat,
) -> Result<
    (
        DuplicationBaselineData,
        Option<fallow_engine::baseline::BaselineKind>,
        bool,
    ),
    ExitCode,
> {
    let json = read_saved_file(root, path).map_err(|e| {
        emit_input_error(&format!("failed to read duplication baseline: {e}"), output)
    })?;
    let data = serde_json::from_str::<DuplicationBaselineData>(&json).map_err(|e| {
        let message = format!("failed to parse duplication baseline: {}", position(&e));
        emit_input_error(&message, output)
    })?;
    let classified = fallow_engine::baseline::classify_baseline_file(
        &json,
        fallow_engine::baseline::BaselineKind::Dupes,
    );
    let saved_by = classified.saved_by();
    let unrecognised_format = !matches!(classified, fallow_engine::baseline::BaselineFileKind::Own);
    Ok((data, saved_by, unrecognised_format))
}
