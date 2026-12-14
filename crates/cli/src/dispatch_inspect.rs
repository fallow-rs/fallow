//! Dispatch of `fallow inspect` and `fallow cloud`.

use std::process::ExitCode;

use crate::cli_args::Command;
#[cfg(feature = "coverage")]
use crate::coverage::login as cloud_login;
use crate::error::emit_input_error;
use crate::{DispatchContext, inspect, selector};
#[cfg(feature = "coverage")]
use crate::{cli_args::CloudCli, json_style};

/// Run `fallow cloud login` or `fallow cloud logout`.
#[cfg(feature = "coverage")]
pub(super) fn dispatch_cloud(
    subcommand: CloudCli,
    output: fallow_config::OutputFormat,
    json_style: json_style::JsonStyle,
) -> ExitCode {
    cloud_login::run(&map_cloud_subcommand(subcommand), output, json_style)
}

/// Run `fallow inspect`.
pub(super) fn dispatch_inspect(dispatch: &DispatchContext<'_>, command: Command) -> ExitCode {
    let Command::Inspect {
        file,
        symbol,
        symbol_chain,
        churn,
        cloud,
        repo,
    } = command
    else {
        unreachable!("dispatch_inspect gets only Command::Inspect");
    };
    dispatch_inspect_command(
        dispatch,
        file,
        symbol,
        InspectFlags {
            symbol_chain,
            churn,
            cloud,
            repo,
        },
    )
}

/// The opt-in flags of `fallow inspect`.
struct InspectFlags {
    symbol_chain: bool,
    churn: bool,
    cloud: bool,
    repo: Option<String>,
}

#[cfg(feature = "coverage")]
fn map_cloud_subcommand(sub: CloudCli) -> cloud_login::CloudCommand {
    match sub {
        CloudCli::Login {
            machine_name,
            key_type,
            key_name,
            key_out,
            api_url,
        } => cloud_login::CloudCommand::Login(cloud_login::LoginArgs {
            machine_name,
            key_type,
            key_name,
            key_out,
            api_url,
        }),
        CloudCli::Logout { api_url } => cloud_login::CloudCommand::Logout { api_url },
    }
}

fn dispatch_inspect_command(
    dispatch: &DispatchContext<'_>,
    file: Option<String>,
    symbol: Option<String>,
    flags: InspectFlags,
) -> ExitCode {
    let InspectFlags {
        symbol_chain,
        churn,
        cloud,
        repo,
    } = flags;
    #[cfg(not(feature = "coverage"))]
    if cloud || repo.is_some() {
        return crate::ext_dispatch::missing_coverage(dispatch.output);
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
        None
    };

    inspect::run_inspect(&inspect::InspectOptions {
        root: dispatch.root,
        config_path: dispatch.cli.config.as_ref(),
        output: dispatch.output,
        json_style: dispatch.json_style,
        no_cache: dispatch.cli.no_cache,
        no_production: dispatch.cli.no_production,
        allow_remote_extends: dispatch.cli.allow_remote_extends,
        resolve: Some(&|| dispatch.resolve_run()),
        max_file_size: dispatch.cli.max_file_size,
        threads: dispatch.threads,
        quiet: dispatch.quiet,
        production: dispatch.cli.production,
        workspace: dispatch.cli.workspace.as_ref(),
        target,
        churn_cache_dir: churn_run
            .as_ref()
            .map(|run| run.settings().cache_dir.value().as_path()),
        symbol_chain,
        #[cfg(feature = "coverage")]
        cloud: cloud.then_some(inspect::InspectCloudOptions { repo }),
        type_aware: dispatch.cli.type_aware_override(),
        type_aware_projects: &dispatch.cli.type_aware_project,
        type_aware_require: dispatch.cli.type_aware_require.map(Into::into),
    })
}
