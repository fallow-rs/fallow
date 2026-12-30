//! Signed extension discovery and the runtime coverage protocol.
use crate::health::RuntimeCoverageProvider;
use fallow_output::{
    ProgrammaticError,
    runtime_coverage_wire::{
        self as wire, CloudInspectRequest, RuntimeCoverageFailure, RuntimeCoverageRequest,
    },
};
use fallow_process::extension::{
    self, ClientOptions, Ed25519Verifier, ExtensionClient, ExtensionEnv, PROTOCOL_VERSION,
    VerifiedExtension,
    wire::{ControlFrame, Frame},
};
use std::ffi::OsString;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
/// A discovery or transport error returned to the calling host.
pub type ExtensionError = ProgrammaticError;

/// Convert a transport error to the standard extension diagnostic.
pub fn failure(message: impl std::fmt::Display) -> ExtensionError {
    ExtensionError::new(
        message.to_string(),
        fallow_output::exit_code::EXIT_INVALID_INPUT,
    )
    .with_code("FALLOW_EXTENSION")
}

#[cfg(feature = "testing")]
static TEST_INSTALLATION: std::sync::OnceLock<(std::path::PathBuf, [u8; 32])> =
    std::sync::OnceLock::new();

/// Select the installation and public key for an isolated integration-test host.
/// Only the test executable calls this function. No environment variable or
/// project setting can change the trust root of a shipping host.
#[cfg(feature = "testing")]
pub fn install_test_extensions(host: std::path::PathBuf, key: [u8; 32]) {
    let _ = TEST_INSTALLATION.set((host, key));
}

/// Whether an integration test installed a private signed extension directory.
#[must_use]
pub fn has_test_installation() -> bool {
    #[cfg(feature = "testing")]
    {
        TEST_INSTALLATION.get().is_some()
    }
    #[cfg(not(feature = "testing"))]
    {
        false
    }
}

/// Find a signed sibling that reserves the requested command.
pub fn find(extension: &str, command: &str) -> Result<VerifiedExtension, ExtensionError> {
    #[cfg(feature = "testing")]
    if let Some((host, key)) = TEST_INSTALLATION.get() {
        return find_in(host, &Ed25519Verifier::new(*key), extension, command);
    }
    let host = std::env::current_exe().map_err(failure)?;
    let verifier = Ed25519Verifier::new(crate::release_signature::RELEASE_KEYS.ed25519);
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

/// Prepare a verified command with the environment for its signed sibling.
/// The calling host owns cancellation, output routing and the exit status.
pub fn prepare_command(
    extension: &VerifiedExtension,
    argv: &[OsString],
    host: &fallow_output::host::HostContext,
) -> Result<std::process::Command, ExtensionError> {
    let environment = interactive_environment(extension.manifest().extension_name.as_str())?;
    let mut command = extension
        .interactive_command_with_env(argv, &environment)
        .map_err(failure)?;
    command.env(
        "FALLOW_HOST_CONTEXT",
        serde_json::to_string(host).map_err(failure)?,
    );
    Ok(command)
}

/// Prepare an isolated child command for a provider bundled in the current host
/// binary, using the same filtered environment and `FALLOW_HOST_CONTEXT` contract
/// as a signed sibling.
pub fn prepare_bundled_command(
    program: &Path,
    prefix_args: &[OsString],
    extension: &str,
    argv: &[OsString],
    host: &fallow_output::host::HostContext,
) -> Result<std::process::Command, ExtensionError> {
    let environment = interactive_environment(extension)?;
    let mut command = environment.command(program, prefix_args, argv);
    command.env(
        "FALLOW_HOST_CONTEXT",
        serde_json::to_string(host).map_err(failure)?,
    );
    Ok(command)
}

fn interactive_environment(extension: &str) -> Result<ExtensionEnv, ExtensionError> {
    match extension {
        "fallow-coverage" => Ok(coverage_environment(None)),
        "fallow-connect" => Ok(connect_environment()),
        name => Err(failure(format!("Unsupported interactive extension {name}"))),
    }
}

/// Adapter that wraps a host-provided runtime coverage callback as a
/// [`RuntimeCoverageProvider`].
pub(crate) struct HostCoverageProvider<'a> {
    pub analyze: crate::programmatic::RuntimeCoverageAnalyze,
    pub cancellation: Option<&'a AtomicBool>,
}

impl RuntimeCoverageProvider for HostCoverageProvider<'_> {
    fn analyze(
        &self,
        request: &RuntimeCoverageRequest,
    ) -> Result<fallow_output::RuntimeCoverageReport, RuntimeCoverageFailure> {
        (self.analyze)(request, self.cancellation)
    }
}

/// Run local runtime coverage through an isolated bundled provider child using
/// the framed Wire v1 protocol, filtered environment, closed inherited file
/// descriptors, finite deadline, and cooperative cancellation.
pub fn bundled_runtime_coverage_exchange(
    program: &Path,
    prefix_args: &[OsString],
    request: &RuntimeCoverageRequest,
    cancellation: Option<&AtomicBool>,
) -> Result<fallow_output::RuntimeCoverageReport, RuntimeCoverageFailure> {
    let reply: wire::RuntimeCoverageReply =
        bundled_coverage_exchange(program, prefix_args, request, cancellation).map_err(|err| {
            RuntimeCoverageFailure {
                message: err.message,
                exit_code: err.exit_code,
                code: err.code,
            }
        })?;
    reply.result
}

fn bundled_coverage_exchange(
    program: &Path,
    prefix_args: &[OsString],
    request: &RuntimeCoverageRequest,
    cancellation: Option<&AtomicBool>,
) -> Result<wire::RuntimeCoverageReply, ExtensionError> {
    if cancellation.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
        return Err(ProgrammaticError::new(
            "runtime coverage analysis was cancelled",
            fallow_output::exit_code::EXIT_INVALID_INPUT,
        )
        .with_code("FALLOW_CANCELLED"));
    }
    let capability = wire::RUNTIME_COVERAGE_CAPABILITY;
    let payload = serde_json::to_vec(request).map_err(failure)?;
    let options = coverage_client_options(capability)?;
    let mut args = prefix_args.to_vec();
    args.push(OsString::from("--wire"));
    let client = ExtensionClient::spawn_bundled(program, &args, options).map_err(failure)?;
    let label = program.display().to_string();
    let bytes = streamed_exchange(client, &label, capability, &payload, cancellation)?;
    serde_json::from_slice(&bytes).map_err(failure)
}

/// Run the signed runtime coverage provider.
pub struct ExtensionCoverageProvider;
impl RuntimeCoverageProvider for ExtensionCoverageProvider {
    fn analyze(
        &self,
        request: &RuntimeCoverageRequest,
    ) -> Result<fallow_output::RuntimeCoverageReport, RuntimeCoverageFailure> {
        let reply: wire::RuntimeCoverageReply =
            coverage_exchange(wire::RUNTIME_COVERAGE_CAPABILITY, request).map_err(|err| {
                RuntimeCoverageFailure {
                    message: err.message,
                    exit_code: err.exit_code,
                    code: err.code,
                }
            })?;
        reply.result
    }
}

/// Request cloud inspection evidence from the signed coverage extension.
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

fn coverage_client_options(capability: &str) -> Result<ClientOptions, ExtensionError> {
    Ok(ClientOptions {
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
    })
}

fn coverage_exchange<T: serde::de::DeserializeOwned>(
    capability: &str,
    request: &impl serde::Serialize,
) -> Result<T, ExtensionError> {
    let extension = find("fallow-coverage", "coverage")?;
    let bytes = provider_exchange(
        &extension,
        capability,
        &serde_json::to_vec(request).map_err(failure)?,
        coverage_client_options(capability)?,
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

/// Select the environment for a coverage operation.
pub fn coverage_environment(capability: Option<&str>) -> ExtensionEnv {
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
        // Keep instrumented child profiles in the coverage target directory.
        // Shipping builds omit `cfg(coverage)` and do not embed this name.
        #[cfg(coverage)]
        "LLVM_PROFILE_FILE",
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
            "FALLOW_AGENT_SOURCE",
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
            fallow_config::EnvVar::Production.name(),
            fallow_config::EnvVar::ProductionDeadCode.name(),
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

/// Select the environment for a Connect operation.
pub fn connect_environment() -> ExtensionEnv {
    ExtensionEnv::from_host(
        &connect_environment_names(),
        &["FALLOW_", "GITHUB_", "GITLAB_", "CI_", "RUNNER_"],
    )
}

fn connect_environment_names() -> Vec<&'static str> {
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
        // Keep instrumented child profiles in the coverage target directory.
        // Shipping builds omit `cfg(coverage)` and do not embed this name.
        #[cfg(coverage)]
        "LLVM_PROFILE_FILE",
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
    names
}

/// Send one JSON request to a signed provider for its reserved capability.
/// Wire validates lengths, sequence numbers and digests before delivering frames.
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
        let label = extension.binary_path().display().to_string();
        return streamed_exchange(client, &label, capability, request, None);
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

fn streamed_exchange(
    mut client: ExtensionClient,
    label: &str,
    capability: &str,
    request: &[u8],
    cancellation: Option<&AtomicBool>,
) -> Result<Vec<u8>, ExtensionError> {
    use fallow_process::extension::stream;
    let result = (|| -> std::io::Result<Vec<u8>> {
        let deadline = std::time::Instant::now() + Duration::from_mins(30);
        client.send_until(
            Frame::Control(ControlFrame::Request {
                protocol_version: PROTOCOL_VERSION,
                request_id: 1,
                payload: serde_json::json!({"capability": capability}),
            }),
            deadline,
            cancellation,
        )?;
        stream::send(request, |frame| {
            client.send_until(frame, deadline, cancellation)
        })?;
        match client.receive_until(deadline, cancellation)? {
            Frame::Control(ControlFrame::Response {
                request_id: 1,
                payload,
                ..
            }) => {
                if payload["version"] != env!("CARGO_PKG_VERSION") {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        format!(
                            "Coverage extension '{label}' has version {}. Expected {}.",
                            payload["version"],
                            env!("CARGO_PKG_VERSION")
                        ),
                    ));
                }
            }
            Frame::Control(ControlFrame::Error { message, .. }) => {
                return Err(std::io::Error::other(message));
            }
            _ => return Err(stream::invalid("Expected coverage response")),
        }
        stream::receive(|| client.receive_until(deadline, cancellation))?
            .ok_or_else(|| stream::invalid("Coverage request cancelled"))
    })();
    let exit = client.cancel();
    if let Ok(exit) = &exit
        && !exit.stderr_tail.is_empty()
    {
        use std::io::Write as _;
        let _ = std::io::stderr().write_all(&exit.stderr_tail);
    }
    extension::finish_exchange("Coverage extension", result, exit).map_err(|err| {
        if err.kind() == std::io::ErrorKind::Interrupted
            && cancellation.is_some_and(|flag| flag.load(Ordering::Relaxed))
        {
            ProgrammaticError::new(
                "runtime coverage analysis was cancelled",
                fallow_output::exit_code::EXIT_INVALID_INPUT,
            )
            .with_code("FALLOW_CANCELLED")
        } else if err.kind() == std::io::ErrorKind::TimedOut {
            failure("Coverage extension exceeded the 30-minute receive timeout")
        } else {
            failure(err)
        }
    })
}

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
    fn coverage_forwards_network_and_production_settings_by_capability() {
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
        for name in ["FALLOW_PRODUCTION", "FALLOW_PRODUCTION_DEAD_CODE"] {
            assert!(interactive.contains(&name), "{name}");
            assert!(!cloud.contains(&name), "{name}");
            assert!(!runtime.contains(&name), "{name}");
        }
        assert!(!cloud.contains(&"FALLOW_LICENSE"));
        assert!(runtime.contains(&"FALLOW_LICENSE"));
    }

    #[test]
    fn llvm_profile_file_is_forwarded_only_under_coverage() {
        let expected = cfg!(coverage);
        assert_eq!(
            connect_environment_names().contains(&"LLVM_PROFILE_FILE"),
            expected
        );
        for capability in [
            None,
            Some(wire::RUNTIME_COVERAGE_CAPABILITY),
            Some(wire::CLOUD_INSPECT_CAPABILITY),
        ] {
            assert_eq!(
                coverage_environment_names(capability).contains(&"LLVM_PROFILE_FILE"),
                expected
            );
        }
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
            binary_sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
                .into(),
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

    /// Run a shell provider that sends `reply` as its complete output.
    /// `$1` and `$2` in `script` are the reply file and the size of all frames
    /// that the host sends before Cancel.
    #[cfg(unix)]
    fn run_provider(
        reply: &[u8],
        script: &str,
        cancel_grace: Duration,
    ) -> Result<Vec<u8>, ExtensionError> {
        use fallow_process::extension::{stream, wire::Wire};
        let capability = wire::RUNTIME_COVERAGE_CAPABILITY;
        let protocol_version = PROTOCOL_VERSION;
        let mut sent = Vec::new();
        let mut writer = Wire::new(&mut sent, 64);
        for frame in [
            ControlFrame::Hello { protocol_version },
            ControlFrame::Request {
                protocol_version,
                request_id: 1,
                payload: serde_json::json!({"capability": capability}),
            },
        ] {
            writer
                .write_frame(&Frame::Control(frame))
                .map_err(failure)?;
        }
        stream::send(b"{}", |frame| writer.write_frame(&frame)).map_err(failure)?;
        let dir = tempfile::tempdir().map_err(failure)?;
        let path = dir.path().join("reply");
        fs::write(&path, reply).map_err(failure)?;
        let options = ClientOptions {
            handshake_timeout: Duration::from_secs(60),
            cancel_grace,
            ..coverage_client_options(capability)?
        };
        let client = ExtensionClient::spawn_bundled(
            Path::new("/bin/sh"),
            &[
                "-c".into(),
                script.into(),
                "provider".into(),
                path.into(),
                sent.len().to_string().into(),
            ],
            options,
        )
        .map_err(failure)?;
        streamed_exchange(client, "provider", capability, b"{}", None)
    }

    #[cfg(unix)]
    fn complete_reply(document: &[u8]) -> Vec<u8> {
        use fallow_process::extension::{stream, wire::Wire};
        let protocol_version = PROTOCOL_VERSION;
        let mut reply = Vec::new();
        let mut writer = Wire::new(&mut reply, 64);
        for frame in [
            ControlFrame::Ready { protocol_version },
            ControlFrame::Response {
                protocol_version,
                request_id: 1,
                payload: serde_json::json!({"version": env!("CARGO_PKG_VERSION")}),
            },
        ] {
            writer.write_frame(&Frame::Control(frame)).unwrap();
        }
        stream::send(document, |frame| writer.write_frame(&frame)).unwrap();
        reply
    }

    #[cfg(unix)]
    #[test]
    fn a_forced_stop_keeps_only_a_complete_response() {
        const IGNORE_CANCEL: &str = r#"cat "$1"; exec sleep 60 >&-"#;
        // A provider that exits by itself must not reach the forced stop on a busy machine.
        const EXIT_GRACE: Duration = Duration::from_secs(60);
        let complete = complete_reply(b"document");
        let truncated = &complete[..complete.len() - 1];

        let response = run_provider(&complete, IGNORE_CANCEL, extension::CANCEL_GRACE);
        assert_eq!(response.expect("complete response"), b"document");

        for (reply, script, grace, expected) in [
            (
                truncated,
                IGNORE_CANCEL,
                extension::CANCEL_GRACE,
                "Coverage extension stopped before its response was complete (forced stop)",
            ),
            (
                truncated,
                r#"cat "$1"; head -c "$2" >/dev/null; exit 3"#,
                EXIT_GRACE,
                "Coverage extension stopped before its response was complete (exit status: 3)",
            ),
            (
                &complete,
                r#"cat "$1"; head -c "$(($2 + 1))" >/dev/null; exit 3"#,
                EXIT_GRACE,
                "Coverage extension failed after a complete response (exit status: 3)",
            ),
        ] {
            let error = run_provider(reply, script, grace).expect_err(expected);
            assert_eq!(error.message, expected);
            assert_eq!(error.code.as_deref(), Some("FALLOW_EXTENSION"));
        }
    }
}
