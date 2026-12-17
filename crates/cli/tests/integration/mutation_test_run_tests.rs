//! `fallow mutation test-run`: the plan in the environment of the test
//! command, the exit code of the command, and the plain run when fallow
//! cannot plan. The command is a shell, so no test needs Node.

use std::fs;
use std::path::Path;

use super::common::{CommandOutput, commit_all, git, run_fallow_raw_in_dir};

/// A git project that declares Vitest, with one source file and one test.
fn vitest_project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    fs::write(
        root.join("package.json"),
        r#"{"name":"test-run","private":true,"type":"module","devDependencies":{"vitest":"4.1.0"}}"#,
    )
    .expect("package.json");
    fs::create_dir_all(root.join("src")).expect("src");
    fs::write(
        root.join("src/add.js"),
        "export const add = (a, b) => a + b;\n",
    )
    .expect("add.js");
    fs::write(
        root.join("src/add.test.js"),
        "import { expect, it } from \"vitest\";\nimport { add } from \"./add.js\";\nit(\"adds\", () => { expect(add(1, 2)).toBe(3); });\n",
    )
    .expect("add.test.js");
    fs::write(root.join(".gitignore"), "node_modules\n.fallow\n").expect(".gitignore");
    git(root, &["init", "-q"]);
    commit_all(root, "init");
    dir
}

#[test]
fn mutation_test_run_production_precedence() {
    let project = vitest_project();
    super::command_production_rule_tests::production_cases(
        project.path(),
        |mut cmd, production| {
            cmd.args([
                "mutation",
                "test-run",
                "--all",
                "--",
                "sh",
                "-c",
                r#"printf %s "$FALLOW_MUTATION_TEST_RUN""#,
            ]);
            let output = crate::common::execute_command(cmd);
            assert_eq!(output.code, 0, "{}", output.stderr);
            if production {
                assert!(output.stdout.is_empty(), "{}", output.stdout);
                assert!(
                    output.stderr.contains("no covered mutant"),
                    "{}",
                    output.stderr
                );
            } else {
                let plan: serde_json::Value =
                    serde_json::from_slice(&fs::read(&output.stdout).expect("plan")).expect("json");
                assert!(plan["path_map"].get("src/add.js").is_some(), "{plan}");
            }
        },
    );
}

/// Runs the wrapper in `root` with a shell command that prints the plan
/// variable and exits with `code`.
fn test_run(root: &Path, scope: &[&str], code: u8) -> CommandOutput {
    let script = format!("printf %s \"$FALLOW_MUTATION_TEST_RUN\"; exit {code}");
    let mut args = vec!["mutation", "test-run"];
    args.extend_from_slice(scope);
    args.extend_from_slice(&["--", "sh", "-c", script.as_str()]);
    run_fallow_raw_in_dir(root, &args)
}

#[test]
fn the_command_gets_the_plan_and_its_exit_code_is_the_exit_code() {
    let project = vitest_project();
    let output = test_run(project.path(), &["--all"], 7);
    assert_eq!(output.code, 7, "{}", output.stderr);
    let plan_path = Path::new(&output.stdout);
    assert!(
        plan_path.is_file(),
        "stdout: {:?}\n{}",
        output.stdout,
        output.stderr
    );
    let plan: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(plan_path).expect("plan")).expect("json");
    assert_eq!(plan["format"], 2);
    assert!(
        plan["facts_dir"]
            .as_str()
            .is_some_and(|dir| Path::new(dir).is_dir()),
        "{plan}"
    );
    assert!(
        plan["plugin"]
            .as_str()
            .expect("plugin")
            .ends_with("test-run/vitest.mjs")
    );
    assert!(Path::new(plan["plugin"].as_str().expect("plugin")).is_file());
    assert!(plan["key_parts"].get("src/add.test.js").is_some(), "{plan}");
    assert!(
        output.stderr.contains("the plan covers"),
        "{}",
        output.stderr
    );
}

#[test]
fn a_plan_fault_runs_the_command_without_the_plan() {
    let dir = tempfile::tempdir().expect("temp dir");
    let output = test_run(dir.path(), &["--all"], 5);
    assert_eq!(output.code, 5, "{}", output.stderr);
    assert_eq!(output.stdout, "", "no plan in the environment");
    assert!(
        output
            .stderr
            .contains("the tests run without mutation facts"),
        "{}",
        output.stderr
    );
}

#[test]
fn no_cache_runs_the_command_without_the_plan() {
    let project = vitest_project();
    let output = run_fallow_raw_in_dir(
        project.path(),
        &[
            "--no-cache",
            "mutation",
            "test-run",
            "--all",
            "--",
            "sh",
            "-c",
            "printf %s \"$FALLOW_MUTATION_TEST_RUN\"",
        ],
    );
    assert_eq!(output.code, 0, "{}", output.stderr);
    assert_eq!(output.stdout, "");
    assert!(output.stderr.contains("--no-cache"), "{}", output.stderr);
}

#[test]
fn a_command_that_does_not_start_exits_2() {
    let project = vitest_project();
    let output = run_fallow_raw_in_dir(
        project.path(),
        &[
            "mutation",
            "test-run",
            "--all",
            "--",
            "fallow-no-such-command-5535",
        ],
    );
    assert_eq!(output.code, 2, "{}", output.stderr);
    assert!(output.stderr.contains("cannot start"), "{}", output.stderr);
}
