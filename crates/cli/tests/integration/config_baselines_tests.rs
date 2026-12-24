//! The `baselines` config section names the baseline file of each analysis.
//! Every command that accepts that baseline reads it when no flag is given,
//! and `--no-baseline` turns it off for one run.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use crate::common::{CommandOutput, commit_all, git, parse_json, run_fallow_raw};
use tempfile::TempDir;

fn project(config: &str) -> TempDir {
    let dir = TempDir::new().expect("temp project");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).expect("src dir");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"config-baselines","version":"1.0.0","private":true,"main":"src/index.js"}"#,
    )
    .expect("package.json");
    std::fs::write(
        root.join("src/index.js"),
        "import { used } from './lib.js';\nconsole.log(used);\n",
    )
    .expect("entry");
    std::fs::write(
        root.join("src/lib.js"),
        "export const used = 1;\nexport const unused = 2;\n",
    )
    .expect("lib");
    std::fs::write(root.join(".fallowrc.json"), config).expect("config");
    dir
}

fn run(dir: &TempDir, command: &[&str]) -> CommandOutput {
    let root = dir.path().to_str().expect("UTF-8 path");
    let mut args: Vec<&str> = command.to_vec();
    args.extend(["--root", root, "--format", "json", "--quiet"]);
    run_fallow_raw(&args)
}

fn save(dir: &TempDir, command: &str, name: &str) {
    let path = dir.path().join(name);
    let path = path.to_str().expect("UTF-8 path");
    let output = run(dir, &[command, "--save-baseline", path]);
    assert!(output.code <= 1, "{command} save: {}", output.stderr);
    assert!(dir.path().join(name).exists(), "{command} saved no file");
}

fn unused_export_count(json: &serde_json::Value) -> usize {
    json["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter(|row| row["rule"] == "unused-export")
        .count()
}

#[test]
fn dead_code_reads_the_dead_code_baseline_from_the_config() {
    let dir = project(r#"{"baselines":{"deadCode":"fallow-baselines/dead-code.json"}}"#);
    std::fs::create_dir_all(dir.path().join("fallow-baselines")).expect("baseline dir");
    save(&dir, "dead-code", "fallow-baselines/dead-code.json");

    let output = run(&dir, &["dead-code"]);
    assert_eq!(output.code, 0, "{}", output.stderr);
    let json = parse_json(&output);
    assert_eq!(unused_export_count(&json), 0, "{json}");
    assert!(json["baseline_staleness"].is_object(), "{json}");

    let output = run(&dir, &["dead-code", "--no-baseline"]);
    let json = parse_json(&output);
    assert_eq!(unused_export_count(&json), 1, "{json}");
    assert!(json.get("baseline_staleness").is_none(), "{json}");
}

#[test]
fn health_and_duplication_read_their_baselines_from_the_config() {
    let dir = project(r#"{"baselines":{"health":"health.json","duplication":"duplication.json"}}"#);
    save(&dir, "health", "health.json");
    save(&dir, "duplication", "duplication.json");

    let json = parse_json(&run(&dir, &["health"]));
    assert!(json["baseline_staleness"].is_object(), "{json}");
    let json = parse_json(&run(&dir, &["duplication"]));
    assert!(json["baseline_staleness"].is_object(), "{json}");

    let json = parse_json(&run(&dir, &["health", "--no-baseline"]));
    assert!(json.get("baseline_staleness").is_none(), "{json}");
}

#[test]
fn the_bare_run_reads_every_section_baseline_from_the_config() {
    let dir = project(
        r#"{"baselines":{"deadCode":"dead-code.json","health":"health.json","duplication":"duplication.json"}}"#,
    );
    save(&dir, "dead-code", "dead-code.json");
    save(&dir, "health", "health.json");
    save(&dir, "duplication", "duplication.json");

    let output = run(&dir, &[]);
    let json = parse_json(&output);
    assert_eq!(unused_export_count(&json["dead_code"]), 0, "{json}");
    assert!(
        json["baseline_staleness"]["dead_code"].is_object(),
        "{json}"
    );
    assert!(
        json["baseline_staleness"]["duplication"].is_object(),
        "{json}"
    );
    assert!(json["baseline_staleness"]["health"].is_object(), "{json}");
}

#[test]
fn a_missing_config_baseline_fails_with_the_save_command() {
    let dir = project(r#"{"baselines":{"deadCode":"dead-code.json"}}"#);
    let output = run(&dir, &["dead-code"]);
    assert_eq!(output.code, 2, "{}", output.stdout);
    let json = parse_json(&output);
    let message = json["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("baselines.deadCode names dead-code.json")
            && message.contains("fallow dead-code --save-baseline dead-code.json"),
        "{json}"
    );
}

#[test]
fn a_save_run_does_not_read_the_config_baseline() {
    let dir = project(r#"{"baselines":{"deadCode":"dead-code.json"}}"#);
    save(&dir, "dead-code", "dead-code.json");
    // A second save writes every current finding again. A run that read the
    // config baseline first would write a file without the unused export.
    save(&dir, "dead-code", "dead-code.json");
    let saved = std::fs::read_to_string(dir.path().join("dead-code.json")).expect("saved");
    assert!(saved.contains("unused"), "{saved}");
}

#[test]
fn no_baseline_and_a_baseline_flag_conflict() {
    let dir = project("{}");
    let output = run(
        &dir,
        &["dead-code", "--no-baseline", "--baseline", "b.json"],
    );
    assert_eq!(output.code, 2, "{}", output.stdout);
    let json = parse_json(&output);
    assert!(
        json["message"]
            .as_str()
            .unwrap_or_default()
            .contains("--no-baseline and --baseline cannot be used together"),
        "{json}"
    );
}

#[test]
fn removed_keys_fail_with_migration_advice() {
    for (config, replacement) in [
        (
            r#"{"audit":{"deadCodeBaseline":"missing.json"}}"#,
            "baselines.deadCode",
        ),
        (
            r#"{"baselines":{"dead_code":"old.json"}}"#,
            "baselines.deadCode",
        ),
        (r#"{"audit":{"healthBaseline":null}}"#, "baselines.health"),
        (
            r#"{"audit":{"dupesBaseline":"old.json"}}"#,
            "baselines.duplication",
        ),
        (r#"{"regression":{"baseline":{}}}"#, "--regression-baseline"),
    ] {
        let dir = project(config);
        let output = run(&dir, &["dead-code", "--no-baseline"]);
        assert_eq!(output.code, 2, "{config}: {}", output.stdout);
        let json = parse_json(&output);
        let message = json["message"].as_str().unwrap();
        assert!(message.contains(replacement), "{message}");
        // The run starts in another directory, so the command names the root.
        let root = dunce::canonicalize(dir.path()).unwrap();
        let root = root.display().to_string().replace('\\', "/");
        let command = format!("fallow migrate v4 --root {root} --write");
        assert!(message.contains(&command), "{message}");
    }
}

#[test]
fn shared_file_keeps_each_section_and_refuses_incompatible_settings() {
    let dir = project(
        r#"{"baselines":{"health":"all.json","deadCode":"all.json","duplication":"all.json"}}"#,
    );
    for command in ["dead-code", "architecture", "health", "duplication"] {
        save(&dir, command, "all.json");
    }
    let path = dir.path().join("all.json");
    let bytes = std::fs::read(&path).unwrap();
    let file: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(file["version"], 4);
    assert_eq!(file["dead_code"]["identity"], "dc1");
    assert_eq!(
        file["dead_code"]["unused_exports"],
        serde_json::json!(["unused-export:src/lib.js:unused"])
    );
    let counts = run(
        &dir,
        &[
            "dead-code",
            "--save-regression-baseline",
            path.to_str().unwrap(),
        ],
    );
    assert_eq!(counts.code, 2, "{}", counts.stdout);
    assert_eq!(file["health"]["settings"]["mode"], "identity");
    assert!(file["health"].get("finding_counts").is_none());
    assert!(file["duplication"].get("clone_groups").is_none());
    let json = parse_json(&run(&dir, &[]));
    assert_eq!(unused_export_count(&json["dead_code"]), 0, "{json}");
    for flags in [
        &["dead-code", "--production"][..],
        &["health", "--max-cyclomatic", "3"],
        &["duplication", "--min-tokens", "63"],
    ] {
        let output = run(&dir, flags);
        assert_eq!(output.code, 2, "{flags:?}: {}", output.stdout);
        assert!(
            output.stdout.contains("incompatible baseline settings"),
            "{}",
            output.stdout
        );
    }
    assert_eq!(std::fs::read(path).unwrap(), bytes);
}

#[test]
fn the_regression_recovery_command_keeps_no_baseline() {
    let dir = project("{}");
    let output = run(
        &dir,
        &[
            "dead-code",
            "--no-baseline",
            "--regression-baseline",
            "missing.json",
            "--fail-on-regression",
        ],
    );
    assert_eq!(output.code, 2, "{}", output.stdout);
    let json = parse_json(&output);
    let message = json["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("--save-regression-baseline") && message.contains("--no-baseline"),
        "{message}"
    );
}

#[test]
fn a_skipped_analysis_does_not_read_its_missing_config_baseline() {
    let dir = project(r#"{"baselines":{"health":"missing-health.json"}}"#);
    let output = run(&dir, &["--skip-analyses", "health"]);
    assert_ne!(output.code, 2, "{}", output.stdout);
    let output = run(&dir, &[]);
    assert_eq!(output.code, 2, "{}", output.stdout);
}

#[test]
fn baselines_prune_reads_the_baselines_section() {
    let dir = project(r#"{"baselines":{"deadCode":"dead-code.json"}}"#);
    save(&dir, "dead-code", "dead-code.json");
    let output = run(&dir, &["config", "baselines", "prune", "--check"]);
    assert_eq!(output.code, 0, "{}", output.stderr);
    let json = parse_json(&output);
    assert_eq!(json["files"][0]["path"], "dead-code.json", "{json}");
}

#[test]
fn baseline_staleness_names_the_source_of_the_baseline_path() {
    let dir = project(
        r#"{"baselines":{"deadCode":"dead-code.json","health":"health.json","duplication":"duplication.json"}}"#,
    );
    save(&dir, "dead-code", "dead-code.json");
    save(&dir, "health", "health.json");
    save(&dir, "duplication", "duplication.json");

    let json = parse_json(&run(&dir, &["dead-code"]));
    assert_eq!(json["baseline_staleness"]["source"], "config", "{json}");
    let json = parse_json(&run(&dir, &["health"]));
    assert_eq!(json["baseline_staleness"]["source"], "config", "{json}");
    let json = parse_json(&run(&dir, &["duplication"]));
    assert_eq!(json["baseline_staleness"]["source"], "config", "{json}");

    let json = parse_json(&run(&dir, &[]));
    assert_eq!(
        json["baseline_staleness"]["dead_code"]["source"], "config",
        "{json}"
    );
    assert_eq!(
        json["baseline_staleness"]["duplication"]["source"], "config",
        "{json}"
    );
    assert_eq!(
        json["baseline_staleness"]["health"]["source"], "config",
        "{json}"
    );

    let flag = dir.path().join("dead-code.json");
    let flag = flag.to_str().expect("UTF-8 path");
    let json = parse_json(&run(&dir, &["dead-code", "--baseline", flag]));
    assert_eq!(json["baseline_staleness"]["source"], "flag", "{json}");
}

#[test]
fn audit_names_the_config_section_of_each_baseline() {
    let dir = project(r#"{"baselines":{"health":"health.json","deadCode":"dead-code.json"}}"#);
    git(dir.path(), &["init", "-b", "main"]);
    commit_all(dir.path(), "initial");
    save(&dir, "dead-code", "dead-code.json");
    save(&dir, "health", "health.json");
    std::fs::write(
        dir.path().join("src/lib.js"),
        "export const used = 1;\nexport const unused = 3;\n",
    )
    .expect("change lib");

    let json = parse_json(&run(&dir, &["audit", "--base", "main"]));
    assert_eq!(
        json["baseline_staleness"]["dead_code"]["source"], "config",
        "{json}"
    );
    assert_eq!(
        json["baseline_staleness"]["health"]["source"], "config",
        "{json}"
    );
}

#[test]
fn migrate_v4_reads_the_container_and_regression_file_from_the_v3_migrator() {
    let dir = project(r#"{"baselines":{"deadCode":"dead.json"}}"#);
    let root = dir.path();
    let container = serde_json::json!({"version":4,"deadCode":{
        "settings":{"mode":"dead-code","production":false,"typeAware":false,
                    "thresholds":{"includeEntryExports":false}},
        "identity":"dc1","analysis_identity":fallow_types::semantic::SemanticAnalysisIdentity::syntactic(),
        "unused_files":[],"unused_exports":["unused-export:src/lib.js:unused"],"unused_types":[],
        "unused_dependencies":[],"unused_dev_dependencies":[]
    }});
    let regression = serde_json::json!({"schema_version":2,"fallow_version":"3.59.0",
        "timestamp":"2026-01-01T00:00:00Z","check":{"total_issues":1,"unused_exports":1},
        "dupes":{"clone_groups":3,"duplication_percentage":4.5},
        "analysis_identity":fallow_types::semantic::SemanticAnalysisIdentity::syntactic()});
    let counts = root.join("fallow-regression.json");
    std::fs::write(root.join("dead.json"), container.to_string()).unwrap();
    std::fs::write(&counts, regression.to_string()).unwrap();
    let preview = run(&dir, &["migrate", "v4"]);
    assert_eq!(preview.code, 0, "{}", preview.stdout);
    assert_eq!(
        std::fs::read_to_string(&counts).unwrap(),
        regression.to_string()
    );
    let write = run(&dir, &["migrate", "v4", "--write"]);
    assert_eq!(write.code, 0, "{}", write.stdout);
    assert_eq!(
        parse_json(&write)["changes"],
        parse_json(&preview)["changes"]
    );
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&counts).unwrap()).unwrap();
    assert_eq!(saved["schema_version"], 3);
    assert_eq!(saved["timestamp"], regression["timestamp"]);
    assert_eq!(
        saved["dead_code"],
        serde_json::json!({"total_findings":1,"unused_exports":1})
    );
    assert_eq!(saved["duplication"], regression["dupes"]);
    assert!(saved.get("dupes").is_none());
    assert!(saved.get("check").is_none());
    let output = run(
        &dir,
        &[
            "dead-code",
            "--fail-on-regression",
            "--regression-baseline",
            counts.to_str().unwrap(),
        ],
    );
    assert_eq!(output.code, 0, "{}", output.stdout);
    assert_eq!(unused_export_count(&parse_json(&output)), 0);
    assert_eq!(
        parse_json(&run(&dir, &["migrate", "v4"]))["changes"],
        serde_json::json!([])
    );
}

/// A committed project with one complex function and a change that calls it.
fn complex_project(config: &str) -> TempDir {
    use std::fmt::Write as _;
    let dir = project(config);
    let mut lib = String::from("export function used(n) {\n  let r = 0;\n");
    for i in 0..25 {
        writeln!(lib, "  if (n === {i}) r += {i};").unwrap();
    }
    lib.push_str("  return r;\n}\n");
    std::fs::write(dir.path().join("src/lib.js"), lib).unwrap();
    dir
}

fn commit_and_change(dir: &TempDir) {
    git(dir.path(), &["init", "-q", "-b", "main"]);
    commit_all(dir.path(), "base");
    let changed = "import { used } from './lib.js';\nconsole.log(used(2));\n";
    std::fs::write(dir.path().join("src/index.js"), changed).unwrap();
}

/// The audit always uses the estimate and has no option to change that, so a
/// saved `measured` cannot make the baseline unusable.
#[test]
fn an_audit_accepts_a_health_baseline_with_each_crap_coverage() {
    for config in ["measured", "estimate"] {
        for saved in ["measured", "estimate"] {
            let dir = complex_project(&format!(
                r#"{{"health":{{"crapCoverage":"{config}"}},"baselines":{{"health":"health.json"}}}}"#
            ));
            let path = dir.path().join("health.json");
            let path = path.to_str().unwrap();
            let save = ["health", "--crap-coverage", saved, "--save-baseline", path];
            assert!(run(&dir, &save).code <= 1);
            commit_and_change(&dir);

            let audit = run(&dir, &["audit", "--base", "HEAD"]);
            assert_eq!(audit.code, 0, "{config}, {saved}: {}", audit.stdout);
            assert_eq!(parse_json(&audit)["verdict"], "pass");
            // `fallow health` has the option, so it still compares the value.
            let health = run(&dir, &["health"]);
            let expected = if config == saved { 0 } else { 2 };
            assert_eq!(
                health.code, expected,
                "{config}, {saved}: {}",
                health.stdout
            );
        }
    }
}

/// `migrate v4` writes `type_aware: true` when the config enables it, but the
/// audit and a run without the companion compare `false`.
#[test]
fn a_health_baseline_applies_with_and_without_type_aware_analysis() {
    let dir = complex_project(r#"{"baselines":{"health":"health.json"}}"#);
    save(&dir, "health", "health.json");
    let path = dir.path().join("health.json");
    let mut file: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(file["health"]["settings"]["type_aware"], false);
    git(dir.path(), &["init", "-q", "-b", "main"]);
    commit_all(dir.path(), "syntactic baseline");
    file["health"]["settings"]["type_aware"] = true.into();
    std::fs::write(&path, file.to_string()).unwrap();
    commit_and_change(&dir);

    for command in [
        &["audit", "--base", "HEAD"][..],
        &["health"],
        &["config", "baselines", "prune", "--check"],
        &[
            "health",
            "--fail-on-baseline-growth",
            "--baseline-base",
            "HEAD~1",
        ],
    ] {
        let output = run(&dir, command);
        assert_eq!(output.code, 0, "{command:?}: {}", output.stdout);
    }
}
