//! The mutation testing section of the CI surfaces.
//!
//! One pure renderer turns a [`MutationCiView`] into the markdown section of
//! the sticky comment, the review summary and the job summary, and into the
//! `mutation` row of the PR decision. No function here reads a file, the clock
//! or the environment, so the same view always gives the same bytes.
//!
//! A CI job writes the report after it ran project code, so each string in a
//! view is untrusted. Paths, function names, codes and the root go into code
//! spans with each line ending collapsed to a space. Messages go into a fenced
//! block that uses four backticks, and each run of three backticks in a message
//! becomes three single quotes, so no message can close the fence.

use std::fmt::Write as _;

use crate::codeclimate::codeclimate_fingerprint_hash;
use crate::gate_outcomes::{GateOutcome, GateStatus};
use crate::markdown_prose::markdown_code_span;
use crate::mutation::{
    MutantChange, MutationCompletion, MutationCompletionStatus, MutationIncompleteReason,
    MutationScopeKind, MutationStatusCounts, MutationSummary,
};
use crate::mutation_cache::MutationTestRunFactsOutput;
use crate::mutation_headline::{self, MutationHeadline};
use crate::mutation_test_run::test_run_reason;
use crate::pr_decision::{PrDecisionAnnotationLevel, PrDecisionConclusion, PrDecisionGate};

/// The maximum number of characters of a rendered mutation section. A longer
/// section keeps only the heading, the headline and the count table.
pub const MUTATION_SECTION_MAX_CHARS: usize = 6000;

/// The maximum number of items in the list of lines that no test reaches.
pub const MUTATION_NO_COVERAGE_ITEMS: usize = 10;

/// The maximum number of characters of an error message or a help text.
pub const MUTATION_MESSAGE_MAX_CHARS: usize = 1000;

/// Why the CI job did not run mutation testing.
///
/// The CI wiring selects the reason, and this module owns the text of each
/// reason. A run that a signal stopped is [`MutationCiState::Interrupted`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MutationNotRunReason {
    /// The event can run the code of a fork with the secrets of the base
    /// repository.
    EventRefused,
    /// The merge request comes from a fork, and the pipeline runs in the
    /// target project.
    ForkRefused,
    /// The changed scope needs a diff or a base ref, and the job has neither.
    NoChangeScope,
}

/// The state of the mutation run that a CI job renders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MutationCiState {
    /// The run wrote a report.
    Ran,
    /// `fallow mutation` exited with an error envelope.
    Failed {
        /// The exit code of `fallow mutation`.
        exit_code: i32,
        /// The error code of the envelope, for example `FALLOW_X`.
        code: String,
        /// The error message of the envelope.
        message: String,
        /// The help text of the envelope, when it has one.
        help: Option<String>,
    },
    /// The CI job did not run mutation testing.
    NotRun(MutationNotRunReason),
    /// A signal stopped the run before it wrote a report.
    Interrupted,
    /// The report has `kind: "mutation"`, but its content does not parse.
    Unreadable {
        /// Why the parse failed.
        reason: String,
    },
}

/// One source line that no test reaches.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct MutationCiLocation {
    /// The root-relative path, with forward slashes.
    pub file: String,
    /// The 1-based line.
    pub line: u32,
    /// The name of the enclosing function, when it has one.
    pub function: Option<String>,
}

/// The heading level of a rendered mutation section.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MutationHeading {
    /// `####`, under the `### Fallow <title>` heading of the sticky comment.
    /// The comment has the findings tables, so the text points at them.
    Comment,
    /// `####`, under the heading of a compact sticky comment, which has no
    /// findings tables, so the text points at no section.
    CompactComment,
    /// `####`, in the summary body of an inline review. The survived mutants
    /// are inline comments there, not table rows.
    Review,
    /// `##`, in the job summary. Only this heading prints the elapsed time
    /// and the cache hits, because a job summary belongs to one run.
    Summary,
}

/// The facts of a mutation run that the CI surfaces render.
#[derive(Debug, Clone, PartialEq)]
pub struct MutationCiView {
    /// The state of the run.
    pub state: MutationCiState,
    /// The scope of the run. `None` when the state has no report.
    pub scope: Option<MutationScopeKind>,
    /// The number of mutants for each status.
    pub counts: MutationStatusCounts,
    /// Timeouts that depend on the wall clock.
    pub clock_timeouts: usize,
    /// Kills from confirmed worker crashes.
    pub crashes: usize,
    /// The mutation score, a fraction from 0 to 1. `None` when no mutant was
    /// counted.
    pub score: Option<f64>,
    /// The share of mutants that a test reaches, a fraction from 0 to 1.
    /// `None` when no mutant is covered or unreached.
    pub coverage: Option<f64>,
    /// The completion of the run, when the report has one.
    pub completion: Option<MutationCompletion>,
    /// The `mutation-min-score` gate entry of the report, when a minimum
    /// applies.
    pub min_score_gate: Option<GateOutcome>,
    /// The `mutation-min-coverage` gate entry of the report, when a minimum
    /// applies.
    pub min_coverage_gate: Option<GateOutcome>,
    /// The `mutation-regression` gate entry of the report, when
    /// `--fail-on-regression` applies.
    pub regression_gate: Option<GateOutcome>,
    /// The lines that no test reaches, one item for each line. The renderer
    /// sorts the list and removes duplicates.
    pub no_coverage: Vec<MutationCiLocation>,
    /// The survived mutants that are not shown because their file changed
    /// after the run.
    pub stale_hidden: usize,
    /// The survived mutants that are not shown because the diff filter
    /// removed them: they are on lines that the change did not add.
    pub off_diff_hidden: usize,
    /// The survived mutants that are not shown because of the inline cap.
    pub inline_overflow: usize,
    /// The `--root` of the run, as the inspect command must spell it.
    pub root_flag: Option<String>,
    /// The duration of the run in milliseconds.
    pub elapsed_ms: Option<u64>,
    /// The number of mutants whose status came from the result cache.
    pub cache_hits: Option<usize>,
    /// The use of the dry-run facts of a test step that ran through
    /// `fallow mutation test-run`. `None` when no such test step wrote facts.
    pub test_run: Option<MutationTestRunFactsOutput>,
}

impl MutationCiView {
    /// A view in `state` with no counts, no score and no lists.
    #[must_use]
    pub fn new(state: MutationCiState) -> Self {
        Self {
            state,
            scope: None,
            counts: MutationStatusCounts::default(),
            clock_timeouts: 0,
            crashes: 0,
            score: None,
            coverage: None,
            completion: None,
            min_score_gate: None,
            min_coverage_gate: None,
            regression_gate: None,
            no_coverage: Vec::new(),
            stale_hidden: 0,
            off_diff_hidden: 0,
            inline_overflow: 0,
            root_flag: None,
            elapsed_ms: None,
            cache_hits: None,
            test_run: None,
        }
    }
}

/// A workflow annotation that states the run state: an error for a failed,
/// stopped or unreadable run, and a notice for a partial run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MutationRunNotice {
    /// `failure` for an error, `notice` for a partial run.
    pub level: PrDecisionAnnotationLevel,
    /// The annotation title.
    pub title: &'static str,
    /// The annotation message, as plain text. The caller escapes it.
    pub message: String,
}

/// Whether a complete run had no mutant in its scope and no mutation gate, so
/// a PR comment or review has nothing to say about it. The job summary and the
/// decision row still state the run.
#[must_use]
pub fn mutation_scope_was_empty(view: &MutationCiView) -> bool {
    matches!(view.state, MutationCiState::Ran)
        && view.counts.total == 0
        && !is_partial(view)
        && view.min_score_gate.is_none()
        && view.min_coverage_gate.is_none()
        && view.regression_gate.is_none()
}

/// Render the mutation section for `heading`.
///
/// A not-run, failed, stopped or unreadable state replaces everything after
/// the heading with the text of that state. A section longer than
/// [`MUTATION_SECTION_MAX_CHARS`] keeps the heading, the partial-run line, the
/// headline and the count table, followed by a note.
#[must_use]
pub fn render_mutation_section(view: &MutationCiView, heading: MutationHeading) -> String {
    let title = match heading {
        MutationHeading::Comment | MutationHeading::CompactComment | MutationHeading::Review => {
            "#### Mutation testing"
        }
        MutationHeading::Summary => "## Mutation testing",
    };
    let body = section_body(view, heading);
    let shown = if heading == MutationHeading::Summary {
        body.clone()
    } else {
        collapse_details(view, body.clone())
    };
    // The cap is measured on the open section, so the fold wrapper does not
    // push a section that fits over it.
    let open = join_paragraphs(title, &body.core, &body.extra);
    if open.chars().count() <= MUTATION_SECTION_MAX_CHARS {
        return join_paragraphs(title, &shown.core, &shown.extra);
    }
    // The shortened section keeps the count table in view: the details it
    // would fold are the part that the cap removed.
    join_paragraphs(title, &body.core, &[SHORTENED_SECTION_NOTE.to_owned()])
}

/// The `mutation` row of the PR decision, which follows the command row.
///
/// A complete run with no survivor and no uncovered mutant is `success`. A
/// partial run, a survivor or an uncovered mutant is `neutral`. A run that
/// the CI job did not start is `skipped`, and a failed, stopped or unreadable
/// run is `failure`. The row has no threshold: the `mutation-min-score` and
/// `mutation-min-coverage` rows carry the gates.
#[must_use]
pub fn mutation_decision_row(view: &MutationCiView) -> PrDecisionGate {
    let (status, observed) = decision_outcome(view);
    PrDecisionGate {
        id: DECISION_ROW_ID.to_owned(),
        label: TITLE.to_owned(),
        status,
        observed,
        threshold: None,
        scope: decision_scope(view.scope).to_owned(),
    }
}

/// The rule of a survived mutant finding.
pub const MUTATION_SURVIVED_RULE: &str = "fallow/mutation-survived";

/// The stable fingerprint of a survived mutant in CodeClimate and SARIF. It
/// has no line, so an edit above the mutant keeps the alert open.
#[must_use]
pub fn mutation_survivor_fingerprint(file: &str, operator: &str, mutant_id: &str) -> String {
    codeclimate_fingerprint_hash(&[MUTATION_SURVIVED_RULE, file, operator, mutant_id])
}

/// The plain-text description of a survived mutant, for the finding of the
/// rule `fallow/mutation-survived`.
///
/// For example ``Changing `>=` to `>` in `isAdult` made no test fail.
/// Mutant `9f3c2a1b`.`` The code values are code spans, as in the other
/// finding descriptions, so a Markdown surface shows an operator such as `<`
/// as code and not as escaped text. Each value becomes one line, and a long
/// value is cut.
#[must_use]
pub fn survived_description(
    operator: &str,
    change: Option<&MutantChange>,
    function: Option<&str>,
    mutant_id: &str,
) -> String {
    let token = |value: &str| single_line(value, TOKEN_MAX_CHARS);
    let code = |value: &str| markdown_code_span(&token(value));
    let action = match change.map(|change| (token(&change.from), token(&change.to))) {
        Some((from, to)) if !from.is_empty() && !to.is_empty() => {
            format!("Changing {} to {}", code(&from), code(&to))
        }
        Some((from, _)) if !from.is_empty() => format!("Removing {}", code(&from)),
        Some((_, to)) if !to.is_empty() => format!("Adding {}", code(&to)),
        _ => format!("A {} change", code(operator)),
    };
    let place = function
        .map(|name| single_line(name, INLINE_VALUE_MAX_CHARS))
        .filter(|name| !name.is_empty())
        .map_or_else(String::new, |name| {
            format!(" in {}", markdown_code_span(&name))
        });
    format!(
        "{action}{place} made no test fail. Mutant {}.",
        code(mutant_id)
    )
}

/// The workflow annotation that states the run state, when the state needs
/// one: an error for a failed, stopped or unreadable run, and a notice for a
/// partial run. The message is plain text, and the caller escapes it for the
/// workflow command.
#[must_use]
pub fn mutation_run_notice(view: &MutationCiView) -> Option<MutationRunNotice> {
    let (level, message) = match &view.state {
        MutationCiState::NotRun(_) => return None,
        MutationCiState::Ran => {
            let completion = view.completion.as_ref().filter(|_| is_partial(view))?;
            let reasons = completion
                .reasons
                .iter()
                .map(|reason| reason_text(*reason))
                .collect::<Vec<_>>()
                .join(", ");
            (
                PrDecisionAnnotationLevel::Notice,
                format!("Partial run: {reasons}. The annotations cover only the mutants that ran."),
            )
        }
        MutationCiState::Failed {
            exit_code,
            code,
            message,
            ..
        } => {
            let code = single_line(code, CODE_MAX_CHARS);
            let code = if code.is_empty() {
                String::new()
            } else {
                format!(", {code}")
            };
            let message = cap_chars(&normalize_block(message), MUTATION_MESSAGE_MAX_CHARS);
            (
                PrDecisionAnnotationLevel::Failure,
                format!("Mutation testing failed (exit code {exit_code}{code}): {message}"),
            )
        }
        MutationCiState::Interrupted => (
            PrDecisionAnnotationLevel::Failure,
            INTERRUPTED_TEXT.to_owned(),
        ),
        MutationCiState::Unreadable { .. } => (
            PrDecisionAnnotationLevel::Failure,
            format!("Fallow could not read the mutation report ({INVALID_REPORT_CODE})."),
        ),
    };
    Some(MutationRunNotice {
        level,
        title: TITLE,
        message,
    })
}

const TITLE: &str = "Mutation testing";
const DECISION_ROW_ID: &str = "mutation";
const REPORT_FILE: &str = "fallow-mutation.json";
const INVALID_REPORT_CODE: &str = "FALLOW_MUTATION_REPORT_INVALID";
const SHORTENED_SUFFIX: &str = " ... (shortened)";
const CUT_SUFFIX: &str = "...";
const SHORTENED_SECTION_NOTE: &str =
    "The mutation section is shortened. The fallow-mutation.json file of this job has all results.";
const INTERRUPTED_TEXT: &str =
    "Mutation testing stopped. A signal stopped the run, and the run wrote no report.";
const FENCE: &str = "````";
const THREE_BACKTICKS: &str = "```";
const THREE_QUOTES: &str = "'''";
/// A path or a function name longer than this is cut. The section cap still
/// applies to the sum.
const INLINE_VALUE_MAX_CHARS: usize = 512;
/// An operator, a change token or a mutant id longer than this is cut.
const TOKEN_MAX_CHARS: usize = 128;
const CODE_MAX_CHARS: usize = 80;
/// Added before the floor, so that a percent such as `28.999999999999996`
/// from `0.29 * 100` shows as `29.0` and not as `28.9`.
const FLOOR_EPSILON: f64 = 1e-9;
const PERCENT: f64 = 100.0;
const TENTHS: f64 = 10.0;
const MILLIS_PER_SECOND: u64 = 1000;
const SECONDS_PER_MINUTE: u64 = 60;
const SECONDS_PER_HOUR: u64 = 3600;

/// The paragraphs of a section. `core` survives the section cap, and `extra`
/// does not.
#[derive(Clone)]
struct SectionBody {
    core: Vec<String>,
    extra: Vec<String>,
}

/// The PR comment and the review show the partial-run line and the headline,
/// and fold the count table and the other paragraphs into one `<details>`
/// block, so the section is two lines until a reader opens it. The job
/// summary keeps every paragraph open.
fn collapse_details(view: &MutationCiView, mut body: SectionBody) -> SectionBody {
    if !matches!(view.state, MutationCiState::Ran) {
        return body;
    }
    let mut hidden = Vec::new();
    if view.counts.total > 0 && body.core.len() > 1 {
        hidden.extend(body.core.pop());
    }
    hidden.append(&mut body.extra);
    if hidden.is_empty() {
        return body;
    }
    body.extra = vec![format!(
        "<details>\n<summary>Counts and details</summary>\n\n{}\n\n</details>",
        hidden.join("\n\n")
    )];
    body
}

fn join_paragraphs(title: &str, core: &[String], extra: &[String]) -> String {
    std::iter::once(title)
        .chain(core.iter().map(String::as_str))
        .chain(extra.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn section_body(view: &MutationCiView, heading: MutationHeading) -> SectionBody {
    let only = |text: String| SectionBody {
        core: vec![text],
        extra: Vec::new(),
    };
    match &view.state {
        MutationCiState::Ran => ran_body(view, heading),
        MutationCiState::NotRun(reason) => only(not_run_text(*reason).to_owned()),
        MutationCiState::Interrupted => only(
            "**Mutation testing stopped.** A signal stopped the run, and the run wrote no report."
                .to_owned(),
        ),
        MutationCiState::Unreadable { reason } => SectionBody {
            core: vec![format!(
                "**Fallow could not read the mutation report** ({}).",
                markdown_code_span(INVALID_REPORT_CODE)
            )],
            extra: text_block(reason).into_iter().collect(),
        },
        MutationCiState::Failed {
            exit_code,
            code,
            message,
            help,
        } => {
            let code = single_line(code, CODE_MAX_CHARS);
            let code = if code.is_empty() {
                String::new()
            } else {
                format!(", {}", markdown_code_span(&code))
            };
            SectionBody {
                core: vec![format!(
                    "**Mutation testing failed** (exit code {exit_code}{code})."
                )],
                extra: text_block(message)
                    .into_iter()
                    .chain(help.as_deref().and_then(text_block))
                    .collect(),
            }
        }
    }
}

const fn not_run_text(reason: MutationNotRunReason) -> &'static str {
    match reason {
        MutationNotRunReason::EventRefused => {
            "**Mutation testing did not run.** This event can run the code of a fork with the secrets of the base repository. Mutation testing runs only for the pull_request, push, schedule, workflow_dispatch and merge_group events."
        }
        MutationNotRunReason::ForkRefused => {
            "**Mutation testing did not run.** The merge request comes from a fork, and the pipeline runs in the target project."
        }
        MutationNotRunReason::NoChangeScope => {
            "**Mutation testing did not run.** The changed scope needs a pull request diff or a base ref, and this job has neither. Run the job in a pull request, set a base ref, or use the all scope."
        }
    }
}

fn ran_body(view: &MutationCiView, heading: MutationHeading) -> SectionBody {
    let mut core = Vec::new();
    if let Some(line) = partial_line(view) {
        core.push(line);
    }
    core.push(headline(view));
    if view.counts.total > 0 {
        core.push(count_table(view));
    }
    let facts = match heading {
        MutationHeading::Comment | MutationHeading::CompactComment | MutationHeading::Review => {
            None
        }
        MutationHeading::Summary => run_facts_line(view),
    };
    let test_run = match heading {
        MutationHeading::Summary => view.test_run.as_ref().map(test_run_line),
        _ => None,
    };
    let extra = [
        scope_line(view.scope).map(str::to_owned),
        facts,
        test_run,
        survivor_explanation(view, heading),
        hidden_line(
            view.stale_hidden,
            "survived mutant is not shown because its file changed after the run.",
            "survived mutants are not shown because their file changed after the run.",
        ),
        hidden_line(
            view.off_diff_hidden,
            "survived mutant is on a line that this change did not add, so it has no finding.",
            "survived mutants are on lines that this change did not add, so they have no finding.",
        ),
        hidden_line(
            view.inline_overflow,
            "more survived mutant is not shown inline. The fallow-mutation.json file of this job lists it.",
            "more survived mutants are not shown inline. The fallow-mutation.json file of this job lists them.",
        ),
        no_coverage_details(&view.no_coverage),
        inspect_line(view),
    ]
    .into_iter()
    .flatten()
    .collect();
    SectionBody { core, extra }
}

fn is_partial(view: &MutationCiView) -> bool {
    view.completion
        .as_ref()
        .is_some_and(|completion| completion.status == MutationCompletionStatus::Partial)
}

fn partial_line(view: &MutationCiView) -> Option<String> {
    let completion = view.completion.as_ref().filter(|_| is_partial(view))?;
    let reasons = completion
        .reasons
        .iter()
        .map(|reason| reason_text(*reason))
        .collect::<Vec<_>>()
        .join(", ");
    let mut line = if reasons.is_empty() {
        "**Partial run.** The counts cover only the mutants that ran.".to_owned()
    } else {
        format!("**Partial run:** {reasons}. The counts cover only the mutants that ran.")
    };
    if completion
        .reasons
        .contains(&MutationIncompleteReason::TimeBudget)
    {
        line.push_str(" The next run with the same budget continues from the result cache.");
    }
    if completion
        .reasons
        .contains(&MutationIncompleteReason::Interrupted)
    {
        line.push_str(" `--resume` continues the run from its journal.");
    }
    Some(line)
}

/// Why a run is partial, in words. The match is exhaustive, so a new reason
/// does not compile until it has a text here.
const fn reason_text(reason: MutationIncompleteReason) -> &'static str {
    match reason {
        MutationIncompleteReason::RuntimeError => "some mutants stopped with a runtime error",
        MutationIncompleteReason::MutantLimit => "the run reached the mutant limit",
        MutationIncompleteReason::SampledOut => "the run tested a sample of the mutants",
        MutationIncompleteReason::TimeBudget => "the run reached its time budget",
        MutationIncompleteReason::MutantTimeCap => {
            "some mutants need more test time than the mutant time cap"
        }
        MutationIncompleteReason::SkippedFiles => "the run skipped some files",
        MutationIncompleteReason::UnloadedFiles => "the test runner did not load some files",
        MutationIncompleteReason::TestFilesNotDiscovered => "the run found no test files",
        MutationIncompleteReason::BaselineFailure => "the tests failed before any change",
        MutationIncompleteReason::WorktreeChanged => "files changed during the run",
        MutationIncompleteReason::TypecheckFailed => "the type check failed",
        MutationIncompleteReason::WorktreeUnchecked => "the run could not check the worktree",
        MutationIncompleteReason::Interrupted => "a signal stopped the run",
    }
}

fn single_gate_fail_headline(
    title: &str,
    noun: &str,
    observed: Option<f64>,
    minimum: Option<f64>,
) -> String {
    match (observed, minimum) {
        (Some(observed), Some(minimum)) => {
            let (obs_text, min_text) = format_gate_pair(observed, minimum);
            format!(
                "**{title} below the minimum.** The {noun} is {obs_text}, and the minimum is {min_text}."
            )
        }
        (None, Some(minimum)) => {
            format!(
                "**{title} below the minimum.** The minimum is {}.",
                minimum_percent(minimum)
            )
        }
        (_, None) => format!("**{title} below the minimum.**"),
    }
}

fn gate_fail_clause(noun: &str, observed: Option<f64>, minimum: Option<f64>) -> Option<String> {
    match (observed, minimum) {
        (Some(observed), Some(minimum)) => {
            let (obs_text, min_text) = format_gate_pair(observed, minimum);
            Some(format!("{noun} is {obs_text} (minimum {min_text})"))
        }
        (None, Some(minimum)) => Some(format!("minimum {noun} is {}", minimum_percent(minimum))),
        _ => None,
    }
}

fn failed_gate_headline(view: &MutationCiView) -> Option<String> {
    let score_fail = view
        .min_score_gate
        .as_ref()
        .filter(|gate| gate.status == GateStatus::Fail);
    let coverage_fail = view
        .min_coverage_gate
        .as_ref()
        .filter(|gate| gate.status == GateStatus::Fail);
    let score_min = score_fail.and_then(|gate| gate.threshold);
    let coverage_min = coverage_fail.and_then(|gate| gate.threshold);
    match (score_fail, coverage_fail) {
        (Some(score_gate), Some(coverage_gate)) => {
            let score_obs = score_gate
                .observed
                .or_else(|| view.score.map(|score| score * PERCENT));
            let coverage_obs = coverage_gate
                .observed
                .or_else(|| view.coverage.map(|coverage| coverage * PERCENT));
            let score_part = gate_fail_clause("score", score_obs, score_min);
            let coverage_part = gate_fail_clause("coverage", coverage_obs, coverage_min);
            Some(match (score_part, coverage_part) {
                (Some(score_part), Some(coverage_part)) => format!(
                    "**Score and coverage below the minimums.** The {score_part}, and the {coverage_part}."
                ),
                (Some(part), None) | (None, Some(part)) => {
                    format!("**Score and coverage below the minimums.** The {part}.")
                }
                (None, None) => "**Score and coverage below the minimums.**".to_owned(),
            })
        }
        (Some(score_gate), None) => {
            let observed = score_gate
                .observed
                .or_else(|| view.score.map(|score| score * PERCENT));
            Some(single_gate_fail_headline(
                "Score", "score", observed, score_min,
            ))
        }
        (None, Some(coverage_gate)) => {
            let observed = coverage_gate
                .observed
                .or_else(|| view.coverage.map(|coverage| coverage * PERCENT));
            Some(single_gate_fail_headline(
                "Coverage",
                "coverage",
                observed,
                coverage_min,
            ))
        }
        (None, None) => None,
    }
}

/// The headline of a failed `mutation-regression` gate.
fn regression_headline(view: &MutationCiView) -> Option<String> {
    let gate = view
        .regression_gate
        .as_ref()
        .filter(|gate| gate.status == GateStatus::Fail)?;
    let lost = match gate.observed {
        Some(1.0) => "1 mutant".to_owned(),
        Some(observed) => format!("{observed} mutants"),
        None => "a mutant".to_owned(),
    };
    Some(format!(
        "**Lost mutant detection.** This run no longer detects {lost} of the compared report."
    ))
}

/// The headline, and the reason why the score gate compared another score than
/// the table shows.
fn headline(view: &MutationCiView) -> String {
    let result = result_headline(view);
    match view
        .min_score_gate
        .as_ref()
        .and_then(|gate| gate.observed_adjustment)
    {
        Some(adjustment) => format!(
            "{result} For the minimum score, {}.",
            crate::gate_adjustment_text(adjustment)
        ),
        None => result,
    }
}

fn result_headline(view: &MutationCiView) -> String {
    match (failed_gate_headline(view), regression_headline(view)) {
        (Some(minimums), Some(regression)) => return format!("{minimums} {regression}"),
        (Some(failed), None) | (None, Some(failed)) => return failed,
        (None, None) => {}
    }
    if view.counts.total == 0 {
        return "The scope has no mutant.".to_owned();
    }
    let detected = view.counts.killed.saturating_add(view.counts.timeout);
    if view.score.is_none() && (detected > 0 || view.counts.not_killed_by_target > 0) {
        // Only the target-first mode of `--kill-matrix-for` reports tested
        // mutants with no score.
        let missed = view.counts.not_killed_by_target;
        return format!(
            "**The target-first kill matrix has no score.** {} {} not killed by a target; pass `--kill-matrix-full` to score each mutant.",
            count_noun(missed, "mutant", "mutants"),
            if missed == 1 { "was" } else { "were" }
        );
    }
    let summary = MutationSummary {
        counts: view.counts,
        score: view.score,
        coverage: view.coverage,
        clock_timeouts: view.clock_timeouts,
        crashes: view.crashes,
        ..MutationSummary::default()
    };
    let outcome = mutation_headline::headline(&summary.counts, &summary);
    let result = outcome.text(&summary.counts);
    match outcome {
        MutationHeadline::NothingCounted {
            score_gate_skipped,
            coverage_gate_skipped,
        } => {
            let skipped = |gate: &GateOutcome| gate.status == GateStatus::Skipped;
            let gates = match (
                score_gate_skipped && view.min_score_gate.as_ref().is_some_and(skipped),
                coverage_gate_skipped && view.min_coverage_gate.as_ref().is_some_and(skipped),
            ) {
                (true, true) => " The score and coverage gates were skipped.",
                (true, false) => " The score gate was skipped.",
                (false, true) => " The coverage gate was skipped.",
                (false, false) => "",
            };
            format!("**{result}**{gates}")
        }
        MutationHeadline::Survivors { .. } => {
            let Some(score) = view.score else {
                return result;
            };
            match view.min_score_gate.as_ref().and_then(|gate| gate.threshold) {
                Some(minimum) => {
                    let (score_text, min_text) = format_gate_pair(score * PERCENT, minimum);
                    format!("**{result}** Score {score_text} (minimum {min_text}).")
                }
                None => format!("**{result}** Score {}.", score_percent(score)),
            }
        }
        MutationHeadline::Unsettled { .. } | MutationHeadline::AllDetected { .. } => result,
    }
}

fn count_table(view: &MutationCiView) -> String {
    let counts = &view.counts;
    // The counts come from a file that test code can write, so the sums saturate.
    let not_measured = counts
        .pending
        .saturating_add(counts.runtime_error)
        .saturating_add(counts.flaky)
        .saturating_add(counts.compile_error)
        .saturating_add(counts.not_killed_by_target);
    let score = view.score.map_or_else(|| "-".to_owned(), score_percent);
    let mut headers = String::new();
    let mut separators = String::new();
    let mut values = String::new();
    let mut column = |label: &str, value: String| {
        let _ = write!(headers, "| {label} ");
        separators.push_str("| --: ");
        let _ = write!(values, "| {value} ");
    };
    column("Killed", counts.killed.to_string());
    if counts.timeout > 0 {
        let mut timed_out = counts.timeout.to_string();
        if view.clock_timeouts > 0 {
            let _ = write!(timed_out, " ({} by the clock)", view.clock_timeouts);
        }
        column("Timed out", timed_out);
    }
    column("Survived", counts.survived.to_string());
    column("No coverage", counts.no_coverage.to_string());
    if not_measured > 0 {
        column("Not measured", not_measured.to_string());
    }
    column("Score", score);
    format!("{headers}|\n{separators}|\n{values}|")
}

const fn scope_line(scope: Option<MutationScopeKind>) -> Option<&'static str> {
    match scope {
        // The changed lines are the default scope of a pull request, so the
        // section states only a scope that a reader would not expect.
        Some(MutationScopeKind::Changed) | None => None,
        Some(MutationScopeKind::All) => Some("Scope: all files."),
        Some(MutationScopeKind::Paths) => Some("Scope: the selected paths."),
    }
}

fn run_facts_line(view: &MutationCiView) -> Option<String> {
    let elapsed = view
        .elapsed_ms
        .map(|ms| format!("The run took {}.", duration_text(ms)));
    let cache = view.cache_hits.filter(|hits| *hits > 0).map(|hits| {
        if hits == 1 {
            "1 result came from the cache.".to_owned()
        } else {
            format!("{hits} results came from the cache.")
        }
    });
    let parts: Vec<String> = elapsed.into_iter().chain(cache).collect();
    (!parts.is_empty()).then(|| parts.join(" "))
}

/// The `Test run:` line of the job summary. The reasons come from the
/// report file, so each one is a code span, and only a known reason adds its
/// hint.
fn test_run_line(test_run: &MutationTestRunFactsOutput) -> String {
    if let Some(reason) = &test_run.refused {
        let mut line = format!(
            "Test run: the facts of the test step were not used ({}), so the run did its own dry run.",
            inline_code(reason)
        );
        if let Some(known) = test_run_reason(reason) {
            let _ = write!(line, " Hint: {}; {}.", known.cause, known.action);
        }
        return line;
    }
    let files = test_run.used.saturating_add(test_run.fell_back);
    let mut line = format!(
        "Test run: {} of {} took their dry-run facts from the test step.",
        test_run.used,
        count_noun(files, "test file", "test files"),
    );
    if let Some((reason, count)) = test_run
        .fallback_reasons
        .iter()
        .max_by_key(|(reason, count)| (**count, std::cmp::Reverse(reason.as_str())))
    {
        let _ = write!(
            line,
            " Most common fallback: {} ({count}).",
            inline_code(reason)
        );
    }
    line
}

fn duration_text(ms: u64) -> String {
    let seconds = ms / MILLIS_PER_SECOND;
    if seconds == 0 {
        return "less than 1s".to_owned();
    }
    let hours = seconds / SECONDS_PER_HOUR;
    let minutes = seconds % SECONDS_PER_HOUR / SECONDS_PER_MINUTE;
    let rest = seconds % SECONDS_PER_MINUTE;
    if hours > 0 {
        format!("{hours}h {minutes}m {rest}s")
    } else if minutes > 0 {
        format!("{minutes}m {rest}s")
    } else {
        format!("{rest}s")
    }
}

fn survivor_explanation(view: &MutationCiView, heading: MutationHeading) -> Option<String> {
    const FIRST: &str = "A survived mutant is a code change that no test detects.";
    const LAST: &str = "Add a test that fails on the change.";
    if view.counts.survived == 0 {
        return None;
    }
    let lines = if view.scope == Some(MutationScopeKind::Changed) {
        " on the changed lines"
    } else {
        ""
    };
    // Point at the findings only when this render shows at least one. A
    // survivor in a changed file or off the diff has no finding.
    let shown = view
        .counts
        .survived
        .saturating_sub(view.stale_hidden.saturating_add(view.off_diff_hidden));
    if shown == 0 {
        return Some(format!("{FIRST} {LAST}"));
    }
    // The job summary has no findings, so only the comment and the review
    // point at the place where the survived mutants are.
    Some(match heading {
        MutationHeading::Summary | MutationHeading::CompactComment => format!("{FIRST} {LAST}"),
        MutationHeading::Comment => {
            format!("{FIRST} The **Tests** section above lists the survived mutants{lines}. {LAST}")
        }
        MutationHeading::Review => {
            format!("{FIRST} The inline comments show the survived mutants{lines}. {LAST}")
        }
    })
}

fn hidden_line(count: usize, singular: &str, plural: &str) -> Option<String> {
    match count {
        0 => None,
        1 => Some(format!("1 {singular}")),
        _ => Some(format!("{count} {plural}")),
    }
}

fn no_coverage_details(locations: &[MutationCiLocation]) -> Option<String> {
    if locations.is_empty() {
        return None;
    }
    let mut sorted = locations.to_vec();
    sorted.sort();
    sorted.dedup();
    let total = sorted.len();
    let count = if total > MUTATION_NO_COVERAGE_ITEMS {
        format!("{total} lines, the first {MUTATION_NO_COVERAGE_ITEMS} shown")
    } else {
        count_noun(total, "line", "lines")
    };
    let items = sorted
        .iter()
        .take(MUTATION_NO_COVERAGE_ITEMS)
        .map(location_item)
        .collect::<Vec<_>>()
        .join("\n");
    Some(format!(
        "<details>\n<summary>No test reaches these lines ({count})</summary>\n\n{items}\n\n</details>"
    ))
}

fn location_item(location: &MutationCiLocation) -> String {
    let place = inline_code(&format!("{}:{}", location.file, location.line));
    let function = location
        .function
        .as_deref()
        .map(|name| single_line(name, INLINE_VALUE_MAX_CHARS))
        .filter(|name| !name.is_empty());
    match function {
        Some(name) => format!("- {place}, function {}", markdown_code_span(&name)),
        None => format!("- {place}"),
    }
}

fn inspect_line(view: &MutationCiView) -> Option<String> {
    if view.counts.survived.saturating_add(view.counts.no_coverage) == 0 {
        return None;
    }
    let mut command = format!("fallow mutation inspect <mutant-id> --report {REPORT_FILE}");
    let root = view
        .root_flag
        .as_deref()
        .map(|root| single_line(root, INLINE_VALUE_MAX_CHARS))
        .filter(|root| !root.is_empty() && root != ".");
    if let Some(root) = root.as_deref().and_then(crate::shell_word) {
        command.push_str(" --root ");
        command.push_str(&root);
    }
    Some(format!(
        "To inspect a mutant, run {} with the report that this job writes. After a local run, omit \
         {} to inspect the latest run.",
        markdown_code_span(&command),
        markdown_code_span("--report")
    ))
}

fn decision_outcome(view: &MutationCiView) -> (PrDecisionConclusion, String) {
    let counts = &view.counts;
    match &view.state {
        MutationCiState::NotRun(_) => (PrDecisionConclusion::Skipped, "not run".to_owned()),
        MutationCiState::Failed { .. }
        | MutationCiState::Interrupted
        | MutationCiState::Unreadable { .. } => {
            (PrDecisionConclusion::Failure, "failed".to_owned())
        }
        MutationCiState::Ran if is_partial(view) => (
            PrDecisionConclusion::Neutral,
            format!(
                "partial: {} of {} mutants ran",
                counts.executed(),
                counts.total
            ),
        ),
        MutationCiState::Ran if counts.total == 0 => {
            (PrDecisionConclusion::Success, "no mutant".to_owned())
        }
        MutationCiState::Ran => {
            let score = view.score.map_or_else(
                || "no score".to_owned(),
                |score| format!("{} score", score_percent(score)),
            );
            if counts.survived > 0 {
                (
                    PrDecisionConclusion::Neutral,
                    format!("{score}, {} survived", counts.survived),
                )
            } else if counts.no_coverage > 0 {
                (
                    PrDecisionConclusion::Neutral,
                    format!("{score}, {} not covered", counts.no_coverage),
                )
            } else {
                (PrDecisionConclusion::Success, score)
            }
        }
    }
}

const fn decision_scope(scope: Option<MutationScopeKind>) -> &'static str {
    match scope {
        Some(MutationScopeKind::Changed) => "changed lines",
        Some(MutationScopeKind::All) => "all files",
        Some(MutationScopeKind::Paths) => "selected paths",
        None => "-",
    }
}

fn count_noun(count: usize, singular: &str, plural: &str) -> String {
    if count == 1 {
        format!("1 {singular}")
    } else {
        format!("{count} {plural}")
    }
}

/// A score fraction as a percent with one decimal.
fn score_percent(score: f64) -> String {
    percent_floor(score * PERCENT)
}

/// A percent with one decimal, rounded down, so that a score just below the
/// minimum never shows as equal to it.
fn percent_floor(percent: f64) -> String {
    let floored = percent.mul_add(TENTHS, FLOOR_EPSILON).floor() / TENTHS;
    format!("{floored:.1}%")
}

/// A configured minimum with at most two decimals and no trailing zero.
fn minimum_percent(percent: f64) -> String {
    trimmed_percent(percent, 2)
}

fn trimmed_percent(percent: f64, decimals: usize) -> String {
    let value = if percent == 0.0 { 0.0 } else { percent };
    let text = format!("{value:.decimals$}");
    let trimmed = text.trim_end_matches('0').trim_end_matches('.');
    let trimmed = if trimmed == "-0" { "0" } else { trimmed };
    format!("{trimmed}%")
}

/// Formats `(observed, minimum)` as percentages while preserving their numeric
/// ordering, increasing precision when rounding would flip or collapse it.
fn format_gate_pair(observed: f64, minimum: f64) -> (String, String) {
    let default_obs = percent_floor(observed);
    let default_min = minimum_percent(minimum);
    let Some(actual) = observed.partial_cmp(&minimum) else {
        return (default_obs, default_min);
    };
    let preserves = |obs_text: &str, min_text: &str| {
        let obs_num = obs_text
            .strip_suffix('%')
            .and_then(|s| s.parse::<f64>().ok());
        let min_num = min_text
            .strip_suffix('%')
            .and_then(|s| s.parse::<f64>().ok());
        matches!((obs_num, min_num), (Some(o), Some(m)) if o.partial_cmp(&m) == Some(actual))
    };
    if preserves(&default_obs, &default_min) {
        return (default_obs, default_min);
    }
    for decimals in 2..=15 {
        let obs_text = trimmed_percent(observed, decimals);
        let min_text = trimmed_percent(minimum, decimals);
        if preserves(&obs_text, &min_text) {
            return (obs_text, min_text);
        }
    }
    (format!("{observed}%"), format!("{minimum}%"))
}

/// A code span around an untrusted value on one line.
fn inline_code(value: &str) -> String {
    markdown_code_span(&single_line(value, INLINE_VALUE_MAX_CHARS))
}

/// An untrusted value on one line: each line ending and each other control
/// character becomes one space, and a value longer than `max` is cut.
fn single_line(value: &str, max: usize) -> String {
    let flat: String = value
        .replace("\r\n", " ")
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let flat = flat.trim();
    if flat.chars().count() <= max {
        return flat.to_owned();
    }
    let mut cut: String = flat.chars().take(max).collect();
    cut.push_str(CUT_SUFFIX);
    cut
}

/// An untrusted text with `\n` line endings, and no other control character
/// than a tab.
fn normalize_block(value: &str) -> String {
    value
        .replace("\r\n", "\n")
        .chars()
        .map(|ch| match ch {
            '\r' => '\n',
            '\n' | '\t' => ch,
            _ if ch.is_control() => ' ',
            _ => ch,
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

/// Cut `value` to `max` characters and mark the cut.
fn cap_chars(value: &str, max: usize) -> String {
    if value.chars().count() <= max {
        return value.to_owned();
    }
    let mut cut: String = value.chars().take(max).collect();
    cut.push_str(SHORTENED_SUFFIX);
    cut
}

/// A fenced text block around an untrusted text, or `None` for an empty text.
/// Each run of three backticks becomes three single quotes, so the longest
/// backtick run left is two, and the four-backtick fence cannot close early.
fn text_block(value: &str) -> Option<String> {
    let text = normalize_block(value).replace(THREE_BACKTICKS, THREE_QUOTES);
    if text.is_empty() {
        return None;
    }
    let text = cap_chars(&text, MUTATION_MESSAGE_MAX_CHARS);
    Some(format!("{FENCE}text\n{text}\n{FENCE}"))
}

#[cfg(test)]
#[path = "mutation_ci_tests.rs"]
mod tests;
