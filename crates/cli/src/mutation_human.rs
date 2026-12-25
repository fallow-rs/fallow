//! Human output of `fallow mutation`.
//!
//! The renderers return text with the color codes of the other commands
//! (`colored` drops them for `NO_COLOR`, a pipe and `--output-file`). The
//! report holds no source text; the survivor lines show `original ->
//! replacement` only when the caller reproduced the code from an unchanged
//! file.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::mutation_authored_saved::printable;
use crate::report::colorize::Colorize as _;
use fallow_mutation_runner::mutation::{gate_measurements, split_control_run_failure};
use fallow_output::mutation_headline::{MutationHeadline, headline};
use fallow_output::{
    DUPLICATE_TEST_IDS_CODE, GateAdjustment, GateAdjustmentReason, MutantEquivalenceHint,
    MutantResult, MutantStatus, MutantTestReach, MutationCacheOutput, MutationCompletionStatus,
    MutationInspectOutput, MutationInspectStatus, MutationKillMatrix, MutationKillMatrixStatus,
    MutationKillMatrixTargetMode, MutationKillMatrixTargetStatus, MutationPlanDisposition,
    MutationPlanOutput, MutationReachSelectionMode, MutationReachSelectionOutput,
    MutationReachSelectionSource, MutationReplayCall, MutationReplayOutcome, MutationReplayOutput,
    MutationReplaySide, MutationReplayVerdict, MutationReport, MutationResumeOutput,
    MutationScopeKind, MutationScopeOutput, MutationSkippedFile, MutationStaleReason,
    MutationTargetOnlyKill, MutationTestKillRow, MutationTypecheckOutput, MutationUnmatchedPath,
    SKIPPED_TESTS_CODE, TestReachClass, gate_adjustment_text,
};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::report::{HumanStatus, Level, build_section_header, format_path, human_status_line};

/// The `reason` of an unmatched path that does not exist.
const UNMATCHED_NOT_FOUND: &str = "not-found";
/// The `reason` of an unmatched path that the ignore globs exclude.
const UNMATCHED_IGNORED: &str = "ignored";
/// The `reason` of an unmatched path that `mutation.ignore` excludes.
const UNMATCHED_MUTATION_IGNORED: &str = "mutation-ignored";
/// The longest code fragment that a survivor line shows.
const MAX_FRAGMENT_CHARS: usize = 60;
/// The marker of a cut at the start or the end of a fragment.
const ELLIPSIS: &str = "...";
/// The longest covering-test name that a survivor line shows.
const MAX_TEST_NAME_CHARS: usize = 60;
/// The longest baseline failure message the footer shows, in characters.
const MAX_BASELINE_MESSAGE_CHARS: usize = 120;
/// The length of a full hex commit SHA.
const FULL_SHA_CHARS: usize = 40;
/// The length of a shortened commit SHA in the scope line.
const SHORT_SHA_CHARS: usize = 12;
/// The most planned mutants that the plan output lists.
const MAX_PLAN_MUTANTS_SHOWN: usize = 20;
/// The most files that the no-coverage section lists.
const MAX_NO_COVERAGE_FILES: usize = 10;
/// The most covering tests and test files that the inspect output lists.
const MAX_INSPECT_ITEMS_SHOWN: usize = 10;
/// The most survivors that the run report lists. The grouped sections of
/// the other commands use the same cap.
const MAX_SURVIVORS_SHOWN: usize = 10;
/// The most tests shown in each kill-matrix evidence group.
const MAX_MATRIX_TESTS_SHOWN: usize = 10;
/// The most ids shown on each kill-matrix detail line.
const MAX_MATRIX_IDS_SHOWN: usize = 3;
/// The longest id in an inline kill-matrix list.
const MAX_MATRIX_ID_CHARS: usize = 20;
/// The runner note for a type-check pass that the run did not execute.
const TYPECHECK_NOT_RUN_NOTE: &str = "typecheck-not-run";

/// The source line of a mutant in parts: the text before the span, the span,
/// its replacement and the text after the span. The parts let a long line
/// keep the change in view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeExcerpt {
    pub before: String,
    pub original: String,
    pub replacement: String,
    pub after: String,
}

/// The reproduced code of a mutant, by mutant id.
pub type CodeLookup = FxHashMap<String, CodeExcerpt>;

/// The options of the human run report.
pub struct RunReportOptions<'a> {
    /// The minimum score in percent, from the flag or the config.
    pub min_score: Option<f64>,
    /// The minimum mutant coverage in percent, from the flag or the config.
    pub min_coverage: Option<f64>,
    /// The reproduced code of the survivors and the unreached mutants.
    pub code: Option<&'a CodeLookup>,
    /// The global flags that `inspect` needs to find the saved report, for
    /// example ` --root packages/app`. `None` when the run saved no report.
    pub inspect_flags: Option<&'a str>,
    /// The flag or config key that set the worker count. `None` when the
    /// run used the default count.
    pub concurrency_source: Option<&'static str>,
}

/// Picks the noun form for `count`.
const fn plural<'a>(count: usize, one: &'a str, many: &'a str) -> &'a str {
    if count == 1 { one } else { many }
}

/// Cuts a full 40-character hex SHA to 12 characters, as `audit` does. A
/// branch name or another ref stays as it is.
fn short_base_ref(base_ref: &str) -> &str {
    if base_ref.len() == FULL_SHA_CHARS && base_ref.bytes().all(|b| b.is_ascii_hexdigit()) {
        &base_ref[..SHORT_SHA_CHARS]
    } else {
        base_ref
    }
}

fn scope_line(scope: &MutationScopeOutput) -> String {
    match (scope.kind, scope.base_ref.as_deref()) {
        (MutationScopeKind::Changed, Some(base)) => {
            format!("changed code against {}", short_base_ref(base))
        }
        (MutationScopeKind::Changed, None) => "changed code of the diff".to_owned(),
        (MutationScopeKind::All, _) => "all source files".to_owned(),
        (MutationScopeKind::Paths, _) => "the given paths".to_owned(),
    }
}

/// The line for a scope with no mutant. The scope line above already names
/// the base ref. A changed-code scope also names the read-only plan of each
/// file.
fn no_data_line(scope: &MutationScopeOutput) -> String {
    match scope.kind {
        MutationScopeKind::Changed => "No mutation data: the changed code has no mutant. `fallow mutation --plan --all` lists the mutants of each file and runs no code.\n".to_owned(),
        MutationScopeKind::All | MutationScopeKind::Paths => {
            format!("No mutation data: {} have no mutant.\n", scope_line(scope))
        }
    }
}

/// The line under a capped list: the count of hidden items and where the
/// full list is.
fn more_line(hidden: usize, one: &str, many: &str) -> String {
    more_line_in(hidden, one, many, "--format json")
}

fn more_line_in(hidden: usize, one: &str, many: &str, source: &str) -> String {
    format!(
        "  and {hidden} more {} (see {source})",
        plural(hidden, one, many)
    )
}

/// `text` cut to `max` characters, with an ellipsis at the cut.
fn shorten(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let kept: String = text.chars().take(max - ELLIPSIS.len()).collect();
    format!("{kept}{ELLIPSIS}")
}

/// The first line of `text` that has text, trimmed.
fn first_line(text: &str) -> Option<&str> {
    text.lines().map(str::trim).find(|line| !line.is_empty())
}

/// Formats a fraction as a percentage, increasing precision beyond one decimal
/// when rounding would flip or collapse its ordering against `minimum`.
fn percent_against(fraction: Option<f64>, minimum: Option<f64>) -> String {
    let Some(fraction) = fraction else {
        return "n/a".to_owned();
    };
    let pct = fraction * 100.0;
    let default = format!("{pct:.1}%");
    let Some(min) = minimum else {
        return default;
    };
    let Some(actual) = pct.partial_cmp(&min) else {
        return default;
    };
    let preserves = |text: &str| {
        text.strip_suffix('%')
            .and_then(|s| s.parse::<f64>().ok())
            .is_some_and(|shown| shown.partial_cmp(&min) == Some(actual))
    };
    if preserves(&default) {
        return default;
    }
    for decimals in 2..=15 {
        let formatted = format!("{pct:.decimals$}");
        let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
        let trimmed = if trimmed == "-0" { "0" } else { trimmed };
        let candidate = format!("{trimmed}%");
        if preserves(&candidate) {
            return candidate;
        }
    }
    format!("{pct}%")
}

/// Collapses each whitespace run to one space. A run at an edge stays one
/// space, so the joined parts keep their separation.
fn collapse(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !in_space {
                out.push(' ');
            }
            in_space = true;
        } else {
            out.push(ch);
            in_space = false;
        }
    }
    out
}

/// The length of the common prefix of `a` and `b`.
fn common_prefix(a: &[char], b: &[char]) -> usize {
    a.iter()
        .zip(b)
        .take_while(|(left, right)| left == right)
        .count()
}

/// The original and the mutated line on one line each, at most
/// `MAX_FRAGMENT_CHARS` characters. A long line shows one window around the
/// changed token, the text that differs between the original and the
/// replacement. Both sides use the same window start, so they stay aligned.
fn fragments(excerpt: &CodeExcerpt) -> (String, String) {
    let before: Vec<char> = collapse(&excerpt.before).trim_start().chars().collect();
    let original: Vec<char> = collapse(&excerpt.original).chars().collect();
    let replacement: Vec<char> = collapse(&excerpt.replacement).chars().collect();
    let after: Vec<char> = collapse(&excerpt.after).trim_end().chars().collect();
    let prefix = common_prefix(&original, &replacement);
    let rest_original: Vec<char> = original[prefix..].iter().rev().copied().collect();
    let rest_replacement: Vec<char> = replacement[prefix..].iter().rev().copied().collect();
    let suffix = common_prefix(&rest_original, &rest_replacement);
    let change_start = before.len() + prefix;
    let change_len = original.len().max(replacement.len()) - prefix - suffix;
    let line = |changed: &[char]| -> Vec<char> {
        before
            .iter()
            .chain(changed)
            .chain(&after)
            .copied()
            .collect()
    };
    let lines = [line(&original), line(&replacement)];
    let longest = lines.iter().map(Vec::len).max().unwrap_or(0);
    if longest <= MAX_FRAGMENT_CHARS {
        let [original, mutated] = lines;
        return (
            original.into_iter().collect(),
            mutated.into_iter().collect(),
        );
    }
    let width = MAX_FRAGMENT_CHARS - 2 * ELLIPSIS.len();
    let window_start = if change_len >= width {
        change_start
    } else {
        (change_start + change_len / 2)
            .saturating_sub(width / 2)
            .min(longest - width)
    };
    lines
        .map(|line| {
            let start = window_start.min(line.len());
            let end = (start + width).min(line.len());
            let mut out = String::new();
            if start > 0 {
                out.push_str(ELLIPSIS);
            }
            out.extend(&line[start..end]);
            if end < line.len() {
                out.push_str(ELLIPSIS);
            }
            out
        })
        .into()
}

fn code_fragment(code: Option<&CodeLookup>, id: &str) -> Option<String> {
    code?.get(id).map(|excerpt| {
        let (original, mutated) = fragments(excerpt);
        let mutated = if mutated.trim().is_empty() {
            "(empty line)".to_owned()
        } else {
            mutated
        };
        format!("{original} -> {mutated}")
    })
}

fn completion_text(report: &MutationReport) -> String {
    match report.completion.status {
        MutationCompletionStatus::Complete => "complete".to_owned(),
        MutationCompletionStatus::Partial => {
            let reasons: Vec<String> = report
                .completion
                .reasons
                .iter()
                .map(|reason| {
                    serde_json::to_value(reason)
                        .ok()
                        .and_then(|value| value.as_str().map(str::to_owned))
                        .unwrap_or_default()
                })
                .collect();
            format!("partial ({})", reasons.join(", "))
        }
    }
}

/// The score line: the score over the executed mutants and the main counts
/// always, the rare counts only when they are not zero. The target-first mode
/// of `--kill-matrix-for` has no score, so its line starts at the counts.
fn summary_line(report: &MutationReport, min_score: Option<f64>) -> String {
    let counts = &report.summary.counts;
    let mut line =
        if report.kill_matrix.target_mode == Some(MutationKillMatrixTargetMode::TargetFirst) {
            String::new()
        } else {
            format!(
                "Score {}  ",
                percent_against(report.summary.score, min_score)
            )
        };
    let _ = write!(
        line,
        "killed {}  survived {}  timeout {}",
        counts.killed, counts.survived, counts.timeout
    );
    if let Some(points) = clock_points(report) {
        let _ = write!(
            line,
            " ({} by the clock, {points:.1} points of the score)",
            report.summary.clock_timeouts
        );
    }
    for (label, count) in [
        ("crash", report.summary.crashes),
        (
            "unreliable",
            counts.flaky.saturating_add(counts.runtime_error),
        ),
        ("pending", counts.pending),
        ("equivalent", counts.equivalent),
        ("ignored static", report.summary.ignored_static),
        ("runtime error", counts.runtime_error),
        ("flaky", counts.flaky),
        ("compile error", counts.compile_error),
        ("not killed by target", counts.not_killed_by_target),
    ] {
        if count > 0 {
            let _ = write!(line, "  {label} {count}");
            if label == "pending" && report.summary.sampled_out > 0 {
                let _ = write!(line, " ({} sampled out)", report.summary.sampled_out);
            }
            if label == "pending" && report.summary.mutant_time_capped > 0 {
                let _ = write!(
                    line,
                    " ({} over the mutant time cap)",
                    report.summary.mutant_time_capped
                );
            }
            if label == "pending" && report.summary.unchecked_kills > 0 {
                let _ = write!(
                    line,
                    " ({} with a kill that had no check)",
                    report.summary.unchecked_kills
                );
            }
            if label == "pending" && report.summary.no_passing_test > 0 {
                let _ = write!(
                    line,
                    " ({} whose tests no longer pass without the mutant)",
                    report.summary.no_passing_test
                );
            }
        }
    }
    let _ = write!(line, "  {}", completion_text(report));
    line
}

/// The score points that the clock timeouts give: the score falls by this
/// much when each of them is a survivor. `None` with no clock timeout and in
/// a mode with no score.
#[expect(
    clippy::cast_precision_loss,
    reason = "mutant counts are far below 2^52"
)]
fn clock_points(report: &MutationReport) -> Option<f64> {
    let counts = &report.summary.counts;
    let scored = counts.killed + counts.timeout + counts.survived;
    (report.summary.clock_timeouts > 0 && report.summary.score.is_some() && scored > 0)
        .then(|| report.summary.clock_timeouts as f64 * 100.0 / scored as f64)
}

fn mutant_head(mutant: &MutantResult) -> String {
    let location = &mutant.location;
    let mut head = format!("{}:{}", location.line, location.column);
    if let Some(function) = &location.function {
        let _ = write!(head, "  {function}");
    }
    let _ = write!(head, "  {}", location.operator);
    head
}

fn operator_tier(mutant: &MutantResult) -> fallow_mutation::OperatorTier {
    if mutant.location.in_logger_call {
        return fallow_mutation::OperatorTier::LoggerNoise;
    }
    fallow_mutation::Operator::from_name(&mutant.location.operator).map_or(
        fallow_mutation::OperatorTier::Behavioral,
        fallow_mutation::Operator::priority_tier,
    )
}

/// The `limit` best-ranked mutants with `status`, grouped by file. Files
/// are in the order of the best rank of their mutants; mutants are in rank
/// order.
fn grouped(
    report: &MutationReport,
    status: MutantStatus,
    limit: usize,
) -> Vec<(&str, Vec<&MutantResult>)> {
    let rank = |mutant: &MutantResult| mutant.location.rank.unwrap_or(u32::MAX);
    let mut selected: Vec<&MutantResult> = report
        .mutants
        .iter()
        .filter(|mutant| mutant.status == status && !fallow_output::is_reverted_change(mutant))
        .collect();
    selected.sort_by(|a, b| {
        (rank(a), operator_tier(a), &a.location.file, a.location.line).cmp(&(
            rank(b),
            operator_tier(b),
            &b.location.file,
            b.location.line,
        ))
    });
    selected.truncate(limit);
    let mut files: BTreeMap<&str, Vec<&MutantResult>> = BTreeMap::new();
    for mutant in selected {
        files
            .entry(mutant.location.file.as_str())
            .or_default()
            .push(mutant);
    }
    let mut groups: Vec<(&str, Vec<&MutantResult>)> = files
        .into_iter()
        .map(|(file, mut mutants)| {
            mutants
                .sort_by_key(|mutant| (rank(mutant), operator_tier(mutant), mutant.location.line));
            (file, mutants)
        })
        .collect();
    groups.sort_by_key(|(file, mutants)| {
        (
            mutants.first().map_or(
                (u32::MAX, fallow_mutation::OperatorTier::LoggerNoise),
                |m| (rank(m), operator_tier(m)),
            ),
            *file,
        )
    });
    groups
}

/// The covering tests of a survivor on one short line: the count and the
/// first test name, cut to `MAX_TEST_NAME_CHARS`. The full list is in the
/// JSON report and in `inspect`.
fn covered_by_line(tests: &[String]) -> Option<String> {
    let name = shorten(tests.first()?, MAX_TEST_NAME_CHARS);
    Some(if tests.len() == 1 {
        format!("covered by 1 test: {name}")
    } else {
        format!("covered by {} tests, first: {name}", tests.len())
    })
}

/// The number of test files that the note under a static survivor names.
const MAX_EXPORT_TEST_FILES_SHOWN: usize = 3;

/// The note under a `survived` static mutant with a test reach: the test
/// files that name its export, at most `limit`. Each test that loads the
/// module covers such a mutant, so these files show where an assertion
/// belongs. A `mocked-only` note says that a mock is on the import path.
/// `None` for a reach without an export.
pub fn export_test_files_note(reach: &MutantTestReach, limit: usize) -> Option<String> {
    let export = reach.export_name.as_deref()?;
    if reach.tests.is_empty() {
        return Some(if reach.reach == TestReachClass::Transitive {
            format!("no test file names `{export}`: tests reach it only through other modules")
        } else {
            format!("no test file names `{export}`")
        });
    }
    let shown: Vec<&str> = reach.tests.iter().take(limit).map(String::as_str).collect();
    let label = if reach.reach == TestReachClass::MockedOnly {
        format!("test files that name `{export}` through a mocked module")
    } else {
        format!("test files that name `{export}`")
    };
    let mut note = format!("{label}: {}", shown.join(", "));
    let hidden = reach.tests.len().saturating_sub(limit);
    if hidden > 0 {
        let _ = write!(note, ", +{hidden} more");
    }
    Some(note)
}

/// The note under a survivor with an `equivalence_hint`.
pub const fn equivalence_hint_text(hint: MutantEquivalenceHint) -> &'static str {
    match hint {
        MutantEquivalenceHint::TypeNonNullish => {
            "hint: the type of the receiver excludes null and undefined. If no runtime value can be nullish, the mutant is equivalent; record it in a verdict file."
        }
        MutantEquivalenceHint::ConstantParameter => {
            "hint: each visible call passes the same literal for the parameter that this test reads, so the test always has this value. If no caller outside the project exists, the mutant is equivalent; record it in a verdict file."
        }
    }
}

fn render_survivors(out: &mut String, report: &MutationReport, code: Option<&CodeLookup>) {
    let groups = grouped(report, MutantStatus::Survived, MAX_SURVIVORS_SHOWN);
    if groups.is_empty() {
        return;
    }
    let _ = writeln!(
        out,
        "\n{}",
        build_section_header("Survived", report.summary.counts.survived, Level::Error)
    );
    let mut shown = 0;
    for (file, mutants) in groups {
        let _ = writeln!(out, "  {}", format_path(file));
        for mutant in mutants {
            shown += 1;
            let rank = mutant
                .location
                .rank
                .map_or_else(String::new, |rank| format!("#{rank} "));
            let _ = write!(out, "    {rank}{}", mutant_head(mutant));
            if let Some(fragment) = code_fragment(code, &mutant.location.mutant_id) {
                let _ = write!(out, "  {fragment}");
            }
            let _ = writeln!(out);
            let _ = writeln!(
                out,
                "      {}",
                format!("id {}", mutant.location.mutant_id).dimmed()
            );
            if let Some(note) = mutant
                .test_reach
                .as_ref()
                .and_then(|reach| export_test_files_note(reach, MAX_EXPORT_TEST_FILES_SHOWN))
            {
                let _ = writeln!(out, "      {}", note.dimmed());
            }
            if let Some(line) = covered_by_line(&mutant.covering_tests) {
                let _ = writeln!(out, "      {}", line.dimmed());
            }
            if let Some(hint) = mutant.equivalence_hint {
                let _ = writeln!(out, "      {}", equivalence_hint_text(hint).dimmed());
            }
        }
    }
    let hidden = report.summary.counts.survived.saturating_sub(shown);
    if hidden > 0 {
        let _ = writeln!(out, "{}", more_line(hidden, "survivor", "survivors"));
    }
}

/// The no-coverage section: one line per file with its count and the counts
/// by test reach class, the files with the most mutants first, capped. The
/// full list is in the JSON report.
fn render_no_coverage(out: &mut String, report: &MutationReport) {
    let mut files: BTreeMap<&str, Vec<&MutantResult>> = BTreeMap::new();
    for mutant in report.mutants.iter().filter(|mutant| {
        mutant.status == MutantStatus::NoCoverage && !fallow_output::is_reverted_change(mutant)
    }) {
        files
            .entry(mutant.location.file.as_str())
            .or_default()
            .push(mutant);
    }
    if files.is_empty() {
        return;
    }
    let mut files: Vec<(&str, usize, String)> = files
        .into_iter()
        .map(|(file, mutants)| {
            let reach = reach_counts(
                mutants
                    .iter()
                    .filter_map(|mutant| mutant.test_reach.as_ref())
                    .map(|reach| reach.reach),
            );
            (file, mutants.len(), reach)
        })
        .collect();
    files.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    let _ = writeln!(
        out,
        "\n{}: no test reaches these mutants",
        build_section_header(
            "No coverage",
            report.summary.counts.no_coverage,
            Level::Warn
        )
    );
    for (file, count, reach) in files.iter().take(MAX_NO_COVERAGE_FILES) {
        let reach = if reach.is_empty() {
            String::new()
        } else {
            format!("  {}", format!("test reach: {reach}").dimmed())
        };
        let _ = writeln!(
            out,
            "  {}  {count} {}{reach}",
            format_path(file),
            plural(*count, "mutant", "mutants")
        );
    }
    let hidden = files.len().saturating_sub(MAX_NO_COVERAGE_FILES);
    if hidden > 0 {
        let _ = writeln!(out, "{}", more_line(hidden, "file", "files"));
    }
}

/// The test reach classes with their counts, in the order of
/// [`TestReachClass`]: `2 mocked-only, 1 none-file`.
fn reach_counts(classes: impl Iterator<Item = TestReachClass>) -> String {
    let mut counts: BTreeMap<TestReachClass, usize> = BTreeMap::new();
    for class in classes {
        *counts.entry(class).or_default() += 1;
    }
    counts
        .iter()
        .map(|(class, count)| format!("{count} {}", reach_label(*class)))
        .collect::<Vec<_>>()
        .join(", ")
}

const fn reach_label(class: TestReachClass) -> &'static str {
    match class {
        TestReachClass::MockedOnly => "mocked-only",
        TestReachClass::None => "none",
        TestReachClass::NoneFile => "none-file",
        TestReachClass::Transitive => "transitive",
        TestReachClass::Direct => "direct",
        TestReachClass::Framework => "framework",
    }
}

fn prune_counts<'a>(reasons: impl Iterator<Item = &'a str>) -> String {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for reason in reasons {
        *counts.entry(reason).or_default() += 1;
    }
    counts
        .iter()
        .map(|(reason, count)| format!("{count} {reason}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The skip reason of a component file under `node:test` or `bun test`.
const RUNNER_CANNOT_LOAD: &str = "runner-cannot-load";

/// One line with the count of each skip reason, or nothing. A
/// `runner-cannot-load` skip adds the next step.
fn write_skipped_files(out: &mut String, skipped: &[MutationSkippedFile]) {
    let counts = prune_counts(skipped.iter().map(|file| file.reason.as_str()));
    if !counts.is_empty() {
        let _ = writeln!(out, "Skipped files: {counts} (see --format json)");
    }
    if skipped.iter().any(|file| file.reason == RUNNER_CANNOT_LOAD) {
        out.push_str(
            "Node.js and Bun cannot load a component file. Set mutation.runner to vitest to test component files.\n",
        );
    }
}

/// Writes one line for each path of a `paths` scope that selects no file.
/// Returns true when it wrote a line.
fn write_unmatched_paths(out: &mut String, unmatched: &[MutationUnmatchedPath]) -> bool {
    for entry in unmatched {
        let reason = match entry.reason.as_str() {
            UNMATCHED_NOT_FOUND => "the path does not exist",
            UNMATCHED_IGNORED => "ignorePatterns or a built-in ignore excludes it",
            UNMATCHED_MUTATION_IGNORED => "mutation.ignore excludes it",
            _ => {
                "it selects only test files, declaration files or files that fallow does not analyze"
            }
        };
        let _ = writeln!(
            out,
            "Unmatched path: {} ({reason})",
            format_path(&entry.path)
        );
    }
    !unmatched.is_empty()
}

fn render_footer_lines(out: &mut String, report: &MutationReport) {
    let mut footer = String::new();
    let pruned = prune_counts(
        report
            .mutants
            .iter()
            .filter_map(|mutant| mutant.prune_reason.as_deref()),
    );
    if !pruned.is_empty() {
        let _ = writeln!(footer, "Pruned: {pruned}");
    }
    write_skipped_files(&mut footer, &report.skipped_files);
    if let Some(verdicts) = &report.verdicts {
        let _ = writeln!(
            footer,
            "Verdicts: {} equivalent, {} contradicted by a test, {} deferred, {} unmatched",
            verdicts.applied.len(),
            verdicts.contradicted.len(),
            verdicts.deferred.len(),
            verdicts.unmatched.len()
        );
    }
    if let Some(first) = report.baseline_failures.first() {
        let message = first.message.as_deref().and_then(first_line);
        let named = first.test_id.as_deref().or(first.file.as_deref());
        let name = shorten(
            named.or(message).unwrap_or("a test file"),
            MAX_TEST_NAME_CHARS,
        );
        let failed = report.baseline_failures.len();
        if failed == 1 {
            let _ = writeln!(
                footer,
                "Baseline failure: {name} fails with no active mutant, so no mutant uses its result."
            );
        } else {
            let _ = writeln!(
                footer,
                "Baseline failures: {failed} tests fail with no active mutant, so no mutant uses their results. First: {name} (see --format json)"
            );
        }
        if named.is_some()
            && let Some(message) = message
        {
            // The fixed reason of a control-run failure is longer than the
            // line budget, so the test error gets a line of its own.
            let (reason, error) =
                split_control_run_failure(message).map_or((message, None), |(r, e)| (r, Some(e)));
            let _ = writeln!(
                footer,
                "  Message: {}",
                shorten(&collapse(reason), MAX_BASELINE_MESSAGE_CHARS)
            );
            if let Some(error) = error {
                let _ = writeln!(
                    footer,
                    "  Error: {}",
                    shorten(&collapse(error), MAX_BASELINE_MESSAGE_CHARS)
                );
            }
        }
    }
    for error in &report.errors {
        // A run with duplicate or skipped test ids still has valid verdicts for the other tests.
        let label = if error.code == DUPLICATE_TEST_IDS_CODE || error.code == SKIPPED_TESTS_CODE {
            "Warning"
        } else {
            "Error"
        };
        match &error.mutant_id {
            Some(id) => {
                let _ = writeln!(
                    footer,
                    "{label} ({}), mutant {id}: {}",
                    error.code, error.message
                );
            }
            None => {
                let _ = writeln!(footer, "{label} ({}): {}", error.code, error.message);
            }
        }
    }
    if !report.worktree.changed_paths.is_empty() {
        let _ = writeln!(
            footer,
            "Worktree changed during the run: {}",
            report.worktree.changed_paths.join(", ")
        );
    }
    if !footer.is_empty() {
        out.push('\n');
        out.push_str(&footer);
    }
}

/// Writes one threshold status line (`met`, `missed`, or `not measured`).
fn write_minimum_line(out: &mut String, label: &str, measured: Option<f64>, minimum: f64) {
    let minimum = if minimum == 0.0 { 0.0 } else { minimum };
    let line = match measured {
        Some(fraction) if fraction * 100.0 < minimum => {
            human_status_line(HumanStatus::Failure, format!("{label} {minimum}%: missed"))
                .red()
                .bold()
                .to_string()
        }
        Some(_) => human_status_line(HumanStatus::Ok, format!("{label} {minimum}%: met"))
            .green()
            .to_string(),
        None => human_status_line(
            HumanStatus::Inactive,
            format!("{label} {minimum}%: not measured"),
        )
        .dimmed()
        .to_string(),
    };
    let _ = writeln!(out, "{line}");
}

const NO_TESTS_LINE: &str = "No tests: Fallow found no test files, so no mutant can be killed.";

/// The settings that select the test files of a run or a plan.
const NO_TESTS_HINT: &str = "  hint: name the test runner in `mutation.runner`. If it is set, name the test files in a package.json script or in the config of the runner.";

/// The lines under the score line: the coverage, the empty states, the
/// minimums and the runner facts.
fn render_status_lines(out: &mut String, report: &MutationReport, options: &RunReportOptions<'_>) {
    let min_score = options.min_score;
    let min_coverage = options.min_coverage;
    let concurrency_source = options.concurrency_source;
    let counts = &report.summary.counts;
    if let Some(coverage) = report.summary.coverage
        && !report.no_test_files
    {
        let _ = writeln!(
            out,
            "Coverage {}  no coverage {}",
            percent_against(Some(coverage), min_coverage),
            counts.no_coverage
        );
    }
    // An unmatched path explains an empty scope better than a missing test.
    let explained = write_unmatched_paths(out, &report.unmatched_path_reasons) && counts.total == 0;
    if explained {
        // The unmatched lines are the status.
    } else if report.no_test_files && counts.no_coverage > 0 {
        let _ = writeln!(
            out,
            "No tests: Fallow found no test files, so the {} {} no coverage.\n{NO_TESTS_HINT}",
            counts.no_coverage,
            plural(counts.no_coverage, "mutant has", "mutants have")
        );
    } else if report.no_test_files {
        let _ = writeln!(out, "{NO_TESTS_LINE}\n{NO_TESTS_HINT}");
    } else if counts.total == 0
        && report
            .reverted_changes
            .as_ref()
            .is_none_or(|section| section.changes.is_empty())
    {
        out.push_str(&no_data_line(&report.scope));
    } else if counts.total > 0
        && report.kill_matrix.target_mode != Some(MutationKillMatrixTargetMode::TargetFirst)
    {
        let result = headline(counts, &report.summary);
        // The survivor section has its own heading and count.
        if !matches!(result, MutationHeadline::Survivors { .. }) {
            let _ = writeln!(out, "{}", result.text(counts));
        }
    }
    let measured = gate_measurements(report);
    if let Some(minimum) = min_score {
        write_minimum_line(out, "Minimum score", measured.score, minimum);
        if measured.unproven_kills > 0 {
            let _ = writeln!(
                out,
                "  The minimum compares {}: {}.",
                percent_against(measured.score, min_score),
                gate_adjustment_text(GateAdjustment {
                    reason: GateAdjustmentReason::UnprovenKill,
                    count: measured.unproven_kills,
                })
            );
        }
    }
    if let Some(min_coverage) = min_coverage {
        write_minimum_line(out, "Minimum coverage", measured.coverage, min_coverage);
    }
    let typecheck_not_run = report.runner.as_ref().is_some_and(|runner| {
        runner
            .notes
            .iter()
            .any(|note| note == TYPECHECK_NOT_RUN_NOTE)
    });
    let survivors_checked = report
        .typecheck
        .as_ref()
        .is_some_and(|typecheck| typecheck.completed);
    if typecheck_not_run {
        out.push_str(if survivors_checked {
            "Type check: the project enables the Vitest type-check pass, and this run did not run it. Only type errors in the mutated file are counted.\n"
        } else {
            "Type check: the project enables the Vitest type-check pass, and this run did not run it. Type-level kills are not counted.\n"
        });
    }
    if let Some(typecheck) = &report.typecheck {
        for line in typecheck_lines(typecheck) {
            let _ = writeln!(out, "{line}");
        }
    }
    render_run_facts(out, report, concurrency_source);
}

/// The lines about the workers, the cache, the resume and the retry scope of
/// a run.
fn render_run_facts(out: &mut String, report: &MutationReport, concurrency_source: Option<&str>) {
    if let Some(audit) = &report.reach_audit {
        let files = audit.test_files.len();
        let edges = audit.unplanned_edges.len();
        let _ = writeln!(
            out,
            "Reach audit  {files} test {}  {edges} unplanned {}",
            plural(files, "file", "files"),
            plural(edges, "path", "paths")
        );
    }
    if let Some(runner) = &report.runner {
        let workers = plural(runner.concurrency, "runner process", "runner processes");
        let _ = match concurrency_source {
            Some(source) => writeln!(
                out,
                "Workers: {} {workers} (the limit comes from {source}).",
                runner.concurrency
            ),
            None => writeln!(
                out,
                "Workers: {} {workers}. Pass --concurrency to change the limit.",
                runner.concurrency
            ),
        };
    }
    if let Some(line) = watchdog_line(report) {
        out.push_str(&line);
    }
    if let Some(cache) = report.cache.as_ref() {
        let _ = cache_line(out, cache);
        if let Some(line) = cache.reach_selection.as_ref().and_then(reach_line) {
            let _ = writeln!(out, "{line}");
        }
        if let Some(test_run) = &cache.test_run {
            let _ = writeln!(out, "{}", crate::mutation_test_run::human_line(test_run));
        }
    }
    if let Some(resume) = &report.resume {
        let _ = writeln!(out, "{}", resume_line(resume));
    }
    if report.retry_scope.is_some() {
        out.push_str(NARROW_RETRY_NOTE);
    }
    if report.summary.ignored_static > 0 {
        let count = report.summary.ignored_static;
        let noun = plural(count, "mutant", "mutants");
        let _ = writeln!(
            out,
            "Ignored static: {count} {noun} in module-level code did not run (--ignore-static); excluded from the score."
        );
    }
}

/// The line of a run with `timeout` mutants that the watchdog stopped in
/// each run, also in the retry with the doubled or measured window. High
/// host load can cause that as well as a hang (issue #5561). No line when
/// there is none.
fn watchdog_line(report: &MutationReport) -> Option<String> {
    let count = report
        .mutants
        .iter()
        .filter(|mutant| {
            mutant.status == MutantStatus::Timeout
                && !mutant.attempts.is_empty()
                && mutant.attempts.iter().all(|attempt| attempt.watchdog)
        })
        .count();
    let parallel = report
        .runner
        .as_ref()
        .is_some_and(|runner| runner.concurrency > 1);
    (count > 0).then(|| {
        format!(
            "Watchdog: {count} {} no result before the watchdog in each run. High host load can cause this. Run again {} to confirm {}.\n",
            plural(count, "timeout got", "timeouts got"),
            if parallel {
                "with a lower --concurrency"
            } else {
                "on a host with less load"
            },
            if count == 1 { "it" } else { "them" }
        )
    })
}

/// The note of a run that confirmed each survivor with the tests of its
/// first run only (`--retry-scope covering`).
const NARROW_RETRY_NOTE: &str = "Retry scope: covering. Each survivor ran again with its first-run tests only, so a test that reads a value that an earlier test cached can still detect it. Pass --retry-scope file to confirm.\n";

/// The line of a run that used the cache: the results and the dry-run test
/// files that came from an earlier run. No line when nothing came from it.
fn cache_line(out: &mut String, cache: &MutationCacheOutput) -> std::fmt::Result {
    let results = (cache.hits > 0)
        .then(|| format!("{} {}", cache.hits, plural(cache.hits, "result", "results")));
    let dry_files = cache.dry_run_hits + cache.dry_run_misses;
    let dry_runs = (cache.dry_run_hits > 0).then(|| {
        format!(
            "the dry run of {} of {dry_files} {}",
            cache.dry_run_hits,
            plural(dry_files, "test file", "test files")
        )
    });
    let parts: Vec<String> = results.into_iter().chain(dry_runs).collect();
    if parts.is_empty() {
        return Ok(());
    }
    let opt_out = if cache.dry_run_hits > 0 {
        "Pass --no-cache to run each mutant and dry-run each test file."
    } else {
        "Pass --no-cache to run each mutant."
    };
    writeln!(
        out,
        "Cache: {} came from an earlier run. {opt_out}",
        parts.join(" and ")
    )
}

/// The plain words of each reason that keeps a test file in the dry run. The
/// order breaks a tie of the largest reason in the report line.
const KEPT_REASON_TEXTS: [(&str, &str); 13] = [
    ("no-record", "no record yet"),
    ("environment", "changed environment"),
    ("runner-config-changed", "changed runner config"),
    ("new-reach-file", "test now loads a new file"),
    ("unknown-loaded-file", "loaded file not in the record"),
    (
        "changed-file-without-probes",
        "changed JSON, component or unparsed file",
    ),
    ("changed-skeleton", "changed top-level code or imports"),
    (
        "changed-entered-function",
        "changed function that the file ran",
    ),
    (
        "changed-binding",
        "changed export or name that the test reads",
    ),
    ("mutant-in-loaded-code", "mutant in top-level module code"),
    (
        "loads-mutated-declarator",
        "kept as the covering test of a mutated variable",
    ),
    (
        "mutant-in-entered-function",
        "mutant in a function that the file ran",
    ),
    (
        "mutant-in-file-without-probes",
        "mutant in a JSON, component or unparsed file",
    ),
];

/// The position of a kept reason in the order of the report. An unknown
/// reason comes after each known one.
fn kept_reason_rank(reason: &str) -> usize {
    fallow_output::MUTATION_KEEP_REASONS
        .iter()
        .position(|code| *code == reason)
        .unwrap_or(fallow_output::MUTATION_KEEP_REASONS.len())
}

/// The plain words of a kept reason. An unknown reason prints its code.
fn kept_reason_text(reason: &str) -> &str {
    KEPT_REASON_TEXTS
        .iter()
        .find(|(code, _)| *code == reason)
        .map_or(reason, |(_, text)| text)
}

/// The line of a run with reach selection. No line when the dry run had no
/// test file to select from. No line in the default mode when the runner
/// workers share modules: the user asked for nothing, and a later run of the
/// project adds no probes.
fn reach_line(reach: &MutationReachSelectionOutput) -> Option<String> {
    let default_shares_modules = reach.source == MutationReachSelectionSource::Default
        && reach.disabled.as_deref() == Some("runner-shares-modules");
    let selected_from_none = reach.disabled.is_none()
        && reach.mode == MutationReachSelectionMode::On
        && reach.dropped == 0
        && reach.kept.is_empty();
    (!default_shares_modules && !selected_from_none).then(|| reach_text(reach))
}

/// The line of an `on` run that left out no test file: why it kept each one.
fn kept_all_text(reach: &MutationReachSelectionOutput, total: usize) -> String {
    let files = plural(total, "test file", "test files");
    if reach.kept.keys().all(|reason| reason == "no-record") {
        return if reach.recorded > 0 {
            format!(
                "Reach selection: no record yet. This run wrote the record of {} {} for the next run.",
                reach.recorded,
                plural(reach.recorded, "test file", "test files")
            )
        } else {
            format!("Reach selection: no record yet for {total} {files}.")
        };
    }
    let Some((reason, count)) = reach.kept.iter().min_by(|left, right| {
        right
            .1
            .cmp(left.1)
            .then_with(|| kept_reason_rank(left.0).cmp(&kept_reason_rank(right.0)))
            .then_with(|| left.0.cmp(right.0))
    }) else {
        return format!("Reach selection: kept all {total} {files}.");
    };
    let scope = if total == 1 {
        "the 1 test file".to_owned()
    } else {
        format!("all {total} {files}")
    };
    let other = total - count;
    let rest = if other > 0 {
        format!(", and {other} for other reasons")
    } else {
        String::new()
    };
    format!(
        "Reach selection: kept {scope} ({}: {count}{rest}).{}",
        kept_reason_text(reason),
        top_cause_text(reach)
    )
}

/// The first entry of `kept_by`, after a space, or nothing when the report
/// has no entry. For example `Top cause: changed-binding: src/m.ts x via
/// src/lazy.ts (249 test files).`
fn top_cause_text(reach: &MutationReachSelectionOutput) -> String {
    let Some(top) = reach.kept_by.first() else {
        return String::new();
    };
    let mut text = format!(" Top cause: {}: {}", top.reason, top.file);
    if let Some(name) = &top.name {
        let _ = write!(text, " {name}");
    }
    if let Some(mutant_id) = &top.mutant_id {
        let _ = write!(text, " mutant {mutant_id}");
    }
    if let Some(via) = &top.via {
        let _ = write!(text, " via {via}");
    }
    if let Some(rule) = &top.rule {
        let _ = write!(text, " by rule {rule}");
    }
    let _ = write!(
        text,
        " ({} {}). Pass --format json to see each cause in kept_by.",
        top.count,
        plural(top.count, "test file", "test files")
    );
    text
}

fn reach_text(reach: &MutationReachSelectionOutput) -> String {
    if let Some(reason) = &reach.disabled {
        let why = match reason.as_str() {
            "kill-matrix-targets" => "a kill matrix target needs the dry run of its file",
            "runner-shares-modules" => {
                "the test workers keep the modules of one test file for the next one"
            }
            other => other,
        };
        return format!("Reach selection: off for this run, because {why}.");
    }
    let total = reach.dropped + reach.kept.values().sum::<usize>();
    let files = plural(total, "test file", "test files");
    match reach.mode {
        MutationReachSelectionMode::On if reach.dropped == 0 => kept_all_text(reach, total),
        MutationReachSelectionMode::On => format!(
            "Reach selection: left out the dry run of {} of {total} {files}. Pass --reach-selection check to verify, or off to dry-run each test file.",
            reach.dropped
        ),
        MutationReachSelectionMode::Check => match reach.violations.first() {
            None => format!(
                "Reach selection check: no dropped test file covers a mutant ({} of {total} {files} dropped).",
                reach.dropped
            ),
            Some(first) => format!(
                "Reach selection check: {} {}, for example {} covers mutant {}.",
                reach.violations.len(),
                plural(reach.violations.len(), "wrong drop", "wrong drops"),
                first.test_file,
                first.mutant_id
            ),
        },
    }
}

/// The line of a `--resume` run.
fn resume_line(resume: &MutationResumeOutput) -> String {
    if let Some(note) = &resume.note {
        return format!("Resumed: {note} ({}).", resume.journal);
    }
    let mut line = format!(
        "Resumed: {} {} from the journal of an earlier run",
        resume.reused,
        plural(resume.reused, "result came", "results came")
    );
    if resume.rejected > 0 {
        let _ = write!(
            line,
            ", {} not reused from the journal because {} changed",
            resume.rejected,
            plural(resume.rejected, "its inputs", "their inputs")
        );
    }
    line.push('.');
    line
}

/// The lines of the type check. With `--typecheck=all`, a hint can come from
/// the check before the tests or after them, so the hints have their own
/// line. The line of the survivor check is then absent when each survivor has
/// a result from before its tests.
fn typecheck_lines(typecheck: &MutationTypecheckOutput) -> Vec<String> {
    let hints = (typecheck.hinted > 0).then(|| {
        format!(
            "{} {} an equivalence hint",
            typecheck.hinted,
            plural(typecheck.hinted, "has", "have")
        )
    });
    let Some(precheck) = precheck_line(typecheck) else {
        return vec![survivor_check_line(typecheck, hints.as_deref())];
    };
    let mut lines = vec![precheck];
    if typecheck.survivors > 0 || !typecheck.completed {
        lines.push(survivor_check_line(typecheck, None));
    }
    if typecheck.hinted > 0 {
        lines.push(format!(
            "Type check hints: {} {} an equivalence hint",
            typecheck.hinted,
            plural(typecheck.hinted, "survivor has", "survivors have")
        ));
    }
    lines
}

/// The line of the type check before the tests (`--typecheck=all`).
fn precheck_line(typecheck: &MutationTypecheckOutput) -> Option<String> {
    let checked = typecheck.prechecked?;
    let errors = typecheck.compile_errors_before_tests.unwrap_or(0);
    let mut line = format!(
        "Type check before the tests: {checked} checked, {errors} {} not type-check and ran no test",
        plural(errors, "does", "do")
    );
    if let Some(unchecked) = typecheck.unchecked_before_tests.filter(|count| *count > 0) {
        let _ = write!(line, ", {unchecked} not checked");
    }
    Some(line)
}

/// The line of the type check after the tests, with the text of the `hints`.
fn survivor_check_line(typecheck: &MutationTypecheckOutput, hints: Option<&str>) -> String {
    if !typecheck.completed {
        return format!(
            "Survivor type check: failed, so the {} {} keep the status survived",
            typecheck.survivors,
            plural(typecheck.survivors, "survivor", "survivors")
        );
    }
    let mut line = format!(
        "Survivor type check: {} checked, {} {} not type-check",
        typecheck.checked,
        typecheck.compile_errors,
        plural(typecheck.compile_errors, "does", "do")
    );
    if let Some(hints) = hints {
        let _ = write!(line, ", {hints}");
    }
    if !typecheck.skipped.is_empty() {
        let reasons: Vec<String> = typecheck
            .skipped
            .iter()
            .map(|skip| {
                let reason = serde_json::to_value(skip.reason)
                    .ok()
                    .and_then(|value| value.as_str().map(str::to_owned))
                    .unwrap_or_default();
                format!("{reason} {}", skip.count)
            })
            .collect();
        let skipped: usize = typecheck.skipped.iter().map(|skip| skip.count).sum();
        let _ = write!(line, ", {skipped} not checked ({})", reasons.join(", "));
    }
    line
}

fn kill_matrix_reason(reason: &str) -> &str {
    match reason {
        "kill-matrix-disabled" => "this run did not collect all killing tests. Use --kill-matrix.",
        "incomplete-mutant-results" => "some requested test outcomes are missing or inconclusive.",
        "baseline-failure" => "baseline failures excluded tests and left incomplete evidence.",
        "partial-mutation-run" => "the mutation run did not finish.",
        "missing-test-file-metadata" => "the runner did not report the test file of some tests.",
        "unmatched-target" => "a --kill-matrix-for target selects no test of the run.",
        _ => "complete matrix evidence is unavailable.",
    }
}

fn kill_matrix_note(note: &str) -> &str {
    match note {
        "observed-instrumented-file-only-test" => {
            "Only this test was observed covering at least one instrumented file."
        }
        "static-test-file-only-export-reach" => {
            "Only this test file reaches a public export in the static import graph. Per-test export coverage is unknown."
        }
        "incomplete-observed-evidence" => "Kill sets use incomplete observed evidence.",
        "static-export-reach-unavailable" => "Static export reach is unavailable.",
        "subsumers-not-computed" => {
            "Subsumers are not computed: the other tests stop at the first failure."
        }
        _ => note,
    }
}

fn render_kill_id_list(out: &mut String, label: &str, ids: &[String], one: &str, many: &str) {
    let shown: Vec<_> = ids
        .iter()
        .take(MAX_MATRIX_IDS_SHOWN)
        .map(|id| shorten(id, MAX_MATRIX_ID_CHARS))
        .collect();
    let value = if shown.is_empty() {
        "none".to_owned()
    } else {
        shown.join(", ")
    };
    let _ = writeln!(out, "    {label}: {value}");
    let hidden = ids.len().saturating_sub(MAX_MATRIX_IDS_SHOWN);
    if hidden > 0 {
        let _ = writeln!(
            out,
            "    {}",
            more_line_in(hidden, one, many, "the saved JSON report")
        );
    }
}

/// The baseline failures that make one target incomplete, at most
/// [`MAX_MATRIX_IDS_SHOWN`] of them.
fn render_target_baseline_failures(out: &mut String, failures: &[String]) {
    if failures.is_empty() {
        return;
    }
    let mut shown: Vec<String> = failures
        .iter()
        .take(MAX_MATRIX_IDS_SHOWN)
        .map(|id| shorten(id, MAX_TEST_NAME_CHARS))
        .collect();
    let hidden = failures.len().saturating_sub(MAX_MATRIX_IDS_SHOWN);
    if hidden > 0 {
        shown.push(format!("+{hidden} more"));
    }
    let _ = writeln!(out, "    Baseline failures: {}", shown.join(", "));
}

fn render_subsuming_tests(out: &mut String, tests: &[String]) {
    if tests
        .iter()
        .take(MAX_MATRIX_IDS_SHOWN)
        .all(|test| test.chars().count() <= MAX_MATRIX_ID_CHARS)
    {
        render_kill_id_list(out, "Individual subsumers", tests, "test", "tests");
        return;
    }
    out.push_str("    Individual subsumers:\n");
    for test in tests.iter().take(MAX_MATRIX_IDS_SHOWN) {
        let _ = writeln!(out, "      {}", shorten(test, MAX_TEST_NAME_CHARS));
    }
    let hidden = tests.len().saturating_sub(MAX_MATRIX_IDS_SHOWN);
    if hidden > 0 {
        let _ = writeln!(
            out,
            "    {}",
            more_line_in(hidden, "test", "tests", "the saved JSON report")
        );
    }
}

/// The kills that only other target tests share, each with those targets.
fn render_target_only_kills(out: &mut String, shared: &[MutationTargetOnlyKill]) {
    if shared.is_empty() {
        out.push_str("    Kills shared only with other targets: none\n");
        return;
    }
    out.push_str("    Kills shared only with other targets:\n");
    for kill in shared.iter().take(MAX_MATRIX_IDS_SHOWN) {
        let targets: Vec<_> = kill
            .targets
            .iter()
            .map(|target| shorten(target, MAX_TEST_NAME_CHARS))
            .collect();
        let _ = writeln!(
            out,
            "      {} (also: {})",
            shorten(&kill.mutant_id, MAX_MATRIX_ID_CHARS),
            targets.join(", ")
        );
    }
    let hidden = shared.len().saturating_sub(MAX_MATRIX_IDS_SHOWN);
    if hidden > 0 {
        let _ = writeln!(
            out,
            "    {}",
            more_line_in(hidden, "mutant", "mutants", "the saved JSON report")
        );
    }
}

fn render_test_kill_rows(out: &mut String, title: &str, rows: &[&MutationTestKillRow]) {
    if rows.is_empty() {
        return;
    }
    let _ = writeln!(
        out,
        "\n{}",
        build_section_header(title, rows.len(), Level::Info)
    );
    for row in rows.iter().take(MAX_MATRIX_TESTS_SHOWN) {
        let _ = writeln!(out, "  {}", shorten(&row.test_id, MAX_TEST_NAME_CHARS));
        let _ = writeln!(
            out,
            "    File: {}",
            format_path(&shorten(&row.file, MAX_TEST_NAME_CHARS))
        );
        render_kill_id_list(out, "Kills", &row.kills, "mutant", "mutants");
        render_kill_id_list(out, "Unique kills", &row.unique_kills, "mutant", "mutants");
        match &row.target_only_kills {
            Some(shared) => render_target_only_kills(out, shared),
            None => render_subsuming_tests(out, &row.subsuming_tests),
        }
        for note in &row.notes {
            let _ = writeln!(out, "    Note: {}", kill_matrix_note(note));
        }
    }
    let hidden = rows.len().saturating_sub(MAX_MATRIX_TESTS_SHOWN);
    if hidden > 0 {
        let _ = writeln!(
            out,
            "{}",
            more_line_in(hidden, "test", "tests", "the saved JSON report")
        );
    }
}

const fn kill_matrix_status(status: MutationKillMatrixStatus) -> &'static str {
    match status {
        MutationKillMatrixStatus::Complete => "complete",
        MutationKillMatrixStatus::Incomplete => "incomplete",
        MutationKillMatrixStatus::Unavailable => "unavailable",
    }
}

const fn kill_matrix_target_status(status: MutationKillMatrixTargetStatus) -> &'static str {
    match status {
        MutationKillMatrixTargetStatus::Complete => "complete",
        MutationKillMatrixTargetStatus::Incomplete => "incomplete",
    }
}

fn render_kill_matrix(out: &mut String, matrix: &MutationKillMatrix) {
    let _ = writeln!(
        out,
        "\nTest kill evidence: {}",
        kill_matrix_status(matrix.status)
    );
    if matrix.target_mode == Some(MutationKillMatrixTargetMode::TargetFirst) {
        out.push_str("  Target-first: a mutant that no target kills ran no other test. Pass --kill-matrix-full for the status of each mutant.\n");
    }
    for target in matrix.targets.iter().flatten() {
        let _ = write!(
            out,
            "  Target {}: {} {}, {}",
            shorten(&target.target, MAX_TEST_NAME_CHARS),
            target.test_ids.len(),
            if target.test_ids.len() == 1 {
                "test"
            } else {
                "tests"
            },
            kill_matrix_target_status(target.status)
        );
        if !target.reasons.is_empty() {
            let _ = write!(out, " ({})", target.reasons.join(", "));
        }
        out.push('\n');
        render_target_baseline_failures(out, &target.baseline_failures);
    }
    for reason in &matrix.reasons {
        let _ = writeln!(out, "  {reason}: {}", kill_matrix_reason(reason));
    }
    if matrix.status == MutationKillMatrixStatus::Unavailable {
        return;
    }
    let complete_target = matrix
        .targets
        .iter()
        .flatten()
        .any(|target| target.status == MutationKillMatrixTargetStatus::Complete);
    let incomplete = matrix.status == MutationKillMatrixStatus::Incomplete;
    if incomplete && complete_target {
        out.push_str("  Only the tests of complete targets can be candidates.\n");
    }
    if incomplete && !complete_target {
        out.push_str("  Candidates are unavailable because the kill matrix is incomplete.\n");
    } else if matrix.candidates.is_empty() {
        out.push_str("  No redundant-test candidates were observed.\n");
    } else {
        out.push_str("  Review each candidate individually. Removing candidates together can remove all tests for a mutant.\n");
    }
    out.push_str("  See the saved JSON report for complete evidence.\n");
    let candidates: FxHashSet<&str> = matrix.candidates.iter().map(String::as_str).collect();
    let without_kills: FxHashSet<&str> = matrix
        .coverage_without_kills
        .iter()
        .map(String::as_str)
        .collect();
    let candidate_rows: Vec<_> = matrix
        .tests
        .iter()
        .filter(|row| candidates.contains(row.test_id.as_str()))
        .collect();
    let zero_kill_rows: Vec<_> = matrix
        .tests
        .iter()
        .filter(|row| without_kills.contains(row.test_id.as_str()))
        .collect();
    let other_rows: Vec<_> = matrix
        .tests
        .iter()
        .filter(|row| {
            !candidates.contains(row.test_id.as_str())
                && !without_kills.contains(row.test_id.as_str())
        })
        .collect();
    render_test_kill_rows(out, "Redundant-test candidates for review", &candidate_rows);
    render_test_kill_rows(
        out,
        "Observed coverage without observed kills",
        &zero_kill_rows,
    );
    render_test_kill_rows(out, "Observed test kills", &other_rows);
}

#[path = "mutation_human_header.rs"]
mod header;

/// Renders the human report of a run.
pub fn render_run(report: &MutationReport, options: &RunReportOptions<'_>) -> String {
    let mut out = String::from(header::run_header(report));
    let _ = writeln!(out, "Scope: {}", scope_line(&report.scope));
    let _ = writeln!(out, "{}", summary_line(report, options.min_score));
    render_status_lines(&mut out, report, options);
    render_survivors(&mut out, report, options.code);
    if let Some(section) = &report.reverted_changes {
        crate::mutation_human_revert::render_reverted_changes(&mut out, section);
    }
    if !report.no_test_files {
        render_no_coverage(&mut out, report);
    }
    render_kill_matrix(&mut out, &report.kill_matrix);
    render_footer_lines(&mut out, report);
    if let Some(flags) = options.inspect_flags
        && let Some(first) = report
            .mutants
            .iter()
            .filter(|mutant| {
                mutant.status == MutantStatus::Survived
                    && !fallow_output::is_reverted_change(mutant)
            })
            .min_by_key(|mutant| mutant.location.rank.unwrap_or(u32::MAX))
    {
        let _ = writeln!(
            out,
            "\nNext\n  Inspect a survivor (runs no code): fallow mutation inspect {}{flags}",
            first.location.mutant_id
        );
    }
    out
}

/// Writes the runner line of a plan whose runner a run refuses. A plan with
/// a supported runner, or with a runtime runner that the plan does not
/// check, gets no line. A plan with no test file or no mutant gets no line
/// either, because its run starts no runner.
fn write_unsupported_runner(out: &mut String, plan: &MutationPlanOutput) {
    let runner = &plan.runner;
    if runner.supported != Some(false) || plan.no_test_files || plan.counts.total == 0 {
        return;
    }
    if let Some(message) = &runner.message {
        let _ = writeln!(
            out,
            "Runner: {message}. A run stops before the first mutant."
        );
    }
    if let Some(help) = &runner.help {
        let _ = writeln!(out, "  hint: {help}");
    }
}

/// Renders the human output of `--plan`.
pub fn render_plan(plan: &MutationPlanOutput) -> String {
    let counts = &plan.counts;
    let mut out = String::from("Mutation plan (no code runs)\n");
    let _ = writeln!(out, "Scope: {}", scope_line(&plan.scope));
    let pruned = counts.pruned_dead_code
        + counts.pruned_generated
        + counts.pruned_side_effect_sink
        + counts.pruned_framework_config
        + counts.pruned_build_tool_only;
    let sampled = if counts.sampled_out > 0 {
        format!(" ({} sampled out)", counts.sampled_out)
    } else {
        String::new()
    };
    let _ = writeln!(
        out,
        "Mutants: {} planned, {} pending{sampled}, {} no coverage, {pruned} pruned",
        counts.planned, counts.pending, counts.no_coverage
    );
    let _ = writeln!(
        out,
        "Files: {} instrumented, {} {} them",
        plan.files.len(),
        plan.test_files.len(),
        plural(
            plan.test_files.len(),
            "test file reaches",
            "test files reach"
        )
    );
    let explained =
        write_unmatched_paths(&mut out, &plan.unmatched_path_reasons) && counts.total == 0;
    if explained {
        // The unmatched lines are the status.
    } else if plan.no_test_files {
        let _ = writeln!(out, "{NO_TESTS_LINE}\n{NO_TESTS_HINT}");
    } else if counts.total == 0 {
        out.push_str(&no_data_line(&plan.scope));
    }
    write_unsupported_runner(&mut out, plan);
    let pruned_by_reason = prune_counts(
        plan.mutants
            .iter()
            .filter_map(|mutant| mutant.prune_reason.as_deref()),
    );
    if !pruned_by_reason.is_empty() {
        let _ = writeln!(out, "Pruned: {pruned_by_reason}");
    }
    write_skipped_files(&mut out, &plan.skipped_files);
    let no_coverage_reach = reach_counts(
        plan.mutants
            .iter()
            .filter(|mutant| mutant.disposition == MutationPlanDisposition::NoCoverage)
            .filter_map(|mutant| mutant.test_reach.as_ref())
            .map(|reach| reach.reach),
    );
    if !plan.no_test_files && !no_coverage_reach.is_empty() {
        let _ = writeln!(out, "No coverage by test reach: {no_coverage_reach}");
    }
    let planned: Vec<_> = plan
        .mutants
        .iter()
        .filter(|mutant| mutant.disposition == MutationPlanDisposition::Planned)
        .collect();
    if !planned.is_empty() {
        let _ = writeln!(
            out,
            "\n{}",
            build_section_header("Planned", planned.len(), Level::Info)
        );
        for mutant in planned.iter().take(MAX_PLAN_MUTANTS_SHOWN) {
            let location = &mutant.location;
            let rank = location
                .rank
                .map_or_else(String::new, |rank| format!("#{rank} "));
            let function = location
                .function
                .as_deref()
                .map_or_else(String::new, |name| format!("  {name}"));
            let _ = writeln!(
                out,
                "  {rank}{}:{}:{}{function}  {}  {}",
                format_path(&location.file),
                location.line,
                location.column,
                location.operator,
                location.mutant_id
            );
        }
        let hidden = planned.len().saturating_sub(MAX_PLAN_MUTANTS_SHOWN);
        if hidden > 0 {
            let _ = writeln!(out, "{}", more_line(hidden, "mutant", "mutants"));
        }
    }
    if let Some(skipped) = &plan.skipped {
        crate::mutation_human_skipped::write_skipped(&mut out, skipped);
    }
    out
}

const fn stale_text(reason: MutationStaleReason) -> &'static str {
    match reason {
        MutationStaleReason::IdEpochMismatch => "the report uses a different mutant ID epoch",
        MutationStaleReason::FileMissing => "the file is missing",
        MutationStaleReason::NoDigest => "the report has no digest for the file",
        MutationStaleReason::SourceChanged => "the file changed after the report",
        MutationStaleReason::MutantNotReproduced => "the current file does not give this mutant",
        MutationStaleReason::PatchMissing => {
            "the report holds no text of an authored edit. Pass the authored mutants document of the run with --mutants <file>"
        }
        MutationStaleReason::PatchChanged => {
            "the document entry is not the patch of the report. Pass the authored mutants document of the run"
        }
    }
}

/// Writes each line of `text` with the `marker` and its own line number,
/// starting at `first_line`. A mutant can span more than one line.
fn write_diff_lines(out: &mut String, marker: char, first_line: u32, text: &str) {
    for (line, offset) in text.split('\n').zip(0u32..) {
        let row = format!(
            "{marker} {:>4} | {}",
            first_line.saturating_add(offset),
            line.trim_end_matches('\r')
        );
        let row = if marker == '-' {
            row.red()
        } else {
            row.green()
        };
        let _ = writeln!(out, "{row}");
    }
}

fn write_authored_header(out: &mut String, authored: &fallow_output::MutationAuthoredRef) {
    let mode = if authored.mode == Some(fallow_output::AuthoredMutantMode::Overlay) {
        " (whole file)"
    } else {
        ""
    };
    let _ = writeln!(
        out,
        "Authored `{}` by {}{mode}: {}",
        printable(&authored.id),
        printable(&authored.author),
        printable(&authored.intent)
    );
}

/// Renders the human output of `inspect`.
pub fn render_inspect(packet: &MutationInspectOutput) -> String {
    let location = &packet.location;
    let mut out = String::new();
    let status = match packet.status {
        MutationInspectStatus::Fresh => "fresh",
        MutationInspectStatus::Stale => "stale",
    };
    let _ = writeln!(out, "Mutant {}  {status}", location.mutant_id);
    let _ = write!(
        out,
        "{}:{}:{}",
        format_path(&location.file),
        location.line,
        location.column
    );
    if let Some(function) = &location.function {
        let _ = write!(out, "  {function}");
    }
    let _ = write!(out, "  {}", location.operator);
    if let Some(status) = packet.report_status {
        let status = serde_json::to_value(status)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or_default();
        let _ = write!(out, "  (report: {status})");
    }
    out.push('\n');
    if let Some(authored) = &packet.authored {
        write_authored_header(&mut out, authored);
    }
    match (&packet.code, packet.stale_reason) {
        (Some(code), _) => {
            write_diff_lines(&mut out, '-', location.line, &code.original_lines);
            write_diff_lines(&mut out, '+', location.line, &code.mutated_lines);
        }
        (
            None,
            Some(reason @ (MutationStaleReason::PatchMissing | MutationStaleReason::PatchChanged)),
        ) => {
            let _ = writeln!(out, "No code: {}.", stale_text(reason));
        }
        (None, Some(reason)) => {
            let _ = writeln!(
                out,
                "Stale: {}. The report no longer describes this code.",
                stale_text(reason)
            );
        }
        (None, None) => {}
    }
    if packet.report_status == Some(MutantStatus::Survived)
        && let Some(note) = packet
            .test_reach
            .as_ref()
            .and_then(|reach| export_test_files_note(reach, MAX_INSPECT_ITEMS_SHOWN))
    {
        let _ = writeln!(out, "\n{note}");
    }
    if !packet.covering_tests.is_empty() {
        let tests = &packet.covering_tests;
        let _ = writeln!(
            out,
            "\n{}",
            build_section_header("Covering tests", tests.len(), Level::Info)
        );
        for test in tests.iter().take(MAX_INSPECT_ITEMS_SHOWN) {
            let _ = writeln!(out, "  {test}");
        }
        let hidden = tests.len().saturating_sub(MAX_INSPECT_ITEMS_SHOWN);
        if hidden > 0 {
            let _ = writeln!(out, "{}", more_line(hidden, "test", "tests"));
        }
    } else if !packet.static_test_files.is_empty() {
        let files = &packet.static_test_files;
        let _ = writeln!(
            out,
            "\n{}",
            build_section_header("Test files that reach the file", files.len(), Level::Info)
        );
        for file in files.iter().take(MAX_INSPECT_ITEMS_SHOWN) {
            let _ = writeln!(out, "  {}", format_path(file));
        }
        let hidden = files.len().saturating_sub(MAX_INSPECT_ITEMS_SHOWN);
        if hidden > 0 {
            let _ = writeln!(out, "{}", more_line(hidden, "file", "files"));
        }
    }
    write_killing_tests(&mut out, packet);
    if let Some(replay) = &packet.replay {
        write_replay(&mut out, replay);
    }
    out
}

/// The killing tests of an inspect packet, or the first killer.
fn write_killing_tests(out: &mut String, packet: &MutationInspectOutput) {
    if packet.kill_matrix_complete || !packet.killing_tests.is_empty() {
        let title = if packet.kill_matrix_complete {
            "Killing tests (complete matrix)"
        } else {
            "Observed killing tests (incomplete matrix)"
        };
        let _ = writeln!(out, "\n{title}");
        if packet.killing_tests.is_empty() {
            out.push_str("  No test killed this mutant.\n");
        }
        for test in packet.killing_tests.iter().take(MAX_INSPECT_ITEMS_SHOWN) {
            let _ = writeln!(out, "  {}", shorten(test, MAX_TEST_NAME_CHARS));
        }
        let hidden = packet
            .killing_tests
            .len()
            .saturating_sub(MAX_INSPECT_ITEMS_SHOWN);
        if hidden > 0 {
            let _ = writeln!(
                out,
                "{}",
                more_line_in(hidden, "test", "tests", "the saved JSON report")
            );
        }
        if !packet.killing_tests.is_empty() {
            out.push_str("  See the saved JSON report for complete evidence.\n");
        }
    } else if let Some(killed_by) = &packet.killed_by {
        let _ = writeln!(out, "\nKilled by: {killed_by}");
    }
}

/// The widest text of one replay column.
const MAX_REPLAY_TEXT_CHARS: usize = 40;

fn replay_cell(call: &MutationReplayCall) -> String {
    let text = match call.outcome {
        MutationReplayOutcome::Returned => call.text.clone(),
        MutationReplayOutcome::Threw => format!("threw {}", call.text),
        MutationReplayOutcome::TimedOut => "timed out".to_owned(),
        MutationReplayOutcome::NotCallable => "not a function".to_owned(),
    };
    shorten(&text, MAX_REPLAY_TEXT_CHARS)
}

fn replay_verdict_line(replay: &MutationReplayOutput) -> String {
    let reason = replay.reason.as_deref().unwrap_or_default();
    match replay.verdict {
        MutationReplayVerdict::Witness => format!(
            "{}: each side gave the same result on each call, and the sides differ. A test with this input can kill the mutant.",
            "Witness".green().bold()
        ),
        MutationReplayVerdict::NoWitnessFound => {
            let mut chars = reason.chars();
            let detail = chars.next().map_or_else(
                || "No witness found".to_owned(),
                |first| first.to_uppercase().chain(chars).collect(),
            );
            format!("{detail}. Another input can still show a difference.")
        }
        MutationReplayVerdict::Unstable => format!(
            "{}: {reason}. A difference that does not repeat is not a witness.",
            "Unstable".yellow().bold()
        ),
        MutationReplayVerdict::Timeout => format!("{}: {reason}.", "Timeout".yellow().bold()),
        MutationReplayVerdict::NotCallable => format!("Not callable: {reason}."),
        MutationReplayVerdict::NotReplayable => format!("Not replayable: {reason}."),
    }
}

/// The replay section: the call, the results of each side side by side, the
/// verdict and the fixed values of the replay.
fn write_replay(out: &mut String, replay: &MutationReplayOutput) {
    let args: Vec<String> = replay.input.args.iter().map(ToString::to_string).collect();
    let call = format!(
        "{}({})",
        replay.export.as_deref().unwrap_or("?"),
        args.join(", ")
    );
    let _ = write!(out, "\nReplay  {}", shorten(&call, MAX_TEST_NAME_CHARS));
    if let Some(id) = &replay.input.input_id {
        let _ = write!(
            out,
            "  recorded input {id} ({} of the recorded inputs ran)",
            replay.inputs_checked
        );
    }
    out.push('\n');
    if !replay.calls.is_empty() {
        let cells = |side: MutationReplaySide| -> Vec<String> {
            replay
                .calls
                .iter()
                .filter(|call| call.side == side)
                .map(replay_cell)
                .collect()
        };
        let original = cells(MutationReplaySide::Original);
        let mutant = cells(MutationReplaySide::Mutant);
        let width = original
            .iter()
            .map(|cell| cell.chars().count())
            .chain(std::iter::once("original".len()))
            .max()
            .unwrap_or(0);
        let _ = writeln!(out, "  call  {:<width$}  mutant", "original");
        for (index, (left, right)) in original.iter().zip(&mutant).enumerate() {
            let _ = writeln!(out, "  {:<4}  {left:<width$}  {right}", index + 1);
        }
    }
    let _ = writeln!(out, "{}", replay_verdict_line(replay));
    let _ = writeln!(
        out,
        "Replay contract {}: the clock starts at {} ms and moves 1 ms at each read, Math.random seed {}, a new worker for each call, {} ms call limit.",
        replay.contract_version, replay.clock_ms, replay.seed, replay.call_timeout_ms
    );
}

#[cfg(test)]
#[path = "mutation_human_tests.rs"]
mod reason_order_tests;
