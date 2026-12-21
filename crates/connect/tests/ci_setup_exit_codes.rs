//! Verify that missing local CI provider tokens exit 2 (invalid setup)
//! instead of exit 7 (network failure), while dry-run reconciliation still
//! exits 0 with a provider warning.
#![allow(
    clippy::expect_used,
    clippy::exit,
    reason = "Integration test child harness"
)]

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use fallow_config::OutputFormat;
use fallow_output::host::{HostContext, JsonStyle};

const CHILD_ENV: &str = "FALLOW_CONNECT_CI_SETUP_CASE";
const FIXTURE_ENV: &str = "FALLOW_CONNECT_CI_SETUP_DIR";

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

fn write_fixtures(dir: &Path) {
    std::fs::write(dir.join("body.md"), "Fallow comment body\n").expect("write body");
    std::fs::write(
        dir.join("envelope.json"),
        r#"{"event":"COMMENT","body":"Review body","comments":[]}"#,
    )
    .expect("write envelope");
    std::fs::write(
        dir.join("decision.json"),
        serde_json::json!({
            "schema": fallow_output::PR_DECISION_SCHEMA,
            "title": "Fallow",
            "conclusion": "success",
            "gates": [],
            "annotations": [],
            "details": {
                "summary_markdown": "Clean.",
                "full_report_path": null,
                "details_url": null
            }
        })
        .to_string(),
    )
    .expect("write decision");
}

fn run_case(case: &str, dir: &Path) -> ExitCode {
    let args: Vec<OsString> = match case {
        "github_pr_comment" => vec![
            "ci".into(),
            "post-pr-comment".into(),
            "--provider".into(),
            "github".into(),
            "--pr".into(),
            "1".into(),
            "--repo".into(),
            "acme/web".into(),
            "--marker-id".into(),
            "fallow".into(),
            "--body".into(),
            dir.join("body.md").into_os_string(),
        ],
        "github_pr_comment_unreachable" => vec![
            "ci".into(),
            "post-pr-comment".into(),
            "--provider".into(),
            "github".into(),
            "--pr".into(),
            "1".into(),
            "--repo".into(),
            "acme/web".into(),
            "--marker-id".into(),
            "fallow".into(),
            "--api-url".into(),
            "http://127.0.0.1:1".into(),
            "--body".into(),
            dir.join("body.md").into_os_string(),
        ],
        "gitlab_mr_comment" => vec![
            "ci".into(),
            "post-pr-comment".into(),
            "--provider".into(),
            "gitlab".into(),
            "--mr".into(),
            "1".into(),
            "--project-id".into(),
            "42".into(),
            "--marker-id".into(),
            "fallow".into(),
            "--body".into(),
            dir.join("body.md").into_os_string(),
        ],
        "github_check_run" => vec![
            "ci".into(),
            "post-check-run".into(),
            "--provider".into(),
            "github".into(),
            "--repo".into(),
            "acme/web".into(),
            "--head-sha".into(),
            "0123456789abcdef0123456789abcdef01234567".into(),
            "--decision".into(),
            dir.join("decision.json").into_os_string(),
        ],
        "github_post_review" => vec![
            "ci".into(),
            "post-review".into(),
            "--provider".into(),
            "github".into(),
            "--pr".into(),
            "1".into(),
            "--repo".into(),
            "acme/web".into(),
            "--envelope".into(),
            dir.join("envelope.json").into_os_string(),
        ],
        "github_reconcile_live" => vec![
            "ci".into(),
            "reconcile-review".into(),
            "--provider".into(),
            "github".into(),
            "--pr".into(),
            "1".into(),
            "--repo".into(),
            "acme/web".into(),
            "--envelope".into(),
            dir.join("envelope.json").into_os_string(),
        ],
        "github_reconcile_dry_run" => vec![
            "ci".into(),
            "reconcile-review".into(),
            "--provider".into(),
            "github".into(),
            "--pr".into(),
            "1".into(),
            "--repo".into(),
            "acme/web".into(),
            "--envelope".into(),
            dir.join("envelope.json").into_os_string(),
            "--dry-run".into(),
        ],
        other => panic!("unknown case: {other}"),
    };
    fallow_connect::main_from_args(args, test_host(OutputFormat::Json))
}

fn spawn_without_tokens(case: &str) -> (i32, String) {
    let exe = std::env::current_exe().expect("test binary path");
    let dir = tempfile::tempdir().expect("tempdir");
    write_fixtures(dir.path());

    let output = Command::new(exe)
        .arg("--exact")
        .arg("ci_setup_child_entry")
        .arg("--nocapture")
        .env(CHILD_ENV, case)
        .env(FIXTURE_ENV, dir.path())
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .env_remove("GITLAB_TOKEN")
        .stdin(Stdio::null())
        .output()
        .expect("spawn child");

    let code = output.status.code().expect("exit code");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    (code, stdout)
}

#[test]
fn ci_setup_child_entry() {
    let Ok(case) = std::env::var(CHILD_ENV) else {
        return;
    };
    let dir = PathBuf::from(std::env::var_os(FIXTURE_ENV).expect("fixture dir"));
    let code = run_case(&case, &dir);
    let numeric = if code == ExitCode::SUCCESS {
        0
    } else if code == ExitCode::from(2) {
        2
    } else if code == ExitCode::from(7) {
        7
    } else {
        1
    };
    std::process::exit(numeric);
}

#[test]
fn missing_provider_tokens_exit_2_across_ci_subcommands() {
    for (case, expected_token) in [
        ("github_pr_comment", "GITHUB_TOKEN"),
        ("gitlab_mr_comment", "GITLAB_TOKEN"),
        ("github_check_run", "GITHUB_TOKEN"),
        ("github_post_review", "GITHUB_TOKEN"),
        ("github_reconcile_live", "GITHUB_TOKEN"),
    ] {
        let (code, stdout) = spawn_without_tokens(case);
        assert_eq!(code, 2, "case {case} should exit 2, stdout: {stdout}");
        assert!(
            stdout.contains(expected_token),
            "case {case} should report missing {expected_token}, stdout: {stdout}"
        );
    }
}

#[test]
fn reconcile_dry_run_without_token_still_exits_0_with_provider_warning() {
    let (code, stdout) = spawn_without_tokens("github_reconcile_dry_run");
    assert_eq!(code, 0, "dry-run should exit 0, stdout: {stdout}");
    assert!(
        stdout.contains("provider_warning"),
        "expected provider_warning in output: {stdout}"
    );
}

#[test]
fn blank_gh_token_falls_through_to_github_token_or_exits_2() {
    let exe = std::env::current_exe().expect("test binary path");
    let dir = tempfile::tempdir().expect("tempdir");
    write_fixtures(dir.path());

    // Blank GH_TOKEN with no GITHUB_TOKEN must fail local setup with exit 2.
    let output = Command::new(&exe)
        .arg("--exact")
        .arg("ci_setup_child_entry")
        .arg("--nocapture")
        .env(CHILD_ENV, "github_pr_comment")
        .env(FIXTURE_ENV, dir.path())
        .env("GH_TOKEN", "   ")
        .env_remove("GITHUB_TOKEN")
        .stdin(Stdio::null())
        .output()
        .expect("spawn child");
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stdout).contains("GITHUB_TOKEN"));

    // Blank GH_TOKEN with a non-empty GITHUB_TOKEN must pass local setup and
    // proceed to provider lookup (exit 7 on unreachable loopback endpoint).
    let output_with_fallback = Command::new(&exe)
        .arg("--exact")
        .arg("ci_setup_child_entry")
        .arg("--nocapture")
        .env(CHILD_ENV, "github_pr_comment_unreachable")
        .env(FIXTURE_ENV, dir.path())
        .env("GH_TOKEN", "   ")
        .env("GITHUB_TOKEN", "ghp_test_token")
        .stdin(Stdio::null())
        .output()
        .expect("spawn child");
    assert_eq!(output_with_fallback.status.code(), Some(7));
}
