//! Human output for the coverage-gaps header and the mocked seams of
//! `fallow health --coverage-gaps`.

use std::path::Path;

use crate::report::colorize::Colorize;
use crate::report::format_display_path;

use super::MAX_FLAT_ITEMS;

pub(super) fn push_coverage_gaps_header(
    lines: &mut Vec<String>,
    gaps: &fallow_output::CoverageGaps,
) {
    lines.push(format!(
        "{} {}",
        "\u{25cf}".yellow(),
        format!(
            "Coverage gaps ({} untested {}, {} untested {}, {:.1}% file coverage)",
            gaps.summary.untested_files,
            if gaps.summary.untested_files == 1 {
                "file"
            } else {
                "files"
            },
            gaps.summary.untested_exports,
            if gaps.summary.untested_exports == 1 {
                "export"
            } else {
                "exports"
            },
            gaps.summary.file_coverage_pct,
        )
        .yellow()
        .bold()
    ));
    lines.push(String::new());
}

/// List the imports that no test runs with the real module. The block is
/// advisory, so it uses a dimmed header and does not change the exit code.
pub(super) fn push_mocked_seams(
    lines: &mut Vec<String>,
    gaps: &fallow_output::CoverageGaps,
    root: &Path,
) {
    let seams = &gaps.mocked_seams;
    if seams.is_empty() {
        return;
    }
    lines.push(format!(
        "  {}",
        format!(
            "Mocked seams ({}): no test runs these imports with the real module",
            seams.len()
        )
        .dimmed()
    ));
    for item in seams.iter().take(MAX_FLAT_ITEMS) {
        let tests = item.seam.mocking_tests.len();
        lines.push(format!(
            "  {}:{} \u{2192} {}  {}",
            format_display_path(&item.seam.importer, root),
            item.seam.line,
            format_display_path(&item.seam.mocked_module, root),
            format!(
                "(mocked in {tests} {})",
                if tests == 1 { "test" } else { "tests" }
            )
            .dimmed()
        ));
    }
    if seams.len() > MAX_FLAT_ITEMS {
        lines.push(format!(
            "  {}",
            format!(
                "... and {} more seams (--format json for full list)",
                seams.len() - MAX_FLAT_ITEMS
            )
            .dimmed()
        ));
    }
    lines.push(String::new());
}
