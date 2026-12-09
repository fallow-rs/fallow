//! The witness search of a `fallow mutation --record-args values` run: the
//! recorded inputs of each open task (a survived or uncovered mutant) are
//! replayed on the original and on the mutant, in one companion of the run.
//!
//! The report gets the reference of each replay (the verdict and the input
//! id). The values stay in the cache (`witnesses.json`), and `fallow mutation
//! tasks` joins them. A replay never gives the verdict `equivalent`.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

use fallow_engine::mutation::{MutationPlan, SourceKind, export_containing};
use fallow_output::{
    MutantResult, MutantStatus, MutantWitness, MutationReplayOutput, MutationReplaySide,
    MutationReplayVerdict,
};
use rustc_hash::FxHashMap;

use super::mutation_replay::{MAX_RECORDED_INPUTS, ReplayTarget, recorded_inputs, replay_inputs};
use crate::mutation::protocol::{InitRequest, Request, Response};
use crate::mutation::recorded_args::now_secs;
use crate::mutation::recorded_args::witnesses::{StoredSide, StoredWitness, store_witnesses};
use crate::mutation::transport::{CompanionLink, CompanionSpawner, ProcessSpawner};

/// The most open tasks that one run replays, in rank order.
const MAX_WITNESS_MUTANTS: usize = 20;
/// The time limit of one replay call of the search.
pub(super) const WITNESS_CALL_TIMEOUT: Duration = Duration::from_secs(5);
/// The time that one recorded input of the search needs at most: six calls
/// and their worker starts.
const INPUT_COST: Duration = Duration::from_secs(60);

/// The time that the replay of `inputs` recorded inputs needs at most. A
/// task starts only when all of its inputs fit, so the time budget never
/// changes the verdict or `inputs_checked` of a task (issue #5994).
pub(super) fn task_cost(inputs: usize) -> Duration {
    INPUT_COST.saturating_mul(u32::try_from(inputs).unwrap_or(u32::MAX))
}

/// `cap`, clamped to the time left before `deadline`. `None` when the time
/// left is shorter than `need`.
pub(super) fn within_budget(
    deadline: Option<Instant>,
    cap: Duration,
    need: Duration,
) -> Option<Duration> {
    let Some(deadline) = deadline else {
        return Some(cap);
    };
    let left = deadline.saturating_duration_since(Instant::now());
    (left >= need).then(|| cap.min(left))
}

/// The companion facts of the run that the search reuses.
pub(super) struct WitnessSearch {
    pub spawner: ProcessSpawner,
    pub init: InitRequest,
    pub runner_timeout: Duration,
    pub deadline: Option<Instant>,
}

/// A companion of the search, started on first use.
pub(super) struct SearchLink<'a> {
    search: &'a WitnessSearch,
    link: Option<Box<dyn CompanionLink>>,
    /// False when the companion cannot start or cannot replay. The search
    /// then ends.
    usable: bool,
}

impl<'a> SearchLink<'a> {
    /// A link that starts its companion on first use.
    pub(super) const fn new(search: &'a WitnessSearch) -> Self {
        Self {
            search,
            link: None,
            usable: true,
        }
    }

    pub(super) fn get(&mut self) -> Option<&mut Box<dyn CompanionLink>> {
        if self.link.is_none() && self.usable {
            self.link = self.start();
            self.usable = self.link.is_some();
        }
        self.link.as_mut()
    }

    fn start(&self) -> Option<Box<dyn CompanionLink>> {
        let timeout = within_budget(self.search.deadline, self.search.runner_timeout, INPUT_COST)?;
        let mut link = self.search.spawner.spawn().ok()?;
        match link.request(&Request::Init(self.search.init.clone()), timeout) {
            Ok(Response::Ready(ready)) if ready.capabilities.replay => Some(link),
            _ => {
                link.shutdown();
                None
            }
        }
    }

    /// Drops the companion after a fault, so the next replay starts a new
    /// one.
    pub(super) fn reset(&mut self) {
        if let Some(mut link) = self.link.take() {
            link.shutdown();
        }
    }
}

const fn is_open(status: MutantStatus) -> bool {
    matches!(status, MutantStatus::Survived | MutantStatus::NoCoverage)
}

fn first_side(output: &MutationReplayOutput, side: MutationReplaySide) -> Option<StoredSide> {
    output
        .calls
        .iter()
        .find(|call| call.side == side)
        .map(|call| StoredSide {
            outcome: serde_json::to_value(call.outcome)
                .ok()
                .and_then(|value| value.as_str().map(str::to_owned))
                .unwrap_or_default(),
            value: call.value.clone(),
            text: call.text.clone(),
        })
}

/// The stored values of a witness: its input and the first call of each side.
fn stored_witness(output: &MutationReplayOutput, now: u64) -> Option<StoredWitness> {
    if output.verdict != MutationReplayVerdict::Witness {
        return None;
    }
    Some(StoredWitness {
        recorded_at: now,
        input_id: output.input.input_id.clone()?,
        args: output.input.args.clone(),
        original: first_side(output, MutationReplaySide::Original)?,
        mutant: first_side(output, MutationReplaySide::Mutant)?,
    })
}

/// The export that a replay of `mutant_id` calls, from the current source.
pub(super) fn export_of(
    plan: &MutationPlan,
    root: &Path,
    sources: &mut FxHashMap<String, Option<String>>,
    mutant_id: &str,
) -> Option<(String, String)> {
    let planned = plan
        .mutants
        .iter()
        .find(|mutant| mutant.mutant.id.as_str() == mutant_id)?;
    let file = planned.file.clone();
    let kind = SourceKind::from_path(&file)?;
    let function = planned.mutant.enclosing_function.as_ref()?;
    let source = sources
        .entry(file.clone())
        .or_insert_with(|| {
            let text = std::fs::read_to_string(root.join(&file)).ok()?;
            Some(
                text.strip_prefix('\u{feff}')
                    .map_or_else(|| text.clone(), str::to_owned),
            )
        })
        .as_deref()?;
    let export = export_containing(source, kind, function.span)?;
    Some((file, export))
}

/// The most recorded inputs that the search of one task replays. The
/// outcome `no_difference_found` of a `reverted-change` mutant claims each
/// recorded input, so its search runs each stored input.
const fn input_limit(reverted_change: bool) -> usize {
    if reverted_change {
        usize::MAX
    } else {
        MAX_RECORDED_INPUTS
    }
}

/// Replays the recorded inputs of the open tasks of `results`, sets the
/// `witness` of each task that has recorded inputs, and stores the values
/// of each witness in the cache.
pub(super) fn search_witnesses(
    search: &WitnessSearch,
    plan: &MutationPlan,
    root: &Path,
    cache_dir: &Path,
    results: &mut [MutantResult],
) {
    let now = now_secs();
    let mut order: Vec<usize> = (0..results.len())
        .filter(|&index| is_open(results[index].status))
        .collect();
    // A `reverted-change` survivor goes first: its witness tells an
    // unprotected behavior change from a refactor.
    order.sort_by_key(|&index| {
        (
            !fallow_output::is_reverted_change(&results[index]),
            results[index].location.rank.unwrap_or(u32::MAX),
        )
    });
    let mut sources = FxHashMap::default();
    let mut link = SearchLink::new(search);
    let mut stored = BTreeMap::new();
    let mut searched = 0;
    // The search covers the open tasks with recorded inputs in rank order.
    // The time budget can only end that list early, at a task boundary.
    for index in order {
        // The cheap check: no task with an input fits, so the search ends
        // before it reads more recordings.
        if searched >= MAX_WITNESS_MUTANTS
            || within_budget(search.deadline, WITNESS_CALL_TIMEOUT, INPUT_COST).is_none()
        {
            break;
        }
        let mutant_id = results[index].location.mutant_id.clone();
        let Some((file, export)) = export_of(plan, root, &mut sources, &mutant_id) else {
            continue;
        };
        let reverted = fallow_output::is_reverted_change(&results[index]);
        let Ok(inputs) = recorded_inputs(cache_dir, &file, &export, input_limit(reverted)) else {
            continue;
        };
        let need = task_cost(inputs.len());
        if within_budget(search.deadline, WITNESS_CALL_TIMEOUT, need).is_none() {
            break;
        }
        let Some(companion) = link.get() else {
            break;
        };
        // A companion start uses time from the budget, so the whole task
        // must still fit after it.
        let Some(call_timeout) = within_budget(search.deadline, WITNESS_CALL_TIMEOUT, need) else {
            break;
        };
        searched += 1;
        let target = ReplayTarget {
            file: &file,
            mutant_id: &mutant_id,
            export: &export,
        };
        let Ok(output) = replay_inputs(companion, &target, &inputs, call_timeout, reverted) else {
            link.reset();
            continue;
        };
        if output.verdict == MutationReplayVerdict::Timeout {
            link.reset();
        }
        if let Some(witness) = stored_witness(&output, now) {
            stored.insert(mutant_id.clone(), witness);
        }
        // The `reverted_changes` section reads "no witness" of a
        // `reverted-change` mutant as "no difference on the recorded inputs",
        // which holds only when each recorded input ran. A replay ends early
        // at a witness, an unstable input or a timeout.
        let partial = output.verdict == MutationReplayVerdict::NoWitnessFound
            && (output.inputs_checked as usize) < inputs.len();
        if partial && reverted {
            continue;
        }
        results[index].witness = Some(MutantWitness {
            verdict: output.verdict,
            input_id: output.input.input_id.clone(),
            inputs_checked: output.inputs_checked,
            reason: output.reason,
        });
    }
    link.reset();
    // The witnesses of an earlier run describe older code, so the store
    // keeps only the witnesses of this run.
    let _ = store_witnesses(cache_dir, stored);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_budget_clamps_a_timeout_and_refuses_a_step_that_does_not_fit() {
        let cap = Duration::from_secs(5);
        let need = Duration::from_secs(60);
        assert_eq!(within_budget(None, cap, need), Some(cap));
        let later = Instant::now() + Duration::from_secs(120);
        assert_eq!(within_budget(Some(later), cap, need), Some(cap));
        let soon = Instant::now() + Duration::from_secs(30);
        assert_eq!(within_budget(Some(soon), cap, need), None);
    }

    #[test]
    fn a_task_starts_only_when_each_of_its_inputs_fits_in_the_budget() {
        let cap = Duration::from_secs(5);
        let left = Instant::now() + Duration::from_secs(150);
        assert_eq!(within_budget(Some(left), cap, task_cost(2)), Some(cap));
        assert_eq!(
            within_budget(Some(left), cap, task_cost(3)),
            None,
            "three inputs need three minutes, so the task does not start and no input is cut"
        );
    }
}
