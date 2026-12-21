//! CLI integration tests for `fallow similar-code` input validation,
//! `--diff-stdin` / `--diff-file -` handoff, and `setup --quiet`.

#![expect(
    clippy::expect_used,
    reason = "integration tests fail immediately on fixture setup or process errors"
)]

use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};

fn fallow_bin() -> &'static str {
    env!("CARGO_BIN_EXE_fallow")
}

fn create_fixture_project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::create_dir_all(dir.path().join("src")).expect("src dir");
    std::fs::write(
        dir.path().join("package.json"),
        r#"{"name":"similar-code-cli-fixture","private":true}"#,
    )
    .expect("package.json");
    std::fs::write(
        dir.path().join("src/a.ts"),
        "export function alpha(input: number) {\n  const adjusted = input + 1;\n  return adjusted * 2;\n}\n",
    )
    .expect("src/a.ts");
    std::fs::write(
        dir.path().join("src/b.ts"),
        "export function beta(input: number) {\n  const adjusted = input + 2;\n  return adjusted * 2;\n}\n",
    )
    .expect("src/b.ts");
    dir
}

fn run_fallow_with_stdin(
    root: &Path,
    args: &[&str],
    pass_root_flag: bool,
    stdin_bytes: Option<&[u8]>,
) -> (i32, String, String) {
    let mut cmd = Command::new(fallow_bin());
    cmd.args(args)
        .current_dir(root)
        .env("NO_COLOR", "1")
        .env("RUST_LOG", "")
        .env_remove("FALLOW_SIMILAR_CODE_PROVIDER")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if pass_root_flag {
        cmd.arg("--root").arg(root);
    }
    if stdin_bytes.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
    let mut child = cmd.spawn().expect("spawn fallow");
    if let Some(bytes) = stdin_bytes {
        let mut stdin = child.stdin.take().expect("child stdin");
        stdin.write_all(bytes).expect("write stdin");
    }
    let output = child.wait_with_output().expect("wait fallow");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn similar_code_rejects_missing_file_filter_with_exit_2_and_json_envelope() {
    let dir = create_fixture_project();
    let (code, stdout, stderr) = run_fallow_with_stdin(
        dir.path(),
        &["similar-code", "--file", "src/nope.ts", "--format", "json"],
        true,
        None,
    );
    assert_eq!(code, 2, "stdout={stdout}\nstderr={stderr}");
    let json: serde_json::Value = serde_json::from_str(&stdout).expect("json error envelope");
    assert_eq!(json["code"], "FALLOW_INVALID_SIMILAR_CODE_FILE", "{json}");
    assert!(
        json["message"]
            .as_str()
            .is_some_and(|message| message.contains("src/nope.ts")),
        "{json}"
    );
}

#[test]
fn similar_code_rejects_directory_file_filter_with_exit_2_and_json_envelope() {
    let dir = create_fixture_project();
    let (code, stdout, stderr) = run_fallow_with_stdin(
        dir.path(),
        &["similar-code", "--file", "src", "--format", "json"],
        true,
        None,
    );
    assert_eq!(code, 2, "stdout={stdout}\nstderr={stderr}");
    let json: serde_json::Value = serde_json::from_str(&stdout).expect("json error envelope");
    assert_eq!(json["code"], "FALLOW_INVALID_SIMILAR_CODE_FILE", "{json}");
    assert!(
        json["message"]
            .as_str()
            .is_some_and(|message| message.contains("directory")),
        "{json}"
    );
}

#[test]
fn similar_code_accepts_existing_file_filter_past_validation() {
    let dir = create_fixture_project();
    let (code, stdout, stderr) = run_fallow_with_stdin(
        dir.path(),
        &["similar-code", "--file", "src/a.ts", "--format", "json"],
        true,
        None,
    );
    if code != 0 {
        let json: serde_json::Value = serde_json::from_str(&stdout).expect("json error envelope");
        assert_ne!(
            json["code"], "FALLOW_INVALID_SIMILAR_CODE_FILE",
            "valid file must pass --file validation: {json}\nstderr={stderr}"
        );
    }
}

#[test]
fn similar_code_setup_quiet_suppresses_download_progress_in_human_mode() {
    let dir = create_fixture_project();
    let (_code_loud, _stdout_loud, stderr_loud) = run_fallow_with_stdin(
        dir.path(),
        &["similar-code", "setup", "--local", "--yes"],
        false,
        None,
    );
    assert!(
        stderr_loud.contains("Downloading and verifying pinned model artifacts"),
        "expected progress line without --quiet, got stderr:\n{stderr_loud}"
    );

    let (_code_quiet, _stdout_quiet, stderr_quiet) = run_fallow_with_stdin(
        dir.path(),
        &["similar-code", "setup", "--local", "--yes", "--quiet"],
        false,
        None,
    );
    assert!(
        !stderr_quiet.contains("Downloading and verifying pinned model artifacts"),
        "expected --quiet to suppress progress line, got stderr:\n{stderr_quiet}"
    );
}

#[test]
fn similar_code_diff_stdin_and_diff_file_dash_accept_stdin_without_invalid_diff_file() {
    let dir = create_fixture_project();
    let patch = b"diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1,3 +1,3 @@\n export function alpha(input: number) {\n-  const adjusted = input + 1;\n+  const adjusted = input + 10;\n   return adjusted * 2;\n";
    for args in [
        &["similar-code", "--diff-file", "-", "--format", "json"][..],
        &["similar-code", "--diff-stdin", "--format", "json"][..],
    ] {
        let (code, stdout, stderr) = run_fallow_with_stdin(dir.path(), args, true, Some(patch));
        if code != 0 {
            let json: serde_json::Value =
                serde_json::from_str(&stdout).expect("json error envelope");
            assert_ne!(
                json["code"], "FALLOW_INVALID_DIFF_FILE",
                "stdin diff must not fail with FALLOW_INVALID_DIFF_FILE: {json}\nstderr={stderr}"
            );
        }
    }
}

#[test]
fn similar_code_missing_diff_file_still_exits_2_with_invalid_diff_file() {
    let dir = create_fixture_project();
    let (code, stdout, stderr) = run_fallow_with_stdin(
        dir.path(),
        &[
            "similar-code",
            "--diff-file",
            "no/such/patch.diff",
            "--format",
            "json",
        ],
        true,
        None,
    );
    assert_eq!(code, 2, "stdout={stdout}\nstderr={stderr}");
    let json: serde_json::Value = serde_json::from_str(&stdout).expect("json error envelope");
    assert_eq!(json["code"], "FALLOW_INVALID_DIFF_FILE", "{json}");
}
