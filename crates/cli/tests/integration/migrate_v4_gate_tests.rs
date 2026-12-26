//! A gate that failed a v3 run must fail after `fallow migrate v4`, or the
//! migration must print the step that keeps it.

use crate::common::{CommandOutput, parse_json, run_fallow_raw};
use serde_json::{Value, json};
use std::fs;
use tempfile::TempDir;

const V3_TEST_PATTERN: [&str; 1] = ["**/*.test.*"];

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
        json!({
            "audit": {"failOnFindings": true},
            "rules": {"introduced-clone-group": "off"},
            "overrides": [{"files": ["tests/**"], "rules": {"introduced-clone-group": "warn"}}],
        }),
    ];
    for gate in gates {
        let dir = project(Some(&gate), "fallow audit");
        fs::write(dir.path().join("sample.test.ts"), "export const t = 1;\n").unwrap();
        migrate(&dir);
        let section = &read(&dir, ".fallowrc.json")["duplication"];
        assert_eq!(section["tests"]["ignore"], false, "{gate}");
        assert_eq!(section["ignore"], json!(V3_TEST_PATTERN), "{gate}");
        let again = parse_json(&migrate(&dir));
        assert_eq!(again["changes"], json!([]), "{gate}");
    }
    let config = json!({"audit": {"failOnWarnings": true, "dupes": false}});
    let dir = project(Some(&config), "fallow audit");
    migrate(&dir);
    assert!(read(&dir, ".fallowrc.json").get("duplication").is_none());
}

#[test]
fn gate_steps_use_the_live_patterns_of_the_governed_root() {
    // Direction 1: root script runs `--root packages/a` and `--root packages/b`.
    // Root has `*.test.ts`, both packages have only `*.spec.ts`. After migrating
    // `packages/a`, root migration must not ask `packages/a` to add `**/*.test.*`,
    // and for unsettled `packages/b` it must name only `**/*.spec.*`.
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let pkg_a = root.join("packages/a");
    let pkg_b = root.join("packages/b");
    fs::create_dir_all(&pkg_a).unwrap();
    fs::create_dir_all(&pkg_b).unwrap();
    fs::write(root.join("r.test.ts"), "export const r = 1;\n").unwrap();
    fs::write(pkg_a.join("a.spec.ts"), "export const a = 1;\n").unwrap();
    fs::write(pkg_b.join("b.spec.ts"), "export const b = 1;\n").unwrap();
    fs::write(
        root.join(".fallowrc.json"),
        r#"{"duplication":{"tests":{"ignore":true}}}"#,
    )
    .unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name":"mono","scripts":{"gate-a":"fallow dupes --fail-on-issues --root packages/a","gate-b":"fallow duplication --fail-on-findings --root packages/b"}}"#,
    )
    .unwrap();
    fs::write(
        pkg_a.join(".fallowrc.json"),
        r#"{"duplicates":{"threshold":5}}"#,
    )
    .unwrap();
    fs::write(
        pkg_b.join(".fallowrc.json"),
        r#"{"duplication":{"mode":"exact","threshold":5}}"#,
    )
    .unwrap();

    let pkg_mig = run_fallow_raw(&[
        "migrate",
        "v4",
        "--write",
        "--quiet",
        "--format",
        "json",
        "--root",
        pkg_a.to_str().unwrap(),
    ]);
    assert_eq!(pkg_mig.code, 0, "{}", pkg_mig.stdout);
    let pkg_cfg: Value =
        serde_json::from_str(&fs::read_to_string(pkg_a.join(".fallowrc.json")).unwrap()).unwrap();
    assert_eq!(pkg_cfg["duplication"]["ignore"], json!(["**/*.spec.*"]));

    let root_mig = migrate(&dir);
    let root_notes = notes(&root_mig);
    assert!(
        !root_notes
            .iter()
            .any(|note| note.contains("packages/a/.fallowrc.json")),
        "settled packages/a must not get a step: {root_notes:?}"
    );
    let pkg_b_note = root_notes
        .iter()
        .find(|note| note.contains("packages/b/.fallowrc.json"))
        .unwrap_or_else(|| panic!("unsettled packages/b must get a step: {root_notes:?}"));
    assert!(
        pkg_b_note.contains("**/*.spec.*") && !pkg_b_note.contains("**/*.test.*"),
        "packages/b step must use packages/b live patterns only: {pkg_b_note}"
    );

    // Direction 2: running migrate inside `packages/a` below a shared root
    // config with a script-only threshold must advise the root's live patterns.
    let dir2 = TempDir::new().unwrap();
    let root2 = dir2.path();
    let pkg2 = root2.join("packages/a");
    fs::create_dir_all(&pkg2).unwrap();
    fs::write(root2.join("r.test.ts"), "export const r = 1;\n").unwrap();
    fs::write(pkg2.join("a.spec.ts"), "export const a = 1;\n").unwrap();
    fs::write(
        root2.join(".fallowrc.json"),
        r#"{"duplication":{"mode":"exact"}}"#,
    )
    .unwrap();
    fs::write(
        pkg2.join("package.json"),
        r#"{"name":"a","scripts":{"gate":"fallow duplication --threshold 5"}}"#,
    )
    .unwrap();
    let pkg2_mig = run_fallow_raw(&[
        "migrate",
        "v4",
        "--quiet",
        "--format",
        "json",
        "--root",
        pkg2.to_str().unwrap(),
    ]);
    assert_eq!(pkg2_mig.code, 0, "{}", pkg2_mig.stdout);
    let pkg2_notes = notes(&pkg2_mig).join("\n");
    assert!(
        pkg2_notes.contains("**/*.test.*") && pkg2_notes.contains("**/*.spec.*"),
        "shared config advice must include both root live patterns: {pkg2_notes}"
    );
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
        ("timeout 9 fallow", true, true),
        ("timeout 9 fallow > result.txt", true, true),
        ("timeout 9 fallow app", true, true),
        ("fallow . health", true, false),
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
        "timeout 9 npm install fallow --save-dev",
        "timeout 9 yarn workspace fallow build",
        "echo fallow health",
        "fallow --version",
    ] {
        assert_eq!(severity_step(None, script), None, "{script}");
    }
    let explicit = json!({"rules": {"complexity": "warn"}});
    assert_eq!(severity_step(Some(&explicit), "fallow health"), None);
    let boundaries = json!({"boundaries": {"zones": [], "rules": []}});
    assert_eq!(
        severity_step(Some(&boundaries), "fallow architecture"),
        None
    );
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
            "fallow . security --ci",
            "fallow . security --candidates --ci",
            false,
        ),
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
    let dir = project(Some(&json!({})), "fallow security --ci --root app");
    fs::create_dir(dir.path().join("app")).unwrap();
    fs::write(dir.path().join("app/.fallowrc.json"), "{}").unwrap();
    let output = migrate(&dir);
    assert!(output.stdout.contains("in `app/.fallowrc.json`"));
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
    // The command reads another config, which selects the matches.
    let inline = "security = { candidates = [\"security-sinks\"] }";
    for (file, text) in [
        ("alt.json", config.to_string()),
        ("alt.toml", inline.to_owned()),
    ] {
        let script_before = format!("fallow security --ci --config {file}");
        let dir = project(None, &script_before);
        fs::write(dir.path().join(file), text).unwrap();
        fs::write(dir.path().join(".gitignore"), file).unwrap();
        let output = migrate(&dir);
        assert_eq!(script(&dir), script_before);
        assert!(!output.stdout.contains("gate on security candidates"));
    }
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
    let config = json!({"audit": {"dupes": false, "failOnWarnings": true}});
    assert!(has_step(Some(&config), "fallow audit --only dupes"));
    assert!(!has_step(Some(&config), "fallow audit"));
}

/// The lines of an npm lockfile that name the `fallow` package.
const NPM_LOCKFILE: &str = "{\n  \"packages\": {\n    \"node_modules/fallow\": {\n      \"bin\": {\n        \"fallow\": \"bin/fallow\"\n      }\n    }\n  }\n}\n";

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
            "// fallow audit is a gate\nspawnSync('npx', [\n  'fallow',\n  'audit',\n  '--base', base,\n])\nexecSync(\"npx fallow audit\")\nspawnSync('fallow', ['--format', 'json', 'audit'])\nconsole.log(\"fallow audit\")\n",
        ),
        ("Makefile", "gate:\n\t@npx fallow audit\n"),
        ("docs/gate.md", "Run `npx fallow audit`.\n"),
        (
            ".vscode/launch.json",
            "{\n  // tool: gate\n  \"runtimeExecutable\": \"npx\",\n  \"runtimeArgs\": [\"fallow\", \"audit\"]\n}\n",
        ),
        (
            "deno.json",
            "{\n  \"tasks\": {\n    \"include\": \"./node_modules/.bin/fallow\",\n    \"help\": \"fallow audit\"\n  }\n}\n",
        ),
        (
            "lint.json",
            "{\n  \"*.ts\": [\"./node_modules/.bin/fallow\"],\n  \".ignore\": \"fallow audit\"\n}\n",
        ),
        (
            "nx.json",
            "{\n  \"inputs\": [\n    { \"runtime\": \"fallow audit\" }\n  ]\n}\n",
        ),
        (
            "renovate.json",
            "{\n  \"extends\": [\"github>acme/fallow\"]\n}\n",
        ),
        (
            "turbo.json",
            "{\n  \"tasks\": {\n    \"build\": {\n      \"dependsOn\": [\"fallow\", \"audit\"],\n      \"inputs\": [\"./docs/fallow audit\"]\n    }\n  }\n}\n",
        ),
        (
            "reports/health.json",
            "{\n  \"kind\": \"health\",\n  \"schema_version\": 1,\n  \"elapsed_ms\": 5,\n  \"next_steps\": [\n    { \"command\": \"fallow audit\" }\n  ]\n}\n",
        ),
        ("CODEOWNERS", "/docs/fallow @acme/docs\n"),
        ("package-lock.json", NPM_LOCKFILE),
        ("npm-shrinkwrap.json", NPM_LOCKFILE),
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
        "scripts/gate.mjs:8",
        "scripts/gate.sh:3",
        ".vscode/launch.json:4",
        "deno.json:3",
        "deno.json:4",
        "lint.json:2",
        "lint.json:3",
        "nx.json:3",
    ] {
        assert!(severity.contains(place), "{place}: {severity}");
    }
    assert!(!severity.contains("gate.mjs:1"), "{severity}");
    assert!(!severity.contains("gate.mjs:9"), "{severity}");
    assert!(!severity.contains("gate.md"), "{severity}");
    for data in [
        "CODEOWNERS",
        "npm-shrinkwrap.json",
        "package-lock.json",
        "renovate.json",
        "reports/health.json",
        "turbo.json",
    ] {
        assert!(!severity.contains(data), "{data}: {severity}");
    }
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
        "fallow health -rapp",
        "fallow health -capp/.fallowrc.json",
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
        (
            ".gitlab-ci.yml",
            "gate:\n  before_script: [cd app]\n  script: [npx fallow health]\n",
        ),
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
        ".gitlab-ci.yml:3",
    ] {
        assert!(step.contains(text), "{text}: {step}");
    }
}

#[test]
fn each_dead_code_gate_gets_the_architecture_command_of_its_project() {
    let step = |dir: &TempDir| {
        notes(&migrate(dir))
            .into_iter()
            .find(|note| note.contains("moved cycles"))
    };
    for (script, command) in [
        ("timeout 9 fallow dead-code", "`fallow architecture`"),
        ("timeout 9 fallow . dead-code", "`fallow architecture`"),
        ("timeout 9 fallow 2>&1 dead-code", "`fallow architecture`"),
        (
            "timeout 9 fallow dead-code --root app",
            "`fallow architecture --root app`",
        ),
        (
            "timeout 9 fallow dead-code --root \"my app\"",
            "`fallow architecture --root 'my app'`",
        ),
        (
            "timeout 9 fallow dead-code && fallow architecture --report-only",
            "`fallow architecture`",
        ),
        (
            "test -n \"$1\" && fallow architecture || timeout 9 fallow dead-code",
            "`fallow architecture`",
        ),
    ] {
        let step = step(&project(None, script)).unwrap_or_else(|| panic!("{script}"));
        assert!(step.contains(command), "{script}: {step}");
    }
    let covered = "timeout 9 fallow dead-code && fallow architecture";
    assert_eq!(step(&project(None, covered)), None);
    let dir = project(None, "timeout 9 fallow dead-code");
    let package = json!({"name": "app", "scripts": {
        "gate": "timeout 9 fallow dead-code",
        "other": "fallow architecture",
        "last": "timeout 9 fallow dead-code",
    }, "config": {"check": "fallow architecture"}});
    let text = serde_json::to_string_pretty(&package).unwrap();
    fs::write(dir.path().join("package.json"), text).unwrap();
    assert!(
        step(&dir)
            .unwrap()
            .contains("package.json:4, package.json:6")
    );
    fs::write(dir.path().join("package.json"), package.to_string()).unwrap();
    assert!(step(&dir).is_some());
    fs::write(
        dir.path().join("Cargo.toml"),
        "repository = \"https://github.com/fallow-rs/fallow\"\n",
    )
    .unwrap();
    assert!(!step(&dir).unwrap().contains("Cargo.toml"));
}

#[test]
fn a_limit_of_the_config_gets_a_step_without_a_command() {
    let step = |config: &Value| {
        notes(&migrate(&project(Some(config), "echo ok")))
            .into_iter()
            .find(|note| note.contains("configures these checks"))
    };
    let mut config = json!({"health": {"maxFileLines": 5}});
    let text = step(&config).expect("a step for the limit");
    assert!(text.contains(r#""long-file":"error""#), "{text}");
    config["rules"] = json!({"long-file": "warn"});
    assert_eq!(step(&config), None);
    assert_eq!(step(&json!({"boundaries": {"rules": []}})), None);
}

#[test]
fn the_file_set_comes_before_the_conversion_of_a_baseline() {
    let dir = project(None, "fallow dupes --baseline old.json --fail-on-issues");
    fs::write(dir.path().join("old.json"), r#"{"clone_groups":[]}"#).unwrap();
    let notes = notes(&migrate(&dir));
    let position = |text: &str| notes.iter().position(|note| note.contains(text)).unwrap();
    assert!(position("fail on duplication") < position("--baseline old.json`"));
}

#[test]
fn a_duplication_job_with_the_v4_names_still_gets_the_note_about_its_gate() {
    let step = "jobs:\n  a:\n    steps:\n      - uses: fallow-rs/fallow@PIN\n        with:\n          command: duplication\n";
    let job = "a:\n  extends: .fallow\n  variables:\n    FALLOW_COMMAND: duplication\n";
    let workflow = ".github/workflows/ci.yml";
    for (file, text, has_note) in [
        (workflow, step.replace("PIN", "v3"), true),
        (workflow, step.replace("PIN", "v4"), false),
        (
            workflow,
            format!(
                "{}          findings-gate: false\n",
                step.replace("PIN", "v3")
            ),
            false,
        ),
        (".gitlab-ci.yml", job.to_owned(), true),
        (
            ".gitlab-ci.yml",
            format!("{job}    FALLOW_FAIL_ON_FINDINGS: \"true\"\n"),
            false,
        ),
    ] {
        let dir = project(None, "echo ok");
        let path = dir.path().join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, &text).unwrap();
        let notes = notes(&migrate(&dir));
        let found = notes
            .iter()
            .any(|note| note.starts_with(file) && note.contains("failed on any clone group"));
        assert_eq!(found, has_note, "{text}: {notes:?}");
    }
}

#[test]
fn only_a_command_that_always_runs_covers_the_architecture_gate() {
    let dead_code = "timeout 9 fallow dead-code";
    let steps = |second: &str| {
        format!(
            "jobs:\n  a:\n    steps:\n      - run: {dead_code}\n      - run: fallow architecture\n{second}"
        )
    };
    for (file, text, has_step) in [
        (
            ".gitlab-ci.yml",
            format!("a:\n  script: [{dead_code}]\nb:\n  script: [fallow architecture]\n"),
            true,
        ),
        (
            ".gitlab-ci.yml",
            format!("a:\n  script:\n    - {dead_code}\n    - fallow architecture\n"),
            false,
        ),
        (".github/workflows/ci.yml", steps(""), false),
        (
            ".github/workflows/ci.yml",
            steps("        if: github.ref_name == 'main'\n"),
            true,
        ),
        (
            "gate.sh",
            format!(
                "set -e\nif [ \"$1\" ]; then\n  fallow architecture\nelse\n  {dead_code}\nfi\n"
            ),
            true,
        ),
        (
            "gate.sh",
            format!("set -e\n{dead_code}\nfallow architecture\n"),
            false,
        ),
        (
            "gate.sh",
            format!("fallow architecture\n{dead_code}\n"),
            true,
        ),
        (
            "gate.sh",
            format!("fallow architecture\nset -e\n{dead_code}\n"),
            true,
        ),
        (
            "gate.sh",
            format!("set -e\n{dead_code}\necho \"$(fallow architecture)\"\n"),
            true,
        ),
        (
            "gate.mjs",
            "execSync(full ? 'fallow architecture' : 'fallow dead-code')\n".to_owned(),
            true,
        ),
        (
            ".github/workflows/ci.yml",
            format!(
                "jobs:\n  a:\n    steps:\n      - run: &gate {dead_code}\n  b:\n    steps:\n      - run: *gate\n      - run: fallow architecture\n"
            ),
            true,
        ),
    ] {
        let dir = project(None, "echo ok");
        let path = dir.path().join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, &text).unwrap();
        let found = notes(&migrate(&dir))
            .iter()
            .any(|note| note.contains("moved cycles") && note.contains(file));
        assert_eq!(found, has_step, "{text}");
    }
}

#[test]
fn a_call_in_the_code_gets_a_step_and_a_text_does_not() {
    for (code, has_step) in [
        ("spawnSync('fallow', [])", true),
        ("spawnSync('fallow', args)", true),
        (
            "spawnSync('fallow', ['app', 'health'], { stdio: 'inherit' })",
            true,
        ),
        ("spawnSync(\n  'fallow',\n  ['app', 'health'],\n)", true),
        ("execSync('fallow app health')", true),
        ("execSync('fallow\thealth')", true),
        ("require('./runner.cjs').run('fallow health')", true),
        (
            "console.log('fallow'); spawnSync('fallow', ['health'])",
            true,
        ),
        ("export const gate = 'fallow health'", true),
        ("spawnSync('npm', ['install', 'fallow', 'knip'])", false),
        ("export const title = 'fallow health'", false),
        ("const gate = 'fallow health'", false),
        ("export const note = 'fallow audit is a command'", false),
        ("console.log(\n  'fallow health')", false),
    ] {
        let dir = project(None, "echo ok");
        fs::write(dir.path().join("gate.mjs"), code).unwrap();
        let found = notes(&migrate(&dir))
            .iter()
            .any(|note| note.contains("failed on such a finding in v3"));
        assert_eq!(found, has_step, "{code}");
    }
}

#[test]
fn a_gitlab_job_starts_in_the_directory_of_the_job_that_it_extends() {
    for text in [
        ".base:\n  before_script: [cd app]\ngate:\n  extends: .base\n  script: [fallow health]\n",
        ".a:\n  script: [fallow health]\n.b:\n  extends: .a\ngate:\n  extends: [.b]\n  before_script:\n    - cd app\n",
        "gate:\n  before_script: [cd app]\n  script: [pwd, fallow]\n",
        "default:\n  before_script: [cd lib]\ngate:\n  inherit: {default: [image]}\n  script: [cd app, fallow health]\n",
    ] {
        let dir = project(None, "echo ok");
        fs::create_dir(dir.path().join("app")).unwrap();
        fs::write(dir.path().join("app/.fallowrc.json"), "{}").unwrap();
        fs::write(dir.path().join(".gitlab-ci.yml"), text).unwrap();
        let notes = notes(&migrate(&dir));
        assert!(
            notes.iter().any(|note| note.contains(".gitlab-ci.yml:")
                && note.contains("values in `app/.fallowrc.json`")),
            "{text}: {notes:?}"
        );
    }
}

#[test]
fn a_call_with_another_directory_gets_a_step_for_the_config_that_it_reads() {
    let rules = json!({"rules": {"complexity": "error", "complexity-crap": "error"}});
    for (code, text) in [
        (
            "spawnSync('fallow', ['health'], { cwd: 'app' })",
            "in the config that the command reads",
        ),
        (
            r#"execSync("fallow dead-code --root \"my app\"")"#,
            "`fallow architecture --root 'my app'`",
        ),
    ] {
        let dir = project(Some(&rules), "echo ok");
        fs::write(dir.path().join("gate.mjs"), code).unwrap();
        let notes = notes(&migrate(&dir));
        assert!(
            notes
                .iter()
                .any(|note| note.contains("gate.mjs:1") && note.contains(text)),
            "{code}: {notes:?}"
        );
    }
}

/// The step for the gates that counted near matches in v3.
fn near_step(config: &Value, script: &str, workflow: &str) -> Option<String> {
    let dir = project(Some(config), script);
    let folder = dir.path().join(".github/workflows");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("ci.yml"), workflow).unwrap();
    notes(&migrate(&dir))
        .into_iter()
        .find(|note| note.contains("does not count near matches"))
}

#[test]
fn each_gate_that_counted_near_matches_gets_a_step() {
    let near = json!({"duplicates": {"near": true}});
    let step = |inputs: &str| {
        format!(
            "jobs:\n  a:\n    steps:\n      - uses: fallow-rs/fallow@v3\n        with:\n{inputs}"
        )
    };
    for script in [
        "fallow dupes --threshold 5",
        "fallow --ci",
        "fallow health --min-score 80 --no-findings-gate",
    ] {
        let text = near_step(&near, script, "").expect(script);
        assert!(text.contains("package.json:1"), "{script}: {text}");
    }
    for inputs in [
        "          command: health\n          min-score: 80\n",
        "          command: dupes\n          threshold: 5\n          fail-on-issues: false\n",
    ] {
        let text = near_step(&near, "echo ok", &step(inputs)).expect(inputs);
        assert!(text.contains("ci.yml:4"), "{inputs}: {text}");
    }
    for script in [
        "fallow dupes",
        "fallow dupes --threshold 5 --report-only",
        "fallow --format json --dupes-threshold 5",
        "fallow audit --brief --fail-on-warnings",
    ] {
        assert_eq!(near_step(&near, script, ""), None, "{script}");
    }
    let inputs = "          command: dupes\n          fail-on-issues: False\n";
    assert_eq!(near_step(&near, "echo ok", &step(inputs)), None);
    let off = json!({"duplicates": {"threshold": 5}});
    assert_eq!(near_step(&off, "fallow dupes", ""), None);
}

#[test]
fn the_check_for_near_matches_names_the_config_of_the_gate() {
    let script = "fallow dupes --config fallow.ci.json --near --threshold 5";
    let dir = project(None, script);
    let config = json!({"duplication": {"minTokens": 20}}).to_string();
    fs::write(dir.path().join("fallow.ci.json"), config).unwrap();
    let notes = notes(&migrate(&dir));
    let command = "`fallow duplication --config fallow.ci.json --near --format json";
    assert!(notes.iter().any(|note| note.contains(command)), "{notes:?}");

    let near = json!({"duplicates": {"near": true, "threshold": 5}});
    let dir = project(Some(&near), "echo ok");
    let package = dir.path().join("packages/app");
    fs::create_dir_all(&package).unwrap();
    let workspaces = json!({"name": "app", "workspaces": ["packages/*"]});
    fs::write(dir.path().join("package.json"), workspaces.to_string()).unwrap();
    let manifest = json!({"name": "a", "scripts": {"gate": "fallow dupes"}});
    fs::write(package.join("package.json"), manifest.to_string()).unwrap();
    let root = package.to_str().unwrap();
    let output = run_fallow_raw(&["migrate", "v4", "--format", "json", "--root", root]);
    let command = "`fallow duplication --near --format json";
    assert!(output.stdout.contains(command), "{}", output.stdout);
}

/// The save commands for the baselines whose settings differ from the options
/// of a command.
fn save_steps(output: &CommandOutput) -> Vec<String> {
    notes(output)
        .into_iter()
        .filter(|note| note.contains("other settings than its options"))
        .filter_map(|note| {
            let (_, rest) = note.split_once("run `fallow ")?;
            Some(rest.split_once('`')?.0.to_owned())
        })
        .collect()
}

#[test]
fn the_printed_save_repairs_the_baseline_of_a_command_with_options() {
    // A migration of Fallow 3.59 also records these two settings.
    let files = json!({"duplication": {"ignoreSymlinks": false, "tests": {"ignore": false}}});
    for (script, config) in [
        (
            "fallow duplication --min-tokens 20 --baseline base.json",
            json!({}),
        ),
        (
            "fallow duplication --min-tokens 20",
            json!({"baselines": {"duplication": "base.json"}}),
        ),
        (
            "fallow health --crap-coverage measured --baseline base.json",
            json!({}),
        ),
        (
            "fallow duplication --min-tokens 20 --baseline base.json",
            files,
        ),
        (
            "fallow duplication --no-ignore-symlinks --baseline base.json",
            json!({"duplication": {"tests": {"ignore": false}}}),
        ),
    ] {
        let dir = project(Some(&config), script);
        let root = dir.path().to_str().unwrap().to_owned();
        fs::write(dir.path().join("index.js"), "console.log(1);\n").unwrap();
        let run = |command: &str| {
            let words = command.split(' ').map(str::to_owned);
            let args: Vec<String> = words.chain(["--root".into(), root.clone()]).collect();
            run_fallow_raw(&args.iter().map(String::as_str).collect::<Vec<_>>()).code
        };
        let gate = script.strip_prefix("fallow ").unwrap();
        let analysis = gate.split(' ').next().unwrap();
        let base = dir.path().join("base.json");
        let save = format!(
            "{analysis} --no-baseline --save-baseline {}",
            base.display()
        );
        assert_eq!(run(&save), 0, "{save}");
        let steps = save_steps(&migrate(&dir));
        assert_eq!(steps.len(), 1, "{script}: {steps:?}");
        let path = base.display().to_string();
        assert_eq!(run(&steps[0].replace("base.json", &path)), 0, "{steps:?}");
        assert_eq!(run(&gate.replace("base.json", &path)), 0, "{gate}");

        // The next migration has no step, and it keeps the saved options.
        let saved = fs::read_to_string(&base).unwrap();
        assert_eq!(save_steps(&migrate(&dir)), Vec::<String>::new(), "{script}");
        assert_eq!(run("migrate v4 --write --baseline base.json"), 0);
        assert_eq!(fs::read_to_string(&base).unwrap(), saved, "{script}");
    }
}

#[test]
fn the_save_step_reads_the_inputs_of_a_wrapper_and_the_path_of_the_config() {
    let config = json!({"baselines": {"duplication": "base.json"}});
    let save = |dir: &TempDir, command: &str, file: &str| {
        let path = dir.path().join(file).display().to_string();
        let root = dir.path().to_str().unwrap();
        let args = [command, "--no-baseline", "--save-baseline", &path, "--root"];
        assert_eq!(run_fallow_raw(&[&args[..], &[root]].concat()).code, 0);
    };
    for (path, count) in [(".fallowrc.json", 1), ("./.fallowrc.json", 1), ("$C", 0)] {
        let script = format!("fallow duplication --config {path} --min-tokens 20");
        let dir = project(Some(&config), &script);
        save(&dir, "duplication", "base.json");
        assert_eq!(save_steps(&migrate(&dir)).len(), count, "{path}");
    }
    let workflow = |dir: &TempDir, inputs: &str| {
        let workflows = dir.path().join(".github/workflows");
        fs::create_dir_all(&workflows).unwrap();
        let step = "jobs:\n  a:\n    steps:\n      - uses: fallow-rs/fallow@v4\n        with:\n          production: true\n";
        let text = format!("{step}          {inputs}\n");
        fs::write(workflows.join("ci.yml"), text).unwrap();
    };
    for (inputs, analysis) in [
        ("baseline: my base.json", "dead-code"),
        ("baseline: my base.json", "duplication"),
        (
            "command: audit\n          baseline: my base.json",
            "dead-code",
        ),
        (
            "command: dead-code\n          baseline: my base.json",
            "dead-code",
        ),
    ] {
        let dir = project(Some(&json!({})), "echo ok");
        save(&dir, analysis, "my base.json");
        workflow(&dir, inputs);
        let steps = save_steps(&migrate(&dir));
        let expected =
            format!("{analysis} --production --save-baseline 'my base.json' --report-only");
        assert_eq!(steps, [expected], "{inputs}");
    }

    // The file of the wrapper has no duplication section, so this analysis
    // reads the baseline of the config.
    for inputs in [
        "baseline: ci.json",
        "command: audit\n          baseline: ci.json",
    ] {
        let dir = project(Some(&config), "echo ok");
        save(&dir, "duplication", "base.json");
        save(&dir, "dead-code", "ci.json");
        workflow(&dir, inputs);
        let expected = [
            "dead-code --production --save-baseline ci.json --report-only",
            "duplication --production --save-baseline base.json --report-only",
        ];
        assert_eq!(save_steps(&migrate(&dir)), expected, "{inputs}");
    }

    // V4 stops at a file without a section for the run, so it does not read
    // the baseline of the config.
    for (inputs, steps) in [
        ("baseline: v3.json", 0),
        ("only-analyses: duplication\n          baseline: ci.json", 0),
        (
            "only-analyses: architecture,duplication\n          baseline: ci.json",
            1,
        ),
    ] {
        let dir = project(Some(&config), "echo ok");
        save(&dir, "duplication", "base.json");
        save(&dir, "dead-code", "ci.json");
        fs::write(dir.path().join("v3.json"), r#"{"unused_files":[]}"#).unwrap();
        workflow(&dir, inputs);
        assert_eq!(save_steps(&migrate(&dir)).len(), steps, "{inputs}");
    }
}
