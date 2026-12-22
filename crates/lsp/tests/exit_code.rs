#![allow(
    clippy::expect_used,
    reason = "tests use expect to keep fixture setup concise"
)]

//! The exit code of `fallow-lsp` for each way in which a session can end.

use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const EXIT_TIMEOUT: Duration = Duration::from_secs(20);

const INITIALIZE: &str = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"processId":null,"rootUri":null,"capabilities":{}}}"#;
const INITIALIZED: &str = r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#;
const SHUTDOWN: &str = r#"{"jsonrpc":"2.0","id":2,"method":"shutdown"}"#;
const EXIT: &str = r#"{"jsonrpc":"2.0","method":"exit"}"#;

fn frame(body: &str) -> String {
    format!("Content-Length: {}\r\n\r\n{body}", body.len())
}

/// Send `input` at once and return the exit code. Stdin stays open unless
/// `close_stdin` is set.
fn exit_code(input: &str, close_stdin: bool) -> i32 {
    let project = tempfile::tempdir().expect("project dir");
    let mut child = Command::new(env!("CARGO_BIN_EXE_fallow-lsp"))
        .current_dir(project.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start fallow-lsp");
    let mut stdin = child.stdin.take().expect("server stdin");
    stdin.write_all(input.as_bytes()).expect("write input");
    stdin.flush().expect("flush input");
    let open_stdin = (!close_stdin).then_some(stdin);

    let deadline = Instant::now() + EXIT_TIMEOUT;
    let status = loop {
        if let Some(status) = child.try_wait().expect("poll child status") {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("fallow-lsp did not exit after {input:?}");
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    drop(open_stdin);
    status.code().expect("an exit code")
}

fn session(messages: &[&str]) -> String {
    messages.iter().map(|message| frame(message)).collect()
}

#[test]
fn exit_after_shutdown_is_a_success() {
    let input = session(&[INITIALIZE, INITIALIZED, SHUTDOWN, EXIT]);
    assert_eq!(exit_code(&input, false), 0);
}

#[test]
fn exit_without_shutdown_is_a_failure() {
    let input = session(&[INITIALIZE, INITIALIZED, EXIT]);
    assert_eq!(exit_code(&input, false), 1);
    assert_eq!(exit_code(&session(&[EXIT]), false), 1);
}

#[test]
fn the_end_of_stdin_is_a_success() {
    assert_eq!(exit_code(&session(&[INITIALIZE, INITIALIZED]), true), 0);
    assert_eq!(exit_code("", true), 0);
}

#[test]
fn a_frame_that_does_not_decode_is_a_failure() {
    let start = session(&[INITIALIZE, INITIALIZED]);
    for malformed in [
        frame(r#"{"jsonrpc":"2.0","method":"#),
        "Content-Length: many\r\n\r\n{}".to_owned(),
    ] {
        assert_eq!(exit_code(&format!("{start}{malformed}"), false), 1);
    }
}
