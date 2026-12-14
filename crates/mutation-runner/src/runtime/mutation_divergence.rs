//! The `--divergences` pass of a `reverted-change` run: each recorded input
//! of each changed function runs on the base body and on the head body.
//!
//! An input whose stable results differ is a divergence: a behavior change,
//! never a defect, because an intended change diverges too. Each input runs
//! whatever the test result of the mutant, so a change that a test detects
//! also lists its divergences.

use std::collections::BTreeMap;
use std::path::Path;

use fallow_engine::mutation::MutationPlan;
use fallow_output::{
    MutantResult, MutantStatus, MutationDivergence, MutationReplayCall, MutationReplayInput,
    MutationReplayOutcome, MutationReplayOutput, MutationReplaySide, MutationReplayVerdict,
    MutationRevertReplay, MutationWitnessSide,
};
use rustc_hash::FxHashMap;

use super::mutation::{ProgrammaticResult, mutation_error};
use super::mutation_replay::{
    ReplayTarget, Replayed, recorded_inputs, replay_one, splice_fault, wall_limit,
};
use super::mutation_witness::{
    SearchLink, WITNESS_CALL_TIMEOUT, WitnessSearch, export_of, within_budget,
};
use crate::mutation::replay::canonical;
use crate::mutation::{MutationRunOptions, MutationRunScope, RecordArgsMode};

/// The most changed functions that one run replays, in report order. A count,
/// not a clock, so the same run replays the same functions.
const MAX_DIVERGENCE_CHANGES: usize = 50;

/// Refuses `divergences` without a changed scope and recorded values. The
/// operator check waits for the plan, because the config can select it.
pub(super) fn validate_divergences(options: &MutationRunOptions) -> ProgrammaticResult<()> {
    let changed = matches!(options.scope, MutationRunScope::Changed { .. });
    if !options.divergences || (changed && options.record_args == RecordArgsMode::Values) {
        return Ok(());
    }
    Err(mutation_error(
        "FALLOW_INVALID_MUTATION_OPTIONS",
        "--divergences needs a changed scope and --record-args values, because it replays the recorded inputs of the changed functions",
    )
    .with_context("mutation.divergences"))
}

/// Refuses `divergences` in a plan: a plan runs no mutant and replays no
/// input.
pub(super) fn refuse_in_plan(options: &MutationRunOptions) -> ProgrammaticResult<()> {
    if !options.divergences {
        return Ok(());
    }
    Err(mutation_error(
        "FALLOW_INVALID_MUTATION_OPTIONS",
        "--divergences needs a run; a plan runs no mutant and replays no input",
    )
    .with_context("mutation.divergences"))
}

/// Refuses `divergences` when the selected operators leave out
/// `reverted-change`: without its mutants the pass has no base body to run.
pub(super) fn guard_divergences(
    options: &MutationRunOptions,
    operators: Option<&[String]>,
) -> ProgrammaticResult<()> {
    let selected = operators.is_some_and(|names| {
        names
            .iter()
            .any(|name| name == fallow_output::REVERTED_CHANGE_OPERATOR)
    });
    if !options.divergences || selected {
        return Ok(());
    }
    Err(mutation_error(
        "FALLOW_INVALID_MUTATION_OPTIONS",
        "--divergences needs the reverted-change operator; pass --operators reverted-change",
    )
    .with_context("mutation.divergences"))
}

/// A mutant whose base body may run: a pruned mutant reaches a side-effect
/// sink, and a pending one did not run at all.
fn replayable(result: &MutantResult) -> bool {
    fallow_output::is_reverted_change(result)
        && !matches!(result.status, MutantStatus::Pruned | MutantStatus::Pending)
}

/// The most characters of the `text` of a side that the report keeps when
/// the calls of the side give different texts.
const MAX_SIDE_TEXT: usize = 200;

/// The result of `side`. A divergence needs stable sides, so each call of
/// the side gave this outcome and this value up to the order of keys, sets
/// and maps. The value is that canonical form. A display text can still
/// differ between calls, for example from a custom inspector, so the text
/// of calls that disagree is the canonical value.
fn side_of(output: &MutationReplayOutput, side: MutationReplaySide) -> Option<MutationWitnessSide> {
    let mut calls = output.calls.iter().filter(|call| call.side == side);
    let first = calls.next()?;
    let canonical = canonical(&first.value);
    let value = serde_json::from_str(&canonical).unwrap_or_else(|_| first.value.clone());
    let text = if calls.all(|call| call.text == first.text) {
        first.text.clone()
    } else {
        canonical.chars().take(MAX_SIDE_TEXT).collect()
    };
    Some(MutationWitnessSide {
        outcome: first.outcome,
        value,
        text,
    })
}

/// The divergence of one replayed input, when its stable results differ.
/// The mutant side of a `reverted-change` replay is the base body.
fn divergence(output: &MutationReplayOutput, export: &str) -> Option<MutationDivergence> {
    Some(MutationDivergence {
        input_id: output.input.input_id.clone()?,
        export: export.to_owned(),
        base: side_of(output, MutationReplaySide::Mutant)?,
        head: side_of(output, MutationReplaySide::Original)?,
    })
}

/// True when the call threw an error that the replay encoding tags as an
/// error, of the kind `ReferenceError`, with the message of an undeclared
/// name (`<name> is not defined`, or `Can't find variable: <name>`). A thrown
/// plain object or a `ReferenceError` with another message does not match.
fn threw_undeclared_name(call: &MutationReplayCall) -> bool {
    let field = |key: &str| call.value.get(key).and_then(serde_json::Value::as_str);
    call.outcome == MutationReplayOutcome::Threw
        && field("$replay") == Some("error")
        && field("name") == Some("ReferenceError")
        && field("message").is_some_and(|message| {
            message.ends_with(" is not defined") || message.starts_with("Can't find variable: ")
        })
}

/// True when each base call threw for an undeclared name and no head call
/// did. The base body then reads a name that the head file no longer
/// declares, for example a helper that the change removed. The throw comes
/// from the splice of the base body into the head file, so it says nothing
/// about the base revision.
pub(super) fn base_body_reads_a_removed_name(output: &MutationReplayOutput) -> bool {
    let mut base = output
        .calls
        .iter()
        .filter(|call| call.side == MutationReplaySide::Mutant)
        .peekable();
    base.peek().is_some()
        && base.all(threw_undeclared_name)
        && !output
            .calls
            .iter()
            .filter(|call| call.side == MutationReplaySide::Original)
            .any(threw_undeclared_name)
}

/// What one replayed input adds to the replay of its change.
enum InputResult {
    Divergence(Box<MutationDivergence>),
    Same,
    NotComparable,
}

/// The input result of `replayed`. An input compares behavior only when
/// both bodies ran: a module load that threw, an export that is no function,
/// and a base body that reads a removed name do not compare.
fn input_result(replayed: &Replayed, export: &str) -> Option<InputResult> {
    let output = &replayed.output;
    if splice_fault(output, replayed.load_failed).is_some() {
        return Some(InputResult::NotComparable);
    }
    match output.verdict {
        MutationReplayVerdict::Witness => {
            divergence(output, export).map(|found| InputResult::Divergence(Box::new(found)))
        }
        MutationReplayVerdict::NoWitnessFound => Some(InputResult::Same),
        MutationReplayVerdict::Unstable
        | MutationReplayVerdict::Timeout
        | MutationReplayVerdict::NotCallable => Some(InputResult::NotComparable),
        MutationReplayVerdict::NotReplayable => None,
    }
}

/// The replay of one change on an open link: each input on both bodies.
/// `None` when an input did not run, so the change gets no partial list.
fn replay_change(
    search: &WitnessSearch,
    link: &mut SearchLink<'_>,
    target: &ReplayTarget<'_>,
    inputs: &[MutationReplayInput],
) -> Option<MutationRevertReplay> {
    let need = wall_limit(WITNESS_CALL_TIMEOUT);
    let mut replay = MutationRevertReplay::default();
    for input in inputs {
        let companion = link.get()?;
        // The companion start uses time from the budget, so each request
        // checks the time that is left for its whole wall limit.
        let call_timeout = within_budget(search.deadline, WITNESS_CALL_TIMEOUT, need)?;
        let Ok(replayed) = replay_one(companion, target, input, call_timeout) else {
            link.reset();
            return None;
        };
        if replayed.output.verdict == MutationReplayVerdict::Timeout {
            link.reset();
        }
        match input_result(&replayed, target.export)? {
            InputResult::Divergence(found) => replay.divergences.push(*found),
            InputResult::Same => {}
            InputResult::NotComparable => replay.inputs_unstable += 1,
        }
        replay.inputs_replayed += 1;
    }
    replay
        .divergences
        .sort_by(|left, right| left.input_id.cmp(&right.input_id));
    Some(replay)
}

/// Replays each stored recorded input of the `reverted-change` mutants of
/// `results` on both bodies. A change gets a replay only when each of its
/// recorded inputs ran, so a fault or the time budget never gives a partial
/// list.
pub(super) fn replay_divergences(
    search: &WitnessSearch,
    plan: &MutationPlan,
    root: &Path,
    cache_dir: &Path,
    results: &[MutantResult],
) -> BTreeMap<String, MutationRevertReplay> {
    let mut order: Vec<&MutantResult> =
        results.iter().filter(|result| replayable(result)).collect();
    order.sort_by(|left, right| {
        (
            &left.location.file,
            left.location.function_line,
            &left.location.mutant_id,
        )
            .cmp(&(
                &right.location.file,
                right.location.function_line,
                &right.location.mutant_id,
            ))
    });
    let mut sources = FxHashMap::default();
    let mut link = SearchLink::new(search);
    let mut replays = BTreeMap::new();
    for result in order.into_iter().take(MAX_DIVERGENCE_CHANGES) {
        let mutant_id = result.location.mutant_id.as_str();
        let Some((file, export)) = export_of(plan, root, &mut sources, mutant_id) else {
            continue;
        };
        let Ok(inputs) = recorded_inputs(cache_dir, &file, &export, usize::MAX) else {
            continue;
        };
        let count = u32::try_from(inputs.len()).unwrap_or(u32::MAX);
        let need = wall_limit(WITNESS_CALL_TIMEOUT).saturating_mul(count);
        if within_budget(search.deadline, WITNESS_CALL_TIMEOUT, need).is_none() {
            break;
        }
        let target = ReplayTarget {
            file: &file,
            mutant_id,
            export: &export,
        };
        if let Some(replay) = replay_change(search, &mut link, &target, &inputs) {
            replays.insert(mutant_id.to_owned(), replay);
        }
    }
    link.reset();
    replays
}

#[cfg(test)]
mod tests {
    use fallow_output::MutationReplayInputSource;

    use super::*;

    fn returned(side: MutationReplaySide, value: i64) -> MutationReplayCall {
        MutationReplayCall {
            side,
            index: 1,
            outcome: MutationReplayOutcome::Returned,
            value: serde_json::json!(value),
            text: value.to_string(),
        }
    }

    fn threw(side: MutationReplaySide, value: serde_json::Value) -> MutationReplayCall {
        MutationReplayCall {
            side,
            index: 1,
            outcome: MutationReplayOutcome::Threw,
            text: value.to_string(),
            value,
        }
    }

    fn undeclared(name: &str) -> serde_json::Value {
        serde_json::json!({
            "$replay": "error",
            "name": "ReferenceError",
            "message": format!("{name} is not defined"),
        })
    }

    fn output(verdict: MutationReplayVerdict, head: i64, base: i64) -> Replayed {
        Replayed {
            output: MutationReplayOutput {
                contract_version: 1,
                verdict,
                reason: None,
                export: Some("f".to_owned()),
                input: MutationReplayInput {
                    source: MutationReplayInputSource::Recorded,
                    input_id: Some("i1".to_owned()),
                    args: Vec::new(),
                },
                inputs_checked: 1,
                calls_per_side: 1,
                call_timeout_ms: 5000,
                clock_ms: 0,
                seed: 1,
                duration_ms: 0,
                calls: vec![
                    returned(MutationReplaySide::Original, head),
                    returned(MutationReplaySide::Mutant, base),
                ],
            },
            load_failed: false,
        }
    }

    fn base_threw(value: serde_json::Value) -> Replayed {
        let mut replayed = output(MutationReplayVerdict::Witness, 4, 0);
        replayed.output.calls[1] = threw(MutationReplaySide::Mutant, value);
        replayed
    }

    #[test]
    fn the_base_side_is_the_mutant_and_the_head_side_is_the_original() {
        let Some(InputResult::Divergence(found)) =
            input_result(&output(MutationReplayVerdict::Witness, 6, 4), "f")
        else {
            panic!("a witness is a divergence");
        };
        assert_eq!(found.base.value, serde_json::json!(4));
        assert_eq!(found.head.value, serde_json::json!(6));
        assert_eq!(found.input_id, "i1");
    }

    #[test]
    fn an_input_without_a_result_of_both_bodies_is_never_a_divergence() {
        for verdict in [
            MutationReplayVerdict::Unstable,
            MutationReplayVerdict::Timeout,
            MutationReplayVerdict::NotCallable,
        ] {
            assert!(
                matches!(
                    input_result(&output(verdict, 6, 4), "f"),
                    Some(InputResult::NotComparable)
                ),
                "{verdict:?}"
            );
        }
        let mut load_failed = output(MutationReplayVerdict::NoWitnessFound, 6, 6);
        load_failed.load_failed = true;
        assert!(
            matches!(
                input_result(&load_failed, "f"),
                Some(InputResult::NotComparable)
            ),
            "a module load that threw ran no export, so equal results compare nothing"
        );
        assert!(matches!(
            input_result(&output(MutationReplayVerdict::NoWitnessFound, 6, 6), "f"),
            Some(InputResult::Same)
        ));
    }

    #[test]
    fn a_base_body_that_reads_a_removed_name_is_not_comparable() {
        assert!(matches!(
            input_result(&base_threw(undeclared("FACTOR")), "f"),
            Some(InputResult::NotComparable)
        ));
        let jsc = serde_json::json!({
            "$replay": "error",
            "name": "ReferenceError",
            "message": "Can't find variable: FACTOR",
        });
        assert!(matches!(
            input_result(&base_threw(jsc), "f"),
            Some(InputResult::NotComparable)
        ));

        let mut both = base_threw(undeclared("FACTOR"));
        both.output.calls[0] = threw(MutationReplaySide::Original, undeclared("OTHER"));
        assert!(
            !base_body_reads_a_removed_name(&both.output),
            "a head body that also reads an undeclared name is no splice fault"
        );
    }

    #[test]
    fn another_throw_of_the_base_body_is_a_behavior_change() {
        let thrown = [
            serde_json::json!({"$replay": "error", "name": "TypeError", "message": "x is not defined"}),
            serde_json::json!({"$replay": "error", "name": "ReferenceError", "message": "token expired"}),
            serde_json::json!({"name": "ReferenceError", "message": "x is not defined"}),
        ];
        for value in thrown {
            assert!(
                matches!(
                    input_result(&base_threw(value.clone()), "f"),
                    Some(InputResult::Divergence(_))
                ),
                "{value}"
            );
        }
    }

    #[test]
    fn a_side_text_that_differs_between_calls_becomes_the_canonical_value() {
        let mut replayed = output(MutationReplayVerdict::Witness, 6, 4);
        let call = |text: &str| MutationReplayCall {
            side: MutationReplaySide::Mutant,
            index: 2,
            outcome: MutationReplayOutcome::Returned,
            value: serde_json::json!({"b": 1, "a": 2}),
            text: text.to_owned(),
        };
        replayed.output.calls[1] = call("Thing <pid 1>");
        replayed.output.calls.push(call("Thing <pid 2>"));
        let Some(InputResult::Divergence(found)) = input_result(&replayed, "f") else {
            panic!("a witness is a divergence");
        };
        assert_eq!(found.base.text, r#"{"a":2,"b":1}"#);
        assert_eq!(found.head.text, "6", "an equal text stays as it is");
    }
}
