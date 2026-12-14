//! Host for a signed sibling mutation extension. A project and its executable
//! search path cannot select the extension.

use std::process::ExitCode;
use std::time::Duration;

use fallow_api::ProgrammaticError;
use fallow_config::OutputFormat;
use fallow_engine::programmatic::mutation::{
    MutationTestRunPreparation, Operation, Request, Response, RunOptions,
};
use fallow_process::extension::wire::{ControlFrame, Frame};
use fallow_process::extension::{
    ClientOptions, Ed25519Verifier, ExtensionClient, PROTOCOL_VERSION, VerifiedExtension, discover,
};
use serde_json::Value;

#[path = "mutation_options.rs"]
mod options;
pub use options::*;
#[path = "mutation_cli_diff.rs"]
mod diff;

type MutationRunOptions = RunOptions<Option<Vec<String>>, Vec<Value>>;

const HINT: &str =
    "Rebuild with --features mutation or install the signed fallow-mutation extension";
const REQUEST_ID: u64 = 1;

pub fn installed() -> Result<VerifiedExtension, ProgrammaticError> {
    let host = std::env::current_exe().map_err(extension_error)?;
    let verifier =
        Ed25519Verifier::new(fallow_api::type_aware_setup::release_signing_keys().ed25519);
    find_extension(&host, &verifier)
}

fn find_extension(
    host: &std::path::Path,
    verifier: &Ed25519Verifier,
) -> Result<VerifiedExtension, ProgrammaticError> {
    discover(host, None, verifier)
        .map_err(extension_error)?
        .into_iter()
        .find(|extension| {
            let manifest = extension.manifest();
            manifest.extension_name == "fallow-mutation"
                && manifest
                    .reserved_commands
                    .iter()
                    .any(|name| name == "mutation")
        })
        .ok_or_else(|| extension_error("No signed fallow-mutation extension was found"))
}

fn extension_error(error: impl std::fmt::Display) -> ProgrammaticError {
    ProgrammaticError::new(error.to_string(), INPUT_EXIT_CODE)
        .with_code("FALLOW_MUTATION_EXTENSION")
        .with_help(HINT)
}

fn receive(client: &mut ExtensionClient) -> Result<Response, ProgrammaticError> {
    let mut stream = None;
    let mut verified = false;
    loop {
        let frame = client
            .receive(Duration::from_hours(24))
            .map_err(extension_error)?;
        match frame {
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
                    .ok_or_else(|| extension_error("Missing binary stream"))?
                    .extend(payload);
            }
            Frame::Control(ControlFrame::BinaryEnd { stream_id: 1, .. }) => verified = true,
            Frame::Control(ControlFrame::Response {
                request_id: REQUEST_ID,
                payload,
                ..
            }) => {
                let result = if let Some(bytes) = stream {
                    if !verified || payload != serde_json::json!({"stream_id":1}) {
                        return Err(extension_error("Invalid mutation report stream"));
                    }
                    serde_json::from_slice(&bytes)
                } else {
                    serde_json::from_value(payload)
                };
                return result.map_err(extension_error)?;
            }
            Frame::Control(ControlFrame::Error { message, .. }) => {
                return Err(extension_error(message));
            }
            _ => return Err(extension_error("Unexpected mutation extension frame")),
        }
    }
}

fn invoke(
    extension: &VerifiedExtension,
    request: Request<MutationRunOptions>,
) -> Result<Response, ProgrammaticError> {
    let payload = serde_json::to_value(request).map_err(extension_error)?;
    let paths = fallow_process::HostPaths::from_env();
    let mut client = ExtensionClient::spawn_with_search_path(
        extension,
        &[],
        ClientOptions {
            max_stream_bytes: 256 * 1024 * 1024,
            ..ClientOptions::default()
        },
        paths.search_path.as_deref(),
    )
    .map_err(extension_error)?;
    let sent = client.send(
        Frame::Control(ControlFrame::Request {
            protocol_version: PROTOCOL_VERSION,
            request_id: REQUEST_ID,
            payload,
        }),
        Duration::from_secs(10),
    );
    let response = sent
        .map_err(extension_error)
        .and_then(|()| receive(&mut client));
    let _ = client.cancel();
    response
}

fn operation(input: &MutationCliInput<'_>) -> Result<Operation, ProgrammaticError> {
    if input.args.recheck || input.args.compare.is_some() {
        return Err(input_error(
            "Recheck and comparison require --features mutation",
            "mutation",
        ));
    }
    if input.args.plan {
        refuse_run_flags_in_plan(&input.args)?;
        if input.subcommand.is_some() {
            return Err(input_error(
                "--plan cannot run a mutation subcommand",
                "mutation.plan",
            ));
        }
        return Ok(Operation::Plan);
    }
    match &input.subcommand {
        None => Ok(Operation::Run),
        Some(MutationSubcommand::Claims { claims }) => {
            Ok(Operation::Claims(absolute_output_path(claims)))
        }
        Some(MutationSubcommand::Laws { laws }) => Ok(Operation::Laws(absolute_output_path(laws))),
        Some(MutationSubcommand::VerifyTests) => Ok(Operation::VerifyTests),
        Some(MutationSubcommand::TestRun { .. }) => Ok(Operation::PrepareTestRun),
        Some(
            MutationSubcommand::Inspect { .. }
            | MutationSubcommand::Tasks { .. }
            | MutationSubcommand::Export { .. },
        ) => Err(input_error(
            "Saved report commands require --features mutation",
            "mutation",
        )),
    }
}

fn execute(
    input: &MutationCliInput<'_>,
    extension: &VerifiedExtension,
    operation: Operation,
) -> Result<Response, ProgrammaticError> {
    let mut options = run_options(input)?;
    let patch = diff::prepare(&mut options, input.root)?;
    options.analysis.root = Some(absolute_output_path(input.root));
    options.analysis.config_path = input.config_path.map(absolute_output_path);
    if let Some(runtime) = &options.runtime
        && runtime.file_name() != Some(runtime.as_os_str())
    {
        options.runtime = Some(absolute_output_path(runtime));
    }
    let request = Request {
        operation,
        options,
        authored_path: input
            .args
            .authored_mutants
            .as_deref()
            .map(absolute_output_path),
        verdicts: input.args.verdicts.as_deref().map(absolute_output_path),
        min_score: min_score(input)?,
        min_coverage: min_coverage(input)?,
        report_only: crate::gates::report_only(),
    };
    invoke(extension, request).map_err(|error| diff::contextualize(error, patch.as_ref()))
}

pub fn prepare(
    input: &MutationCliInput<'_>,
    extension: &VerifiedExtension,
) -> Result<MutationTestRunPreparation, ProgrammaticError> {
    let response = execute(input, extension, Operation::PrepareTestRun)?;
    serde_json::from_value(response.document).map_err(extension_error)
}

pub fn run(input: &MutationCliInput<'_>, extension: &VerifiedExtension) -> ExitCode {
    if !matches!(input.output, OutputFormat::Human | OutputFormat::Json) {
        return crate::error::emit_input_error_with_style(
            "`fallow mutation` supports only human and json output",
            input.output,
            input.json_style,
        );
    }
    let result = operation(input).and_then(|op| execute(input, extension, op));
    let response = match result {
        Ok(response) => response,
        Err(error) => {
            return crate::error::emit_programmatic_error(&error, input.output, input.json_style);
        }
    };
    let value = response.document;
    if let Some(path) = input.output_file
        && let Err(code) = crate::redirect_report_to_file(path, input.output)
    {
        return code;
    }
    if matches!(input.output, OutputFormat::Human) && value["kind"] == "mutation-plan" {
        crate::report::sink::outln!(
            "Mutation plan: {} planned, {} pending",
            value["counts"]["planned"],
            value["counts"]["pending"]
        );
    } else if matches!(input.output, OutputFormat::Human) && value["kind"] == "mutation" {
        let counts = &value["summary"]["counts"];
        crate::report::sink::outln!(
            "Mutation report: {} killed, {} survived",
            counts["killed"],
            counts["survived"]
        );
    } else {
        match input.json_style.serialize(&value) {
            Ok(json) => crate::report::sink::outln!("{json}"),
            Err(error) => {
                return crate::error::emit_programmatic_error(
                    &extension_error(error),
                    input.output,
                    input.json_style,
                );
            }
        }
    }
    if let Some(path) = input.output_file
        && let Err(code) = crate::finalize_report_file(path, input.quiet, input.output)
    {
        return code;
    }
    ExitCode::from(response.exit_code)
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
        let missing = find_extension(&host, &verifier).expect_err("no manifest");
        assert_eq!(missing.exit_code, 2);
        assert_eq!(missing.help.as_deref(), Some(HINT));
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
        find_extension(&host, &verifier)?;
        manifest.reserved_commands.push("extra".into());
        fs::write(&path, serde_json::to_vec(&manifest)?)?;
        assert!(find_extension(&host, &verifier).is_err());
        Ok(())
    }
}
