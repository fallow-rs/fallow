//! The authored-mutant steps of a run (`--mutants`) and the schedule plan,
//! which keeps the authored mutants outside the `--max-mutants` limit.

use std::path::Path;

use fallow_engine::mutation::{MutantDisposition, MutationPlan, Operator};
use rustc_hash::FxHashSet;

use super::mutation::{ProgrammaticResult, run_files};
use crate::mutation::MutationRunOptions;
use crate::mutation::authored_run_dir::{AuthoredRunDir, write_authored_run_dir};
use crate::mutation::run_dir::{RunDir, RunFile, write_run_dir};
use crate::mutation::scheduler::{ScheduleOutcome, SchedulePlan, ScheduledMutant};

fn scheduled(plan: &MutationPlan, disposition: MutantDisposition) -> Vec<ScheduledMutant> {
    plan.mutants
        .iter()
        .filter(|mutant| mutant.disposition == disposition)
        .map(|mutant| ScheduledMutant {
            id: mutant.mutant.id.as_str().to_owned(),
            file: mutant.file.clone(),
            function: mutant.function.as_ref().map(|function| function.line),
            in_diff: mutant.in_diff,
            priority_tier: mutant.mutant.priority_tier(),
        })
        .collect()
}

pub fn schedule_plan(plan: &MutationPlan) -> SchedulePlan {
    SchedulePlan {
        limit_exempt: plan
            .mutants
            .iter()
            .filter(|mutant| mutant.mutant.operator == Operator::Authored)
            .map(|mutant| mutant.mutant.id.as_str().to_owned())
            .collect(),
        mutants: scheduled(plan, MutantDisposition::Planned),
        unreached: scheduled(plan, MutantDisposition::NoCoverage),
        pending: scheduled(plan, MutantDisposition::Pending),
        sampled_out: scheduled(plan, MutantDisposition::SampledOut),
        known_ids: plan
            .mutants
            .iter()
            .map(|mutant| mutant.mutant.id.as_str().to_owned())
            .collect::<FxHashSet<_>>(),
        test_files: plan.test_files.clone(),
        file_test_files: plan
            .files
            .iter()
            .map(|file| (file.path.clone(), file.static_test_files.clone()))
            .collect(),
        reaching_test_files: super::mutation_reach::reaching_test_files(plan),
    }
}

/// A copy of `options` whose authored entries pass the document rules, or
/// `None` without authored entries. A direct caller can build the entries
/// without a document: an `id` that occurs twice would join the results of
/// two edits.
pub fn validated_authored(
    options: &MutationRunOptions,
) -> ProgrammaticResult<Option<MutationRunOptions>> {
    if options.authored.is_empty() {
        return Ok(None);
    }
    let mut copy = options.clone();
    crate::mutation::validate_authored_mutants(&mut copy.authored)?;
    Ok(Some(copy))
}

/// True when a mutant of `plan` kept its first status without a retry. The
/// plan holds no authored mutant, so an unretried authored mutant leaves the
/// scored run complete.
pub fn has_unretried(plan: &MutationPlan, outcome: &ScheduleOutcome) -> bool {
    plan.mutants.iter().any(|mutant| {
        outcome
            .unretried
            .binary_search_by(|id| id.as_str().cmp(mutant.mutant.id.as_str()))
            .is_ok()
    })
}

/// Writes the run directory of `plan`, see [`write_run_files`].
pub fn write_run(
    options: &MutationRunOptions,
    plan: &MutationPlan,
    mutation_cache: &Path,
    companion: &crate::mutation::companion::InstalledCompanion,
) -> Result<(RunDir, Option<AuthoredRunDir>), String> {
    write_run_files(options, mutation_cache, &run_files(plan), companion)
}

/// Writes the run directory of `files`. A plan of a run with authored
/// mutants holds the text of the authored edits, so it gets an authored run
/// directory, and the guard removes it. Keep the guard until each companion
/// that reads the directory ended: the report promises that no authored
/// text stays on disk.
pub fn write_run_files(
    options: &MutationRunOptions,
    mutation_cache: &Path,
    files: &[RunFile<'_>],
    companion: &crate::mutation::companion::InstalledCompanion,
) -> Result<(RunDir, Option<AuthoredRunDir>), String> {
    if options.authored.is_empty() {
        return write_run_dir(mutation_cache, files, Some(companion)).map(|dir| (dir, None));
    }
    write_authored_run_dir(mutation_cache, files, Some(companion))
        .map(|(dir, guard)| (dir, Some(guard)))
}
