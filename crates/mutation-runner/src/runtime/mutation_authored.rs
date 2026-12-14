//! The authored-mutant steps of a run (`--mutants`) and the schedule plan,
//! which keeps the authored mutants outside the `--max-mutants` limit.

use std::path::Path;

use fallow_engine::mutation::{AuthoredBinding, MutantDisposition, MutationPlan, Operator};
use rustc_hash::{FxHashMap, FxHashSet};

use super::mutation::{ProgrammaticResult, mutation_error, run_files};
use crate::mutation::authored_run_dir::{AuthoredRunDir, write_authored_run_dir};
use crate::mutation::run_dir::{RunDir, RunFile, write_run_dir};
use crate::mutation::scheduler::{
    ScheduleOutcome, SchedulePlan, ScheduledMutant, ScheduledOverlay,
};
use crate::mutation::{AuthoredMutantSpec, MutationRunOptions, authored_patch_sha256};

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

fn scheduled_overlays(
    plan: &MutationPlan,
    specs: &[AuthoredMutantSpec],
    selected_ids: &[String],
) -> Vec<ScheduledOverlay> {
    if plan.overlay_sources.is_empty() {
        return Vec::new();
    }
    let outcomes: FxHashMap<&str, _> = plan
        .authored
        .iter()
        .map(|outcome| (outcome.key.as_str(), outcome))
        .collect();
    let selected: FxHashSet<&str> = selected_ids.iter().map(String::as_str).collect();
    let mut overlays = Vec::new();
    for spec in specs {
        let Some(outcome) = outcomes.get(spec.id.as_str()) else {
            continue;
        };
        let AuthoredBinding::Overlay(overlay) = &outcome.binding else {
            continue;
        };
        if !selected.is_empty() && !selected.contains(overlay.id.as_str()) {
            continue;
        }
        let Some(source) = plan.overlay_sources.get(&outcome.file) else {
            continue;
        };
        let index = overlays.len();
        overlays.push(ScheduledOverlay {
            index,
            key: spec.id.clone(),
            mutant_id: overlay.id.as_str().to_owned(),
            file: outcome.file.clone(),
            patch_sha256: authored_patch_sha256(spec),
            source: std::sync::Arc::clone(source),
            region: overlay.region,
            replacement: overlay.replacement.clone(),
            cacheable: !overlay.changes_imports,
        });
    }
    overlays
}

pub fn schedule_plan(
    plan: &MutationPlan,
    specs: &[AuthoredMutantSpec],
    selected_ids: &[String],
) -> SchedulePlan {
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
        overlays: scheduled_overlays(plan, specs, selected_ids),
        overlay_file_test_files: plan.overlay_file_test_files.clone(),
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

/// Refuses a requested mutant id that the plan does not have. The id of a
/// mutant changes when its source changes.
pub(super) fn guard_mutant_ids(
    options: &MutationRunOptions,
    plan: &MutationPlan,
) -> ProgrammaticResult<()> {
    if options.mutant_ids.is_empty() {
        return Ok(());
    }
    let planned: FxHashSet<&str> = plan
        .mutants
        .iter()
        .map(|mutant| mutant.mutant.id.as_str())
        .chain(
            plan.authored
                .iter()
                .filter_map(|outcome| match &outcome.binding {
                    AuthoredBinding::Overlay(overlay) => Some(overlay.id.as_str()),
                    _ => None,
                }),
        )
        .collect();
    let mut missing: Vec<&str> = options
        .mutant_ids
        .iter()
        .map(String::as_str)
        .filter(|id| !planned.contains(id))
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    missing.sort_unstable();
    missing.dedup();
    Err(mutation_error(
        "FALLOW_MUTATION_UNKNOWN_MUTANT",
        format!(
            "the plan has no mutant with the {} {}",
            if missing.len() == 1 { "id" } else { "ids" },
            missing.join(", ")
        ),
    )
    .with_context("mutation.mutantId")
    .with_help(
        "a mutant id changes when its source changes; run `fallow mutation` again for new ids",
    ))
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
