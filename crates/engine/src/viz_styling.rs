//! Availability of the styling analysis in the visualizer.

use super::*;

/// A report without a styling grade holds no analyzed styles. It only counts
/// scoped blocks that the unused-class check skipped, so it cannot claim a
/// complete result with zero findings.
pub(super) fn styling_availability(
    report: &HealthReport,
    count: usize,
    truncated: Option<usize>,
) -> VizAvailability {
    let Some(css) = &report.css_analytics else {
        return VizAvailability {
            state: VizAvailabilityState::NotApplicable,
            count: 0,
            unit: "findings",
            reason: Some("No supported CSS or component styling was detected".to_string()),
            truncated: None,
        };
    };
    if report.styling_health.is_none()
        && let Some(note) = css.summary.scoped_blocks_unchecked_note()
    {
        return VizAvailability::unavailable("findings", note);
    }
    VizAvailability::complete(count, "findings", truncated)
}
