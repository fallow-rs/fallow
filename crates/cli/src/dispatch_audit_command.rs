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
        no_fail_on_baseline_growth,
        gate_test_files,
        no_gate_test_files,
        approve_config_change,
        approve_config_change_file,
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

    let (critical_entries, scope, config_approvals) = match resolve_audit_cli_inputs(
        dispatch,
        gate_marker.as_deref(),
        &critical_entry,
        path,
        &approve_config_change,
        approve_config_change_file.as_deref(),
    ) {
        Ok(values) => values,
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
            NO_FAIL_ON_BASELINE_GROWTH: no_fail_on_baseline_growth,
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
        config_approvals,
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

type ResolvedAuditCliInputs = (
    Vec<String>,
    Option<std::path::PathBuf>,
    Vec<fallow_engine::diff_risk::approvals::ScopedConfigApproval>,
);

fn resolve_audit_cli_inputs(
    dispatch: &DispatchContext<'_>,
    gate_marker: Option<&str>,
    critical_entry: &[String],
    path: Option<std::path::PathBuf>,
    approve_config_change: &[String],
    approve_config_change_file: Option<&std::path::Path>,
) -> Result<ResolvedAuditCliInputs, ExitCode> {
    let entries = critical_entry_selectors(critical_entry, dispatch.output)?;
    let scope = crate::scope_path::resolve_command_scope(dispatch.root, dispatch.output, path)?
        .map(|resolved| resolved.absolute);
    let approvals = resolve_config_approvals(
        gate_marker,
        approve_config_change,
        approve_config_change_file,
        dispatch.output,
    )?;
    Ok((entries, scope, approvals))
}

/// The normalized `--critical-entry` selectors.
///
/// # Errors
///
/// Gives exit code 2 for an empty selector.
fn critical_entry_selectors(
    raw: &[String],
    output: fallow_config::OutputFormat,
) -> Result<Vec<String>, ExitCode> {
    if raw.is_empty() {
        return Ok(Vec::new());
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

/// Parse and validate `--approve-config-change` and `--approve-config-change-file`.
///
/// Rejects any config approval when raw `--gate-marker agent` is passed so an
/// agent gate run cannot approve its own config edit.
fn resolve_config_approvals(
    gate_marker: Option<&str>,
    cli_specs: &[String],
    approval_file: Option<&std::path::Path>,
    output: fallow_config::OutputFormat,
) -> Result<Vec<fallow_engine::diff_risk::approvals::ScopedConfigApproval>, ExitCode> {
    if cli_specs.is_empty() && approval_file.is_none() {
        return Ok(Vec::new());
    }
    if gate_marker == Some("agent") {
        return Err(crate::error::emit_input_error(
            "--approve-config-change cannot be used with --gate-marker agent",
            output,
        ));
    }
    let mut approvals = Vec::with_capacity(cli_specs.len());
    for raw in cli_specs {
        let parsed = fallow_engine::diff_risk::approvals::parse_cli_approval(raw)
            .map_err(|err| crate::error::emit_input_error(&err, output))?;
        approvals.push(parsed);
    }
    if let Some(path) = approval_file {
        let content = std::fs::read_to_string(path).map_err(|err| {
            crate::error::emit_input_error(
                &format!(
                    "could not read --approve-config-change-file `{}`: {err}",
                    path.display()
                ),
                output,
            )
        })?;
        let file_approvals =
            fallow_engine::diff_risk::approvals::parse_approval_file_json(&content)
                .map_err(|err| crate::error::emit_input_error(&err, output))?;
        approvals.extend(file_approvals);
    }
    Ok(approvals)
}
