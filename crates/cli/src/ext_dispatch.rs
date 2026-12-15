//! Dispatch only commands named by the host and reserved by a signed sibling.

use std::ffi::OsString;
use std::path::Path;
use std::process::ExitCode;
#[cfg(any(not(feature = "mutation"), not(feature = "coverage"), test))]
use std::time::Duration;

use clap::CommandFactory;
use fallow_output::OutputFormat;
use fallow_output::ProgrammaticError;
use fallow_output::host::HostContext;
#[cfg(any(not(feature = "mutation"), not(feature = "coverage"), test))]
use fallow_process::extension::wire::{ControlFrame, Frame};
use fallow_process::extension::{
    self, Ed25519Verifier, ExtensionEnv, PROTOCOL_VERSION, VerifiedExtension,
};

#[cfg(any(not(feature = "mutation"), not(feature = "coverage"), test))]
use fallow_process::extension::{ClientOptions, ExtensionClient};

use crate::{Cli, error, exit_codes};
use fallow_engine::health::RuntimeCoverageProvider;
#[cfg(any(not(feature = "mutation"), not(feature = "coverage"), test))]
use fallow_output::runtime_coverage_wire as wire;
use fallow_output::runtime_coverage_wire::{
    CloudInspectRequest, RuntimeCoverageFailure, RuntimeCoverageRequest,
};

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
            // Coverage and license already have a group in the main help.
            if row.extension == "fallow-coverage" {
                continue;
            }
            let _ = write!(help, "\n  {:16}  {}", row.name, row.about);
        }
    }
    help
}

pub type ExtensionError = ProgrammaticError;

fn failure(message: impl std::fmt::Display) -> ExtensionError {
    ExtensionError::new(message.to_string(), exit_codes::EXIT_INVALID_INPUT)
        .with_code("FALLOW_EXTENSION")
}

pub fn find(extension: &str, command: &str) -> Result<VerifiedExtension, ExtensionError> {
    let host = std::env::current_exe().map_err(failure)?;
    let verifier = Ed25519Verifier::new(fallow_engine::release_signature::RELEASE_KEYS.ed25519);
    find_in(&host, &verifier, extension, command)
}

fn find_in(
    host: &Path,
    verifier: &Ed25519Verifier,
    extension: &str,
    command: &str,
) -> Result<VerifiedExtension, ExtensionError> {
    extension::discover(host, None, verifier)
        .map_err(|error| failure(format!("Cannot verify {extension}: {error}")))?
        .into_iter()
        .find(|candidate| {
            candidate.manifest().extension_name == extension && reserves(candidate, command)
        })
        .ok_or_else(|| failure(format!("No signed {extension} extension was found.")))
}

fn reserves(extension: &VerifiedExtension, command: &str) -> bool {
    extension
        .manifest()
        .reserved_commands
        .iter()
        .any(|name| name == command)
}

pub fn validate_coverage(output: OutputFormat) -> Result<(), ExitCode> {
    if !cfg!(feature = "coverage")
        && let Err(err) = find("fallow-coverage", "coverage")
    {
        return Err(error::emit_error_with_hint(
            &err.message,
            COVERAGE_HINT,
            exit_codes::INVALID_INPUT,
            output,
        ));
    }
    Ok(())
}

pub struct ExtensionCoverageProvider;
impl RuntimeCoverageProvider for ExtensionCoverageProvider {
    fn analyze(
        &self,
        request: &RuntimeCoverageRequest,
    ) -> Result<fallow_output::RuntimeCoverageReport, RuntimeCoverageFailure> {
        #[cfg(feature = "coverage")]
        let reply = fallow_coverage_runner::analyze_runtime(request);
        #[cfg(not(feature = "coverage"))]
        let reply: wire::RuntimeCoverageReply =
            coverage_exchange(wire::RUNTIME_COVERAGE_CAPABILITY, request).map_err(|err| {
                RuntimeCoverageFailure {
                    message: err.message,
                    exit_code: err.exit_code,
                }
            })?;
        reply.result
    }
}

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
    #[cfg(feature = "coverage")]
    let reply = fallow_coverage_runner::inspect_cloud(&request);
    #[cfg(not(feature = "coverage"))]
    let reply: wire::CloudInspectReply =
        match coverage_exchange(wire::CLOUD_INSPECT_CAPABILITY, &request) {
            Ok(reply) => reply,
            Err(err) => {
                return fallow_output::InspectCloudEvidence::status_only(
                    fallow_output::InspectCloudStatus::Unavailable,
                    err.message,
                    None,
                );
            }
        };
    reply.evidence
}

#[cfg(not(feature = "coverage"))]
fn coverage_exchange<T: serde::de::DeserializeOwned>(
    capability: &str,
    request: &impl serde::Serialize,
) -> Result<T, ExtensionError> {
    let extension = find("fallow-coverage", "coverage")?;
    let bytes = provider_exchange(
        &extension,
        capability,
        &serde_json::to_vec(request).map_err(failure)?,
        ClientOptions {
            env: coverage_environment(Some(capability))
                .absolute_paths(&[
                    "FALLOW_COV_BIN",
                    "FALLOW_COV_BINARY_PATH",
                    "FALLOW_LICENSE_PATH",
                    "FALLOW_CA_BUNDLE",
                    "SSL_CERT_FILE",
                    "SSL_CERT_DIR",
                ])
                .map_err(failure)?,
            max_stream_bytes: wire::MAX_STREAM_BYTES,
            ..ClientOptions::default()
        },
    )?;
    serde_json::from_slice(&bytes).map_err(failure)
}

const NETWORK_AND_TERMINAL_ENV: &[&str] = &[
    "NO_PROXY",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "no_proxy",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "FALLOW_CA_BUNDLE",
    "FALLOW_API_RETRIES",
    "FALLOW_API_RETRY_DELAY",
    "TERM",
    "NO_COLOR",
    "CLICOLOR",
    "CLICOLOR_FORCE",
];

fn coverage_environment(capability: Option<&str>) -> ExtensionEnv {
    ExtensionEnv::from_host(&coverage_environment_names(capability), &[])
}

fn coverage_environment_names(capability: Option<&str>) -> Vec<&'static str> {
    use fallow_output::runtime_coverage_wire::CLOUD_INSPECT_CAPABILITY;
    let mut names = vec![
        "HOME",
        "USERPROFILE",
        "PATH",
        "TMPDIR",
        "TEMP",
        "TMP",
        #[cfg(windows)]
        "SYSTEMROOT",
        #[cfg(windows)]
        "WINDIR",
        #[cfg(windows)]
        "PATHEXT",
        #[cfg(windows)]
        "COMSPEC",
    ];
    if capability != Some(CLOUD_INSPECT_CAPABILITY) {
        names.extend([
            "FALLOW_COV_BIN",
            "FALLOW_COV_BINARY_PATH",
            "FALLOW_LICENSE",
            "FALLOW_LICENSE_PATH",
            "FALLOW_LICENSE_SKEW_TOLERANCE_SECONDS",
        ]);
    }
    if matches!(capability, None | Some(CLOUD_INSPECT_CAPABILITY)) {
        names.extend_from_slice(NETWORK_AND_TERMINAL_ENV);
        names.extend([
            "FALLOW_API_KEY",
            "FALLOW_API_URL",
            "FALLOW_REPO",
            "FALLOW_CREDENTIAL_STORE",
            "XDG_CONFIG_HOME",
            #[cfg(target_os = "linux")]
            "DBUS_SESSION_BUS_ADDRESS",
        ]);
    }
    if capability.is_none() {
        names.extend([
            "FALLOW_RUNTIME_COVERAGE_SOURCE",
            "EMAIL",
            "GITHUB_REPOSITORY",
            "GITHUB_SHA",
            "CI_PROJECT_PATH",
            "CI_COMMIT_SHA",
            "COMMIT_SHA",
        ]);
    }
    names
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
    let root = reference_command();
    let command = clap::Command::new("fallow")
        .subcommands(root.get_subcommands().cloned())
        .subcommand(clap::Command::new("check"));
    let mut error = match command.try_get_matches_from(["fallow", name]) {
        Err(err) if err.kind() == ErrorKind::InvalidSubcommand => err,
        _ => {
            return clap::Error::raw(
                ErrorKind::InvalidSubcommand,
                format!("Unexpected command '{name}'"),
            );
        }
    };
    if let Some(ContextValue::Strings(names)) = error.get(ContextKind::SuggestedSubcommand)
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

fn connect_environment() -> ExtensionEnv {
    // Includes platform directories, the proxy and terminal settings of the
    // HTTP and clap clients, and the provider credentials used by Connect.
    let mut names = vec![
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "PATH",
        // Winsock and child processes need the Windows system environment.
        #[cfg(windows)]
        "SYSTEMROOT",
        #[cfg(windows)]
        "WINDIR",
        #[cfg(windows)]
        "PATHEXT",
        #[cfg(windows)]
        "COMSPEC",
        "TMPDIR",
        "TEMP",
        "TMP",
        "CI",
        "DO_NOT_TRACK",
        "DBUS_SESSION_BUS_ADDRESS",
        "HOSTNAME",
        "COMPUTERNAME",
        "VERCEL",
        "VERCEL_DEPLOYMENT_ID",
        "VSCODE_PID",
        "TERM_PROGRAM",
        "GH_TOKEN",
        "GH_REPO",
        "PR_HEAD_SHA",
    ];
    names.extend_from_slice(NETWORK_AND_TERMINAL_ENV);
    ExtensionEnv::from_host(&names, &["FALLOW_", "GITHUB_", "GITLAB_", "CI_", "RUNNER_"])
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
            let environment = if row.extension == "fallow-coverage" {
                coverage_environment(None)
            } else {
                connect_environment()
            };
            let mut command = extension
                .interactive_command_with_env(&argv, &environment)
                .map_err(failure)?;
            command.env(
                "FALLOW_HOST_CONTEXT",
                serde_json::to_string(host).map_err(failure)?,
            );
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

/// Send one JSON request to a signed provider for its reserved capability.
/// Wire validates lengths, sequence numbers and digests before delivering frames.
#[cfg(any(not(feature = "mutation"), not(feature = "coverage"), test))]
pub fn provider_exchange(
    extension: &VerifiedExtension,
    capability: &str,
    request: &[u8],
    options: ClientOptions,
) -> Result<Vec<u8>, ExtensionError> {
    let streamed = matches!(
        capability,
        wire::RUNTIME_COVERAGE_CAPABILITY | wire::CLOUD_INSPECT_CAPABILITY
    );
    let args = if streamed {
        if extension.manifest().extension_name != "fallow-coverage"
            || !reserves(extension, "coverage")
        {
            return Err(failure("Expected a signed coverage provider"));
        }
        vec![OsString::from("--wire")]
    } else if reserves(extension, capability) {
        Vec::new()
    } else {
        return Err(failure(format!("Extension does not provide {capability}")));
    };
    let mut client = ExtensionClient::spawn(extension, &args, options).map_err(failure)?;
    if streamed {
        use fallow_process::extension::stream;
        let result = (|| -> std::io::Result<Vec<u8>> {
            let deadline = std::time::Instant::now() + Duration::from_mins(30);
            let remaining = || deadline.saturating_duration_since(std::time::Instant::now());
            client.send(
                Frame::Control(ControlFrame::Request {
                    protocol_version: PROTOCOL_VERSION,
                    request_id: 1,
                    payload: serde_json::json!({"capability":capability}),
                }),
                remaining(),
            )?;
            stream::send(request, |frame| client.send(frame, remaining()))?;
            match client.receive(remaining())? {
                Frame::Control(ControlFrame::Response {
                    request_id: 1,
                    payload,
                    ..
                }) if payload.is_null() => {}
                Frame::Control(ControlFrame::Error { message, .. }) => {
                    return Err(std::io::Error::other(message));
                }
                _ => return Err(stream::invalid("Expected coverage response")),
            }
            stream::receive(|| client.receive(remaining()))?
                .ok_or_else(|| stream::invalid("Coverage request cancelled"))
        })();
        let exit = client.cancel();
        if let Ok(exit) = &exit
            && !exit.stderr_tail.is_empty()
        {
            eprint!("{}", String::from_utf8_lossy(&exit.stderr_tail));
        }
        let response = result.map_err(|err| {
            if err.kind() == std::io::ErrorKind::TimedOut {
                failure("Coverage extension exceeded the 30-minute receive timeout")
            } else {
                failure(err)
            }
        })?;
        let exit = exit.map_err(failure)?;
        if exit.forced || !exit.status.success() {
            return Err(failure("Coverage extension did not exit cleanly"));
        }
        return Ok(response);
    }
    let payload = serde_json::from_slice(request).map_err(failure)?;
    let sent = client.send(
        Frame::Control(ControlFrame::Request {
            protocol_version: PROTOCOL_VERSION,
            request_id: 1,
            payload,
        }),
        Duration::from_secs(10),
    );
    let response = sent.map_err(failure).and_then(|()| receive(&mut client));
    let _ = client.cancel();
    response
}

#[cfg(any(not(feature = "mutation"), not(feature = "coverage"), test))]
fn receive(client: &mut ExtensionClient) -> Result<Vec<u8>, ExtensionError> {
    let mut stream = None;
    loop {
        match client.receive(Duration::from_hours(24)).map_err(failure)? {
            Frame::Control(ControlFrame::BinaryStart { stream_id: 1, .. }) if stream.is_none() => {
                stream = Some(Vec::new());
            }
            Frame::BinaryChunk {
                stream_id: 1,
                payload,
                ..
            } => {
                stream
                    .as_mut()
                    .ok_or_else(|| failure("Missing binary stream"))?
                    .extend(payload);
            }
            Frame::Control(ControlFrame::BinaryEnd { stream_id: 1, .. }) => {}
            Frame::Control(ControlFrame::Response {
                request_id: 1,
                payload,
                ..
            }) => {
                return match stream {
                    Some(bytes) if payload == serde_json::json!({"stream_id":1}) => Ok(bytes),
                    Some(_) => Err(failure("Invalid extension response stream")),
                    None => serde_json::to_vec(&payload).map_err(failure),
                };
            }
            Frame::Control(ControlFrame::Error { message, .. }) => return Err(failure(message)),
            _ => return Err(failure("Unexpected extension frame")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use fallow_process::extension::ExtensionManifest;
    use std::fs;

    #[test]
    fn coverage_forwards_network_settings_only_to_cloud_and_interactive_commands() {
        let runtime = coverage_environment_names(Some(wire::RUNTIME_COVERAGE_CAPABILITY));
        let cloud = coverage_environment_names(Some(wire::CLOUD_INSPECT_CAPABILITY));
        let interactive = coverage_environment_names(None);
        for name in NETWORK_AND_TERMINAL_ENV
            .iter()
            .chain(&["FALLOW_API_KEY", "FALLOW_API_URL"])
        {
            assert!(!runtime.contains(name), "{name}");
            assert!(cloud.contains(name), "{name}");
            assert!(interactive.contains(name), "{name}");
        }
        assert!(!cloud.contains(&"FALLOW_LICENSE"));
        assert!(runtime.contains(&"FALLOW_LICENSE"));
    }

    #[cfg(unix)]
    #[test]
    fn signal_exit_reports_the_child_status_without_an_install_hint() {
        use std::os::unix::process::ExitStatusExt as _;
        let status = std::process::ExitStatus::from_raw(15);
        let err = exit_status("fallow-connect", status).expect_err("signal");
        assert!(err.message.contains(&status.to_string()));
        assert!(err.help.is_none());
    }

    #[test]
    fn only_a_signed_sibling_can_claim_mutation() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
        }
        let binary = dir.path().join("fallow-mutation.exe");
        let host = dir.path().join("fallow.exe");
        let path = dir.path().join("mutation.fallow-extension.json");
        // Fixed signature for the canonical manifest of the abc fixture.
        let verifier = Ed25519Verifier::new([
            234, 74, 108, 99, 226, 156, 82, 10, 190, 245, 80, 123, 19, 46, 197, 249, 149, 71, 118,
            174, 190, 190, 123, 146, 66, 30, 234, 105, 20, 70, 210, 44,
        ]);
        for file in [&host, &binary] {
            fs::write(file, b"abc")?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                fs::set_permissions(file, fs::Permissions::from_mode(0o700))?;
            }
        }
        let missing =
            find_in(&host, &verifier, "fallow-mutation", "mutation").expect_err("no manifest");
        assert_eq!(missing.exit_code, 2);
        assert!(missing.message.contains("fallow-mutation"));
        let mut manifest = ExtensionManifest {
            schema_version: 1,
            extension_name: "fallow-mutation".into(),
            reserved_commands: vec!["mutation".into()],
            binary_rel_path: "fallow-mutation.exe".into(),
            binary_sha256: crate::mutation_inspect::sha256_hex(b"abc"),
            protocol_version: PROTOCOL_VERSION,
            signature: String::new(),
        };
        manifest.signature = "d41bac5aef0ab1904b6850d6c27df9962560b8df6162ac2e46a8c2f30c68df89378056cf03ad0c7c1733c181d6e711ac6893bb12ca40cbc65dcab73f1bffa204".to_owned();
        fs::write(&path, serde_json::to_vec(&manifest)?)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        }
        let found = find_in(&host, &verifier, "fallow-mutation", "mutation")?;
        assert!(find_in(&host, &verifier, "fallow-viz", "mutation").is_err());
        assert!(find_in(&host, &verifier, "fallow-mutation", "viz").is_err());
        assert!(provider_exchange(&found, "viz", b"{}", ClientOptions::default()).is_err());
        manifest.reserved_commands.push("extra".into());
        fs::write(&path, serde_json::to_vec(&manifest)?)?;
        assert!(find_in(&host, &verifier, "fallow-mutation", "mutation").is_err());
        Ok(())
    }
}
