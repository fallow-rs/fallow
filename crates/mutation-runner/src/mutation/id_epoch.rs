//! Check saved IDs before a join with the IDs of this build.

use fallow_engine::mutation::IdEpoch;

use crate::ProgrammaticError;

/// Check the ID epoch of a report or a verdict document.
///
/// # Errors
///
/// Returns an input error if the IDs use different rules.
pub fn require_current(
    found: Option<u32>,
    document: &'static str,
) -> Result<(), ProgrammaticError> {
    let found = found.unwrap_or(IdEpoch::LEGACY.0);
    let current = IdEpoch::CURRENT.0;
    if found == current {
        return Ok(());
    }
    Err(ProgrammaticError::new(
        format!(
            "The {document} uses mutant ID epoch {found}. This build uses epoch {current}. Run `fallow mutation --format json` to create a new report and use its IDs."
        ),
        2,
    )
    .with_code("FALLOW_MUTATION_ID_EPOCH_MISMATCH")
    .with_context("mutation.id_epoch"))
}

/// Replace only the epoch in a real store. Even a matching key must then miss.
#[cfg(test)]
pub(crate) fn change_store_epoch(path: &std::path::Path) {
    let mut store: serde_json::Value =
        serde_json::from_slice(&std::fs::read(path).expect("read store")).expect("store JSON");
    assert_eq!(store["id_epoch"], IdEpoch::CURRENT.0);
    store["id_epoch"] = serde_json::json!(IdEpoch::LEGACY.0);
    std::fs::write(path, store.to_string()).expect("write store");
}
