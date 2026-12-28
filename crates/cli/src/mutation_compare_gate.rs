//! `fallow mutation --compare <report> --fail-on-regression`: the verdict of
//! a comparison. The gate fails when this run no longer detects a mutant that
//! the saved report detects. It gives no verdict when the two runs do not
//! support one, because a pass would then hide lost protection and a fail
//! would name a loss that the runs do not prove.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use fallow_output::{
    GateOutcome, GateStatus, MutantResult, MutantStatus, MutantTimeoutCause, MutationCompare,
    MutationCompareGate, MutationCompareGateBlocker, MutationCompareGateReason as Reason,
    MutationCompareVerdict, MutationPlanFile, ProgrammaticError,
};

use super::{Baseline, is_detected, is_undetected};
use crate::mutation_inspect::SavedMutant;

/// How many files or mutant ids a message names before `and N more`.
const MAX_NAMED: usize = 5;

/// The digest of each mutated file of a report. `None` when the report has a
/// mutant of the file and no digest.
type FileDigests<'a> = BTreeMap<&'a str, Option<&'a str>>;

fn digests<'a>(
    mutant_files: impl Iterator<Item = &'a str>,
    files: impl Iterator<Item = (&'a str, &'a str)>,
) -> FileDigests<'a> {
    let mut digests: FileDigests<'a> = mutant_files.map(|file| (file, None)).collect();
    digests.extend(files.map(|(path, digest)| (path, Some(digest))));
    digests
}

/// The facts that stop a verdict, by reason.
#[derive(Default)]
struct Issues<'a> {
    files: BTreeMap<Reason, BTreeSet<&'a str>>,
    mutants: BTreeMap<Reason, BTreeSet<&'a str>>,
}

impl<'a> Issues<'a> {
    fn file(&mut self, reason: Reason, path: &'a str) {
        self.files.entry(reason).or_default().insert(path);
    }

    fn mutant(&mut self, reason: Reason, id: &'a str) {
        self.mutants.entry(reason).or_default().insert(id);
    }

    fn into_reasons(self) -> Vec<MutationCompareGateBlocker> {
        let owned = |names: BTreeSet<&str>| names.into_iter().map(str::to_owned).collect();
        let files = self
            .files
            .into_iter()
            .map(|(reason, paths)| (reason, owned(paths), Vec::new()));
        let mutants = self
            .mutants
            .into_iter()
            .map(|(reason, ids)| (reason, Vec::new(), owned(ids)));
        let mut reasons: Vec<MutationCompareGateBlocker> = files
            .chain(mutants)
            .map(|(reason, files, mutants)| MutationCompareGateBlocker {
                reason,
                files,
                mutants,
            })
            .collect();
        reasons.sort_by_key(|issue| issue.reason);
        reasons
    }
}

/// The killing tests of one run of a mutant.
type Killers<'a> = BTreeSet<&'a str>;

fn killers<'a>(first: Option<&'a str>, all: &'a [String]) -> Killers<'a> {
    first
        .into_iter()
        .chain(all.iter().map(String::as_str))
        .collect()
}

/// Whether the attempts of a mutant can disagree. A verdict document changes
/// a `flaky` mutant to `equivalent` and keeps its attempts.
const fn can_be_flaky(status: MutantStatus) -> bool {
    matches!(status, MutantStatus::Flaky | MutantStatus::Equivalent)
}

/// The tests that killed a retried mutant in one attempt and not in each
/// attempt. Without attempts, each named killer counts.
fn unrepeated<'a>(named: Killers<'a>, attempts: impl Iterator<Item = Killers<'a>>) -> Killers<'a> {
    let attempts: Vec<Killers<'a>> = attempts.collect();
    if attempts.is_empty() {
        return named;
    }
    attempts
        .iter()
        .flatten()
        .copied()
        .filter(|test| !attempts.iter().all(|attempt| attempt.contains(test)))
        .collect()
}

/// The tests whose kill of a mutant did not repeat in one of the two runs.
/// They prove no kill of another mutant.
fn flaky_tests<'a>(saved: &'a [SavedMutant], current: &'a [MutantResult]) -> Killers<'a> {
    let before = saved
        .iter()
        .filter(|mutant| mutant.status.is_some_and(can_be_flaky))
        .flat_map(|mutant| {
            let runs = mutant.attempts.iter();
            unrepeated(
                killers(mutant.killed_by.as_deref(), &mutant.killing_tests),
                runs.map(|run| killers(run.killed_by.as_deref(), &run.killing_tests)),
            )
        });
    let now = current
        .iter()
        .filter(|mutant| can_be_flaky(mutant.status))
        .flat_map(|mutant| {
            let runs = mutant.attempts.iter();
            unrepeated(
                killers(mutant.killed_by.as_deref(), &mutant.killing_tests),
                runs.map(|run| killers(run.killed_by.as_deref(), &run.killing_tests)),
            )
        });
    before.chain(now).collect()
}

/// Whether a mutant has named killing tests and each of them is flaky.
fn only_flaky(killers: &Killers<'_>, flaky: &Killers<'_>) -> bool {
    !killers.is_empty() && killers.is_subset(flaky)
}

/// Why the two results of one mutant do not support a verdict. A mutant whose
/// results cannot change the verdict gives no reason.
fn mutant_issue(
    saved: &SavedMutant,
    current: Option<&MutantResult>,
    flaky: &Killers<'_>,
) -> Option<Reason> {
    if !saved.status.is_some_and(is_detected) {
        // The saved report proves no kill here, but its tests can have one.
        // When no test detects the mutant now, that kill can be lost.
        if !current.is_none_or(|result| is_undetected(result.status)) {
            return None;
        }
        return match saved.status {
            Some(MutantStatus::Survived | MutantStatus::NoCoverage | MutantStatus::Equivalent) => {
                None
            }
            Some(MutantStatus::Flaky) => Some(Reason::Flaky),
            _ => Some(Reason::NoTestResult),
        };
    }
    let Some(result) = current else {
        return Some(Reason::MutantNotInRun);
    };
    if is_detected(result.status) {
        let now = killers(result.killed_by.as_deref(), &result.killing_tests);
        return only_flaky(&now, flaky).then_some(Reason::Flaky);
    }
    if result.status == MutantStatus::Flaky {
        return Some(Reason::Flaky);
    }
    if !is_undetected(result.status) {
        return Some(Reason::NoTestResult);
    }
    if saved.timeout_cause == Some(MutantTimeoutCause::Clock) {
        return Some(Reason::ClockTimeout);
    }
    let before = killers(saved.killed_by.as_deref(), &saved.killing_tests);
    only_flaky(&before, flaky).then_some(Reason::Flaky)
}

impl Baseline {
    /// The verdict of the compare of this saved report with a complete run.
    /// `mutants` and `files` are the results and the digests of the run, and
    /// `regressed` is the count of the compare.
    pub(super) fn gate(
        &self,
        mutants: &[MutantResult],
        files: &[MutationPlanFile],
        regressed: usize,
    ) -> MutationCompareGate {
        // A `reverted-change` mutant says nothing about a weak test, and the
        // compare leaves it out too.
        let saved: Vec<&SavedMutant> = self
            .mutants
            .iter()
            .filter(|mutant| mutant.operator != fallow_output::REVERTED_CHANGE_OPERATOR)
            .collect();
        let current: BTreeMap<&str, &MutantResult> = mutants
            .iter()
            .filter(|result| !fallow_output::is_reverted_change(result))
            .map(|result| (result.location.mutant_id.as_str(), result))
            .collect();
        let mut issues = Issues::default();

        let saved_files = digests(
            saved.iter().map(|mutant| mutant.file.as_str()),
            self.files
                .iter()
                .map(|file| (file.path.as_str(), file.source_sha256.as_str())),
        );
        let current_files = digests(
            current.values().map(|result| result.location.file.as_str()),
            files
                .iter()
                .map(|file| (file.path.as_str(), file.source_sha256.as_str())),
        );
        let mut same_files = BTreeSet::new();
        for (path, before) in &saved_files {
            match (before, current_files.get(path)) {
                (_, None) => issues.file(Reason::FileNotInRun, path),
                (Some(before), Some(Some(now))) if before == now => {
                    same_files.insert(*path);
                }
                (Some(_), Some(Some(_))) => issues.file(Reason::ProductionChanged, path),
                _ => issues.file(Reason::NoDigest, path),
            }
        }

        let flaky = flaky_tests(&self.mutants, mutants);
        let mut previously_detected = 0;
        for mutant in saved {
            previously_detected += usize::from(mutant.status.is_some_and(is_detected));
            // A changed file changes the ids of its mutants, so the file is
            // the reason, not each of its mutants.
            let now = current.get(mutant.mutant_id.as_str()).copied();
            if same_files.contains(mutant.file.as_str())
                && let Some(reason) = mutant_issue(mutant, now, &flaky)
            {
                issues.mutant(reason, &mutant.mutant_id);
            }
        }

        let mut reasons = issues.into_reasons();
        if previously_detected == 0 && reasons.is_empty() {
            reasons.push(MutationCompareGateBlocker {
                reason: Reason::NoDetectedMutant,
                files: Vec::new(),
                mutants: Vec::new(),
            });
        }
        let verdict = if !reasons.is_empty() {
            MutationCompareVerdict::Incomplete
        } else if regressed > 0 {
            MutationCompareVerdict::Fail
        } else {
            MutationCompareVerdict::Pass
        };
        MutationCompareGate {
            verdict,
            previously_detected,
            reasons,
        }
    }
}

/// The entry of the gate in `gate_outcomes`. Without a verdict the gate is
/// `skipped`, and the compare error gives the exit code.
pub fn outcome(compare: Option<&MutationCompare>) -> GateOutcome {
    let verdict =
        compare.and_then(|compare| Some((compare.gate.as_ref()?.verdict, compare.regressed)));
    #[expect(
        clippy::cast_precision_loss,
        reason = "a mutant count never approaches the f64 integer limit"
    )]
    match verdict {
        Some((MutationCompareVerdict::Pass, lost)) => {
            GateOutcome::measured(GateStatus::Pass, true, lost as f64, 0.0)
        }
        Some((MutationCompareVerdict::Fail, lost)) => {
            GateOutcome::measured(GateStatus::Fail, true, lost as f64, 0.0)
        }
        Some((MutationCompareVerdict::Incomplete, _)) | None => {
            GateOutcome::new(GateStatus::Skipped, true)
        }
    }
}

/// `1 mutant`, `3 mutants`.
fn count(number: usize, noun: &str) -> String {
    format!("{number} {noun}{}", if number == 1 { "" } else { "s" })
}

/// The first names, and how many more there are.
fn named(names: &[String]) -> String {
    let shown = names.iter().take(MAX_NAMED).cloned().collect::<Vec<_>>();
    let rest = names.len().saturating_sub(MAX_NAMED);
    if rest == 0 {
        shown.join(", ")
    } else {
        format!("{} and {rest} more", shown.join(", "))
    }
}

/// What a reason says about the two runs.
fn cause(issue: &MutationCompareGateBlocker) -> String {
    let files = || count(issue.files.len(), "file");
    let mutants = || count(issue.mutants.len(), "mutant");
    let (text, names) = match issue.reason {
        Reason::NoDetectedMutant => {
            return "the saved report detects no mutant, so there is no protection to compare"
                .to_owned();
        }
        Reason::ProductionChanged => (
            format!("{} changed since the saved report", files()),
            &issue.files,
        ),
        Reason::FileNotInRun => (
            format!("{} of the saved report not in this run", files()),
            &issue.files,
        ),
        Reason::NoDigest => (
            format!("{} without a digest in one of the reports", files()),
            &issue.files,
        ),
        Reason::MutantNotInRun => (
            format!("{} of the saved report not in this run", mutants()),
            &issue.mutants,
        ),
        Reason::NoTestResult => (
            format!("{} without a comparable test result", mutants()),
            &issue.mutants,
        ),
        Reason::Flaky => (
            format!("{} with a flaky result or a flaky killing test", mutants()),
            &issue.mutants,
        ),
        Reason::ClockTimeout => (
            format!("{} detected before only by a wall clock timeout", mutants()),
            &issue.mutants,
        ),
    };
    format!("{text} ({})", named(names))
}

/// The step that repairs a reason.
const fn repair(reason: Reason) -> &'static str {
    match reason {
        Reason::NoDetectedMutant => "save a report of a run in which the tests detect mutants",
        Reason::ProductionChanged => {
            "save a report of the current production code with the old tests, or pass only the unchanged files to both runs"
        }
        Reason::FileNotInRun => "run with the files of the saved report",
        Reason::NoDigest => "save the report again with this version of fallow",
        Reason::MutantNotInRun => "use the operators and limits of the saved run",
        Reason::NoTestResult => {
            "use the --verdicts, --typecheck, --ignore-static and --kill-matrix-for options of the saved run, and save the report of a full run, not of a --recheck"
        }
        Reason::Flaky => {
            "fix the flaky test, or leave --kill-matrix out of both runs, because that mode also reports a changed set of killing tests as flaky"
        }
        Reason::ClockTimeout => {
            "save the report again with a lower --concurrency, then run the compare again"
        }
    }
}

/// Whether the gate ran and gives no verdict.
pub(super) fn is_incomplete(compare: &MutationCompare) -> bool {
    compare
        .gate
        .as_ref()
        .is_some_and(|gate| gate.verdict == MutationCompareVerdict::Incomplete)
}

/// The error of a compare without a verdict, `None` when the gate has one.
pub(super) fn incomplete_error(compare: &MutationCompare) -> Option<ProgrammaticError> {
    if !is_incomplete(compare) {
        return None;
    }
    let gate = compare.gate.as_ref()?;
    let causes: Vec<String> = gate.reasons.iter().map(cause).collect();
    let mut message = format!(
        "the --fail-on-regression gate has no verdict: {}",
        causes.join("; ")
    );
    if compare.regressed > 0 {
        let _ = write!(
            message,
            "; {} also lost detection in this run",
            count(compare.regressed, "mutant")
        );
    }
    let mut repairs: Vec<&str> = gate
        .reasons
        .iter()
        .map(|issue| repair(issue.reason))
        .collect();
    repairs.dedup();
    Some(super::incomplete_error(message).with_help(repairs.join("; ")))
}

/// The human lines of the gate, after the compare section.
pub(super) fn render(gate: &MutationCompareGate, regressed: usize) -> String {
    let mut text = String::new();
    match gate.verdict {
        MutationCompareVerdict::Pass => {
            let _ = writeln!(
                text,
                "Regression gate: passed. This run detects each of the {} that the saved report detects.",
                count(gate.previously_detected, "mutant")
            );
            text.push_str(
                "  This does not prove that a removed test is safe to delete. A test can protect behavior that no mutant changes.\n",
            );
        }
        MutationCompareVerdict::Fail => {
            let _ = writeln!(
                text,
                "Regression gate: failed. This run no longer detects {regressed} of the {} that the saved report detects.",
                count(gate.previously_detected, "mutant")
            );
        }
        MutationCompareVerdict::Incomplete => {
            text.push_str("Regression gate: incomplete, no verdict.\n");
            for issue in &gate.reasons {
                let _ = writeln!(text, "  {}: {}.", cause(issue), repair(issue.reason));
            }
        }
    }
    text
}

#[cfg(test)]
#[path = "mutation_compare_gate_tests.rs"]
mod tests;
