#![cfg(feature = "extension")]

use std::ffi::OsString;
use std::fmt::Write;
use std::fs;
use std::io;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use ed25519_dalek::{Signer as _, SigningKey};
use fallow_process::extension::wire::{
    ControlFrame, Frame, MAX_CHUNK_BYTES, MAX_FRAME_BYTES, Wire,
};
use fallow_process::extension::{
    CANCEL_GRACE, ClientError, ClientOptions, DEFAULT_HANDSHAKE_TIMEOUT, Ed25519Verifier,
    ExtensionClient, ExtensionEnv, ExtensionManifest, STDERR_TAIL_CAP, VerifiedExtension, discover,
};
use sha2::{Digest, Sha256};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
const IO_TIMEOUT: Duration = Duration::from_secs(5);

fn install_peer(root: &Path) -> TestResult<VerifiedExtension> {
    let binary = root.join("peer.exe");
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let output = fallow_process::output(
        Command::new(rustc)
            .args(["--edition=2024", "-o"])
            .arg(&binary)
            .arg(
                Path::new(
                    &std::env::var_os("CARGO_MANIFEST_DIR").ok_or("Missing crate directory")?,
                )
                .join("tests/support/peer.rs"),
            ),
    )?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let mut sha256 = String::new();
    for byte in Sha256::digest(fs::read(&binary)?) {
        write!(sha256, "{byte:02x}")?;
    }
    let mut manifest = ExtensionManifest {
        schema_version: 1,
        extension_name: "peer".into(),
        reserved_commands: vec!["run".into()],
        binary_rel_path: "peer.exe".into(),
        binary_sha256: sha256,
        protocol_version: 1,
        signature: String::new(),
    };
    let key = SigningKey::from_bytes(&[7; 32]);
    manifest.signature = format!("{:x}", key.sign(&manifest.canonical_payload()?));
    let path = root.join("peer.fallow-extension.json");
    fs::write(&path, serde_json::to_vec(&manifest)?)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(root, fs::Permissions::from_mode(0o700))?;
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o700))?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    }
    let verifier = Ed25519Verifier::new(key.verifying_key().to_bytes());
    Ok(discover(&binary, None, &verifier)?
        .pop()
        .ok_or("Missing verified peer")?)
}

#[cfg(unix)]
#[expect(
    unsafe_code,
    reason = "The test checks the kernel child table for an unreaped process"
)]
fn assert_reaped(pid: u32) {
    // SAFETY: The child PID is positive. A null status pointer discards the exit status.
    let result = unsafe { libc::waitpid(pid as libc::pid_t, std::ptr::null_mut(), libc::WNOHANG) };
    assert_eq!(
        result, -1,
        "The child {pid} is still alive or has not been reaped"
    );
    assert_eq!(
        io::Error::last_os_error().raw_os_error(),
        Some(libc::ECHILD)
    );
}

#[test]
fn handshake_stream_stderr_and_cooperative_cancel() -> TestResult {
    let dir = tempfile::tempdir()?;
    let peer = install_peer(dir.path())?;
    let mut client = ExtensionClient::spawn(&peer, &["exchange".into()], ClientOptions::default())?;
    #[cfg(unix)]
    let pid = client.id();
    client.send(
        Frame::Control(ControlFrame::Request {
            protocol_version: 1,
            request_id: 7,
            payload: "data".into(),
        }),
        IO_TIMEOUT,
    )?;
    assert!(matches!(
        client.receive(IO_TIMEOUT)?,
        Frame::Control(ControlFrame::BinaryStart {
            stream_id: 5,
            total_bytes: 3,
            ..
        })
    ));
    let mut collected = Vec::new();
    for expected in [0, 1] {
        let Frame::BinaryChunk {
            stream_id,
            seq,
            payload,
        } = client.receive(IO_TIMEOUT)?
        else {
            return Err("Missing binary chunk".into());
        };
        assert_eq!((stream_id, seq), (5, expected));
        collected.extend(payload);
    }
    assert!(matches!(
        client.receive(IO_TIMEOUT)?,
        Frame::Control(ControlFrame::BinaryEnd { stream_id: 5, .. })
    ));
    assert_eq!(collected, b"abc");
    assert_eq!(
        client.receive(IO_TIMEOUT)?,
        Frame::Control(ControlFrame::Response {
            protocol_version: 1,
            request_id: 7,
            payload: true.into(),
        })
    );
    let exit = client.cancel()?;
    assert!(!exit.forced);
    assert!(exit.status.success());
    let expected: Vec<u8> = (0..=250)
        .cycle()
        .skip(180_017 - STDERR_TAIL_CAP)
        .take(STDERR_TAIL_CAP)
        .collect();
    assert_eq!(exit.stderr_tail.len(), STDERR_TAIL_CAP);
    assert!(
        exit.stderr_tail == expected,
        "The stderr tail has the wrong bytes"
    );
    #[cfg(unix)]
    assert_reaped(pid);
    Ok(())
}

#[test]
fn handshake_rejects_bad_control_and_reaps_a_stalled_peer() -> TestResult {
    let dir = tempfile::tempdir()?;
    let peer = install_peer(dir.path())?;
    for mode in ["wrong-kind", "wrong-version"] {
        let result = ExtensionClient::spawn(&peer, &[mode.into()], ClientOptions::default());
        assert!(
            matches!(result, Err(ClientError::Io(e)) if e.kind() == io::ErrorKind::InvalidData)
        );
    }
    let options = ClientOptions {
        handshake_timeout: DEFAULT_HANDSHAKE_TIMEOUT / 20,
        ..ClientOptions::default()
    };
    let start = Instant::now();
    let Err(ClientError::HandshakeTimeout { pid }) =
        ExtensionClient::spawn(&peer, &["stall".into()], options)
    else {
        return Err("Expected a timeout for a partial Ready frame".into());
    };
    assert!(start.elapsed() < IO_TIMEOUT);
    assert_ne!(pid, 0);
    #[cfg(unix)]
    assert_reaped(pid);
    Ok(())
}

#[test]
fn cancel_is_bounded_even_when_the_child_stops_reading() -> TestResult {
    let dir = tempfile::tempdir()?;
    let peer = install_peer(dir.path())?;
    let options = ClientOptions {
        cancel_grace: CANCEL_GRACE / 2,
        ..ClientOptions::default()
    };
    let parent = ExtensionClient::spawn(&peer, &["parent".into()], options.clone())?;
    let exit = parent.cancel()?;
    assert!(exit.status.success() && !exit.forced);
    assert_ne!(
        u32::from_le_bytes(
            exit.stderr_tail
                .try_into()
                .map_err(|_| "Missing descendant PID")?
        ),
        0
    );

    for mode in ["stubborn", "blocked"] {
        let mut client = ExtensionClient::spawn(&peer, &[mode.into()], options.clone())?;
        #[cfg(unix)]
        let pid = client.id();
        if mode == "blocked" {
            let frame = Frame::Control(ControlFrame::Request {
                protocol_version: 1,
                request_id: 7,
                payload: "x".repeat(900_000).into(),
            });
            assert!(
                client
                    .send(frame, Duration::from_millis(100))
                    .is_err_and(|e| e.kind() == io::ErrorKind::TimedOut)
            );
        }
        let start = Instant::now();
        let exit = client.cancel()?;
        assert!(start.elapsed() < IO_TIMEOUT);
        assert!(exit.forced);
        assert!(!exit.status.success());
        if mode == "stubborn" {
            assert_eq!(exit.stderr_tail, b"ignored cancel");
        }
        #[cfg(unix)]
        assert_reaped(pid);
    }
    Ok(())
}

#[test]
fn only_selected_host_variables_reach_interactive_and_framed_children() -> TestResult {
    let dir = tempfile::tempdir()?;
    let peer = install_peer(dir.path())?;
    let exact = if cfg!(windows) {
        "cargo_pkg_name"
    } else {
        "CARGO_PKG_NAME"
    };
    let env = ExtensionEnv::from_host(&[exact], &["CARGO_PKG_VERSION_"]);
    let mut command = peer.interactive_command_with_env(&["env".into()], &env)?;
    assert!(command.get_envs().all(|(name, value)| {
        let name = name.to_string_lossy();
        value.is_some() && (name == "CARGO_PKG_NAME" || name.starts_with("CARGO_PKG_VERSION_"))
    }));
    assert!(command.status()?.success());
    let options = ClientOptions {
        env,
        ..ClientOptions::default()
    };
    let client = ExtensionClient::spawn(&peer, &["env-wire".into()], options)?;
    assert!(client.cancel()?.status.success());
    Ok(())
}

#[test]
fn interactive_execution_preserves_raw_arguments() -> TestResult {
    let dir = tempfile::tempdir()?;
    let peer = install_peer(dir.path())?;
    #[cfg(unix)]
    let raw = {
        use std::os::unix::ffi::OsStringExt;
        OsString::from_vec(vec![0xff, b' '])
    };
    #[cfg(not(unix))]
    let raw = OsString::from("a b");
    let args = [OsString::from("interactive"), raw];
    let mut command = peer.interactive_command(&args)?;
    assert!(command.get_args().eq(&args));
    assert_eq!(
        command.get_program(),
        dir.path().canonicalize()?.join("peer.exe")
    );

    let mut child = fallow_process::ScopedChild::spawn_process_tree(&mut command)?;
    assert!(
        child
            .wait_timeout(IO_TIMEOUT)?
            .is_some_and(|status| status.success())
    );
    Ok(())
}

#[test]
fn chunk_header_and_frame_limit_are_byte_exact() -> TestResult {
    let start = Frame::Control(ControlFrame::BinaryStart {
        protocol_version: 1,
        stream_id: 17,
        total_bytes: MAX_FRAME_BYTES as u64,
    });
    let chunk = |size| Frame::BinaryChunk {
        stream_id: 17,
        seq: 0,
        payload: vec![7; size],
    };
    let mut bytes = Vec::new();
    let mut writer = Wire::new(&mut bytes, MAX_FRAME_BYTES as u64);
    writer.write_frame(&start)?;
    writer.write_frame(&chunk(MAX_CHUNK_BYTES))?;
    let offset = 4 + u32::from_le_bytes(bytes[..4].try_into()?) as usize;
    let frame = &bytes[offset..];
    assert_eq!(frame.len(), MAX_FRAME_BYTES + 4);
    assert_eq!(
        &frame[..17],
        &[0, 0, 16, 0, 2, 17, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
    );
    let mut reader = Wire::new(bytes.as_slice(), MAX_FRAME_BYTES as u64);
    assert_eq!(reader.read_frame()?, start);
    assert_eq!(reader.read_frame()?, chunk(MAX_CHUNK_BYTES));

    let mut writer = Wire::new(io::sink(), MAX_FRAME_BYTES as u64);
    writer.write_frame(&start)?;
    assert!(writer.write_frame(&chunk(MAX_CHUNK_BYTES + 1)).is_err());
    Ok(())
}
