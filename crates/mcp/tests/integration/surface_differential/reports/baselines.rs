use super::{cli, compare, fixture};
use serde_json::json;

fn read(command: &str) {
    let run = fixture();
    let path = run.root.join("baseline.json");
    let file = path.to_str().unwrap();
    cli(&run.root, &[command, "--save-baseline", file]);
    let mut params = json!({"kind":command,"baseline":file});
    if command == "duplication" {
        params["include_fragments"] = json!(true);
    }
    compare(
        &run,
        &[command, "--explain", "--baseline", file],
        "analyze",
        params,
    );
}

#[test]
fn architecture() {
    read("architecture");
}

#[test]
fn duplication() {
    read("duplication");
}

#[test]
fn health() {
    read("health");
}

#[test]
fn changed_regression() {
    let run = fixture();
    let path = run.root.join("counts.json");
    let file = path.to_str().unwrap();
    cli(
        &run.root,
        &["dead-code", "--save-regression-baseline", file],
    );
    let report = compare(
        &run,
        &[
            "dead-code",
            "--explain",
            "--changed-since",
            &run.base,
            "--fail-on-regression",
            "--tolerance",
            "1",
            "--regression-baseline",
            file,
        ],
        "analyze",
        json!({"kind":"dead-code","changed_since":run.base,"fail_on_regression":true,"tolerance":"1","regression_baseline":file}),
    );
    // A scoped run cannot compare whole-project counts.
    assert_eq!(report["gate_outcomes"]["regression"]["status"], "skipped");
    assert_eq!(report["exit_code"], 2);
}
