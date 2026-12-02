//! The cleared complexity findings of the audit: the report, and its lines in
//! the human output and in the review brief.
//!
//! The lines state numbers. They give no verdict and no instruction, because a
//! flat total and a coupled helper also occur in refactors that reviewers
//! keep.

use fallow_config::OutputFormat;
use fallow_output::{ClearedComplexity, ClearedComplexityReport};

use crate::report::plural;
use crate::report::sink::outln;

use super::AuditResult;

/// Functions that the review brief names before it counts the rest.
const MAX_BRIEF_FUNCTIONS: usize = 2;

/// Compare the split facts of the base snapshot with the head run. `None`
/// without a base snapshot, or when the change cleared no complexity finding.
pub fn report(result: &AuditResult) -> Option<ClearedComplexityReport> {
    let base = result.base_snapshot.as_ref()?;
    let health = result.health.as_ref()?;
    if base.split_facts.is_empty() {
        return None;
    }
    let head =
        fallow_api::audit_run::split_facts_keys(&health.split_facts_by_file, &health.config.root);
    let report = ClearedComplexityReport::compare(&base.split_facts, &head);
    (!report.functions.is_empty()).then_some(report)
}

/// The score of the function alone.
fn score_phrase(finding: &ClearedComplexity) -> String {
    format!(
        "cognitive {} -> {}",
        finding.cognitive.previous, finding.cognitive.current
    )
}

/// The total counted with the single-use helpers of the function. `None`
/// when the head total counts no helper: it then repeats the score.
fn total_phrase(finding: &ClearedComplexity) -> Option<String> {
    let total = finding.expanded_cognitive;
    (finding.inlined_helpers > 0).then(|| {
        format!(
            "{} -> {} counted with its {} single-use helper{}",
            total.previous,
            total.current,
            finding.inlined_helpers,
            plural(finding.inlined_helpers as usize),
        )
    })
}

/// Helpers that a coupling phrase names before it gives only the count.
const MAX_NAMED_HELPERS: usize = 3;

/// One coupling fact of a helper, with its verb phrase for one helper and
/// for several helpers.
type CouplingFact<'a> = (
    &'a dyn Fn(&fallow_output::NewHelper) -> bool,
    String,
    String,
);

/// One phrase for each coupling fact that a new helper has.
fn coupling_phrases(finding: &ClearedComplexity, parameters: u32) -> Vec<String> {
    let facts: [CouplingFact<'_>; 4] = [
        (
            &|helper| helper.parameters >= parameters,
            format!("takes {parameters} or more parameters"),
            format!("take {parameters} or more parameters"),
        ),
        (
            &|helper| helper.writes_to_argument,
            "changes an object it receives".to_string(),
            "change an object they receive".to_string(),
        ),
        (
            &|helper| helper.writes_to_outer_binding,
            "changes a variable outside itself".to_string(),
            "change a variable outside themselves".to_string(),
        ),
        (
            &|helper| helper.status_code_return,
            "returns two or more different literals".to_string(),
            "return two or more different literals".to_string(),
        ),
    ];
    let mut phrases = Vec::new();
    for (fact, one, several) in facts {
        let names: Vec<&str> = finding
            .new_helpers
            .iter()
            .filter(|helper| fact(helper))
            .map(|helper| helper.name.as_str())
            .collect();
        if names.is_empty() {
            continue;
        }
        let count = names.len();
        let verb = if count == 1 { one } else { several };
        let named = if count <= MAX_NAMED_HELPERS {
            format!(" ({})", names.join(", "))
        } else {
            String::new()
        };
        phrases.push(format!("{count} new helper{} {verb}{named}", plural(count)));
    }
    phrases
}

/// The row of one function in the human audit output.
fn human_row(finding: &ClearedComplexity, parameters: u32) -> String {
    let mut facts = vec![score_phrase(finding)];
    facts.extend(total_phrase(finding));
    facts.extend(coupling_phrases(finding, parameters));
    format!(
        "  {}:{} {}  {}",
        finding.path,
        finding.line,
        finding.name,
        facts.join("; ")
    )
}

/// The rows of the human audit output: one for each cleared finding with a
/// new helper and a flat total or a coupled helper.
fn human_rows(report: &ClearedComplexityReport) -> Vec<String> {
    report
        .reportable()
        .map(|finding| human_row(finding, report.coupled_helper_parameters))
        .collect()
}

/// Print the section of the human audit output. Prints nothing in the other
/// formats: the JSON output holds the same facts.
pub(super) fn print_section(result: &AuditResult, show_headers: bool) {
    if !matches!(result.output, OutputFormat::Human) {
        return;
    }
    let Some(report) = report(result) else {
        return;
    };
    let rows = human_rows(&report);
    if rows.is_empty() {
        return;
    }
    super::output::print_audit_section_header(
        show_headers,
        "── Complexity cleared by this change ──────────────",
    );
    outln!("  Facts about the change. They are not findings, do not gate, and need no action.");
    for row in rows {
        outln!("{row}");
    }
}

/// Print the lines of the review brief.
pub fn print_brief(report: Option<&ClearedComplexityReport>) {
    for line in brief_lines(report) {
        eprintln!("{line}");
    }
}

/// The lines of the review brief. Every line stays under 80 columns.
fn brief_lines(report: Option<&ClearedComplexityReport>) -> Vec<String> {
    let Some(report) = report else {
        return Vec::new();
    };
    let reportable: Vec<&ClearedComplexity> = report.reportable().collect();
    if reportable.is_empty() {
        return Vec::new();
    }
    let mut lines = vec!["  cleared complexity: facts, no action needed".to_string()];
    for finding in reportable.iter().take(MAX_BRIEF_FUNCTIONS) {
        let location = format!("{}:{}", finding.path, finding.line);
        lines.push(format!(
            "         {} {}",
            elide_left(&location, 40),
            elide_right(&finding.name, 28)
        ));
        lines.push(format!("           {}", score_phrase(finding)));
        for phrase in total_phrase(finding)
            .into_iter()
            .chain(coupling_phrases(finding, report.coupled_helper_parameters))
        {
            lines.push(format!("           {}", elide_right(&phrase, 68)));
        }
    }
    let remaining = reportable.len().saturating_sub(MAX_BRIEF_FUNCTIONS);
    if remaining > 0 {
        lines.push(format!(
            "         and {remaining} more function{}",
            plural(remaining)
        ));
    }
    lines
}

/// Shorten `text` from the left to `budget` characters.
fn elide_left(text: &str, budget: usize) -> String {
    let length = text.chars().count();
    if length <= budget {
        return text.to_string();
    }
    let tail: String = text.chars().skip(length - (budget - 3)).collect();
    format!("...{tail}")
}

/// Shorten `text` from the right to `budget` characters.
fn elide_right(text: &str, budget: usize) -> String {
    if text.chars().count() <= budget {
        return text.to_string();
    }
    let head: String = text.chars().take(budget - 3).collect();
    format!("{head}...")
}

#[cfg(test)]
mod tests {
    use super::*;
    use fallow_output::{ClearedComplexityMetric, NewHelper};

    fn helper(name: &str, parameters: u32) -> NewHelper {
        NewHelper {
            name: name.to_string(),
            line: 40,
            call_sites: 1,
            parameters,
            writes_to_argument: false,
            writes_to_outer_binding: false,
            status_code_return: false,
            read_inline: true,
        }
    }

    fn finding(new_helpers: Vec<NewHelper>) -> ClearedComplexity {
        ClearedComplexity {
            path: "src/parse.ts".to_string(),
            name: "parse".to_string(),
            line: 12,
            cognitive: ClearedComplexityMetric {
                previous: 59,
                current: 12,
            },
            expanded_cognitive: ClearedComplexityMetric {
                previous: 59,
                current: 60,
            },
            inlined_helpers: 6,
            coupled_helper: new_helpers.iter().any(|helper| helper.is_coupled(4)),
            new_helpers,
            flat_total: true,
        }
    }

    fn report_of(findings: Vec<ClearedComplexity>) -> ClearedComplexityReport {
        ClearedComplexityReport {
            functions: findings,
            not_compared: 0,
            flat_total_percent: 90,
            coupled_helper_parameters: 4,
        }
    }

    #[test]
    fn the_row_states_both_scores_both_totals_and_the_coupling() {
        let report = report_of(vec![finding(vec![
            helper("a", 4),
            helper("b", 5),
            helper("c", 6),
            helper("d", 1),
        ])]);
        assert_eq!(
            human_rows(&report),
            ["  src/parse.ts:12 parse  cognitive 59 -> 12; \
              59 -> 60 counted with its 6 single-use helpers; \
              3 new helpers take 4 or more parameters (a, b, c)"]
        );
    }

    #[test]
    fn each_coupling_fact_has_its_own_phrase() {
        let mut writer = helper("a", 1);
        writer.writes_to_argument = true;
        let mut outer = helper("b", 1);
        outer.writes_to_outer_binding = true;
        outer.status_code_return = true;
        assert_eq!(
            coupling_phrases(&finding(vec![writer, outer]), 4),
            [
                "1 new helper changes an object it receives (a)",
                "1 new helper changes a variable outside itself (b)",
                "1 new helper returns two or more different literals (b)",
            ]
        );
    }

    #[test]
    fn a_total_that_counts_no_helper_is_left_out() {
        let mut shared = finding(vec![helper("a", 4)]);
        shared.inlined_helpers = 0;
        assert_eq!(total_phrase(&shared), None);
        assert_eq!(
            human_rows(&report_of(vec![shared])),
            ["  src/parse.ts:12 parse  cognitive 59 -> 12; \
              1 new helper takes 4 or more parameters (a)"]
        );
    }

    #[test]
    fn more_than_three_helpers_with_a_fact_get_a_count_and_no_names() {
        let helpers = ["a", "b", "c", "d"].map(|name| helper(name, 4)).to_vec();
        assert_eq!(
            coupling_phrases(&finding(helpers), 4),
            ["4 new helpers take 4 or more parameters"]
        );
    }

    #[test]
    fn a_finding_without_a_fact_has_no_row() {
        let mut lower = finding(vec![helper("a", 1)]);
        lower.flat_total = false;
        let without_helper = finding(Vec::new());
        let report = report_of(vec![lower, without_helper]);
        assert!(human_rows(&report).is_empty());
        assert!(brief_lines(Some(&report)).is_empty());
    }

    /// The research behind these facts measured a feedback text that named a
    /// verdict or told the reader to restore the code: it damaged refactors
    /// that reviewers had kept. The lines must stay descriptive.
    #[test]
    fn the_lines_give_no_verdict_and_no_instruction() {
        let mut coupled = helper("a", 7);
        coupled.writes_to_argument = true;
        coupled.writes_to_outer_binding = true;
        coupled.status_code_return = true;
        let report = report_of(vec![finding(vec![coupled])]);
        let mut text = human_rows(&report).join("\n");
        text.push_str(&brief_lines(Some(&report)).join("\n"));
        let text = text.to_lowercase();
        for word in [
            "relocat",
            "moved",
            "only",
            "bad",
            "worse",
            "should",
            "must",
            "undo",
            "revert",
            "restore",
            "inline",
            "status code",
            "merge",
            "instead",
            "consider",
            "avoid",
        ] {
            assert!(!text.contains(word), "`{word}` in: {text}");
        }
    }

    #[test]
    fn brief_lines_fit_eighty_columns_and_cap_the_list() {
        let long = |index: usize| {
            let mut wide = helper("a", 9);
            wide.writes_to_argument = true;
            wide.writes_to_outer_binding = true;
            wide.status_code_return = true;
            let mut finding = finding(vec![wide; 120]);
            finding.path = format!("packages/some-package/src/deeply/nested/dir/file{index}.ts");
            finding.name = "aVeryLongFunctionNameThatGoesOnAndOnAndOnForever".to_string();
            finding.line = 12_345;
            finding.cognitive.previous = 65_535;
            finding.expanded_cognitive.previous = 4_000_000;
            finding.expanded_cognitive.current = 4_000_000;
            finding.inlined_helpers = 65_535;
            finding
        };
        let report = report_of(vec![long(1), long(2), long(3), long(4)]);
        let lines = brief_lines(Some(&report));
        for line in &lines {
            assert!(line.chars().count() < 80, "{} columns: {line}", line.len());
        }
        assert_eq!(lines.last().unwrap(), "         and 2 more functions");
    }
}
