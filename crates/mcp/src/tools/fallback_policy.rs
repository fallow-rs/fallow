//! Only Connect, coverage, cargo-fallow and the isolated Code Mode worker
//! run as children. The Rust route checks the report protocol. The worker
//! checks the server build and its private protocol before it accepts code.

use fallow_engine::programmatic::extensions;
use fallow_output::{OutputFormat, ProgrammaticError, host::HostContext};
use std::ffi::OsString;
use std::process::Command;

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
            "--threads" => host.threads = value()?.parse().map_err(extensions::failure)?,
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
