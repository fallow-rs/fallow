//! Step summary sections for the comment findings of the `duplication` and
//! `health` reports. Each finding can fail its gate. The module also finds out
//! whether the `health` summary lists the finding that failed the gate.

use fallow_output::InlineThresholdProblemKind;
use fallow_types::suppress::RangeMarkerProblemKind;
use serde::Deserialize;

use super::*;

const INVALID_MARKERS: SectionSpec = SectionSpec {
    name: "Invalid suppression markers",
    key: "range_marker_problems",
    header: "Range suppression comments that Fallow cannot apply as written.\n\n| Location | Problem |\n|----------|---------|\n",
    row: |it| {
        let reason = RangeMarkerProblemKind::deserialize(&it["problem"])
            .ok()
            .map(RangeMarkerProblemKind::description);
        problem_row(it, reason)
    },
};

const INVALID_THRESHOLD_OVERRIDES: SectionSpec = SectionSpec {
    name: "Invalid threshold overrides",
    key: "threshold_findings",
    header: "Threshold override comments that Fallow cannot apply as written.\n\n| Location | Problem |\n|----------|---------|\n",
    row: |it| {
        let reason = InlineThresholdProblemKind::deserialize(&it["problem"])
            .ok()
            .map(InlineThresholdProblemKind::description);
        problem_row(it, reason)
    },
};

/// The location, the reason and the token of an invalid comment. A saved
/// report from a newer Fallow can hold an unknown problem, which shows as is.
fn problem_row(it: &Value, reason: Option<&str>) -> String {
    let reason = reason.map_or_else(|| code_cell(it, "problem"), markdown_table_prose);
    let token = if s(it, "token").is_empty() {
        String::new()
    } else {
        format!(" ({})", code_cell(it, "token"))
    };
    format!("| {} | {reason}{token} |", path_line_cell(it))
}

/// The invalid markers and the stale suppressions of a duplication report.
pub(super) fn duplication_comment_sections(env: &Value) -> String {
    let mut out = render_check_section(env, &INVALID_MARKERS);
    for spec in check_sections_frameworks_and_hygiene()
        .iter()
        .filter(|spec| spec.key == "stale_suppressions")
    {
        out.push_str(&render_check_section(env, spec));
    }
    out
}

/// The invalid threshold override comments of a health report.
pub(super) fn health_comment_sections(env: &Value) -> String {
    render_check_section(env, &INVALID_THRESHOLD_OVERRIDES)
}

/// Whether `health-findings` failed and this summary lists no finding that
/// explains it. The gate also counts styling findings, which have no section
/// here, and findings that `--score` or `--top` leaves out. The gate counts only
/// `error` rows, so a listed `warn` row does not explain the failure. A report
/// that `--changed-files` narrowed keeps the gate of the original run, so its
/// failed gate gives no such proof.
pub(super) fn gate_failed_on_unlisted_finding(env: &Value) -> bool {
    if env["gate_outcomes"]["health-findings"]["status"] != "fail" {
        return false;
    }
    if arr(env, "styling_findings").any(|row| row["effective_severity"] == "error") {
        return true;
    }
    // Without a complexity row, the summary counts the functions and names the
    // command that lists them. The runtime coverage summary has no such line.
    let counts_hidden_functions = arr(env, "findings").next().is_none()
        && remaining_functions_above(env) > 0
        && !has_runtime_rows(&env["runtime_coverage"]);
    !counts_hidden_functions
        && env.pointer("/_meta/scope").is_none()
        && std::iter::once(env)
            .chain(arr(env, "groups"))
            .flat_map(|body| arr(body, "findings"))
            .chain(arr(env, "threshold_findings"))
            .all(|row| row["effective_severity"] == "warn")
}

/// The functions above a threshold that the baseline does not accept.
pub(super) fn remaining_functions_above(env: &Value) -> u64 {
    let summary = &env["summary"];
    baselined_complexity(summary).map_or_else(
        || u(summary, "functions_above_threshold"),
        |(remaining, _)| remaining,
    )
}
