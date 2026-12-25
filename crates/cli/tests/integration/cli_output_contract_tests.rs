//! The stdout contract of the commands that do not run an analysis: a closed
//! reader, an unsupported format, and one JSON document per run.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use std::path::Path;
use std::process::Command;

use crate::common::{CommandOutput, commit_all, execute_command, fallow_command, git, parse_json};
use tempfile::TempDir;

const UNSUPPORTED_FORMATS: &[&str] = &[
    "sarif",
    "compact",
    "markdown",
    "codeclimate",
    "badge",
    "github-annotations",
    "review-github",
];

/// A Git project with one unused export, one rule pack and one suppression.
/// The branch adds a dependency, so the audit has a decision to report.
fn project() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"contract","version":"1.0.0","main":"src/index.ts"}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("pack.jsonc"),
        r#"{"version":1,"name":"team","rules":[{"id":"no-eval","kind":"banned-call","callees":["eval"],"message":"Do not use eval."}]}"#,
    )
    .unwrap();
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"rulePacks":["pack.jsonc"]}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src/index.ts"),
        "import { used } from './lib';\nconsole.log(used);\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src/lib.ts"),
        "export const used = 1;\nexport const unused = 2;\n// fallow-ignore-next-line unused-export\nexport const kept = 3;\n",
    )
    .unwrap();
    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"contract","version":"1.0.0","main":"src/index.ts","dependencies":{"left-pad":"1.3.0"}}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src/index.ts"),
        "import pad from 'left-pad';\nimport { used } from './lib';\nconsole.log(pad(String(used), 2));\n",
    )
    .unwrap();
    dir
}

/// A command with an empty home, so that no user config changes the output.
fn command(root: &Path, args: &[&str]) -> Command {
    let mut cmd = fallow_command();
    let home = root.join(".git/test-home");
    cmd.current_dir(root)
        .env_remove("FALLOW_FORMAT")
        .env_remove("FALLOW_QUIET")
        .env_remove("FALLOW_TELEMETRY")
        .env("FALLOW_TELEMETRY_DISABLED", "1")
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("APPDATA", home.join("AppData"))
        .args(args);
    cmd
}

fn run(root: &Path, args: &[&str]) -> CommandOutput {
    execute_command(command(root, args))
}

fn run_with_format_env(root: &Path, args: &[&str], format: &str) -> CommandOutput {
    let mut cmd = command(root, args);
    cmd.env("FALLOW_FORMAT", format);
    execute_command(cmd)
}

/// Every write to a pipe without a reader fails, and Rust turns that error
/// into a panic with exit code 101 when a command uses `println!`.
#[cfg(unix)]
#[test]
fn commands_keep_their_exit_code_when_the_stdout_reader_is_closed() {
    let dir = project();
    let cases: &[(&[&str], i32)] = &[
        (&["explain", "unused-export"], 0),
        (&["explain", "unused-export", "--format", "markdown"], 0),
        (&["explain", "security-sinks"], 0),
        (&["setup", "recommend"], 0),
        (&["setup", "recommend", "--format", "json"], 0),
        (&["setup", "hooks", "status"], 0),
        (&["config", "plugins"], 0),
        (&["config", "plugins", "--format", "json"], 0),
        (&["config", "cache", "status"], 0),
        (&["config", "cache", "clear", "--dry-run", "--root", "."], 0),
        (&["config", "cache", "prune", "--dry-run"], 0),
        (&["config", "rule-pack", "list"], 0),
        (&["config", "rule-pack", "test", "pack.jsonc"], 0),
        (&["config", "rule-pack", "init", "extra"], 0),
        (&["config", "show", "--path"], 0),
        (&["project", "impact"], 0),
        (&["project", "impact", "--format", "json"], 0),
        (&["project", "impact", "--all"], 0),
        (&["project", "impact", "enable"], 0),
        (&["project", "impact", "default", "off"], 0),
        (&["project", "suppressions"], 0),
        (&["similar-code", "--help"], 0),
        (&["audit", "--base", "HEAD", "--decisions"], 0),
        (&["--version", "--format", "json"], 0),
    ];
    let mut failures = Vec::new();
    for (args, expected) in cases {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let output = command(dir.path(), args).stdout(writer).output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        if output.status.code() != Some(*expected) || stderr.contains("panicked") {
            failures.push(format!("{args:?}: {} {stderr}", output.status));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn commands_without_a_format_renderer_reject_the_format() {
    let dir = project();
    for (args, name) in [
        (&["fix", "--dry-run"][..], "fix"),
        (
            &["audit", "--base", "HEAD", "--decisions"],
            "audit --decisions",
        ),
        (&["config", "plugins"], "config plugins"),
        (&["setup", "recommend"], "setup recommend"),
        (&["config", "rule-pack", "list"], "config rule-pack list"),
    ] {
        for format in UNSUPPORTED_FORMATS {
            let flag = run(dir.path(), &[args, &["--format", format]].concat());
            let env = run_with_format_env(dir.path(), args, format);
            for output in [flag, env] {
                assert_eq!(output.code, 2, "{name} {format}: {}", output.stdout);
                assert_eq!(output.stdout, "", "{name} {format}");
                assert!(
                    output
                        .stderr
                        .contains(&format!("`fallow {name}` supports only `--format human`")),
                    "{name} {format}: {}",
                    output.stderr
                );
            }
        }
        for format in ["human", "json"] {
            let output = run(dir.path(), &[args, &["--format", format]].concat());
            assert_eq!(output.code, 0, "{name} {format}: {}", output.stderr);
        }
    }
}

#[test]
fn fix_keeps_the_github_job_summary() {
    let dir = project();
    let output = run(
        dir.path(),
        &["fix", "--dry-run", "--format", "github-summary"],
    );
    assert_eq!(output.code, 0, "{}", output.stderr);
    assert!(!output.stdout.is_empty());
}

#[test]
fn human_decisions_are_the_report_on_stdout_and_in_the_output_file() {
    let dir = project();
    let args = ["audit", "--base", "HEAD", "--decisions"];
    let printed = run(dir.path(), &args);
    assert_eq!(printed.code, 0, "{}", printed.stderr);
    assert!(printed.stdout.contains("left-pad"), "{}", printed.stdout);
    assert!(!printed.stderr.contains("left-pad"), "{}", printed.stderr);

    let quiet = run(dir.path(), &[&args[..], &["--quiet"]].concat());
    assert_eq!(quiet.stdout, printed.stdout);

    let saved = run(dir.path(), &[&args[..], &["-o", "out.txt"]].concat());
    assert_eq!(saved.code, 0, "{}", saved.stderr);
    assert_eq!(saved.stdout, "");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("out.txt")).unwrap(),
        printed.stdout
    );
}

#[test]
fn an_unknown_format_in_the_environment_exits_2() {
    let dir = project();
    for args in [&["dead-code"][..], &["project", "info"], &["doctor"], &[]] {
        let output = run_with_format_env(dir.path(), args, "bogus");
        assert_eq!(output.code, 2, "{args:?}: {}", output.stdout);
        assert_eq!(output.stdout, "", "{args:?}");
        for text in ["FALLOW_FORMAT", "bogus", "human", "json", "github-summary"] {
            assert!(
                output.stderr.contains(text),
                "{args:?} {text}: {}",
                output.stderr
            );
        }
    }

    let empty = run_with_format_env(dir.path(), &["project", "info"], "");
    assert_eq!(empty.code, 0, "{}", empty.stderr);
    let flag = run_with_format_env(
        dir.path(),
        &["project", "info", "--format", "json"],
        "bogus",
    );
    assert_eq!(flag.code, 0, "{}", flag.stderr);
    parse_json(&flag);
    let gate = run_with_format_env(dir.path(), &["hooks", "gate-runtime", "probe"], "bogus");
    assert_eq!(gate.code, 0, "{}", gate.stderr);
    let help = run_with_format_env(dir.path(), &["--help"], "bogus");
    assert_eq!(help.code, 0, "{}", help.stderr);
}

#[test]
fn a_bare_nested_command_group_prints_one_json_error() {
    let dir = project();
    for args in [
        &["config", "cache"][..],
        &["config", "baselines"],
        &["config", "rule-pack"],
        &["setup", "agent"],
        &["setup", "hooks"],
        &["setup", "type-aware"],
    ] {
        let flag = run(dir.path(), &[args, &["--format", "json"]].concat());
        let env = run_with_format_env(dir.path(), args, "json");
        for output in [flag, env] {
            assert_eq!(output.code, 2, "{args:?}");
            assert_eq!(output.stderr, "", "{args:?}");
            let error = parse_json(&output);
            assert_eq!(error["error"], true, "{args:?}: {error}");
            assert_eq!(error["exit_code"], 2, "{args:?}: {error}");
            assert_eq!(error["code"], "FALLOW_INVALID_CLI_ARGUMENTS", "{args:?}");
        }
        let human = run(dir.path(), args);
        assert_eq!(human.code, 2, "{args:?}");
        assert_eq!(human.stdout, "", "{args:?}");
        assert!(human.stderr.contains("Usage"), "{args:?}: {}", human.stderr);
    }
}

#[test]
fn version_and_help_print_a_json_success_document() {
    let dir = project();
    for (args, kind, text) in [
        (&["--version"][..], "version", env!("CARGO_PKG_VERSION")),
        (&["--help"], "help", "Usage"),
        (&["dead-code", "--help"], "help", "Usage"),
        (&["help", "config", "cache"], "help", "Usage"),
        (&["similar-code", "--help"], "help", "similar-code"),
        (&["security", "survivors", "--help"], "help", "survivors"),
    ] {
        let output = run_with_format_env(dir.path(), args, "json");
        assert_eq!(output.code, 0, "{args:?}: {}", output.stderr);
        let document = parse_json(&output);
        assert_eq!(document["kind"], kind, "{args:?}: {document}");
        assert_eq!(document["exit_code"], 0, "{args:?}: {document}");
        assert!(document.get("error").is_none(), "{args:?}: {document}");
        assert!(
            document["message"].as_str().unwrap().contains(text),
            "{args:?}: {document}"
        );
    }
}

/// Clap does not return matches for help, a version or a parse error, so the
/// CLI reads the format from the raw arguments.
#[test]
fn short_format_forms_select_json_without_clap_matches() {
    let dir = project();
    for (args, code, field, value) in [
        (&["-qfjson", "config", "cache"][..], 2, "error", "true"),
        (&["config", "cache", "-f=json"], 2, "error", "true"),
        (&["config", "cache", "-qf", "json"], 2, "error", "true"),
        (&["-qfjson", "--version"], 0, "kind", "\"version\""),
        (&["--version", "-fjson"], 0, "kind", "\"version\""),
        (&["--help", "-f=json"], 0, "kind", "\"help\""),
        (&["dead-code", "--help", "-qf=json"], 0, "kind", "\"help\""),
    ] {
        let output = run(dir.path(), args);
        assert_eq!(output.code, code, "{args:?}: {}", output.stderr);
        let document = parse_json(&output);
        assert_eq!(document[field].to_string(), value, "{args:?}: {document}");
    }
}

#[test]
fn hooks_status_names_its_kind_and_exit_code() {
    let dir = project();
    let output = run(
        dir.path(),
        &["setup", "hooks", "status", "--format", "json"],
    );
    let report = parse_json(&output);
    assert_eq!(report["kind"], "hooks-status", "{report}");
    assert_eq!(report["exit_code"], 0, "{report}");
    assert!(report["hooks"]["git"].is_object(), "{report}");
}

/// `setup type-aware setup` runs this command after an install and reads
/// `available`. A path that the host rejects makes each install exit 3.
#[cfg(feature = "connect")]
#[test]
fn the_host_runs_the_status_command_of_the_companion_install() {
    let dir = project();
    let options = ["--format", "json", "--quiet", "--root", "."];
    let args = [&fallow_connect::HOST_STATUS_COMMAND[..], &options].concat();
    let output = run(dir.path(), &args);
    assert_eq!(output.code, 0, "{}", output.stderr);
    let report = parse_json(&output);
    assert!(report["available"].is_boolean(), "{report}");
}

#[cfg(feature = "connect")]
#[test]
fn connect_reports_name_their_kind_and_exit_code() {
    let dir = project();
    for (args, kind, section) in [
        (
            &["telemetry", "status"][..],
            "telemetry-status",
            "telemetry",
        ),
        (&["telemetry", "inspect"], "telemetry-inspect", "telemetry"),
        (
            &["telemetry", "inspect", "--example"],
            "telemetry-inspect-example",
            "example",
        ),
        (&["feedback", "hello"], "feedback", "feedback"),
    ] {
        let output = run(dir.path(), &[args, &["--format", "json"]].concat());
        assert_eq!(output.code, 0, "{args:?}: {}", output.stderr);
        let report = parse_json(&output);
        assert_eq!(report["kind"], kind, "{args:?}: {report}");
        assert_eq!(report["exit_code"], 0, "{args:?}: {report}");
        assert!(report[section].is_object(), "{args:?}: {report}");
    }
}
