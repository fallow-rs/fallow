//! The opt-in `--fail-on-stale-baseline` gate, shared by every command that
//! accepts `--baseline`.
//!
//! The advisory warning and this gate answer different questions. The warning
//! is calibrated so an unasked-for line stays worth reading; the gate is what a
//! repository asks for when it wants any stale entry to break the build. Both
//! read the same [`fallow_engine::baseline::BaselineStaleness`], so the two can
//! disagree about whether to speak but never about the facts.
//!
//! Every outcome of the flag says so on stderr. A gate a repository opted into
//! that then stays quiet is worse than no gate at all: the build goes green and
//! nobody learns the baseline was never judged. So the runs that cannot or will
//! not apply the gate, a run whose scope differs from the file and
//! `health --report-only`, name the reason they are standing down instead of
//! returning silently.
//!
//! The verdict is the exit code plus one stderr line, in every output format.
//! A machine consumer reads it from the envelope instead: `dead-code`, `duplication`
//! and `health` publish `baseline_staleness`, whose `gate_trips` is this gate's
//! rule computed by [`fallow_engine::baseline::stale_baseline_gate_trips`] and
//! [`health_stale_baseline_gate_trips`], so a CI integration that
//! cannot see stderr does not have to restate the condition. That object is
//! emitted whenever a baseline was loaded, with or without this flag, so the
//! flag still changes nothing but the exit code and the stderr line.

#![allow(
    clippy::print_stderr,
    reason = "the gate explains a non-zero exit on stderr, like the other CLI gates"
)]

use fallow_engine::baseline::{BaselineKind, BaselineStaleness, health_stale_baseline_gate_trips};
use fallow_output::{BaselineMode, BaselineScopeReasons, ScopeReason};
use std::path::{Path, PathBuf};

/// A loaded baseline's staleness together with the file it was read from, so
/// the gate can name the path to re-save.
#[derive(Clone, Debug)]
pub struct LoadedBaselineStaleness {
    pub staleness: BaselineStaleness,
    pub path: PathBuf,
    /// Which channels stop this run from judging the file, from the same
    /// predicate that produced `staleness.change_scoped`. Carried here rather
    /// than on the engine struct so the analysis keeps the one boolean it needs.
    pub scope_reasons: fallow_output::BaselineScopeReasons,
    /// The mode the file records, for the note and the prune command.
    pub saved_mode: BaselineMode,
    /// The categories of a dead-code file that a rule filter of this run
    /// does not report. Empty when no filter stops the comparison.
    pub uncovered_categories: Vec<String>,
    /// True when the file carried no key this command's baseline format
    /// writes, so it is another command's baseline rather than an empty one of
    /// this command's.
    pub unrecognised_format: bool,
    /// The known command named in the file's `kind`, when it names one other
    /// than the command that read it. `None` for a baseline saved before that
    /// member existed, where nothing in the file says who wrote it, and for a
    /// `kind` token this version does not know.
    ///
    /// The load site sets this, and no print site reads the file again. The
    /// note, the gate line and `baseline_staleness.saved_by` all use this one
    /// value. Two reads of the same path can give two answers.
    pub saved_by: Option<BaselineKind>,
    /// True when the baseline uses a legacy key form: a dead-code baseline
    /// without `identity`, or a `duplication` baseline with keys from the shared
    /// empty-sequence bucket of issue #3290. Always false for `health`.
    pub legacy_keys: bool,
    /// The `baseline-install-state-mismatch` diagnostic, when the dead-code
    /// baseline was saved in another install state than this run. Always
    /// `None` for `duplication` and `health`.
    pub install_state: Option<fallow_types::workspace::WorkspaceDiagnostic>,
    /// Where the path of the file came from, for `baseline_staleness.source`.
    pub source: Option<fallow_output::BaselineSource>,
}

impl LoadedBaselineStaleness {
    /// This run's view of the baseline, for the JSON envelope.
    #[must_use]
    pub fn to_envelope(&self, moved_entries: usize) -> fallow_output::BaselineStaleness {
        self.staleness.to_loaded_envelope(
            moved_entries,
            fallow_engine::baseline::LoadedBaselineFacts {
                scope_reasons: self.scope_reasons,
                unrecognised_format: self.unrecognised_format,
                saved_by: self.saved_by,
                legacy_keys: self.legacy_keys,
                source: self.source,
            },
        )
    }
}

/// Record an armed gate that cannot judge its baseline. The report and the
/// process then both carry exit code 2. Call this before the report renders:
/// the notes of [`gate_failed`] print after it. Returns the report form of the
/// baseline, without moved entries.
pub fn record_unjudged(
    loaded: Option<&LoadedBaselineStaleness>,
    enabled: bool,
) -> Option<fallow_output::BaselineStaleness> {
    let loaded = loaded?;
    let envelope = loaded.to_envelope(0);
    record_unjudged_envelope(Some(&envelope), loaded.staleness.less_complete, enabled);
    Some(envelope)
}

/// [`record_unjudged`] for a health result, which holds only the envelope form.
pub fn record_unjudged_health(result: &crate::health::HealthResult, enabled: bool) {
    record_unjudged_envelope(
        result.report.summary.baseline_staleness.as_ref(),
        false,
        enabled,
    );
}

fn record_unjudged_envelope(
    baseline: Option<&fallow_output::BaselineStaleness>,
    less_complete: bool,
    enabled: bool,
) {
    if enabled
        && baseline.is_some_and(|baseline| {
            fallow_engine::programmatic::gates::baseline_unjudged(baseline, less_complete)
        })
    {
        crate::requests::incomplete_comparison();
    }
}

/// Evaluate the gate for a loaded baseline, print what it decided, and report
/// whether it fired. [`record_unjudged`] sets the exit code of a stand-down.
pub fn gate_failed(
    loaded: Option<&LoadedBaselineStaleness>,
    enabled: bool,
    expected: BaselineKind,
    root: &Path,
) -> bool {
    if !enabled {
        return false;
    }
    let Some(loaded) = loaded else {
        return false;
    };
    if loaded.staleness.less_complete && !loaded.unrecognised_format {
        eprintln!(
            "Note: --fail-on-stale-baseline did not run: the type-aware result of this run is \
             less complete than the result that saved {}, so this run can miss findings that \
             the file holds.",
            loaded.path.display(),
        );
        return false;
    }
    report_gate(&GateReport {
        entries: loaded.staleness.entries,
        matched: loaded.staleness.matched,
        tightenable: 0,
        change_scoped: loaded.staleness.change_scoped,
        unrecognised_format: loaded.unrecognised_format,
        saved_by: loaded.saved_by.map(BaselineKind::as_str),
        path: &loaded.path,
        root,
        expected,
        scope_reasons: loaded.scope_reasons,
        saved_mode: loaded.saved_mode,
        uncovered_categories: &loaded.uncovered_categories,
    })
}

/// Evaluate the health gate with the counts and saved mode from the same load.
pub fn health_gate_failed(
    result: &crate::health::HealthResult,
    path: Option<&Path>,
    enabled: bool,
) -> bool {
    if !enabled {
        return false;
    }
    let (Some(path), Some(staleness)) = (path, result.report.summary.baseline_staleness.as_ref())
    else {
        return false;
    };
    report_gate(&GateReport {
        entries: staleness.baseline_entries,
        matched: staleness.matched_entries,
        tightenable: staleness.tightenable_entries.unwrap_or(0),
        change_scoped: staleness.change_scoped,
        unrecognised_format: staleness.unrecognised_format,
        saved_by: staleness.saved_by,
        path,
        root: &result.config.root,
        expected: BaselineKind::Health,
        scope_reasons: staleness.scope_reasons,
        saved_mode: result.saved_baseline_mode,
        uncovered_categories: &[],
    })
}

/// Reject invalid save targets before analysis starts.
#[must_use]
pub fn refuse_save_before_analysis(
    root: &Path,
    save_path: Option<&Path>,
    kind: BaselineKind,
    output: fallow_config::OutputFormat,
) -> Option<std::process::ExitCode> {
    let refusal =
        fallow_engine::baseline::BaselineFile::for_update(root, save_path?, kind).err()?;
    Some(crate::error::emit_input_error(&refusal, output))
}

/// Say that a run which asked for the gate deliberately did not apply it,
/// naming the reason.
///
/// Same contract as the scope note in [`report_gate`], for the paths that
/// suppress the gate before it is ever evaluated: an opted-in gate that stays
/// quiet is worse than no gate at all, so every path that skips it says so.
/// Silent when the flag was not passed or no baseline was loaded, because
/// there is nothing to stand down from.
pub fn note_stood_down(path: Option<&Path>, enabled: bool, reason: &str) {
    if !enabled {
        return;
    }
    let Some(path) = path else {
        return;
    };
    eprintln!(
        "Note: --fail-on-stale-baseline did not run: {reason}, so the baseline {} was not judged.",
        path.display(),
    );
}

/// One loaded baseline as the gate reads it: the counts it compares, the
/// recognition verdict that overrides them, and what the file turned out to be.
struct GateReport<'a> {
    entries: usize,
    matched: usize,
    tightenable: usize,
    change_scoped: bool,
    unrecognised_format: bool,
    saved_by: Option<&'a str>,
    path: &'a Path,
    root: &'a Path,
    expected: BaselineKind,
    scope_reasons: BaselineScopeReasons,
    saved_mode: BaselineMode,
    uncovered_categories: &'a [String],
}

/// The note for a run that cannot judge the file. Each form states a fact this
/// run knows and gives a remedy that changes the state: a file with no
/// production record reads the same whether it was saved whole-project or
/// before the file recorded its scope, so no form calls it whole-project.
fn stand_down_note(report: &GateReport<'_>) -> String {
    let path = report.path.display();
    let reasons = report.scope_reasons;
    if report.expected != BaselineKind::DeadCode && reasons.contains(ScopeReason::Production) {
        let scope = if reasons.without(ScopeReason::Production).is_empty() {
            "Run"
        } else {
            "Run over the whole project,"
        };
        return format!(
            "fallow does not gate a {} baseline in production mode ({path}). {scope} without \
             --production to gate on it.",
            report.expected.as_str(),
        );
    }
    let mut channels = reasons.iter();
    let only = channels.next().filter(|_| channels.next().is_none());
    match only {
        Some(ScopeReason::Production) if report.saved_mode.production => format!(
            "the baseline {path} was saved with --production and this run does not use it. Add \
             --production to gate on it."
        ),
        Some(ScopeReason::Production) => format!(
            "the baseline {path} does not record production mode and this run uses it. Save it \
             again with --production, or run without --production, to gate on it."
        ),
        Some(ScopeReason::IncludeEntryExports) if report.saved_mode.include_entry_exports => {
            format!(
                "the baseline {path} was saved with --include-entry-exports and this run does not \
                 use it. Add --include-entry-exports to gate on it."
            )
        }
        Some(ScopeReason::IncludeEntryExports) => format!(
            "the baseline {path} does not record --include-entry-exports and this run uses it. \
             Save it again with --include-entry-exports, or run without \
             --include-entry-exports, to gate on it."
        ),
        Some(ScopeReason::RuleFilter) if !report.uncovered_categories.is_empty() => format!(
            "the baseline {path} holds {}, which this run does not report. Re-run without the \
             rule filter to gate on it.",
            report.uncovered_categories.join(", "),
        ),
        _ => format!(
            "this analysis covered only part of the project ({}), which cannot judge the baseline \
             {path}. Re-run over the whole project, in the same mode, to gate on it (with \
             --no-package-baselines when workspaces.changedSince is configured).",
            reasons.join(),
        ),
    }
}

/// Print the gate's verdict for one loaded baseline and report whether it
/// fired.
///
/// Both the failure line and the stood-down note print regardless of
/// `--quiet`. Unlike the score and findings gates, whose condition is visible
/// in the report itself, the gate's verdict appears in no *human* output: the
/// human renderers never mention the baseline counts. Suppressing the line
/// would leave either a bare exit 1 or a green run with nothing to act on, and
/// `--ci` implies `--quiet`, which is exactly the configuration where that
/// matters. Machine consumers read `baseline_staleness.gate_trips` from the
/// envelope instead of this line.
fn report_gate(report: &GateReport<'_>) -> bool {
    let GateReport {
        entries,
        matched,
        tightenable,
        change_scoped,
        unrecognised_format,
        saved_by,
        path,
        expected,
        saved_mode,
        ..
    } = *report;
    let noun = expected.entry_noun();
    // A file this command cannot read as its own suppresses nothing, which the
    // counts cannot say: they are all zero, exactly as they are for a baseline
    // saved from a project that had nothing to record. A repository that armed
    // the gate asked to hear about a baseline that protects nothing, so this
    // fires ahead of the count rule and is not suppressed by a narrowed scope,
    // which changes nothing about which command wrote the file.
    //
    // Reads the classification from the load site, so this line and the note
    // above it name the same writer.
    if unrecognised_format {
        match saved_by {
            Some(found) => eprintln!(
                "Baseline gate failed: `fallow {found}` saved the baseline {}. This run reads it \
                 as a `fallow {}` baseline, so it suppresses nothing. Point --baseline at this \
                 command's own baseline.",
                path.display(),
                expected.as_str(),
            ),
            None => eprintln!(
                "Baseline gate failed: the baseline {} has no entries this command recognises. It \
                 suppresses nothing. Point --baseline at this command's own baseline.",
                path.display(),
            ),
        }
        return true;
    }
    if !health_stale_baseline_gate_trips(entries, matched, tightenable, change_scoped) {
        // A run whose scope differs from the file is the one case where the flag
        // was asked for and still cannot answer. Saying so is the difference
        // between a gate that passed and a gate that never ran: `--production`
        // and `--changed-since` are ordinary CI shapes, and a job that believes
        // it gates would otherwise stay green forever.
        if change_scoped && entries > 0 {
            eprintln!(
                "Note: --fail-on-stale-baseline did not run: {}",
                stand_down_note(report)
            );
        }
        return false;
    }
    let stale = entries.saturating_sub(matched);
    let prune_cmd = expected.prune_command_for_root(path, saved_mode, report.root);
    match (stale > 0, tightenable > 0) {
        (true, false) => eprintln!(
            "Baseline gate failed: {stale} of {entries} entries in {} matched no current {noun}. \
             Remove only the stale entries with: {prune_cmd}, or re-save with: --save-baseline {}",
            path.display(),
            path.display(),
        ),
        (false, true) => eprintln!(
            "Baseline gate failed: {tightenable} of {entries} entries in {} can be tightened to a \
             lower severity. Tighten them with: {prune_cmd}, or re-save with: --save-baseline {}",
            path.display(),
            path.display(),
        ),
        _ => eprintln!(
            "Baseline gate failed: {stale} of {entries} entries in {} matched no current {noun}, \
             and {tightenable} can be tightened to a lower severity. Update the baseline with: \
             {prune_cmd}, or re-save with: --save-baseline {}",
            path.display(),
            path.display(),
        ),
    }
    true
}
