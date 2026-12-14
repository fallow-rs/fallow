//! Dispatch only commands named by the host and reserved by a signed sibling.

use std::ffi::OsString;
use std::path::Path;
use std::process::ExitCode;
#[cfg(any(not(feature = "mutation"), test))]
use std::time::Duration;

use clap::CommandFactory;
#[cfg(not(feature = "coverage"))]
use fallow_output::OutputFormat;
use fallow_output::ProgrammaticError;
use fallow_output::host::HostContext;
#[cfg(any(not(feature = "mutation"), test))]
use fallow_process::extension::wire::{ControlFrame, Frame};
use fallow_process::extension::{
    self, Ed25519Verifier, ExtensionEnv, PROTOCOL_VERSION, VerifiedExtension,
};

#[cfg(any(not(feature = "mutation"), test))]
use fallow_process::extension::{ClientOptions, ExtensionClient};

use crate::{Cli, error, exit_codes};

pub struct ExtensionCommand {
    pub name: &'static str,
    pub extension: &'static str,
    pub about: &'static str,
    pub install_hint: &'static str,
}

/// Interactive commands only. Mutation and viz have typed arguments and use Wire v1.
pub const EXTENSION_COMMANDS: &[ExtensionCommand] = &[];

pub fn reference_command() -> clap::Command {
    Cli::command().subcommands(
        EXTENSION_COMMANDS
            .iter()
            .map(|row| clap::Command::new(row.name).about(row.about)),
    )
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

pub type ExtensionError = ProgrammaticError;

fn failure(message: impl std::fmt::Display) -> ExtensionError {
    ExtensionError::new(message.to_string(), exit_codes::EXIT_INVALID_INPUT)
        .with_code("FALLOW_EXTENSION")
}

pub fn find(extension: &str, command: &str) -> Result<VerifiedExtension, ExtensionError> {
    let host = std::env::current_exe().map_err(failure)?;
    let verifier =
        Ed25519Verifier::new(fallow_api::type_aware_setup::release_signing_keys().ed25519);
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

#[cfg(not(feature = "coverage"))]
pub fn missing_coverage(output: OutputFormat) -> ExitCode {
    error::emit_error_with_hint(
        "This build does not support runtime coverage, licenses or Fallow Cloud.",
        "Rebuild `fallow-cli` with `--features coverage`.",
        exit_codes::INVALID_INPUT,
        output,
    )
}

#[cfg(not(feature = "network"))]
pub fn missing_network(output: OutputFormat) -> ExitCode {
    error::emit_error_with_hint(
        "This build does not support network operations.",
        "Rebuild `fallow-cli` with `--features network`.",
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

#[expect(
    clippy::needless_pass_by_value,
    reason = "dispatch takes ownership of the arguments and host context for one invocation"
)]
pub fn run(name: &str, args: Vec<OsString>, host: HostContext) -> ExitCode {
    let Some(row) = EXTENSION_COMMANDS.iter().find(|row| row.name == name) else {
        let err = failure(unknown(name)).with_code("FALLOW_INVALID_CLI_ARGUMENTS");
        return error::emit_programmatic_error(&err, host.output, host.json_style);
    };
    let mut argv = vec![OsString::from(row.name)];
    argv.extend(args);
    let result = find(row.extension, name).and_then(|extension| {
        let mut command = extension
            .interactive_command_with_env(&argv, &ExtensionEnv::default())
            .map_err(failure)?;
        command.env(
            "FALLOW_HOST_CONTEXT",
            serde_json::to_string(&host).map_err(failure)?,
        );
        let status = fallow_process::status(&mut command).map_err(failure)?;
        let code = status
            .code()
            .and_then(|code| u8::try_from(code).ok())
            .ok_or_else(|| failure(format!("{} exited without a valid status", row.extension)))?;
        Ok(ExitCode::from(code))
    });
    result.unwrap_or_else(|err| {
        error::emit_programmatic_error(
            &err.with_help(row.install_hint),
            host.output,
            host.json_style,
        )
    })
}

pub fn dispatch(argv: Vec<OsString>, dispatch: &crate::DispatchContext<'_>) -> ExitCode {
    let mut args = argv.into_iter();
    let Some(name) = args.next().and_then(|name| name.into_string().ok()) else {
        return error::emit_input_error("Expected an extension command name", dispatch.output);
    };
    let cli = dispatch.cli;
    let core_path = match std::env::current_exe() {
        Ok(path) => path,
        Err(err) => return error::emit_input_error(&err.to_string(), dispatch.output),
    };
    let host = HostContext {
        protocol: PROTOCOL_VERSION,
        core_version: env!("CARGO_PKG_VERSION").to_owned(),
        core_path,
        root: dispatch.root.to_owned(),
        config_path: cli.config.clone(),
        output: dispatch.output,
        json_style: dispatch.json_style,
        quiet: dispatch.quiet,
        no_cache: cli.no_cache,
        threads: dispatch.threads,
        explain: cli.explain,
        changed_since: cli.changed_since.clone(),
        allow_remote_extends: cli.allow_remote_extends,
        output_file: cli.output_file.clone(),
    };
    run(&name, args.collect(), host)
}

/// Send one JSON request to a signed provider for its reserved capability.
/// Wire validates lengths, sequence numbers and digests before delivering frames.
#[cfg(any(not(feature = "mutation"), test))]
pub fn provider_exchange(
    extension: &VerifiedExtension,
    capability: &str,
    request: &[u8],
    options: ClientOptions,
) -> Result<Vec<u8>, ExtensionError> {
    if !reserves(extension, capability) {
        return Err(failure(format!("Extension does not provide {capability}")));
    }
    let payload = serde_json::from_slice(request).map_err(failure)?;
    let mut client = ExtensionClient::spawn(extension, &[], options).map_err(failure)?;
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

#[cfg(any(not(feature = "mutation"), test))]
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
    use ed25519_dalek::{Signer as _, SigningKey};
    use fallow_process::extension::ExtensionManifest;
    use std::fs;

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
        let key = SigningKey::from_bytes(&[7; 32]);
        let verifier = Ed25519Verifier::new(key.verifying_key().to_bytes());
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
        manifest.signature = format!("{:x}", key.sign(&manifest.canonical_payload()?));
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
