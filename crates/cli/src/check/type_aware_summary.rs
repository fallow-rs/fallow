//! The human status lines and the completeness gate of the type-aware pass.

use fallow_config::OutputFormat;

pub(super) fn print_type_aware_summary(result: &super::CheckResult) {
    if !matches!(result.config.output, OutputFormat::Human) {
        return;
    }
    if let Some(meta) = &result.type_aware_meta {
        // A pass that never ran has nothing to summarize: every count is zero
        // because no query happened, not because the project is clean. The
        // degradation warning already said what happened, so a second line of
        // zeroes would only dispute it.
        if !meta.executed && meta.warning_count > 0 {
            return;
        }
        println!(
            "{}",
            crate::report::human_status_line(
                crate::report::type_aware_meta_status(meta),
                format_type_aware_summary(meta)
            )
        );
    }
}

pub(super) fn format_type_aware_summary(meta: &fallow_types::envelope::TypeAwareMeta) -> String {
    let candidates = count_noun(meta.candidate_count, "candidate", "candidates");
    let confirmed = count_noun(meta.confirmed_used_count, "confirmed use", "confirmed uses");
    let contracts = count_noun(
        meta.contract_preserved_count,
        "preserved contract",
        "preserved contracts",
    );
    let no_static_references = count_noun(
        meta.no_static_references_count,
        "candidate without static references",
        "candidates without static references",
    );
    let fixable = count_noun(meta.fix_eligible_count, "guarded fix", "guarded fixes");
    let unresolved = count_noun(
        meta.unresolved_count,
        "unresolved finding",
        "unresolved findings",
    );
    let abstained = count_noun(
        meta.abstained_count,
        "abstained finding",
        "abstained findings",
    );
    let summary = format!(
        "Type-aware refinement: {candidates}, {confirmed}, {contracts}, \
         {no_static_references} ({fixable}), {unresolved}, {abstained}"
    );
    match &meta.call_evidence {
        Some(evidence) => {
            let checked = count_noun(
                evidence.default_candidates + evidence.method_candidates,
                "constant-parameter candidate",
                "constant-parameter candidates",
            );
            let proved = count_noun(evidence.findings, "finding", "findings");
            format!("{summary}; {checked} checked, {proved} with type evidence")
        }
        None => summary,
    }
}

fn count_noun(count: usize, singular: &str, plural: &str) -> String {
    let noun = if count == 1 { singular } else { plural };
    format!("{count} {noun}")
}

pub(super) fn type_aware_completeness_failed(result: &super::CheckResult, quiet: bool) -> bool {
    if !type_aware_completeness_incomplete(result) {
        return false;
    }
    if !quiet {
        eprintln!(
            "{}",
            crate::report::human_status_line(
                crate::report::HumanStatus::Warning,
                "Type-aware completeness gate failed because semantic analysis was unavailable or partial."
            )
        );
    }
    true
}

/// Whether the type-aware completeness gate of this dead-code result fails.
/// When the run is not quiet, the print states the failure on its own line.
pub fn type_aware_completeness_incomplete(result: &super::CheckResult) -> bool {
    result.config.type_aware.require == fallow_config::TypeAwareRequire::Complete
        && result
            .type_aware_meta
            .as_ref()
            .is_some_and(|meta| crate::report::ci::required_type_aware_incomplete(Some(meta)))
}

pub(super) fn print_type_aware_warnings(result: &super::CheckResult, quiet: bool) {
    if quiet {
        return;
    }
    for warning in &result.type_aware_warnings {
        eprintln!(
            "{}",
            crate::report::human_status_line(
                crate::report::HumanStatus::Warning,
                format_args!("Type-aware: {warning}")
            )
        );
    }
}
