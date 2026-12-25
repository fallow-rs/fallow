//! Network commands and opt-in delivery for the Fallow command host.
#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "Interactive commands own their terminal output"
)]
#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        reason = "Test fixture setup"
    )
)]

#[cfg(all(feature = "test-sidecar-key", not(debug_assertions)))]
compile_error!("Test keys must never be enabled in release builds");

use clap::{Parser, Subcommand};
use cli_args_ci::CiCli;
use cli_args_cloud::CloudCli;
use cli_args_telemetry::TelemetryCli;
use cloud::login as cloud_login;
use fallow_output::exit_code as exit_codes;
use fallow_output::host::{HostContext, RunFacts, error_emit as error, json_style};
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

mod api_retry;
mod background;
pub mod cloud;
pub mod http;
#[cfg(feature = "license")]
pub mod license;
mod retry_policy;
mod server_text;
pub use background::wait_for_background_tls;
pub use type_aware_setup::HOST_STATUS_COMMAND;
mod ci;
mod ci_input_file;
mod ci_plan;
#[path = "type_aware_setup/cleanup.rs"]
mod cleanup;
mod cli_args_ci;
mod cli_args_cloud;
mod cli_args_telemetry;
mod dispatch_ci;
mod feedback;
mod telemetry;
mod type_aware_setup;
mod update_check;

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub enum CiProviderArg {
    Github,
    Gitlab,
}

#[derive(Subcommand)]
pub enum ConnectCommand {
    /// Connect this machine to Fallow Cloud.
    ///
    /// `login` runs the device flow, shows a code and URL, and saves a
    /// read-only API key in the OS keychain (`fallow-cloud`), or in
    /// `~/.config/fallow/credentials` (mode 0600) if no keychain is available.
    /// `--api-key` and `$FALLOW_API_KEY` override the stored key. `logout`
    /// removes the stored key.
    Cloud {
        #[command(subcommand)]
        subcommand: CloudCli,
    },
    /// Post and reconcile PR or MR comments, reviews, and check runs.
    Ci {
        #[command(subcommand)]
        subcommand: CiCli,
    },
    /// Report a Fallow problem as a GitHub issue.
    ///
    /// Without `--yes`, prints a preview and a prefilled URL without sending
    /// anything. With `--yes`, uses the GitHub CLI (`gh`) to open a public
    /// issue on `fallow-rs/fallow` containing your text plus the Fallow version
    /// and OS (pass `--no-diagnostics` or set `DO_NOT_TRACK=1` to omit
    /// diagnostics).
    Feedback(crate::feedback::FeedbackArgs),
    /// Manage opt-in product telemetry.
    ///
    /// Off by default. Never collects repository names, paths, package names,
    /// source code, config values, raw errors, or raw agent detection data. Run
    /// `fallow telemetry inspect --example` to view the payload schema, or
    /// prefix a command with `FALLOW_TELEMETRY=inspect` to print its exact
    /// payload without sending it.
    Telemetry {
        #[command(subcommand)]
        subcommand: TelemetryCli,
    },
}

#[derive(Clone, Subcommand)]
pub enum InstallCommand {
    /// Install the signed type-aware analysis package for this Fallow version into your user directory.
    ///
    /// Use this with non-npm installs (Homebrew, `cargo install`, or a release
    /// archive). Fallow checks the Node.js platform, downloads the bundle from
    /// the GitHub release, verifies its signatures against the release keys, and
    /// unpacks it. Respects `HTTPS_PROXY`, `HTTP_PROXY`, `NO_PROXY`, and
    /// `FALLOW_CA_BUNDLE`. Requires Node.js 20 or later on `PATH`.
    Setup {
        /// Skip the confirmation prompt. Required if stdin is not a terminal.
        #[arg(long)]
        yes: bool,
        /// Install from a local bundle file instead of downloading it. Matching
        /// `<file>.sig` and `<file>.mldsa65.sig` signature files must be in the
        /// same directory.
        #[arg(long, value_name = "FILE")]
        from: Option<PathBuf>,
    },
    /// Remove type-aware analysis packages for other Fallow versions from the setup directory.
    ///
    /// Keeps the package matching the current Fallow binary.
    Cleanup {
        /// Skip the confirmation prompt. Required if stdin is not a terminal.
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Parser)]
#[command(name = "fallow")]
struct Args {
    #[command(subcommand)]
    command: ExtensionCommand,
}

#[derive(Subcommand)]
enum ExtensionCommand {
    #[command(flatten)]
    Connect(ConnectCommand),
    TypeAware {
        #[command(subcommand)]
        subcommand: InstallCommand,
    },
}

/// Run one interactive command. The first argument is the command name.
#[expect(
    clippy::needless_pass_by_value,
    reason = "The extension entry point owns its invocation context"
)]
pub fn main_from_args(args: Vec<OsString>, host: HostContext) -> ExitCode {
    let args = match Args::try_parse_from(std::iter::once(OsString::from("fallow")).chain(args)) {
        Ok(args) => args,
        Err(err) => {
            if err.use_stderr() {
                return error::emit_input_error_with_style(
                    &err.to_string(),
                    host.output,
                    host.json_style,
                );
            }
            let _ = err.print();
            return ExitCode::SUCCESS;
        }
    };
    match args.command {
        ExtensionCommand::Connect(command) => command.run(&host),
        ExtensionCommand::TypeAware { subcommand } => subcommand.run(&host),
    }
}

impl ConnectCommand {
    pub fn run(self, host: &HostContext) -> ExitCode {
        let output = host.output;
        let style = host.json_style;
        match self {
            Self::Ci {
                subcommand: plan @ CiCli::PlanPrComment { .. },
            } => ci_plan::run(plan, output, style),
            Self::Ci { subcommand } => {
                ci::run(dispatch_ci::map_ci_subcommand(subcommand), output, style)
            }
            Self::Cloud { subcommand } => {
                cloud_login::run(&map_cloud_subcommand(subcommand), output, style, host.quiet)
            }
            Self::Feedback(args) => feedback::run(&args, output, style),
            Self::Telemetry { subcommand } => telemetry::run(subcommand.into(), output, style),
        }
    }
}

impl InstallCommand {
    pub fn run(self, host: &HostContext) -> ExitCode {
        match self {
            Self::Setup { yes, from } => {
                type_aware_setup::run_setup(&type_aware_setup::SetupInput {
                    root: &host.root,
                    core_path: &host.core_path,
                    yes,
                    from: from.as_deref(),
                    output: host.output,
                    json_style: host.json_style,
                })
            }
            Self::Cleanup { yes } => cleanup::run_cleanup(&cleanup::CleanupInput {
                yes,
                output: host.output,
                json_style: host.json_style,
            }),
        }
    }
}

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

/// Start delivery while the host runs its analysis. The exit hook also
/// calls this for hosts that only supply the completed run.
pub fn before_run() {
    static DRAIN: std::sync::Once = std::sync::Once::new();
    DRAIN.call_once(telemetry::flush_spool_in_background);
}

/// Record the run and return whether a notice was printed.
#[must_use]
pub fn after_run(facts: &RunFacts, host: &HostContext) -> bool {
    after_run_with_hint(facts, host, || false)
}

/// Give the host a chance to print a hint before checking for updates.
#[must_use]
pub fn after_run_with_hint(
    facts: &RunFacts,
    host: &HostContext,
    hint: impl FnOnce() -> bool,
) -> bool {
    telemetry::record_workflow(
        &telemetry::WorkflowRecord {
            workflow: facts.workflow,
            output: host.output,
            quiet: host.quiet,
            elapsed: facts.elapsed,
            exit_code: facts.exit_code,
            failure_reason: facts.observations.failure_reason,
            parent_run: facts.parent_run.as_deref(),
            context: facts.context,
        },
        &facts.observations,
    );
    before_run();
    print_notice(
        facts.exit_code == ExitCode::SUCCESS,
        facts.notice_printed,
        || telemetry::maybe_print_opt_in_note(host.output, host.quiet),
        hint,
        || update_check::maybe_nudge(host.output, host.quiet),
    )
}

fn print_notice(
    success: bool,
    cache_notice: bool,
    opt_in: impl FnOnce() -> bool,
    hint: impl FnOnce() -> bool,
    update: impl FnOnce() -> bool,
) -> bool {
    (success && opt_in()) || (!cache_notice && (hint() || (success && update())))
}

/// Write one line to stderr without panicking when the reader closes the pipe.
macro_rules! errln {
    ($($arg:tt)*) => {{
        use ::std::io::Write as _;
        let _ = ::std::writeln!(::std::io::stderr().lock(), $($arg)*);
    }};
}
pub(crate) use errln;

#[cfg(test)]
mod tests {
    use super::print_notice;

    #[test]
    fn exit_notices_stop_after_the_first_eligible_message() {
        let unexpected = || panic!("a lower priority notice ran");
        assert!(print_notice(true, false, || true, unexpected, unexpected));
        assert!(print_notice(true, false, || false, || true, unexpected));
        assert!(print_notice(true, false, || false, || false, || true));
        assert!(!print_notice(true, true, || false, unexpected, unexpected));
        assert!(print_notice(false, false, unexpected, || true, unexpected));
        assert!(!print_notice(
            false,
            false,
            unexpected,
            || false,
            unexpected
        ));
    }
}
