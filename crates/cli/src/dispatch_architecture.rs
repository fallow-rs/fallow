//! Architecture selector composition and inventory format validation.
use super::*;

/// Run the shared analysis with the requested architecture filters.
pub(super) fn dispatch_architecture_command(
    args: crate::cli_args::ArchitectureArgs,
    dispatch: &DispatchContext<'_>,
) -> ExitCode {
    let crate::cli_args::ArchitectureArgs {
        shared_state,
        selectors,
        file,
        finding_id,
        path,
    } = args;

    if shared_state && (!finding_id.is_empty() || dispatch.cli.group_by.is_some()) {
        return emit_input_error(
            "--shared-state does not support --finding-id or --group-by",
            dispatch.output,
        );
    }
    if shared_state && dispatch.cli.sarif_file.is_some() {
        return emit_input_error(
            "--shared-state does not support --sarif-file",
            dispatch.output,
        );
    }
    if shared_state
        && !matches!(
            dispatch.output,
            fallow_config::OutputFormat::Human
                | fallow_config::OutputFormat::Json
                | fallow_config::OutputFormat::Markdown
        )
    {
        return emit_input_error(
            "--shared-state supports human, json and markdown output",
            dispatch.output,
        );
    }
    let finding_ids = match fallow_engine::dead_code::FindingIdFilter::parse(&finding_id) {
        Ok(filter) => filter,
        Err(message) => {
            return emit_input_error(&format!("--finding-id: {message}"), dispatch.output);
        }
    };

    let scope = match crate::scope_path::resolve_command_scope(dispatch.root, dispatch.output, path)
    {
        Ok(scope) => scope.map(|resolved| resolved.absolute),
        Err(code) => return code,
    };

    dispatch_check(
        dispatch,
        &CheckDispatchArgs {
            filters: FindingFilters {
                selection: fallow_types::finding_filter_set::Selection::Only(
                    fallow_engine::programmatic::ArchitectureOptions {
                        selection: selectors.0,
                        shared_state,
                        ..Default::default()
                    }
                    .dead_code_filters(),
                ),
                ..FindingFilters::default()
            },
            trace_opts: TraceOptions {
                trace_export: None,
                trace_file: None,
                trace_dependency: None,
                impact_closure: None,
                symbol_impact: None,
                performance: dispatch.cli.performance,
            },
            include_duplication: false,
            type_aware: dispatch.cli.type_aware_override(),
            type_aware_project: dispatch.cli.type_aware_project.clone(),
            type_aware_require: dispatch.cli.type_aware_require,
            top: None,
            file,
            scope,
            finding_ids,
            surface: check::CheckSurface::Architecture(selectors.0),
        },
    )
}
