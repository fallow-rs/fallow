//! `fallow mutation --recheck`: rerun mutants of a saved report against the
//! current tests. The selection comes from the report: the ids of
//! `--mutant`, else each `survived` and `no_coverage` mutant. Each selected
//! file must still have the digest of the report, and the run allows a
//! dirty worktree only for test files, so the result proves a change of the
//! tests only. The report of the run merges the earlier results of the
//! mutants that the recheck did not select (see `merge`).
//!
//! An authored mutant (`--mutants`) runs again only with the authored
//! mutants document of the run: its entry must have the `patch_sha256` of
//! the report, and its file the `source_sha256` of the report. The report
//! keeps the earlier result of each other authored mutant.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use fallow_mutation_runner::AuthoredMutantSpec;
use fallow_output::ProgrammaticError;
use fallow_output::{
    AuthoredMutantResult, AuthoredNotAppliedReason, MutantStatus, MutationAuthoredOutput,
    MutationRecheck, MutationRecheckMutant, MutationRecheckOutcome, MutationReport,
};

use crate::mutation_authored_saved::{AuthoredDocument, check_patch, mutant_status};

use crate::mutation_inspect::{
    SavedMutant, SavedReport, parse_saved_report, read_report_bytes, report_input_error,
    report_relative_path, sha256_hex,
};

/// The exit code of invalid input.
const INPUT_EXIT_CODE: u8 = 2;

/// One selected mutant with its status in the earlier report.
#[derive(Debug)]
struct Selected {
    mutant_id: String,
    file: String,
    line: u32,
    previous_status: MutantStatus,
}

/// One selected authored mutant: its document entry, bound to the source
/// digest of the report, and its earlier report entry.
#[derive(Debug)]
struct SelectedAuthored {
    spec: AuthoredMutantSpec,
    entry: AuthoredMutantResult,
}

/// The mutants of a recheck and the facts of the earlier report.
#[derive(Debug)]
pub struct Selection {
    /// The project root of the report paths.
    root: PathBuf,
    report_sha256: String,
    mutants: Vec<Selected>,
    authored: Vec<SelectedAuthored>,
    /// Each authored entry of the earlier report.
    previous_authored: Vec<AuthoredMutantResult>,
    /// The static test files of each file of the earlier report.
    static_test_files: rustc_hash::FxHashMap<String, Vec<String>>,
    previous: merge::Previous,
}

impl Selection {
    /// The ids of the selected mutants, for the run options. The id of an
    /// authored mutant hashes its file, entry, region and texts, so the
    /// unchanged file and patch give the id of the report.
    pub fn mutant_ids(&self) -> Vec<String> {
        self.mutants
            .iter()
            .map(|mutant| mutant.mutant_id.clone())
            .chain(
                self.authored
                    .iter()
                    .filter_map(|selected| Some(selected.entry.result.as_ref()?.mutant_id.clone())),
            )
            .collect()
    }

    /// The document entries of the selected authored mutants, for the run
    /// options.
    pub fn authored_specs(&self) -> Vec<AuthoredMutantSpec> {
        self.authored
            .iter()
            .map(|selected| selected.spec.clone())
            .collect()
    }

    /// The absolute paths of the selected files, for the run scope.
    pub fn files(&self) -> Vec<PathBuf> {
        let files: BTreeSet<&str> = self
            .mutants
            .iter()
            .map(|mutant| mutant.file.as_str())
            .chain(
                self.authored
                    .iter()
                    .map(|selected| selected.entry.file.as_str()),
            )
            .collect();
        files.into_iter().map(|file| self.root.join(file)).collect()
    }

    /// Gives each mutant of `report` that the recheck did not select its
    /// result from the earlier report, while its file is unchanged, and
    /// returns the recheck facts of the merged report.
    pub fn merge_into(&self, report: &mut MutationReport) -> MutationRecheck {
        let selected: rustc_hash::FxHashSet<&str> = self
            .mutants
            .iter()
            .map(|mutant| mutant.mutant_id.as_str())
            .collect();
        let mut merged = merge::merge(report, &self.previous, &selected, &self.root);
        self.merge_authored(report, &mut merged);
        self.section(report, merged)
    }

    /// Gives the report the earlier entry of each authored mutant that the
    /// recheck did not select. An entry whose file changed loses its earlier
    /// result, and its file joins the stale files. A kill whose test file no
    /// longer exists does not carry, as for an operator mutant. `carried`
    /// counts the entries with a run result.
    fn merge_authored(&self, report: &mut MutationReport, merged: &mut merge::Merged) {
        if self.previous_authored.is_empty() {
            return;
        }
        let selected: BTreeSet<&str> = self
            .authored
            .iter()
            .map(|selected| selected.entry.id.as_str())
            .collect();
        let mut digests: std::collections::BTreeMap<&str, Option<String>> =
            std::collections::BTreeMap::new();
        let mut stale: BTreeSet<String> = merged.stale_files.iter().cloned().collect();
        let mut entries = report
            .authored
            .take()
            .map(|authored| authored.mutants)
            .unwrap_or_default();
        for earlier in &self.previous_authored {
            if selected.contains(earlier.id.as_str()) {
                continue;
            }
            let Some(expected) = earlier.source_sha256.as_deref() else {
                entries.push(earlier.clone());
                continue;
            };
            let current = digests.entry(earlier.file.as_str()).or_insert_with(|| {
                report_relative_path(&earlier.file)
                    .ok()
                    .and_then(|relative| {
                        crate::mutation_inspect::read_report_source(&self.root, relative)
                    })
                    .map(|bytes| sha256_hex(&bytes))
            });
            if current.as_deref() != Some(expected) {
                stale.insert(earlier.file.clone());
            } else if self.kill_holds(earlier) {
                entries.push(earlier.clone());
                merged.carried += usize::from(earlier.result.is_some());
            }
        }
        entries.sort_by(|left, right| left.id.cmp(&right.id));
        merged.stale_files = stale.into_iter().collect();
        report.authored = (!entries.is_empty()).then(|| MutationAuthoredOutput::new(entries));
    }

    /// The recheck facts of `report`, the run of the selected mutants.
    fn section(&self, report: &MutationReport, merged: merge::Merged) -> MutationRecheck {
        let fails_on_original = !report.baseline_failures.is_empty();
        let mut mutants: Vec<MutationRecheckMutant> = self
            .mutants
            .iter()
            .filter_map(|selected| {
                let result = report
                    .mutants
                    .iter()
                    .find(|result| result.location.mutant_id == selected.mutant_id)?;
                Some(MutationRecheckMutant {
                    mutant_id: selected.mutant_id.clone(),
                    file: selected.file.clone(),
                    line: selected.line,
                    previous_status: selected.previous_status,
                    status: result.status,
                    outcome: outcome(result.status, fails_on_original),
                    authored_id: None,
                })
            })
            .chain(self.authored_section(report, fails_on_original))
            .collect();
        mutants.sort_by(|left, right| {
            (&left.file, left.line, &left.mutant_id).cmp(&(
                &right.file,
                right.line,
                &right.mutant_id,
            ))
        });
        let count = |outcome: MutationRecheckOutcome| {
            mutants
                .iter()
                .filter(|mutant| mutant.outcome == outcome)
                .count()
        };
        MutationRecheck {
            report_sha256: self.report_sha256.clone(),
            killed: count(MutationRecheckOutcome::Killed),
            survived: count(MutationRecheckOutcome::Survived),
            no_coverage: count(MutationRecheckOutcome::NoCoverage),
            tests_fail_on_original: count(MutationRecheckOutcome::TestsFailOnOriginal),
            unsettled: count(MutationRecheckOutcome::Unsettled),
            mutants,
            carried: merged.carried,
            stale_files: merged.stale_files,
        }
    }
}

impl Selection {
    /// Whether the test file of the killing test of a `killed` or `timeout`
    /// authored entry still exists, as for an operator mutant.
    fn kill_holds(&self, entry: &AuthoredMutantResult) -> bool {
        if !matches!(
            entry.status,
            fallow_output::AuthoredMutantStatus::Killed
                | fallow_output::AuthoredMutantStatus::Timeout
        ) {
            return true;
        }
        let static_test_files = self
            .static_test_files
            .get(&entry.file)
            .map_or(&[][..], Vec::as_slice);
        merge::test_files_exist(
            &self.root,
            entry
                .result
                .as_ref()
                .and_then(|result| result.killed_by.as_ref())
                .into_iter(),
            static_test_files,
        )
    }

    /// The recheck facts of the selected authored mutants.
    fn authored_section(
        &self,
        report: &MutationReport,
        fails_on_original: bool,
    ) -> Vec<MutationRecheckMutant> {
        let entries = report
            .authored
            .as_ref()
            .map_or(&[][..], |authored| authored.mutants.as_slice());
        self.authored
            .iter()
            .filter_map(|selected| {
                let earlier = selected.entry.result.as_ref()?;
                let now = entries.iter().find(|entry| entry.id == selected.entry.id)?;
                let status = authored_run_status(now);
                Some(MutationRecheckMutant {
                    mutant_id: earlier.mutant_id.clone(),
                    file: selected.entry.file.clone(),
                    line: earlier.line,
                    previous_status: mutant_status(selected.entry.status)
                        .unwrap_or(MutantStatus::Survived),
                    status,
                    outcome: outcome(status, fails_on_original),
                    authored_id: Some(selected.entry.id.clone()),
                })
            })
            .collect()
    }
}

/// The mutant status of a rechecked authored mutant. A recheck checks the
/// patch and the source digest first, so an edit that does not apply now
/// failed its type check (`compile_error`) or lost its switch host
/// (`runtime_error`). Both give the outcome `unsettled`.
fn authored_run_status(entry: &AuthoredMutantResult) -> MutantStatus {
    mutant_status(entry.status).unwrap_or(match entry.reason {
        Some(AuthoredNotAppliedReason::TypeError) => MutantStatus::CompileError,
        _ => MutantStatus::RuntimeError,
    })
}

/// The outcome of one mutant. A failing test on the original code proves no
/// survivor, so a mutant without a kill then has that outcome.
const fn outcome(status: MutantStatus, fails_on_original: bool) -> MutationRecheckOutcome {
    match status {
        MutantStatus::Killed | MutantStatus::Timeout => MutationRecheckOutcome::Killed,
        _ if fails_on_original => MutationRecheckOutcome::TestsFailOnOriginal,
        MutantStatus::Survived => MutationRecheckOutcome::Survived,
        MutantStatus::NoCoverage => MutationRecheckOutcome::NoCoverage,
        _ => MutationRecheckOutcome::Unsettled,
    }
}

/// A survived or uncovered mutant that a recheck can run. A
/// `reverted-change` mutant needs the base text of a changed scope, which a
/// recheck does not read, so the merge carries its earlier result instead.
fn is_open(mutant: &SavedMutant) -> bool {
    matches!(
        mutant.status,
        Some(MutantStatus::Survived | MutantStatus::NoCoverage)
    ) && !is_reverted_change(mutant)
}

fn is_reverted_change(mutant: &SavedMutant) -> bool {
    mutant.operator == fallow_output::REVERTED_CHANGE_OPERATOR
}

fn recheck_error(code: &str, message: impl Into<String>) -> ProgrammaticError {
    ProgrammaticError::new(message, INPUT_EXIT_CODE)
        .with_code(code)
        .with_context("mutation.recheck")
}

/// Selects the mutants of a recheck from the saved report at `path`.
/// `document` holds the authored mutants document of `--mutants`, by `id`.
/// An id of `ids` can name an authored mutant by its entry `id` or its
/// `mutant_id`. Without ids, the recheck selects each open authored mutant
/// when the command has a document.
///
/// # Errors
///
/// Returns an exit-2 error for a report that does not parse or is a plan,
/// an id that the report does not have, a selection without a mutant, a
/// selected file that changed after the report, and a selected authored
/// mutant without its document entry or with another patch.
pub fn select(
    path: &Path,
    root: &Path,
    ids: &[String],
    document: Option<&AuthoredDocument>,
) -> Result<Selection, ProgrammaticError> {
    let bytes = read_report_bytes(path)?;
    let report = parse_saved_report(&bytes)?;
    fallow_mutation_runner::mutation::id_epoch::require_current(
        report.id_epoch,
        "--recheck report",
    )?;
    if report.kind.as_deref() == Some("mutation-plan") {
        return Err(report_input_error(
            "the file is a mutation plan, which has no test results; pass a saved `fallow mutation --format json` report",
        ));
    }
    let previous_authored = report
        .authored
        .as_ref()
        .map(crate::mutation_authored_saved::SavedAuthored::entries)
        .unwrap_or_default();
    let (operator_ids, authored_entries) = split_ids(&report, &previous_authored, ids);
    let chosen = if ids.is_empty() || !operator_ids.is_empty() {
        chosen_mutants(&report, &operator_ids)?
    } else {
        Vec::new()
    };
    let authored = chosen_authored(&previous_authored, &authored_entries, ids, document)?;
    if chosen.is_empty() && authored.is_empty() {
        return Err(nothing_to_recheck(&previous_authored, document));
    }
    let mut files: Vec<&str> = chosen.iter().map(|mutant| mutant.file.as_str()).collect();
    files.sort_unstable();
    files.dedup();
    for file in files {
        guard_unchanged(&report, root, file)?;
    }
    for selected in &authored {
        guard_authored_unchanged(&selected.entry, root)?;
    }
    Ok(Selection {
        root: root.to_path_buf(),
        report_sha256: sha256_hex(&bytes),
        previous: merge::Previous::parse(&bytes),
        authored,
        previous_authored,
        static_test_files: report
            .files
            .iter()
            .map(|file| (file.path.clone(), file.static_test_files.clone()))
            .collect(),
        mutants: chosen
            .into_iter()
            .map(|mutant| Selected {
                mutant_id: mutant.mutant_id.clone(),
                file: mutant.file.clone(),
                line: mutant.line,
                previous_status: mutant.status.unwrap_or(MutantStatus::Survived),
            })
            .collect(),
    })
}

/// The ids of `ids` that name no authored mutant, and the authored entries
/// that `ids` names by entry `id` or by `mutant_id`. An operator mutant id
/// wins over an authored entry id of the same text.
fn split_ids(
    report: &SavedReport,
    authored: &[AuthoredMutantResult],
    ids: &[String],
) -> (Vec<String>, Vec<AuthoredMutantResult>) {
    let mut operator_ids = Vec::new();
    let mut entries: Vec<AuthoredMutantResult> = Vec::new();
    for id in ids {
        let operator = report.mutants.iter().any(|mutant| &mutant.mutant_id == id);
        let entry = authored.iter().find(|entry| {
            &entry.id == id
                || entry
                    .result
                    .as_ref()
                    .is_some_and(|result| &result.mutant_id == id)
        });
        match entry {
            Some(entry) if !operator => {
                if !entries.iter().any(|known| known.id == entry.id) {
                    entries.push(entry.clone());
                }
            }
            _ => operator_ids.push(id.clone()),
        }
    }
    (operator_ids, entries)
}

/// The authored mutants of a recheck: the named entries, or without ids each
/// open entry when the command has a document. Each one needs a run result
/// and its document entry with the patch of the report. The run binds the
/// entry to the source digest of the report.
fn chosen_authored(
    previous: &[AuthoredMutantResult],
    named: &[AuthoredMutantResult],
    ids: &[String],
    document: Option<&AuthoredDocument>,
) -> Result<Vec<SelectedAuthored>, ProgrammaticError> {
    let entries: Vec<&AuthoredMutantResult> = if ids.is_empty() {
        if document.is_none() {
            return Ok(Vec::new());
        }
        previous
            .iter()
            .filter(|entry| crate::mutation_authored_saved::is_open(entry))
            .collect()
    } else {
        named.iter().collect()
    };
    entries
        .into_iter()
        .map(|entry| {
            if entry.result.is_none() {
                return Err(recheck_error(
                    "FALLOW_MUTATION_UNKNOWN_MUTANT",
                    format!(
                        "the authored mutant `{}` did not run: its status is `does_not_apply`",
                        entry.id
                    ),
                )
                .with_help("fix the entry, then run `fallow mutation --mutants <file>` again"));
            }
            let spec = document.and_then(|document| document.get(&entry.id));
            check_patch(entry, spec).map_err(|reason| authored_patch_error(entry, reason))?;
            let mut spec = spec.cloned().ok_or_else(|| {
                authored_patch_error(entry, fallow_output::MutationStaleReason::PatchMissing)
            })?;
            if spec
                .source_sha256
                .as_deref()
                .is_some_and(|digest| entry.source_sha256.as_deref() != Some(digest))
            {
                return Err(recheck_error(
                    "FALLOW_MUTATION_SOURCE_CHANGED",
                    format!(
                        "the source_sha256 of the document entry `{}` is not the source_sha256 of the report",
                        entry.id
                    ),
                )
                .with_help(
                    "a recheck runs the entry on the file of the report; remove the source_sha256 of the entry, or run `fallow mutation --mutants <file>` again",
                ));
            }
            spec.source_sha256.clone_from(&entry.source_sha256);
            Ok(SelectedAuthored {
                spec,
                entry: entry.clone(),
            })
        })
        .collect()
}

fn authored_patch_error(
    entry: &AuthoredMutantResult,
    reason: fallow_output::MutationStaleReason,
) -> ProgrammaticError {
    let message = if reason == fallow_output::MutationStaleReason::PatchMissing {
        format!(
            "the report holds no text of the authored mutant `{}`, and no authored mutants document has its entry",
            entry.id
        )
    } else {
        format!(
            "the document entry `{}` is not the patch of the report: its patch_sha256 differs",
            entry.id
        )
    };
    ProgrammaticError::new(message, INPUT_EXIT_CODE)
        .with_code("FALLOW_MUTATION_AUTHORED_INVALID")
        .with_context("mutation.mutants")
        .with_help(
            "pass the authored mutants document of the run with --mutants <file>; for a changed patch, run `fallow mutation --mutants <file>` again",
        )
}

/// The error of a recheck without an open mutant. Open authored mutants
/// need the document of the run, so the help names `--mutants`.
fn nothing_to_recheck(
    previous: &[AuthoredMutantResult],
    document: Option<&AuthoredDocument>,
) -> ProgrammaticError {
    let error = recheck_error(
        "FALLOW_MUTATION_NOTHING_TO_RECHECK",
        "the report has no open task: no mutant survived and each mutant has coverage",
    );
    if document.is_none() && previous.iter().any(crate::mutation_authored_saved::is_open) {
        return error.with_help(
            "the report has open authored mutants; pass the authored mutants document of the run with --mutants <file> to recheck them",
        );
    }
    error
}

/// Refuses an authored mutant whose file changed after the report.
fn guard_authored_unchanged(
    entry: &AuthoredMutantResult,
    root: &Path,
) -> Result<(), ProgrammaticError> {
    let relative = report_relative_path(&entry.file)?;
    let current =
        crate::mutation_inspect::read_report_source(root, relative).map(|bytes| sha256_hex(&bytes));
    if entry.source_sha256.is_some() && current == entry.source_sha256 {
        return Ok(());
    }
    Err(recheck_error(
        "FALLOW_MUTATION_SOURCE_CHANGED",
        format!(
            "`{}` changed after the report, so the authored mutant `{}` does not apply as it ran",
            entry.file, entry.id
        ),
    )
    .with_help(
        "a recheck proves a change of the tests only; run `fallow mutation --mutants <file>` again for new results",
    ))
}

/// The selected operator mutants: the mutants of `ids`, or without ids each
/// open mutant.
fn chosen_mutants<'a>(
    report: &'a SavedReport,
    ids: &[String],
) -> Result<Vec<&'a SavedMutant>, ProgrammaticError> {
    if ids.is_empty() {
        return Ok(report
            .mutants
            .iter()
            .filter(|mutant| is_open(mutant))
            .collect());
    }
    let wanted: BTreeSet<&str> = ids.iter().map(String::as_str).collect();
    let chosen: Vec<&SavedMutant> = report
        .mutants
        .iter()
        .filter(|mutant| wanted.contains(mutant.mutant_id.as_str()))
        .collect();
    let found: BTreeSet<&str> = chosen
        .iter()
        .map(|mutant| mutant.mutant_id.as_str())
        .collect();
    if let Some(revert) = chosen.iter().find(|mutant| is_reverted_change(mutant)) {
        return Err(recheck_error(
            "FALLOW_MUTATION_UNKNOWN_MUTANT",
            format!(
                "`{}` is a reverted-change mutant, which needs the base text of a changed scope",
                revert.mutant_id
            ),
        )
        .with_help(
            "run `fallow mutation --changed-since <ref> --operators reverted-change` again",
        ));
    }
    let missing: Vec<&str> = wanted.difference(&found).copied().collect();
    if !missing.is_empty() {
        return Err(recheck_error(
            "FALLOW_MUTATION_UNKNOWN_MUTANT",
            format!("the report has no mutant `{}`", missing.join("`, `")),
        )
        .with_help(
            "pass a mutant_id of the report, or --report <file> with the report of that id",
        ));
    }
    Ok(chosen)
}

/// Refuses a file whose current digest differs from the report. A changed
/// source changes the mutants, so their earlier results do not apply.
fn guard_unchanged(report: &SavedReport, root: &Path, file: &str) -> Result<(), ProgrammaticError> {
    let relative = report_relative_path(file)?;
    let expected = report
        .saved_file(file)
        .map(|saved| saved.source_sha256.as_str());
    let current =
        crate::mutation_inspect::read_report_source(root, relative).map(|bytes| sha256_hex(&bytes));
    if expected.is_some() && current.as_deref() == expected {
        return Ok(());
    }
    Err(recheck_error(
        "FALLOW_MUTATION_SOURCE_CHANGED",
        format!("`{file}` changed after the report, so its mutants changed too"),
    )
    .with_help(
        "a recheck proves a change of the tests only; run `fallow mutation` again for new results",
    ))
}

/// The human summary of a recheck, after the run report.
pub fn render(recheck: &MutationRecheck) -> String {
    let mut text = String::from("\nRecheck of the earlier report\n");
    let rows = [
        ("killed", recheck.killed),
        ("still survived", recheck.survived),
        ("no coverage", recheck.no_coverage),
        (
            "tests fail on the original code",
            recheck.tests_fail_on_original,
        ),
        ("no final result", recheck.unsettled),
    ];
    for (label, count) in rows.into_iter().filter(|(_, count)| *count > 0) {
        let _ = writeln!(text, "  {count:>4}  {label}");
    }
    if recheck.tests_fail_on_original > 0 {
        text.push_str(
            "A test of this run fails on the original code, so the run proves no survivor. Fix the failing test, then recheck again.\n",
        );
    } else if recheck.survived + recheck.no_coverage > 0 {
        text.push_str("Run `fallow mutation tasks` for the mutants that are still open.\n");
    } else if recheck.unsettled == 0 {
        text.push_str("Each rechecked mutant is killed.\n");
    }
    if recheck.carried > 0 {
        let noun = if recheck.carried == 1 {
            "mutant"
        } else {
            "mutants"
        };
        let _ = writeln!(
            text,
            "The report keeps the earlier result of the other {} {noun}, so its summary counts the full set. The recheck did not run them again: after you remove or change a test that killed them, run `fallow mutation` without `--recheck`.",
            recheck.carried
        );
    }
    if !recheck.stale_files.is_empty() {
        let _ = writeln!(
            text,
            "The earlier results of these files do not apply, so the report leaves out their mutants: {}. Run `fallow mutation` on them for new results.",
            recheck.stale_files.join(", ")
        );
    }
    text
}

#[path = "mutation_recheck_merge.rs"]
mod merge;

#[cfg(test)]
#[path = "mutation_recheck_tests.rs"]
mod tests;
