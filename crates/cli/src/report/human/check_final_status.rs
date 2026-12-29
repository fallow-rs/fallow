//! The final status lines of the human check output.

use super::*;

/// The final status line of a run with no finding.
///
/// When an armed `parse-error` gate failed, the run exits 1, so the line says
/// that instead of "No findings found". The gate lines that follow name the
/// files.
pub(super) fn clean_status_line(elapsed: Duration, failed_parse_files: usize) -> String {
    let seconds = elapsed.as_secs_f64();
    if failed_parse_files == 0 {
        return format!("\u{2713} No findings found ({seconds:.2}s)")
            .green()
            .bold()
            .to_string();
    }
    failed_parse_line("findings", elapsed, failed_parse_files)
}

/// The final status line of a run that found no `subject` while an armed
/// `parse-error` gate failed.
pub(in crate::report::human) fn failed_parse_line(
    subject: &str,
    elapsed: Duration,
    failed_parse_files: usize,
) -> String {
    let seconds = elapsed.as_secs_f64();
    let noun = if failed_parse_files == 1 {
        "file did"
    } else {
        "files did"
    };
    format!(
        "\u{2717} 0 {subject}, parse-error gate failed: {failed_parse_files} {noun} not parse ({seconds:.2}s)"
    )
    .red()
    .bold()
    .to_string()
}

pub(super) fn emit_grouped_final_status(
    groups: &[crate::report::grouping::ResultGroup],
    grand_total: usize,
    elapsed: Duration,
    run_fails: bool,
    failed_parse_files: usize,
) {
    if grand_total == 0 {
        errln!("{}", clean_status_line(elapsed, failed_parse_files));
    } else {
        let non_empty_groups = groups
            .iter()
            .filter(|g| g.results.total_findings() > 0)
            .count();
        super::super::print_check_status_line(
            &format!(
                "{grand_total} finding{} across {non_empty_groups} group{} ({:.2}s)",
                plural(grand_total),
                plural(non_empty_groups),
                elapsed.as_secs_f64()
            ),
            run_fails,
        );
    }
}
