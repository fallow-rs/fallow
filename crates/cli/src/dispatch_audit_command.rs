//! Dispatch of `fallow audit`: maps the command flags to the audit inputs.

use super::*;
use crate::cli_args::AuditGateRunArgs;
use crate::dispatch::AuditDispatchArgsFlags;

pub(super) fn dispatch_audit_command(
    args: crate::cli_args::AuditArgs,
    dispatch: &DispatchContext<'_>,
) -> ExitCode {
    let crate::cli_args::AuditArgs {
        dead_code_baseline,
        health_baseline,
        duplication_baseline,
        max_crap,
        coverage,
        coverage_root,
        only,
        skip,
        no_css,
        css_deep,
        no_css_deep,
        gate,
        worsened,
        no_fail_on_findings,
        fail_on_weakening,
        no_fail_on_weakening,
        gate_test_files,
        no_gate_test_files,
        runtime_coverage,
        min_invocations_hot,
        mutation_report,
        gate_run: AuditGateRunArgs {
            gate_marker,
            staged,
        },
        brief,
        max_decisions,
        walkthrough_guide,
        walkthrough_file,
        walkthrough,
        mark_viewed,
        show_cleared,
        show_deprioritized,
        critical_entry,
        path,
        ..
    } = args;

    // The walkthrough flags imply the brief path (the guide digest + the
    // graph-snapshot pin are brief-path data).
    let brief = brief || walkthrough_guide || walkthrough || walkthrough_file.is_some();

    let critical_entries = match critical_entry_selectors(&critical_entry, brief, dispatch.output) {
        Ok(selectors) => selectors,
        Err(code) => return code,
    };

    let scope = match crate::scope_path::resolve_command_scope(dispatch.root, dispatch.output, path)
    {
        Ok(scope) => scope.map(|resolved| resolved.absolute),
        Err(code) => return code,
    };

    let args = AuditDispatchArgs {
        dead_code_baseline,
        health_baseline,
        duplication_baseline,
        max_crap,
        coverage,
        coverage_root,
        only,
        skip,
        flags: fallow_types::flag_set!(AuditDispatchArgsFlags {
            NO_CSS: no_css,
            NO_FAIL_ON_WEAKENING: no_fail_on_weakening,
            BRIEF: brief,
            WALKTHROUGH_GUIDE: walkthrough_guide,
            WALKTHROUGH: walkthrough,
            SHOW_CLEARED: show_cleared,
            SHOW_DEPRIORITIZED: show_deprioritized,
        }),
        css_deep: super::FlagOverride::from_switches(css_deep, no_css_deep),
        gate,
        worsened,
        fail_on_findings: super::FlagOverride::from_switches(
            dispatch.fail_on_findings,
            no_fail_on_findings,
        ),
        fail_on_weakening,
        gate_test_files: (gate_test_files || no_gate_test_files).then_some(gate_test_files),
        runtime_coverage,
        min_invocations_hot,
        mutation_report,
        gate_marker,
        max_decisions,
        walkthrough_file,
        mark_viewed,
        critical_entries,
        scope,
        staged_host: None,
    };
    if staged {
        return super::audit_staged::dispatch_staged_audit(dispatch, args);
    }
    dispatch_audit(dispatch, &args)
}

/// The normalized `--critical-entry` selectors.
///
/// # Errors
///
/// Gives exit code 2 for a selector outside the review brief, and for an
/// empty selector.
fn critical_entry_selectors(
    raw: &[String],
    brief: bool,
    output: fallow_config::OutputFormat,
) -> Result<Vec<String>, ExitCode> {
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    if !brief {
        return Err(crate::error::emit_input_error(
            "--critical-entry needs the review brief: add --brief",
            output,
        ));
    }
    let mut selectors = Vec::with_capacity(raw.len());
    for selector in raw {
        let normalized = fallow_engine::critical_entries::normalize_critical_entry(selector);
        if normalized.is_empty() {
            return Err(crate::error::emit_input_error(
                "--critical-entry needs a file path relative to the project root",
                output,
            ));
        }
        if !selectors.contains(&normalized) {
            selectors.push(normalized);
        }
    }
    Ok(selectors)
}
