//! `fallow mutation --plan --skipped`: the equivalent mutants of a plan.

use std::fs;
use std::path::Path;

use super::common::{CommandOutput, parse_json, run_fallow_in_root};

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

#[test]
fn skipped_adds_the_records_and_counts_and_changes_nothing_else_in_the_plan() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    fs::write(
        root.join("package.json"),
        r#"{"name":"skipped","private":true,"type":"module","main":"src/a.ts"}"#,
    )
    .expect("package.json");
    fs::create_dir_all(root.join("src")).expect("src");
    fs::write(
        root.join("src/a.ts"),
        "export function f(x: number) {\n  const y = x * 1;\n  return y * 2;\n}\n",
    )
    .expect("a.ts");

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
