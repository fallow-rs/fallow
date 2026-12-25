//! The type check of the mutants before their tests
//! (`fallow mutation --typecheck=all`).
//!
//! The check sends the covered mutants to the type-aware companion in
//! requests of at most [`REQUEST_MUTANTS`] mutants. The files whose mutants
//! have the most estimated test time go first, so a check that ends early
//! saved the most time. The first failed request ends the check. A mutant
//! without a result runs its tests, and the check of the survivors reads it
//! when it survives.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use fallow_engine::mutation::{MutationPlan, is_component_file};
use fallow_output::{MutantResult, MutationRunFinding};
use fallow_types::mutation_typecheck::TypecheckMode;
use rustc_hash::{FxHashMap, FxHashSet};

use super::scheduler::{MutantPrecheck, PrecheckCandidate};
use super::typecheck::{TypecheckStep, is_checked, typecheck_survivors};
use crate::type_aware::{TypecheckFile, TypecheckMutant, TypecheckOutcome, Typechecker};

/// The most mutants in one companion request. Each request starts a
/// companion and loads the project, so a small request costs more in total. A
/// failed or late request loses its results, so a large one costs more then.
const REQUEST_MUTANTS: usize = 500;

/// A planned mutant as the companion reads it.
#[derive(Debug)]
struct PlannedCheck {
    file: String,
    source_sha256: String,
    mutant: TypecheckMutant,
}

/// What the check before the tests found.
#[derive(Debug, Default)]
pub struct PrecheckRecord {
    /// The result of each checked mutant. No entry is
    /// [`TypecheckOutcome::Unchecked`].
    outcomes: FxHashMap<String, TypecheckOutcome>,
    /// The mutants that ran their tests without a result of the check.
    unchecked: usize,
    /// The error of the request that ended the check.
    finding: Option<MutationRunFinding>,
    /// The wall time of the check.
    elapsed: Duration,
}

impl PrecheckRecord {
    /// The mutants that the check gave a result.
    fn checked(&self) -> usize {
        self.outcomes.len()
    }

    /// The checked mutants that do not type-check.
    fn compile_errors(&self) -> usize {
        self.outcomes
            .values()
            .filter(|outcome| matches!(outcome, TypecheckOutcome::CompileError(_)))
            .count()
    }

    /// True when the check gave `mutant_id` a result, so no later check
    /// needs to read it.
    pub fn decided(&self, mutant_id: &str) -> bool {
        self.outcomes.contains_key(mutant_id)
    }

    /// Adds the diagnostic codes to the mutants that do not type-check, and
    /// the type hint to the hinted survivors. Gives the count of the hints.
    fn apply(&self, results: &mut [MutantResult]) -> usize {
        let mut hinted = 0;
        for result in results.iter_mut() {
            match self.outcomes.get(&result.location.mutant_id) {
                Some(TypecheckOutcome::CompileError(codes)) => {
                    result.type_error_codes.clone_from(codes);
                }
                Some(TypecheckOutcome::Hinted(hint)) if is_checked(result) => {
                    result.equivalence_hint = Some(*hint);
                    hinted += 1;
                }
                _ => {}
            }
        }
        hinted
    }
}

/// The check of one run.
pub struct TypecheckPrecheck {
    checker: Arc<dyn Typechecker>,
    root: PathBuf,
    /// The mutants in files that the checker can read, by mutant id.
    planned: FxHashMap<String, PlannedCheck>,
    /// The most mutants in one request.
    request_mutants: usize,
    record: Mutex<PrecheckRecord>,
}

impl std::fmt::Debug for TypecheckPrecheck {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TypecheckPrecheck")
            .field("root", &self.root)
            .field("planned", &self.planned.len())
            .finish_non_exhaustive()
    }
}

impl TypecheckPrecheck {
    pub fn new(checker: Arc<dyn Typechecker>, root: &Path, plan: &MutationPlan) -> Self {
        let digests: FxHashMap<&str, &str> = plan
            .files
            .iter()
            .map(|file| (file.path.as_str(), file.source_sha256.as_str()))
            .collect();
        let planned = plan
            .mutants
            .iter()
            .filter(|planned| !is_component_file(&planned.file))
            .filter_map(|planned| {
                let digest = digests.get(planned.file.as_str())?;
                let id = planned.mutant.id.as_str().to_owned();
                Some((
                    id.clone(),
                    PlannedCheck {
                        file: planned.file.clone(),
                        source_sha256: (*digest).to_owned(),
                        mutant: TypecheckMutant {
                            id,
                            start: planned.mutant.span.0,
                            end: planned.mutant.span.1,
                            replacement: planned.mutant.replacement.clone(),
                        },
                    },
                ))
            })
            .collect();
        Self {
            checker,
            root: root.to_path_buf(),
            planned,
            request_mutants: REQUEST_MUTANTS,
            record: Mutex::default(),
        }
    }

    /// The same check with requests of at most `limit` mutants.
    #[cfg(test)]
    pub const fn with_request_mutants(mut self, limit: usize) -> Self {
        self.request_mutants = limit;
        self
    }

    /// Takes the record of the finished check. A run that asked for no check
    /// has an empty record.
    fn take_record(&self) -> PrecheckRecord {
        std::mem::take(&mut *self.record.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// The files of `candidates` with their mutants, the file with the most
    /// estimated test time first. Files with equal time sort by path.
    fn files(&self, candidates: &[PrecheckCandidate]) -> Vec<TypecheckFile> {
        let mut groups: FxHashMap<&str, (u64, TypecheckFile)> = FxHashMap::default();
        for candidate in candidates {
            let Some(planned) = self.planned.get(&candidate.id) else {
                continue;
            };
            let (saved_ms, file) = groups.entry(&planned.file).or_insert_with(|| {
                let file = TypecheckFile {
                    path: planned.file.clone(),
                    source_sha256: planned.source_sha256.clone(),
                    mutants: Vec::new(),
                };
                (0, file)
            });
            *saved_ms = saved_ms.saturating_add(candidate.test_ms);
            file.mutants.push(planned.mutant.clone());
        }
        let mut groups: Vec<(u64, TypecheckFile)> = groups.into_values().collect();
        groups.sort_by(|(left_ms, left), (right_ms, right)| {
            right_ms
                .cmp(left_ms)
                .then_with(|| left.path.cmp(&right.path))
        });
        groups.into_iter().map(|(_, file)| file).collect()
    }
}

/// Splits `files` into requests of at most `limit` mutants, in order. A file
/// with more mutants than a request has left continues in the next request.
fn requests(files: Vec<TypecheckFile>, limit: usize) -> Vec<Vec<TypecheckFile>> {
    let mut requests: Vec<Vec<TypecheckFile>> = Vec::new();
    let mut room = 0;
    for mut file in files {
        while !file.mutants.is_empty() {
            if room == 0 {
                requests.push(Vec::new());
                room = limit;
            }
            let rest = file.mutants.split_off(room.min(file.mutants.len()));
            let mutants = std::mem::replace(&mut file.mutants, rest);
            room -= mutants.len();
            if let Some(request) = requests.last_mut() {
                request.push(TypecheckFile {
                    path: file.path.clone(),
                    source_sha256: file.source_sha256.clone(),
                    mutants,
                });
            }
        }
    }
    requests
}

fn failed_finding(message: &str) -> MutationRunFinding {
    MutationRunFinding {
        code: "typecheck-before-tests-failed".to_owned(),
        message: format!(
            "the type check before the tests failed, so each mutant without a result ran its tests: {message}"
        ),
        mutant_id: None,
        stderr_tail: None,
    }
}

impl MutantPrecheck for TypecheckPrecheck {
    fn uncompilable(
        &self,
        candidates: &[PrecheckCandidate],
        halted: &dyn Fn() -> bool,
    ) -> FxHashSet<String> {
        let started = Instant::now();
        let mut record = PrecheckRecord::default();
        for request in requests(self.files(candidates), self.request_mutants) {
            if halted() {
                break;
            }
            match self.checker.check(&self.root, &request) {
                Ok(outcomes) => record.outcomes.extend(
                    outcomes
                        .into_iter()
                        .filter(|(_, outcome)| !matches!(outcome, TypecheckOutcome::Unchecked(_))),
                ),
                Err(message) => {
                    record.finding = Some(failed_finding(&message));
                    break;
                }
            }
        }
        record.unchecked = candidates
            .iter()
            .filter(|candidate| !record.decided(&candidate.id))
            .count();
        record.elapsed = started.elapsed();
        let uncompilable = record
            .outcomes
            .iter()
            .filter(|(_, outcome)| matches!(outcome, TypecheckOutcome::CompileError(_)))
            .map(|(id, _)| id.clone())
            .collect();
        *self.record.lock().unwrap_or_else(PoisonError::into_inner) = record;
        uncompilable
    }
}

/// Type-checks the survivors of a run with the check `mode`, and adds the
/// facts of the check before the tests. A mutant with a result from before
/// its tests is not checked again. The second value is the finding of a
/// check before the tests that failed. That finding leaves the run complete,
/// because the check of the survivors reads the mutants without a result.
pub fn typecheck_after_tests(
    mode: TypecheckMode,
    before: Option<&TypecheckPrecheck>,
    (checker, root, plan): (&dyn Typechecker, &Path, &MutationPlan),
    results: &mut [MutantResult],
) -> (TypecheckStep, Option<MutationRunFinding>) {
    let record = (mode == TypecheckMode::All)
        .then(|| before.map_or_else(Default::default, TypecheckPrecheck::take_record));
    let hinted = record.as_ref().map_or(0, |record| record.apply(results));
    let mut step = typecheck_survivors(
        mode.is_on().then_some(checker),
        root,
        plan,
        record.as_ref(),
        results,
    );
    if let Some(output) = &mut step.output {
        output.mode = Some(mode);
        if let Some(record) = &record {
            output.hinted += hinted;
            output.prechecked = Some(record.checked());
            output.compile_errors_before_tests = Some(record.compile_errors());
            output.unchecked_before_tests = Some(record.unchecked);
            output.precheck_ms =
                Some(u64::try_from(record.elapsed.as_millis()).unwrap_or(u64::MAX));
        }
    }
    if let Some(record) = &record {
        step.elapsed += record.elapsed;
    }
    (step, record.and_then(|record| record.finding))
}
