//! Authored patch input and terminal output for saved mutation reports.

pub use fallow_mutation_runner::mutation_authored_saved::{
    AuthoredDocument, SavedAuthored, authored_document, check_patch, find_by_id, is_open,
    mutant_status, read_authored_document,
};

/// `text` without control characters, so a document cannot send terminal
/// escape sequences or start a new output line.
pub fn printable(text: &str) -> String {
    text.chars()
        .filter(|character| !character.is_control())
        .collect()
}
