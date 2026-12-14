use std::path::Path;

use fallow_engine::duplicates::CloneFingerprintSet;
use fallow_types::duplicates::DuplicationReport;

pub use fallow_output::compact_output::{
    build_compact_lines, build_diff_risk_compact_lines, build_grouped_compact_lines,
    build_health_compact_lines,
};

/// Build compact output lines for duplication results.
#[must_use]
pub fn build_duplication_compact_lines(report: &DuplicationReport, root: &Path) -> Vec<String> {
    let fingerprints = CloneFingerprintSet::from_groups(&report.clone_groups);
    fallow_output::compact_output::build_duplication_compact_lines(report, root, |group| {
        fingerprints.fingerprint_for_group(group)
    })
}
