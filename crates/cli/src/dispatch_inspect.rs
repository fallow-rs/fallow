//! Dispatch of `fallow inspect`.

use crate::inspect::InspectFlags;
use std::process::ExitCode;

use crate::error::emit_input_error;
use crate::{DispatchContext, inspect, selector};

/// Run `fallow inspect`.
pub(super) fn dispatch_inspect(
    dispatch: &DispatchContext<'_>,
    args: crate::cli_args::InspectArgs,
) -> ExitCode {
    let crate::cli_args::InspectArgs {
        file,
        symbol,
        symbol_chain,
        churn,
        cloud,
        repo,
    } = args;
    dispatch_inspect_command(
        dispatch,
        file,
        symbol,
        InspectDispatchArgs {
            symbol_chain,
            churn,
            cloud,
            repo,
        },
    )
}

/// The opt-in flags of `fallow inspect`.
struct InspectDispatchArgs {
    symbol_chain: bool,
    churn: bool,
    cloud: bool,
    repo: Option<String>,
}

fn dispatch_inspect_command(
    dispatch: &DispatchContext<'_>,
    file: Option<String>,
    symbol: Option<String>,
    flags: InspectDispatchArgs,
) -> ExitCode {
    let InspectDispatchArgs {
        symbol_chain,
        churn,
        cloud,
        repo,
    } = flags;
    if (cloud || repo.is_some())
        && let Err(code) = crate::ext_dispatch::validate_coverage(dispatch.output)
    {
        return code;
    }
    let target = match (file, symbol) {
        (Some(file), None) => inspect::InspectTarget::File { file },
        (None, Some(symbol)) => match selector::parse_file_symbol_selector(&symbol) {
            Some((file, export_name)) => inspect::InspectTarget::Symbol {
                file: file.to_string(),
                export_name: export_name.to_string(),
            },
            None => {
                return emit_input_error(
                    "--symbol must be formatted as FILE:EXPORT",
                    dispatch.output,
                );
            }
        },
        _ => {
            return emit_input_error(
                "inspect requires exactly one of --file or --symbol",
                dispatch.output,
            );
        }
    };

    let churn_run = if churn {
        match dispatch.resolve_run() {
            Ok(run) => Some(run),
            Err(code) => return code,
        }
    } else {
        // The run of the command line checks that it can use the flag.
        if dispatch.cli.type_aware_run_external_code
            && let Err(code) = dispatch.resolve_run()
        {
            return code;
        }
        None
    };

    inspect::run_inspect(&inspect::InspectOptions {
        root: dispatch.root,
        config_path: dispatch.cli.config.as_ref(),
        output: dispatch.output,
        json_style: dispatch.json_style,
        flags: fallow_types::flag_set!(InspectFlags {
            NO_CACHE: dispatch.cli.no_cache,
            ALLOW_REMOTE_EXTENDS: dispatch.cli.allow_remote_extends,
            QUIET: dispatch.quiet,
            SYMBOL_CHAIN: symbol_chain,
        }),
        resolve: Some(&|| dispatch.resolve_run()),
        max_file_size: dispatch.cli.max_file_size,
        threads: dispatch.threads,
        production: super::FlagOverride::from_switches(
            dispatch.cli.production,
            dispatch.cli.no_production,
        ),
        workspace: dispatch.cli.workspace.as_ref(),
        target,
        churn_cache_dir: churn_run
            .as_ref()
            .map(|run| run.settings().cache_dir.value().as_path()),

        cloud: cloud.then_some(inspect::InspectCloudOptions { repo }),
        type_aware: dispatch.cli.type_aware_override(),
        type_aware_projects: &dispatch.cli.type_aware_project,
        type_aware_require: dispatch.cli.type_aware_require.map(Into::into),
    })
}
