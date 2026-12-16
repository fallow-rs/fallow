use std::fmt::Write as _;
use std::fs;

use super::super::project::git;
use super::{Checkout, cli, compare, fixture};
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

#[test]
fn duplication_baselines_track_detected_groups_across_rule_changes() {
    let run = fixture();
    let mut body = String::from("export function sum(n: number) {\n");
    for i in 0..29 {
        writeln!(body, "  n += Math.max(n, {i});").unwrap();
    }
    body.push_str("  return n;\n}\n");
    for file in ["src/c.ts", "src/d.ts"] {
        fs::write(run.root.join(file), &body).unwrap();
    }
    let path = run.root.join("baseline.json");
    let file = path.to_str().unwrap();
    let config = run.root.join(".fallowrc.json");
    let set = |level: &str| {
        let config_json =
            json!({"rules":{"code-duplication":level,"introduced-clone-group":"error"}});
        fs::write(&config, config_json.to_string()).unwrap();
    };
    let save = || {
        cli(&run.root, &["duplication", "--save-baseline", file]);
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            saved["duplication"]["normalized_clone_fingerprints"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        saved
    };
    let check = |stale: u64| {
        let report = compare(
            &run,
            &["duplication", "--explain", "--baseline", file],
            "analyze",
            json!({"kind":"duplication","baseline":file,"include_fragments":true}),
        );
        assert_eq!(report["baseline_staleness"]["stale_entries"], stale);
        assert!(report["findings"].as_array().unwrap().is_empty());
        let enforced = cli(
            &run.root,
            &[
                "duplication",
                "--baseline",
                file,
                "--fail-on-stale-baseline",
            ],
        );
        assert_eq!(enforced["baseline_staleness"]["stale_entries"], stale);
        assert_eq!(enforced["exit_code"], u8::from(stale != 0));
        let status = if stale == 0 { "pass" } else { "fail" };
        for result in [&report, &enforced] {
            assert_eq!(result["gate_outcomes"]["stale-baseline"]["status"], status);
        }
    };
    set("warn");
    let saved = save();
    fs::write(
        &config,
        r#"{"overrides":[{"files":["src/a.ts","src/b.ts"],"rules":{"code-duplication":"off"}}]}"#,
    )
    .unwrap();
    check(0);
    set("off");
    check(0);
    assert_eq!(save(), saved);
    for level in ["warn", "off", "error"] {
        set(level);
        check(0);
        check_audit_baseline(&run, file);
    }
    fs::remove_file(run.root.join("src/d.ts")).unwrap();
    for level in ["warn", "off"] {
        set(level);
        check(1);
    }
}

fn check_audit_baseline(run: &Checkout, file: &str) {
    // Keep the rule the same on both sides. A change to off in the diff
    // itself raises a separate warning about a weaker rule.
    git(&run.root, &["add", ".fallowrc.json"]);
    git(&run.root, &["commit", "-q", "--no-gpg-sign", "-m", "rules"]);
    let args = [
        "audit",
        "--explain",
        "--base",
        "HEAD",
        "--only-analyses",
        "duplication",
    ];
    let introduced = cli(&run.root, &args);
    assert_eq!(introduced["attribution"]["duplication_introduced"], 1);
    let audit = compare(
        run,
        &[&args[..], &["--duplication-baseline", file]].concat(),
        "audit",
        json!({"base":"HEAD","only_analyses":["duplication"],"duplication_baseline":file}),
    );
    assert_eq!(audit["attribution"]["duplication_introduced"], 0);
    assert_eq!(audit["gate_outcomes"]["audit-verdict"]["status"], "pass");
    assert_eq!(audit["exit_code"], 0);
}
