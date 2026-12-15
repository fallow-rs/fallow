use std::fmt::Write as _;
use std::fs;

use ed25519_dalek::{Signer, SigningKey};
use fallow_output::runtime_coverage_wire::*;
use fallow_process::extension::wire::MAX_FRAME_BYTES;
use fallow_process::extension::{
    ClientOptions, Ed25519Verifier, ExtensionClient, ExtensionManifest, PROTOCOL_VERSION, discover,
};
use fallow_process::extension::{
    stream,
    wire::{ControlFrame, Frame},
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::time::Duration;

const BINARY: &str = "fallow-coverage.exe";
const MANIFEST: &str = "coverage.fallow-extension.json";

fn install(
    dir: &std::path::Path,
    bytes: &[u8],
    signer: &SigningKey,
) -> Result<ExtensionManifest, Box<dyn std::error::Error>> {
    let binary = dir.join(BINARY);
    fs::write(&binary, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o700))?;
    }
    let mut digest = String::new();
    for byte in Sha256::digest(bytes) {
        write!(digest, "{byte:02x}")?;
    }
    let mut manifest = ExtensionManifest {
        schema_version: 1,
        extension_name: "fallow-coverage".into(),
        reserved_commands: vec!["coverage".into()],
        binary_rel_path: BINARY.into(),
        binary_sha256: digest,
        protocol_version: PROTOCOL_VERSION,
        signature: String::new(),
    };
    manifest.signature = format!("{:x}", signer.sign(&manifest.canonical_payload()?));
    let path = dir.join(MANIFEST);
    fs::write(&path, serde_json::to_vec(&manifest)?)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(manifest)
}

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[cfg(feature = "test-sidecar-key")]
#[path = "common/sign.rs"]
#[expect(
    clippy::expect_used,
    reason = "The shared fixture must sign the test sidecar"
)]
mod sign;

#[test]
fn signed_peer_matches_local_reports() -> TestResult {
    // Isolate both paths from the developer's credentials and installed sidecars.
    if std::env::var_os("FALLOW_WIRE_FIXTURE").is_none() {
        let home = tempfile::tempdir()?;
        let status = std::process::Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "signed_peer_matches_local_reports",
                "--nocapture",
            ])
            .env_clear()
            .env("FALLOW_WIRE_FIXTURE", "1")
            .env("FALLOW_CREDENTIAL_STORE", "none")
            .env("HOME", home.path())
            .env("USERPROFILE", home.path())
            .status()?;
        assert!(status.success());
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let signer = SigningKey::from_bytes(&[42; 32]);
    install(
        root,
        &fs::read(env!("CARGO_BIN_EXE_fallow-coverage"))?,
        &signer,
    )?;
    let peer = discover(
        &root.join(BINARY),
        None,
        &Ed25519Verifier::new(signer.verifying_key().to_bytes()),
    )?
    .pop()
    .ok_or("missing coverage provider")?;
    let cloud = CloudInspectRequest {
        root: root.into(),
        file: "index.ts".into(),
        repo: Some("a".repeat(MAX_FRAME_BYTES + 1)),
    };
    let evidence = serde_json::to_vec(&fallow_coverage_runner::inspect_cloud(&cloud))?;
    assert!(evidence.len() > MAX_FRAME_BYTES);
    exchange(
        &peer,
        CLOUD_INSPECT_CAPABILITY,
        &serde_json::to_vec(&cloud)?,
        &evidence,
    )?;

    let bin = root.join("node_modules/.bin");
    fs::create_dir_all(&bin)?;
    let sidecar = bin.join(format!("fallow-cov{}", std::env::consts::EXE_SUFFIX));
    #[cfg(feature = "test-sidecar-key")]
    {
        fs::copy(env!("CARGO_BIN_EXE_stub_sidecar"), &sidecar)?;
        sign::sign_sidecar_binary(&sidecar);
    }
    #[cfg(not(feature = "test-sidecar-key"))]
    {
        fs::write(&sidecar, b"unsigned")?;
        fs::write(
            bin.join(format!("fallow-cov{}.sig", std::env::consts::EXE_SUFFIX)),
            [0; 64],
        )?;
    }
    let path = root.join("capture.json");
    fs::write(&path, br#"{"result":[]}"#)?;
    let request = RuntimeCoverageRequest {
        root: root.into(),
        project_root: root.into(),
        path,
        min_invocations_hot: 100,
        min_observation_volume: None,
        low_traffic_threshold: None,
        top: None,
        quiet: true,
        files: vec![RuntimeStaticFile {
            path: "index.ts".into(),
            functions: vec![RuntimeStaticFunction {
                name: "render".into(),
                start_line: 1,
                line_count: 5,
                cyclomatic: 2,
                cognitive: 1,
                static_used: true,
                test_covered: false,
                caller_count: 1,
                owner_count: None,
                source_hash: None,
            }],
        }],
    };
    let report = fallow_coverage_runner::analyze_runtime(&request);
    assert_eq!(
        report.result.is_ok(),
        cfg!(feature = "test-sidecar-key"),
        "{report:?}"
    );
    exchange(
        &peer,
        RUNTIME_COVERAGE_CAPABILITY,
        &serde_json::to_vec(&request)?,
        &serde_json::to_vec(&report)?,
    )
}

fn exchange(
    peer: &fallow_process::extension::VerifiedExtension,
    capability: &str,
    request: &[u8],
    expected: &[u8],
) -> TestResult {
    let mut client = ExtensionClient::spawn(
        peer,
        &["--wire".into()],
        ClientOptions {
            env: fallow_process::extension::ExtensionEnv::from_host(
                &["HOME", "USERPROFILE", "FALLOW_CREDENTIAL_STORE"],
                &[],
            ),
            max_stream_bytes: MAX_STREAM_BYTES,
            ..ClientOptions::default()
        },
    )?;
    let timeout = Duration::from_secs(30);
    client.send(
        Frame::Control(ControlFrame::Request {
            protocol_version: PROTOCOL_VERSION,
            request_id: 7,
            payload: json!({"capability":capability}),
        }),
        timeout,
    )?;
    stream::send(request, |frame| client.send(frame, timeout))?;
    assert!(matches!(
        client.receive(timeout)?,
        Frame::Control(ControlFrame::Response {
            request_id: 7,
            payload,
            ..
        }) if payload["version"] == env!("CARGO_PKG_VERSION")
    ));
    let reply = stream::receive(|| client.receive(timeout))?.ok_or("cancelled")?;
    let exit = client.cancel()?;
    assert!(!exit.forced && exit.status.success());
    assert!(reply == expected);
    Ok(())
}

#[test]
fn unknown_capability_returns_error_before_stream() -> TestResult {
    use fallow_process::extension::wire::Wire;
    let mut input = Vec::new();
    let mut writer = Wire::new(&mut input, MAX_STREAM_BYTES);
    let protocol_version = PROTOCOL_VERSION;
    for frame in [
        ControlFrame::Hello { protocol_version },
        ControlFrame::Request {
            protocol_version,
            request_id: 7,
            payload: json!({"capability":"runtime-coverage/2"}),
        },
    ] {
        writer.write_frame(&Frame::Control(frame))?;
    }
    let mut output = Vec::new();
    fallow_coverage_runner::serve(input.as_slice(), &mut output)?;
    let mut reply = Wire::new(output.as_slice(), MAX_STREAM_BYTES);
    assert!(matches!(
        reply.read_frame()?,
        Frame::Control(ControlFrame::Ready { .. })
    ));
    assert!(
        matches!(reply.read_frame()?,Frame::Control(ControlFrame::Error{message,..}) if message=="Unsupported capability")
    );
    Ok(())
}
