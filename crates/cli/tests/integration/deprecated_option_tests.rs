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
