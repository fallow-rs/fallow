use fallow_output::RuntimeCoverageRiskBand;
/// Importer files from which the band is `high`.
const HIGH_CALLERS: u32 = 20;
/// Importer files from which the band is `medium`.
const MEDIUM_CALLERS: u32 = 5;

/// The band of a function from its count of importer files. Traffic does not
/// move the band: `caller_count_weighted_by_traffic` is a separate field, so
/// a traffic peak does not change how far a change ripples.
#[must_use]
pub const fn risk_band(caller_count: u32) -> RuntimeCoverageRiskBand {
    if caller_count >= HIGH_CALLERS {
        RuntimeCoverageRiskBand::High
    } else if caller_count >= MEDIUM_CALLERS {
        RuntimeCoverageRiskBand::Medium
    } else {
        RuntimeCoverageRiskBand::Low
    }
}
