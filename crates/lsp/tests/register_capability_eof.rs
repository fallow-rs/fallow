#![cfg(unix)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

//! Closing stdin while `client/registerCapability` is awaiting a client reply
//! must not deadlock `fallow-lsp`.

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const EOF_EXIT_TIMEOUT: Duration = Duration::from_secs(5);

fn send(stdin: &mut ChildStdin, message: &serde_json::Value) {
    let body = message.to_string();
    write!(stdin, "Content-Length: {}\r\n\r\n{body}", body.len()).expect("write message");
    stdin.flush().expect("flush message");
}

fn spawn_reader(child: &mut Child) -> mpsc::Receiver<serde_json::Value> {
    let stdout = child.stdout.take().expect("server stdout");
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        loop {
            let mut length = None;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    return;
                }
                let line = line.trim_end();
                if line.is_empty() {
                    break;
                }
                if let Some(value) = line.strip_prefix("Content-Length: ") {
                    length = value.parse::<usize>().ok();
                }
            }
            let Some(length) = length else { return };
            let mut body = vec![0; length];
            if reader.read_exact(&mut body).is_err() {
                return;
            }
            let message: serde_json::Value =
                serde_json::from_slice(&body).expect("server message is JSON");
            if sender.send(message).is_err() {
                return;
            }
        }
    });
    receiver
}

#[test]
fn eof_during_register_capability_exits_cleanly() {
    let project = tempfile::tempdir().expect("project dir");
    let root = dunce::canonicalize(project.path()).expect("canonical root");
    let root_uri = format!("file://{}", root.display());

    let mut child = Command::new(env!("CARGO_BIN_EXE_fallow-lsp"))
        .current_dir(&root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("start fallow-lsp");
    let messages = spawn_reader(&mut child);
    let mut stdin = child.stdin.take().expect("server stdin");

    send(
        &mut stdin,
        &serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "processId": null,
                "rootUri": root_uri,
                "capabilities": {
                    "workspace": {
                        "didChangeWatchedFiles": {
                            "dynamicRegistration": true
                        }
                    }
                },
            },
        }),
    );

    let init_id = serde_json::json!(1);
    let initialized = std::iter::from_fn(|| messages.recv_timeout(HANDSHAKE_TIMEOUT).ok())
        .any(|message| message.get("id") == Some(&init_id));
    assert!(initialized, "server must answer initialize");

    send(
        &mut stdin,
        &serde_json::json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}),
    );

    let saw_register_capability =
        std::iter::from_fn(|| messages.recv_timeout(HANDSHAKE_TIMEOUT).ok()).any(|message| {
            message.get("method").and_then(serde_json::Value::as_str)
                == Some("client/registerCapability")
        });
    assert!(
        saw_register_capability,
        "server must send client/registerCapability after initialized"
    );

    // Close stdin without replying to client/registerCapability.
    drop(stdin);

    let deadline = Instant::now() + EOF_EXIT_TIMEOUT;
    let status = loop {
        if let Some(status) = child.try_wait().expect("poll child status") {
            break Some(status);
        }
        if Instant::now() >= deadline {
            break None;
        }
        std::thread::sleep(Duration::from_millis(25));
    };

    if status.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }

    let status =
        status.expect("fallow-lsp must exit promptly on stdin EOF during registerCapability");
    assert!(status.success(), "expected clean exit status, got {status}");
}
