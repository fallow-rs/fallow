//! Dispatch only commands named by the host and reserved by a signed sibling.

use crate::{Cli, error, exit_codes};
use clap::CommandFactory;
#[cfg(feature = "coverage")]
use fallow_engine::health::RuntimeCoverageProvider;
pub use fallow_engine::programmatic::extensions::find;
#[cfg(not(feature = "mutation"))]
pub use fallow_engine::programmatic::extensions::provider_exchange;
#[cfg(not(feature = "coverage"))]
pub use fallow_engine::programmatic::extensions::{
    ExtensionCoverageProvider, collect_cloud_section,
};
use fallow_engine::programmatic::extensions::{ExtensionError, failure, prepare_command};
#[cfg(feature = "coverage")]
use fallow_output::runtime_coverage_wire::{
    CloudInspectRequest, RuntimeCoverageFailure, RuntimeCoverageRequest,
};
use fallow_output::{OutputFormat, host::HostContext};
use fallow_process::extension::PROTOCOL_VERSION;
use std::ffi::OsString;
use std::path::Path;
use std::process::ExitCode;

pub struct ExtensionCommand {
    pub name: &'static str,
    pub extension: &'static str,
    pub about: &'static str,
    pub install_hint: &'static str,
}

/// Interactive commands only. Mutation and viz have typed arguments and use Wire v1.
pub const EXTENSION_COMMANDS: &[ExtensionCommand] = &[
    coverage("coverage", "Set up or analyze runtime coverage"),
    coverage("license", "Manage a runtime coverage license"),
    connect(
        "ci",
        "Post and reconcile PR or MR comments, reviews, and check runs",
    ),
    connect(
        "cloud",
        "Log in to Fallow Cloud and store a read-only API key",
    ),
    connect("feedback", "Report a Fallow problem as a GitHub issue"),
    connect("telemetry", "Manage opt-in product telemetry"),
];

const fn connect(name: &'static str, about: &'static str) -> ExtensionCommand {
    ExtensionCommand {
        name,
        about,
        extension: "fallow-connect",
        install_hint: "Install a signed fallow-connect beside fallow, or rebuild fallow-cli with --features connect.",
    }
}

const COVERAGE_HINT: &str = "Install a signed fallow-coverage beside fallow, or rebuild fallow-cli with --features coverage.";
const fn coverage(name: &'static str, about: &'static str) -> ExtensionCommand {
    ExtensionCommand {
        name,
        about,
        extension: "fallow-coverage",
        install_hint: COVERAGE_HINT,
    }
}

#[cfg(feature = "coverage")]
pub use fallow_coverage_runner::CoverageCommand;

#[cfg(not(feature = "coverage"))]
#[derive(Clone, Copy, clap::Subcommand)]
#[expect(
    clippy::empty_enums,
    reason = "Clap requires an enum for a flattened command"
)]
pub enum CoverageCommand {}

#[cfg(feature = "coverage")]
pub fn dispatch_coverage(
    command: CoverageCommand,
    dispatch: &crate::DispatchContext<'_>,
) -> ExitCode {
    command.run(
        &dispatch.run.host,
        dispatch.run_inputs,
        fallow_coverage_runner::HostCallbacks {
            resolved: Some(crate::runtime_support::on_run_resolved),
            failure: Some(|reason| {
                crate::run_facts::observe(|facts| facts.note_failure_reason(reason));
            }),
        },
    )
}
#[cfg(not(feature = "coverage"))]
pub fn dispatch_coverage(command: CoverageCommand, _: &crate::DispatchContext<'_>) -> ExitCode {
    match command {}
}

#[cfg(not(feature = "coverage"))]
impl CoverageCommand {
    pub const fn force_json(self) -> bool {
        match self {}
    }
    pub const fn payload_json(self) -> Option<bool> {
        match self {}
    }
    pub const fn kind(self) -> Option<fallow_config::CommandKind> {
        match self {}
    }
    pub const fn inventory_upload(self) -> bool {
        match self {}
    }
    pub const fn production(self) -> bool {
        match self {}
    }
    pub const fn capture_path(self) -> Option<&'static Path> {
        match self {}
    }
}

#[cfg(feature = "connect")]
pub use fallow_connect::{
    ConnectCommand, InstallCommand, after_run, after_run_with_hint, wait_for_background_tls,
};

pub fn before_run() {
    #[cfg(feature = "connect")]
    fallow_connect::before_run();
}

// A flattened clap tree with no local branches leaves all interactive
// commands to the signed sibling. No value can enter the linked dispatch.
#[cfg(not(feature = "connect"))]
#[derive(Clone, Copy, clap::Subcommand)]
#[expect(clippy::empty_enums, reason = "clap derives Subcommand on enums only")]
pub enum ConnectCommand {}

#[cfg(not(feature = "connect"))]
pub use ConnectCommand as InstallCommand;

#[cfg(not(feature = "connect"))]
impl ConnectCommand {
    fn run(self, _: &HostContext) -> ExitCode {
        match self {}
    }
}

#[cfg(not(feature = "connect"))]
pub fn after_run(_: &fallow_output::host::RunFacts, _: &HostContext) -> bool {
    false
}

#[cfg(not(feature = "connect"))]
pub fn after_run_with_hint(
    facts: &fallow_output::host::RunFacts,
    _: &HostContext,
    hint: impl FnOnce() -> bool,
) -> bool {
    !facts.notice_printed && hint()
}

#[cfg(not(feature = "connect"))]
pub fn wait_for_background_tls(code: ExitCode) -> ExitCode {
    code
}

pub const LINKED: bool = cfg!(feature = "connect");

pub fn command_name(command: Option<&crate::Command>) -> Option<&str> {
    match command {
        #[cfg(feature = "coverage")]
        Some(crate::Command::Runtime(command)) => Some(command.name()),
        Some(crate::Command::Extension(args)) => args.first()?.to_str(),
        #[cfg(feature = "connect")]
        Some(crate::Command::Connect(command)) => Some(match command {
            ConnectCommand::Ci { .. } => "ci",
            ConnectCommand::Telemetry { .. } => "telemetry",
            ConnectCommand::Feedback(_) => "feedback",
            ConnectCommand::Cloud { .. } => "cloud",
        }),
        _ => None,
    }
}

pub fn before_analysis(cli: &mut Cli, fmt: &crate::FormatConfig) -> Option<ExitCode> {
    if !LINKED && cli.allow_remote_extends {
        return Some(missing_network(fmt.output));
    }
    if !matches!(
        command_name(cli.command.as_ref()),
        Some("telemetry" | "feedback")
    ) {
        return None;
    }
    let host = host_context(cli, fmt);
    match cli.command.take()? {
        #[cfg(feature = "connect")]
        crate::Command::Connect(command) => Some(command.run(&host)),
        crate::Command::Extension(args) => Some(dispatch_raw(args, &host)),
        _ => None,
    }
}

pub fn dispatch_connect(
    command: ConnectCommand,
    dispatch: &crate::DispatchContext<'_>,
) -> ExitCode {
    command.run(&dispatch.run.host)
}

pub fn dispatch_install(
    command: InstallCommand,
    dispatch: &crate::DispatchContext<'_>,
) -> ExitCode {
    command.run(&dispatch.run.host)
}

pub fn reference_command() -> clap::Command {
    let mut root = Cli::command();
    for row in EXTENSION_COMMANDS {
        if root.find_subcommand(row.name).is_none() {
            root = root.subcommand(clap::Command::new(row.name).about(row.about));
        }
    }
    root
}

pub fn long_help() -> String {
    use std::fmt::Write as _;
    let mut help = crate::cli_args::TOP_LEVEL_AFTER_LONG_HELP.to_owned();
    if !EXTENSION_COMMANDS.is_empty() {
        help.push_str("\n\nExtensions:");
        for row in EXTENSION_COMMANDS {
            let _ = write!(help, "\n  {:16}  {}", row.name, row.about);
        }
    }
    help
}

pub const COVERAGE_LINKED: bool = cfg!(feature = "coverage");

pub fn validate_coverage(output: OutputFormat) -> Result<(), ExitCode> {
    if !COVERAGE_LINKED && let Err(err) = find("fallow-coverage", "coverage") {
        return Err(error::emit_error_with_hint(
            &err.message,
            COVERAGE_HINT,
            exit_codes::INVALID_INPUT,
            output,
        ));
    }
    Ok(())
}

#[cfg(feature = "coverage")]
pub struct ExtensionCoverageProvider;
#[cfg(feature = "coverage")]
impl RuntimeCoverageProvider for ExtensionCoverageProvider {
    fn analyze(
        &self,
        request: &RuntimeCoverageRequest,
    ) -> Result<fallow_output::RuntimeCoverageReport, RuntimeCoverageFailure> {
        let reply = fallow_coverage_runner::analyze_runtime(request);
        reply.result
    }
}

#[cfg(feature = "coverage")]
pub fn collect_cloud_section(
    root: &Path,
    file: &str,
    repo: Option<&str>,
) -> fallow_output::InspectCloudEvidence {
    let request = CloudInspectRequest {
        root: root.into(),
        file: file.into(),
        repo: repo.map(str::to_owned),
    };
    let reply = fallow_coverage_runner::inspect_cloud(&request);
    reply.evidence
}

fn missing_network(output: OutputFormat) -> ExitCode {
    error::emit_error_with_hint(
        "This build does not support network operations.",
        "Rebuild `fallow-cli` with `--features connect`.",
        exit_codes::INVALID_INPUT,
        output,
    )
}

/// Ask clap for suggestions without the root path or the external fallback.
/// Include the v3 spelling so a typo also gives the migration instruction.
pub fn unknown(name: &str) -> clap::Error {
    use clap::error::{ContextKind, ContextValue, ErrorKind};
    let mut root = reference_command();
    root.build();
    let command = clap::Command::new("fallow")
        .subcommands(
            root.get_subcommands()
                .filter(|sub| sub.get_name() != "help")
                .cloned(),
        )
        .subcommand(clap::Command::new("check"));
    let mut error = match command.try_get_matches_from(["fallow", name]) {
        Err(err) if err.kind() == ErrorKind::InvalidSubcommand => err,
        _ => {
            return clap::Error::raw(
                ErrorKind::InvalidSubcommand,
                format!("Unexpected command '{name}'\n"),
            );
        }
    };
    if name == "mcp-server" {
        error.insert(
            ContextKind::Suggested,
            ContextValue::StyledStrs(vec![
                "This build does not start the MCP server from this command line. To start it, run `fallow-mcp`. The npm package, `cargo install fallow-mcp` and the GitHub release archive supply it.".into(),
            ]),
        );
    } else if name == "lsp-server" {
        error.insert(
            ContextKind::Suggested,
            ContextValue::StyledStrs(vec![
                "This build does not start the language server from this command line. To start it, run `fallow-lsp`. The npm package and the GitHub release archive supply it.".into(),
            ]),
        );
    } else if let Some(ContextValue::Strings(names)) = error.get(ContextKind::SuggestedSubcommand)
        && names.iter().any(|suggestion| suggestion == "check")
    {
        error.insert(
            ContextKind::Suggested,
            ContextValue::StyledStrs(vec![
                "`fallow check` was removed. Use `fallow dead-code`.".into(),
            ]),
        );
    }
    error
}

pub fn run(name: &str, args: Vec<OsString>, host: &HostContext) -> ExitCode {
    let install = connect("type-aware", "Manage type-aware installs");
    let Some(row) = EXTENSION_COMMANDS
        .iter()
        .chain([&install])
        .find(|row| row.name == name)
    else {
        let err = failure(unknown(name)).with_code("FALLOW_INVALID_CLI_ARGUMENTS");
        return error::emit_programmatic_error(&err, host.output, host.json_style);
    };
    let mut argv = vec![OsString::from(row.name)];
    argv.extend(args);
    let result = find(row.extension, name)
        .map_err(|err| err.with_help(row.install_hint))
        .and_then(|extension| {
            let mut command = prepare_command(&extension, &argv, host)?;
            // The host defers opening extension output until verification succeeds.
            if let Some(path) = &host.output_file
                && !argv.iter().any(|arg| arg == "--help" || arg == "-h")
            {
                use fallow_engine::write_guard::{WriteTarget, create_file};
                command.stdout(create_file(path, WriteTarget::Path).map_err(failure)?);
            }
            let status = fallow_process::status(&mut command).map_err(failure)?;
            exit_status(row.extension, status)
        });
    result.unwrap_or_else(|err| error::emit_programmatic_error(&err, host.output, host.json_style))
}

fn exit_status(
    extension: &str,
    status: std::process::ExitStatus,
) -> Result<ExitCode, ExtensionError> {
    status
        .code()
        .and_then(|code| u8::try_from(code).ok())
        .map(ExitCode::from)
        .ok_or_else(|| failure(format!("{extension} ended with {status}")))
}

pub fn dispatch(argv: Vec<OsString>, dispatch: &crate::DispatchContext<'_>) -> ExitCode {
    let mut argv = argv;
    if argv.first().is_some_and(|arg| arg == "coverage") {
        if dispatch.cli.production {
            argv.insert(1, "--production".into());
        } else if dispatch.cli.no_production {
            argv.insert(1, "--no-production".into());
        }
    }
    dispatch_raw(argv, &dispatch.run.host)
}

fn dispatch_raw(argv: Vec<OsString>, host: &HostContext) -> ExitCode {
    let mut args = argv.into_iter();
    let Some(name) = args.next().and_then(|name| name.into_string().ok()) else {
        return error::emit_input_error("Expected an extension command name", host.output);
    };
    run(&name, args.collect(), host)
}

pub fn host_context(cli: &Cli, fmt: &crate::FormatConfig) -> HostContext {
    HostContext {
        protocol: PROTOCOL_VERSION,
        core_version: env!("CARGO_PKG_VERSION").to_owned(),
        core_path: std::env::current_exe().unwrap_or_default(),
        root: std::env::current_dir().unwrap_or_default(),
        config_path: cli.config.clone(),
        output: fmt.output,
        json_style: fmt.json_style,
        quiet: fmt.quiet,
        no_cache: cli.no_cache,
        threads: cli.threads.unwrap_or(1),
        explain: cli.explain,
        changed_since: cli.changed_since.clone(),
        allow_remote_extends: cli.allow_remote_extends,
        output_file: cli.output_file.clone(),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn server_command_names_point_to_their_standalone_binaries() {
        let mcp = super::unknown("mcp-server").to_string();
        assert!(mcp.contains("fallow-mcp"), "{mcp}");
        assert!(mcp.contains("cargo install fallow-mcp"), "{mcp}");

        let lsp = super::unknown("lsp-server").to_string();
        assert!(lsp.contains("fallow-lsp"), "{lsp}");
        assert!(lsp.contains("GitHub release archive"), "{lsp}");
    }

    #[cfg(unix)]
    #[test]
    fn signal_exit_reports_the_child_status_without_an_install_hint() {
        use std::os::unix::process::ExitStatusExt as _;
        let status = std::process::ExitStatus::from_raw(15);
        let err = super::exit_status("fallow-connect", status).expect_err("signal");
        assert!(err.message.contains(&status.to_string()));
        assert!(err.help.is_none());
    }
}
