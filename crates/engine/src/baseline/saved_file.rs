//! Recognition of a saved v4 baseline.

/// Check a client-supplied save target before the command can replace it.
#[must_use]
pub fn is_saved_baseline(json: &str) -> bool {
    super::BaselineFile::parse(json).is_ok()
}
