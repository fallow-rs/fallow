#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use crate::common::{
    CommandOutput, fallow_bin, parse_json, run_fallow, run_fallow_combined, run_fallow_in_root,
    run_fallow_raw,
};

/// A project with one source file and no clone groups.
fn write_project_without_clones() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    std::fs::write(root.join("package.json"), r#"{"name": "no-clones"}"#).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/index.ts"), "export const a = 1;\n").unwrap();
    dir
}

/// The three invocations that must fail on clone groups (issue #2984):
/// `duplication --fail-on-findings`, `duplication --ci` and the bare run with
/// `--only-analyses duplication --fail-on-findings`, in the human and the JSON format.
fn duplication_fail_on_findings_invocations() -> Vec<Vec<&'static str>> {
    ["duplication", "--only-analyses=duplication"]
        .into_iter()
        .flat_map(|analysis| {
            [
                vec![analysis, "--ci"],
                vec![analysis, "--fail-on-findings", "--quiet"],
                vec![
                    analysis,
                    "--fail-on-findings",
                    "--format",
                    "json",
                    "--quiet",
                ],
            ]
        })
        .collect()
}

#[test]
fn duplication_fail_on_findings_exits_1_with_clone_groups() {
    let root = crate::common::fixture_path("duplicate-code");
    for args in duplication_fail_on_findings_invocations() {
        let mut cmd = vec!["--root", root.to_str().unwrap()];
        cmd.extend(&args);
        let output = run_fallow_raw(&cmd);
        assert_eq!(
            output.code, 1,
            "{args:?} must exit 1 when clone groups remain. stderr: {}",
            output.stderr
        );
    }
}

#[test]
fn duplication_fail_on_findings_exits_0_without_clone_groups() {
    let dir = write_project_without_clones();
    for args in duplication_fail_on_findings_invocations() {
        let mut cmd = vec!["--root", dir.path().to_str().unwrap()];
        cmd.extend(&args);
        let output = run_fallow_raw(&cmd);
        assert_eq!(
            output.code, 0,
            "{args:?} must exit 0 without clone groups. stderr: {}",
            output.stderr
        );
    }
}

/// The JSON envelope publishes the verdict that decides the exit code.
#[test]
fn duplication_fail_on_findings_publishes_the_duplication_findings_gate() {
    let standalone = run_fallow(
        "duplication",
        "duplicate-code",
        &["--fail-on-findings", "--format", "json", "--quiet"],
    );
    let json = parse_json(&standalone);
    let entry = &json["gate_outcomes"]["duplication-findings"];
    assert_eq!(entry["status"], "fail", "{}", json["gate_outcomes"]);
    assert_eq!(entry["enforced"], true, "{}", json["gate_outcomes"]);

    let bare = run_fallow_combined(
        "duplicate-code",
        &[
            "--only-analyses",
            "duplication",
            "--fail-on-findings",
            "--format",
            "json",
            "--quiet",
        ],
    );
    let json = parse_json(&bare);
    let entry = &json["gate_outcomes"]["duplication-findings"];
    assert_eq!(entry["status"], "fail", "{}", json["gate_outcomes"]);
    assert_eq!(entry["enforced"], true, "{}", json["gate_outcomes"]);

    let plain = run_fallow(
        "duplication",
        "duplicate-code",
        &["--format", "json", "--quiet"],
    );
    let json = parse_json(&plain);
    let gate = &json["gate_outcomes"]["duplication-findings"];
    assert_eq!(gate["status"], "pass");
    assert_eq!(gate["observed"], 0.0);
    assert_eq!(gate["threshold"], 0.0);
    assert_eq!(gate["threshold_label"], "error");
}

#[test]
fn combined_json_explain_includes_sectioned_meta() {
    let output = run_fallow_combined(
        "basic-project",
        &["--format", "json", "--quiet", "--explain"],
    );
    assert!(
        output.code == 0 || output.code == 1,
        "combined mode should not crash, got exit code {}",
        output.code
    );
    let json = crate::common::parse_analysis(&output);
    assert!(
        json.pointer("/_meta/check/rules/unused-export/description")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|text| text.contains("Named exports")),
        "combined _meta should include dead-code rule descriptions"
    );
    assert!(
        json.pointer("/_meta/duplication/metrics/duplication_percentage/description")
            .and_then(serde_json::Value::as_str)
            .is_some(),
        "combined _meta should include duplication metric descriptions"
    );
    assert!(
        json.pointer("/_meta/health/metrics/cyclomatic/description")
            .and_then(serde_json::Value::as_str)
            .is_some(),
        "combined _meta should include health metric descriptions"
    );
}

#[test]
fn human_explain_adds_inline_descriptions_for_analysis_commands() {
    let check = run_fallow("dead-code", "basic-project", &["--quiet", "--explain"]);
    assert!(
        check
            .stdout
            .contains("Description: Named exports that no other module in the project imports"),
        "check --explain should describe dead-code sections, stdout:\n{}",
        check.stdout
    );

    let duplication = run_fallow("duplication", "duplicate-code", &["--quiet", "--explain"]);
    assert!(
        duplication
            .stdout
            .contains("Description: A code block that appears in two or more locations"),
        "duplication --explain should describe duplicate sections, stdout:\n{}",
        duplication.stdout
    );

    let health = run_fallow("health", "complexity-project", &["--quiet", "--explain"]);
    assert!(
        health
            .stdout
            .contains("Description: McCabe cyclomatic complexity exceeds the configured threshold"),
        "health --explain should describe health sections, stdout:\n{}",
        health.stdout
    );
}

#[test]
fn health_json_reports_framework_abstains() {
    let output = run_fallow(
        "health",
        "sveltekit-load-data-global-abstain",
        &["--format", "json", "--quiet", "--score"],
    );
    assert_eq!(output.code, 0, "health should pass: {}", output.stderr);
    let json = parse_json(&output);
    assert!(
        json.pointer("/framework_health/detected_frameworks")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|frameworks| frameworks.iter().any(|framework| framework == "sveltekit")),
        "SvelteKit should be detected: {}",
        output.stdout
    );
    let detectors = json
        .pointer("/framework_health/detectors")
        .and_then(serde_json::Value::as_array)
        .expect("framework detectors should be present");
    let abstain = detectors
        .iter()
        .find(|detector| {
            detector.get("id").and_then(serde_json::Value::as_str) == Some("unused-load-data-key")
                && detector
                    .get("framework")
                    .and_then(serde_json::Value::as_str)
                    == Some("sveltekit")
        })
        .expect("unused-load-data-key detector should be reported");
    assert_eq!(
        abstain.get("status").and_then(serde_json::Value::as_str),
        Some("abstained")
    );
    assert_eq!(
        abstain.get("reason").and_then(serde_json::Value::as_str),
        Some("unused_load_data_keys_global_abstain")
    );
}

#[test]
fn health_json_reports_disabled_framework_detectors() {
    let output = run_fallow(
        "health",
        "unused-react-prop",
        &["--format", "json", "--quiet", "--score"],
    );
    assert_eq!(output.code, 0, "health should pass: {}", output.stderr);
    let json = parse_json(&output);
    let detectors = json
        .pointer("/framework_health/detectors")
        .and_then(serde_json::Value::as_array)
        .expect("framework detectors should be present");
    for id in ["prop-drilling", "thin-wrapper", "duplicate-prop-shape"] {
        let detector = detectors
            .iter()
            .find(|detector| {
                detector.get("id").and_then(serde_json::Value::as_str) == Some(id)
                    && detector
                        .get("framework")
                        .and_then(serde_json::Value::as_str)
                        == Some("react")
            })
            .unwrap_or_else(|| panic!("{id} should be reported"));
        assert_eq!(
            detector.get("status").and_then(serde_json::Value::as_str),
            Some("disabled_by_config")
        );
        assert_eq!(
            detector.get("reason").and_then(serde_json::Value::as_str),
            Some("disabled_by_config")
        );
    }
}

#[test]
fn health_json_reports_not_checked_framework_detectors() {
    let output = run_fallow(
        "health",
        "nuxt-auto-import-components",
        &["--format", "json", "--quiet", "--score"],
    );
    assert_eq!(output.code, 0, "health should pass: {}", output.stderr);
    let json = parse_json(&output);
    let detectors = json
        .pointer("/framework_health/detectors")
        .and_then(serde_json::Value::as_array)
        .expect("framework detectors should be present");
    assert!(
        !detectors.iter().any(|detector| {
            detector
                .get("framework")
                .and_then(serde_json::Value::as_str)
                == Some("vue")
        }),
        "Nuxt-only projects should not synthesize a Vue detector row"
    );
    let detector = detectors
        .iter()
        .find(|detector| {
            detector.get("id").and_then(serde_json::Value::as_str) == Some("unprovided-inject")
                && detector
                    .get("framework")
                    .and_then(serde_json::Value::as_str)
                    == Some("nuxt")
        })
        .expect("Nuxt unprovided-inject detector should be reported");
    assert_eq!(
        detector.get("status").and_then(serde_json::Value::as_str),
        Some("not_checked")
    );
    assert_eq!(
        detector.get("reason").and_then(serde_json::Value::as_str),
        Some("requires_vue_runtime_dependency")
    );
}

/// Run bare `fallow` on the `coverage-gaps` fixture with the given
/// `coverage-gaps` severity. The dead-code rules are off, so only the health
/// section can decide the exit code.
fn run_combined_with_coverage_gaps_rule(severity: &str, args: &[&str]) -> CommandOutput {
    let dir = tempfile::tempdir().expect("create temp dir");
    let config_path = dir.path().join("fallow.json");
    std::fs::write(
        &config_path,
        format!(
            r#"{{
  "rules": {{
    "coverage-gaps": "{severity}",
    "unused-file": "off",
    "unused-dependency": "off",
    "unused-export": "off",
    "test-only-dependency": "off"
  }}
}}
"#
        ),
    )
    .expect("write config file");
    let root = crate::common::fixture_path("coverage-gaps");
    let mut full_args = vec![
        "--root",
        root.to_str().expect("fixture path should be utf-8"),
        "--config",
        config_path.to_str().expect("config path should be utf-8"),
    ];
    full_args.extend_from_slice(args);
    run_fallow_raw(&full_args)
}

#[test]
fn combined_mode_reports_coverage_gaps_at_warn_without_failing() {
    let output = run_combined_with_coverage_gaps_rule("warn", &["--format", "json", "--quiet"]);
    assert_eq!(output.code, 0, "a warn rule must not fail the run");
    let json = parse_json(&output);
    assert!(
        json["health"].get("coverage_gaps").is_some(),
        "an enabled coverage-gaps rule must reach the health section of bare fallow"
    );
    assert!(
        json["gate_outcomes"].get("health-coverage-gaps").is_none(),
        "a warn rule arms no coverage-gaps gate"
    );
}

#[test]
fn combined_mode_fails_on_coverage_gaps_at_error() {
    let human = run_combined_with_coverage_gaps_rule("error", &["--quiet"]);
    assert_eq!(
        human.code, 1,
        "bare fallow must fail like `fallow health` when coverage-gaps is error, stderr:\n{}",
        human.stderr
    );

    let json_run = run_combined_with_coverage_gaps_rule("error", &["--format", "json", "--quiet"]);
    let json = parse_json(&json_run);
    let gate = &json["gate_outcomes"]["health-coverage-gaps"];
    assert_eq!(gate["status"], "fail", "the gate entry states the verdict");
    assert_eq!(gate["enforced"], true);
    assert_eq!(json_run.code, 1);

    let enforced = run_combined_with_coverage_gaps_rule(
        "error",
        &["--format", "json", "--quiet", "--fail-on-findings"],
    );
    assert_eq!(
        enforced.code, 1,
        "--fail-on-findings must fail the combined machine run on the coverage-gaps gate"
    );
    assert_eq!(
        parse_json(&enforced)["gate_outcomes"]["health-coverage-gaps"]["enforced"],
        true
    );
}

#[test]
fn combined_only_and_skip_are_mutually_exclusive() {
    let output = run_fallow_combined(
        "basic-project",
        &[
            "--only-analyses",
            "dead-code",
            "--skip-analyses",
            "health",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(
        output.code, 2,
        "--only-analyses and --skip-analyses together should exit 2 (invalid args)"
    );
}

#[test]
fn baseline_filters_known_findings() {
    let project = crate::common::copy_fixture("basic-project");
    let baseline_path = project.path().join("baseline.json");

    let saved = run_fallow_in_root(
        "dead-code",
        project.path(),
        &[
            "--save-baseline",
            baseline_path.to_str().unwrap(),
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert!(
        baseline_path.is_file(),
        "the baseline must be saved before it can filter: {}",
        saved.stdout
    );

    let output = run_fallow_in_root(
        "dead-code",
        project.path(),
        &[
            "--baseline",
            baseline_path.to_str().unwrap(),
            "--format",
            "json",
            "--quiet",
        ],
    );
    let json = parse_json(&output);
    let total = json["total_findings"]
        .as_u64()
        .unwrap_or_else(|| panic!("a report with total_findings: {json}"));
    assert_eq!(
        total, 0,
        "baseline should filter all known findings, got {total}"
    );
}

#[test]
fn save_baseline_distinguishes_same_unused_dep_across_workspaces() {
    let dir = tempfile::tempdir().expect("create temp dir");
    std::fs::write(
        dir.path().join("package.json"),
        r#"{
  "name": "baseline-workspace-deps",
  "private": true,
  "workspaces": ["packages/*"]
}
"#,
    )
    .expect("write root package.json");
    std::fs::write(
        dir.path().join("tsconfig.json"),
        r#"{
  "compilerOptions": {
    "target": "ES2022",
    "module": "ES2022",
    "moduleResolution": "bundler",
    "strict": true
  }
}
"#,
    )
    .expect("write tsconfig");

    for package in ["app-a", "app-b"] {
        let package_dir = dir.path().join("packages").join(package);
        let src_dir = package_dir.join("src");
        std::fs::create_dir_all(&src_dir).expect("create package src");
        std::fs::write(
            package_dir.join("package.json"),
            format!(
                r#"{{
  "name": "{package}",
  "version": "1.0.0",
  "main": "src/index.ts",
  "dependencies": {{ "lodash-es": "4.17.21" }}
}}
"#
            ),
        )
        .expect("write workspace package.json");
        std::fs::write(
            src_dir.join("index.ts"),
            format!("export const {package}_value = 1;\n").replace('-', "_"),
        )
        .expect("write source file");
    }

    let baseline_path = dir.path().join("baseline.json");
    let output = run_fallow_in_root(
        "dead-code",
        dir.path(),
        &[
            "--save-baseline",
            baseline_path
                .to_str()
                .expect("baseline path should be utf-8"),
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert!(
        output.code == 0 || output.code == 1,
        "save-baseline should not crash, got {}: {}",
        output.code,
        output.stderr
    );

    let baseline: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&baseline_path).expect("read baseline"))
            .expect("baseline should be valid JSON");
    let deps: Vec<&str> = baseline["dead_code"]["unused_dependencies"]
        .as_array()
        .expect("unused_dependencies should be an array")
        .iter()
        .map(|value| value.as_str().expect("dependency key should be a string"))
        .collect();

    assert_eq!(
        deps,
        vec![
            "unused-dependency:packages/app-a/package.json:lodash-es",
            "unused-dependency:packages/app-b/package.json:lodash-es"
        ]
    );
}

/// #2091 made workspace discovery fatal for analysis commands: a root
/// `package.json` that cannot be parsed must exit 2 with the malformed-JSON
/// message instead of analyzing a fictional workspace layout. The JSON error
/// envelope on stdout is a published contract.
#[test]
fn malformed_root_package_json_exits_2_across_commands() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).expect("mk src");
    std::fs::write(root.join("package.json"), "{ not json").expect("write package.json");
    std::fs::write(root.join("src").join("index.ts"), "export const a = 1;\n")
        .expect("write source");

    for command in ["dead-code", "duplication", "project info"] {
        let human = run_fallow_in_root(command, root, &["--quiet"]);
        assert_eq!(
            human.code, 2,
            "{command} should exit 2 on malformed root package.json, stderr: {}",
            human.stderr
        );
        assert!(
            human.stderr.contains("is not valid JSON"),
            "{command} stderr should explain the parse failure, got: {}",
            human.stderr
        );

        let json = run_fallow_in_root(command, root, &["--format", "json", "--quiet"]);
        assert_eq!(
            json.code, 2,
            "{command} --format json should exit 2, stderr: {}",
            json.stderr
        );
        let parsed: serde_json::Value = serde_json::from_str(&json.stdout).unwrap_or_else(|e| {
            panic!(
                "{command} stdout should be a JSON error envelope: {e}\nstdout: {}",
                json.stdout
            )
        });
        assert_eq!(parsed["error"], serde_json::Value::Bool(true));
        assert_eq!(parsed["exit_code"], serde_json::Value::from(2));
        assert!(
            parsed["message"]
                .as_str()
                .is_some_and(|msg| msg.contains("is not valid JSON")),
            "{command} envelope message should explain the parse failure, got: {}",
            json.stdout
        );
    }
}

/// Sibling of [`malformed_root_package_json_exits_2_across_commands`] for the
/// `MalformedRootDenoConfig` arm: a pure Deno root with an unparsable
/// `deno.json` must also exit 2 instead of proceeding without workspaces.
#[test]
fn malformed_root_deno_config_exits_2_with_structured_envelope() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).expect("mk src");
    std::fs::write(root.join("deno.json"), r#"{"name":"broken""#).expect("write deno.json");
    std::fs::write(root.join("src").join("index.ts"), "export const a = 1;\n")
        .expect("write source");

    let human = run_fallow_in_root("dead-code", root, &["--quiet"]);
    assert_eq!(
        human.code, 2,
        "check should exit 2 on malformed root deno.json, stderr: {}",
        human.stderr
    );
    assert!(
        human.stderr.contains("is not valid JSONC"),
        "stderr should explain the parse failure, got: {}",
        human.stderr
    );

    let json = run_fallow_in_root("dead-code", root, &["--format", "json", "--quiet"]);
    assert_eq!(json.code, 2, "stderr: {}", json.stderr);
    let parsed: serde_json::Value = serde_json::from_str(&json.stdout).unwrap_or_else(|e| {
        panic!(
            "stdout should be a JSON error envelope: {e}\nstdout: {}",
            json.stdout
        )
    });
    assert_eq!(parsed["error"], serde_json::Value::Bool(true));
    assert_eq!(parsed["exit_code"], serde_json::Value::from(2));
    assert!(
        parsed["message"]
            .as_str()
            .is_some_and(|msg| msg.contains("is not valid JSONC")),
        "envelope message should explain the parse failure, got: {}",
        json.stdout
    );
}

#[test]
fn config_with_traversal_glob_exits_2() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    std::fs::write(root.join("package.json"), r#"{"name":"test"}"#).expect("write package.json");
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{ "entry": ["../escape/**"] }"#,
    )
    .expect("write config");

    let output = run_fallow_in_root("dead-code", root, &["--quiet"]);
    assert_eq!(
        output.code, 2,
        "traversal glob in config should exit 2, stderr: {}",
        output.stderr
    );
    assert!(
        output.stderr.contains("entry") && output.stderr.contains("../escape/**"),
        "stderr should mention the offending field + pattern, got: {}",
        output.stderr
    );
}

#[test]
fn config_with_invalid_glob_exits_2() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    std::fs::write(root.join("package.json"), r#"{"name":"test"}"#).expect("write package.json");
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{ "ignorePatterns": ["[unclosed"] }"#,
    )
    .expect("write config");

    let output = run_fallow_in_root("dead-code", root, &["--quiet"]);
    assert_eq!(
        output.code, 2,
        "invalid glob syntax in config should exit 2, stderr: {}",
        output.stderr
    );
    assert!(
        output.stderr.contains("ignorePatterns") && output.stderr.contains("[unclosed"),
        "stderr should mention the offending field + pattern, got: {}",
        output.stderr
    );
}

#[test]
fn external_plugin_file_traversal_glob_exits_2() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    std::fs::write(root.join("package.json"), r#"{"name":"test"}"#).expect("write package.json");
    std::fs::create_dir_all(root.join(".fallow").join("plugins")).expect("mk .fallow/plugins/");
    std::fs::write(
        root.join(".fallow").join("plugins").join("leak.json"),
        r#"{
            "name": "leaky-plugin",
            "detection": { "type": "fileExists", "pattern": "../secret-marker" }
        }"#,
    )
    .expect("write plugin");

    let output = run_fallow_in_root("dead-code", root, &["--quiet"]);
    assert_eq!(
        output.code, 2,
        "external plugin with traversal glob should exit 2, stderr: {}",
        output.stderr
    );
    assert!(
        output.stderr.contains("framework[].detection")
            && output.stderr.contains("../secret-marker"),
        "stderr should mention the offending field + pattern, got: {}",
        output.stderr
    );
}

#[test]
fn fallow_plugin_root_file_traversal_glob_exits_2() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    std::fs::write(root.join("package.json"), r#"{"name":"test"}"#).expect("write package.json");
    std::fs::write(
        root.join("fallow-plugin-leak.json"),
        r#"{
            "name": "leaky-root-plugin",
            "entryPoints": ["../entry/**"]
        }"#,
    )
    .expect("write plugin");

    let output = run_fallow_in_root("dead-code", root, &["--quiet"]);
    assert_eq!(
        output.code, 2,
        "fallow-plugin-* root file with traversal glob should exit 2, stderr: {}",
        output.stderr
    );
    assert!(
        output.stderr.contains("framework[].entryPoints") && output.stderr.contains("../entry/**"),
        "stderr should mention the offending field + pattern, got: {}",
        output.stderr
    );
}

#[test]
fn no_package_json_returns_empty_results() {
    let output = run_fallow(
        "dead-code",
        "error-no-package-json",
        &["--format", "json", "--quiet"],
    );
    assert_eq!(
        output.code, 0,
        "missing package.json should exit 0 with no findings, stderr: {}",
        output.stderr
    );
    let json = parse_json(&output);
    assert_eq!(
        json["total_findings"].as_u64().unwrap_or(0),
        0,
        "should have 0 findings without package.json"
    );
}

#[test]
fn combined_json_outside_git_repo_emits_single_document() {
    use std::process::Command;

    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"no-git-combined","type":"module","main":"src/index.ts"}"#,
    )
    .expect("write package.json");
    std::fs::write(
        root.join("tsconfig.json"),
        r#"{"compilerOptions":{"target":"ES2020","module":"ES2020","strict":true},"include":["src"]}"#,
    )
    .expect("write tsconfig.json");
    std::fs::create_dir_all(root.join("src")).expect("create src");
    std::fs::write(
        root.join("src/index.ts"),
        "export function add(a: number, b: number): number { return a + b; }\n",
    )
    .expect("write index.ts");

    let mut cmd = Command::new(fallow_bin());
    cmd.arg("--root")
        .arg(root)
        .arg("--format")
        .arg("json")
        .arg("--quiet")
        .env("RUST_LOG", "")
        .env("NO_COLOR", "1")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null");
    let output = cmd.output().expect("failed to run fallow binary");
    let stdout = String::from_utf8_lossy(&output.stdout);

    serde_json::from_str::<serde_json::Value>(&stdout).unwrap_or_else(|e| {
        panic!(
            "combined mode outside a git repo must emit exactly one JSON document on stdout: {e}\nstdout was:\n{stdout}\nstderr was:\n{}",
            String::from_utf8_lossy(&output.stderr)
        )
    });

    let json: serde_json::Value = serde_json::from_str(&stdout).expect("already parsed");
    assert!(
        json.get("schema_version").is_some(),
        "stdout should be the combined report envelope, got: {json}"
    );
    assert!(
        json.get("error").is_none(),
        "combined report must not surface a top-level `error` key from a nested hotspot bail-out"
    );
}

#[test]
fn config_with_unknown_boundary_zone_reference_exits_2() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    std::fs::write(root.join("package.json"), r#"{"name":"test"}"#).expect("write package.json");
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{
            "boundaries": {
                "zones": [{ "name": "ui", "patterns": ["src/ui/**"] }],
                "rules": [
                    {
                        "from": "typo-from",
                        "allow": ["typo-allow"],
                        "allowTypeOnly": ["typo-type-only"]
                    },
                    {
                        "from": "ui",
                        "allow": ["another-typo"]
                    }
                ]
            }
        }"#,
    )
    .expect("write config");

    let output = run_fallow_in_root("dead-code", root, &["--quiet"]);
    assert_eq!(
        output.code, 2,
        "unknown boundary zone reference should exit 2, stderr: {}",
        output.stderr
    );

    let stderr = &output.stderr;
    assert!(
        stderr.contains("invalid boundary configuration"),
        "stderr: {stderr}"
    );
    for name in ["typo-from", "typo-allow", "typo-type-only", "another-typo"] {
        assert!(
            stderr.contains(name),
            "stderr should name every offending zone (`{name}`): {stderr}"
        );
    }
}

#[test]
fn config_with_redundant_boundary_root_prefix_exits_2() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    std::fs::write(root.join("package.json"), r#"{"name":"test"}"#).expect("write package.json");
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{
            "boundaries": {
                "zones": [{
                    "name": "ui",
                    "patterns": ["packages/app/src/**"],
                    "root": "packages/app/"
                }],
                "rules": []
            }
        }"#,
    )
    .expect("write config");

    let output = run_fallow_in_root("dead-code", root, &["--quiet"]);
    assert_eq!(
        output.code, 2,
        "redundant root prefix should exit 2, stderr: {}",
        output.stderr
    );
    let stderr = &output.stderr;
    assert!(
        stderr.contains("FALLOW-BOUNDARY-ROOT-REDUNDANT-PREFIX"),
        "stderr should preserve the legacy tag for CI grep recipes: {stderr}"
    );
    assert!(stderr.contains("packages/app/src/**"), "stderr: {stderr}");
}

#[test]
fn config_with_invalid_rule_pack_exits_2() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    std::fs::write(root.join("package.json"), r#"{"name":"test"}"#).expect("write package.json");
    std::fs::create_dir_all(root.join("packs")).expect("create packs dir");
    std::fs::write(
        root.join("packs/bad-kind.json"),
        r#"{
            "version": 1,
            "name": "bad-kind",
            "rules": [
                { "id": "no-foo", "kind": "banned-callee", "callees": ["foo.*"] }
            ]
        }"#,
    )
    .expect("write pack");
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{ "rulePacks": ["packs/bad-kind.json", "packs/nonexistent.json"] }"#,
    )
    .expect("write config");

    let output = run_fallow_in_root("dead-code", root, &["--quiet"]);
    assert_eq!(
        output.code, 2,
        "an invalid or missing rule pack must fail the run instead of silently \
         skipping policy, stderr: {}",
        output.stderr
    );

    let stderr = &output.stderr;
    assert!(stderr.contains("invalid rule pack"), "stderr: {stderr}");
    assert!(
        stderr.contains("bad-kind.json"),
        "stderr should name the unparsable pack: {stderr}"
    );
    assert!(
        stderr.contains("nonexistent.json"),
        "stderr should collect the missing pack too: {stderr}"
    );
}

#[test]
fn fallow_config_subcommand_json_format_emits_structured_error_envelope() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    std::fs::write(root.join("package.json"), r#"{"name":"test"}"#).expect("write package.json");
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{
            "boundaries": {
                "zones": [{ "name": "ui", "patterns": ["src/ui/**"] }],
                "rules": [{ "from": "ui", "allow": ["typo-zone"] }]
            }
        }"#,
    )
    .expect("write config");

    let output = run_fallow_raw(&[
        "--root",
        root.to_str().expect("utf-8 root"),
        "--format",
        "json",
        "config",
        "show",
    ]);
    assert_eq!(output.code, 2, "should exit 2, stderr: {}", output.stderr);
    let parsed: serde_json::Value = serde_json::from_str(&output.stdout).unwrap_or_else(|e| {
        panic!(
            "stdout should be JSON envelope: {e}\nstdout: {}",
            output.stdout
        )
    });
    assert_eq!(parsed["error"], serde_json::Value::Bool(true));
    assert_eq!(parsed["exit_code"], serde_json::Value::from(2));
    let msg = parsed["message"]
        .as_str()
        .expect("message should be a string");
    assert!(msg.contains("invalid boundary configuration"), "msg: {msg}");
    assert!(msg.contains("typo-zone"), "msg: {msg}");
}

#[test]
fn fallow_list_boundaries_json_format_emits_structured_error_envelope() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    std::fs::write(root.join("package.json"), r#"{"name":"test"}"#).expect("write package.json");
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{
            "boundaries": {
                "zones": [{ "name": "ui", "patterns": ["src/ui/**"] }],
                "rules": [{ "from": "ui", "allow": ["typo-zone"] }]
            }
        }"#,
    )
    .expect("write config");

    let output = run_fallow_raw(&[
        "--root",
        root.to_str().expect("utf-8 root"),
        "--format",
        "json",
        "project",
        "boundaries",
    ]);
    assert_eq!(output.code, 2, "should exit 2, stderr: {}", output.stderr);
    let parsed: serde_json::Value = serde_json::from_str(&output.stdout).unwrap_or_else(|e| {
        panic!(
            "stdout should be JSON envelope: {e}\nstdout: {}",
            output.stdout
        )
    });
    assert_eq!(parsed["error"], serde_json::Value::Bool(true));
    assert_eq!(parsed["exit_code"], serde_json::Value::from(2));
    let msg = parsed["message"]
        .as_str()
        .expect("message should be a string");
    assert!(msg.contains("invalid boundary configuration"), "msg: {msg}");
    assert!(msg.contains("typo-zone"), "msg: {msg}");
}

#[test]
fn regression_baseline_schema_mismatch_json_format_emits_structured_error_envelope() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    std::fs::write(root.join("package.json"), r#"{"name":"test"}"#).expect("write package.json");

    let baseline_path = root.join("stale-baseline.json");
    std::fs::write(
        &baseline_path,
        r#"{
  "schema_version": 99,
  "fallow_version": "9.9.9",
  "timestamp": "2030-01-01T00:00:00Z",
  "check": {"total_findings": 0, "unused_files": 0}
}"#,
    )
    .expect("write baseline");

    let output = run_fallow_in_root(
        "dead-code",
        root,
        &[
            "--regression-baseline",
            baseline_path.to_str().expect("utf-8 baseline path"),
            "--fail-on-regression",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(
        output.code, 2,
        "schema mismatch should exit 2, stderr: {}",
        output.stderr
    );

    let parsed: serde_json::Value = serde_json::from_str(&output.stdout).unwrap_or_else(|e| {
        panic!(
            "stdout should be JSON envelope: {e}\nstdout: {}",
            output.stdout
        )
    });
    assert_eq!(parsed["error"], serde_json::Value::Bool(true));
    assert_eq!(parsed["exit_code"], serde_json::Value::from(2));
    let msg = parsed["message"]
        .as_str()
        .expect("message should be a string");
    assert!(msg.contains("schema_version 99"), "msg: {msg}");
    assert!(msg.contains("expects 3"), "msg: {msg}");
    assert!(msg.contains("fallow 9.9.9"), "msg: {msg}");
    assert!(
        msg.contains("fallow dead-code --save-regression-baseline"),
        "msg should include regenerate command, msg: {msg}"
    );
}

/// Subcommands without a baseline reject the global `--baseline` and
/// `--save-baseline` flags with exit 2, before they do any work. The flag goes
/// before the subcommand here, which is the form a shared CI wrapper uses.
#[test]
fn subcommands_without_a_baseline_reject_global_baseline_flags() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    std::fs::write(root.join("package.json"), r#"{"name": "no-baseline"}"#).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/index.ts"), "export const a = 1;\n").unwrap();
    let root_arg = root.to_str().unwrap();
    let target = root.join("out.json");
    let target_arg = target.to_str().unwrap();
    let commands: &[&[&str]] = &[
        &["project", "info"],
        &["project", "workspaces"],
        &["flags"],
        &["project", "suppressions"],
        &["fix", "--dry-run"],
        &["inspect", "--file", "src/index.ts"],
        &["guard", "src/index.ts"],
        &["explain", "unused-export"],
        &["config", "show"],
        &["schema", "config"],
        &["schema"],
        &["report", "--from", "saved.json"],
        &["audit", "--decisions"],
        &["telemetry", "status"],
    ];
    for command in commands {
        for flag in ["--baseline", "--save-baseline"] {
            let mut args = vec![flag, target_arg, "--root", root_arg, "--format", "json"];
            args.extend_from_slice(command);
            let output = run_fallow_raw(&args);
            assert_eq!(
                output.code, 2,
                "{command:?} {flag} should exit 2. stdout: {} stderr: {}",
                output.stdout, output.stderr
            );
            let doc = parse_json(&output);
            let message = doc["message"].as_str().unwrap_or_default();
            let path = if matches!(command[0], "project" | "config" | "audit") {
                command.join(" ")
            } else {
                command[0].to_owned()
            };
            assert!(
                message.contains(&format!("`fallow {path}`")) && message.contains(flag),
                "{command:?} {flag}: {message}"
            );
            assert!(!target.exists(), "{command:?} {flag}");
        }
    }
}

/// The subcommands that use the global baseline flags keep them.
#[test]
fn baseline_subcommands_keep_the_global_save_baseline_flag() {
    for command in ["dead-code", "architecture", "duplication", "health"] {
        let dir = tempfile::tempdir().expect("create temp dir");
        let root = dir.path();
        std::fs::write(root.join("package.json"), r#"{"name": "keeps-baseline"}"#).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/index.ts"), "export const a = 1;\n").unwrap();
        let target = root.join("out.json");
        let output = run_fallow_in_root(
            command,
            root,
            &[
                "--save-baseline",
                target.to_str().unwrap(),
                "--format",
                "json",
                "--quiet",
            ],
        );
        assert_ne!(output.code, 2, "{command}: {}", output.stderr);
        assert!(target.exists(), "{command} writes the baseline");
    }
}

/// A case directory for a write-scope test. Each Unix allows a write into
/// `/tmp`, so the case lives outside it: on Unix in `$HOME/.cache`, which is
/// outside every allowed directory of the child. The child gets
/// `<case>/system-tmp` as its temp directory and `<case>/home` as its home.
///
/// The case base must not be inside a Git work tree: the write guard allows
/// the work tree of the root when the working directory is inside it. A
/// `$HOME/.git` (for example a dotfiles repository) makes every case allowed,
/// so the helper stops with a clear message in that setup.
fn confinement_case_dir() -> tempfile::TempDir {
    let base = std::env::var_os("HOME")
        .filter(|_| cfg!(unix))
        .map(|home| std::path::PathBuf::from(home).join(".cache/fallow-write-scope-tests"));
    match base {
        Some(base) => {
            if let Some(tree) = base.ancestors().find(|dir| dir.join(".git").exists()) {
                panic!(
                    "the write-scope tests need a case base outside a Git work tree, \
                     but {} is inside {}",
                    base.display(),
                    tree.display()
                );
            }
            std::fs::create_dir_all(&base).expect("create case base dir");
            tempfile::Builder::new()
                .prefix("case-")
                .tempdir_in(base)
                .expect("create case dir")
        }
        None => tempfile::tempdir().expect("create temp dir"),
    }
}

/// A project under `<case>/project` with one source file, and nothing else in
/// `<case>`, so a path in `<case>` is outside the project root.
fn write_confinement_project() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = confinement_case_dir();
    let root = dir.path().join("project");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("package.json"), r#"{"name": "confine"}"#).unwrap();
    std::fs::write(root.join("src/index.ts"), "export const a = 1;\n").unwrap();
    (dir, root)
}

/// The system temp directory the child process sees: `<case>/system-tmp`.
/// Every other path in `<case>` is then outside both the project root and the
/// temp directory, which the save check allows.
fn system_tmp(case: &std::path::Path) -> std::path::PathBuf {
    let tmp = case.join("system-tmp");
    std::fs::create_dir_all(&tmp).expect("create system tmp");
    tmp
}

/// The home directory the child process sees: `<case>/home`. A run then
/// keeps its Impact records and its user config out of the real home.
fn case_home(case: &std::path::Path) -> std::path::PathBuf {
    let home = case.join("home");
    std::fs::create_dir_all(&home).expect("create case home");
    home
}

/// Run fallow from `cwd`, so a relative path resolves the way a user types it.
/// The child sees `<case>/system-tmp` as its temp directory, `<case>/home` as
/// its home directory, and no
/// `RUNNER_TEMP`, `GITHUB_WORKSPACE` or `CI_PROJECT_DIR`, unless `env` sets it.
fn run_fallow_from(
    case: &std::path::Path,
    cwd: &std::path::Path,
    args: &[&str],
) -> crate::common::CommandOutput {
    run_fallow_from_env(case, cwd, args, &[])
}

fn run_fallow_from_env(
    case: &std::path::Path,
    cwd: &std::path::Path,
    args: &[&str],
    env: &[(&str, &std::path::Path)],
) -> crate::common::CommandOutput {
    let tmp = system_tmp(case);
    let home = case_home(case);
    let mut cmd = std::process::Command::new(fallow_bin());
    cmd.current_dir(cwd)
        .env("RUST_LOG", "")
        .env("NO_COLOR", "1")
        .env("HOME", &home)
        .env("TMPDIR", &tmp)
        .env("TMP", &tmp)
        .env("TEMP", &tmp)
        .env_remove("RUNNER_TEMP")
        .env_remove("GITHUB_WORKSPACE")
        .env_remove("CI_PROJECT_DIR");
    crate::common::scrub_analysis_env(&mut cmd);
    for (key, value) in env {
        cmd.env(key, value);
    }
    let output = cmd.args(args).output().expect("run fallow");
    crate::common::CommandOutput::from_process(output)
}

/// The three save flags, each with the subcommand that writes it.
const SAVE_FLAGS: [(&str, &str); 3] = [
    ("dead-code", "--save-baseline"),
    ("dead-code", "--save-regression-baseline"),
    ("health", "--save-snapshot"),
];

#[test]
fn external_trend_snapshot_repair_uses_the_project_history() {
    let (dir, root) = write_confinement_project();
    let run = |args: &[&str]| run_fallow_from(dir.path(), &root, args);
    let saved = run(&["health", "--save-snapshot", "baseline.json", "--quiet"]);
    assert!(matches!(saved.code, 0 | 1), "{}", saved.stderr);
    let mut snapshot: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join("baseline.json")).unwrap()).unwrap();
    snapshot["analysis_identity"]["mode"] = "type-aware".into();
    let external = dir.path().join("external.json");
    std::fs::write(&external, snapshot.to_string()).unwrap();

    let trend = run(&[
        "health",
        "--trend-from",
        external.to_str().unwrap(),
        "--quiet",
    ]);
    assert_eq!(trend.code, 2, "{}", trend.stderr);
    assert!(
        trend.stderr.contains(" --save-snapshot`"),
        "{}",
        trend.stderr
    );
    assert!(trend.stderr.contains(" --trend`"), "{}", trend.stderr);
}

/// A save path outside the project root fails with exit 2 before any work,
/// for a relative `../` path and for an absolute path.
#[test]
fn save_paths_outside_the_project_root_are_rejected() {
    let (dir, root) = write_confinement_project();
    let absolute = dir.path().join("absolute.json");
    for (command, flag) in SAVE_FLAGS {
        for target in ["../outside.json", absolute.to_str().unwrap()] {
            let output = run_fallow_from(
                dir.path(),
                &root,
                &[command, flag, target, "--format", "json", "--quiet"],
            );
            assert_eq!(
                output.code, 2,
                "{command} {flag} {target} should exit 2. stdout: {} stderr: {}",
                output.stdout, output.stderr
            );
            let doc = parse_json(&output);
            let message = doc["message"].as_str().unwrap_or_default();
            assert!(
                message.contains(flag) && message.contains("outside the project root"),
                "{command} {flag} {target}: {message}"
            );
        }
        assert!(
            !dir.path().join("outside.json").exists(),
            "{command} {flag}"
        );
        assert!(!absolute.exists(), "{command} {flag}");
    }
}

/// A save path inside the project root, in a nested directory, keeps working.
#[test]
fn save_paths_inside_the_project_root_keep_working() {
    let (dir, root) = write_confinement_project();
    for (command, flag) in SAVE_FLAGS {
        let target = format!("out/{}/file.json", flag.trim_start_matches("--"));
        let output = run_fallow_from(
            dir.path(),
            &root,
            &[command, flag, &target, "--format", "json", "--quiet"],
        );
        assert_ne!(output.code, 2, "{command} {flag}: {}", output.stderr);
        assert!(
            root.join(&target).is_file(),
            "{command} {flag} writes {target}"
        );
    }
}

/// A symlink inside the root that points outside it does not open a way out.
#[cfg(unix)]
#[test]
fn save_paths_through_a_symlink_that_leaves_the_root_are_rejected() {
    let (dir, root) = write_confinement_project();
    let elsewhere = dir.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, root.join("link")).unwrap();
    for (command, flag) in SAVE_FLAGS {
        let output = run_fallow_from(
            dir.path(),
            &root,
            &[
                command,
                flag,
                "link/file.json",
                "--format",
                "json",
                "--quiet",
            ],
        );
        assert_eq!(output.code, 2, "{command} {flag}: {}", output.stderr);
        assert!(!elsewhere.join("file.json").exists(), "{command} {flag}");
    }
}

/// A project root inside a Git work tree may save anywhere in that work tree,
/// so a monorepo job that runs from the repository root with
/// `--root packages/app` keeps its repository-relative baseline path.
#[test]
fn save_paths_in_the_git_work_tree_of_the_root_keep_working() {
    let dir = confinement_case_dir();
    let repo = dir.path().join("repo");
    let root = repo.join("packages/app");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("package.json"), r#"{"name": "app"}"#).unwrap();
    std::fs::write(root.join("src/index.ts"), "export const a = 1;\n").unwrap();
    crate::common::git(&repo, &["init", "-q"]);
    let output = run_fallow_from(
        dir.path(),
        &repo,
        &[
            "dead-code",
            "--root",
            "packages/app",
            "--save-baseline",
            "baselines/app.json",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_ne!(output.code, 2, "{}", output.stderr);
    assert!(repo.join("baselines/app.json").is_file());

    let output = run_fallow_from(
        dir.path(),
        &repo,
        &[
            "dead-code",
            "--root",
            "packages/app",
            "--save-baseline",
            "../outside.json",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(output.code, 2, "{}", output.stderr);
    assert!(!dir.path().join("outside.json").exists());
}

/// A save into the system temp directory is allowed: CI jobs keep baselines
/// there between steps.
#[test]
fn save_paths_in_the_system_temp_dir_keep_working() {
    let (dir, root) = write_confinement_project();
    let tmp = system_tmp(dir.path());
    for (command, flag) in SAVE_FLAGS {
        let target = tmp.join(format!("{}.json", flag.trim_start_matches("--")));
        let output = run_fallow_from(
            dir.path(),
            &root,
            &[
                command,
                flag,
                target.to_str().unwrap(),
                "--format",
                "json",
                "--quiet",
            ],
        );
        assert_ne!(output.code, 2, "{command} {flag}: {}", output.stdout);
        assert!(
            target.is_file(),
            "{command} {flag} writes into the temp dir"
        );
    }
}

/// A committed `.fallow` symlink that points outside the project must not
/// carry the default snapshot write out of it.
#[cfg(unix)]
#[test]
fn a_default_snapshot_through_a_fallow_symlink_is_rejected() {
    let (dir, root) = write_confinement_project();
    let elsewhere = dir.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, root.join(".fallow")).unwrap();
    for args in [
        &["health", "--save-snapshot", "--format", "json", "--quiet"][..],
        &["--save-snapshot", "--format", "json", "--quiet"][..],
    ] {
        let output = run_fallow_from(dir.path(), &root, args);
        assert_eq!(output.code, 2, "{args:?}: {}", output.stdout);
        let message = parse_json(&output)["message"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(message.contains("--save-snapshot"), "{args:?}: {message}");
        assert!(
            !elsewhere.join("snapshots").exists(),
            "{args:?} must not write a snapshot through the link"
        );
    }
}

/// A pathless save cannot write through a config symlink.
#[cfg(unix)]
#[test]
fn a_config_rewrite_through_a_config_symlink_is_rejected() {
    for dangling in [true, false] {
        let (dir, root) = write_confinement_project();
        let elsewhere = dir.path().join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let target = elsewhere.join("config.json");
        if !dangling {
            std::fs::write(&target, "{}\n").unwrap();
        }
        std::os::unix::fs::symlink(&target, root.join(".fallowrc.json")).unwrap();
        let output = run_fallow_from(
            dir.path(),
            &root,
            &[
                "dead-code",
                "--save-regression-baseline",
                "--format",
                "json",
                "--quiet",
            ],
        );
        assert_eq!(output.code, 2, "dangling={dangling}: {}", output.stdout);
        let message = parse_json(&output)["message"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            message.contains("--save-regression-baseline"),
            "dangling={dangling}: {message}"
        );
        if dangling {
            assert!(
                !target.exists(),
                "the config write must not create the target"
            );
        } else {
            assert_eq!(
                std::fs::read_to_string(&target).unwrap(),
                "{}\n",
                "the config write must not rewrite the target"
            );
        }
    }
}

/// The default destinations inside the project keep working.
#[test]
fn default_save_destinations_inside_the_project_keep_working() {
    let (dir, root) = write_confinement_project();
    let output = run_fallow_from(
        dir.path(),
        &root,
        &["health", "--save-snapshot", "--format", "json", "--quiet"],
    );
    assert_ne!(output.code, 2, "{}", output.stdout);
    assert!(root.join(".fallow/snapshots").is_dir());
    let output = run_fallow_from(
        dir.path(),
        &root,
        &[
            "dead-code",
            "--save-regression-baseline",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(output.code, 2, "{}", output.stdout);
    assert!(!root.join(".fallowrc.json").exists());
}

#[test]
fn a_pathless_save_keeps_the_discovered_config_unchanged() {
    let dir = confinement_case_dir();
    let repo = dir.path().join("repo");
    let root = repo.join("packages/app");
    let outside_cwd = dir.path().join("elsewhere");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::create_dir_all(&outside_cwd).unwrap();
    std::fs::write(root.join("package.json"), r#"{"name": "app"}"#).unwrap();
    std::fs::write(root.join("src/index.ts"), "export const a = 1;\n").unwrap();
    let config = repo.join(".fallowrc.json");
    std::fs::write(&config, "{}\n").unwrap();
    crate::common::git(&repo, &["init", "-q"]);
    let output = run_fallow_from(
        dir.path(),
        &outside_cwd,
        &[
            "dead-code",
            "--root",
            root.to_str().unwrap(),
            "--save-regression-baseline",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(output.code, 2, "{}", output.stdout);
    assert_eq!(std::fs::read_to_string(&config).unwrap(), "{}\n");
}

/// The discovered config still passes the symlink check: a config symlink at
/// the work tree root that resolves outside stays rejected.
#[cfg(unix)]
#[test]
fn a_discovered_config_symlink_outside_stays_rejected_from_outside_the_work_tree() {
    let dir = confinement_case_dir();
    let repo = dir.path().join("repo");
    let root = repo.join("packages/app");
    let outside_cwd = dir.path().join("elsewhere");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::create_dir_all(&outside_cwd).unwrap();
    std::fs::write(root.join("package.json"), r#"{"name": "app"}"#).unwrap();
    std::fs::write(root.join("src/index.ts"), "export const a = 1;\n").unwrap();
    let target = dir.path().join("real-config.json");
    std::fs::write(&target, "{}\n").unwrap();
    std::os::unix::fs::symlink(&target, repo.join(".fallowrc.json")).unwrap();
    crate::common::git(&repo, &["init", "-q"]);
    let output = run_fallow_from(
        dir.path(),
        &outside_cwd,
        &[
            "dead-code",
            "--root",
            root.to_str().unwrap(),
            "--save-regression-baseline",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(output.code, 2, "{}", output.stdout);
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "{}\n");
}

/// The report file flags, each with a subcommand that writes it.
const OUTPUT_FLAGS: [(&str, &str); 4] = [
    ("dead-code", "--output-file"),
    ("dead-code", "--sarif-file"),
    ("security", "--sarif-file"),
    ("health", "--output-file"),
];

/// A report file outside the project root fails with exit 2 before any work,
/// the same as a save path.
#[test]
fn output_files_outside_the_project_root_are_rejected() {
    let (dir, root) = write_confinement_project();
    let absolute = dir.path().join("absolute-report.json");
    for (command, flag) in OUTPUT_FLAGS {
        for target in ["../outside-report.json", absolute.to_str().unwrap()] {
            let output = run_fallow_from(
                dir.path(),
                &root,
                &[command, flag, target, "--format", "json", "--quiet"],
            );
            assert_eq!(
                output.code, 2,
                "{command} {flag} {target} should exit 2. stdout: {} stderr: {}",
                output.stdout, output.stderr
            );
            let doc = parse_json(&output);
            let message = doc["message"].as_str().unwrap_or_default();
            assert!(
                message.contains(flag) && message.contains("outside the project root"),
                "{command} {flag} {target}: {message}"
            );
        }
        assert!(
            !dir.path().join("outside-report.json").exists(),
            "{command} {flag}"
        );
        assert!(!absolute.exists(), "{command} {flag}");
    }
}

/// A report file inside the project root or the temp directory keeps working.
#[test]
fn output_files_inside_the_project_or_temp_keep_working() {
    let (dir, root) = write_confinement_project();
    let tmp = system_tmp(dir.path());
    for (command, flag) in OUTPUT_FLAGS {
        let name = format!("{command}-{}.json", flag.trim_start_matches("--"));
        let inside = format!("reports/{name}");
        let in_temp = tmp.join(&name);
        for target in [inside.as_str(), in_temp.to_str().unwrap()] {
            let output = run_fallow_from(
                dir.path(),
                &root,
                &[command, flag, target, "--format", "json", "--quiet"],
            );
            assert_ne!(
                output.code, 2,
                "{command} {flag} {target}: {}",
                output.stdout
            );
        }
        assert!(
            root.join(&inside).is_file(),
            "{command} {flag} writes {inside}"
        );
        assert!(
            in_temp.is_file(),
            "{command} {flag} writes into the temp dir"
        );
    }
}

/// A report file through a symlink inside the root that points outside it is
/// rejected.
#[cfg(unix)]
#[test]
fn output_files_through_a_symlink_that_leaves_the_root_are_rejected() {
    let (dir, root) = write_confinement_project();
    let elsewhere = dir.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, root.join("link")).unwrap();
    for (command, flag) in OUTPUT_FLAGS {
        let output = run_fallow_from(
            dir.path(),
            &root,
            &[
                command,
                flag,
                "link/report.json",
                "--format",
                "json",
                "--quiet",
            ],
        );
        assert_eq!(output.code, 2, "{command} {flag}: {}", output.stderr);
        assert!(!elsewhere.join("report.json").exists(), "{command} {flag}");
    }
}

/// The pr-comment sidecar files go through the same check as `--output-file`.
/// A sidecar path that is a symlink to a file outside the root is not
/// written, an existing target keeps its content, and a missing target is not
/// created. The run renders the comment, names each sidecar and exits 2.
#[cfg(unix)]
#[test]
fn pr_comment_sidecars_through_a_symlink_that_leaves_the_root_are_not_written() {
    let (dir, root) = write_confinement_project();
    let elsewhere = dir.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let kept = elsewhere.join("kept.txt");
    std::fs::write(&kept, "original\n").unwrap();
    let sidecars = [
        (
            "FALLOW_PR_COMMENT_ENVELOPE_FILE",
            "envelope.json",
            kept.clone(),
        ),
        (
            "FALLOW_PR_DECISION_FILE",
            "decision.json",
            elsewhere.join("decision-target.json"),
        ),
        (
            "FALLOW_PR_DETAILS_FILE",
            "details.json",
            elsewhere.join("details-target.json"),
        ),
    ];
    for (_, link, target) in &sidecars {
        std::os::unix::fs::symlink(target, root.join(link)).unwrap();
    }
    let env: Vec<(&str, &std::path::Path)> = sidecars
        .iter()
        .map(|(key, link, _)| (*key, std::path::Path::new(link)))
        .collect();
    let saved = run_fallow_from(
        dir.path(),
        &root,
        &["dead-code", "--format", "json", "--quiet"],
    );
    assert!(matches!(saved.code, 0 | 1), "{}", saved.stderr);
    let results = dir.path().join("results.json");
    std::fs::write(&results, &saved.stdout).unwrap();
    let results = results.to_str().unwrap();
    let runs: [&[&str]; 2] = [
        &["dead-code", "--format", "pr-comment-gitlab", "--quiet"],
        &[
            "report",
            "--from",
            results,
            "--root",
            ".",
            "--format",
            "pr-comment-gitlab",
            "--quiet",
        ],
    ];
    for args in runs {
        let output = run_fallow_from_env(dir.path(), &root, args, &env);
        assert_eq!(output.code, 2, "{args:?}: {}", output.stderr);
        assert!(!output.stdout.is_empty(), "{args:?} still renders");
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), "original\n");
        assert!(!elsewhere.join("decision-target.json").exists(), "{args:?}");
        assert!(!elsewhere.join("details-target.json").exists(), "{args:?}");
        for (_, link, _) in &sidecars {
            assert!(
                output.stderr.contains(link),
                "{args:?} names {link}: {}",
                output.stderr
            );
        }
    }
}

/// A pr-comment sidecar file inside the project root keeps working.
#[test]
fn pr_comment_sidecars_inside_the_project_keep_working() {
    let (dir, root) = write_confinement_project();
    let output = run_fallow_from_env(
        dir.path(),
        &root,
        &["dead-code", "--format", "pr-comment-gitlab", "--quiet"],
        &[(
            "FALLOW_PR_DETAILS_FILE",
            std::path::Path::new("details.json"),
        )],
    );
    assert_ne!(output.code, 2, "{}", output.stderr);
    let details = std::fs::read_to_string(root.join("details.json")).unwrap();
    assert!(details.contains("fallow-pr-details/v1"), "{details}");
}

/// A committed `.fallow` symlink that points outside the project is not used
/// for the cache. The run skips the cache, prints one note and succeeds.
#[cfg(unix)]
#[test]
fn a_fallow_symlink_that_leaves_the_project_is_not_used_for_the_cache() {
    let (dir, root) = write_confinement_project();
    let elsewhere = dir.path().join("elsewhere-cache");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, root.join(".fallow")).unwrap();
    for command in ["dead-code", "duplication", "health"] {
        let output = run_fallow_from(dir.path(), &root, &[command, "--format", "json"]);
        assert_ne!(output.code, 2, "{command}: {}", output.stderr);
        let notes = output.stderr.matches("not used for the cache").count();
        assert_eq!(notes, 1, "{command} prints one note: {}", output.stderr);
        let written: Vec<_> = std::fs::read_dir(&elsewhere)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert!(
            written.is_empty(),
            "{command} must not write the cache outside the project: {written:?}"
        );
    }
    let bare = run_fallow_from(dir.path(), &root, &["--format", "json"]);
    assert_ne!(bare.code, 2, "{}", bare.stderr);
    assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
}

/// A `.fallow` symlink into `node_modules` is not used for the cache, and the
/// note names the reason.
#[cfg(unix)]
#[test]
fn a_fallow_symlink_into_node_modules_is_not_used_for_the_cache() {
    let (dir, root) = write_confinement_project();
    let store = root.join("node_modules/.cache/fallow");
    std::fs::create_dir_all(&store).unwrap();
    std::os::unix::fs::symlink(&store, root.join(".fallow")).unwrap();
    let output = run_fallow_from(dir.path(), &root, &["dead-code", "--format", "json"]);
    assert_ne!(output.code, 2, "{}", output.stderr);
    assert!(
        output.stderr.contains("not used for the cache"),
        "{}",
        output.stderr
    );
    assert!(
        output.stderr.contains("into a node_modules directory"),
        "{}",
        output.stderr
    );
    assert!(
        !output.stderr.contains("outside the project"),
        "{}",
        output.stderr
    );
    assert_eq!(std::fs::read_dir(&store).unwrap().count(), 0);
}

/// A `.fallow` symlink that stays inside the project keeps the cache.
#[cfg(unix)]
#[test]
fn a_fallow_symlink_inside_the_project_keeps_the_cache() {
    let (dir, root) = write_confinement_project();
    let inside = root.join("cache-dir");
    std::fs::create_dir_all(&inside).unwrap();
    std::os::unix::fs::symlink(&inside, root.join(".fallow")).unwrap();
    let output = run_fallow_from(dir.path(), &root, &["dead-code", "--format", "json"]);
    assert_ne!(output.code, 2, "{}", output.stderr);
    assert!(
        !output.stderr.contains("not used for the cache"),
        "{}",
        output.stderr
    );
    assert!(
        std::fs::read_dir(&inside).unwrap().count() > 0,
        "the cache is written through a link that stays inside the project"
    );
}

/// A character device or a pipe cannot put a file outside the project, so a
/// report or save flag may name one: `-o /dev/null`, `--sarif-file
/// /dev/stdout` and process substitution are common CI forms.
#[cfg(unix)]
#[test]
fn output_files_may_name_a_device() {
    let (dir, root) = write_confinement_project();
    for (command, flag) in OUTPUT_FLAGS {
        let output = run_fallow_from(
            dir.path(),
            &root,
            &[command, flag, "/dev/null", "--format", "json", "--quiet"],
        );
        assert_ne!(
            output.code, 2,
            "{command} {flag} /dev/null: {}",
            output.stdout
        );
    }
    let output = run_fallow_from(
        dir.path(),
        &root,
        &[
            "dead-code",
            "--save-baseline",
            "/dev/null",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_ne!(
        output.code, 2,
        "--save-baseline /dev/null: {}",
        output.stdout
    );
}

/// The GitHub Action layout with `actions/checkout` `path: app` and the
/// Action `root: app`: the job runs from `GITHUB_WORKSPACE`, outside the Git
/// work tree of the root, and writes the SARIF file and a relative baseline
/// there. `GITHUB_WORKSPACE` and GitLab `CI_PROJECT_DIR` are allowed
/// directories, so this keeps working.
#[test]
fn the_ci_workspace_is_an_allowed_directory() {
    for variable in ["GITHUB_WORKSPACE", "CI_PROJECT_DIR"] {
        let dir = confinement_case_dir();
        let workspace = dir.path().join("workspace");
        let app = workspace.join("app");
        std::fs::create_dir_all(app.join("src")).unwrap();
        std::fs::write(app.join("package.json"), r#"{"name": "app"}"#).unwrap();
        std::fs::write(app.join("src/index.ts"), "export const a = 1;\n").unwrap();
        crate::common::git(&app, &["init", "-q"]);
        let args = [
            "dead-code",
            "--root",
            "app",
            "--sarif-file",
            "fallow-results.sarif",
            "--save-baseline",
            "baseline.json",
            "--format",
            "json",
            "--quiet",
        ];

        let without = run_fallow_from(dir.path(), &workspace, &args);
        assert_eq!(without.code, 2, "{variable} unset: {}", without.stdout);

        let with = run_fallow_from_env(dir.path(), &workspace, &args, &[(variable, &workspace)]);
        assert_ne!(with.code, 2, "{variable}: {}", with.stdout);
        assert!(
            workspace.join("fallow-results.sarif").is_file(),
            "{variable}"
        );
        assert!(workspace.join("baseline.json").is_file(), "{variable}");

        let outside = run_fallow_from_env(
            dir.path(),
            &workspace,
            &[
                "dead-code",
                "--root",
                "app",
                "--sarif-file",
                "../outside.sarif",
                "--format",
                "json",
                "--quiet",
            ],
            &[(variable, &workspace)],
        );
        assert_eq!(outside.code, 2, "{variable}: {}", outside.stdout);
    }
}

/// `duplication` and `health` write no SARIF file, so `--sarif-file` is rejected
/// instead of a silent run that writes nothing.
#[test]
fn duplication_and_health_reject_the_sarif_file_flag() {
    let (dir, root) = write_confinement_project();
    for command in ["duplication", "health"] {
        let output = run_fallow_from(
            dir.path(),
            &root,
            &[
                command,
                "--sarif-file",
                "report.sarif",
                "--format",
                "json",
                "--quiet",
            ],
        );
        assert_eq!(output.code, 2, "{command}: {}", output.stdout);
        let doc = parse_json(&output);
        let message = doc["message"].as_str().unwrap_or_default();
        assert!(
            message.contains("--sarif-file") && message.contains(command),
            "{command}: {message}"
        );
        for writer in [
            "`fallow dead-code`",
            "`fallow architecture`",
            "`fallow security`",
        ] {
            assert!(
                message.contains(writer),
                "{command} names {writer}: {message}"
            );
        }
        assert!(!root.join("report.sarif").exists(), "{command}");
    }
}

/// `fallow architecture` writes the SARIF file, as the rejection hint says.
#[test]
fn architecture_writes_the_sarif_file() {
    let (dir, root) = write_confinement_project();
    let output = run_fallow_from(
        dir.path(),
        &root,
        &[
            "architecture",
            "--sarif-file",
            "report.sarif",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_ne!(output.code, 2, "{}", output.stdout);
    assert!(root.join("report.sarif").exists(), "{}", output.stderr);
}

/// A bare run writes SARIF only from the dead-code analysis. When `--only-analyses`
/// or `--skip-analyses` leaves it out, `--sarif-file` is rejected with the same hint
/// as `duplication` and `health`, instead of a silent run that writes nothing.
#[test]
fn a_bare_run_without_dead_code_rejects_the_sarif_file_flag() {
    let (dir, root) = write_confinement_project();
    for selection in [
        &["--skip-analyses", "dead-code,architecture"][..],
        &["--only-analyses", "duplication"][..],
        &["--only-analyses", "health"][..],
        &["--only-analyses", "duplication,health"][..],
    ] {
        let mut args = selection.to_vec();
        args.extend([
            "--sarif-file",
            "report.sarif",
            "--format",
            "json",
            "--quiet",
        ]);
        let output = run_fallow_from(dir.path(), &root, &args);
        assert_eq!(output.code, 2, "{selection:?}: {}", output.stdout);
        let doc = parse_json(&output);
        let message = doc["message"].as_str().unwrap_or_default();
        assert!(
            message.contains("--sarif-file") && message.contains("--output-file"),
            "{selection:?}: {message}"
        );
        assert!(!root.join("report.sarif").exists(), "{selection:?}");
    }
    let output = run_fallow_from(
        dir.path(),
        &root,
        &[
            "--only-analyses",
            "dead-code,duplication",
            "--sarif-file",
            "report.sarif",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_ne!(output.code, 2, "{}", output.stdout);
    assert!(root.join("report.sarif").exists());
}

/// On Windows `NUL` discards a report, as `/dev/null` does on Unix. No file
/// named `NUL` appears in the working directory.
#[cfg(windows)]
#[test]
fn output_files_may_name_the_null_device() {
    let (dir, root) = write_confinement_project();
    for (command, flag) in OUTPUT_FLAGS {
        for name in ["NUL", "nul"] {
            let output = run_fallow_from(
                dir.path(),
                &root,
                &[command, flag, name, "--format", "json", "--quiet"],
            );
            assert_ne!(output.code, 2, "{command} {flag} {name}: {}", output.stdout);
        }
    }
    let created_nul = std::fs::read_dir(&root)
        .unwrap()
        .filter_map(Result::ok)
        .any(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .eq_ignore_ascii_case("nul")
        });
    assert!(!created_nul, "a file named NUL was created");
}

#[cfg(not(feature = "coverage"))]
#[test]
fn optional_commands_explain_how_to_rebuild_before_any_io() {
    let cases: &[(&str, &[&str])] = &[
        #[cfg(not(feature = "viz"))]
        ("viz", &["viz", "--no-open"]),
        #[cfg(not(feature = "connect"))]
        (
            "connect",
            &[
                "ci",
                "post-pr-comment",
                "--provider",
                "github",
                "--body",
                "absent.md",
                "--marker-id",
                "id",
            ],
        ),
        #[cfg(not(feature = "connect"))]
        ("connect", &["feedback", "report"]),
        #[cfg(not(feature = "connect"))]
        ("connect", &["setup", "type-aware", "setup", "--yes"]),
        #[cfg(not(feature = "connect"))]
        ("connect", &["dead-code", "--allow-remote-extends"]),
        #[cfg(not(feature = "connect"))]
        ("connect", &["telemetry", "enable"]),
        ("coverage", &["license", "status"]),
        #[cfg(not(feature = "connect"))]
        ("connect", &["cloud", "login"]),
        ("coverage", &["coverage", "setup", "--json"]),
        ("coverage", &["inspect", "--cloud", "--file", "missing.ts"]),
        (
            "coverage",
            &["health", "--runtime-coverage", "missing.json"],
        ),
        ("coverage", &["audit", "--runtime-coverage", "missing.json"]),
        (
            "coverage",
            &["security", "--runtime-coverage", "missing.json"],
        ),
    ];
    for &(feature, args) in cases {
        let output = run_fallow_raw(&[args, &["--format", "json", "--quiet"]].concat());
        assert_eq!(
            output.code, 2,
            "{args:?}: {} {}",
            output.stdout, output.stderr
        );
        let error = parse_json(&output);
        assert_eq!(error["exit_code"], 2, "{args:?}: {error}");
        assert_eq!(error["error"], true, "{args:?}: {error}");
        assert!(
            error["help"]
                .as_str()
                .is_some_and(|hint| hint.contains(&format!("--features {feature}"))),
            "{args:?}: {error}"
        );
    }
}

/// A Git project with a dead-code baseline that holds one unused export and
/// one unused file.
fn write_project_with_dead_code_baseline() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    crate::common::git(root, &["init", "-b", "main"]);
    std::fs::create_dir_all(root.join("src")).unwrap();
    for (file, source) in [
        (
            "package.json",
            r#"{"name":"stand-down","main":"src/index.ts"}"#,
        ),
        (
            "src/index.ts",
            "import { a } from \"./a\";\nconsole.log(a);\n",
        ),
        (
            "src/a.ts",
            "export const a = 1;\nexport const unused = 2;\n",
        ),
        ("src/dead.ts", "export const x = 1;\n"),
    ] {
        std::fs::write(root.join(file), source).unwrap();
    }
    crate::common::commit_all(root, "initial");
    let saved = crate::common::run_fallow_raw_in_dir(
        root,
        &[
            "dead-code",
            "--save-baseline",
            "baseline.json",
            "--no-findings-gate",
            "--quiet",
        ],
    );
    assert_eq!(saved.code, 0, "{}", saved.stderr);
    dir
}

/// CI integrations fail a job from `exit_code` in the report. An armed
/// `--fail-on-stale-baseline` that cannot judge its baseline exits 2, so the
/// report must say 2 as well.
#[test]
fn a_stale_baseline_gate_that_cannot_run_reports_the_process_exit_code() {
    let dir = write_project_with_dead_code_baseline();
    let dead_code = ["dead-code", "--baseline", "baseline.json"];
    let audit = [
        "audit",
        "--base",
        "HEAD",
        "--dead-code-baseline",
        "baseline.json",
    ];
    let cases = [
        [&dead_code[..], &["--changed-since", "HEAD"]].concat(),
        [&dead_code[..], &["--only-rules", "unused-export"]].concat(),
        [&dead_code[..], &["--skip-rules", "unused-file"]].concat(),
        audit.to_vec(),
        [&audit[..], &["--brief"]].concat(),
        vec!["--baseline", "baseline.json", "--changed-since", "HEAD"],
    ];
    for case in &cases {
        let args = [
            case.as_slice(),
            &["--fail-on-stale-baseline", "--quiet", "--format", "json"],
            &["--json-file", "saved.json"],
        ]
        .concat();
        let output = crate::common::run_fallow_raw_in_dir(dir.path(), &args);
        assert_eq!(output.code, 2, "{args:?}: {}", output.stderr);
        let report: serde_json::Value =
            serde_json::from_str(&output.stdout).expect("one JSON document");
        assert_eq!(report["exit_code"], output.code, "{args:?}: {report}");
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.path().join("saved.json")).unwrap())
                .expect("one JSON document");
        assert_eq!(saved["exit_code"], output.code, "{args:?}: {saved}");
    }
}

/// The typed runs write the exit code that they return into their JSON.
#[test]
fn typed_reports_carry_the_exit_code_of_a_skipped_stale_baseline_gate() {
    use fallow_engine::programmatic::{
        AnalysisOptions, AuditOptions, DeadCodeOptions, run_audit, run_audit_brief, run_dead_code,
        serialize_audit_programmatic_json, serialize_dead_code_programmatic_json,
    };
    let dir = write_project_with_dead_code_baseline();
    let mut analysis = AnalysisOptions {
        root: Some(dir.path().to_path_buf()),
        changed_since: Some("HEAD".to_owned()),
        ..AnalysisOptions::default()
    };
    analysis.gates.baselines.dead_code = Some(dir.path().join("baseline.json"));
    analysis.gates.fail_on_stale_baseline = true;
    let run = run_dead_code(&DeadCodeOptions {
        analysis: analysis.clone(),
        ..DeadCodeOptions::default()
    })
    .expect("typed dead-code run");
    assert_eq!(run.exit_code, 2);
    let report = serialize_dead_code_programmatic_json(run).expect("dead-code JSON");
    assert_eq!(report["exit_code"], 2);

    analysis.changed_since = None;
    let options = AuditOptions {
        analysis,
        base: Some("HEAD".to_owned()),
        ..AuditOptions::default()
    };
    // The baseline is a changed file first. After the commit no file changed,
    // and the audit has no section that could report the baseline.
    for state in ["changed", "clean"] {
        if state == "clean" {
            crate::common::commit_all(dir.path(), "baseline");
        }
        let command = crate::common::run_fallow_raw_in_dir(
            dir.path(),
            &[
                "audit",
                "--base",
                "HEAD",
                "--dead-code-baseline",
                "baseline.json",
                "--fail-on-stale-baseline",
                "--quiet",
                "--format",
                "json",
            ],
        );
        assert_eq!(command.code, 2, "{state}: {}", command.stderr);
        let printed = parse_json(&command);

        let run = run_audit(&options).expect("typed audit run");
        assert_eq!(i32::from(run.exit_code), command.code, "{state}");
        let report = serialize_audit_programmatic_json(run).expect("audit JSON");
        assert_eq!(report["exit_code"], command.code, "{state}");
        assert_eq!(report["gate_outcomes"], printed["gate_outcomes"], "{state}");
        let brief = run_audit_brief(options.clone()).expect("typed brief run");
        assert_eq!(brief["exit_code"], command.code, "{state}");
    }
}

#[test]
fn unknown_command_with_version_flag_exits_2() {
    let output = run_fallow_raw(&["no-such-command", "--version"]);
    assert_eq!(output.code, 2, "stderr: {}", output.stderr);
    assert!(
        output.stderr.contains("no-such-command"),
        "stderr: {}",
        output.stderr
    );
    assert!(
        !output.stdout.contains("fallow "),
        "stdout must not print CLI version: {}",
        output.stdout
    );

    let json_output = run_fallow_raw(&["no-such-command", "--format", "json", "--version"]);
    assert_eq!(json_output.code, 2, "stderr: {}", json_output.stderr);
    let json = parse_json(&json_output);
    assert_eq!(json["code"], "FALLOW_INVALID_CLI_ARGUMENTS", "{json}");
}
