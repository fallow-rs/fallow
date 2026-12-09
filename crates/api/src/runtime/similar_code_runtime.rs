//! The runtime check of `fallow similar-code review --check-runtime`.
//!
//! A verdict with `behaviorally_equivalent: true` claims that two functions
//! behave the same. The check calls both functions with the recorded inputs
//! of each function and compares the results. Two stable results that
//! differ are a contradiction. The check never judges which function is
//! right, and equal results are no proof of equivalence.
//!
//! The check uses the replay request of the runner companion (replay
//! contract 1) with no active mutant, so both sides of one request call the
//! same function. It runs only on inputs that a `fallow mutation
//! --record-args values` run recorded.

use std::path::Path;
use std::time::Duration;

use fallow_engine::mutation::{SourceKind, export_containing};
use fallow_engine::source::similar_code::{
    ExtractedSimilarCodeFunction, SimilarCodeExtractionLimits, SimilarCodeFunctionKind,
};
use fallow_output::{
    MutationReplayVerdict, SimilarCodeLocation, SimilarCodeReviewOutput,
    SimilarCodeReviewedCandidate, SimilarCodeRuntimeCheck, SimilarCodeRuntimeCheckParameters,
    SimilarCodeRuntimeCheckStatus, SimilarCodeRuntimeSide,
};

use super::mutation::{Planned, guard_cache_dir, millis, plan_for};
use super::mutation_replay::{REPLAY_CLOCK_MS, REPLAY_SEED, start_replay_companion};
use super::similar_code::{hex, read_inspect_source};
use crate::AnalysisOptions;
use crate::mutation::protocol::{LinkFault, ReplayCall, ReplayRequest, Request, Response};
use crate::mutation::recorded_args::{self, StoredInput};
use crate::mutation::replay::{canonical, check_calls, output_outcome, verdict};
use crate::mutation::run_dir::RunFile;
use crate::mutation::transport::CompanionLink;
use crate::mutation::{MutationRunOptions, MutationRunScope, RecordArgsMode};

/// The calls of each side of one replay request. Both sides call the same
/// function, so each function runs `2 * CALLS_PER_SIDE` times for one input.
const CALLS_PER_SIDE: u32 = 2;
/// The time limit of one call.
const CALL_TIMEOUT: Duration = Duration::from_secs(5);
/// The most recorded inputs of each function that the check runs.
const MAX_INPUTS_PER_FUNCTION: usize = 3;
/// The most equivalence claims that one review checks, in candidate order.
const MAX_CANDIDATES: usize = 20;
/// The mutant id of each replay request. No file of the run directory holds
/// a mutant, so this id activates nothing.
const NO_MUTANT: &str = "similar-code-runtime-check";
/// The time of the worker start and the module load of one call, on top of
/// its call timeout.
const CALL_MARGIN: Duration = Duration::from_secs(20);
/// The time of one replay request outside its calls.
const REQUEST_MARGIN: Duration = Duration::from_secs(30);

/// The clock and the seed of one replay request.
#[derive(Debug, Clone, Copy)]
struct Fixed {
    clock_ms: i64,
    seed: i64,
}

/// The clock and the seed of the first request of each input.
const FIRST: Fixed = Fixed {
    clock_ms: REPLAY_CLOCK_MS,
    seed: REPLAY_SEED,
};
/// The clock and the seed of the request that confirms a contradiction: one
/// day later, and the next seed. A result that reads the clock or
/// `Math.random`, also through a value that the load of its module drew
/// first, changes here, so it cannot give a contradiction.
const CONFIRMATION: Fixed = Fixed {
    clock_ms: REPLAY_CLOCK_MS + 86_400_000,
    seed: REPLAY_SEED + 1,
};

/// The fixed values of the check.
pub(super) fn parameters() -> SimilarCodeRuntimeCheckParameters {
    SimilarCodeRuntimeCheckParameters {
        calls_per_function: 2 * CALLS_PER_SIDE,
        call_timeout_ms: millis(CALL_TIMEOUT),
        clock_ms: FIRST.clock_ms,
        seed: FIRST.seed,
        confirmation_clock_ms: CONFIRMATION.clock_ms,
        confirmation_seed: CONFIRMATION.seed,
        max_inputs_per_function: u32::try_from(MAX_INPUTS_PER_FUNCTION).unwrap_or(u32::MAX),
        max_candidates: u32::try_from(MAX_CANDIDATES).unwrap_or(u32::MAX),
    }
}

/// One function of a claim, ready to call.
struct Side {
    file: String,
    source: String,
    export: String,
    param_count: u32,
    inputs: Vec<StoredInput>,
}

/// The two functions of a claim and the inputs that run on both.
struct Pair {
    left: Side,
    right: Side,
    inputs: Vec<StoredInput>,
}

/// The stable result of one function for one input.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Stable {
    side: SimilarCodeRuntimeSide,
    key: String,
}

/// The result of one function for one input.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Called {
    Stable(Stable),
    Unstable,
    TimedOut,
    NotCallable,
    /// The function did not run: its module did not load, or the replay
    /// process ended. The text says why.
    NotRun(String),
}

/// Runs the runtime check of each candidate whose verdict claims
/// `behaviorally_equivalent: true`, and sets its `runtime_check`. The
/// verdicts, the outcomes and the exit code of the review do not change. A
/// claim that cannot run, also because the runner or the companion does not
/// start, gets `not-checked` with the reason.
///
/// It runs project code: the module of each function and each module that
/// it imports. Each call runs in a fresh worker with a fixed clock and a
/// fixed seed of `Math.random`.
pub fn check_similar_code_review_runtime(
    review: &mut SimilarCodeReviewOutput,
    analysis: &AnalysisOptions,
) {
    review.runtime_check = Some(parameters());
    check_candidates(&mut review.candidates, analysis);
}

/// Sets the `runtime_check` of each candidate whose verdict claims
/// equivalence.
fn check_candidates(candidates: &mut [SimilarCodeReviewedCandidate], analysis: &AnalysisOptions) {
    let claims: Vec<usize> = candidates
        .iter()
        .enumerate()
        .filter(|(_, reviewed)| claims_equivalence(reviewed))
        .map(|(index, _)| index)
        .collect();
    if claims.is_empty() {
        return;
    }
    for &index in claims.iter().skip(MAX_CANDIDATES) {
        candidates[index].runtime_check = Some(not_checked(format!(
            "the review checks the first {MAX_CANDIDATES} equivalence claims only"
        )));
    }
    let checked = &claims[..claims.len().min(MAX_CANDIDATES)];
    let mut files: Vec<String> = checked
        .iter()
        .flat_map(|&index| {
            let candidate = &candidates[index].candidate;
            [candidate.left.path.clone(), candidate.right.path.clone()]
        })
        .collect();
    files.sort();
    files.dedup();
    let run_options = MutationRunOptions {
        analysis: analysis.clone(),
        scope: MutationRunScope::Paths(files.iter().map(Into::into).collect()),
        allow_dirty: true,
        ..MutationRunOptions::default()
    };
    let planned = match plan_for(&run_options, guard_cache_dir) {
        Ok(planned) => planned,
        Err(error) => {
            let reason = format!("the test runner cannot run: {}", error.message);
            for &index in checked {
                candidates[index].runtime_check = Some(not_checked(reason.clone()));
            }
            return;
        }
    };
    let root = planned.resolved.root();
    let prepared: Vec<(usize, Result<Pair, String>)> = checked
        .iter()
        .map(|&index| {
            let candidate = &candidates[index].candidate;
            (
                index,
                prepare(root, &planned.cache_dir, &candidate.left, &candidate.right),
            )
        })
        .collect();
    let mut checker = Checker::new(&planned, &prepared);
    for (index, pair) in &prepared {
        let check = match pair {
            Ok(pair) => checker.run(pair),
            Err(reason) => not_checked(reason.clone()),
        };
        candidates[*index].runtime_check = Some(check);
    }
    checker.shutdown();
}

/// True for a matched verdict with `behaviorally_equivalent: true`.
fn claims_equivalence(reviewed: &SimilarCodeReviewedCandidate) -> bool {
    reviewed
        .verdict
        .as_ref()
        .is_some_and(|verdict| verdict.behaviorally_equivalent == Some(true))
}

fn not_checked(reason: String) -> SimilarCodeRuntimeCheck {
    SimilarCodeRuntimeCheck {
        status: SimilarCodeRuntimeCheckStatus::NotChecked,
        inputs_checked: 0,
        input_id: None,
        left: None,
        right: None,
        reason: Some(reason),
    }
}

/// One companion for each claim that can run. Its run directory holds the
/// file of each function, unchanged, so a replay can call each of them.
struct Checker<'a> {
    planned: &'a Planned,
    files: Vec<(&'a str, &'a str)>,
    link: Option<Box<dyn CompanionLink>>,
    /// Why the companion did not start. Each later claim gets it too.
    start_error: Option<String>,
}

impl<'a> Checker<'a> {
    fn new(planned: &'a Planned, prepared: &'a [(usize, Result<Pair, String>)]) -> Self {
        let mut files: Vec<(&str, &str)> = prepared
            .iter()
            .filter_map(|(_, pair)| pair.as_ref().ok())
            .flat_map(|pair| {
                [
                    (pair.left.file.as_str(), pair.left.source.as_str()),
                    (pair.right.file.as_str(), pair.right.source.as_str()),
                ]
            })
            .collect();
        files.sort_unstable();
        files.dedup_by(|a, b| a.0 == b.0);
        Self {
            planned,
            files,
            link: None,
            start_error: None,
        }
    }

    /// Runs one claim. A companion that a wall-limit timeout or a fault
    /// stopped is gone, so the next claim starts a new one.
    fn run(&mut self, pair: &Pair) -> SimilarCodeRuntimeCheck {
        if let Some(reason) = &self.start_error {
            return not_checked(reason.clone());
        }
        let link = match self.link.take() {
            Some(link) => link,
            None => {
                let files: Vec<RunFile<'_>> = self
                    .files
                    .iter()
                    .map(|&(path, code)| RunFile { path, code })
                    .collect();
                match start_replay_companion(self.planned, None, None, &files) {
                    Ok(link) => link,
                    Err(error) => {
                        let reason =
                            format!("the replay companion did not start: {}", error.message);
                        self.start_error = Some(reason.clone());
                        return not_checked(reason);
                    }
                }
            }
        };
        let link = self.link.insert(link);
        let check = run_pair(link, pair);
        if matches!(
            check.status,
            SimilarCodeRuntimeCheckStatus::Timeout | SimilarCodeRuntimeCheckStatus::NotChecked
        ) {
            self.shutdown();
        }
        check
    }

    fn shutdown(&mut self) {
        if let Some(mut link) = self.link.take() {
            link.shutdown();
        }
    }
}

/// A result that the check can compare, or the end of the check of a pair.
enum Comparable {
    Stable(Stable),
    Unstable,
}

/// The comparable result of one call of `side`, or the final check when the
/// result ends the check: a fault, a timeout, an export that is not a
/// function, or a function that did not run.
fn comparable(
    called: Result<Called, String>,
    side: &Side,
    input: &StoredInput,
    checked: u32,
) -> Result<Comparable, SimilarCodeRuntimeCheck> {
    let end = |status, reason: String| SimilarCodeRuntimeCheck {
        status,
        inputs_checked: checked,
        input_id: Some(input.input_id.clone()),
        left: None,
        right: None,
        reason: Some(reason),
    };
    match called {
        Ok(Called::Stable(stable)) => Ok(Comparable::Stable(stable)),
        Ok(Called::Unstable) => Ok(Comparable::Unstable),
        Ok(Called::TimedOut) => Err(end(
            SimilarCodeRuntimeCheckStatus::Timeout,
            format!(
                "a call of `{}` did not end before the call timeout",
                side.export
            ),
        )),
        Ok(Called::NotCallable) => Err(not_checked(format!(
            "the export `{}` is not a function",
            side.export
        ))),
        Ok(Called::NotRun(reason)) => Err(end(
            SimilarCodeRuntimeCheckStatus::NotChecked,
            format!("`{}` did not run: {reason}", side.export),
        )),
        Err(reason) => Err(end(SimilarCodeRuntimeCheckStatus::NotChecked, reason)),
    }
}

/// True when a second request of `side` with the confirmation clock and seed
/// gives the same stable result as `first`.
fn confirmed(
    link: &mut Box<dyn CompanionLink>,
    side: &Side,
    input: &StoredInput,
    first: &Stable,
    checked: u32,
) -> Result<bool, SimilarCodeRuntimeCheck> {
    match comparable(call(link, side, input, CONFIRMATION), side, input, checked)? {
        Comparable::Stable(again) => Ok(again.key == first.key),
        Comparable::Unstable => Ok(false),
    }
}

/// Compares both functions on each input of `pair`, up to the first
/// contradiction or the first result that ends the check. An unstable input
/// stays the result when no later input shows a contradiction, because it
/// can hide one. A difference counts as a contradiction only when a second
/// request of each function, with another clock and seed, gives the same two
/// results.
fn run_pair(link: &mut Box<dyn CompanionLink>, pair: &Pair) -> SimilarCodeRuntimeCheck {
    let mut checked = 0_u32;
    let mut unstable: Option<String> = None;
    for input in &pair.inputs {
        checked += 1;
        let left = match comparable(
            call(link, &pair.left, input, FIRST),
            &pair.left,
            input,
            checked,
        ) {
            Ok(left) => left,
            Err(end) => return end,
        };
        let right = match comparable(
            call(link, &pair.right, input, FIRST),
            &pair.right,
            input,
            checked,
        ) {
            Ok(right) => right,
            Err(end) => return end,
        };
        let (Comparable::Stable(left), Comparable::Stable(right)) = (left, right) else {
            unstable.get_or_insert_with(|| input.input_id.clone());
            continue;
        };
        if left.key == right.key {
            continue;
        }
        let repeated = confirmed(link, &pair.left, input, &left, checked).and_then(|left_again| {
            Ok(left_again && confirmed(link, &pair.right, input, &right, checked)?)
        });
        match repeated {
            Ok(true) => {
                return SimilarCodeRuntimeCheck {
                    status: SimilarCodeRuntimeCheckStatus::Contradicted,
                    inputs_checked: checked,
                    input_id: Some(input.input_id.clone()),
                    left: Some(left.side),
                    right: Some(right.side),
                    reason: None,
                };
            }
            Ok(false) => {
                unstable.get_or_insert_with(|| input.input_id.clone());
            }
            Err(end) => return end,
        }
    }
    let calls = 2 * CALLS_PER_SIDE;
    let noun = if checked == 1 { "input" } else { "inputs" };
    match unstable {
        Some(input_id) => SimilarCodeRuntimeCheck {
            status: SimilarCodeRuntimeCheckStatus::Unstable,
            inputs_checked: checked,
            input_id: Some(input_id),
            left: None,
            right: None,
            reason: Some(
                "a function gave different results for the same input, or its result changed with the clock or the seed of `Math.random`; a value that the replay does not fix (for example crypto random values or the network) can cause this".to_owned(),
            ),
        },
        None => SimilarCodeRuntimeCheck {
            status: SimilarCodeRuntimeCheckStatus::NoContradictionFound,
            inputs_checked: checked,
            input_id: None,
            left: None,
            right: None,
            reason: Some(format!(
                "no contradiction found ({checked} recorded {noun}, {calls} calls of each function)"
            )),
        },
    }
}

/// The wall limit of one replay request.
fn wall_limit() -> Duration {
    (CALL_TIMEOUT + CALL_MARGIN) * (2 * CALLS_PER_SIDE) + REQUEST_MARGIN
}

/// Calls the function of `side` with `input`. The error is the reason why
/// the companion gave no usable result.
fn call(
    link: &mut Box<dyn CompanionLink>,
    side: &Side,
    input: &StoredInput,
    fixed: Fixed,
) -> Result<Called, String> {
    let request = ReplayRequest {
        file: side.file.clone(),
        export: side.export.clone(),
        mutant_id: NO_MUTANT.to_owned(),
        args: input.args.clone().unwrap_or_default(),
        calls: CALLS_PER_SIDE,
        call_timeout_ms: millis(CALL_TIMEOUT),
        clock_ms: fixed.clock_ms,
        seed: fixed.seed,
    };
    match link.request(&Request::Replay(request), wall_limit()) {
        Ok(Response::Replay(result)) => {
            check_calls(&result.calls, CALLS_PER_SIDE)?;
            Ok(called(&result.calls))
        }
        Ok(_) => Err("the companion answered replay with another response".to_owned()),
        Err(LinkFault::Timeout) => Ok(Called::TimedOut),
        Err(fault) => Err(format!("the replay companion failed: {fault}")),
    }
}

/// True for the record of a replay process that ended before its call gave
/// a result.
fn is_process_exit(call: &ReplayCall) -> bool {
    call.value
        .get("$replay")
        .and_then(serde_json::Value::as_str)
        == Some("exit")
}

/// The result of the calls of one function. Both sides of the request call
/// the same function, so a difference between the sides is an unstable
/// result too.
fn called(calls: &[ReplayCall]) -> Called {
    if let Some(call) = calls.iter().find(|call| call.load_failed) {
        return Called::NotRun(format!("its module did not load ({})", call.text));
    }
    if calls.iter().any(is_process_exit) {
        return Called::NotRun("the replay process ended before the call returned".to_owned());
    }
    match verdict(calls) {
        MutationReplayVerdict::NotCallable => Called::NotCallable,
        MutationReplayVerdict::Timeout => Called::TimedOut,
        MutationReplayVerdict::NoWitnessFound => calls.first().map_or(Called::Unstable, |call| {
            Called::Stable(Stable {
                side: SimilarCodeRuntimeSide {
                    outcome: output_outcome(call.outcome),
                    text: call.text.clone(),
                },
                key: format!("{:?}:{}", call.outcome, canonical(&call.value)),
            })
        }),
        _ => Called::Unstable,
    }
}

/// Checks the gates of a claim and selects its inputs. The error is the
/// reason why the claim cannot run.
fn prepare(
    root: &Path,
    cache_dir: &Path,
    left: &SimilarCodeLocation,
    right: &SimilarCodeLocation,
) -> Result<Pair, String> {
    let left = side(root, cache_dir, left)?;
    let right = side(root, cache_dir, right)?;
    if left.param_count != right.param_count {
        let noun = |count: u32| {
            if count == 1 {
                "parameter"
            } else {
                "parameters"
            }
        };
        return Err(format!(
            "`{}` takes {} {} and `{}` takes {} {}",
            left.export,
            left.param_count,
            noun(left.param_count),
            right.export,
            right.param_count,
            noun(right.param_count)
        ));
    }
    let inputs = shared_inputs(&left.inputs, &right.inputs);
    if inputs.is_empty() {
        return Err(
            "no recorded input of one function has a shape that the other function also received"
                .to_owned(),
        );
    }
    Ok(Pair {
        left,
        right,
        inputs,
    })
}

/// The inputs that run on both functions: up to [`MAX_INPUTS_PER_FUNCTION`]
/// inputs of each function whose shape the other function also received,
/// without repeats, sorted by input id.
fn shared_inputs(left: &[StoredInput], right: &[StoredInput]) -> Vec<StoredInput> {
    let shapes = |inputs: &[StoredInput]| -> Vec<String> {
        let mut shapes: Vec<String> = inputs.iter().map(|input| canonical(&input.shape)).collect();
        shapes.sort();
        shapes.dedup();
        shapes
    };
    let pick = |inputs: &[StoredInput], other: &[String]| -> Vec<StoredInput> {
        let mut picked: Vec<StoredInput> = inputs
            .iter()
            .filter(|input| {
                input.args.is_some() && other.binary_search(&canonical(&input.shape)).is_ok()
            })
            .cloned()
            .collect();
        picked.sort_by(|a, b| a.input_id.cmp(&b.input_id));
        picked.truncate(MAX_INPUTS_PER_FUNCTION);
        picked
    };
    let mut inputs = pick(left, &shapes(right));
    inputs.extend(pick(right, &shapes(left)));
    inputs.sort_by(|a, b| a.input_id.cmp(&b.input_id));
    inputs.dedup_by(|a, b| a.input_id == b.input_id);
    inputs
}

/// The export, the source and the recorded inputs of one function. The
/// error is the reason why the function cannot run.
fn side(root: &Path, cache_dir: &Path, location: &SimilarCodeLocation) -> Result<Side, String> {
    let name = &location.name;
    let (source, function) = current_function(root, location)?;
    if !matches!(
        function.kind,
        SimilarCodeFunctionKind::FunctionDeclaration
            | SimilarCodeFunctionKind::FunctionExpression
            | SimilarCodeFunctionKind::ArrowFunction
    ) {
        return Err(format!(
            "`{name}` is a method; the check calls exported functions only"
        ));
    }
    let kind = SourceKind::from_path(&location.path)
        .ok_or_else(|| format!("`{}` has no module exports to call", location.path))?;
    let span = (function.location.start_byte, function.location.end_byte);
    let export = export_containing(&source, kind, span)
        .ok_or_else(|| format!("`{name}` is not exported; the check calls exports only"))?;
    let hint = format!(
        "run `fallow mutation --record-args values` on the tests of `{}`",
        location.path
    );
    let key = format!("{}#{export}", location.path);
    let stored = recorded_args::load(cache_dir, &key, recorded_args::now_secs())
        .ok_or_else(|| format!("no recorded input of `{export}` in the last 7 days; {hint}"))?;
    if stored.mode != RecordArgsMode::Values {
        return Err(format!(
            "the recording of `{export}` keeps argument types only; {hint}"
        ));
    }
    Ok(Side {
        file: location.path.clone(),
        source,
        export,
        param_count: function.param_count,
        inputs: stored.inputs,
    })
}

/// The source of the file of `location`, without a byte order mark, and the
/// function that still matches the location and the source digest of the
/// candidate document.
fn current_function(
    root: &Path,
    location: &SimilarCodeLocation,
) -> Result<(String, ExtractedSimilarCodeFunction), String> {
    let relative = Path::new(&location.path);
    if relative
        .components()
        .any(|component| !matches!(component, std::path::Component::Normal(_)))
    {
        return Err(format!(
            "`{}` is not a project-root-relative path",
            location.path
        ));
    }
    let path = dunce::canonicalize(root.join(relative))
        .map_err(|error| format!("cannot resolve `{}`: {error}", location.path))?;
    if !path.starts_with(root) {
        return Err(format!("`{}` is outside the project root", location.path));
    }
    let source = read_inspect_source(&path, &location.path).map_err(|error| error.message)?;
    let source = source
        .strip_prefix('\u{feff}')
        .map_or_else(|| source.clone(), str::to_owned);
    let function = fallow_engine::source::similar_code::extract(
        relative,
        &source,
        SimilarCodeExtractionLimits::default(),
    )
    .functions
    .into_iter()
    .find(|function| function_matches_snapshot_location(function, location))
    .ok_or_else(|| {
        format!(
            "the source of `{}` changed after discovery; run discovery again",
            location.name
        )
    })?;
    Ok((source, function))
}

/// True when `function` is the function at `location` of a candidate
/// document, with the same source digest.
pub(super) fn function_matches_snapshot_location(
    function: &ExtractedSimilarCodeFunction,
    location: &SimilarCodeLocation,
) -> bool {
    function.location.file == location.path
        && function.name == location.name
        && function.location.start_line == location.start_line
        && function.location.start_column_utf8.saturating_add(1) == location.start_column
        && function.location.end_line == location.end_line
        && function.location.end_column_utf8.saturating_add(1) == location.end_column
        && hex(function.source_sha256.as_bytes()) == location.source_sha256
}

#[cfg(test)]
#[path = "similar_code_runtime_tests.rs"]
mod tests;
