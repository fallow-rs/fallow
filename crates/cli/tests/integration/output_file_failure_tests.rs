//! `--output-file` failure preservation: a failed command that renders no
//! report must leave an existing file intact and must not create a missing
//! file, while a findings-gate exit (code 1) and a successful empty report
//! (exit 0) still commit their output.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use crate::common::{run_fallow, run_fallow_raw_in_dir};

const FIXTURE: &str = "basic-project";

#[test]
fn health_missing_coverage_preserves_existing_output_file_and_skips_missing() {
    for format in ["human", "json"] {
        let dir = tempfile::tempdir().expect("tempdir");
        let existing = dir.path().join("report.json");
        std::fs::write(&existing, "previous report\n").expect("seed existing report");
        let missing = dir.path().join("missing.json");

        for (target, existed) in [(&existing, true), (&missing, false)] {
            let result = run_fallow(
                "health",
                FIXTURE,
                &[
                    "--coverage",
                    "does-not-exist-coverage.json",
                    "--format",
                    format,
                    "--output-file",
                    target.to_str().expect("utf8 path"),
                ],
            );
            assert_eq!(
                result.code, 2,
                "format={format} stdout={} stderr={}",
                result.stdout, result.stderr
            );
            assert!(
                !result.stderr.contains("Report written to"),
                "stderr={}",
                result.stderr
            );
            if existed {
                assert_eq!(
                    std::fs::read(target).expect("existing file preserved"),
                    b"previous report\n",
                    "format={format} must preserve existing file bytes"
                );
            } else {
                assert!(
                    !target.exists(),
                    "format={format} must not create a 0-byte output file on failure"
                );
            }
        }
    }
}

#[test]
fn invalid_config_preserves_existing_output_file_and_skips_missing() {
    let dir = tempfile::tempdir().expect("tempdir");
    let existing = dir.path().join("report.json");
    std::fs::write(&existing, "previous report\n").expect("seed existing report");
    let missing = dir.path().join("missing.json");

    for (target, existed) in [(&existing, true), (&missing, false)] {
        let result = run_fallow(
            "dead-code",
            FIXTURE,
            &[
                "--config",
                "does-not-exist.fallow.json",
                "--format",
                "json",
                "--output-file",
                target.to_str().expect("utf8 path"),
            ],
        );
        assert_eq!(
            result.code, 2,
            "stdout={} stderr={}",
            result.stdout, result.stderr
        );
        assert!(
            !result.stderr.contains("Report written to"),
            "stderr={}",
            result.stderr
        );
        if existed {
            assert_eq!(
                std::fs::read(target).expect("existing file preserved"),
                b"previous report\n",
                "must preserve existing file bytes on invalid config"
            );
        } else {
            assert!(
                !target.exists(),
                "must not create a 0-byte output file on invalid config"
            );
        }
    }
}

#[test]
fn findings_gate_failure_writes_rendered_report_to_output_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let out = dir.path().join("report.json");
    std::fs::write(&out, "previous report\n").expect("seed existing report");

    let result = run_fallow(
        "dead-code",
        FIXTURE,
        &[
            "--fail-on-findings",
            "--format",
            "json",
            "--output-file",
            out.to_str().expect("utf8 path"),
        ],
    );
    assert_eq!(
        result.code, 1,
        "findings gate must exit 1, stderr={}",
        result.stderr
    );
    assert!(
        result.stdout.is_empty(),
        "stdout must stay empty when --output-file is set, got: {}",
        result.stdout
    );
    assert!(
        result.stderr.contains("Report written to"),
        "stderr should confirm report write, got: {}",
        result.stderr
    );
    let written = std::fs::read_to_string(&out).expect("report file written");
    let value: serde_json::Value =
        serde_json::from_str(&written).expect("report file must contain valid JSON");
    assert!(value.is_object(), "JSON report must be an object");
}

#[test]
fn successful_empty_report_commits_empty_output_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"clean","main":"index.ts"}"#,
    )
    .expect("write package.json");
    std::fs::write(root.join("index.ts"), "export const used = 1;\n").expect("write index.ts");

    let out = root.join("report.txt");
    std::fs::write(&out, "previous report\n").expect("seed existing report");

    let result = run_fallow_raw_in_dir(
        root,
        &[
            "dead-code",
            "--no-cache",
            "--format",
            "compact",
            "--output-file",
            out.to_str().expect("utf8 path"),
        ],
    );
    assert_eq!(
        result.code, 0,
        "clean project must exit 0, stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(result.stdout.is_empty(), "stdout must stay empty");
    assert_eq!(
        std::fs::read_to_string(&out).expect("output file exists"),
        "",
        "successful empty report must commit empty content"
    );
}

#[cfg(unix)]
#[test]
fn symlink_output_file_guard_remains_intact() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("project");
    let elsewhere = dir.path().join("elsewhere");
    std::fs::create_dir_all(root.join("src")).expect("src");
    std::fs::create_dir_all(&elsewhere).expect("elsewhere");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"symlink-guard","main":"src/index.ts"}"#,
    )
    .expect("write package.json");
    std::fs::write(root.join("src/index.ts"), "export const a = 1;\n").expect("write index.ts");
    let target = elsewhere.join("report.json");
    std::fs::write(&target, "previous report\n").expect("seed target");
    std::os::unix::fs::symlink(&elsewhere, root.join("out")).expect("create symlink");

    let result = run_fallow_raw_in_dir(
        &root,
        &[
            "dead-code",
            "--no-cache",
            "--format",
            "json",
            "--output-file",
            "out/report.json",
        ],
    );
    assert_eq!(
        result.code, 2,
        "symlink escaping project root must be refused, stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(
        result.stdout.contains("--output-file"),
        "JSON error on stdout should mention --output-file, got stdout={} stderr={}",
        result.stdout,
        result.stderr
    );
    assert_eq!(
        std::fs::read(&target).expect("target preserved"),
        b"previous report\n",
        "symlink target outside project must remain untouched"
    );
}

#[test]
fn compact_empty_report_with_parse_error_gate_exit_1_overwrites_existing_and_creates_missing() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"parse-err-empty","main":"src/index.ts"}"#,
    )
    .expect("write package.json");
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"rules":{"unused-file":"off"}}"#,
    )
    .expect("write config");
    std::fs::create_dir_all(root.join("src")).expect("create src");
    std::fs::write(root.join("src/index.ts"), "export const ok = 1;\n").expect("write index.ts");
    std::fs::write(root.join("src/broken.ts"), "export const = ;\n").expect("write broken.ts");

    let existing = root.join("existing.txt");
    std::fs::write(&existing, "stale finding\n").expect("seed existing report");
    let missing = root.join("missing.txt");

    for target in [&existing, &missing] {
        let result = run_fallow_raw_in_dir(
            root,
            &[
                "dead-code",
                "--no-cache",
                "--fail-on-parse-error",
                "--format",
                "compact",
                "--output-file",
                target.to_str().expect("utf8 path"),
            ],
        );
        assert_eq!(
            result.code, 1,
            "parse-error gate must exit 1, stdout={} stderr={}",
            result.stdout, result.stderr
        );
        assert!(result.stdout.is_empty(), "stdout must stay empty");
        assert_eq!(
            std::fs::read_to_string(target).expect("empty compact report file must exist"),
            "",
            "valid empty report with exit 1 must commit empty content to {}",
            target.display()
        );
    }
}

#[test]
fn json_file_arm_failure_after_output_file_staging_preserves_existing_and_skips_missing() {
    let dir = tempfile::tempdir().expect("tempdir");
    let blocker = dir.path().join("blocker");
    std::fs::write(&blocker, b"x").expect("write blocker file");
    let bad_json_file = blocker.join("report.json");

    let existing = dir.path().join("existing.txt");
    std::fs::write(&existing, "previous report\n").expect("seed existing report");
    let missing = dir.path().join("missing.txt");

    for (target, existed) in [(&existing, true), (&missing, false)] {
        let result = run_fallow(
            "dead-code",
            FIXTURE,
            &[
                "--output-file",
                target.to_str().expect("utf8 path"),
                "--json-file",
                bad_json_file.to_str().expect("utf8 path"),
            ],
        );
        assert_eq!(
            result.code, 2,
            "invalid --json-file must exit 2, stdout={} stderr={}",
            result.stdout, result.stderr
        );
        assert!(
            result.stderr.contains("--json-file"),
            "stderr should name --json-file, got: {}",
            result.stderr
        );
        if existed {
            assert_eq!(
                std::fs::read(target).expect("existing file preserved"),
                b"previous report\n",
                "existing --output-file must stay untouched when --json-file arm fails"
            );
        } else {
            assert!(
                !target.exists(),
                "missing --output-file must not be left behind when --json-file arm fails"
            );
        }
    }
}
