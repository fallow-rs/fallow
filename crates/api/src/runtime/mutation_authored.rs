//! The authored-mutant steps of a run (`--mutants`) and the schedule plan,
//! which keeps the authored mutants outside the `--max-mutants` limit.

use std::path::{Path, PathBuf};

use fallow_engine::mutation::{MutantDisposition, MutationPlan, Operator};
use rustc_hash::FxHashSet;

use super::mutation::{ProgrammaticResult, run_files};
use crate::mutation::MutationRunOptions;
use crate::mutation::run_dir::{RunDir, write_run_dir};
use crate::mutation::scheduler::{ScheduleOutcome, SchedulePlan, ScheduledMutant};

fn scheduled(plan: &MutationPlan, disposition: MutantDisposition) -> Vec<ScheduledMutant> {
    plan.mutants
        .iter()
        .filter(|mutant| mutant.disposition == disposition)
        .map(|mutant| ScheduledMutant {
            id: mutant.mutant.id.as_str().to_owned(),
            file: mutant.file.clone(),
            function: mutant.function.as_ref().map(|function| function.line),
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

/// Removes the run directory of a run with authored mutants on each exit
/// path. Its instrumented copy holds the text of the authored edits, and the
/// report promises that no authored text stays on disk.
pub struct AuthoredRunDir(Option<PathBuf>);

/// Writes the run directory of `plan`, with the guard that removes it after
/// a run with authored mutants.
pub fn write_run(
    options: &MutationRunOptions,
    plan: &MutationPlan,
    mutation_cache: &Path,
    companion: &crate::mutation::companion::InstalledCompanion,
) -> Result<(RunDir, AuthoredRunDir), String> {
    let run_dir = write_run_dir(mutation_cache, &run_files(plan), Some(companion))?;
    let guard = AuthoredRunDir((!options.authored.is_empty()).then(|| run_dir.dir.clone()));
    Ok((run_dir, guard))
}

impl Drop for AuthoredRunDir {
    fn drop(&mut self) {
        if let Some(dir) = &self.0 {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}
