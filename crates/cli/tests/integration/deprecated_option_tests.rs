//! The stderr warning of a deprecated option.
//!
//! The `fallow dead-code` options for the architecture issue types are
//! deprecated. They still select the findings, and each one prints one
//! warning that names the replacement. `--quiet` removes the warning.

use std::path::Path;

use crate::common::{CommandOutput, run_fallow_in_root};

/// A project with one import cycle between two files.
fn cycle_project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let write = |rel: &str, body: &str| {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
        std::fs::write(path, body).expect("write file");
    };
    write(
        "package.json",
        r#"{ "name": "cycle-project", "private": true, "main": "src/index.ts" }"#,
    );
    write(
        "src/index.ts",
        "import { a } from './a';\nconsole.log(a);\n",
    );
    write(
        "src/a.ts",
        "import { b } from './b';\nexport const a = b + 1;\n",
    );
    write(
        "src/b.ts",
        "import { a } from './a';\nexport const b = 1;\nexport const c = () => a;\n",
    );
    dir
}

fn run(command: &str, root: &Path, args: &[&str]) -> CommandOutput {
    let mut full = vec!["--no-cache", "--format", "json"];
    full.extend_from_slice(args);
    run_fallow_in_root(command, root, &full)
}

const CIRCULAR_WARNING: &str = "warning: `fallow dead-code --circular-deps` is deprecated and will be removed in the next major; use `fallow architecture --cycles`.";

#[test]
fn a_deprecated_option_prints_one_warning_and_still_selects_its_findings() {
    let dir = cycle_project();
    let output = run("dead-code", dir.path(), &["--circular-deps"]);
    assert_eq!(
        output.stderr.matches(CIRCULAR_WARNING).count(),
        1,
        "stderr: {}",
        output.stderr
    );
    let json: serde_json::Value = serde_json::from_str(&output.stdout).expect("json stdout");
    assert!(
        json["circular_dependencies"]
            .as_array()
            .is_some_and(|cycles| !cycles.is_empty()),
        "{}",
        output.stdout
    );
}

#[test]
fn legacy_config_and_output_alias_warn_once_without_changing_json() {
    let dir = cycle_project();
    std::fs::write(dir.path().join(".fallowrc.json"), r#"{
        "workspaces": {"packages":[]},
        "duplicates": {"mode":"weak","ignoredClones":["dup:0123456789abcdef-1:2"]},
        "audit": {"healthBaseline":"health.json","deadCodeBaseline":"dead.json","dupesBaseline":"dupes.json"},
        "regression": {"baseline":{}}
    }"#).unwrap();
    let invoke = |quiet| {
        let mut cmd = crate::common::fallow_command();
        cmd.env_remove("RUST_LOG")
            .arg("--root")
            .arg(dir.path())
            .args([
                "--output=json",
                "--no-baseline",
                "--no-cache",
                "--only",
                "dupes,check,health",
            ]);
        if quiet {
            cmd.arg("--quiet");
        }
        crate::common::execute_command(cmd)
    };
    let normal = invoke(false);
    let quiet = invoke(true);
    for marker in [
        "--output is deprecated",
        "check in --only is deprecated",
        "workspaces.packages",
        "duplicates.mode",
        "duplicates.ignoredClones",
        "audit.healthBaseline",
        "audit.deadCodeBaseline",
        "audit.dupesBaseline",
        "regression.baseline",
    ] {
        assert_eq!(
            normal.stderr.matches(marker).count(),
            1,
            "{}",
            normal.stderr
        );
        assert!(!quiet.stderr.contains(marker), "{}", quiet.stderr);
    }
    for result in [normal, quiet] {
        let json: serde_json::Value = serde_json::from_str(&result.stdout).expect("json stdout");
        assert_eq!(json["kind"], "combined");
        assert_eq!(
            json["check"]["circular_dependencies"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }
}

#[test]
fn unread_option_notices_follow_the_command_mode_and_respect_quiet() {
    let dir = cycle_project();
    let invoke = |line: &str| {
        let mut cmd = crate::common::fallow_command();
        cmd.arg("--root")
            .arg(dir.path())
            .args(["--no-cache", "--format", "json"])
            .args(line.split_ascii_whitespace());
        crate::common::execute_command(cmd).stderr
    };
    for (line, option, command) in [
        ("--workspace app config", "--workspace", "config"),
        (
            "config show --resolved --explain",
            "--explain",
            "config show --resolved",
        ),
        (
            "--explain audit --decisions --base HEAD",
            "--explain",
            "audit --decisions",
        ),
        (
            "config rule-pack list --production",
            "--production",
            "config rule-pack list",
        ),
        (
            "security survivors --candidates f --verdicts g --workspace app",
            "--workspace",
            "security survivors",
        ),
        (
            "trace --dependency dep --explain",
            "--explain",
            "trace --dependency",
        ),
        ("--base=HEAD list --files", "--base", "list"),
        (
            "project info --workspace app",
            "--workspace",
            "project info",
        ),
        ("--type-aware security", "--type-aware", "security"),
        ("dupes --no-type-aware", "--no-type-aware", "dupes"),
        (
            "audit --walkthrough --explain",
            "--explain",
            "audit --walkthrough",
        ),
        (
            "dead-code --trace-file src/a.ts --workspace app",
            "--workspace",
            "dead-code --trace-file",
        ),
    ] {
        let stderr = invoke(line);
        let expected =
            format!("warning: {option} has no effect on fallow {command}. Version 4 rejects it.");
        assert_eq!(
            stderr.lines().filter(|&line| line == expected).count(),
            1,
            "{line}: {stderr}"
        );
    }
    for line in [
        "config --resolved --production",
        "config cache status --production",
        "audit --base HEAD --explain",
        "list --entry-weight --base HEAD",
        "list --affected-tests --base HEAD --workspace app",
        "inspect --symbol src/a.ts:a --no-type-aware",
        "dead-code --baseline b.json",
        "security --type-aware --quiet",
        "dupes --ci --no-type-aware",
        "audit --ci --base HEAD --no-package-baselines",
    ] {
        let stderr = invoke(line);
        assert!(
            !stderr.contains("Version 4 rejects it."),
            "{line}: {stderr}"
        );
    }
    check_closure_notices(invoke);
}

fn check_closure_notices(invoke: impl Fn(&str) -> String) {
    let stderr = invoke(
        "dead-code --impact-closure src/a.ts --ci --type-aware --baseline b.json --fail-on-baseline-growth",
    );
    assert!(!stderr.contains("Version 4 rejects it."), "{stderr}");
    assert!(!stderr.contains("Version 4 rejects --baseline"), "{stderr}");
    assert!(!stderr.contains("separate `fallow dead-code`"), "{stderr}");
    assert!(
        stderr.contains("Version 4 rejects --ci on fallow dead-code --impact-closure"),
        "{stderr}"
    );
    assert!(stderr.contains("--quiet"), "{stderr}");
    let stderr = invoke(
        "dead-code --impact-closure src/a.ts --baseline b.json --baseline-base HEAD --fail-on-baseline-growth",
    );
    for flag in ["--baseline", "--baseline-base", "--fail-on-baseline-growth"] {
        assert!(
            stderr.contains(&format!(
                "warning: Version 4 rejects {flag} on fallow dead-code --impact-closure."
            )),
            "{stderr}"
        );
    }
    assert!(
        stderr.contains("separate `fallow dead-code` command"),
        "{stderr}"
    );
}
