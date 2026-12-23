//! `fallow config show --resolved` prints each decision of a run with its cause.
//! `fallow config show` without the flag keeps its loader path and exit codes.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use tempfile::TempDir;

use crate::common::{CommandOutput, parse_json, run_fallow_raw_with_env};

/// A project with the files of a parity case, and the environment of the case.
fn parity_case(name: &str) -> (TempDir, Vec<(String, String)>) {
    let case_path =
        Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/run-parity/cases")
            .join(format!("{name}.json"));
    let case: Value = serde_json::from_str(&fs::read_to_string(case_path).unwrap()).unwrap();
    let tmp = TempDir::new().unwrap();
    for (file, content) in case["files"].as_object().unwrap() {
        fs::write(tmp.path().join(file), content.as_str().unwrap()).unwrap();
    }
    let env = case["env"]
        .as_object()
        .map(|vars| {
            vars.iter()
                .map(|(name, value)| (name.clone(), value.as_str().unwrap().to_owned()))
                .collect()
        })
        .unwrap_or_default();
    (tmp, env)
}

fn project(files: &[(&str, &str)]) -> TempDir {
    let tmp = TempDir::new().unwrap();
    fs::write(tmp.path().join("package.json"), r#"{"name":"config-view"}"#).unwrap();
    for (name, content) in files {
        fs::write(tmp.path().join(name), content).unwrap();
    }
    tmp
}

/// The project root without links, and on Unix also through a link in `links`.
fn roots_with_link(tmp: &TempDir, links: &TempDir) -> Vec<PathBuf> {
    let real = dunce::canonicalize(tmp.path()).unwrap();
    let link = links.path().join("linked-root");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&real, &link).unwrap();
    [real, link]
        .into_iter()
        .filter(|root| root.exists())
        .collect()
}

fn config(tmp: &TempDir, args: &[&str], env: &[(&str, &str)]) -> CommandOutput {
    let mut all = vec!["config", "show", "--root", tmp.path().to_str().unwrap()];
    all.extend_from_slice(args);
    run_fallow_raw_with_env(&all, env)
}

#[test]
fn resolved_view_names_the_source_of_each_production_mode() {
    let (tmp, env) = parity_case("per-analysis-split-env");
    let env: Vec<(&str, &str)> = env
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let output = config(&tmp, &["--resolved", "--for", "audit"], &env);

    assert_eq!(
        output.code, 0,
        "stdout: {}\nstderr: {}",
        output.stdout, output.stderr
    );
    let view = parse_json(&output);
    assert_eq!(view["kind"], "resolved-run", "{view:#}");
    assert_eq!(view["schema_version"], 1, "{view:#}");
    assert_eq!(view["command"], "audit", "{view:#}");
    let analyses = &view["analyses"];
    assert_eq!(
        analyses["dead_code"]["production"]["value"], true,
        "{view:#}"
    );
    assert_eq!(
        analyses["dead_code"]["production"]["source"],
        serde_json::json!({
            "kind": "config-file",
            "file": ".fallowrc.json",
            "key": "production.deadCode",
        }),
        "{view:#}"
    );
    assert_eq!(analyses["duplication"]["production"]["value"], false);
    assert_eq!(
        analyses["duplication"]["production"]["source"]["key"],
        "production.duplication"
    );
    assert_eq!(analyses["health"]["production"]["value"], true);
    assert_eq!(
        analyses["health"]["production"]["source"],
        serde_json::json!({ "kind": "environment", "name": "FALLOW_PRODUCTION_HEALTH" }),
        "{view:#}"
    );
}

const TYPE_AWARE: &str = r#"{"typeAware":{"enabled":true}}"#;

/// The entry of a rule whose run uses the configured severity.
fn same(severity: &str) -> Value {
    serde_json::json!({ "severity": severity, "configured_severity": severity })
}

/// The entry of a rule that reports nothing in the run.
fn off(configured: &str, reason: &str) -> Value {
    serde_json::json!({ "severity": "off", "configured_severity": configured, "reason": reason })
}

/// The entry of a rule with the configured severity and these exceptions.
fn except(severity: &str, exceptions: &[(&str, &str)]) -> Value {
    let exceptions: Vec<Value> = exceptions
        .iter()
        .map(|(when, severity)| serde_json::json!({ "when": when, "severity": severity }))
        .collect();
    let mut entry = same(severity);
    entry["exceptions"] = Value::from(exceptions);
    entry
}

/// Compare the entry of `rule` in the view of `command` with `expected`. The
/// plain output keeps the configured severity. `noted` tells whether its note
/// names the rule.
fn assert_severity(
    file: &str,
    (command, env): (&str, &[(&str, &str)]),
    rule: &str,
    expected: &Value,
    noted: bool,
) {
    let pack = r#"{"version":1,"name":"team","rules":[{"id":"no-eval","kind":"banned-call","callees":["eval"],"severity":"error"},{"id":"no-log","kind":"banned-call","callees":["console.log"]}]}"#;
    let tmp = project(&[(".fallowrc.json", file), ("pack.json", pack)]);
    let output = config(&tmp, &["--resolved", "--for", command], env);
    assert_eq!(output.code, 0, "{}{}", output.stdout, output.stderr);
    assert_eq!(
        &parse_json(&output)["rules"][rule],
        expected,
        "{file} --for {command} {env:?}"
    );

    let plain = config(&tmp, &[], env);
    assert_eq!(
        parse_json(&plain)["rules"][rule],
        expected["configured_severity"]
    );
    let names_rule = plain
        .stderr
        .lines()
        .any(|line| line.starts_with("note: a run with only this config") && line.contains(rule));
    assert_eq!(names_rule, noted, "{file}: {}", plain.stderr);
}

/// The note reads no environment variable, so it also names a rule when
/// `FALLOW_TYPE_AWARE` turns type-aware analysis off.
#[test]
fn resolved_view_gives_the_severities_of_a_type_aware_run() {
    const SET: &str = r#"{"typeAware":{"enabled":true},"rules":{"private-type-leak":"off","unused-class-member":"warn"}}"#;
    let leak = serde_json::json!({
        "severity": "warn", "configured_severity": "off", "reason": "type-aware",
    });
    let member = except("warn", &[("type-aware-confirmed", "error")]);
    let export = except("error", &[("no-type-aware-companion", "warn")]);
    let run = ("dead-code", &[][..]);
    let disabled = ("dead-code", &[("FALLOW_TYPE_AWARE", "0")][..]);
    assert_severity(TYPE_AWARE, run, "private-type-leak", &leak, true);
    assert_severity(TYPE_AWARE, run, "unused-class-member", &member, true);
    assert_severity(TYPE_AWARE, run, "unused-export", &export, false);
    assert_severity(
        TYPE_AWARE,
        disabled,
        "private-type-leak",
        &same("off"),
        true,
    );
    assert_severity(
        TYPE_AWARE,
        disabled,
        "unused-class-member",
        &same("warn"),
        true,
    );
    assert_severity("{}", run, "unused-class-member", &same("warn"), false);
    assert_severity(SET, run, "private-type-leak", &same("off"), false);
    assert_severity(SET, run, "unused-class-member", &same("warn"), false);
}

#[test]
fn resolved_view_gives_the_severities_that_other_settings_change() {
    const DEAD_CODE: &str = r#"{"production":{"deadCode":true}}"#;
    const HEALTH: &str = r#"{"production":{"health":true}}"#;
    const TYPE_ONLY: &str = r#"{"rules":{"type-only-dependency":"error"}}"#;
    const TYPE_ONLY_OFF: &str = r#"{"rules":{"type-only-dependency":"off"}}"#;
    const LONG_FILE: &str = r#"{"rules":{"long-file":"error"}}"#;
    const LONG_FILE_LIMIT: &str = r#"{"rules":{"long-file":"error"},"health":{"maxFileLines":9}}"#;
    const POLICY: &str = r#"{"rulePacks":["pack.json"],"bannedDependencies":{"left-pad":"no","moment":{"severity":"warn"}}}"#;
    let run = ("combined", &[][..]);
    let excluded = off("warn", "production");
    assert_severity(DEAD_CODE, run, "unused-dev-dependency", &excluded, true);
    assert_severity(HEALTH, run, "unused-dev-dependency", &same("warn"), false);
    let needs_production = |configured| off(configured, "requires-production");
    let rule = "type-only-dependency";
    assert_severity("{}", run, rule, &needs_production("warn"), false);
    assert_severity(TYPE_ONLY, run, rule, &needs_production("error"), true);
    assert_severity(TYPE_ONLY_OFF, run, rule, &same("off"), false);
    let no_limit = off("error", "not-configured");
    assert_severity(LONG_FILE, run, "long-file", &no_limit, true);
    assert_severity(LONG_FILE_LIMIT, run, "long-file", &same("error"), false);
    let policy = except(
        "warn",
        &[
            ("banned-dependency", "error"),
            ("rule-pack-severity", "error"),
        ],
    );
    assert_severity(POLICY, run, "policy-violation", &policy, true);
    let dead_code = ("dead-code", &[][..]);
    let not_in_run = off("warn", "not-in-run");
    assert_severity(POLICY, dead_code, "policy-violation", &not_in_run, true);
}

#[test]
fn resolved_view_gives_the_severities_of_an_audit() {
    const RULES: &str = r#"{"rules":{"introduced-clone-group":"error","high-crap-score":"error","high-cognitive-complexity":"error","code-duplication":"error","open-redirect":"error","weakened-test":"off"}}"#;
    const GATE_ALL: &str =
        r#"{"rules":{"high-crap-score":"error"},"audit":{"gate":"all","gateTestFiles":true}}"#;
    let audit = ("audit", &[][..]);
    let combined = ("combined", &[][..]);
    let replaced = off("error", "introduced-clone-group");
    let not_in_run = off("error", "not-in-run");
    let crap = except(
        "error",
        &[("test-file", "warn"), ("estimated-coverage", "warn")],
    );
    let cognitive = except("error", &[("test-file", "warn")]);
    let mut weakened = same("off");
    weakened["exceptions"] = serde_json::json!([{ "when": "stricter-base-config" }]);
    for (file, run, rule, expected) in [
        (RULES, audit, "introduced-clone-group", &same("error")),
        (RULES, combined, "introduced-clone-group", &not_in_run),
        (RULES, audit, "code-duplication", &replaced),
        (RULES, audit, "open-redirect", &not_in_run),
        (RULES, audit, "high-crap-score", &crap),
        (RULES, audit, "high-cognitive-complexity", &cognitive),
        (RULES, combined, "high-crap-score", &same("error")),
        (GATE_ALL, audit, "high-crap-score", &same("error")),
        (RULES, audit, "weakened-test", &weakened),
    ] {
        assert_severity(file, run, rule, expected, false);
    }
}

/// Architecture and dead code share one analysis, so the selection of the
/// analyses does not tell which of their rules the run reports.
#[test]
fn resolved_view_turns_off_the_rules_of_an_analysis_that_is_not_selected() {
    let tmp = project(&[]);
    for (args, unused_file, circular, duplication) in [
        (&[][..], "error", "error", "warn"),
        (&["--only-analyses", "architecture"], "off", "error", "off"),
        (&["--skip-analyses", "architecture"], "error", "off", "warn"),
        (&["--for", "duplication"], "off", "off", "warn"),
    ] {
        let output = config(&tmp, &[&["--resolved"], args].concat(), &[]);
        let view = parse_json(&output);
        for (rule, severity) in [
            ("unused-file", unused_file),
            ("circular-dependency", circular),
            ("code-duplication", duplication),
        ] {
            assert_eq!(view["rules"][rule]["severity"], severity, "{rule} {args:?}");
        }
    }
}

#[test]
fn plain_config_keeps_exit_3_with_path_and_no_file() {
    let tmp = project(&[]);
    let output = config(&tmp, &["--path"], &[]);

    assert_eq!(
        output.code, 3,
        "stdout: {}\nstderr: {}",
        output.stdout, output.stderr
    );
    assert!(output.stdout.is_empty(), "{}", output.stdout);
}

#[test]
fn plain_config_ignores_a_broken_plugin_file() {
    let tmp = project(&[(".fallowrc.json", r#"{"plugins":["missing-plugin.json"]}"#)]);
    let output = config(&tmp, &[], &[]);

    assert_eq!(
        output.code, 0,
        "stdout: {}\nstderr: {}",
        output.stdout, output.stderr
    );
    let printed = parse_json(&output);
    assert!(printed.get("plugins").is_some(), "{printed:#}");
}

#[test]
fn resolved_view_lists_env_names_not_values() {
    let tmp = project(&[]);
    let output = config(
        &tmp,
        &["--resolved", "--for", "dead-code"],
        &[
            ("FALLOW_PRODUCTION", "true"),
            ("FALLOW_COVERAGE", "secret-coverage.json"),
        ],
    );

    assert_eq!(
        output.code, 0,
        "stdout: {}\nstderr: {}",
        output.stdout, output.stderr
    );
    assert!(
        !output.stdout.contains("secret-coverage.json") && !output.stdout.contains("\"true\""),
        "the view never holds a value of a variable: {}",
        output.stdout
    );
    let view = parse_json(&output);
    let names = |list: &str| -> Vec<String> {
        view["env"][list]
            .as_array()
            .unwrap()
            .iter()
            .map(|name| name.as_str().unwrap().to_owned())
            .collect()
    };
    assert!(
        names("read").contains(&"FALLOW_PRODUCTION".to_owned()),
        "{view:#}"
    );
    assert!(
        names("ignored").contains(&"FALLOW_COVERAGE".to_owned()),
        "{view:#}"
    );
}

#[test]
fn resolved_view_of_a_broken_config_is_a_structured_error() {
    let tmp = project(&[(".fallowrc.json", "{ not json")]);
    let output = config(&tmp, &["--resolved"], &[]);

    assert_eq!(
        output.code, 2,
        "stdout: {}\nstderr: {}",
        output.stdout, output.stderr
    );
    let error = parse_json(&output);
    assert_eq!(error["error"], true, "{error:#}");
}

#[test]
fn resolved_view_lists_a_rejected_value_as_ignored_and_prints_its_note() {
    let tmp = project(&[]);
    let output = config(&tmp, &["--resolved"], &[("FALLOW_PRODUCTION", "maybe")]);

    assert_eq!(
        output.code, 0,
        "stdout: {}\nstderr: {}",
        output.stdout, output.stderr
    );
    let view = parse_json(&output);
    let names = |list: &str| -> Vec<&str> {
        view["env"][list]
            .as_array()
            .unwrap()
            .iter()
            .map(|name| name.as_str().unwrap())
            .collect()
    };
    assert!(!names("read").contains(&"FALLOW_PRODUCTION"), "{view:#}");
    assert!(names("ignored").contains(&"FALLOW_PRODUCTION"), "{view:#}");
    assert!(
        output
            .stderr
            .contains("Note: The value of FALLOW_PRODUCTION is not a bool"),
        "{}",
        output.stderr
    );
    assert!(!output.stdout.contains("maybe"), "{}", output.stdout);

    let quiet = config(
        &tmp,
        &["--resolved", "--quiet"],
        &[("FALLOW_PRODUCTION", "maybe")],
    );
    assert!(!quiet.stderr.contains("Note:"), "{}", quiet.stderr);
}

#[test]
fn resolved_view_of_one_analysis_rejects_only_and_skip() {
    let tmp = project(&[]);
    for (for_command, flag) in [
        ("dead-code", "--only-analyses"),
        ("duplication", "--only-analyses"),
        ("health", "--skip-analyses"),
    ] {
        let output = config(
            &tmp,
            &[
                "--resolved",
                "--for",
                for_command,
                flag,
                "health",
                "--format",
                "json",
            ],
            &[],
        );
        assert_eq!(
            output.code, 2,
            "{for_command} {flag}\nstdout: {}\nstderr: {}",
            output.stdout, output.stderr
        );
        let error = parse_json(&output);
        assert_eq!(error["error"], true, "{error:#}");
        assert!(
            error["message"].as_str().unwrap().contains(flag),
            "{error:#}"
        );
    }
    let audit = config(
        &tmp,
        &["--resolved", "--for", "audit", "--only-analyses", "health"],
        &[],
    );
    assert_eq!(audit.code, 0, "{}", audit.stderr);
}

#[test]
fn resolved_view_rejects_an_invalid_type_aware_requirement() {
    let tmp = project(&[]);
    let env = [("FALLOW_TYPE_AWARE_REQUIRE", "bogus")];
    let analysis = run_fallow_raw_with_env(
        &[
            "dead-code",
            "--root",
            tmp.path().to_str().unwrap(),
            "--format",
            "json",
        ],
        &env,
    );
    assert_eq!(analysis.code, 2, "{}", analysis.stdout);
    let message = &parse_json(&analysis)["message"];
    assert_eq!(
        message,
        "FALLOW_TYPE_AWARE_REQUIRE must be best-effort or complete"
    );
    for format in ["human", "json"] {
        let output = config(&tmp, &["--resolved", "--format", format], &env);
        assert_eq!(output.code, analysis.code, "{}", output.stdout);
        let error = parse_json(&output);
        assert_eq!(error["error"], true);
        assert_eq!(&error["message"], message);
    }
}

#[test]
fn resolved_view_names_the_winning_type_aware_requirement() {
    let tmp = project(&[]);
    let require = |args: &[&str], env: &[(&str, &str)]| {
        let output = config(&tmp, args, env);
        assert_eq!(output.code, 0, "{}", output.stderr);
        let view = parse_json(&output);
        let setting = &view["settings"]["type_aware"];
        assert_eq!(setting["value"], args.contains(&"--type-aware"));
        view["settings"]["type_aware_require"].clone()
    };
    let args = ["--resolved"];
    let default = require(&args, &[]);
    assert_eq!(default["value"], "best-effort");
    assert_eq!(default["source"]["kind"], "default");

    fs::write(
        tmp.path().join(".fallowrc.json"),
        r#"{"typeAware":{"require":"best-effort"}}"#,
    )
    .unwrap();
    let file = require(&args, &[]);
    assert_eq!(file["value"], "best-effort");
    assert_eq!(
        file["source"],
        serde_json::json!({
            "kind": "config-file", "file": ".fallowrc.json", "key": "typeAware.require"
        })
    );

    let name = "FALLOW_TYPE_AWARE_REQUIRE";
    let env = require(&args, &[(name, "complete")]);
    assert_eq!(env["value"], "complete");
    assert_eq!(
        env["source"],
        serde_json::json!({"kind": "environment", "name": name})
    );

    let flag = require(
        &[
            "--resolved",
            "--format",
            "json",
            "--type-aware",
            "--type-aware-require",
            "complete",
        ],
        &[(name, "bogus")],
    );
    assert_eq!(flag["value"], "complete");
    assert_eq!(
        flag["source"],
        serde_json::json!({
            "kind": "given", "origin": {"kind": "flag", "name": "--type-aware-require"}
        })
    );
}

#[test]
fn duplication_ignores_type_aware_variables_in_the_run_and_its_view() {
    let tmp = project(&[("index.ts", "export const n = 1;")]);
    let root = tmp.path().to_str().unwrap();
    let env = [
        ("FALLOW_TYPE_AWARE", "1"),
        ("FALLOW_TYPE_AWARE_REQUIRE", "bogus"),
        ("FALLOW_TYPE_AWARE_PROJECTS", "tsconfig.json"),
    ];
    for (command, selection) in [
        (&["duplication"][..], ["--for", "duplication"]),
        (
            &["--only-analyses", "duplication"][..],
            ["--only-analyses", "duplication"],
        ),
    ] {
        let run = run_fallow_raw_with_env(
            &[command, &["--root", root, "--format", "json"]].concat(),
            &env,
        );
        assert_eq!(run.code, 0, "{}", run.stdout);
        let output = config(&tmp, &["--resolved", selection[0], selection[1]], &env);
        assert_eq!(output.code, run.code, "{}", output.stdout);
        let view = parse_json(&output);
        let settings = &view["settings"];
        assert_eq!(settings["type_aware"]["value"], false);
        assert_eq!(settings["type_aware_require"]["value"], "best-effort");
        assert_eq!(
            settings["type_aware_projects"]["value"],
            serde_json::json!([])
        );
        for (name, _) in env {
            assert!(
                view["env"]["ignored"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|entry| entry == name),
                "{view:#}"
            );
        }
    }
}

#[test]
fn resolved_view_rejects_an_explicit_option_without_a_type_aware_pass() {
    let tmp = project(&[]);
    for args in [
        &["--resolved", "--for", "duplication", "--type-aware"][..],
        &[
            "--resolved",
            "--only-analyses",
            "duplication",
            "--type-aware",
        ],
        &[
            "--resolved",
            "--for",
            "audit",
            "--only-analyses",
            "health",
            "--type-aware",
        ],
    ] {
        let output = config(&tmp, args, &[]);
        assert_eq!(output.code, 2, "{args:?} {}", output.stdout);
        let error = parse_json(&output);
        assert!(
            error["message"]
                .as_str()
                .unwrap()
                .contains("--type-aware has no effect"),
            "{error:#}"
        );
    }
}

#[test]
fn resolved_view_checks_the_same_configured_projects_as_dead_code() {
    let tmp = project(&[
        (
            ".fallowrc.json",
            r#"{"typeAware":{"enabled":true,"projects":["tsconfig.json","missing.json"]}}"#,
        ),
        ("tsconfig.json", "{}"),
    ]);
    let analysis = run_fallow_raw_with_env(
        &[
            "dead-code",
            "--root",
            tmp.path().to_str().unwrap(),
            "--format",
            "json",
        ],
        &[],
    );
    let view = config(&tmp, &["--resolved"], &[]);
    assert_eq!(analysis.code, 2, "{}", analysis.stdout);
    assert_eq!(view.code, analysis.code, "{}", view.stdout);
    let error = parse_json(&view);
    assert_eq!(error["message"], parse_json(&analysis)["message"]);
    assert!(error["message"].as_str().unwrap().contains("missing.json"));
    for args in [
        &["--resolved", "--no-type-aware"][..],
        &["--resolved", "--for", "duplication"],
        &["--resolved", "--only-analyses", "duplication"],
    ] {
        let skipped = config(&tmp, args, &[]);
        assert_eq!(skipped.code, 0, "{args:?} {}", skipped.stdout);
    }
}

#[test]
fn resolved_view_shows_the_winning_project_list_relative_to_the_root() {
    let tmp = project(&[
        (
            ".fallowrc.json",
            r#"{"typeAware":{"enabled":true,"projects":["missing.json"]}}"#,
        ),
        ("tsconfig.json", "{}"),
    ]);
    let links = TempDir::new().unwrap();
    for root in roots_with_link(&tmp, &links) {
        let path = root.join("tsconfig.json");
        let output = run_fallow_raw_with_env(
            &[
                "config",
                "show",
                "--root",
                root.to_str().unwrap(),
                "--resolved",
                "--type-aware-project",
                path.to_str().unwrap(),
            ],
            &[("FALLOW_TYPE_AWARE_PROJECTS", "other.json")],
        );
        assert_eq!(output.code, 0, "{}", output.stdout);
        assert_eq!(
            parse_json(&output)["settings"]["type_aware_projects"],
            serde_json::json!({
                "value": ["tsconfig.json"],
                "scope": "global",
                "source": {"kind": "given", "origin": {"kind": "flag", "name": "--type-aware-project"}}
            }),
            "root: {}",
            root.display()
        );
    }
}

#[test]
fn resolved_view_reports_default_production_when_config_omits_it() {
    let default_source = serde_json::json!({ "kind": "default", "rule": "production-off" });

    for (filename, content) in [
        (".fallowrc.json", r#"{"rules":{"unused-export":"warn"}}"#),
        ("fallow.toml", "entry = [\"src/index.ts\"]\n"),
    ] {
        let tmp = project(&[(filename, content)]);
        let output = config(&tmp, &["--resolved"], &[]);
        assert_eq!(
            output.code, 0,
            "{filename}\nstdout: {}\nstderr: {}",
            output.stdout, output.stderr
        );
        let view = parse_json(&output);
        for analysis in ["dead_code", "duplication", "health"] {
            assert_eq!(
                view["analyses"][analysis]["production"]["value"], false,
                "{filename} {analysis}\n{view:#}"
            );
            assert_eq!(
                view["analyses"][analysis]["production"]["source"], default_source,
                "{filename} {analysis}\n{view:#}"
            );
        }
    }
}

#[test]
fn resolved_view_cites_config_for_explicit_production_false_and_partial_object() {
    let default_source = serde_json::json!({ "kind": "default", "rule": "production-off" });

    let explicit_false = project(&[(".fallowrc.json", r#"{"production":false}"#)]);
    let output = config(&explicit_false, &["--resolved"], &[]);
    assert_eq!(output.code, 0, "{}", output.stderr);
    let view = parse_json(&output);
    let global_source = serde_json::json!({
        "kind": "config-file",
        "file": ".fallowrc.json",
        "key": "production",
    });
    for analysis in ["dead_code", "duplication", "health"] {
        assert_eq!(view["analyses"][analysis]["production"]["value"], false);
        assert_eq!(
            view["analyses"][analysis]["production"]["source"], global_source,
            "{analysis}\n{view:#}"
        );
    }

    let partial = project(&[(".fallowrc.json", r#"{"production":{"health":true}}"#)]);
    let output = config(&partial, &["--resolved"], &[]);
    assert_eq!(output.code, 0, "{}", output.stderr);
    let view = parse_json(&output);
    assert_eq!(view["analyses"]["health"]["production"]["value"], true);
    assert_eq!(
        view["analyses"]["health"]["production"]["source"],
        serde_json::json!({
            "kind": "config-file",
            "file": ".fallowrc.json",
            "key": "production.health",
        })
    );
    for analysis in ["dead_code", "duplication"] {
        assert_eq!(view["analyses"][analysis]["production"]["value"], false);
        assert_eq!(
            view["analyses"][analysis]["production"]["source"], default_source,
            "{analysis}\n{view:#}"
        );
    }

    let explicit_per_analysis_false =
        project(&[(".fallowrc.json", r#"{"production":{"deadCode":false}}"#)]);
    let output = config(&explicit_per_analysis_false, &["--resolved"], &[]);
    assert_eq!(output.code, 0, "{}", output.stderr);
    let view = parse_json(&output);
    assert_eq!(view["analyses"]["dead_code"]["production"]["value"], false);
    assert_eq!(
        view["analyses"]["dead_code"]["production"]["source"],
        serde_json::json!({
            "kind": "config-file",
            "file": ".fallowrc.json",
            "key": "production.deadCode",
        })
    );
    for analysis in ["duplication", "health"] {
        assert_eq!(view["analyses"][analysis]["production"]["value"], false);
        assert_eq!(
            view["analyses"][analysis]["production"]["source"], default_source,
            "{analysis}\n{view:#}"
        );
    }
}

#[test]
fn resolved_view_attributes_production_to_supplying_file_in_extends_chain() {
    let default_source = serde_json::json!({ "kind": "default", "rule": "production-off" });

    let inherited_global = project(&[
        ("base.json", r#"{"production":true}"#),
        (".fallowrc.json", r#"{"extends":"./base.json"}"#),
    ]);
    let output = config(&inherited_global, &["--resolved"], &[]);
    assert_eq!(output.code, 0, "{}", output.stderr);
    let view = parse_json(&output);
    let base_global = serde_json::json!({
        "kind": "config-file",
        "file": "base.json",
        "key": "production",
    });
    for analysis in ["dead_code", "duplication", "health"] {
        assert_eq!(view["analyses"][analysis]["production"]["value"], true);
        assert_eq!(
            view["analyses"][analysis]["production"]["source"], base_global,
            "{analysis}\n{view:#}"
        );
    }

    let split_extends = project(&[
        ("base.json", r#"{"production":{"deadCode":true}}"#),
        (
            ".fallowrc.json",
            r#"{"extends":"./base.json","production":{"health":true}}"#,
        ),
    ]);
    let output = config(&split_extends, &["--resolved"], &[]);
    assert_eq!(output.code, 0, "{}", output.stderr);
    let view = parse_json(&output);
    assert_eq!(view["analyses"]["dead_code"]["production"]["value"], true);
    assert_eq!(
        view["analyses"]["dead_code"]["production"]["source"],
        serde_json::json!({
            "kind": "config-file",
            "file": "base.json",
            "key": "production.deadCode",
        })
    );
    assert_eq!(view["analyses"]["health"]["production"]["value"], true);
    assert_eq!(
        view["analyses"]["health"]["production"]["source"],
        serde_json::json!({
            "kind": "config-file",
            "file": ".fallowrc.json",
            "key": "production.health",
        })
    );
    assert_eq!(
        view["analyses"]["duplication"]["production"]["value"],
        false
    );
    assert_eq!(
        view["analyses"]["duplication"]["production"]["source"],
        default_source
    );
}

#[test]
fn resolved_view_preserves_env_and_flag_production_precedence_with_config_file() {
    let tmp = project(&[(".fallowrc.json", r#"{"production":false}"#)]);

    let from_env = config(&tmp, &["--resolved"], &[("FALLOW_PRODUCTION", "true")]);
    assert_eq!(from_env.code, 0, "{}", from_env.stderr);
    let view = parse_json(&from_env);
    for analysis in ["dead_code", "duplication", "health"] {
        assert_eq!(view["analyses"][analysis]["production"]["value"], true);
        assert_eq!(
            view["analyses"][analysis]["production"]["source"],
            serde_json::json!({ "kind": "environment", "name": "FALLOW_PRODUCTION" }),
            "{analysis}\n{view:#}"
        );
    }

    let from_flag = config(
        &tmp,
        &["--resolved", "--production"],
        &[("FALLOW_PRODUCTION", "false")],
    );
    assert_eq!(from_flag.code, 0, "{}", from_flag.stderr);
    let view = parse_json(&from_flag);
    for analysis in ["dead_code", "duplication", "health"] {
        assert_eq!(view["analyses"][analysis]["production"]["value"], true);
        assert_eq!(
            view["analyses"][analysis]["production"]["source"],
            serde_json::json!({
                "kind": "given",
                "origin": { "kind": "flag", "name": "--production" }
            }),
            "{analysis}\n{view:#}"
        );
    }
}
