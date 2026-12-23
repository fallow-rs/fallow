//! `fallow mutation tasks`: the open tasks of a saved report as one batch.
//! A task is a `survived` or `no_coverage` mutant with the source lines
//! before and after the mutation. It reads files and instruments source text
//! in memory. It never executes code.
//!
//! The source lines come from the current file, with the freshness rule of
//! `inspect`: a file without the digest of the report gives a stale task
//! without code.
//!
//! An open authored mutant (`--mutants`) is a task too. The report holds no
//! text of its patch, so its lines need the authored mutants document of
//! the run; without it, the task is stale with `patch-missing`.

use std::collections::BTreeMap;

use std::path::Path;

use fallow_engine::mutation::{Operator, OperatorTier};
use fallow_output::{
    MutantStatus, MutationScopeKind, MutationTask, MutationTaskCoveringFile, MutationTaskWitness,
    MutationTasksOutput, MutationTasksSchemaVersion, MutationTasksScope, MutationTasksSummary,
};
use fallow_types::envelope::ToolVersion;

use crate::mutation_authored_saved::{AuthoredDocument, authored_code, authored_ref};

use crate::mutation_inspect::{
    SavedMutant, SavedReport, SavedWitness, mutant_code_and_logger, report_input_error,
    report_relative_path, sha256_hex,
};

/// The current bytes of one file and their digest. `None` for a file that
/// cannot be read.
type CurrentFile = Option<(Vec<u8>, String)>;

/// Builds the open tasks of `report` against the files below `root`. The
/// report does not know its own path, so the caller adds `recheck`.
/// `document` holds the authored mutants document of the run, by `id`.
///
/// # Errors
///
/// Returns an error for a plan document, which has no test results, and for
/// a mutant path that leaves the project root.
pub fn tasks(
    report: &SavedReport,
    root: &Path,
    document: &AuthoredDocument,
    witness_values: &dyn Fn(&str, &str) -> Option<CachedWitnessValues>,
) -> Result<MutationTasksOutput, fallow_output::ProgrammaticError> {
    if report.kind.as_deref() == Some("mutation-plan") {
        return Err(report_input_error(
            "the file is a mutation plan, which has no test results; pass a saved `fallow mutation --format json` report",
        ));
    }
    let mut files: BTreeMap<&str, CurrentFile> = BTreeMap::new();
    let mut ranked_tasks: Vec<(OperatorTier, Option<u32>, MutationTask)> = Vec::new();
    for mutant in report.mutants.iter().filter(|mutant| is_open(mutant)) {
        let relative = report_relative_path(&mutant.file)?;
        let current = files.entry(mutant.file.as_str()).or_insert_with(|| {
            crate::mutation_inspect::read_report_source(root, relative).map(|bytes| {
                let digest = sha256_hex(&bytes);
                (bytes, digest)
            })
        });
        let (mut task, in_logger_call) = task(report, mutant, current.as_ref());
        // A stale task describes older code, so it gets no cached values.
        let fresh = task.stale_reason.is_none();
        task.witness = mutant.witness.as_ref().map(|witness| {
            task_witness(&mutant.mutant_id, witness, &|mutant_id, input_id| {
                fresh.then(|| witness_values(mutant_id, input_id)).flatten()
            })
        });
        let tier = task_priority_tier(&task.operator, in_logger_call);
        ranked_tasks.push((tier, mutant.rank, task));
    }
    let authored = report
        .authored
        .as_ref()
        .map(crate::mutation_authored_saved::SavedAuthored::entries)
        .unwrap_or_default();
    for entry in authored
        .iter()
        .filter(|entry| crate::mutation_authored_saved::is_open(entry))
    {
        let relative = report_relative_path(&entry.file)?;
        let current = files.entry(entry.file.as_str()).or_insert_with(|| {
            crate::mutation_inspect::read_report_source(root, relative).map(|bytes| {
                let digest = sha256_hex(&bytes);
                (bytes, digest)
            })
        });
        if let Some(authored) =
            authored_task(report, entry, document.get(&entry.id), current.as_ref())
        {
            ranked_tasks.push((OperatorTier::Behavioral, None, authored));
        }
    }
    ranked_tasks.sort_by(
        |(left_tier, left_rank, left), (right_tier, right_rank, right)| {
            (
                *left_tier,
                left_rank.unwrap_or(u32::MAX),
                &left.file,
                left.line,
                left.column,
                &left.mutant_id,
            )
                .cmp(&(
                    *right_tier,
                    right_rank.unwrap_or(u32::MAX),
                    &right.file,
                    right.line,
                    right.column,
                    &right.mutant_id,
                ))
        },
    );
    let tasks: Vec<MutationTask> = ranked_tasks.into_iter().map(|(_, _, task)| task).collect();
    Ok(MutationTasksOutput {
        id_epoch: report.epoch(),
        schema_version: MutationTasksSchemaVersion::V1,
        version: ToolVersion(env!("CARGO_PKG_VERSION").to_owned()),
        report_completion: report
            .completion
            .as_ref()
            .map(|completion| completion.status),
        scope: run_scope(report),
        retry_scope: report.retry_scope,
        summary: summary(&tasks),
        tasks,
    })
}

/// The scope of the run of `report`, with the paths of its mutated files: each
/// file with a mutant that has a run result. A `pruned` or `pending` mutant
/// has no run result, so a file with only such mutants is not listed. Each
/// task file is listed. `None` for a report without a scope, or with a scope
/// kind that this build does not know.
fn run_scope(report: &SavedReport) -> Option<MutationTasksScope> {
    let saved = report.scope.as_ref()?;
    let kind = match saved.kind.as_str() {
        "changed" => MutationScopeKind::Changed,
        "all" => MutationScopeKind::All,
        "paths" => MutationScopeKind::Paths,
        _ => return None,
    };
    let authored = report
        .authored
        .as_ref()
        .map(crate::mutation_authored_saved::SavedAuthored::entries)
        .unwrap_or_default();
    let files: std::collections::BTreeSet<&str> = report
        .mutants
        .iter()
        .filter(|mutant| has_run_result(mutant))
        .map(|mutant| mutant.file.as_str())
        .chain(
            authored
                .iter()
                .filter(|entry| {
                    entry.result.is_some()
                        && !matches!(
                            entry.status,
                            fallow_output::AuthoredMutantStatus::Pruned
                                | fallow_output::AuthoredMutantStatus::Pending
                        )
                })
                .map(|entry| entry.file.as_str()),
        )
        .collect();
    Some(MutationTasksScope {
        kind,
        base_ref: saved.base_ref.clone(),
        files: files.into_iter().map(str::to_owned).collect(),
    })
}

fn has_run_result(mutant: &SavedMutant) -> bool {
    !matches!(
        mutant.status,
        None | Some(MutantStatus::Pruned | MutantStatus::Pending)
    )
}

/// The cached values of a witness: the arguments and the result of each side.
pub type CachedWitnessValues = (
    Vec<serde_json::Value>,
    fallow_output::MutationWitnessSide,
    fallow_output::MutationWitnessSide,
);

/// The witness of a task: the reference of the report, the replay command,
/// and the values of a witness when the local cache still has them.
fn task_witness(
    mutant_id: &str,
    witness: &SavedWitness,
    witness_values: &dyn Fn(&str, &str) -> Option<CachedWitnessValues>,
) -> MutationTaskWitness {
    let values = (witness.verdict == fallow_output::MutationReplayVerdict::Witness)
        .then_some(witness.input_id.as_deref())
        .flatten()
        .and_then(|input_id| witness_values(mutant_id, input_id));
    let (args, original, mutant) = match values {
        Some((args, original, mutant)) => (Some(args), Some(original), Some(mutant)),
        None => (None, None, None),
    };
    MutationTaskWitness {
        verdict: witness.verdict,
        input_id: witness.input_id.clone(),
        inputs_checked: witness.inputs_checked,
        reason: witness.reason.clone(),
        replay_command: format!("fallow mutation inspect {mutant_id} --replay"),
        args,
        original,
        mutant,
    }
}

/// A survived or uncovered mutant. A `reverted-change` mutant is no task:
/// it reports a change of the code, and the `reverted_changes` section of
/// the run report holds its result.
fn is_open(mutant: &SavedMutant) -> bool {
    matches!(
        mutant.status,
        Some(MutantStatus::Survived | MutantStatus::NoCoverage)
    ) && mutant.operator != fallow_output::REVERTED_CHANGE_OPERATOR
}

fn task_priority_tier(operator: &str, in_logger_call: bool) -> OperatorTier {
    if in_logger_call {
        return OperatorTier::LoggerNoise;
    }
    Operator::from_name(operator).map_or(OperatorTier::Behavioral, Operator::priority_tier)
}

fn task(
    report: &SavedReport,
    mutant: &SavedMutant,
    current: Option<&(Vec<u8>, String)>,
) -> (MutationTask, bool) {
    let saved_file = report.saved_file(&mutant.file);
    let code = report.check_epoch().and_then(|()| {
        mutant_code_and_logger(
            current.map(|(bytes, _)| bytes.as_slice()),
            current.map(|(_, digest)| digest.as_str()),
            saved_file.map(|file| file.source_sha256.as_str()),
            mutant,
        )
    });
    let static_test_files = saved_file.map_or(&[][..], |file| file.static_test_files.as_slice());
    let (covering_test_files, covering_tests) =
        covering_files(&mutant.covering_tests, static_test_files);
    let (original_lines, mutated_lines, stale_reason, reproduced_in_logger_call) = match code {
        Ok((code, in_logger_call)) => (
            Some(code.original_lines),
            Some(code.mutated_lines),
            None,
            in_logger_call,
        ),
        Err(reason) => (None, None, Some(reason), false),
    };
    let in_logger_call = mutant.in_logger_call || reproduced_in_logger_call;
    (
        MutationTask {
            mutant_id: mutant.mutant_id.clone(),
            file: mutant.file.clone(),
            line: mutant.line,
            column: mutant.column,
            operator: mutant.operator.clone(),
            function: mutant.function.clone(),
            status: mutant.status.unwrap_or(MutantStatus::Survived),
            original_lines,
            mutated_lines,
            equivalence_hint: mutant.equivalence_hint,
            stale_reason,
            covering_test_files,
            covering_tests,
            recheck: None,
            test_reach: mutant.test_reach.clone(),
            witness: None,
            cause: mutant.cause.clone(),
            authored: None,
        },
        in_logger_call,
    )
}

/// The task of an open authored mutant. `None` for an entry without a run
/// result or with a status that is no task.
fn authored_task(
    report: &SavedReport,
    entry: &fallow_output::AuthoredMutantResult,
    spec: Option<&crate::AuthoredMutantSpec>,
    current: Option<&(Vec<u8>, String)>,
) -> Option<MutationTask> {
    let result = entry.result.as_ref()?;
    let status = crate::mutation_authored_saved::mutant_status(entry.status)?;
    let code = report.check_epoch().and_then(|()| {
        authored_code(
            current.map(|(bytes, _)| bytes.as_slice()),
            current.map(|(_, digest)| digest.as_str()),
            entry,
            spec,
        )
    });
    let (original_lines, mutated_lines, stale_reason) = match code {
        Ok((_, code)) => (Some(code.original_lines), Some(code.mutated_lines), None),
        Err(reason) => (None, None, Some(reason)),
    };
    let static_test_files = report
        .saved_file(&entry.file)
        .map_or(&[][..], |file| file.static_test_files.as_slice());
    let (covering_test_files, covering_tests) =
        covering_files(&result.covering_tests, static_test_files);
    Some(MutationTask {
        mutant_id: result.mutant_id.clone(),
        file: entry.file.clone(),
        line: result.line,
        column: result.column,
        operator: "authored".to_owned(),
        function: result.function.clone(),
        status,
        original_lines,
        mutated_lines,
        equivalence_hint: None,
        stale_reason,
        covering_test_files,
        covering_tests,
        recheck: None,
        test_reach: None,
        witness: None,
        cause: None,
        authored: Some(authored_ref(entry)),
    })
}

/// The covering test files as sorted paths, and as test counts with the
/// highest count first. Files with an equal count stay in path order. An id
/// without a test file (see [`test_file_of`]) counts for no file.
fn covering_files(
    test_ids: &[String],
    static_test_files: &[String],
) -> (Vec<String>, Vec<MutationTaskCoveringFile>) {
    let mut counts: BTreeMap<String, u32> = BTreeMap::new();
    for file in test_ids
        .iter()
        .filter_map(|id| test_file_of(id, static_test_files))
    {
        *counts.entry(file).or_default() += 1;
    }
    let files = counts.keys().cloned().collect();
    let mut ranked: Vec<MutationTaskCoveringFile> = counts
        .into_iter()
        .map(|(file, tests)| MutationTaskCoveringFile { file, tests })
        .collect();
    ranked.sort_by_key(|entry| std::cmp::Reverse(entry.tests));
    (files, ranked)
}

/// The test files of the covering test ids, sorted and unique.
pub fn covering_test_files(test_ids: &[String], static_test_files: &[String]) -> Vec<String> {
    covering_files(test_ids, static_test_files).0
}

/// The test file of one test id. An id is `<file>::<name>`, or
/// `<project>::<file>::<name>` in a Vitest workspace with more than one
/// project. A static test file at the start of the id wins, then one after a
/// `::`, because a test title can also hold a file name. Otherwise the file is
/// the first `::` part with a JavaScript or TypeScript extension. An id
/// without such a part gives no file.
pub fn test_file_of(id: &str, static_test_files: &[String]) -> Option<String> {
    static_test_files
        .iter()
        .find(|file| id.starts_with(&format!("{file}::")))
        .or_else(|| {
            static_test_files
                .iter()
                .find(|file| id.contains(&format!("::{file}::")))
        })
        .cloned()
        .or_else(|| {
            id.split("::")
                .find(|part| is_script_path(part))
                .map(str::to_owned)
        })
}

/// The extensions of a test file that a supported runner loads.
const SCRIPT_EXTENSIONS: &[&str] = &[
    "js", "jsx", "ts", "tsx", "mjs", "cjs", "mts", "cts", "vue", "svelte",
];

fn is_script_path(part: &str) -> bool {
    Path::new(part)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| SCRIPT_EXTENSIONS.contains(&extension))
}

fn summary(tasks: &[MutationTask]) -> MutationTasksSummary {
    let count = |status: MutantStatus| tasks.iter().filter(|task| task.status == status).count();
    MutationTasksSummary {
        tasks: tasks.len(),
        survived: count(MutantStatus::Survived),
        no_coverage: count(MutantStatus::NoCoverage),
        stale: tasks
            .iter()
            .filter(|task| task.stale_reason.is_some())
            .count(),
    }
}
