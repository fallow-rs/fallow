//! A `--baseline` file that does not load gives an error that names the file.

use std::path::Path;

use crate::common::{parse_json, run_fallow_in_root, run_fallow_raw_in_dir_with_env};
use tempfile::TempDir;

const BASELINE: &str = "saved-baseline.json";

/// A project with one entry point, and the path of its baseline file.
fn project() -> (TempDir, String) {
    let project = TempDir::new().expect("temp project");
    let root = project.path();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"baseline-load-error","main":"index.ts"}"#,
    )
    .expect("manifest");
    std::fs::write(root.join("index.ts"), "export const a = 1;\n").expect("entry");
    let baseline = root.join(BASELINE).to_str().expect("UTF-8 path").to_owned();
    (project, baseline)
}

/// The error message of `command` for the file at `baseline`, with forward
/// slashes.
fn baseline_error(command: &str, root: &Path, baseline: &str) -> String {
    let args = ["--baseline", baseline, "--format", "json", "--quiet"];
    let output = run_fallow_in_root(command, root, &args);
    assert_eq!(output.code, 2, "{command}: {}", output.stderr);
    parse_json(&output)["message"]
        .as_str()
        .expect("error message")
        .replace('\\', "/")
}

#[test]
fn a_malformed_baseline_error_names_the_file() {
    let (project, baseline) = project();
    std::fs::write(&baseline, "{").expect("baseline");
    for (command, lead) in [
        ("dead-code", "failed to parse baseline "),
        ("health", "failed to parse health baseline "),
        ("duplication", "failed to apply duplication baseline "),
    ] {
        let message = baseline_error(command, project.path(), &baseline);
        assert!(message.starts_with(lead), "{command}: {message}");
        assert!(
            message.contains(&format!("/{BASELINE}: the baseline is not valid JSON")),
            "{command}: {message}"
        );
    }
}

/// Each command reads a valid baseline that another command saved.
#[test]
fn a_baseline_without_the_section_of_the_command_names_the_file() {
    for (saved_by, command) in [
        ("health", "dead-code"),
        ("dead-code", "health"),
        ("dead-code", "duplication"),
    ] {
        let (project, baseline) = project();
        let saved = run_fallow_in_root(
            saved_by,
            project.path(),
            &["--save-baseline", &baseline, "--quiet"],
        );
        assert!(Path::new(&baseline).is_file(), "{}", saved.stderr);
        let message = baseline_error(command, project.path(), &baseline);
        assert!(
            message.contains(&format!(
                "/{BASELINE}: no {command} section in the baseline"
            )),
            "{command}: {message}"
        );
    }
}

/// `FALLOW_CI_BASELINE` parses the baseline once for the bare run. Its parse
/// and missing-section errors must name the file.
#[test]
fn a_ci_baseline_error_names_the_file() {
    let (project, baseline) = project();
    let root = project.path();
    let env = [
        ("FALLOW_CI_FINDINGS", "true"),
        ("FALLOW_CI_BASELINE", baseline.as_str()),
    ];

    std::fs::write(&baseline, "{").expect("malformed baseline");
    let malformed = run_fallow_raw_in_dir_with_env(root, &["--format", "json", "--quiet"], &env);
    assert_eq!(malformed.code, 2, "{}", malformed.stderr);
    let malformed_msg = parse_json(&malformed)["message"]
        .as_str()
        .expect("error message")
        .replace('\\', "/");
    assert!(
        malformed_msg.contains(&format!("/{BASELINE}: the baseline is not valid JSON")),
        "{malformed_msg}"
    );

    std::fs::remove_file(&baseline).expect("clear malformed baseline");
    let saved = run_fallow_in_root("health", root, &["--save-baseline", &baseline, "--quiet"]);
    assert!(saved.code <= 1, "{}", saved.stderr);
    let missing = run_fallow_raw_in_dir_with_env(
        root,
        &["--skip-analyses", "health", "--format", "json", "--quiet"],
        &env,
    );
    assert_eq!(missing.code, 2, "{}", missing.stderr);
    let missing_msg = parse_json(&missing)["message"]
        .as_str()
        .expect("error message")
        .replace('\\', "/");
    assert!(
        missing_msg.contains(&format!(
            "/{BASELINE} has no section for the selected analyses"
        )),
        "{missing_msg}"
    );
}

/// An empty diff skips the analysis passes in `fallow audit`. Its upfront
/// baseline validation must still name the file on parse and missing-section
/// errors.
#[test]
fn an_empty_diff_audit_baseline_error_names_the_file() {
    let (project, baseline) = project();
    let root = project.path();
    std::fs::write(root.join(".gitignore"), format!("{BASELINE}\n")).expect("gitignore");
    let git = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(root)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .status()
            .expect("run git");
        assert!(status.success(), "git {args:?} failed");
    };
    git(&["init", "-q"]);
    git(&["add", ".gitignore", "package.json", "index.ts"]);
    git(&["commit", "-q", "-m", "init", "--no-gpg-sign"]);

    let run = |path: &str| {
        run_fallow_in_root(
            "audit",
            root,
            &[
                "--changed-since",
                "HEAD",
                "--health-baseline",
                path,
                "--format",
                "json",
                "--quiet",
                "--no-cache",
            ],
        )
    };

    std::fs::write(&baseline, "{").expect("malformed baseline");
    let malformed = run(&baseline);
    assert_eq!(malformed.code, 2, "{}", malformed.stderr);
    let malformed_msg = parse_json(&malformed)["message"]
        .as_str()
        .expect("error message")
        .replace('\\', "/");
    assert!(
        malformed_msg.starts_with("failed to parse baseline ")
            && malformed_msg.contains(&format!("/{BASELINE}: the baseline is not valid JSON")),
        "{malformed_msg}"
    );

    std::fs::remove_file(&baseline).expect("clear malformed baseline");
    let saved = run_fallow_in_root(
        "dead-code",
        root,
        &["--save-baseline", &baseline, "--quiet"],
    );
    assert!(saved.code <= 1, "{}", saved.stderr);
    let missing = run(&baseline);
    assert_eq!(missing.code, 2, "{}", missing.stderr);
    let missing_msg = parse_json(&missing)["message"]
        .as_str()
        .expect("error message")
        .replace('\\', "/");
    assert!(
        missing_msg.contains(&format!("/{BASELINE}: no health section in the baseline")),
        "{missing_msg}"
    );
}
