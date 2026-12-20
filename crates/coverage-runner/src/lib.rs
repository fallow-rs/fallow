//! Runtime coverage, sidecar verification and cloud evidence.
#![expect(
    clippy::print_stderr,
    reason = "The command and sidecar report diagnostics on stderr"
)]
#![cfg_attr(
    any(feature = "commands", test),
    expect(
        clippy::print_stdout,
        reason = "Interactive coverage commands print terminal reports"
    )
)]
#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        reason = "Tests require valid fixtures"
    )
)]
use fallow_connect::license;
use fallow_output::exit_code as exit_codes;
use fallow_output::host::HostContext;
use fallow_output::runtime_coverage_wire::{
    CloudInspectReply, CloudInspectRequest, RuntimeCoverageReply, RuntimeCoverageRequest,
};
use std::ffi::OsString;
use std::process::ExitCode;

mod band;
#[path = "coverage/file_context.rs"]
mod file_context;
mod health;
mod inspect_cloud;
mod repo;
mod server;
pub use server::serve;

pub fn analyze_runtime(request: &RuntimeCoverageRequest) -> RuntimeCoverageReply {
    RuntimeCoverageReply {
        result: health::coverage::analyze(request),
    }
}

pub fn inspect_cloud(request: &CloudInspectRequest) -> CloudInspectReply {
    CloudInspectReply {
        evidence: inspect_cloud::collect_cloud_section(
            &request.root,
            &request.file,
            request.repo.as_deref(),
        ),
    }
}

#[cfg(test)]
mod secret_tests;
#[cfg(any(feature = "commands", test))]
use fallow_engine::codeowners;
#[cfg(any(feature = "commands", test))]
use fallow_output::host as report;
#[cfg(any(feature = "commands", test))]
use fallow_output::host::{error_emit as error, json_style};
#[cfg(any(feature = "commands", test))]
mod callbacks;
#[cfg(any(feature = "commands", test))]
mod cli_production;
#[cfg(any(feature = "commands", test))]
mod commands;
#[cfg(any(feature = "commands", test))]
mod coverage;
#[cfg(any(feature = "commands", test))]
pub use callbacks::HostCallbacks;
#[cfg(any(feature = "commands", test))]
pub use commands::{CoverageCommand, benchmark_runtime_coverage_analyze_json};
#[cfg(any(feature = "commands", test))]
mod cli_args_coverage;
#[cfg(any(feature = "commands", test))]
mod cli_args_license;
#[cfg(any(feature = "commands", test))]
#[path = "dispatch_coverage_upload.rs"]
mod coverage_upload;
#[cfg(any(feature = "commands", test))]
#[path = "coverage/setup_cli.rs"]
mod setup_cli;
#[cfg(any(feature = "commands", test))]
mod cli_args {
    pub use super::{cli_args_coverage::*, cli_args_license::*};
}

#[cfg(any(feature = "commands", test))]
#[derive(clap::Parser)]
struct Cli {
    #[command(subcommand)]
    command: CoverageCommand,
    #[arg(long, global = true, conflicts_with = "no_production")]
    production: bool,
    #[arg(long, global = true)]
    no_production: bool,
}

#[cfg(any(feature = "commands", test))]
pub fn main_from_args(args: Vec<OsString>, mut host: HostContext) -> ExitCode {
    use clap::Parser as _;
    let cli = match Cli::try_parse_from(std::iter::once(OsString::from("fallow")).chain(args)) {
        Ok(cli) => cli,
        Err(err) if err.use_stderr() => {
            return error::emit_input_error_with_style(
                &err.to_string(),
                host.output,
                host.json_style,
            );
        }
        Err(err) => {
            let _ = err.print();
            return ExitCode::SUCCESS;
        }
    };
    if cli.command.force_json() {
        host.output = fallow_output::OutputFormat::Json;
    }
    if cli.no_production && (cli.production || cli.command.production()) {
        return error::emit_input_error_with_style(
            "--production cannot be used with --no-production",
            host.output,
            host.json_style,
        );
    }
    let inputs = cli_production::command_inputs(&cli, &host);
    cli.command
        .run(&host, Some(&inputs), HostCallbacks::default())
}

#[cfg(not(any(feature = "commands", test)))]
pub fn main_from_args(_: Vec<OsString>, host: HostContext) -> ExitCode {
    fallow_output::host::error_emit::emit_input_error(
        "For interactive commands, run `cargo install fallow-coverage-runner --features commands`.",
        host.output,
    )
}
