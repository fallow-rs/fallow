//! `fallow mutation --plan --skipped`: the equivalent mutants of a plan.

use std::fs;
use std::path::Path;

use super::common::{CommandOutput, commit_all, git, parse_json, run_fallow_in_root};

fn plan(root: &Path, args: &[&str]) -> (CommandOutput, serde_json::Value) {
    let mut all = vec!["--all", "--format", "json", "--quiet"];
    all.extend_from_slice(args);
    let output = run_fallow_in_root("mutation", root, &all);
    let mut value = parse_json(&output);
    if value["elapsed_ms"].is_number() {
        value["elapsed_ms"] = serde_json::json!(0);
    }
    (output, value)
}

/// A git project without tests, with `source` as `src/a.ts`.
fn project(source: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    fs::write(
        root.join("package.json"),
        r#"{"name":"skipped","private":true,"type":"module","main":"src/a.ts"}"#,
    )
    .expect("package.json");
    fs::write(root.join(".gitignore"), "node_modules\n.fallow\n").expect(".gitignore");
    fs::create_dir_all(root.join("src")).expect("src");
    fs::write(root.join("src/a.ts"), source).expect("a.ts");
    git(root, &["init", "-q"]);
    commit_all(root, "init");
    dir
}

/// Runs `inspect` and a default `--recheck` for `id` of the last report.
fn assert_inspect_and_recheck(root: &Path, id: &str) {
    let json = ["--format", "json", "--quiet"];
    let inspect = [&["inspect", id][..], &json].concat();
    let packet = parse_json(&run_fallow_in_root("mutation", root, &inspect));
    assert_eq!(packet["status"], "fresh", "{packet}");
    let recheck = [&["--recheck", "--mutant", id][..], &json].concat();
    let output = run_fallow_in_root("mutation", root, &recheck);
    let report = parse_json(&output);
    assert_eq!(output.code, 0, "{report}");
    assert_eq!(report["recheck"]["mutants"][0]["mutant_id"], id, "{report}");
    assert_eq!(report["recheck"]["mutants"][0]["outcome"], "no_coverage");
}

#[test]
fn inspect_and_recheck_accept_a_mutant_that_a_default_plan_skips() {
    let dir = project(
        "export function f(x: number) {\n  if (\"a\") {\n    return x * 1;\n  }\n  return 2;\n}\n",
    );
    let root = dir.path();
    let (_, listed) = plan(root, &["--plan", "--skipped"]);
    let skipped = |operator: &str| {
        listed["skipped"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["operator"] == operator)
            .unwrap_or_else(|| panic!("no skipped {operator} in {listed}"))
            .clone()
    };

    // A run with one operator keeps the `literal-truth` mutants.
    let (output, report) = plan(root, &["--operators", "string-literal"]);
    assert_eq!(output.code, 0, "{}", output.stderr);
    let id = skipped("string-literal")["mutant_id"].clone();
    assert_eq!(report["mutants"][0]["mutant_id"], id, "{report}");
    assert_inspect_and_recheck(root, id.as_str().unwrap());

    // A version without the skip rules reports the `identity-operand` mutant.
    let (_, mut report) = plan(root, &[]);
    let entry = skipped("arithmetic-operator");
    let mut old = report["mutants"][0].clone();
    for field in ["mutant_id", "operator", "change"] {
        old[field] = entry[field].clone();
    }
    for field in ["file", "line", "column", "span"] {
        old[field] = entry["location"][field].clone();
    }
    report["mutants"].as_array_mut().unwrap().push(old);
    fs::write(
        root.join(".fallow/mutation/last-report.json"),
        report.to_string(),
    )
    .expect("last report");
    assert_inspect_and_recheck(root, entry["mutant_id"].as_str().unwrap());
}

/// A recheck takes no `--operators` flag, so the id alone selects the mutant.
#[test]
fn a_recheck_accepts_a_mutant_of_an_opt_in_operator() {
    let dir = project("export const wrap = (x: number) => [x];\n");
    let root = dir.path();
    let (output, report) = plan(root, &["--operators", "array-literal"]);
    assert_eq!(output.code, 0, "{}", output.stderr);
    let mutant = &report["mutants"][0];
    assert_eq!(mutant["operator"], "array-literal", "{report}");
    assert_inspect_and_recheck(root, mutant["mutant_id"].as_str().unwrap());
}

#[test]
fn a_plan_flag_with_test_run_exits_2_and_starts_no_command() {
    let dir = project("export const f = (x: number) => x * 2;\n");
    let root = dir.path();
    let command = ["test-run", "--", "node", "-e", "console.log('ran')"];
    let after = [
        "test-run",
        "--plan",
        "--",
        "node",
        "-e",
        "console.log('ran')",
    ];
    for args in [
        [&["--plan", "--skipped"][..], &command].concat(),
        [&["--plan"][..], &command].concat(),
        after.to_vec(),
        vec!["--plan", "--skipped", "tasks"],
    ] {
        let output = run_fallow_in_root("mutation", root, &args);
        assert_eq!(output.code, 2, "{args:?} {}", output.stdout);
        assert!(!output.stdout.contains("ran"), "{args:?} {}", output.stdout);
    }
}

#[test]
fn skipped_adds_the_records_and_counts_and_changes_nothing_else_in_the_plan() {
    let dir = project("export function f(x: number) {\n  const y = x * 1;\n  return y * 2;\n}\n");
    let root = dir.path();

    let (output, bare) = plan(root, &["--plan"]);
    assert_eq!(output.code, 0, "{}", output.stderr);
    assert!(bare.get("skipped").is_none(), "{bare}");
    assert!(bare["counts"].get("skipped_by_reason").is_none(), "{bare}");

    let (output, mut listed) = plan(root, &["--plan", "--skipped"]);
    assert_eq!(output.code, 0, "{}", output.stderr);
    let skipped = listed
        .as_object_mut()
        .unwrap()
        .shift_remove("skipped")
        .expect("skipped");
    let counts = listed["counts"]
        .as_object_mut()
        .unwrap()
        .shift_remove("skipped_by_reason")
        .expect("counts");
    assert_eq!(bare.to_string(), listed.to_string());
    assert_eq!(skipped.as_array().unwrap().len(), 1, "{skipped}");
    let id = skipped[0]["mutant_id"].as_str().unwrap();
    assert!(!bare.to_string().contains(id), "{bare}");
    assert_eq!(
        skipped[0],
        serde_json::json!({
            "mutant_id": id,
            "operator": "arithmetic-operator",
            "reason": "identity-operand",
            "location": { "file": "src/a.ts", "line": 2, "column": 15, "span": [45, 46] },
            "change": { "from": "*", "to": "/" },
        })
    );
    assert_eq!(
        counts,
        serde_json::json!({
            "identity-operand": 1,
            "literal-truth": 0,
            "void-operand": 0,
            "bare-string": 0,
            "proven-comparison": 0,
            "never-nullish": 0,
        })
    );

    let (output, error) = plan(root, &["--skipped"]);
    assert_eq!(output.code, 2, "{error}");
    assert_eq!(error["error"], true, "{error}");
}
