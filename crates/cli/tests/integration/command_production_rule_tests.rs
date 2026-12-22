//! Production precedence on commands that use the dead-code analysis scope.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

use std::path::Path;
use std::process::Command;

use crate::common::{CommandOutput, fallow_bin, git, scrub_analysis_env};

const TEST_FILE: &str = "src/util.test.ts";

fn project(config: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"production-rule","main":"src/index.ts","dependencies":{"lodash":"1"},"devDependencies":{"vitest":"4.1.0"}}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("src/index.ts"),
        "import { used } from './util';\nconsole.log(used());\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src/util.ts"),
        "export function used() { return 1; }\nexport function testOnly() { return 2; }\n",
    )
    .unwrap();
    std::fs::write(
        root.join(TEST_FILE),
        "import { testOnly } from './util';\n\
         import { map } from 'lodash';\n\
         export function fixture(x: string) { return map([testOnly(), x]); }\n",
    )
    .unwrap();
    std::fs::write(root.join(".fallowrc.json"), config).unwrap();
    git(root, &["init", "-q"]);
    dir
}

fn command(root: &Path) -> Command {
    let mut cmd = crate::common::fallow_command();
    cmd.current_dir(root).arg("--root").arg(root);
    cmd.env_remove("FALLOW_PRODUCTION");
    for name in [
        "FALLOW_PRODUCTION_DEAD_CODE",
        "FALLOW_PRODUCTION_HEALTH",
        "FALLOW_PRODUCTION_DUPLICATION",
        "FALLOW_FORMAT",
        "FALLOW_QUIET",
    ] {
        cmd.env_remove(name);
    }
    cmd
}

fn run(root: &Path, args: &[&str]) -> CommandOutput {
    let output = command(root)
        .env("FALLOW_PRODUCTION", "false")
        .args(args)
        .args(["--format", "json", "--quiet"])
        .output()
        .expect("run fallow");
    CommandOutput::from_process(output)
}

fn json(output: &CommandOutput) -> serde_json::Value {
    serde_json::from_str(&output.stdout)
        .unwrap_or_else(|err| panic!("json output: {err}\n{}\n{}", output.stdout, output.stderr))
}

fn production_project() -> tempfile::TempDir {
    project(r#"{"production": true}"#)
}

/// Exercise both values of each input, including an omitted flag or variable.
/// Keep the rest of the fixture config intact, including runner selection.
pub fn production_cases(root: &Path, mut check: impl FnMut(Command, bool)) {
    let path = root.join(".fallowrc.json");
    let mut config: serde_json::Value = if path.exists() {
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap()
    } else {
        serde_json::json!({})
    };
    for configured in [false, true] {
        config["production"] = configured.into();
        std::fs::write(&path, config.to_string()).unwrap();
        for variable in [None, Some(false), Some(true)] {
            for option in [None, Some(false), Some(true)] {
                let cmd = production_command(root, variable, option);
                check(cmd, option.or(variable).unwrap_or(configured));
            }
        }
    }
}

fn production_command(root: &Path, variable: Option<bool>, option: Option<bool>) -> Command {
    let mut cmd = command(root);
    if let Some(on) = variable {
        cmd.env("FALLOW_PRODUCTION", if on { "1" } else { "0" });
    }
    if let Some(on) = option {
        cmd.arg(if on {
            "--production"
        } else {
            "--no-production"
        });
    }
    cmd
}

fn report(mut cmd: Command, args: &[&str]) -> serde_json::Value {
    cmd.args(args).args(["--format", "json", "--quiet"]);
    let output = crate::common::execute_command(cmd);
    assert_eq!(output.code, 0, "{} {}", output.stdout, output.stderr);
    json(&output)
}

#[test]
fn trace_production_precedence() {
    let dir = project("{}");
    let root = dir.path();
    // Both endpoints survive production mode. Only the intermediate test disappears.
    std::fs::write(root.join("src/bridge.ts"), "import './util.test';\n").unwrap();
    std::fs::write(
        root.join("stack.txt"),
        format!("Error: x\n    at fixture ({TEST_FILE}:3:40)\n"),
    )
    .unwrap();
    production_cases(root, |cmd, production| {
        let trace = report(cmd, &["trace", "--path", "src/bridge.ts", "src/util.ts"]);
        assert_eq!(trace["reachable"], !production, "{trace}");
    });
    production_cases(root, |cmd, production| {
        let trace = report(cmd, &["trace", "src/util.ts:testOnly", "--callers"]);
        let callers = trace["callers"].as_array().expect("callers");
        assert_eq!(
            callers.iter().any(|caller| caller["file"] == TEST_FILE),
            !production,
            "{trace}"
        );
    });
    production_cases(root, |cmd, production| {
        let trace = report(cmd, &["trace", "error", "stack.txt"]);
        let origin = if production {
            "out_of_corpus"
        } else {
            "in_project"
        };
        assert_eq!(trace["frames"][0]["origin"], origin, "{trace}");
    });
}

#[test]
fn rule_pack_test_production_precedence() {
    let dir = project("{}");
    std::fs::write(dir.path().join("pack.json"), r#"{"version":1,"name":"team","rules":[{"id":"no-import","kind":"banned-import","specifiers":["lodash"]}]}"#).unwrap();
    production_cases(dir.path(), |cmd, production| {
        let result = report(cmd, &["config", "rule-pack", "test", "pack.json"]);
        assert_eq!(
            result["rules"][0]["findings"],
            usize::from(!production),
            "{result}"
        );
    });
}

#[test]
fn mutation_plan_production_precedence() {
    let dir = project("{}");
    std::fs::write(
        dir.path().join("src/util.ts"),
        "export const used = () => 1;\nexport const testOnly = (x: number) => x + 1;\n",
    )
    .unwrap();
    production_cases(dir.path(), |cmd, production| {
        let plan = report(cmd, &["mutation", "--plan", "--all"]);
        let mutants = plan["mutants"].as_array().expect("mutants");
        assert_eq!(
            mutants
                .iter()
                .any(|m| m["function"] == "testOnly" && m["disposition"] == "planned"),
            !production,
            "{plan}"
        );
    });
}

#[cfg(feature = "coverage")]
#[test]
fn coverage_upload_production_precedence() {
    let dir = project("{}");
    for (upload, entry, included_in_production) in [
        ("upload-inventory", "fixture", false),
        ("upload-static-findings", "testOnly", true),
    ] {
        production_cases(dir.path(), |mut cmd, production| {
            cmd.args([
                "coverage",
                upload,
                "--dry-run",
                "--allow-dirty",
                "--project-id",
                "acme/app",
                "--git-sha",
                "0123456789abcdef0123456789abcdef01234567",
            ]);
            let output = crate::common::execute_command(cmd);
            assert_eq!(output.code, 0, "{} {}", output.stdout, output.stderr);
            assert_eq!(
                output.stdout.split_whitespace().any(|word| word == entry),
                production == included_in_production,
                "{upload}: {}",
                output.stdout
            );
        });
    }
}

#[test]
fn trace_dependency_production_rule_is_unchanged() {
    let dir = production_project();
    let output = run(dir.path(), &["trace", "--dependency", "lodash"]);
    assert_eq!(output.code, 0, "{}\n{}", output.stdout, output.stderr);
    assert_eq!(
        json(&output)["imported_by"],
        serde_json::json!([TEST_FILE]),
        "the off variable wins over the config"
    );
}

#[test]
fn inspect_production_rule_is_unchanged() {
    let dir = production_project();
    let output = run(dir.path(), &["inspect", "--file", TEST_FILE]);
    assert_eq!(output.code, 0, "{}\n{}", output.stdout, output.stderr);
    assert_eq!(
        json(&output)["evidence"]["complexity"]["data"]["summary"]["files_analyzed"],
        3,
        "the child processes read the off variable"
    );
}

#[test]
fn baselines_prune_production_rule_is_unchanged() {
    let dir = production_project();
    let root = dir.path();
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"production": true, "baselines": {"dead_code": "baseline.json"}}"#,
    )
    .unwrap();
    // The save runs without the variable, so the baseline has the production
    // scope of the config.
    let mut save = Command::new(fallow_bin());
    scrub_analysis_env(&mut save);
    let status = save
        .current_dir(root)
        .env_remove("FALLOW_PRODUCTION")
        .args(["dead-code", "--save-baseline", "baseline.json", "--quiet"])
        .arg("--root")
        .arg(root)
        .output()
        .expect("save the baseline");
    assert!(root.join("baseline.json").exists(), "{status:?}");
    let output = run(root, &["config", "baselines", "prune", "--check"]);
    let files = json(&output)["files"].clone();
    assert_eq!(
        files[0]["reason_code"], "scope-mismatch",
        "the off variable wins over the config: {files}"
    );
}

#[test]
fn security_production_flag_still_exits_2() {
    let dir = production_project();
    for flag in ["--production", "--no-production"] {
        let output = run(dir.path(), &["security", flag]);
        assert_eq!(
            output.code, 2,
            "{flag}: {}\n{}",
            output.stdout, output.stderr
        );
    }
}

#[test]
fn doctor_relative_config_joins_root() {
    let dir = tempfile::tempdir().expect("tempdir");
    let sub = dir.path().join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(sub.join("package.json"), "{}").unwrap();
    std::fs::write(sub.join("x.json"), r#"{"rules":{"unused-file":"off"}}"#).unwrap();
    let mut cmd = Command::new(fallow_bin());
    scrub_analysis_env(&mut cmd);
    let output = cmd
        .current_dir(dir.path())
        .args([
            "doctor", "--root", "sub", "--config", "x.json", "--format", "json", "--quiet",
        ])
        .output()
        .expect("run fallow");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let report: serde_json::Value = serde_json::from_str(&stdout).expect("doctor json");
    let config = report["checks"]
        .as_array()
        .expect("checks")
        .iter()
        .find(|check| check["id"] == "config")
        .expect("config check")
        .clone();
    assert_eq!(config["status"], "pass", "{config}");
    assert_eq!(config["message"], "Configuration resolved from x.json.");
}

#[test]
fn doctor_broken_config_is_a_fail_check() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("package.json"), "{}").unwrap();
    std::fs::write(dir.path().join("x.json"), r#"{"rules":"#).unwrap();
    let mut cmd = Command::new(fallow_bin());
    scrub_analysis_env(&mut cmd);
    let output = cmd
        .args([
            "doctor", "--config", "x.json", "--format", "json", "--quiet", "--root",
        ])
        .arg(dir.path())
        .output()
        .expect("run fallow");
    assert_eq!(output.status.code(), Some(2));
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).expect("doctor json");
    assert_eq!(report["status"], "fail");
    let config = report["checks"]
        .as_array()
        .expect("checks")
        .iter()
        .find(|check| check["id"] == "config")
        .expect("config check")
        .clone();
    assert_eq!(config["status"], "fail", "{config}");
    assert_eq!(
        config["message"],
        "Fallow configuration could not be resolved."
    );
}

/// `--production` turns the dev and optional dependency rules off after the
/// config loads. A saved report must give these rules the level of the run.
#[test]
fn a_saved_production_report_keeps_the_sarif_rule_levels_of_the_run() {
    let project = project("{}");
    let root = project.path();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    std::fs::write(root.join("src/extra.ts"), "export const extra = 1;\n").unwrap();
    let saved_dir = tempfile::tempdir().expect("tempdir");
    let saved = saved_dir.path().join("report.json");
    let sarif = |args: &[&str]| {
        let output = command(root)
            .args(args)
            .args(["--format", "sarif", "--quiet"])
            .output()
            .expect("run fallow");
        dependency_rule_levels(&json(&CommandOutput::from_process(output)))
    };

    for (args, expected) in [
        (&["dead-code", "--production"][..], "none"),
        (
            &["dead-code", "--production", "--group-by", "directory"],
            "none",
        ),
        (&["--production"], "none"),
        (&["audit", "--base", "HEAD", "--production"], "none"),
        (&["dead-code"], "warning"),
    ] {
        let live = sarif(args);
        assert_eq!(live, [expected, expected], "live {args:?}");

        std::fs::write(&saved, run_with_format_json(root, args)).unwrap();
        let replayed = sarif(&["report", "--from", saved.to_str().expect("utf8")]);
        assert_eq!(replayed, live, "saved {args:?}");
    }
}

fn run_with_format_json(root: &Path, args: &[&str]) -> String {
    let output = command(root)
        .args(args)
        .args(["--format", "json", "--quiet"])
        .output()
        .expect("run fallow");
    CommandOutput::from_process(output).stdout
}

/// The default levels of the unused dev and optional dependency rules.
fn dependency_rule_levels(sarif: &serde_json::Value) -> [String; 2] {
    let rules: Vec<&serde_json::Value> = sarif["runs"]
        .as_array()
        .expect("SARIF runs")
        .iter()
        .filter_map(|run| run.pointer("/tool/driver/rules")?.as_array())
        .flatten()
        .collect();
    [
        "fallow/unused-dev-dependency",
        "fallow/unused-optional-dependency",
    ]
    .map(|id| {
        rules
            .iter()
            .find(|rule| rule["id"] == id)
            .and_then(|rule| rule.pointer("/defaultConfiguration/level")?.as_str())
            .unwrap_or_else(|| panic!("{id} has no level"))
            .to_owned()
    })
}
