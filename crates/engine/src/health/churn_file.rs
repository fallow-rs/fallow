//! Churn-file validation for health analysis.

use super::{HealthError, HealthExecutionOptions};
use crate::health::HealthExecutionFlags;

/// Validate an explicit `--churn-file` up front so a malformed import is a loud
/// hard error rather than a silent hotspot skip. Runs before the pipeline, and
/// only when churn would actually be consumed (`--hotspots` / `--targets`;
/// `--ownership` is subsumed because the dispatch layer sets `hotspots =
/// hotspots || ownership` before building `HealthExecutionOptions`), so an
/// inert `--churn-file` on a non-churn run is not penalized.
///
/// The file is re-read in `hotspots::fetch_churn_data`; the duplicate read is
/// negligible for realistic churn files and bounded by `MAX_CHURN_EVENTS`.
pub fn validate_health_churn_file(opts: &HealthExecutionOptions<'_>) -> Result<(), HealthError> {
    if let Some(churn_file) = opts.churn_file
        && (opts.flags.contains(HealthExecutionFlags::HOTSPOTS)
            || opts.flags.contains(HealthExecutionFlags::TARGETS))
    {
        let resolved = super::scoring::resolve_relative_to_root(churn_file, Some(opts.root));
        crate::churn::analyze_churn_from_file(&resolved, opts.root)
            .map_err(|e| HealthError::message(e, 2))?;
    }
    Ok(())
}
