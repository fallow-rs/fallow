//! Start the real stdio server with a private installation for one test.
//! The test process owns the signing key. The server verifies the manifest,
//! executable hash and reserved commands with the production verifier.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "fixture setup failures stop the test"
)]
use ed25519_dalek::{Signer, SigningKey};
use fallow_process::extension::{ExtensionManifest, PROTOCOL_VERSION};
use std::fmt::Write as _;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

const HOST_PATH: &str = "FALLOW_TEST_EXTENSION_HOST";
pub const CONSENT_IDLE_MS: &str = "FALLOW_TEST_CONSENT_IDLE_MS";
const SEED: [u8; 32] = [7; 32];

pub fn binary(name: &str) -> PathBuf {
    let path = crate::cargo_profile_dir().join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    assert!(
        path.is_file(),
        "Build the test extensions with cargo build -p fallow-coverage-runner -p fallow-connect. Missing {}",
        path.display()
    );
    path
}

pub fn server(executable: &Path, name: &str, commands: &[&str]) -> (Command, tempfile::TempDir) {
    let temp = tempfile::tempdir().unwrap();
    let host = temp.path().join("host.exe");
    let file = temp.path().join("extension.exe");
    fs::write(&host, b"fixture host").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // A small launcher keeps signature verification within the telemetry deadline.
        let path = executable.to_str().unwrap().replace('\'', "'\"'\"'");
        fs::write(&file, format!("#!/bin/sh\nexec '{path}' \"$@\"\n")).unwrap();
        for path in [temp.path(), &host, &file] {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
    }
    #[cfg(not(unix))]
    fs::copy(executable, &file).unwrap();
    let mut binary_sha256 = String::new();
    use sha2::{Digest, Sha256};
    for byte in Sha256::digest(fs::read(file).unwrap()) {
        write!(binary_sha256, "{byte:02x}").unwrap();
    }
    let mut manifest = ExtensionManifest {
        schema_version: 1,
        extension_name: name.into(),
        protocol_version: PROTOCOL_VERSION,
        reserved_commands: commands.iter().map(|name| (*name).to_owned()).collect(),
        binary_rel_path: "extension.exe".into(),
        binary_sha256,
        signature: String::new(),
    };
    manifest.signature = format!(
        "{:x}",
        SigningKey::from_bytes(&SEED).sign(&manifest.canonical_payload().unwrap())
    );
    fs::write(
        temp.path().join("test.fallow-extension.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(
            temp.path().join("test.fallow-extension.json"),
            fs::Permissions::from_mode(0o600),
        )
        .unwrap();
    }
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            "signed_extensions::stdio_host",
            "--nocapture",
            "--quiet",
        ])
        .env(HOST_PATH, host);
    (command, temp)
}

#[test]
fn stdio_host() -> std::process::ExitCode {
    let Some(path) = std::env::var_os(HOST_PATH) else {
        return std::process::ExitCode::SUCCESS;
    };
    fallow_engine::programmatic::extensions::install_test_extensions(
        path.into(),
        SigningKey::from_bytes(&SEED).verifying_key().to_bytes(),
    );
    if let Some(idle_ms) = std::env::var(CONSENT_IDLE_MS)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
    {
        let poll_ms = (idle_ms / 10).max(10);
        fallow_mcp::install_test_telemetry_consent_idle_timing(
            std::time::Duration::from_millis(idle_ms),
            std::time::Duration::from_millis(poll_ms),
        );
    }
    // The process arguments belong to the test harness.
    fallow_mcp::run_stdio_server_with_args(Vec::new())
}

/// Only the coverage extension can verify the runtime add-on. Its refusal
/// proves that each route sent the request to the signed provider.
#[cfg(unix)]
#[test]
fn runtime_views_use_the_signed_provider() {
    use crate::surface_differential::project::{Project, materialize};
    use serde_json::json;

    let mut project = Project::default();
    project.file("package.json", r#"{"name":"runtime","main":"index.ts"}"#);
    project.file("index.ts", "export function render() { return 1; }");
    let run = materialize(&project);
    let coverage = run.root.join("capture.json");
    fs::write(&coverage, br#"{"result":[]}"#).unwrap();
    let bin = run.root.join("node_modules/.bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(bin.join("fallow-cov"), b"unsigned").unwrap();
    fs::write(bin.join("fallow-cov.sig"), [0; 64]).unwrap();
    let mut server = crate::cloud_runtime_context::McpServer::start(None);
    for (name, args) in [
        (
            "analyze",
            json!({"root":run.root,"kind":"health","runtime_coverage":coverage}),
        ),
        (
            "audit",
            json!({"root":run.root,"base":run.base,"runtime_coverage":coverage}),
        ),
        (
            "coverage",
            json!({"root":run.root,"kind":"summary","coverage":coverage}),
        ),
    ] {
        let reply = server.call_tool(name, &args);
        assert_eq!(reply["isError"], true, "{name}: {reply}");
        assert!(
            reply
                .to_string()
                .contains("failed Ed25519 signature verification"),
            "{name}: {reply}"
        );
    }
}
