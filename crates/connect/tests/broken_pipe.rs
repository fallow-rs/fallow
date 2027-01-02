//! Verify that `fallow-connect` commands do not panic with exit 101 when
//! stdout or stderr is a closed pipe (`BrokenPipe`).
#![allow(
    clippy::expect_used,
    clippy::exit,
    reason = "Integration test child harness"
)]

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};

use fallow_config::OutputFormat;
use fallow_output::host::{HostContext, JsonStyle};

const CHILD_ENV: &str = "FALLOW_CONNECT_BROKEN_PIPE_CASE";
const CHILD_WAIT_ENV: &str = "FALLOW_CONNECT_BROKEN_PIPE_WAIT";
const READY_MARKER: &str = "__FALLOW_BROKEN_PIPE_READY__";

fn test_host(output: OutputFormat) -> HostContext {
    HostContext {
        protocol: 1,
        core_version: env!("CARGO_PKG_VERSION").to_owned(),
        core_path: PathBuf::from("fallow"),
        root: PathBuf::from("."),
        config_path: None,
        output,
        json_style: JsonStyle::Compact,
        quiet: false,
        no_cache: true,
        threads: 1,
        explain: false,
        changed_since: None,
        allow_remote_extends: false,
        output_file: None,
    }
}

fn run_case(case: &str) -> ExitCode {
    match case {
        "telemetry_status" => fallow_connect::main_from_args(
            vec![OsString::from("telemetry"), OsString::from("status")],
            test_host(OutputFormat::Human),
        ),
        "telemetry_inspect" => fallow_connect::main_from_args(
            vec![OsString::from("telemetry"), OsString::from("inspect")],
            test_host(OutputFormat::Human),
        ),
        "telemetry_inspect_example" => fallow_connect::main_from_args(
            vec![
                OsString::from("telemetry"),
                OsString::from("inspect"),
                OsString::from("--example"),
            ],
            test_host(OutputFormat::Human),
        ),
        "telemetry_claim_prompt" => fallow_connect::main_from_args(
            vec![OsString::from("telemetry"), OsString::from("claim-prompt")],
            test_host(OutputFormat::Human),
        ),
        "telemetry_enable_admin_disabled_human" => fallow_connect::main_from_args(
            vec![OsString::from("telemetry"), OsString::from("enable")],
            test_host(OutputFormat::Human),
        ),
        "telemetry_enable_admin_disabled_json" => fallow_connect::main_from_args(
            vec![OsString::from("telemetry"), OsString::from("enable")],
            test_host(OutputFormat::Json),
        ),
        "feedback_human" => fallow_connect::main_from_args(
            vec![
                OsString::from("feedback"),
                OsString::from("broken pipe test"),
            ],
            test_host(OutputFormat::Human),
        ),
        "cloud_logout" => fallow_connect::main_from_args(
            vec![
                OsString::from("cloud"),
                OsString::from("logout"),
                OsString::from("--api-url"),
                OsString::from("https://127.0.0.1:1"),
            ],
            test_host(OutputFormat::Human),
        ),
        #[cfg(feature = "license")]
        "license_status_human" => fallow_connect::license::run(
            &fallow_connect::license::LicenseSubcommand::Status,
            OutputFormat::Human,
            JsonStyle::Compact,
        ),
        #[cfg(feature = "license")]
        "license_status_json" => fallow_connect::license::run(
            &fallow_connect::license::LicenseSubcommand::Status,
            OutputFormat::Json,
            JsonStyle::Compact,
        ),
        other => panic!("unknown broken-pipe case: {other}"),
    }
}

fn spawn_with_closed_pipe(case: &str, close_stderr: bool) -> i32 {
    let exe = std::env::current_exe().expect("test binary path");
    let home = tempfile::tempdir().expect("tempdir");

    let mut cmd = Command::new(exe);
    cmd.arg("--exact")
        .arg("broken_pipe_child_entry")
        .arg("--nocapture")
        .env(CHILD_ENV, case)
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path())
        .env("FALLOW_LICENSE_PATH", home.path().join("missing.jwt"))
        .env_remove("FALLOW_LICENSE")
        .env("FALLOW_CREDENTIALS_NO_KEYCHAIN", "1");

    if case.contains("admin_disabled") {
        cmd.env("DO_NOT_TRACK", "1");
    }

    if close_stderr {
        let (reader, writer) = std::io::pipe().expect("pipe");
        drop(reader);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::from(writer));
        let status = cmd.status().expect("spawn broken-pipe child");
        return status.code().expect("child exited with status code");
    }

    // For stdout, libtest prints its header before entering the test body.
    // Wait for the child's ready marker, close the stdout reader, then signal
    // stdin so the command runs against a guaranteed-closed stdout pipe.
    cmd.env(CHILD_WAIT_ENV, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().expect("spawn broken-pipe child");
    let stdout = child.stdout.take().expect("child stdout");
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line).expect("read child stdout");
        assert!(n > 0, "child exited before printing ready marker");
        if line.trim_end() == READY_MARKER {
            break;
        }
    }
    drop(reader);
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(b"go\n");
    }
    let status = child.wait().expect("wait for broken-pipe child");
    status.code().expect("child exited with status code")
}

#[test]
fn broken_pipe_child_entry() {
    let Ok(case) = std::env::var(CHILD_ENV) else {
        return;
    };
    // With one test thread, libtest prints the test name and does not end the
    // line. The parent reads whole lines, so the output starts on a new one.
    writeln!(std::io::stdout()).expect("end the line of the test name");
    if std::env::var_os(CHILD_WAIT_ENV).is_some() {
        let mut out = std::io::stdout().lock();
        writeln!(out, "{READY_MARKER}").expect("write ready marker");
        out.flush().expect("flush ready marker");
        drop(out);
        let mut buf = [0_u8; 4];
        let _ = std::io::stdin().read(&mut buf);
    }
    let code = run_case(&case);
    let numeric = if code == ExitCode::SUCCESS {
        0
    } else if code == ExitCode::from(2) {
        2
    } else if code == ExitCode::from(3) {
        3
    } else {
        1
    };
    std::process::exit(numeric);
}

#[test]
fn telemetry_status_does_not_panic_on_broken_stdout_pipe() {
    assert_eq!(spawn_with_closed_pipe("telemetry_status", false), 0);
}

#[test]
fn telemetry_inspect_does_not_panic_on_broken_stdout_pipe() {
    assert_eq!(spawn_with_closed_pipe("telemetry_inspect", false), 0);
    assert_eq!(
        spawn_with_closed_pipe("telemetry_inspect_example", false),
        0
    );
}

#[test]
fn telemetry_claim_prompt_does_not_panic_on_broken_stdout_pipe() {
    assert_eq!(spawn_with_closed_pipe("telemetry_claim_prompt", false), 0);
}

#[test]
fn error_emit_does_not_panic_on_broken_stderr_or_json_stdout_pipe() {
    assert_eq!(
        spawn_with_closed_pipe("telemetry_enable_admin_disabled_human", true),
        2
    );
    assert_eq!(
        spawn_with_closed_pipe("telemetry_enable_admin_disabled_json", false),
        2
    );
}

#[test]
fn feedback_human_does_not_panic_on_broken_stdout_pipe() {
    assert_eq!(spawn_with_closed_pipe("feedback_human", false), 0);
}

#[test]
fn cloud_logout_does_not_panic_on_broken_stderr_pipe() {
    assert_eq!(spawn_with_closed_pipe("cloud_logout", true), 0);
}

#[cfg(feature = "license")]
#[test]
fn license_status_does_not_panic_on_broken_stdout_pipe() {
    assert_eq!(spawn_with_closed_pipe("license_status_human", false), 3);
    assert_eq!(spawn_with_closed_pipe("license_status_json", false), 3);
}

#[cfg(feature = "license")]
#[test]
fn license_status_json_envelope_exit_code_matches_process_exit_code() {
    let exe = std::env::current_exe().expect("test binary path");
    let home = tempfile::tempdir().expect("tempdir");
    let output = Command::new(exe)
        .arg("--exact")
        .arg("broken_pipe_child_entry")
        .arg("--nocapture")
        .env(CHILD_ENV, "license_status_json")
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path())
        .env_remove("FALLOW_LICENSE_PATH")
        .env_remove("FALLOW_LICENSE")
        .stdin(Stdio::null())
        .output()
        .expect("spawn child");

    assert_eq!(output.status.code(), Some(3));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let json_line = stdout
        .lines()
        .find(|line| line.trim_start().starts_with('{'))
        .expect("JSON report line");
    let parsed: serde_json::Value = serde_json::from_str(json_line).expect("valid JSON");
    assert_eq!(parsed["exit_code"], 3, "envelope: {parsed}");
    assert_eq!(parsed["state"], "missing", "envelope: {parsed}");
}
