use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::json;
use tokio_util::sync::CancellationToken;

use fallow_process::{
    ProcessTree, cleanup_std_child, configure_std_command, spawn_retrying_busy_executable,
};

const STDERR_LIMIT_BYTES: usize = 64 * 1024;
const POLL_INTERVAL: Duration = Duration::from_millis(10);

fn validate_extension_response(path: &str, stdout: &[u8], stderr: &[u8]) -> Result<(), String> {
    crate::tools::fallback_policy::check_version(path, &String::from_utf8_lossy(stderr))?;
    crate::tools::check_protocol(path, &String::from_utf8_lossy(stdout))
}

/// Run one subprocess host call until it exits, the deadline passes, the
/// output cap is hit, or the client cancels `request`. Each stop except a
/// normal exit kills the owned process tree.
pub(super) fn run_extension_sync(
    binary: &str,
    tool: &'static str,
    args: &[String],
    deadline: Instant,
    request: Option<&CancellationToken>,
    max_output_bytes: usize,
) -> Result<String, String> {
    let mut stdout_file = tempfile::NamedTempFile::new()
        .map_err(|err| format!("failed to create stdout temp file: {err}"))?;
    let mut stderr_file = tempfile::NamedTempFile::new()
        .map_err(|err| format!("failed to create stderr temp file: {err}"))?;
    let exit_one_is_error = crate::tools::type_aware_complete_required(args);
    let mut command = crate::tools::fallback_policy::extension_command(binary, args)?;
    let path = command.get_program().to_string_lossy().into_owned();
    let binary = path.as_str();
    // The MCP server speaks JSON-RPC on its own stdin. A child that inherits
    // it could consume protocol frames, so it reads from the null device,
    // the same as the direct tool route.
    command
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout_file.reopen().map_err(|err| {
            format!("failed to reopen stdout temp file: {err}")
        })?))
        .stderr(Stdio::from(stderr_file.reopen().map_err(|err| {
            format!("failed to reopen stderr temp file: {err}")
        })?))
        .env("FALLOW_INTEGRATION_SURFACE", "mcp")
        .env("FALLOW_MCP_TOOL", tool);
    let (mut child, process_tree) = spawn_managed_child(command, binary)?;

    loop {
        #[cfg(unix)]
        let (completed, status) = match process_tree.has_exited_without_reaping() {
            Ok(completed) => (completed, None),
            Err(error) => {
                let cleanup = cleanup_std_child(Some(&process_tree), &mut child);
                return Err(with_cleanup_errors(
                    format!("failed to wait for fallow subprocess: {error}"),
                    &cleanup.errors,
                ));
            }
        };
        #[cfg(not(unix))]
        let (completed, status) = match child.try_wait() {
            Ok(status) => (status.is_some(), status),
            Err(error) => {
                let cleanup = cleanup_std_child(Some(&process_tree), &mut child);
                return Err(with_cleanup_errors(
                    format!("failed to wait for fallow subprocess: {error}"),
                    &cleanup.errors,
                ));
            }
        };
        if completed {
            let cleanup = cleanup_std_child(Some(&process_tree), &mut child);
            let status = status.or(cleanup.status).ok_or_else(|| {
                with_cleanup_errors(
                    "completed fallow subprocess status unavailable".to_string(),
                    &cleanup.errors,
                )
            })?;
            let result = (|| {
                let stdout_len = file_len(stdout_file.as_file())?;
                if stdout_len > max_output_bytes as u64 {
                    return Err(format!(
                        "code mode host output exceeded {max_output_bytes} bytes"
                    ));
                }

                let stdout = read_file(stdout_file.as_file_mut(), "stdout")?;
                let stderr = read_limited_file(stderr_file.as_file_mut(), STDERR_LIMIT_BYTES)?;
                validate_extension_response(binary, &stdout, &stderr)?;
                normalize_output(
                    status.code().unwrap_or(-1),
                    &stdout,
                    &stderr,
                    exit_one_is_error,
                )
            })();
            return with_completed_cleanup(result, &cleanup.errors);
        }

        if Instant::now() >= deadline {
            let cleanup = cleanup_std_child(Some(&process_tree), &mut child);
            return Err(with_cleanup_context(
                "code mode execution timed out while running fallow".to_string(),
                &cleanup.errors,
            ));
        }
        if super::is_cancelled(request) {
            let cleanup = cleanup_std_child(Some(&process_tree), &mut child);
            return Err(with_cleanup_context(
                super::CANCELLED_BY_CLIENT.to_string(),
                &cleanup.errors,
            ));
        }
        let stdout_len = match file_len(stdout_file.as_file()) {
            Ok(stdout_len) => stdout_len,
            Err(error) => {
                let cleanup = cleanup_std_child(Some(&process_tree), &mut child);
                return Err(with_cleanup_errors(error, &cleanup.errors));
            }
        };
        if stdout_len > max_output_bytes as u64 {
            let cleanup = cleanup_std_child(Some(&process_tree), &mut child);
            return Err(with_cleanup_context(
                format!("code mode host output exceeded {max_output_bytes} bytes"),
                &cleanup.errors,
            ));
        }

        thread::sleep(POLL_INTERVAL);
    }
}

fn spawn_managed_child(
    mut command: Command,
    binary: &str,
) -> Result<(std::process::Child, ProcessTree), String> {
    configure_std_command(&mut command);
    let mut child = spawn_retrying_busy_executable(&mut command).map_err(|err| {
        format!("failed to execute extension '{binary}': {err}. Check the extension installation.")
    })?;
    let process_tree = match ProcessTree::for_std_child(&child) {
        Ok(process_tree) => process_tree,
        Err(error) => {
            let cleanup = cleanup_std_child(None, &mut child);
            return Err(with_cleanup_errors(
                format!("failed to configure fallow subprocess tree: {error}"),
                &cleanup.errors,
            ));
        }
    };
    Ok((child, process_tree))
}

/// Messages the snippet acts on and the response envelope documents. They are
/// part of the Code Mode contract, so they must read the same on every run.
fn is_contract_refusal(message: &str) -> bool {
    message.starts_with("code mode host output exceeded")
        || message == "code mode execution timed out while running fallow"
        || message == super::CANCELLED_BY_CLIENT
}

/// Report best-effort teardown failures without letting them reach the caller.
/// Killing the process group is a cleanup concern, not part of the host call's
/// outcome, and on macOS it fails whenever the leader has already become an
/// unreaped zombie. Folding that into a contract refusal would make a message
/// the agent reads depend on how the kernel scheduled the child's exit.
fn log_cleanup_errors(context: &str, cleanup_errors: &[String]) {
    if cleanup_errors.is_empty() {
        return;
    }
    tracing::warn!(
        context,
        errors = cleanup_errors.join("; "),
        "fallow subprocess cleanup reported errors"
    );
}

/// Attach cleanup context to an error, except when the error is a contract
/// refusal, which keeps its exact wording and logs the cleanup instead.
fn with_cleanup_context(message: String, cleanup_errors: &[String]) -> String {
    if is_contract_refusal(&message) {
        log_cleanup_errors(&message, cleanup_errors);
        return message;
    }
    with_cleanup_errors(message, cleanup_errors)
}

fn with_cleanup_errors(message: String, cleanup_errors: &[String]) -> String {
    if cleanup_errors.is_empty() {
        message
    } else {
        format!("{message}; cleanup errors: {}", cleanup_errors.join("; "))
    }
}

fn with_completed_cleanup<T>(
    result: Result<T, String>,
    cleanup_errors: &[String],
) -> Result<T, String> {
    match result {
        Ok(value) if cleanup_errors.is_empty() => Ok(value),
        Ok(_) => Err(with_cleanup_errors(
            "failed to clean completed fallow subprocess".to_string(),
            cleanup_errors,
        )),
        Err(error) => Err(with_structured_cleanup_errors(error, cleanup_errors)),
    }
}

fn with_structured_cleanup_errors(error: String, cleanup_errors: &[String]) -> String {
    if cleanup_errors.is_empty() {
        return error;
    }
    if is_contract_refusal(&error) {
        log_cleanup_errors(&error, cleanup_errors);
        return error;
    }

    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(&error) else {
        return with_cleanup_errors(error, cleanup_errors);
    };
    let Some(object) = value.as_object_mut() else {
        return with_cleanup_errors(error, cleanup_errors);
    };
    object.insert("cleanup_errors".to_string(), json!(cleanup_errors));
    serde_json::to_string(&value).unwrap_or_else(|_| with_cleanup_errors(error, cleanup_errors))
}

fn file_len(file: &fs::File) -> Result<u64, String> {
    file.metadata()
        .map(|metadata| metadata.len())
        .map_err(|err| format!("failed to inspect fallow output file: {err}"))
}

fn read_file(file: &mut fs::File, label: &str) -> Result<Vec<u8>, String> {
    file.seek(SeekFrom::Start(0))
        .map_err(|err| format!("failed to rewind fallow {label}: {err}"))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|err| format!("failed to read fallow {label}: {err}"))?;
    Ok(bytes)
}

fn read_limited_file(file: &mut fs::File, limit: usize) -> Result<Vec<u8>, String> {
    let len = file_len(file)?;
    if len > limit as u64 {
        return Ok(format!("stderr exceeded {limit} bytes").into_bytes());
    }
    read_file(file, "stderr")
}

/// Translate one completed Code Mode subprocess into the host call's body.
///
/// Calls the exit-code policy of the direct tool route,
/// [`crate::tools::cli_exit_body`], so a run that requires complete type-aware
/// evidence fails the same way on both surfaces. It shares the gate-verdict
/// annotation too: a snippet reading a gated run must see the same warnings a
/// direct tool call sees, or the two surfaces disagree about what the same
/// analysis concluded.
pub(super) fn normalize_output(
    exit_code: i32,
    stdout: &[u8],
    stderr: &[u8],
    exit_one_is_error: bool,
) -> Result<String, String> {
    let stdout = String::from_utf8_lossy(stdout);
    let stderr = String::from_utf8_lossy(stderr);
    crate::tools::cli_exit_body(exit_code, &stdout, stderr.trim(), exit_one_is_error)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    struct ProcessCleanup(u32);

    impl Drop for ProcessCleanup {
        fn drop(&mut self) {
            drop(
                Command::new("kill")
                    .args(["-KILL", &self.0.to_string()])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status(),
            );
        }
    }

    fn process_exists(pid: u32) -> bool {
        Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }

    fn wait_for_process_exit(pid: u32) -> bool {
        for _ in 0..200 {
            if !process_exists(pid) {
                return true;
            }
            thread::sleep(Duration::from_millis(10));
        }
        false
    }

    #[expect(
        clippy::unwrap_in_result,
        reason = "test helper: a panic fails the test"
    )]
    fn run_completed_subprocess(
        completion_script: &str,
        max_output_bytes: usize,
    ) -> Result<String, String> {
        let temp = tempfile::tempdir().expect("temp directory");
        let descendant_pid_path = temp.path().join("descendant.pid");
        let script = format!(r#"trap '' HUP; sleep 30 & echo $! > "$1"; {completion_script}"#);
        let args = [
            "-c".to_string(),
            script,
            "fallow-code-mode-completion-test".to_string(),
            descendant_pid_path.to_string_lossy().into_owned(),
        ];

        let result = run_extension_sync(
            "/bin/sh",
            "test",
            &args,
            Instant::now() + Duration::from_secs(5),
            None,
            max_output_bytes,
        );
        let descendant_pid: u32 = fs::read_to_string(&descendant_pid_path)
            .expect("descendant PID file")
            .trim()
            .parse()
            .expect("descendant PID");
        let _cleanup = ProcessCleanup(descendant_pid);
        assert!(
            wait_for_process_exit(descendant_pid),
            "completed subprocess descendant {descendant_pid} survived"
        );
        result
    }

    #[test]
    fn completed_success_cleans_descendant_process_tree() {
        let output = run_completed_subprocess(r#"printf '{"protocol_version":1}'"#, 1024)
            .expect("completed subprocess should preserve successful output");
        assert_eq!(output, r#"{"protocol_version":1}"#);
    }

    #[test]
    fn completed_nonzero_cleans_descendant_and_preserves_json_error() {
        let expected = r#"{"error":true,"message":"config error","exit_code":2}"#;
        let error = run_completed_subprocess(&format!("printf '{expected}'; exit 2"), 1024)
            .expect_err("nonzero subprocess should preserve JSON stdout as the error");
        assert_eq!(error, expected);
    }

    #[test]
    fn completed_output_overflow_cleans_descendant_and_preserves_error() {
        let error = run_completed_subprocess(
            r#"i=0; while [ "$i" -lt 32 ]; do printf x; i=$((i + 1)); done"#,
            16,
        )
        .expect_err("completed subprocess should enforce the output limit");
        assert_eq!(error, "code mode host output exceeded 16 bytes");
    }

    /// A client cancel kills the whole process tree of a running host call
    /// long before its deadline.
    #[test]
    fn a_client_cancel_kills_the_subprocess_tree() {
        let temp = tempfile::tempdir().expect("temp directory");
        let descendant_pid_path = temp.path().join("descendant.pid");
        let args = [
            "-c".to_string(),
            r#"trap '' HUP; sleep 30 & echo $! > "$1"; sleep 30"#.to_string(),
            "fallow-code-mode-cancel-test".to_string(),
            descendant_pid_path.to_string_lossy().into_owned(),
        ];
        let request = CancellationToken::new();
        let canceller = {
            let request = request.clone();
            let descendant_pid_path = descendant_pid_path.clone();
            thread::spawn(move || {
                let give_up_at = Instant::now() + Duration::from_secs(10);
                while !descendant_pid_path.exists() && Instant::now() < give_up_at {
                    thread::sleep(Duration::from_millis(10));
                }
                request.cancel();
            })
        };

        let started = Instant::now();
        let result = run_extension_sync(
            "/bin/sh",
            "test",
            &args,
            Instant::now() + Duration::from_secs(60),
            Some(&request),
            1024,
        );
        canceller.join().expect("the canceller ends");
        let descendant_pid: u32 = fs::read_to_string(&descendant_pid_path)
            .expect("descendant PID file")
            .trim()
            .parse()
            .expect("descendant PID");
        let _cleanup = ProcessCleanup(descendant_pid);

        assert_eq!(
            result.expect_err("a cancelled host call must fail"),
            super::super::CANCELLED_BY_CLIENT
        );
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the cancel, not the deadline, must end the host call"
        );
        assert!(
            wait_for_process_exit(descendant_pid),
            "cancelled subprocess descendant {descendant_pid} survived"
        );
    }

    fn run_script(script: &str, extra_args: &[&str]) -> Result<String, String> {
        let mut args = vec!["-c".to_string(), script.to_string()];
        args.extend(extra_args.iter().map(ToString::to_string));
        run_extension_sync(
            "/bin/sh",
            "test",
            &args,
            Instant::now() + Duration::from_secs(5),
            None,
            1024,
        )
    }

    /// Mirrors the direct-route completeness test: a run that requires
    /// complete type-aware evidence and reports partial evidence fails on
    /// both surfaces.
    #[test]
    fn required_complete_type_aware_run_with_partial_evidence_is_an_error() {
        let body = r#"{"protocol_version":1,"_meta":{"type_aware":{"identity":{"completeness":"partial"}}}}"#;
        let error = run_script(
            &format!("printf '{body}'; exit 1"),
            &["fallow", "--type-aware-require", "complete"],
        )
        .expect_err("exit 1 with incomplete required evidence must be an error");
        assert_eq!(error, body);
    }

    #[test]
    fn configured_complete_requirement_turns_incomplete_exit_one_into_error() {
        let body = json!({
            "_meta": {
                "type_aware": {
                    "required_completeness": "complete",
                    "identity": { "completeness": "partial" }
                }
            }
        })
        .to_string();
        assert!(normalize_output(1, body.as_bytes(), b"", false).is_err());
    }

    #[test]
    fn best_effort_incomplete_exit_one_stays_a_success_body() {
        let body = r#"{"protocol_version":1,"_meta":{"type_aware":{"identity":{"completeness":"partial"}}}}"#;
        let output = run_script(&format!("printf '{body}'; exit 1"), &[])
            .expect("best-effort exit 1 stays a success body");
        assert_eq!(output, body);
    }

    /// The MCP server reads JSON-RPC frames from its own stdin, so a child
    /// must never share it.
    #[test]
    // This test discriminates only when the test runner's own stdin is not
    // `/dev/null`. In CI the runner stdin is often `/dev/null`, and then an
    // inherited stdin also passes. Run it with `< /dev/zero` to check the fix.
    fn subprocess_stdin_is_the_null_device() {
        let output = run_script(
            r#"if [ /dev/stdin -ef /dev/null ]; then printf '{"protocol_version":1,"stdin":"null"}'; else printf '{"protocol_version":1,"stdin":"inherited"}'; fi"#,
            &[],
        )
        .expect("probe script succeeds");
        assert_eq!(output, r#"{"protocol_version":1,"stdin":"null"}"#);
    }

    #[test]
    fn completed_cleanup_error_preserves_structured_subprocess_error() {
        let subprocess_error = r#"{"error":true,"message":"config error","exit_code":2}"#;
        let error = with_completed_cleanup::<String>(
            Err(subprocess_error.to_string()),
            &["descendant survived".to_string()],
        )
        .expect_err("cleanup failure should remain an error");
        let value: serde_json::Value = serde_json::from_str(&error)
            .expect("cleanup diagnostics must preserve the JSON envelope");

        assert_eq!(value["message"], "config error");
        assert_eq!(value["cleanup_errors"][0], "descendant survived");
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    /// Generous ceiling for PowerShell fixture startup on loaded CI runners;
    /// the 10ms completion poll keeps the happy path fast (issue #2112).
    const FIXTURE_COMPLETION_TIMEOUT: Duration = Duration::from_mins(2);
    const PROCESS_EXIT_WAIT: Duration = Duration::from_mins(1);

    struct ProcessCleanup(u32);

    impl Drop for ProcessCleanup {
        fn drop(&mut self) {
            drop(
                Command::new("taskkill")
                    .args(["/PID", &self.0.to_string(), "/T", "/F"])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status(),
            );
        }
    }

    fn process_exists(pid: u32) -> bool {
        let pid = pid.to_string();
        Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH"])
            .output()
            .is_ok_and(|output| {
                String::from_utf8_lossy(&output.stdout)
                    .split_whitespace()
                    .any(|field| field == pid)
            })
    }

    fn wait_for_process_exit(pid: u32) -> bool {
        let deadline = Instant::now() + PROCESS_EXIT_WAIT;
        loop {
            if !process_exists(pid) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(25));
        }
    }

    #[test]
    #[cfg_attr(miri, ignore = "spawns real subprocesses, unsupported under Miri")]
    fn completed_success_cleans_descendant_process_tree() {
        let _serial = crate::test_support::PROCESS_TREE_TEST_LOCK.blocking_lock();
        let temp = tempfile::tempdir().expect("temp directory");
        let descendant_pid_path = temp.path().join("descendant.pid");
        let script_path = temp.path().join("process-tree-fixture.ps1");
        let script = r#"
param(
    [Parameter(Mandatory = $true)][string]$DescendantPidPath
)
$child = Start-Process -FilePath (Join-Path $PSHOME 'powershell.exe') -ArgumentList '-NoProfile','-NonInteractive','-Command','Start-Sleep -Seconds 600' -PassThru
$child.Id | Set-Content -NoNewline -LiteralPath $DescendantPidPath
[Console]::Out.Write('{"protocol_version":1}')
"#;
        fs::write(&script_path, script).expect("PowerShell fixture script");
        let args = [
            "-NoProfile".to_string(),
            "-NonInteractive".to_string(),
            "-ExecutionPolicy".to_string(),
            "Bypass".to_string(),
            "-File".to_string(),
            script_path.to_string_lossy().into_owned(),
            "-DescendantPidPath".to_string(),
            descendant_pid_path.to_string_lossy().into_owned(),
        ];

        // Only absolute test paths select a fixture instead of a signed extension.
        let powershell = std::path::PathBuf::from(
            std::env::var_os("SystemRoot").expect("Windows system directory"),
        )
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        let output = run_extension_sync(
            powershell.to_str().expect("PowerShell path"),
            "test",
            &args,
            Instant::now() + FIXTURE_COMPLETION_TIMEOUT,
            None,
            1024,
        )
        .expect("completed subprocess should preserve successful output");
        let descendant_pid: u32 = fs::read_to_string(&descendant_pid_path)
            .expect("descendant PID file")
            .trim()
            .parse()
            .expect("descendant PID");
        let _cleanup = ProcessCleanup(descendant_pid);

        assert_eq!(output, r#"{"protocol_version":1}"#);
        assert!(
            wait_for_process_exit(descendant_pid),
            "completed subprocess descendant {descendant_pid} survived"
        );
    }

    #[test]
    fn contract_refusals_keep_their_exact_wording_when_cleanup_fails() {
        let cleanup = vec![
            "failed to terminate subprocess tree: Operation not permitted (os error 1)".to_string(),
        ];
        for message in [
            "code mode host output exceeded 500 bytes",
            "code mode execution timed out while running fallow",
            super::super::CANCELLED_BY_CLIENT,
        ] {
            assert_eq!(
                with_cleanup_context(message.to_string(), &cleanup),
                message,
                "a message the snippet acts on must not depend on teardown timing"
            );
            assert_eq!(
                with_structured_cleanup_errors(message.to_string(), &cleanup),
                message
            );
        }
    }

    #[test]
    fn operational_failures_still_carry_their_cleanup_context() {
        let cleanup = vec!["failed to reap direct subprocess after retry: boom".to_string()];
        let joined = with_cleanup_context(
            "failed to configure fallow subprocess tree: nope".to_string(),
            &cleanup,
        );
        assert!(joined.contains("failed to configure fallow subprocess tree: nope"));
        assert!(joined.contains("cleanup errors: failed to reap direct subprocess after retry"));
    }

    #[test]
    fn structured_programmatic_errors_still_gain_cleanup_errors() {
        let cleanup = vec!["failed to terminate subprocess tree: boom".to_string()];
        let error = with_structured_cleanup_errors(
            r#"{"error":true,"code":"config-invalid"}"#.to_string(),
            &cleanup,
        );
        let value: serde_json::Value = serde_json::from_str(&error).expect("structured error");
        assert_eq!(value["cleanup_errors"][0], cleanup[0]);
    }
}
