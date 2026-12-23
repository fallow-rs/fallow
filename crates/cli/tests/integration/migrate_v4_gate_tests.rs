//! A gate that failed a v3 run must fail after `fallow migrate v4`, or the
//! migration must print the step that keeps it.

use crate::common::{CommandOutput, parse_json, run_fallow_raw};
use serde_json::{Value, json};
use std::fs;
use tempfile::TempDir;

const V3_FILES: [&str; 4] = [
    "**/*.test.*",
    "**/*.spec.*",
    "**/__tests__/**",
    "**/__mocks__/**",
];

fn project(config: Option<&Value>, script: &str) -> TempDir {
    let dir = TempDir::new().unwrap();
    let package = json!({"name": "app", "scripts": {"gate": script}});
    fs::write(dir.path().join("package.json"), package.to_string()).unwrap();
    if let Some(config) = config {
        fs::write(dir.path().join(".fallowrc.json"), config.to_string()).unwrap();
    }
    dir
}

fn migrate(dir: &TempDir) -> CommandOutput {
    let root = dir.path().to_str().unwrap();
    let output = run_fallow_raw(&[
        "migrate", "v4", "--write", "--quiet", "--format", "json", "--root", root,
    ]);
    assert_eq!(output.code, 0, "{}{}", output.stdout, output.stderr);
    output
}

fn notes(output: &CommandOutput) -> Vec<String> {
    serde_json::from_value(parse_json(output)["notes"].clone()).unwrap()
}

fn read(dir: &TempDir, file: &str) -> Value {
    serde_json::from_str(&fs::read_to_string(dir.path().join(file)).unwrap()).unwrap()
}

fn script(dir: &TempDir) -> String {
    read(dir, "package.json")["scripts"]["gate"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn each_duplication_gate_of_a_config_keeps_the_v3_file_set() {
    let gates = [
        json!({"rules": {"introduced-clone-group": "error"}}),
        json!({"rules": {"introduced-clone-groups": "error"}}),
        json!({"overrides": [{"files": ["tests/**"], "rules": {"introduced-clone-group": "error"}}]}),
        json!({"audit": {"failOnWarnings": true}}),
        json!({"audit": {"failOnFindings": true}}),
    ];
    for gate in gates {
        let dir = project(Some(&gate), "fallow audit");
        migrate(&dir);
        let section = &read(&dir, ".fallowrc.json")["duplication"];
        assert_eq!(section["tests"]["ignore"], false, "{gate}");
        assert_eq!(section["ignore"], json!(V3_FILES), "{gate}");
        let again = parse_json(&migrate(&dir));
        assert_eq!(again["changes"], json!([]), "{gate}");
    }
    let config = json!({"audit": {"failOnWarnings": true, "dupes": false}});
    let dir = project(Some(&config), "fallow audit");
    migrate(&dir);
    assert!(read(&dir, ".fallowrc.json").get("duplication").is_none());
}

#[test]
fn a_config_with_a_v4_section_gets_the_step_for_each_duplication_gate() {
    for (gate, name) in [
        (
            json!({"rules": {"introduced-clone-group": "error"}}),
            "rules.introduced-clone-group",
        ),
        (
            json!({"rules": {"code-duplication": "error"}}),
            "rules.code-duplication",
        ),
        (
            json!({"audit": {"failOnFindings": true}}),
            "audit.failOnFindings",
        ),
    ] {
        let mut config = gate;
        config["duplication"] = json!({"mode": "exact", "minTokens": 40});
        let dir = project(Some(&config), "fallow audit");
        let output = migrate(&dir);
        assert_eq!(read(&dir, ".fallowrc.json"), config);
        assert!(
            notes(&output)
                .iter()
                .any(|note| note.starts_with(".fallowrc.json: ")
                    && note.contains(name)
                    && note.contains("`duplication.tests.ignore` to `true`")),
            "{}",
            output.stdout
        );
    }
}

#[test]
fn a_worsened_gate_gets_the_complexity_severities_of_v3() {
    let cyclomatic = "high-cyclomatic-complexity";
    let cognitive = "high-cognitive-complexity";
    let crap = "high-crap-score";
    for (mut config, rules) in [
        (
            json!({}),
            json!({cyclomatic: "error", cognitive: "error", crap: "error"}),
        ),
        (
            json!({"rules": {"complexity-crap": "warn"}}),
            json!({cyclomatic: "error", cognitive: "error", crap: "warn"}),
        ),
        (
            json!({"rules": {"complexity": "off"}}),
            json!({"complexity": "off"}),
        ),
        (
            json!({"health": {"maxFileLines": 100}}),
            json!({cyclomatic: "error", cognitive: "error", crap: "error", "long-file": "error"}),
        ),
    ] {
        config["audit"] = json!({"worsened": "error"});
        let dir = project(Some(&config), "fallow audit");
        let output = migrate(&dir);
        assert_eq!(read(&dir, ".fallowrc.json")["rules"], rules, "{config}");
        assert!(
            !notes(&output)
                .iter()
                .any(|note| note.contains("package.json:1") && note.contains(crap)),
            "{}",
            output.stdout
        );
    }
}

/// The required step for a rule that v4 lowers, for one script.
fn severity_step(config: Option<&Value>, script: &str) -> Option<String> {
    let output = migrate(&project(config, script));
    notes(&output)
        .into_iter()
        .find(|note| note.contains("These commands failed on such a finding in v3"))
}

#[test]
fn a_command_that_gates_on_a_lowered_rule_gets_a_required_step() {
    let complexity = r#""high-cyclomatic-complexity":"error""#;
    let import = r#""unresolved-import":"error""#;
    for (script, has_complexity, has_import) in [
        ("fallow audit --base main", true, true),
        ("fallow audit --only health --base main", true, false),
        ("fallow audit --skip health --base main", false, true),
        ("fallow health", true, false),
        ("fallow health --min-severity high", true, false),
        ("fallow", true, true),
        ("fallow --only health", true, false),
        ("fallow check", false, true),
        ("fallow dead-code --unresolved-imports", false, true),
        ("timeout 9 fallow check --unresolved-imports", false, true),
        ("timeout 300 npx fallow health", true, false),
        ("sh -c 'npx fallow health'", true, false),
        (
            "if ! out=$(npx fallow health --format json); then exit 1; fi",
            true,
            false,
        ),
    ] {
        let step = severity_step(None, script).unwrap_or_else(|| panic!("{script}"));
        assert!(step.contains("package.json:1"), "{step}");
        assert_eq!(
            step.contains(complexity),
            has_complexity,
            "{script}: {step}"
        );
        assert_eq!(step.contains(import), has_import, "{script}: {step}");
        assert!(!step.contains("long-file"), "{step}");
        assert!(!step.contains("boundary"), "{step}");
    }
    for script in [
        "fallow health --score",
        "fallow health --report-only",
        "fallow health --fail-on-issues",
        "fallow audit --fail-on-warnings",
        "fallow --format json",
        "fallow dead-code --unused-exports",
        "timeout 9 fallow dead-code --unused-exports",
        "fallow dupes",
        "npm install fallow",
        "echo fallow health",
    ] {
        assert_eq!(severity_step(None, script), None, "{script}");
    }
    let explicit = json!({"rules": {"complexity": "warn"}});
    assert_eq!(severity_step(Some(&explicit), "fallow health"), None);
    let boundaries = json!({"boundaries": {"zones": [], "rules": []}});
    let step = severity_step(Some(&boundaries), "fallow architecture").unwrap();
    assert!(step.contains(r#""boundary-violation":"error""#), "{step}");
    assert!(!step.contains(import), "{step}");
}

#[test]
fn a_security_gate_keeps_the_v3_scope() {
    let gate = "fallow security --gate new --changed-since main";
    let kept = "fallow security --candidates --gate new --changed-since main";
    for (script_before, script_after, has_step) in [
        (gate, kept, false),
        (kept, kept, false),
        (
            "fallow security --ci",
            "fallow security --candidates --ci",
            false,
        ),
        (
            "fallow security --gate new --changed-since \"$BASE\"",
            "fallow security --gate new --changed-since \"$BASE\"",
            true,
        ),
        ("fallow security", "fallow security", false),
        (
            "fallow security survivors --candidates a.json --verdicts b.json",
            "fallow security survivors --candidates a.json --verdicts b.json",
            false,
        ),
        (
            "fallow security $ARGS --gate new",
            "fallow security $ARGS --gate new",
            true,
        ),
        (
            "npx fallow@3 security --gate new",
            "npx fallow@3 security --gate new",
            true,
        ),
        (
            "timeout 9 fallow security --gate new",
            "timeout 9 fallow security --gate new",
            true,
        ),
    ] {
        let dir = project(None, script_before);
        let output = migrate(&dir);
        assert_eq!(script(&dir), script_after);
        let step = notes(&output)
            .into_iter()
            .find(|note| note.contains("gate on security candidates"));
        assert_eq!(step.is_some(), has_step, "{script_before}: {step:?}");
        if let Some(step) = step {
            assert!(step.contains("package.json:1"), "{step}");
            assert!(step.contains("`--candidates`"), "{step}");
            assert!(step.contains("`security.candidates`"), "{step}");
        }
    }
    let config = json!({"security": {"candidates": ["security-sinks"]}});
    let dir = project(Some(&config), gate);
    migrate(&dir);
    assert_eq!(script(&dir), gate);
    let dir = project(
        Some(&json!({"rules": {"security-sink": "error"}})),
        "fallow security",
    );
    migrate(&dir);
    assert_eq!(script(&dir), "fallow security --candidates");
}

#[test]
fn each_command_with_a_duplication_gate_gets_the_step_for_its_files() {
    let has_step = |config: Option<&Value>, script: &str| {
        notes(&migrate(&project(config, script)))
            .iter()
            .any(|note| note.contains("fail on duplication") && note.contains("package.json:1"))
    };
    for script in [
        "fallow dupes --fail-on-issues",
        "fallow dupes --ci",
        "fallow --only dupes --fail-on-issues",
        "fallow audit --fail-on-warnings",
        "fallow duplication --fail-on-findings",
    ] {
        assert!(has_step(None, script), "{script}");
        let settled = json!({"duplication": {"tests": {"ignore": true}}});
        assert!(!has_step(Some(&settled), script), "{script}");
    }
    for script in ["fallow dupes", "fallow --skip dupes --ci", "fallow audit"] {
        assert!(!has_step(None, script), "{script}");
    }
}

#[test]
fn the_steps_name_the_commands_of_each_project_file() {
    let dir = project(None, "echo ok");
    for (file, text) in [
        (
            ".github/workflows/ci.yml",
            "jobs:\n  a:\n    steps:\n      - run: |\n          npm ci\n          npx fallow audit\n      - uses: fallow-rs/fallow@v3\n        with:\n          command: audit\n      - uses: fallow-rs/fallow@v3\n        with:\n          command: security\n          security-gate: new\n",
        ),
        (
            ".gitlab-ci.yml",
            "fallow:\n  extends: .fallow\n  variables:\n    FALLOW_COMMAND: audit\nb:\n  script:\n    - npx fallow audit\n",
        ),
        (
            "scripts/gate.sh",
            "#!/bin/sh\nset -e\nnpx fallow audit \\\n  --base main\n",
        ),
        (
            "scripts/gate.mjs",
            "// fallow audit is a gate\nspawnSync('npx', [\n  'fallow',\n  'audit',\n  '--base', base,\n])\nexecSync(\"npx fallow audit\")\n",
        ),
        ("Makefile", "gate:\n\t@npx fallow audit\n"),
        ("docs/gate.md", "Run `npx fallow audit`.\n"),
    ] {
        let path = dir.path().join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let notes = notes(&migrate(&dir));
    let step = |text: &str| notes.iter().find(|note| note.contains(text)).unwrap();
    let severity = step("These commands failed on such a finding in v3");
    for place in [
        ".github/workflows/ci.yml:6",
        ".github/workflows/ci.yml:7",
        ".gitlab-ci.yml:4",
        ".gitlab-ci.yml:7",
        "Makefile:2",
        "scripts/gate.mjs:3",
        "scripts/gate.mjs:7",
        "scripts/gate.sh:3",
    ] {
        assert!(severity.contains(place), "{place}: {severity}");
    }
    assert!(!severity.contains("gate.mjs:1"), "{severity}");
    assert!(!severity.contains("gate.md"), "{severity}");
    let security = step("gate on security candidates");
    assert!(
        security.contains(".github/workflows/ci.yml:10"),
        "{security}"
    );
}

#[test]
fn a_step_names_the_config_that_the_command_reads() {
    let root_config = json!({"rules": {"complexity": "error", "complexity-crap": "error"}});
    for script in [
        "cd app && fallow health",
        "(cd app && npx fallow health)",
        "fallow health --root app",
        "fallow health --config app/.fallowrc.json",
        "pnpm -C app exec fallow health",
    ] {
        let dir = project(Some(&root_config), script);
        fs::create_dir(dir.path().join("app")).unwrap();
        fs::write(dir.path().join("app/.fallowrc.json"), "{}").unwrap();
        let notes = notes(&migrate(&dir));
        let step = notes
            .iter()
            .find(|note| note.contains("These commands failed on such a finding in v3"))
            .unwrap_or_else(|| panic!("{script}: {notes:?}"));
        assert!(
            step.contains("values in `app/.fallowrc.json`"),
            "{script}: {step}"
        );
    }
    let dir = project(None, "echo ok");
    for (file, text) in [
        ("app/.fallowrc.json", "{}"),
        (
            "app/package.json",
            r#"{"scripts": {"gate": "fallow health"}}"#,
        ),
        (
            ".github/workflows/ci.yml",
            "jobs:\n  a:\n    steps:\n      - working-directory: ./app\n        run: |\n          npm ci\n          npx fallow health\n      - uses: fallow-rs/fallow@v3\n        with:\n          command: health\n          root: app\n",
        ),
        ("scripts/gate.sh", "#!/bin/sh\ncd app\nnpx fallow health\n"),
    ] {
        let path = dir.path().join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let notes = notes(&migrate(&dir));
    let steps: Vec<_> = notes
        .iter()
        .filter(|note| note.contains("These commands failed on such a finding in v3"))
        .collect();
    let [step] = steps.as_slice() else {
        panic!("{steps:?}");
    };
    for text in [
        "`app/.fallowrc.json`",
        "app/package.json:1",
        "ci.yml:7",
        "ci.yml:8",
        "scripts/gate.sh:3",
    ] {
        assert!(step.contains(text), "{text}: {step}");
    }
}
