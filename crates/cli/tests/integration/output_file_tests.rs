//! `--output-file` / `-o`: redirect the rendered report to a file instead of
//! stdout, for any `--format`, with no ANSI codes and a stderr confirmation.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use crate::common::{fallow_bin, fixture_path, run_fallow, run_fallow_raw, run_fallow_raw_in_dir};
use std::process::Command;

const FIXTURE: &str = "basic-project";

fn read(path: &std::path::Path) -> String {
    std::fs::read_to_string(path).expect("output file should exist and be UTF-8")
}

#[test]
fn human_report_goes_to_file_and_stdout_stays_empty() {
    let dir = tempfile::tempdir().expect("tempdir");
    let out = dir.path().join("report.txt");
    let result = run_fallow(
        "dead-code",
        FIXTURE,
        &["-o", out.to_str().expect("utf8 path")],
    );

    // The report content is in the file, not on stdout.
    assert!(
        result.stdout.is_empty(),
        "stdout should be empty when -o is set, got: {}",
        result.stdout
    );
    let contents = read(&out);
    assert!(!contents.is_empty(), "the file should contain the report");
    // No ANSI escape codes in the file, even attached to a TTY (forced off).
    assert!(
        !contents.contains('\u{1b}'),
        "file must not contain ANSI escape codes"
    );
    // The confirmation goes to stderr, not into the file.
    assert!(
        result.stderr.contains("Report written to"),
        "expected a stderr confirmation, got: {}",
        result.stderr
    );
    assert!(!contents.contains("Report written to"));
}

#[test]
fn json_report_is_written_to_the_file_and_parses() {
    let dir = tempfile::tempdir().expect("tempdir");
    let out = dir.path().join("report.json");
    let result = run_fallow(
        "dead-code",
        FIXTURE,
        &["--format", "json", "-o", out.to_str().expect("utf8 path")],
    );

    assert!(result.stdout.is_empty(), "stdout empty for -o json");
    let contents = read(&out);
    let value: serde_json::Value =
        serde_json::from_str(&contents).expect("the file should contain valid JSON");
    assert!(value.is_object(), "JSON report should be an object");
}

#[test]
fn quiet_suppresses_the_confirmation() {
    let dir = tempfile::tempdir().expect("tempdir");
    let out = dir.path().join("report.txt");
    let result = run_fallow(
        "dead-code",
        FIXTURE,
        &["--quiet", "-o", out.to_str().expect("utf8 path")],
    );

    assert!(
        !result.stderr.contains("Report written to"),
        "--quiet should suppress the confirmation, stderr was: {}",
        result.stderr
    );
    assert!(
        !read(&out).is_empty(),
        "the file is still written under --quiet"
    );
}

#[test]
fn long_and_short_flags_are_equivalent() {
    let dir = tempfile::tempdir().expect("tempdir");
    let short = dir.path().join("short.txt");
    let long = dir.path().join("long.txt");
    run_fallow("dead-code", FIXTURE, &["-o", short.to_str().unwrap()]);
    run_fallow(
        "dead-code",
        FIXTURE,
        &["--output-file", long.to_str().unwrap()],
    );
    assert_eq!(
        read(&short),
        read(&long),
        "-o and --output-file must write the same report"
    );
}

#[test]
fn rejected_for_a_non_analysis_command() {
    let dir = tempfile::tempdir().expect("tempdir");
    let out = dir.path().join("nope.txt");
    let result = run_fallow_raw(&["project", "info", "-o", out.to_str().unwrap()]);

    assert_eq!(result.code, 2, "non-analysis command should exit 2");
    assert!(
        result.stderr.contains("--output-file"),
        "error should name --output-file, got: {}",
        result.stderr
    );
    assert!(!out.exists(), "no file is created on the rejection path");
}

#[test]
fn errors_when_the_parent_path_is_a_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    // A regular file used as a parent directory: create_dir_all must fail.
    let blocker = dir.path().join("blocker");
    std::fs::write(&blocker, b"x").expect("write blocker file");
    let bad = blocker.join("report.txt");

    let result = run_fallow("dead-code", FIXTURE, &["-o", bad.to_str().unwrap()]);
    assert_eq!(result.code, 2, "an unopenable path should exit 2");
    assert!(
        result.stderr.contains("--output-file"),
        "error should name --output-file, got: {}",
        result.stderr
    );
}

#[test]
fn coexists_with_sarif_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let primary = dir.path().join("report.txt");
    let sarif = dir.path().join("out.sarif");
    let result = run_fallow(
        "dead-code",
        FIXTURE,
        &[
            "-o",
            primary.to_str().unwrap(),
            "--sarif-file",
            sarif.to_str().unwrap(),
        ],
    );

    assert!(result.stdout.is_empty(), "primary report goes to the file");
    assert!(!read(&primary).is_empty(), "primary report written");
    let sarif_value: serde_json::Value =
        serde_json::from_str(&read(&sarif)).expect("sarif sidecar should be valid JSON");
    assert_eq!(
        sarif_value["version"], "2.1.0",
        "sarif sidecar still written"
    );
}

/// The SARIF report reads source lines for its columns and fingerprints while
/// it is written. A `--sarif-file` that names one of those sources must give
/// the report of the original source.
#[test]
fn a_sarif_file_that_replaces_a_source_reads_the_original_source() {
    const SOURCE: &str = "/* \u{1f349} */ export const unused = 99;\n";
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"alias","main":"index.ts"}"#,
    )
    .expect("write package.json");
    std::fs::write(root.join("index.ts"), "import './lib';\n").expect("write index.ts");
    std::fs::write(root.join("lib.ts"), SOURCE).expect("write lib.ts");
    let report = |name: &str| {
        let run = run_fallow_raw_in_dir(
            root,
            &["dead-code", "--quiet", "--no-cache", "--sarif-file", name],
        );
        assert_eq!(run.code, 1, "stderr: {}", run.stderr);
        read(&root.join(name))
    };

    let separate = report("out.sarif");
    let value: serde_json::Value = serde_json::from_str(&separate).expect("SARIF JSON");
    assert_eq!(
        value.pointer("/runs/0/results/0/locations/0/physicalLocation/region/startColumn"),
        Some(&serde_json::json!(23)),
        "the column counts UTF-16 units: {separate}"
    );
    assert_eq!(report("lib.ts"), separate);
}

/// A report that cannot be written must not destroy the file at its path: an
/// earlier report, or a source of the analysis. The shell limits the size of
/// each file that the run writes.
#[cfg(unix)]
#[test]
fn a_failed_write_keeps_the_file_at_the_path() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"many","main":"index.ts"}"#,
    )
    .expect("write package.json");
    std::fs::write(root.join("index.ts"), "import './lib';\n").expect("write index.ts");
    let exports: Vec<String> = (0..400)
        .map(|index| format!("export const unused{index} = {index};"))
        .collect();
    std::fs::write(root.join("lib.ts"), exports.join("\n")).expect("write lib.ts");
    std::fs::write(root.join("report.out"), "the report of an earlier run").expect("write report");

    for format in ["sarif", "codeclimate", "json"] {
        for option in ["--output-file", "--sarif-file"] {
            for name in ["report.out", "lib.ts", "missing.out"] {
                let out = root.join(name);
                let before = std::fs::read(&out).ok();
                let result = Command::new("sh")
                    .args(["-c", "trap '' XFSZ; ulimit -f 64; exec \"$@\"", "sh"])
                    .arg(fallow_bin())
                    .args(["dead-code", "--quiet", "--no-cache", "--format", format])
                    .arg(option)
                    .arg(&out)
                    .current_dir(root)
                    .output()
                    .expect("run fallow");
                // With `--format json`, the error is a JSON document on stdout.
                let messages =
                    String::from_utf8_lossy(&[result.stdout, result.stderr].concat()).into_owned();
                let case = format!("{option} {name} {format}: {messages}");
                assert_eq!(result.status.code(), Some(2), "{case}");
                assert!(messages.contains(name), "the error names the file: {case}");
                assert!(std::fs::read(&out).ok() == before, "{case}");
            }
        }
    }
}

/// A snapshot is the only copy of an earlier state, so a full disk must not
/// empty it. The same applies to the map of `viz` and to the files of a pull
/// request comment. The shell refuses each byte that the run writes to a file.
#[cfg(unix)]
#[test]
fn a_failed_replacement_keeps_the_file_at_the_path() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"kept","main":"index.ts"}"#,
    )
    .expect("write package.json");
    std::fs::write(root.join("index.ts"), "export const a = 1;\n").expect("write index.ts");
    let out = root.join("kept.out");
    std::fs::write(&out, "the file of an earlier run").expect("write earlier file");

    for args in [
        ["health", "--save-snapshot=kept.out"].as_slice(),
        &["viz", "--no-open", "--out", "kept.out"],
        &["dead-code", "--format", "pr-comment-github"],
    ] {
        let result = Command::new("sh")
            .args(["-c", "trap '' XFSZ; ulimit -f 0; exec \"$@\"", "sh"])
            .arg(fallow_bin())
            .args(args)
            .args(["--quiet", "--no-cache"])
            .env("FALLOW_PR_DECISION_FILE", "kept.out")
            .current_dir(root)
            .output()
            .expect("run fallow");
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert_eq!(result.status.code(), Some(2), "{args:?}: {stderr}");
        assert_eq!(read(&out), "the file of an earlier run", "{args:?}");
    }
}

/// A report must not change who can read its file.
#[cfg(target_os = "macos")]
#[test]
fn a_report_keeps_the_access_control_list_of_its_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let out = dir.path().join("report.out");
    let run = |program: &str, args: &[&str]| {
        let output = Command::new(program)
            .args(args)
            .arg(&out)
            .output()
            .expect("run command");
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    for option in ["--output-file", "--sarif-file"] {
        std::fs::write(&out, "the report of an earlier run").expect("write report");
        run("chmod", &["+a", "everyone deny read"]);
        let result = run_fallow(
            "dead-code",
            FIXTURE,
            &[
                "--quiet",
                "--format",
                "sarif",
                option,
                out.to_str().unwrap(),
            ],
        );
        let access = run("ls", &["-le"]);
        run("chmod", &["-N"]);
        assert!(
            access.contains("everyone deny read"),
            "{option}: {access}, stderr: {}",
            result.stderr
        );
        assert!(read(&out).contains("\"version\""), "{option}");
        std::fs::remove_file(&out).expect("remove report");
    }
}

/// `--output-file` and `--sarif-file` write two reports. When both name one
/// file, the later write replaces the earlier report, so one report is lost
/// with no error. The run must refuse the pair before the analysis.
#[test]
fn refuses_one_file_for_the_primary_and_the_sarif_report() {
    let dir = tempfile::tempdir().expect("tempdir");
    let fixture = fixture_path(FIXTURE);
    for (primary, sarif) in [
        ("out.sarif", "out.sarif"),
        ("out.sarif", "./sub/../out.sarif"),
    ] {
        let result = run_fallow_raw_in_dir(
            dir.path(),
            &[
                "dead-code",
                "--root",
                fixture.to_str().expect("utf8 path"),
                "-o",
                primary,
                "--sarif-file",
                sarif,
            ],
        );

        assert_eq!(
            result.code, 2,
            "{primary} and {sarif} are one file; stderr: {}",
            result.stderr
        );
        assert!(
            result.stderr.contains("--output-file") && result.stderr.contains("--sarif-file"),
            "error should name both flags, got: {}",
            result.stderr
        );
        assert!(
            !dir.path().join("out.sarif").exists(),
            "no report is written when the destinations overlap"
        );
    }
}

/// Two names that differ only in letter case are one file on the default file
/// systems of macOS and Windows. No file exists before the run, so the check
/// cannot compare file identities.
#[test]
fn refuses_two_new_files_that_differ_only_in_letter_case() {
    let dir = tempfile::tempdir().expect("tempdir");
    let fixture = fixture_path(FIXTURE);
    let result = run_fallow_raw_in_dir(
        dir.path(),
        &[
            "dead-code",
            "--root",
            fixture.to_str().expect("utf8 path"),
            "-o",
            "R.json",
            "--json-file",
            "r.json",
        ],
    );

    let written = std::fs::read_dir(dir.path()).expect("read dir").count();
    if matches!(std::env::consts::OS, "macos" | "windows") {
        assert_eq!(result.code, 2, "stderr: {}", result.stderr);
        assert!(
            result.stderr.contains("differ only in letter case"),
            "stderr: {}",
            result.stderr
        );
        assert_eq!(written, 0, "a refused run writes no report");
    } else {
        assert_ne!(result.code, 2, "stderr: {}", result.stderr);
        assert_eq!(written, 2, "a case-sensitive file system holds both");
    }
}

/// The error names the two paths, and a path can hold a character that
/// reorders the text after it.
#[test]
fn a_refused_output_path_shows_its_control_characters() {
    let dir = tempfile::tempdir().expect("tempdir");
    let fixture = fixture_path(FIXTURE);
    let result = run_fallow_raw_in_dir(
        dir.path(),
        &[
            "dead-code",
            "--root",
            fixture.to_str().expect("utf8 path"),
            "-o",
            "r\u{202e}nosj",
            "--json-file",
            "r\u{202e}nosj",
        ],
    );
    assert_eq!(result.code, 2, "stderr: {}", result.stderr);
    assert!(
        result.stderr.contains(r"--output-file r\u{202E}nosj"),
        "stderr: {}",
        result.stderr
    );
    assert!(!result.stderr.contains('\u{202e}'), "{:?}", result.stderr);
}

/// `-` names stdout in many tools. Fallow writes the report to stdout without
/// a flag, and a file with the name `-` is not what the caller asked for.
#[test]
fn a_dash_is_refused_as_an_output_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let fixture = fixture_path(FIXTURE);
    for (flag, expected) in [
        (
            "-o",
            "Output defaults to stdout; omit `--output-file` instead of passing `-`.",
        ),
        (
            "--output-file",
            "Output defaults to stdout; omit `--output-file` instead of passing `-`.",
        ),
        ("--sarif-file", "--sarif-file does not write to stdout"),
        ("--json-file", "--json-file does not write to stdout"),
    ] {
        let result = run_fallow_raw_in_dir(
            dir.path(),
            &[
                "dead-code",
                "--root",
                fixture.to_str().expect("utf8 path"),
                flag,
                "-",
            ],
        );
        assert_eq!(result.code, 2, "{flag} -: stderr: {}", result.stderr);
        assert!(
            result.stderr.contains(expected),
            "{flag} -: stderr: {}",
            result.stderr
        );
        assert!(
            !dir.path().join("-").exists(),
            "{flag} - must not create a file with the name `-`"
        );
    }
}

/// The overlap check covers each save flag, not only the two report flags.
#[test]
fn refuses_one_file_for_a_saved_baseline_and_the_primary_report() {
    let dir = tempfile::tempdir().expect("tempdir");
    let fixture = fixture_path(FIXTURE);
    let result = run_fallow_raw_in_dir(
        dir.path(),
        &[
            "dead-code",
            "--root",
            fixture.to_str().expect("utf8 path"),
            "--save-baseline",
            "out.json",
            "-o",
            "out.json",
        ],
    );

    assert_eq!(result.code, 2, "stderr: {}", result.stderr);
    assert!(
        result.stderr.contains("--save-baseline") && result.stderr.contains("--output-file"),
        "error should name both flags, got: {}",
        result.stderr
    );
}

/// A device takes more than one write, and a `--sarif-file` that the command
/// does not write is no second destination.
#[test]
fn allows_a_device_or_an_unwritten_sarif_file_for_two_flags() {
    let dir = tempfile::tempdir().expect("tempdir");
    let fixture = fixture_path(FIXTURE);
    let fixture = fixture.to_str().expect("utf8 path");
    #[cfg(unix)]
    {
        let result = run_fallow_raw_in_dir(
            dir.path(),
            &[
                "dead-code",
                "--root",
                fixture,
                "-o",
                "/dev/null",
                "--sarif-file",
                "/dev/null",
            ],
        );
        assert!(result.code <= 1, "a device is allowed: {}", result.stderr);
    }
    let result = run_fallow_raw_in_dir(
        dir.path(),
        &[
            "health",
            "--root",
            fixture,
            "-o",
            "out.txt",
            "--sarif-file",
            "out.txt",
        ],
    );
    assert!(
        !result.stderr.contains("name the same file"),
        "health writes no SARIF file, so the pair does not overlap: {}",
        result.stderr
    );
}

#[test]
fn sarif_file_on_a_command_that_writes_no_sarif_file_exits_2() {
    // Only bare `fallow`, `dead-code`, `architecture` and `security` write the
    // SARIF file. Any other command must reject the flag: an exit 0 with no
    // file tells a CI job that the upload input exists when it does not.
    let dir = tempfile::tempdir().expect("tempdir");
    let sarif = dir.path().join("audit.sarif");
    let result = run_fallow(
        "audit",
        FIXTURE,
        &[
            "--base",
            "HEAD",
            "--quiet",
            "--sarif-file",
            sarif.to_str().unwrap(),
        ],
    );

    assert_eq!(
        result.code, 2,
        "audit must reject --sarif-file; stdout: {}; stderr: {}",
        result.stdout, result.stderr
    );
    let error_lines: Vec<&str> = result
        .stderr
        .lines()
        .filter(|line| line.contains("--sarif-file"))
        .collect();
    assert_eq!(
        error_lines.len(),
        1,
        "one error line names the flag; stderr: {}",
        result.stderr
    );
    assert!(
        error_lines[0].contains("`fallow audit`"),
        "the error names the command; stderr: {}",
        result.stderr
    );
    assert!(!sarif.exists(), "no SARIF file is written");
}

#[test]
fn confirmation_is_suppressed_when_a_command_errors_before_rendering() {
    // Dispatch rejects a baseline ref without a growth gate after the sink opens.
    let dir = tempfile::tempdir().expect("tempdir");
    let out = dir.path().join("report.txt");
    let result = run_fallow(
        "health",
        FIXTURE,
        &["--baseline-base", "main", "-o", out.to_str().unwrap()],
    );

    assert_eq!(result.code, 2, "the conflicting flags should exit 2");
    assert!(
        !result.stderr.contains("Report written to"),
        "no confirmation when nothing was rendered to the file, stderr: {}",
        result.stderr
    );
}

#[test]
fn bare_combined_mode_writes_json_to_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let out = dir.path().join("combined.json");
    let bin = fallow_bin();
    let root = fixture_path(FIXTURE);
    let output = Command::new(&bin)
        .arg("--root")
        .arg(&root)
        .arg("--format")
        .arg("json")
        .arg("-o")
        .arg(&out)
        .env("RUST_LOG", "")
        .env("NO_COLOR", "1")
        .output()
        .expect("run fallow");

    assert!(
        output.stdout.is_empty(),
        "combined-mode report goes to the file, not stdout"
    );
    let value: serde_json::Value =
        serde_json::from_str(&read(&out)).expect("combined JSON report should parse");
    assert!(value.is_object());
}

/// A saved JSON report of the fixture, written to `dir/name`.
fn saved_report(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
    let path = dir.join(name);
    let result = run_fallow(
        "dead-code",
        FIXTURE,
        &["--format", "json", "-o", path.to_str().expect("utf8 path")],
    );
    assert!(
        result.code <= 1,
        "saving the report failed: {}",
        result.stderr
    );
    path
}

fn assert_refused_alias(dir: &std::path::Path, from: &str, output_file: &str, saved: &str) {
    let result = run_fallow_raw_in_dir(
        dir,
        &[
            "report",
            "--from",
            from,
            "--format",
            "markdown",
            "--output-file",
            output_file,
        ],
    );

    assert_eq!(result.code, 2, "an aliased destination should exit 2");
    assert!(
        result.stderr.contains("--output-file") && result.stderr.contains("--from"),
        "error should name both flags, got: {}",
        result.stderr
    );
    assert_eq!(
        read(&dir.join("report.json")),
        saved,
        "the saved report must keep its bytes"
    );
}

#[test]
fn report_refuses_an_output_file_that_is_its_from_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let saved = read(&saved_report(dir.path(), "report.json"));

    assert_refused_alias(dir.path(), "report.json", "report.json", &saved);
}

#[test]
fn report_refuses_another_spelling_of_its_from_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir(dir.path().join("sub")).expect("mkdir");
    let saved = read(&saved_report(dir.path(), "report.json"));

    assert_refused_alias(dir.path(), "report.json", "sub/../report.json", &saved);
}

#[test]
fn report_refuses_a_spelling_through_a_missing_folder() {
    let dir = tempfile::tempdir().expect("tempdir");
    let saved = read(&saved_report(dir.path(), "report.json"));

    assert_refused_alias(dir.path(), "report.json", "new/../report.json", &saved);
}

#[cfg(unix)]
#[test]
fn report_refuses_a_link_to_its_from_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let saved = read(&saved_report(dir.path(), "report.json"));
    std::os::unix::fs::symlink("report.json", dir.path().join("link.json")).expect("symlink");

    assert_refused_alias(dir.path(), "report.json", "link.json", &saved);
}

#[cfg(unix)]
#[test]
fn report_refuses_a_hard_link_to_its_from_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let saved = read(&saved_report(dir.path(), "report.json"));
    std::fs::hard_link(dir.path().join("report.json"), dir.path().join("copy.json"))
        .expect("hard link");

    assert_refused_alias(dir.path(), "report.json", "copy.json", &saved);
}

#[cfg(unix)]
#[test]
fn report_refuses_a_spelling_through_a_linked_folder_and_a_missing_folder() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(dir.path().join("d/sub")).expect("mkdir");
    let saved = read(&saved_report(dir.path(), "report.json"));
    std::fs::rename(
        dir.path().join("report.json"),
        dir.path().join("d/report.json"),
    )
    .expect("move report");
    std::fs::write(dir.path().join("report.json"), &saved).expect("decoy");
    std::os::unix::fs::symlink("d/sub", dir.path().join("lk")).expect("symlink");

    let result = run_fallow_raw_in_dir(
        dir.path(),
        &[
            "report",
            "--from",
            "d/report.json",
            "--format",
            "markdown",
            "--output-file",
            "lk/missing/../../report.json",
        ],
    );

    assert_eq!(result.code, 2, "an aliased destination should exit 2");
    assert_eq!(read(&dir.path().join("d/report.json")), saved);
}

#[cfg(unix)]
#[test]
fn report_writes_through_a_linked_folder_to_a_different_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(dir.path().join("d/sub")).expect("mkdir");
    let saved = read(&saved_report(dir.path(), "report.json"));
    std::os::unix::fs::symlink("d/sub", dir.path().join("lk")).expect("symlink");

    let result = run_fallow_raw_in_dir(
        dir.path(),
        &[
            "report",
            "--from",
            "report.json",
            "--format",
            "markdown",
            "--output-file",
            "lk/../report.json",
        ],
    );

    assert!(result.code <= 1, "report should render: {}", result.stderr);
    assert!(!read(&dir.path().join("d/report.json")).is_empty());
    assert_eq!(read(&dir.path().join("report.json")), saved);
}

#[test]
fn report_from_a_saved_file_writes_a_separate_output_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let saved = read(&saved_report(dir.path(), "report.json"));

    let result = run_fallow_raw_in_dir(
        dir.path(),
        &[
            "report",
            "--from",
            "report.json",
            "--format",
            "markdown",
            "--output-file",
            "report.md",
        ],
    );

    assert!(result.code <= 1, "report should render: {}", result.stderr);
    assert!(!read(&dir.path().join("report.md")).is_empty());
    assert_eq!(read(&dir.path().join("report.json")), saved);
}

/// `viz --out` through a project folder that is a symlink to a place outside
/// the project is refused, and no map is written there.
#[cfg(all(unix, feature = "viz"))]
#[test]
fn viz_out_through_a_project_link_is_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("project");
    let elsewhere = dir.path().join("elsewhere");
    std::fs::create_dir_all(root.join("src")).expect("src");
    std::fs::create_dir_all(&elsewhere).expect("elsewhere");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"viz-link","main":"src/index.ts"}"#,
    )
    .expect("package.json");
    std::fs::write(root.join("src/index.ts"), "export const a = 1;\n").expect("index");
    std::os::unix::fs::symlink(&elsewhere, root.join("maps")).expect("link");

    let result = run_fallow_raw_in_dir(
        &root,
        &["viz", "--out", "maps/map.html", "--no-open", "--quiet"],
    );
    assert_eq!(result.code, 2, "stderr: {}", result.stderr);
    assert!(result.stderr.contains("--out"), "stderr: {}", result.stderr);
    assert!(!elsewhere.join("map.html").exists());

    let inside = run_fallow_raw_in_dir(
        &root,
        &["viz", "--out", "reports/map.html", "--no-open", "--quiet"],
    );
    assert_eq!(inside.code, 0, "stderr: {}", inside.stderr);
    assert!(root.join("reports/map.html").is_file());
}

/// The report file is opened before the analysis reads its inputs, so an
/// output file that is also the baseline would erase the baseline.
#[test]
fn an_input_of_the_run_is_refused_as_the_output_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let baseline = dir.path().join("baseline.json");
    let saved = run_fallow(
        "dead-code",
        FIXTURE,
        &["--save-baseline", baseline.to_str().unwrap(), "--quiet"],
    );
    assert!(saved.code <= 1, "{}", saved.stderr);
    let before = read(&baseline);

    let result = run_fallow(
        "dead-code",
        FIXTURE,
        &[
            "--baseline",
            baseline.to_str().unwrap(),
            "-o",
            baseline.to_str().unwrap(),
        ],
    );
    assert_eq!(result.code, 2, "stderr: {}", result.stderr);
    assert!(
        result.stderr.contains("is the same file as --baseline"),
        "{}",
        result.stderr
    );
    assert_eq!(read(&baseline), before, "the baseline stays intact");
}

/// A runtime coverage capture is an input too: the report file must not
/// erase it, and must not land in a capture folder, where the command would
/// read the report as one more capture.
#[test]
#[cfg(feature = "coverage")]
fn a_runtime_coverage_capture_is_refused_as_the_output_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let captures = dir.path().join("captures");
    std::fs::create_dir(&captures).expect("captures dir");
    let capture = captures.join("coverage.json");
    std::fs::write(&capture, r#"{"result":[]}"#).expect("write capture");
    let root = fixture_path(FIXTURE);
    let root = root.to_str().unwrap();
    let capture_arg = capture.to_str().unwrap();
    let inside = captures.join("report.json");
    let cases: [(&[&str], &str, &str); 3] = [
        (
            &["coverage", "analyze"],
            capture_arg,
            "is the same file as --runtime-coverage",
        ),
        (
            &["health"],
            capture_arg,
            "is the same file as --runtime-coverage",
        ),
        (
            &["coverage", "analyze"],
            inside.to_str().unwrap(),
            "is inside the folder of --runtime-coverage",
        ),
    ];
    for (command, output, expected) in cases {
        let input = if output == capture_arg {
            capture_arg
        } else {
            captures.to_str().unwrap()
        };
        let mut args = command.to_vec();
        args.extend(["--root", root, "--runtime-coverage", input, "-o", output]);
        let result = run_fallow_raw(&args);
        assert_eq!(result.code, 2, "{args:?} stderr: {}", result.stderr);
        assert!(
            result.stderr.contains(expected),
            "{args:?}: {}",
            result.stderr
        );
        assert_eq!(
            read(&capture),
            r#"{"result":[]}"#,
            "{args:?}: capture intact"
        );
        assert!(
            !inside.exists(),
            "{args:?}: no report in the capture folder"
        );
    }
}

/// `--flag-state` is an input of `fallow flags --retirement`, and
/// `--save-regression-baseline` is a second write destination. Neither may
/// share a file with `--output-file`.
#[test]
fn flags_refuses_output_file_aliasing_flag_state_or_regression_baseline() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = fixture_path("flags-retirement");
    let root = root.to_str().expect("utf8 path");

    let state = dir.path().join("vendor.json");
    let original = r#"{"source":"launchdarkly","flags":{}}"#;
    std::fs::write(&state, original).expect("write flag state");
    let state_arg = state.to_str().expect("utf8 path");

    let alias = run_fallow_raw(&[
        "flags",
        "--root",
        root,
        "--retirement",
        "--flag-age",
        "off",
        "--flag-state",
        state_arg,
        "--format",
        "json",
        "-o",
        state_arg,
    ]);
    assert_eq!(alias.code, 2, "stderr: {}", alias.stderr);
    assert!(
        alias.stdout.contains("is the same file as --flag-state")
            || alias.stderr.contains("is the same file as --flag-state"),
        "expected alias error, stdout: {}, stderr: {}",
        alias.stdout,
        alias.stderr
    );
    assert_eq!(read(&state), original, "--flag-state file must stay intact");

    let overlap_path = dir.path().join("both.json");
    let overlap_arg = overlap_path.to_str().expect("utf8 path");
    let overlap = run_fallow_raw(&[
        "flags",
        "--root",
        root,
        "--retirement",
        "--flag-age",
        "off",
        "--save-regression-baseline",
        overlap_arg,
        "--format",
        "json",
        "-o",
        overlap_arg,
    ]);
    assert_eq!(overlap.code, 2, "stderr: {}", overlap.stderr);
    assert!(
        overlap.stdout.contains("name the same file")
            || overlap.stderr.contains("name the same file"),
        "expected overlap error, stdout: {}, stderr: {}",
        overlap.stdout,
        overlap.stderr
    );
    assert!(
        !overlap_path.exists(),
        "overlapping targets must not create the file"
    );
}
