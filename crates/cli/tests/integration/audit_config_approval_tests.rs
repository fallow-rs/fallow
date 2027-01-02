//! End-to-end integration tests for scoped maintainer approvals on
//! config-locked guardrail weakenings (`--approve-config-change` and
//! `--approve-config-change-file`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "integration tests use unwrap and expect to keep fixture setup concise"
)]

use std::fs;

use tempfile::TempDir;

use crate::common::{commit_all, git, parse_analysis, run_fallow_raw};

fn config_change_fixture() -> TempDir {
    let tmp = TempDir::new().unwrap();
    git(tmp.path(), &["init", "-b", "main"]);
    git(tmp.path(), &["config", "user.email", "test@example.com"]);
    git(tmp.path(), &["config", "user.name", "Test"]);
    fs::create_dir_all(tmp.path().join("src")).unwrap();
    fs::write(
        tmp.path().join("package.json"),
        r#"{"name":"app","version":"1.0.0","main":"src/index.js"}"#,
    )
    .unwrap();
    fs::write(tmp.path().join("src/index.js"), "export const x = 1;\n").unwrap();
    fs::write(
        tmp.path().join(".fallowrc.json"),
        r#"{
  "rules": {
    "weakened-test": "error",
    "css-token-drift": "warn",
    "css-broken-reference": "warn"
  },
  "audit": {
    "gate": "all",
    "failOnWeakening": ["threshold-lowered", "suppression-added"]
  }
}"#,
    )
    .unwrap();
    commit_all(tmp.path(), "base");
    tmp
}

#[test]
fn scoped_approval_clears_exact_transition_in_both_gates_and_surfaces_record() {
    let tmp = config_change_fixture();
    fs::write(
        tmp.path().join(".fallowrc.json"),
        r#"{
  "rules": {
    "weakened-test": "error",
    "css-token-drift": "off",
    "css-broken-reference": "warn"
  },
  "audit": {
    "gate": "all",
    "failOnWeakening": ["threshold-lowered", "suppression-added"]
  }
}"#,
    )
    .unwrap();

    // Without approval, both `audit-verdict` and `guardrail-weakening` fail.
    let unapproved = run_fallow_raw(&[
        "audit",
        "--root",
        tmp.path().to_str().unwrap(),
        "--changed-since",
        "HEAD",
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(unapproved.code, 1);
    let unapproved_json = parse_analysis(&unapproved);
    assert_eq!(unapproved_json["verdict"], "fail");
    assert_eq!(
        unapproved_json["gate_outcomes"]["guardrail-weakening"]["status"],
        "fail"
    );

    // Mismatched transition still fails both gates.
    let mismatched = run_fallow_raw(&[
        "audit",
        "--root",
        tmp.path().to_str().unwrap(),
        "--changed-since",
        "HEAD",
        "--format",
        "json",
        "--quiet",
        "--approve-config-change",
        ".fallowrc.json css-token-drift error->off -- wrong from severity",
    ]);
    assert_eq!(mismatched.code, 1);
    assert!(
        mismatched.stderr.contains("did not match")
            && mismatched.stderr.contains("css-token-drift: warn -> off"),
        "expected actionable unmatched-approval note on stderr, got: {}",
        mismatched.stderr
    );

    // Exact approval clears both gates and records `diff_risk.approved_changes`.
    let approved = run_fallow_raw(&[
        "audit",
        "--root",
        tmp.path().to_str().unwrap(),
        "--changed-since",
        "HEAD",
        "--format",
        "json",
        "--quiet",
        "--approve-config-change",
        ".fallowrc.json css-token-drift warn->off -- noisy on semantic color tokens",
    ]);
    assert_eq!(
        approved.code, 0,
        "stdout: {}\nstderr: {}",
        approved.stdout, approved.stderr
    );
    let json = parse_analysis(&approved);
    assert_eq!(json["verdict"], "pass");
    assert_eq!(json["gate_outcomes"]["audit-verdict"]["status"], "pass");
    assert_eq!(
        json["gate_outcomes"]["guardrail-weakening"]["status"],
        "pass"
    );
    assert_eq!(json["diff_risk"]["findings"].as_array().unwrap().len(), 0);
    let approved_list = json["diff_risk"]["approved_changes"].as_array().unwrap();
    assert_eq!(approved_list.len(), 1);
    assert_eq!(approved_list[0]["path"], ".fallowrc.json");
    assert_eq!(approved_list[0]["kind"], "rule-severity");
    assert_eq!(approved_list[0]["evidence"], "css-token-drift: warn -> off");
    assert_eq!(approved_list[0]["reason"], "noisy on semantic color tokens");
    assert_eq!(approved_list[0]["source"], "cli");
    assert!(approved_list[0].get("approver").is_none());
}

#[test]
fn second_unapproved_weakening_in_same_diff_still_fails_both_gates() {
    let tmp = config_change_fixture();
    fs::write(
        tmp.path().join(".fallowrc.json"),
        r#"{
  "rules": {
    "weakened-test": "error",
    "css-token-drift": "off",
    "css-broken-reference": "off"
  },
  "audit": {
    "gate": "all",
    "failOnWeakening": ["threshold-lowered", "suppression-added"]
  }
}"#,
    )
    .unwrap();

    let output = run_fallow_raw(&[
        "audit",
        "--root",
        tmp.path().to_str().unwrap(),
        "--changed-since",
        "HEAD",
        "--format",
        "json",
        "--quiet",
        "--approve-config-change",
        ".fallowrc.json css-token-drift warn->off -- approved one rule only",
    ]);
    assert_eq!(output.code, 1);
    let json = parse_analysis(&output);
    assert_eq!(json["verdict"], "fail");
    assert_eq!(
        json["gate_outcomes"]["guardrail-weakening"]["status"],
        "fail"
    );
    let findings = json["diff_risk"]["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0]["evidence"], "css-broken-reference: warn -> off");
    let approved = json["diff_risk"]["approved_changes"].as_array().unwrap();
    assert_eq!(approved.len(), 1);
    assert_eq!(approved[0]["evidence"], "css-token-drift: warn -> off");
}

#[test]
fn agent_gate_marker_rejects_config_change_approvals() {
    let tmp = config_change_fixture();
    fs::write(
        tmp.path().join(".fallowrc.json"),
        r#"{
  "rules": {
    "weakened-test": "error",
    "css-token-drift": "off",
    "css-broken-reference": "warn"
  },
  "audit": {
    "gate": "all",
    "failOnWeakening": ["threshold-lowered"]
  }
}"#,
    )
    .unwrap();

    let output = run_fallow_raw(&[
        "audit",
        "--root",
        tmp.path().to_str().unwrap(),
        "--changed-since",
        "HEAD",
        "--format",
        "json",
        "--quiet",
        "--gate-marker",
        "agent",
        "--approve-config-change",
        ".fallowrc.json css-token-drift warn->off -- agent attempt",
    ]);
    assert_eq!(output.code, 2);
    let combined = format!("{}\n{}", output.stdout, output.stderr);
    assert!(
        combined.contains("--gate-marker agent"),
        "expected agent gate refusal message, got: {combined}"
    );
}

#[test]
fn approval_file_surfaces_approver_in_pr_comment_even_when_clean() {
    let tmp = config_change_fixture();
    fs::write(
        tmp.path().join(".fallowrc.json"),
        r#"{
  "rules": {
    "weakened-test": "error",
    "css-token-drift": "off",
    "css-broken-reference": "warn"
  },
  "audit": {
    "gate": "all",
    "failOnWeakening": ["threshold-lowered"]
  }
}"#,
    )
    .unwrap();

    let approvals_path = tmp.path().join("approvals.json");
    fs::write(
        &approvals_path,
        r#"[{
  "path": ".fallowrc.json",
  "key": "css-token-drift",
  "transition": "warn->off",
  "reason": "maintainer reviewed",
  "source": "pr-review",
  "approver": "alice"
}]"#,
    )
    .unwrap();

    let audit = run_fallow_raw(&[
        "audit",
        "--root",
        tmp.path().to_str().unwrap(),
        "--changed-since",
        "HEAD",
        "--format",
        "json",
        "--quiet",
        "--approve-config-change-file",
        approvals_path.to_str().unwrap(),
    ]);
    assert_eq!(audit.code, 0);
    let results_path = tmp.path().join("results.json");
    fs::write(&results_path, &audit.stdout).unwrap();

    let comment = run_fallow_raw(&[
        "report",
        "--from",
        results_path.to_str().unwrap(),
        "--root",
        tmp.path().to_str().unwrap(),
        "--format",
        "pr-comment-github",
        "--quiet",
    ]);
    assert_eq!(comment.code, 0);
    let body = &comment.stdout;
    assert!(
        body.contains("Approved guardrail change (1)"),
        "PR comment should show approved guardrail changes section:\n{body}"
    );
    assert!(body.contains("css-token-drift: warn -> off"));
    assert!(body.contains("maintainer reviewed"));
    assert!(body.contains("@alice"));
}
