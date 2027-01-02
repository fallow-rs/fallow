#![allow(
    clippy::expect_used,
    reason = "tests use expect to keep fixture setup concise"
)]

//! The exit code of `fallow-lsp` for each way in which a session can end.

use std::io::{BufRead, BufReader, Write};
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

fn session(messages: &[&str]) -> String {
    messages.iter().map(|message| frame(message)).collect()
}

/// Read one server message, so the server has handled the request before it.
fn read_message(stdout: &mut impl BufRead) {
    let mut length = 0;
    loop {
        let mut line = String::new();
        stdout.read_line(&mut line).expect("read a header");
        if let Some(value) = line.strip_prefix("Content-Length: ") {
            length = value.trim().parse().expect("a content length");
        }
        if line.trim().is_empty() {
            break;
        }
    }
    let mut body = vec![0; length];
    stdout.read_exact(&mut body).expect("read a body");
}

/// How a test drives the server.
#[derive(Clone, Copy)]
enum Start {
    /// The server has no `initialize` request before the input.
    Uninitialized,
    /// The server has answered `initialize` before the input.
    Initialized,
}

/// Send `input` at once and return the exit code. Stdin stays open unless
/// `close_stdin` is set.
fn exit_code(start: Start, input: &str, close_stdin: bool) -> i32 {
    let project = tempfile::tempdir().expect("project dir");
    let mut child = Command::new(env!("CARGO_BIN_EXE_fallow-lsp"))
        .current_dir(project.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("start fallow-lsp");
    let mut stdin = child.stdin.take().expect("server stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("server stdout"));
    if matches!(start, Start::Initialized) {
        stdin
            .write_all(frame(INITIALIZE).as_bytes())
            .expect("write initialize");
        read_message(&mut stdout);
    }
    std::thread::spawn(move || std::io::copy(&mut stdout, &mut std::io::sink()));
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

fn malformed_frames() -> [String; 2] {
    [
        frame(r#"{"jsonrpc":"2.0","method":"#),
        "Content-Length: many\r\n\r\n{}".to_owned(),
    ]
}

#[test]
fn exit_after_shutdown_is_a_success() {
    let input = session(&[INITIALIZED, SHUTDOWN, EXIT]);
    assert_eq!(exit_code(Start::Initialized, &input, false), 0);
}

#[test]
fn exit_without_shutdown_is_a_failure() {
    let input = session(&[INITIALIZED, EXIT]);
    assert_eq!(exit_code(Start::Initialized, &input, false), 1);
    assert_eq!(exit_code(Start::Uninitialized, &session(&[EXIT]), false), 1);
}

#[test]
fn exit_after_a_rejected_shutdown_is_a_failure() {
    let input = session(&[SHUTDOWN, EXIT]);
    assert_eq!(exit_code(Start::Uninitialized, &input, false), 1);
}

#[test]
fn a_second_shutdown_keeps_the_first_one() {
    let input = session(&[INITIALIZED, SHUTDOWN, SHUTDOWN, EXIT]);
    assert_eq!(exit_code(Start::Initialized, &input, false), 0);
}

#[test]
fn the_end_of_stdin_between_messages_is_a_success() {
    for input in [session(&[INITIALIZED]), session(&[INITIALIZED, SHUTDOWN])] {
        assert_eq!(exit_code(Start::Initialized, &input, true), 0);
    }
    assert_eq!(exit_code(Start::Uninitialized, "", true), 0);
}

#[test]
fn a_frame_that_does_not_decode_is_a_failure() {
    for start in [session(&[INITIALIZED]), session(&[INITIALIZED, SHUTDOWN])] {
        for malformed in malformed_frames() {
            for close_stdin in [false, true] {
                let input = format!("{start}{malformed}");
                assert_eq!(
                    exit_code(Start::Initialized, &input, close_stdin),
                    1,
                    "{input:?}"
                );
            }
        }
    }
}

#[test]
fn the_end_of_stdin_inside_a_frame_is_a_failure() {
    for start in [session(&[INITIALIZED]), session(&[INITIALIZED, SHUTDOWN])] {
        for truncated in [
            "Content-Le",
            "Content-Length: 40\r\n",
            "Content-Length: 40\r\n\r\n",
            "Content-Length: 40\r\n\r\n{\"jsonrpc\"",
        ] {
            let input = format!("{start}{truncated}");
            assert_eq!(exit_code(Start::Initialized, &input, true), 1, "{input:?}");
        }
    }
}

#[cfg(unix)]
#[test]
fn non_utf8_argv_does_not_panic_on_version_flag() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let output = Command::new(env!("CARGO_BIN_EXE_fallow-lsp"))
        .arg(OsStr::from_bytes(&[0xff, 0xfe]))
        .arg("--version")
        .output()
        .expect("run fallow-lsp with non-UTF-8 arg");
    assert!(
        output.status.success(),
        "expected exit 0, got {:?}: stderr={}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.starts_with("fallow-lsp "),
        "expected version output, got {stdout:?}"
    );
}
