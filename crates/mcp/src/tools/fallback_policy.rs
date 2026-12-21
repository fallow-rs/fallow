//! Only Connect, coverage, cargo-fallow and the isolated Code Mode worker
//! run as children. The Rust route checks the report protocol. The worker
//! checks the server build and its private protocol before it accepts code.

use fallow_engine::programmatic::extensions;
use fallow_output::{OutputFormat, ProgrammaticError, host::HostContext};
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::{Command, ExitCode};

/// Hidden flag that makes the server executable run a bundled provider in an
/// isolated child process with the same `FALLOW_HOST_CONTEXT` contract as a
/// signed sibling.
const BUNDLED_PROVIDER_FLAG: &str = "--internal-bundled-provider";
/// Multicall subcommand prefix. The standalone `fallow-mcp` binary ignores it
/// while the multicall `fallow` binary routes it to the MCP entry point.
const MCP_SERVER_SUBCOMMAND: &str = "mcp-server";

/// Detect an internal bundled-provider invocation from process arguments
/// (excluding `argv[0]`), returning `(provider_name, provider_args)`.
pub fn bundled_provider_invocation(args: &[OsString]) -> Option<(&str, Vec<OsString>)> {
    let rest = match args.first().and_then(|arg| arg.to_str()) {
        Some(MCP_SERVER_SUBCOMMAND) => &args[1..],
        _ => args,
    };
    if rest.first().and_then(|arg| arg.to_str()) != Some(BUNDLED_PROVIDER_FLAG) {
        return None;
    }
    let provider = rest.get(1).and_then(|arg| arg.to_str()).unwrap_or("");
    let provider_args = rest.get(2..).unwrap_or_default().to_vec();
    Some((provider, provider_args))
}

/// Run a bundled provider inside the isolated child process.
pub fn run_bundled_provider(provider: &str, args: Vec<OsString>) -> ExitCode {
    #[cfg(feature = "coverage")]
    if provider == "fallow-coverage" && args.len() == 1 && args[0] == "--wire" {
        return match fallow_coverage_runner::serve(
            std::io::stdin().lock(),
            std::io::stdout().lock(),
        ) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                use std::io::Write as _;
                let _ = writeln!(std::io::stderr(), "{err}");
                ExitCode::FAILURE
            }
        };
    }
    let host = std::env::var("FALLOW_HOST_CONTEXT")
        .ok()
        .and_then(|raw| serde_json::from_str::<HostContext>(&raw).ok());
    let Some(host) = host.filter(|host| {
        host.protocol == fallow_process::extension::PROTOCOL_VERSION
            && host.core_version == env!("CARGO_PKG_VERSION")
            && host.core_path.is_absolute()
            && host.root.is_absolute()
    }) else {
        let _ = std::io::Write::write_all(
            &mut std::io::stderr(),
            b"Missing or incompatible FALLOW_HOST_CONTEXT. Run this command through fallow.\n",
        );
        return fallow_output::exit_code::exit_invalid_input();
    };
    #[cfg(not(any(feature = "connect", feature = "coverage")))]
    let _ = (args, host);
    match provider {
        #[cfg(feature = "connect")]
        "fallow-connect" => {
            fallow_output::host::sink::finish_stdout(fallow_connect::main_from_args(args, host))
        }
        #[cfg(feature = "coverage")]
        "fallow-coverage" => fallow_output::host::sink::finish_stdout(
            fallow_coverage_runner::main_from_args(args, host),
        ),
        _ => {
            let _ = std::io::Write::write_all(
                &mut std::io::stderr(),
                b"Unsupported bundled provider.\n",
            );
            fallow_output::exit_code::exit_invalid_input()
        }
    }
}

/// Return the bundled local runtime coverage provider for standard builds,
/// deferring to signed sibling discovery when a build omits the `coverage`
/// feature or when an integration test installs a private extension directory.
#[cfg(feature = "coverage")]
pub(super) fn bundled_runtime_coverage_provider()
-> Option<fallow_engine::programmatic::RuntimeCoverageAnalyze> {
    if extensions::has_test_installation() {
        return None;
    }
    Some(run_bundled_runtime_coverage)
}

#[cfg(feature = "coverage")]
fn run_bundled_runtime_coverage(
    request: &fallow_output::runtime_coverage_wire::RuntimeCoverageRequest,
    cancellation: Option<&std::sync::atomic::AtomicBool>,
) -> Result<
    fallow_output::RuntimeCoverageReport,
    fallow_output::runtime_coverage_wire::RuntimeCoverageFailure,
> {
    let program = bundled_program().map_err(|err| {
        fallow_output::runtime_coverage_wire::RuntimeCoverageFailure {
            message: err.message,
            exit_code: err.exit_code,
            code: err.code,
        }
    })?;
    let prefix = [
        OsString::from(MCP_SERVER_SUBCOMMAND),
        OsString::from(BUNDLED_PROVIDER_FLAG),
        OsString::from("fallow-coverage"),
    ];
    extensions::bundled_runtime_coverage_exchange(&program, &prefix, request, cancellation)
}

#[cfg(not(feature = "coverage"))]
pub(super) fn bundled_runtime_coverage_provider()
-> Option<fallow_engine::programmatic::RuntimeCoverageAnalyze> {
    None
}

fn provider_bundled(binary: &str) -> bool {
    if extensions::has_test_installation() {
        return false;
    }
    (binary == "fallow-connect" && cfg!(feature = "connect"))
        || (binary == "fallow-coverage" && cfg!(feature = "coverage"))
}

#[cfg_attr(
    target_os = "linux",
    expect(
        clippy::unnecessary_wraps,
        reason = "non-Linux platforms call std::env::current_exe() which is fallible"
    )
)]
fn bundled_program() -> Result<PathBuf, ProgrammaticError> {
    #[cfg(target_os = "linux")]
    {
        Ok(PathBuf::from("/proc/self/exe"))
    }
    #[cfg(not(target_os = "linux"))]
    {
        std::env::current_exe().map_err(extensions::failure)
    }
}

fn extension_args(args: &[String]) -> Result<(HostContext, Vec<OsString>), ProgrammaticError> {
    let mut host = HostContext {
        protocol: fallow_process::extension::PROTOCOL_VERSION,
        core_version: env!("CARGO_PKG_VERSION").into(),
        core_path: std::env::current_exe().map_err(extensions::failure)?,
        root: std::env::current_dir().map_err(extensions::failure)?,
        config_path: None,
        output: OutputFormat::Json,
        json_style: fallow_output::host::JsonStyle::default(),
        quiet: true,
        no_cache: false,
        threads: 1,
        explain: false,
        changed_since: None,
        allow_remote_extends: false,
        output_file: None,
    };
    let mut argv = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .ok_or_else(|| extensions::failure(format!("Missing value for {arg}")))
        };
        match arg.as_str() {
            "--" => {
                argv.push(arg.into());
                argv.extend(args.map(OsString::from));
                break;
            }
            "--format" => {
                if value()? != "json" {
                    return Err(extensions::failure("Expected JSON output"));
                }
            }
            "--quiet" => (),
            "--explain" => host.explain = true,
            "--base" => host.changed_since = Some(value()?.clone()),
            "--root" => host.root = host.root.join(value()?),
            "--config" => host.config_path = Some(value()?.into()),
            "--no-cache" => host.no_cache = true,
            "--threads" => {
                let parsed: usize = value()?.parse().map_err(extensions::failure)?;
                let max_threads = fallow_engine::thread_pool::MAX_THREADS;
                if parsed == 0 || parsed > max_threads {
                    return Err(ProgrammaticError::new(
                        format!("threads must be between 1 and {max_threads}, got {parsed}"),
                        2,
                    )
                    .with_code("FALLOW_INVALID_THREADS")
                    .with_context("analysis.threads"));
                }
                host.threads = parsed;
            }
            "--allow-remote-extends" => host.allow_remote_extends = true,
            // A filter value that starts with a dash still belongs to the filter.
            "--repo"
            | "--project-id"
            | "--file"
            | "--function"
            | "--environment"
            | "--commit-sha"
            | "--sha"
            | "--change"
            | "--limit"
            | "--cursor"
            | "--coverage-period"
            | "--min-invocations-hot"
            | "--top" => argv.push(format!("{arg}={}", value()?).into()),
            _ => argv.push(arg.into()),
        }
    }
    Ok((host, argv))
}

/// The signed sibling rejects the host context before it parses any arguments
/// if the host and extension versions differ.
pub(super) fn extension_command(test_binary: &str, args: &[String]) -> Result<Command, String> {
    #[cfg(not(test))]
    let _ = test_binary;
    #[cfg(test)]
    if std::path::Path::new(test_binary).is_absolute() {
        let mut command = Command::new(test_binary);
        command.args(args);
        return Ok(command);
    }
    signed_command(args).map_err(|error| super::api_runtime::programmatic_error_body(&error))
}

fn signed_command(args: &[String]) -> Result<Command, ProgrammaticError> {
    let name = args.first().map_or("", String::as_str);
    let binary = match name {
        "feedback" | "telemetry" => "fallow-connect",
        "coverage" => "fallow-coverage",
        _ => {
            return Err(extensions::failure(format!(
                "Unsupported extension command {name}"
            )));
        }
    };
    let (host, argv) = extension_args(args)?;
    if provider_bundled(binary) {
        let program = bundled_program()?;
        let prefix = [
            OsString::from(MCP_SERVER_SUBCOMMAND),
            OsString::from(BUNDLED_PROVIDER_FLAG),
            OsString::from(binary),
        ];
        return extensions::prepare_bundled_command(&program, &prefix, binary, &argv, &host);
    }
    let extension = extensions::find(binary, name)?;
    extensions::prepare_command(&extension, &argv, &host)
}

pub(super) async fn prepare(
    binary: &str,
    args: &[String],
) -> Result<tokio::process::Command, String> {
    let binary = binary.to_owned();
    let args = args.to_vec();
    tokio::task::spawn_blocking(move || extension_command(&binary, &args).map(Into::into))
        .await
        .map_err(|error| super::validation_error_body(error.to_string()))?
}

pub(super) fn check_version(path: &str, stderr: &str) -> Result<(), String> {
    if stderr.contains("Missing or incompatible FALLOW_HOST_CONTEXT") {
        return Err(super::typed_validation_error_body(
            format!(
                "Extension '{path}' rejected Fallow {}.",
                env!("CARGO_PKG_VERSION")
            ),
            "FALLOW_MCP_EXTENSION_VERSION_MISMATCH",
            "Install the extension for this version of Fallow.",
            "core_version",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The signed command dispatcher is shared by Connect and coverage.
    /// The Rust and Code Mode routes own their protocol handshakes.
    #[test]
    fn only_external_binary_routes_start_children() {
        let routes = [
            (
                "fallow-connect",
                &["feedback.rs", "call_telemetry.rs", "telemetry_consent.rs"][..],
            ),
            (
                "fallow-coverage",
                &[
                    "cloud_reads.rs",
                    "cloud_runtime_context.rs",
                    "code_mode.rs",
                    "code_mode_subprocess.rs",
                ][..],
            ),
            ("cargo-fallow", &["rust.rs"][..]),
            ("Code Mode worker", &["code_mode_worker_process.rs"][..]),
        ];
        let mut allowed: Vec<_> = routes
            .iter()
            .flat_map(|(_, files)| files.iter().copied())
            .collect();
        let tools = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
            .join("src/tools");
        for entry in std::fs::read_dir(tools).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|ext| ext != "rs") {
                continue;
            }
            let name = path.file_name().unwrap().to_str().unwrap();
            if matches!(name, "mod.rs" | "fallback_policy.rs") {
                continue;
            }
            let source = std::fs::read_to_string(&path).unwrap();
            let production = source.split("mod tests {").next().unwrap();
            let dispatches = [
                "Command::new(",
                "run_tool_with_limit(",
                "run_cloud_tool(",
                "fallback_policy::prepare(",
                "extension_command(",
                "run_extension_sync(",
            ]
            .iter()
            .any(|call| production.contains(call));
            if dispatches {
                assert!(
                    allowed.contains(&name),
                    "{name} cannot launch a child process"
                );
                allowed.retain(|file| *file != name);
            }
        }
        assert!(allowed.is_empty(), "Remove unused child routes {allowed:?}");
    }

    #[test]
    fn only_extensions_can_request_signed_dispatch() {
        for name in [
            "audit",
            "dead-code",
            "health",
            "fix",
            "inspect",
            "guard",
            "fallow",
        ] {
            assert!(
                signed_command(&[name.into()])
                    .unwrap_err()
                    .message
                    .contains("Unsupported extension command")
            );
        }
    }

    #[test]
    fn extension_context_preserves_literal_arguments() {
        let (host, args) = extension_args(
            &["feedback", "--quiet", "--format", "json", "--", "--root"].map(String::from),
        )
        .unwrap();
        assert_eq!(args, ["feedback", "--", "--root"]);
        assert_eq!(host.core_version, env!("CARGO_PKG_VERSION"));
        assert!(host.core_path.is_absolute());
        let (host, args) = extension_args(
            &["coverage", "review-packet", "--file", "--no-cache"].map(String::from),
        )
        .unwrap();
        assert_eq!(args[2], "--file=--no-cache");
        assert!(!host.no_cache);
    }

    #[test]
    fn version_refusal_names_the_extension() {
        let error = check_version(
            "/bin/fallow-connect",
            "Missing or incompatible FALLOW_HOST_CONTEXT.",
        )
        .unwrap_err();
        let body: serde_json::Value = serde_json::from_str(&error).unwrap();
        assert_eq!(body["code"], "FALLOW_MCP_EXTENSION_VERSION_MISMATCH");
        assert!(
            body["message"]
                .as_str()
                .unwrap()
                .contains("/bin/fallow-connect")
        );
    }
}
