//! `requested-rule-off`: an explicit rule flag asks for a rule that the
//! config sets to `off`, so the requested check does not run (issue #4067).
//!
//! The note never changes a finding or an exit code. Each "no entry" test also
//! has a positive control, because a build without the note reports no entry
//! on every input.

use std::path::Path;

use serde_json::{Value, json};

use crate::common::{CommandOutput, parse_analysis, run_fallow_raw};

fn write(root: &Path, path: &str, content: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("create directory");
    std::fs::write(path, content).expect("write file");
}

fn set_config(root: &Path, config: &Value) {
    write(root, ".fallowrc.json", &config.to_string());
}

fn run(root: &Path, args: &[&str]) -> CommandOutput {
    let root = root.to_string_lossy();
    let mut all = vec![args[0], "--root", root.as_ref()];
    all.extend_from_slice(&args[1..]);
    run_fallow_raw(&all)
}

fn json_run(root: &Path, args: &[&str]) -> Value {
    let mut all = args.to_vec();
    all.extend_from_slice(&["--format", "json", "--quiet"]);
    parse_analysis(&run(root, &all))
}

/// `(rule, flag)` of each `requested-rule-off` entry.
fn entries(envelope: &Value) -> Vec<(String, String)> {
    envelope["workspace_diagnostics"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|diagnostic| diagnostic["kind"] == "requested-rule-off")
        .map(|diagnostic| {
            (
                diagnostic["rule"].as_str().expect("rule").to_owned(),
                diagnostic["flag"].as_str().expect("flag").to_owned(),
            )
        })
        .collect()
}

fn entry(rule: &str, flag: &str) -> (String, String) {
    (rule.to_owned(), flag.to_owned())
}

const NOTE: &str = "Note: unused-dependency is off in config, so --only-rules unused-deps did not check \
                    it. Set the rule to \"error\" or \"warn\" to run this check.";

/// The project of the finding: `left-pad` is declared and nothing imports it.
fn issue_project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temporary project");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"repro","private":true,"type":"module","main":"src/index.js",
            "dependencies":{"left-pad":"1.3.0"}}"#,
    );
    write(root, "src/index.js", "export const a = 1;\n");
    write(
        root,
        "node_modules/left-pad/package.json",
        r#"{"name":"left-pad","version":"1.3.0"}"#,
    );
    set_config(root, &json!({ "rules": { "unused-dependency": "off" } }));
    dir
}

#[test]
fn finding_repro_prints_one_note_and_keeps_the_exit_code() {
    let dir = issue_project();
    let output = run(dir.path(), &["dead-code", "--only-rules", "unused-deps"]);
    assert_eq!(output.code, 0, "{}", output.stderr);
    let notes: Vec<&str> = output
        .stderr
        .lines()
        .filter(|line| line.contains("did not check"))
        .collect();
    assert_eq!(notes, vec![NOTE], "{}", output.stderr);

    let quiet = run(
        dir.path(),
        &["dead-code", "--only-rules", "unused-deps", "--quiet"],
    );
    assert_eq!(quiet.code, 0);
    assert!(!quiet.stderr.contains("did not check"), "{}", quiet.stderr);

    set_config(dir.path(), &json!({}));
    let control = run(dir.path(), &["dead-code", "--only-rules", "unused-deps"]);
    assert_eq!(control.code, 1, "the rule on finds the unused package");
    assert!(
        !control.stderr.contains("did not check"),
        "{}",
        control.stderr
    );
}

#[test]
fn finding_repro_reaches_the_json_envelope() {
    let dir = issue_project();
    let output = run(
        dir.path(),
        &[
            "dead-code",
            "--only-rules",
            "unused-deps",
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(output.code, 0, "{}", output.stderr);
    let envelope = parse_analysis(&output);
    assert_eq!(envelope["total_findings"], 0);
    let diagnostic = envelope["workspace_diagnostics"]
        .as_array()
        .expect("workspace_diagnostics")
        .iter()
        .find(|diagnostic| diagnostic["kind"] == "requested-rule-off")
        .expect("one requested-rule-off entry");
    assert_eq!(diagnostic["rule"], "unused-dependency");
    assert_eq!(diagnostic["flag"], "--only-rules unused-deps");
    assert_eq!(diagnostic["path"], ".");
    assert_eq!(
        diagnostic["message"],
        "unused-dependency is off in config, so --only-rules unused-deps did not check it. Set the rule \
         to \"error\" or \"warn\" to run this check."
    );
    assert!(
        diagnostic.get("degrades_analysis").is_none(),
        "the run measured what the config asked for: {diagnostic}"
    );
}

#[test]
fn a_run_without_a_flag_reports_no_entry() {
    let dir = issue_project();
    let root = dir.path();
    assert!(entries(&json_run(root, &["dead-code"])).is_empty());
    assert!(
        entries(&json_run(
            root,
            &["dead-code", "--only-rules", "unused-file"]
        ))
        .is_empty()
    );
    let human = run(root, &["dead-code"]);
    assert!(!human.stderr.contains("did not check"), "{}", human.stderr);
    let combined = json_run(root, &["--only-analyses", "dead-code"]);
    assert!(
        entries(&combined).is_empty(),
        "the bare combined run selects no rule: {combined}"
    );
    assert_eq!(
        entries(&json_run(
            root,
            &["dead-code", "--only-rules", "unused-deps"]
        )),
        vec![entry("unused-dependency", "--only-rules unused-deps")],
        "positive control"
    );
}

#[test]
fn only_the_unused_rules_fire_for_unused_deps() {
    let dir = issue_project();
    let root = dir.path();
    set_config(
        root,
        &json!({ "rules": {
            "unused-dependency": "off",
            "unused-dev-dependency": "off",
            "unused-optional-dependency": "off",
            "type-only-dependency": "off",
            "test-only-dependency": "off",
            "dev-dependency-in-production": "off",
        }}),
    );
    assert_eq!(
        entries(&json_run(
            root,
            &["dead-code", "--only-rules", "unused-deps"]
        )),
        vec![
            entry("unused-dependency", "--only-rules unused-deps"),
            entry("unused-dev-dependency", "--only-rules unused-deps"),
            entry("unused-optional-dependency", "--only-rules unused-deps"),
        ]
    );
}

#[test]
fn placement_diagnostics_follow_the_selector_and_production_mode() {
    let dir = issue_project();
    let root = dir.path();
    set_config(
        root,
        &json!({ "rules": {
            "type-only-dependency": "off",
            "test-only-dependency": "off",
            "dev-dependency-in-production": "off",
        }}),
    );
    let output = run(root, &["dead-code", "--only-rules", "unused-deps"]);
    assert_eq!(output.code, 1, "the unused package still fails the run");
    assert!(
        !output.stderr.contains("did not check"),
        "{}",
        output.stderr
    );
    assert!(
        entries(&json_run(
            root,
            &["dead-code", "--only-rules", "unused-deps"]
        ))
        .is_empty()
    );

    for (mode, key) in [
        ("--production", "type-only-dependency"),
        ("--no-production", "test-only-dependency"),
    ] {
        assert_eq!(
            entries(&json_run(
                root,
                &["dead-code", "--only-rules", "misplaced-deps", mode]
            )),
            vec![
                entry(key, "--only-rules misplaced-deps"),
                entry(
                    "dev-dependency-in-production",
                    "--only-rules misplaced-deps"
                )
            ]
        );
    }
}

/// Production mode forces two rules off in the resolved config. The config
/// does not say that, and setting them on changes nothing, so a note is false.
#[test]
fn production_mode_stays_silent_about_the_rules_it_forces_off() {
    let dir = issue_project();
    let root = dir.path();
    set_config(root, &json!({}));
    let flag = ["dead-code", "--only-rules", "unused-deps", "--production"];
    assert!(entries(&json_run(root, &flag)).is_empty());

    set_config(root, &json!({ "production": { "deadCode": true } }));
    assert!(
        entries(&json_run(
            root,
            &["dead-code", "--only-rules", "unused-deps"]
        ))
        .is_empty()
    );

    set_config(
        root,
        &json!({ "rules": {
            "unused-dependency": "off",
            "unused-dev-dependency": "off",
            "unused-optional-dependency": "off",
        }}),
    );
    assert_eq!(
        entries(&json_run(root, &flag)),
        vec![entry("unused-dependency", "--only-rules unused-deps")],
        "a rule that the user set off still fires"
    );

    set_config(
        root,
        &json!({
            "production": { "deadCode": true },
            "rules": { "unused-dependency": "off", "unused-dev-dependency": "off" },
        }),
    );
    assert_eq!(
        entries(&json_run(
            root,
            &["dead-code", "--only-rules", "unused-deps"]
        )),
        vec![entry("unused-dependency", "--only-rules unused-deps")],
    );
}

/// A `--file` run drops dependency findings, so a rule at `error` would still
/// check nothing. The note would give a false remedy there.
#[test]
fn a_file_run_skips_the_dependency_note_only() {
    let dir = issue_project();
    let root = dir.path();
    set_config(
        root,
        &json!({ "rules": { "unused-dependency": "off", "unused-export": "off" } }),
    );
    let file = ["--file", "src/index.js"];
    let mut args = vec![
        "dead-code",
        "--only-rules",
        "unused-deps",
        "--only-rules",
        "unused-export",
    ];
    assert_eq!(
        entries(&json_run(root, &args)),
        vec![
            entry("unused-export", "--only-rules unused-export"),
            entry("unused-dependency", "--only-rules unused-deps"),
        ],
    );
    args.extend_from_slice(&file);
    assert_eq!(
        entries(&json_run(root, &args)),
        vec![entry("unused-export", "--only-rules unused-export")],
    );
}

fn suppression_project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temporary project");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"repro","private":true,"type":"module","main":"src/index.js"}"#,
    );
    write(
        root,
        "src/index.js",
        "// fallow-ignore-next-line unused-export\nexport const used = 1;\nconsole.log(used);\n",
    );
    dir
}

#[test]
fn stale_suppressions_fires_only_for_its_own_rule() {
    let dir = suppression_project();
    let root = dir.path();
    let flag = ["dead-code", "--only-rules", "suppressions"];

    let selected = |names| {
        let report = crate::common::parse_json(&run(
            root,
            &[
                "dead-code",
                "--only-rules",
                names,
                "--format",
                "json",
                "--quiet",
            ],
        ));
        assert!(entries(&report).is_empty());
        let mut rules = report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|finding| finding["rule"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>();
        rules.sort();
        rules
    };
    assert_eq!(selected("stale-suppression"), ["stale-suppression"]);
    assert_eq!(
        selected("missing-suppression-reason"),
        ["missing-suppression-reason"]
    );
    let both = ["missing-suppression-reason", "stale-suppression"];
    assert_eq!(selected("suppressions"), ["stale-suppression"]);
    assert_eq!(selected("suppressions,missing-suppression-reason"), both);
    assert_eq!(
        selected("stale-suppression,missing-suppression-reason"),
        both
    );

    set_config(
        root,
        &json!({ "rules": {
            "stale-suppression": "off",
            "missing-suppression-reason": "error",
        }}),
    );
    assert_eq!(
        entries(&json_run(root, &flag)),
        vec![entry("stale-suppression", "--only-rules suppressions")],
    );

    set_config(
        root,
        &json!({ "rules": { "missing-suppression-reason": "off" } }),
    );
    assert!(entries(&json_run(root, &flag)).is_empty());
    assert_eq!(
        entries(&json_run(
            root,
            &["dead-code", "--only-rules", "missing-suppression-reason"]
        )),
        vec![entry(
            "missing-suppression-reason",
            "--only-rules missing-suppression-reason"
        )]
    );
    set_config(root, &json!({ "rules": { "stale-suppression": "off" } }));
    let human = run(root, &flag);
    assert_eq!(human.code, 0, "{}", human.stderr);
    assert!(
        human.stderr.contains(
            "Note: stale-suppression is off in config, so --only-rules suppressions did not check it."
        ),
        "{}",
        human.stderr
    );
}

#[test]
fn health_and_security_report_explicitly_disabled_requests() {
    let dir = issue_project();
    let root = dir.path();
    for (command, code, group) in [
        ("health", "high-cyclomatic-complexity", "complexity"),
        ("health", "untested-export", "coverage-gaps"),
        ("health", "invalid-threshold-override", "suppressions"),
        ("security", "sql-injection", "security-sinks"),
        ("security", "hardcoded-secret", "security-sinks"),
    ] {
        set_config(root, &json!({"rules":{code:"off"}}));
        for name in [code, group] {
            let args = [command, "--only-rules", name];
            let json = crate::common::parse_json(&run(
                root,
                &[command, "--only-rules", name, "--format", "json", "--quiet"],
            ));
            let expected = if name == group && code == "hardcoded-secret" {
                vec![]
            } else {
                vec![entry(code, &format!("--only-rules {name}"))]
            };
            assert_eq!(entries(&json), expected, "{args:?}");
            let human = run(root, &args);
            assert_eq!(human.code, 0, "{}", human.stderr);
            assert_eq!(
                human.stderr.matches("did not check").count(),
                expected.len(),
                "{args:?} {}",
                human.stderr
            );
        }
    }
}

/// A detector flag or a command is one request for its whole family.
#[test]
fn a_family_request_reports_one_entry_only_when_every_rule_is_off() {
    let dir = issue_project();
    let root = dir.path();
    let off = |names: &[&str]| {
        let rules: serde_json::Map<String, Value> = names
            .iter()
            .map(|name| ((*name).to_owned(), json!("off")))
            .collect();
        json!({ "rules": rules })
    };
    for (args, flag, all, part) in [
        (
            ["health", "--coverage-gaps"].as_slice(),
            "--coverage-gaps",
            ["coverage-gaps"].as_slice(),
            "untested-export",
        ),
        (
            &["health", "--complexity"],
            "--complexity",
            &["complexity"],
            "long-file",
        ),
        (&["health"], "fallow health", &["complexity"], "long-file"),
        (
            &["security"],
            "fallow security",
            &["security-sinks", "server-leaks"],
            "security-sinks",
        ),
    ] {
        set_config(root, &off(&[part]));
        assert!(entries(&json_run(root, args)).is_empty(), "{args:?}");
        set_config(root, &json!({}));
        assert!(entries(&json_run(root, args)).is_empty(), "{args:?}");

        set_config(root, &off(all));
        let envelope = json_run(root, args);
        let found = entries(&envelope);
        assert_eq!(found.len(), 1, "{args:?} {found:?}");
        assert_eq!(found[0].1, flag);
        let diagnostic = envelope["workspace_diagnostics"]
            .as_array()
            .expect("workspace_diagnostics")
            .iter()
            .find(|diagnostic| diagnostic["kind"] == "requested-rule-off")
            .expect("one entry");
        let codes: Vec<&str> = all
            .iter()
            .flat_map(|group| {
                fallow_types::rules::rule_group(group)
                    .expect("rule group")
                    .iter()
            })
            .map(|rule| rule.descriptor().code)
            .collect();
        let mut listed: Vec<&str> = diagnostic["rules"]
            .as_array()
            .expect("rules")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        listed.sort_unstable();
        let mut expected = codes;
        expected.sort_unstable();
        assert_eq!(listed, expected, "{args:?}");
        let human = run(root, args);
        assert_eq!(human.code, 0, "{}", human.stderr);
        assert_eq!(
            human.stderr.matches("did not check").count(),
            1,
            "{args:?} {}",
            human.stderr
        );
    }
    set_config(root, &off(&["complexity"]));
    assert!(!entries(&json_run(root, &["health"])).is_empty());
    let combined = json_run(root, &["--only-analyses", "health"]);
    assert!(
        entries(&combined).is_empty(),
        "a combined run makes no family request: {combined}"
    );
}

/// A path override turns a security or complexity rule on for its files, so
/// the check runs and a note is false.
#[test]
fn a_path_override_that_runs_the_rule_removes_the_note() {
    let dir = issue_project();
    let root = dir.path();
    for (command, group, rest) in [
        ("security", "security-sinks", "server-leaks"),
        ("health", "complexity", "coverage-gaps"),
    ] {
        let mut config = json!({ "rules": { group: "off", rest: "off" } });
        set_config(root, &config);
        assert!(!entries(&json_run(root, &[command])).is_empty());
        let selected = [command, "--only-rules", group];
        assert!(!entries(&json_run(root, &selected)).is_empty());

        let raise = |files: &str| json!({ "files": [files], "rules": { group: "warn" } });
        config["overrides"] = json!([raise("src/**")]);
        set_config(root, &config);
        assert!(entries(&json_run(root, &[command])).is_empty());
        assert!(entries(&json_run(root, &selected)).is_empty());

        let lowered = json!({ "files": ["src/**"], "rules": { group: "off" } });
        for overrides in [json!([raise("none/**")]), json!([raise("src/**"), lowered])] {
            config["overrides"] = overrides;
            set_config(root, &config);
            assert!(!entries(&json_run(root, &[command])).is_empty(), "{config}");
            assert!(!entries(&json_run(root, &selected)).is_empty(), "{config}");
        }
    }
}

/// Fallow checks each inline threshold comment, also with every complexity
/// rule off.
#[test]
fn an_inline_threshold_comment_removes_the_complexity_note() {
    let dir = issue_project();
    let root = dir.path();
    set_config(root, &json!({ "rules": { "complexity": "off" } }));
    assert!(!entries(&json_run(root, &["health", "--complexity"])).is_empty());
    std::fs::write(
        root.join("src/threshold.js"),
        "// fallow-override-threshold-next-line bogus=0\nexport const f = (a) => (a ? 1 : 0);\n",
    )
    .expect("write source");
    assert!(entries(&json_run(root, &["health", "--complexity"])).is_empty());
}

#[test]
fn only_unset_opt_ins_can_be_activated_by_name() {
    let dir = issue_project();
    let root = dir.path();
    for code in [
        "private-type-leak",
        "absent-component-prop",
        "deprecated-export-in-use",
        "test-only-export",
    ] {
        let args = ["dead-code", "--only-rules", code];
        set_config(root, &json!({}));
        assert!(entries(&json_run(root, &args)).is_empty(), "{code}");
        write(
            root,
            "base.json",
            &json!({"rules":{code:"off"}}).to_string(),
        );
        set_config(root, &json!({"extends":"./base.json"}));
        let report = json_run(root, &args);
        assert_eq!(
            entries(&report),
            vec![entry(code, &format!("--only-rules {code}"))]
        );
        let human = run(root, &args);
        assert_eq!(human.code, 0);
        assert_eq!(human.stderr.matches("did not check").count(), 1);
    }
}

/// The entries of a typed dead-code run that selects `code`.
fn typed_entries(root: &Path, code: &str) -> Vec<(String, String)> {
    use fallow_engine::programmatic::{AnalysisOptions, DeadCodeOptions};
    let requested =
        fallow_types::rules::resolve_rule_names([code], fallow_types::rules::RuleSurface::DeadCode)
            .expect("rule code");
    let output = fallow_engine::programmatic::run_dead_code(&DeadCodeOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            ..AnalysisOptions::default()
        },
        selection: fallow_types::finding_filter_set::Selection::Only(requested),
        ..DeadCodeOptions::default()
    })
    .expect("typed run");
    entries(
        &fallow_engine::programmatic::serialize_dead_code_programmatic_json(output)
            .expect("typed JSON"),
    )
}

/// The detector of these rules also starts when only an override turns the
/// rule on, so "did not check" is false.
#[test]
fn a_raised_override_of_a_dead_code_rule_removes_the_note() {
    let dir = issue_project();
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"repro","private":true,"type":"module","main":"src/index.js",
            "devDependencies":{"vitest":"4.0.0"}}"#,
    );
    write(
        root,
        "src/add.js",
        "export const add = (a, b) => a + b;\nexport const forTests = 1;\n",
    );
    write(
        root,
        "src/index.js",
        "import { add } from './add.js';\nconsole.log(add(1, 5), add(2, 5));\n\
         const pair = () => ({ a: 1, b: 2 }); console.log(pair().a);\n\
         const first = (o) => o.a; console.log(first({ a: 1, b: 2 }));\n",
    );
    write(
        root,
        "src/add.test.js",
        "import { it } from 'vitest';\nimport { forTests } from './add.js';\n\
         it('is empty', () => {});\nconsole.log(forTests);\n",
    );
    for code in [
        "low-signal-test",
        "constant-parameter",
        "unused-argument-key",
        "unused-return-key",
        "test-only-export",
    ] {
        let args = ["dead-code", "--only-rules", code];
        for (files, runs) in [("src/**", true), ("none/**", false)] {
            set_config(
                root,
                &json!({
                    "rules": { code: "off" },
                    "overrides": [{ "files": [files], "rules": { code: "warn" } }],
                }),
            );
            let envelope = json_run(root, &args);
            assert_eq!(
                envelope["total_findings"],
                i32::from(runs),
                "{code} {files}"
            );
            let expected = if runs {
                Vec::new()
            } else {
                vec![entry(code, &format!("--only-rules {code}"))]
            };
            assert_eq!(entries(&envelope), expected, "{code} {files}");
            assert_eq!(typed_entries(root, code), expected, "{code} {files}");
        }
    }

    // Production mode does not start the detector of a test rule.
    let code = "low-signal-test";
    set_config(
        root,
        &json!({
            "production": true,
            "rules": { code: "off" },
            "overrides": [{ "files": ["src/**"], "rules": { code: "warn" } }],
        }),
    );
    let expected = vec![entry(code, &format!("--only-rules {code}"))];
    let envelope = json_run(root, &["dead-code", "--only-rules", code]);
    assert_eq!(entries(&envelope), expected);
    assert_eq!(typed_entries(root, code), expected);
}

/// `fallow duplication` checks its own markers for each file, so an override
/// alone starts `stale-suppression` there.
#[test]
fn a_raised_override_of_a_duplication_marker_rule_removes_the_note() {
    use fallow_engine::programmatic::{AnalysisOptions, DuplicationOptions};
    let dir = issue_project();
    let root = dir.path();
    write(
        root,
        "src/index.js",
        "// fallow-ignore-file code-duplication\nexport const a = 1;\n",
    );
    let code = "stale-suppression";
    let args = ["duplication", "--only-rules", code];
    for (files, runs) in [("src/**", true), ("none/**", false)] {
        set_config(
            root,
            &json!({
                "rules": { code: "off" },
                "overrides": [{ "files": [files], "rules": { code: "warn" } }],
            }),
        );
        let envelope = json_run(root, &args);
        let expected = if runs {
            Vec::new()
        } else {
            vec![entry(code, &format!("--only-rules {code}"))]
        };
        assert_eq!(entries(&envelope), expected, "{files}");
        let requested = fallow_types::rules::resolve_rule_names(
            [code],
            fallow_types::rules::RuleSurface::Duplication,
        )
        .expect("rule code");
        let output = fallow_engine::programmatic::run_duplication(&DuplicationOptions {
            analysis: AnalysisOptions {
                root: Some(root.to_path_buf()),
                ..AnalysisOptions::default()
            },
            selection: fallow_types::finding_filter_set::Selection::Only(requested),
            ..DuplicationOptions::default()
        })
        .expect("typed run");
        let typed = fallow_engine::programmatic::serialize_duplication_programmatic_json(output)
            .expect("typed JSON");
        assert_eq!(entries(&typed), expected, "{files}");
    }
}

/// A top-level `off` stops the detector, also when an override raises the rule
/// for some files. So "did not check" stays true.
#[test]
fn a_raised_override_of_a_top_level_off_rule_keeps_the_note() {
    let dir = issue_project();
    let root = dir.path();
    write(root, "src/orphan.js", "export const lost = 1;\n");
    set_config(
        root,
        &json!({
            "rules": { "unused-file": "off" },
            "overrides": [{ "files": ["src/**"], "rules": { "unused-file": "error" } }],
        }),
    );
    let envelope = json_run(root, &["dead-code", "--only-rules", "unused-file"]);
    assert_eq!(envelope["unused_files"].as_array().map(Vec::len), Some(0));
    assert_eq!(
        entries(&envelope),
        vec![entry("unused-file", "--only-rules unused-file")]
    );
}

fn architecture_project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temporary project");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"repro","private":true,"type":"module","main":"src/a.js"}"#,
    );
    write(
        root,
        "src/a.js",
        "import { b } from './b.js';\nexport const a = b;\n",
    );
    write(
        root,
        "src/b.js",
        "import { a } from './a.js';\nexport const b = a;\n",
    );
    dir
}

#[test]
fn architecture_fires_only_for_an_explicit_selector() {
    let dir = architecture_project();
    let root = dir.path();
    set_config(
        root,
        &json!({ "rules": {
            "circular-dependency": "off",
            "boundary-violation": "off",
            "policy-violation": "off",
        }}),
    );
    assert!(
        entries(&json_run(root, &["architecture"])).is_empty(),
        "no selector asks for nothing"
    );
    assert_eq!(
        entries(&json_run(root, &["architecture", "--only-rules", "cycles"])),
        vec![entry("circular-dependency", "--only-rules cycles")],
    );
    assert_eq!(
        entries(&json_run(
            root,
            &["architecture", "--only-rules", "boundaries"]
        )),
        vec![entry("boundary-violation", "--only-rules boundaries")],
    );
    assert_eq!(
        entries(&json_run(
            root,
            &["architecture", "--only-rules", "policy-violation"]
        )),
        vec![entry("policy-violation", "--only-rules policy-violation")],
    );
    let human = run(root, &["architecture", "--only-rules", "cycles"]);
    assert_eq!(human.code, 0, "{}", human.stderr);
    assert!(
        human.stderr.contains(
            "Note: circular-dependency is off in config, so --only-rules cycles did not check it."
        ),
        "{}",
        human.stderr
    );

    set_config(root, &json!({}));
    let control = run(root, &["architecture", "--only-rules", "cycles"]);
    assert_eq!(control.code, 1, "the rule on finds the cycle");
}

#[test]
fn cycles_reports_each_rule_that_is_off() {
    let dir = architecture_project();
    let root = dir.path();
    set_config(
        root,
        &json!({ "rules": {
            "circular-dependency": "off",
            "re-export-cycle": "off",
            "package-cycle": "off",
        }}),
    );
    assert_eq!(
        entries(&json_run(root, &["architecture", "--only-rules", "cycles"])),
        vec![
            entry("circular-dependency", "--only-rules cycles"),
            entry("re-export-cycle", "--only-rules cycles"),
            entry("package-cycle", "--only-rules cycles"),
        ]
    );
}

#[test]
fn grouped_envelopes_keep_the_entry() {
    let dir = architecture_project();
    let root = dir.path();
    set_config(
        root,
        &json!({ "rules": { "circular-dependency": "off", "unused-export": "off" } }),
    );
    for (args, expected) in [
        (
            vec![
                "dead-code",
                "--only-rules",
                "unused-export",
                "--group-by",
                "directory",
            ],
            entry("unused-export", "--only-rules unused-export"),
        ),
        (
            vec![
                "architecture",
                "--only-rules",
                "cycles",
                "--group-by",
                "directory",
            ],
            entry("circular-dependency", "--only-rules cycles"),
        ),
    ] {
        assert_eq!(entries(&json_run(root, &args)), vec![expected], "{args:?}");
    }
}

/// The documented lean contract groups a kind into its first entry and `count`.
#[test]
fn a_lean_run_keeps_the_first_entry_and_the_count() {
    let dir = issue_project();
    let root = dir.path();
    set_config(
        root,
        &json!({ "rules": {
            "unused-dependency": "off",
            "unused-dev-dependency": "off",
        }}),
    );
    let envelope = json_run(
        root,
        &["dead-code", "--only-rules", "unused-deps", "--lean"],
    );
    let diagnostics = envelope["workspace_diagnostics"]
        .as_array()
        .expect("workspace_diagnostics");
    let grouped: Vec<&Value> = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic["kind"] == "requested-rule-off")
        .collect();
    assert_eq!(grouped.len(), 1, "{diagnostics:?}");
    assert_eq!(grouped[0]["rule"], "unused-dependency");
    assert_eq!(grouped[0]["count"], 2);
}

fn formats_project() -> tempfile::TempDir {
    let dir = issue_project();
    set_config(
        dir.path(),
        &json!({ "rules": { "unused-dependency": "off", "unused-dev-dependency": "off" } }),
    );
    dir
}

#[test]
fn sarif_has_a_notification_and_no_result() {
    let dir = formats_project();
    let output = run(
        dir.path(),
        &[
            "dead-code",
            "--only-rules",
            "unused-deps",
            "--format",
            "sarif",
            "--quiet",
        ],
    );
    assert_eq!(output.code, 0, "{}", output.stderr);
    let sarif = parse_analysis(&output);
    let run_entry = &sarif["runs"][0];
    assert_eq!(run_entry["results"].as_array().map(Vec::len), Some(0));
    let notifications = run_entry["invocations"][0]["toolConfigurationNotifications"]
        .as_array()
        .expect("notifications");
    let found: Vec<&Value> = notifications
        .iter()
        .filter(|notification| notification["descriptor"]["id"] == "requested-rule-off")
        .collect();
    assert_eq!(found.len(), 2, "{notifications:?}");
    assert_eq!(found[0]["level"], "note");
    assert_eq!(found[0]["properties"]["rule"], "unused-dependency");
    assert_eq!(found[0]["properties"]["flag"], "--only-rules unused-deps");
    assert!(
        found[0]["message"]["text"]
            .as_str()
            .expect("text")
            .contains("did not check it")
    );
}

const SECTION: &str = "## Requested checks that did not run";
const SECTION_LINE: &str =
    "- `unused-dependency` is off in config, so `--only-rules unused-deps` did not check it.";
const SECTION_END: &str = "Set each rule to \"error\" or \"warn\" to run the check.";

fn assert_section(text: &str, label: &str) {
    assert!(text.contains(SECTION), "{label}: {text}");
    assert!(text.contains(SECTION_LINE), "{label}: {text}");
    assert!(text.contains(SECTION_END), "{label}: {text}");
    assert!(
        !text.contains("Note: unused-dependency"),
        "{label}: one place per format: {text}"
    );
}

#[test]
fn markdown_formats_have_the_section() {
    let dir = formats_project();
    for format in [
        "markdown",
        "github-summary",
        "pr-comment-github",
        "pr-comment-gitlab",
        "review-github",
        "review-gitlab",
    ] {
        let output = run(
            dir.path(),
            &[
                "dead-code",
                "--only-rules",
                "unused-deps",
                "--format",
                format,
            ],
        );
        assert_eq!(output.code, 0, "{format}: {}", output.stderr);
        let text = if format.starts_with("review-") {
            parse_analysis(&output)["body"]
                .as_str()
                .expect("review body")
                .to_owned()
        } else {
            output.stdout.clone()
        };
        assert_section(&text, format);
        assert!(!output.stderr.contains("did not check"), "{format}");
    }
}

#[test]
fn stdout_formats_keep_stdout_and_print_the_note_on_stderr() {
    let dir = formats_project();
    let root = dir.path();
    for format in ["codeclimate", "compact", "github-annotations"] {
        let output = run(
            root,
            &[
                "dead-code",
                "--only-rules",
                "unused-deps",
                "--format",
                format,
            ],
        );
        assert_eq!(output.code, 0, "{format}: {}", output.stderr);
        assert!(!output.stdout.contains("did not check"), "{format}");
        assert!(output.stderr.contains(NOTE), "{format}: {}", output.stderr);
    }
    let code_climate = run(
        root,
        &[
            "dead-code",
            "--only-rules",
            "unused-deps",
            "--format",
            "codeclimate",
        ],
    );
    assert_eq!(code_climate.stdout.trim(), "[]");
}

#[test]
fn report_from_a_saved_envelope_states_the_same_entry() {
    let dir = formats_project();
    let root = dir.path();
    let saved = run(
        root,
        &[
            "dead-code",
            "--only-rules",
            "unused-deps",
            "--format",
            "json",
            "--quiet",
        ],
    );
    let from = root.join("saved.json");
    std::fs::write(&from, &saved.stdout).expect("write envelope");
    let from = from.to_string_lossy().into_owned();

    let markdown = run(root, &["report", "--from", &from, "--format", "markdown"]);
    assert_section(&markdown.stdout, "report markdown");

    let sarif = run(root, &["report", "--from", &from, "--format", "sarif"]);
    assert!(
        sarif.stdout.contains("requested-rule-off"),
        "{}",
        sarif.stdout
    );

    let stderr_format = run(
        root,
        &["report", "--from", &from, "--format", "codeclimate"],
    );
    assert!(
        stderr_format.stderr.contains(NOTE),
        "{}",
        stderr_format.stderr
    );
    let quiet = run(
        root,
        &[
            "report",
            "--from",
            &from,
            "--format",
            "codeclimate",
            "--quiet",
        ],
    );
    assert!(!quiet.stderr.contains("did not check"), "{}", quiet.stderr);
}

/// The typed route reads the same table as the CLI, so the same request gives
/// the same entries on both routes.
#[test]
fn the_cli_and_the_typed_route_report_the_same_entries() {
    let dir = issue_project();
    let root = dir.path();
    set_config(
        root,
        &json!({ "rules": {
            "unused-dependency": "off",
            "unused-dev-dependency": "off",
            "stale-suppression": "off",
            "circular-dependency": "off",
        }}),
    );
    let typed =
        |selection: fallow_types::finding_filter_set::Selection<fallow_types::rules::RuleSet>,
         production: bool| {
            entries(
                &fallow_engine::programmatic::serialize_dead_code_programmatic_json(
                    fallow_engine::programmatic::run_dead_code(
                        &fallow_engine::programmatic::DeadCodeOptions {
                            analysis: fallow_engine::programmatic::AnalysisOptions {
                                root: Some(root.to_path_buf()),
                                production_override: production.then_some(true),
                                ..fallow_engine::programmatic::AnalysisOptions::default()
                            },
                            selection,
                            ..fallow_engine::programmatic::DeadCodeOptions::default()
                        },
                    )
                    .expect("typed run"),
                )
                .expect("typed JSON"),
            )
        };
    let filters = |name: &str| {
        let selector = fallow_types::rules::Selector::from_registry_selector(name).expect(name);
        fallow_types::finding_filter_set::Selection::Only(selector.rules())
    };
    for (selector, args, production) in [
        (
            "unused-deps",
            vec!["dead-code", "--only-rules", "unused-deps"],
            false,
        ),
        (
            "unused-deps",
            vec!["dead-code", "--only-rules", "unused-deps", "--production"],
            true,
        ),
        (
            "stale-suppressions",
            vec!["dead-code", "--only-rules", "suppressions"],
            false,
        ),
    ] {
        let cli = entries(&json_run(root, &args));
        assert!(!cli.is_empty(), "{args:?}: positive control");
        assert_eq!(typed(filters(selector), production), cli, "{args:?}");
    }
    assert!(typed(fallow_types::finding_filter_set::Selection::Default, false).is_empty());

    let architecture = |cycles: bool| {
        entries(
            &fallow_engine::programmatic::serialize_architecture_programmatic_json(
                fallow_engine::programmatic::run_architecture(
                    &fallow_engine::programmatic::ArchitectureOptions {
                        analysis: fallow_engine::programmatic::AnalysisOptions {
                            root: Some(root.to_path_buf()),
                            ..fallow_engine::programmatic::AnalysisOptions::default()
                        },
                        selection:
                            fallow_types::finding_filter_set::Selection::from_architecture_flags(
                                cycles, false, false,
                            ),
                        ..fallow_engine::programmatic::ArchitectureOptions::default()
                    },
                )
                .expect("typed architecture run"),
            )
            .expect("typed architecture JSON"),
        )
    };
    assert_eq!(
        architecture(true),
        entries(&json_run(root, &["architecture", "--only-rules", "cycles"]))
    );
    assert_eq!(
        architecture(false),
        entries(&json_run(root, &["architecture"]))
    );
}
