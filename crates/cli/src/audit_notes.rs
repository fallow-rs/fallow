//! Notes that an audit prints on stderr after its report. Each note names a
//! flag, a scope or a use that the run could not judge, so a CI job that reads
//! only the verdict does not take a pass as evidence. Except for the run
//! notices and the type-aware note, they also print under `--quiet`.

use super::{AuditOptions, AuditResult};

/// Record a required comparison that this audit could not complete, so the
/// report and the process both carry exit code 2. Call it before the report
/// renders.
pub(super) fn record_incomplete_comparison(opts: &AuditOptions<'_>, result: &AuditResult) {
    let unread_weakening = result
        .weakening_gate
        .as_ref()
        .is_some_and(|gate| !gate.incomplete.is_empty());
    if stale_baseline_gate_is_inert(opts) || result.shallow_clone_without_base || unread_weakening {
        crate::requests::incomplete_comparison();
    }
}

/// Whether the run arms `--fail-on-stale-baseline` and loads a baseline.
fn stale_baseline_gate_is_inert(opts: &AuditOptions<'_>) -> bool {
    opts.flags
        .contains(crate::audit::AuditFlags::FAIL_ON_STALE_BASELINE)
        && (opts.dead_code_baseline.is_some()
            || opts.health_baseline.is_some()
            || opts.duplication_baseline.is_some())
}

/// Print every note that applies to this run, with the run notices of
/// `head` first.
pub(super) fn print_run_notes(
    opts: &AuditOptions<'_>,
    result: &AuditResult,
    head: &fallow_engine::resolved_run::ResolvedRun,
) {
    let quiet = opts.flags.contains(crate::audit::AuditFlags::QUIET);
    crate::report::notices::print_run_notices(head.notices(), opts.output, quiet);
    // The base comparison adds its notices to the result. A notice that
    // already printed prints no second time.
    let notices = crate::report::notices::audit_run_notices(result);
    crate::report::notices::print_run_notices(&notices, opts.output, quiet);
    crate::gates::print_unresolved_types_note(
        super::output::audit_gate_outcomes(result).as_ref(),
        quiet,
    );
    if let Some(gate) = &result.weakening_gate {
        super::weakening_gate::note_unenforced(gate);
    }
    note_stale_baseline_gate_inert(opts);
    note_empty_audit_scope(result);
}

/// Say once that `--fail-on-stale-baseline` cannot fire on `fallow audit`.
///
/// Audit always narrows every sub-pass to the files that changed against its
/// base ref, so a whole-project baseline matches less of the run for reasons
/// that are not rot; gating on that would fail every review job that loads a
/// baseline. Accepting the flag in silence is the worse option, because a job
/// that believes it gates would stay green forever, so the run names the
/// reason. It is printed here rather than forwarded into the three sub-passes
/// so that an audit with three baselines says it once, not three times.
fn note_stale_baseline_gate_inert(opts: &AuditOptions<'_>) {
    if !stale_baseline_gate_is_inert(opts) {
        return;
    }
    errln!(
        "Note: --fail-on-stale-baseline did not run: `fallow audit` analyzes only the files that \
         changed against its base, which cannot judge a whole-project baseline. Run the gate on \
         `fallow dead-code`, `fallow duplication` or `fallow health` instead."
    );
}

/// An audit with no changed file judges nothing, so its verdict is no
/// evidence. A CI job on a push to the default branch causes this: the
/// auto-detected base is the branch itself, which is HEAD. The note goes to
/// stderr also under `--quiet`, because a job that reads only the JSON verdict
/// otherwise sees a pass. A shallow clone without a base gets a warning that
/// names the missing history instead, because a pull request run has the same
/// empty scope there and the generic advice does not fix it.
///
/// A path argument can also empty the scope. The audit still compares the
/// files that it names, so an introduced finding is evidence.
pub(super) fn note_empty_audit_scope(result: &AuditResult) {
    if result.changed_files_count != 0 || result.attribution.dead_code_introduced != 0 {
        return;
    }
    if result.shallow_clone_without_base {
        errln!(
            "Warning: this is a shallow clone, and the detected base is HEAD ({}) itself. \
             The audit compared HEAD with itself, so its verdict checked nothing. Fetch the \
             full history (for example `fetch-depth: 0` on actions/checkout), or pass \
             --base <ref> with the ref to compare with.",
            result.base_ref
        );
        return;
    }
    errln!(
        "Note: the audit compared no changed files against {}, so its verdict checked nothing. \
         In CI, run it on pull or merge requests, or pass --base <ref> with the ref to compare \
         with.",
        result.base_ref
    );
}
