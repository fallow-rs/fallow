use super::{compare, fixture};
use serde_json::json;

#[test]
fn dead_code() {
    compare(
        &fixture(),
        &["dead-code", "--explain"],
        "analyze",
        json!({"kind":"dead-code"}),
    );
}

#[test]
fn changed_files() {
    let run = fixture();
    compare(
        &run,
        &["dead-code", "--explain", "--changed-since", &run.base],
        "analyze",
        json!({"kind":"dead-code","changed_since":run.base}),
    );
}

#[test]
fn architecture() {
    compare(
        &fixture(),
        &["architecture", "--explain"],
        "analyze",
        json!({"kind":"architecture"}),
    );
}

#[test]
fn duplication() {
    compare(
        &fixture(),
        &["duplication", "--explain"],
        "analyze",
        json!({"kind":"duplication","include_fragments":true}),
    );
}

#[test]
fn health() {
    compare(
        &fixture(),
        &[
            "health",
            "--explain",
            "--only-rules",
            "complexity,untested-file",
        ],
        "analyze",
        json!({"kind":"health","only_rules":["complexity","untested-file"]}),
    );
}

#[test]
fn flags() {
    let run = fixture();
    std::fs::write(
        run.root.join("src/index.ts"),
        "if (process.env.FEATURE_ALPHA) { console.log('on'); }\n",
    )
    .unwrap();
    let report = compare(
        &run,
        &["flags", "--explain"],
        "analyze",
        json!({"kind":"flags"}),
    );
    assert_eq!(report["feature_flags"][0]["flag_name"], "FEATURE_ALPHA");
}

#[test]
fn combined() {
    compare(
        &fixture(),
        &["--explain"],
        "analyze",
        json!({"kind":"combined"}),
    );
}

#[test]
fn combined_architecture_lists_skipped_analyses() {
    let report = compare(
        &fixture(),
        &["--explain", "--only-analyses", "architecture"],
        "analyze",
        json!({"kind":"combined","only_analyses":["architecture"]}),
    );
    assert_eq!(
        report["skipped"],
        json!([
            {"analysis":"duplication","reason":"not-requested"},
            {"analysis":"health","reason":"not-requested"}
        ])
    );
}

#[test]
fn audit_verdict() {
    let run = fixture();
    compare(
        &run,
        &["audit", "--explain", "--base", &run.base],
        "audit",
        json!({"base":run.base}),
    );
}

#[test]
fn guard() {
    compare(
        &fixture(),
        &["guard", "src/a.ts"],
        "guard",
        json!({"files":["src/a.ts"]}),
    );
}

#[test]
fn inspect() {
    compare(
        &fixture(),
        &["inspect", "--file", "src/a.ts", "--explain"],
        "inspect",
        json!({"kind":"target","target":{"type":"file","file":"src/a.ts"}}),
    );
}

#[test]
fn suppressions() {
    compare(
        &fixture(),
        &["project", "suppressions"],
        "project",
        json!({"view":"suppressions"}),
    );
}

#[test]
fn security() {
    compare(
        &fixture(),
        &["security", "--candidates", "--skip-rules", "server-leaks"],
        "security",
        json!({"candidates":true,"skip_rules":["server-leaks"]}),
    );
}

#[test]
fn fix_preview() {
    compare(&fixture(), &["fix", "--dry-run"], "fix_preview", json!({}));
}

#[test]
fn mutation_plan() {
    compare(
        &fixture(),
        &["mutation", "--plan", "--all"],
        "mutation",
        json!({"action":"plan","all":true}),
    );
}

fn saved_mutant(run: &super::Checkout) -> String {
    let plan = super::cli(&run.root, &["mutation", "--plan", "--all"]);
    let mut mutant = plan["mutants"][0].clone();
    mutant["status"] = json!("survived");
    let report = json!({"kind":"mutation","id_epoch":plan["id_epoch"],"mutants":[mutant]});
    std::fs::write(run.root.join("saved.json"), report.to_string()).unwrap();
    mutant["mutant_id"].as_str().unwrap().to_owned()
}

#[test]
fn mutation_tasks() {
    let run = fixture();
    let id = saved_mutant(&run);
    let report = compare(
        &run,
        &["mutation", "tasks", "--report", "saved.json"],
        "mutation",
        json!({"action":"tasks","report":"saved.json"}),
    );
    assert_eq!(report["tasks"][0]["mutant_id"], id);
}

#[test]
fn mutation_inspect() {
    let run = fixture();
    let id = saved_mutant(&run);
    let report = compare(
        &run,
        &["mutation", "inspect", &id, "--report", "saved.json"],
        "mutation",
        json!({"action":"inspect","report":"saved.json","mutant_id":id}),
    );
    assert_eq!(report["mutant_id"], id);
}

#[test]
fn trace_file() {
    compare(
        &fixture(),
        &["dead-code", "--trace-file", "src/a.ts"],
        "inspect",
        json!({"kind":"file","file":"src/a.ts"}),
    );
}

#[test]
fn trace_export() {
    compare(
        &fixture(),
        &["dead-code", "--trace", "src/a.ts:compute"],
        "inspect",
        json!({"kind":"export","file":"src/a.ts","export_name":"compute"}),
    );
}

#[test]
fn impact_closure() {
    compare(
        &fixture(),
        &["dead-code", "--impact-closure", "src/a.ts"],
        "inspect",
        json!({"kind":"impact-closure","path":"src/a.ts"}),
    );
}

#[test]
fn trace_symbol() {
    let report = compare(
        &fixture(),
        &[
            "dead-code",
            "--explain",
            "--type-aware",
            "--trace",
            "src/a.ts:compute",
        ],
        "trace",
        json!({"kind":"symbol","file":"src/a.ts","export_name":"compute"}),
    );
    assert_eq!(report["semantic"]["status"], "complete");
    assert_eq!(report["semantic"]["total_reference_count"], 1);
}

#[test]
fn symbol_impact() {
    let report = compare(
        &fixture(),
        &[
            "dead-code",
            "--explain",
            "--type-aware",
            "--symbol-impact",
            "src/a.ts:compute",
        ],
        "trace",
        json!({"kind":"symbol-impact","file":"src/a.ts","export_name":"compute"}),
    );
    assert_eq!(report["status"], "complete");
    assert_eq!(report["total_direct_consumer_count"], 1);
}

#[test]
fn inspect_symbol() {
    compare(
        &fixture(),
        &[
            "inspect",
            "--symbol",
            "src/a.ts:compute",
            "--symbol-chain",
            "--explain",
        ],
        "inspect",
        json!({"kind":"target","target":{"type":"symbol","file":"src/a.ts","export_name":"compute"},"symbol_chain":true}),
    );
}
