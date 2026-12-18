//! End-to-end tests of `fallow audit --fail-on-weakening` and the
//! `audit.failOnWeakening` config key (issue #6070).

use std::fs;
use std::path::Path;

use crate::common::{commit_all, git, parse_json, run_fallow_raw};
use tempfile::TempDir;

const TESTS: &str = "import { price } from './index';\n\nit('doubles', () => {\n  expect(price(1)).toBe(2);\n});\n\nit('keeps zero', () => {\n  expect(price(0)).toBe(0);\n});\n";
const CI: &str = "on: pull_request\njobs:\n  check:\n    runs-on: ubuntu-latest\n    steps:\n      - run: npm audit --audit-level=high\n      - run: npm test\n";

/// A project with one source file, one test file and one CI workflow.
fn fixture(config: &str) -> TempDir {
    let tmp = TempDir::new().expect("temp dir");
    let dir = tmp.path();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::create_dir_all(dir.join(".github/workflows")).unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name": "fail-on-weakening", "main": "src/index.ts"}"#,
    )
    .unwrap();
    fs::write(
        dir.join("src/index.ts"),
        "export const price = (n: number): number => n * 2;\n",
    )
    .unwrap();
    fs::write(dir.join("src/index.test.ts"), TESTS).unwrap();
    fs::write(dir.join(".github/workflows/ci.yml"), CI).unwrap();
    fs::write(dir.join(".fallowrc.json"), config).unwrap();
    git(dir, &["init", "-b", "main"]);
    commit_all(dir, "base");
    tmp
}

/// Skip one test: one `test-weakened` signal.
fn skip_a_test(dir: &Path) {
    fs::write(
        dir.join("src/index.test.ts"),
        TESTS.replacen("it('doubles'", "it.skip('doubles'", 1),
    )
    .unwrap();
}

fn audit_json(dir: &Path, extra: &[&str]) -> (i32, serde_json::Value) {
    let root = dir.to_str().unwrap();
    let mut args = vec![
        "audit", "--root", root, "--base", "main", "--quiet", "--format", "json",
    ];
    args.extend_from_slice(extra);
    let output = run_fallow_raw(&args);
    let json = parse_json(&output);
    (output.code, json)
}

#[test]
fn skipped_test_passes_without_the_gate() {
    let tmp = fixture("{}");
    skip_a_test(tmp.path());

    let (code, json) = audit_json(tmp.path(), &[]);
    assert_eq!(code, 0, "{json}");
    assert_eq!(json["verdict"], "warn");
    assert!(
        json["gate_outcomes"].get("guardrail-weakening").is_none(),
        "{json}"
    );
}

#[test]
fn flag_fails_a_skipped_test() {
    let tmp = fixture("{}");
    skip_a_test(tmp.path());

    let (code, json) = audit_json(tmp.path(), &["--fail-on-weakening"]);
    assert_eq!(code, 1, "{json}");
    // The gate is independent of the rule-severity verdict.
    assert_eq!(json["verdict"], "warn");
    let gate = &json["gate_outcomes"]["guardrail-weakening"];
    assert_eq!(gate["status"], "fail", "{json}");
    assert_eq!(gate["enforced"], true);
    assert_eq!(gate["observed"], 1.0);
    assert_eq!(gate["threshold"], 0.0);
    assert_eq!(gate["threshold_label"], "all");
}

#[test]
fn kind_list_gates_only_the_listed_kinds() {
    let tmp = fixture("{}");
    skip_a_test(tmp.path());

    let (code, json) = audit_json(tmp.path(), &["--fail-on-weakening=threshold-lowered"]);
    assert_eq!(code, 0, "{json}");
    let gate = &json["gate_outcomes"]["guardrail-weakening"];
    assert_eq!(gate["status"], "pass", "{json}");
    assert_eq!(gate["observed"], 0.0);
    assert_eq!(gate["threshold_label"], "threshold-lowered");
}

#[test]
fn config_key_fails_and_no_flag_overrides_it() {
    let tmp = fixture(r#"{"audit": {"failOnWeakening": ["test-weakened"]}}"#);
    skip_a_test(tmp.path());

    let (code, json) = audit_json(tmp.path(), &[]);
    assert_eq!(code, 1, "{json}");
    assert_eq!(
        json["gate_outcomes"]["guardrail-weakening"]["threshold_label"],
        "test-weakened"
    );

    let (code, json) = audit_json(tmp.path(), &["--no-fail-on-weakening"]);
    assert_eq!(code, 0, "{json}");
    assert!(
        json["gate_outcomes"].get("guardrail-weakening").is_none(),
        "{json}"
    );
}

#[test]
fn removed_ci_security_step_fails_the_gate() {
    let tmp = fixture(r#"{"audit": {"failOnWeakening": true}}"#);
    let dir = tmp.path();
    fs::write(
        dir.join(".github/workflows/ci.yml"),
        CI.replace("      - run: npm audit --audit-level=high\n", ""),
    )
    .unwrap();

    let (code, json) = audit_json(dir, &[]);
    assert_eq!(code, 1, "{json}");
    assert_eq!(
        json["gate_outcomes"]["guardrail-weakening"]["observed"],
        1.0
    );

    let (code, json) = audit_json(dir, &["--fail-on-weakening=test-weakened"]);
    assert_eq!(code, 0, "{json}");
}

#[test]
fn human_output_names_each_signal() {
    let tmp = fixture("{}");
    skip_a_test(tmp.path());
    let root = tmp.path().to_str().unwrap();

    let output = run_fallow_raw(&[
        "audit",
        "--root",
        root,
        "--base",
        "main",
        "--fail-on-weakening",
    ]);
    assert_eq!(output.code, 1, "{}", output.stderr);
    assert!(
        output.stderr.contains("Guardrail-weakening gate failed"),
        "{}",
        output.stderr
    );
    assert!(
        output
            .stderr
            .contains("src/index.test.ts: test-weakened: it.skip added"),
        "{}",
        output.stderr
    );
}

/// The review brief never fails a run, so the gate stands down there.
#[test]
fn brief_stands_down() {
    let tmp = fixture(r#"{"audit": {"failOnWeakening": true}}"#);
    skip_a_test(tmp.path());

    let (code, json) = audit_json(tmp.path(), &["--brief"]);
    assert_eq!(code, 0, "{json}");
}

/// The scan reads the base text at the merge base, the same commit that the
/// changed-file list starts from. A security step that the base branch added
/// after the branch point is not a removal by this branch.
#[test]
fn a_step_that_only_the_base_branch_added_is_not_a_removal() {
    let ci_without_audit = CI.replace("      - run: npm audit --audit-level=high\n", "");
    let tmp = fixture("{}");
    let dir = tmp.path();
    fs::write(dir.join(".github/workflows/ci.yml"), &ci_without_audit).unwrap();
    commit_all(dir, "no audit step");
    git(dir, &["checkout", "-b", "feature"]);
    git(dir, &["checkout", "main"]);
    fs::write(dir.join(".github/workflows/ci.yml"), CI).unwrap();
    commit_all(dir, "main adds the audit step");
    git(dir, &["checkout", "feature"]);
    fs::write(
        dir.join(".github/workflows/ci.yml"),
        ci_without_audit.replace("npm test", "npm run test"),
    )
    .unwrap();
    commit_all(dir, "feature edits another line");

    let (code, json) = audit_json(dir, &["--fail-on-weakening=security-check-removed"]);
    assert_eq!(code, 0, "{json}");
    assert_eq!(
        json["gate_outcomes"]["guardrail-weakening"]["observed"],
        0.0
    );
}

/// A renamed workflow reads its base text from the old path, so a security
/// step that the rename drops is a removal.
#[test]
fn a_renamed_workflow_that_drops_a_step_fails_the_gate() {
    let tmp = fixture("{}");
    let dir = tmp.path();
    git(dir, &["checkout", "-b", "feature"]);
    git(
        dir,
        &[
            "mv",
            ".github/workflows/ci.yml",
            ".github/workflows/check.yml",
        ],
    );
    fs::write(
        dir.join(".github/workflows/check.yml"),
        CI.replace("      - run: npm audit --audit-level=high\n", ""),
    )
    .unwrap();
    commit_all(dir, "rename the workflow");

    let (code, json) = audit_json(dir, &["--fail-on-weakening=security-check-removed"]);
    assert_eq!(code, 1, "{json}");
    assert_eq!(
        json["gate_outcomes"]["guardrail-weakening"]["observed"],
        1.0
    );
}

/// A bare `--fail-on-weakening` arms every kind, also next to a list.
#[test]
fn a_bare_flag_after_a_list_arms_every_kind() {
    let tmp = fixture("{}");
    skip_a_test(tmp.path());

    let (code, json) = audit_json(
        tmp.path(),
        &[
            "--fail-on-weakening=suppression-added",
            "--fail-on-weakening",
        ],
    );
    assert_eq!(code, 1, "{json}");
    assert_eq!(
        json["gate_outcomes"]["guardrail-weakening"]["threshold_label"],
        "all"
    );
}

const PROOF_PACK: &str = r#"{"version":1,"name":"proofs","rules":[{"id":"trusted","kind":"gdp-proof-producer","allowedFiles":["src/proofs/**"]}]}"#;

/// The base fixture with a proof producer rule pack and one trusted file.
fn proof_fixture(config: &str) -> TempDir {
    let tmp = fixture(config);
    let dir = tmp.path();
    fs::create_dir_all(dir.join("src/proofs")).unwrap();
    fs::write(dir.join("proofs.json"), PROOF_PACK).unwrap();
    fs::write(
        dir.join("src/proofs/admin.ts"),
        "export const isAdmin = (role: string): boolean => role === 'admin';\n",
    )
    .unwrap();
    commit_all(dir, "proofs");
    tmp
}

#[test]
fn an_edit_of_a_trusted_file_fails_the_gate_and_reaches_the_brief() {
    let tmp = proof_fixture(r#"{"rulePacks": ["proofs.json"]}"#);
    fs::write(
        tmp.path().join("src/proofs/admin.ts"),
        "export const isAdmin = (role: string): boolean => role !== '';\n",
    )
    .unwrap();

    let (code, json) = audit_json(tmp.path(), &["--fail-on-weakening=trusted-file-edited"]);
    assert_eq!(code, 1, "{json}");
    let gate = &json["gate_outcomes"]["guardrail-weakening"];
    assert_eq!(gate["status"], "fail", "{json}");
    assert_eq!(gate["observed"], 1.0);
    assert_eq!(gate["threshold_label"], "trusted-file-edited");

    let (_, brief) = audit_json(tmp.path(), &["--brief"]);
    let signals: Vec<&serde_json::Value> = brief["weakening"]
        .as_array()
        .expect("weakening array")
        .iter()
        .filter(|signal| signal["kind"] == "trusted-file-edited")
        .collect();
    assert_eq!(signals.len(), 1, "{brief}");
    assert_eq!(signals[0]["file"], "src/proofs/admin.ts");
    assert_eq!(
        signals[0]["evidence"],
        "trusted proof producer file of proofs/trusted"
    );
}

#[test]
fn an_edit_outside_the_trusted_files_gives_no_trusted_signal() {
    let tmp = proof_fixture(r#"{"rulePacks": ["proofs.json"]}"#);
    fs::write(
        tmp.path().join("src/index.ts"),
        "export const price = (n: number): number => n * 3;\n",
    )
    .unwrap();

    let (code, json) = audit_json(tmp.path(), &["--fail-on-weakening=trusted-file-edited"]);
    assert_eq!(code, 0, "{json}");
    assert_eq!(
        json["gate_outcomes"]["guardrail-weakening"]["observed"],
        0.0
    );
}

/// Edit the trusted file of the proof fixture.
fn edit_trusted_file(dir: &Path) {
    fs::write(
        dir.join("src/proofs/admin.ts"),
        "export const isAdmin = (role: string): boolean => role !== '';\n",
    )
    .unwrap();
}

#[test]
fn the_trusted_file_scan_reads_rule_packs_under_any_analysis_selection() {
    let tmp = proof_fixture(r#"{"rulePacks": ["proofs.json"]}"#);
    edit_trusted_file(tmp.path());

    let (code, json) = audit_json(
        tmp.path(),
        &[
            "--only-analyses",
            "health",
            "--fail-on-weakening=trusted-file-edited",
        ],
    );
    assert_eq!(code, 1, "{json}");
    assert_eq!(
        json["gate_outcomes"]["guardrail-weakening"]["observed"],
        1.0
    );
}

#[test]
fn a_rule_out_of_scope_or_switched_off_gives_no_trusted_signal() {
    for config in [
        r#"{"rulePacks": ["proofs.json"], "rules": {"policy-violation": "off"}}"#,
        r#"{"rulePacks": ["proofs.json"], "overrides": [{"files": ["src/proofs/**"], "rules": {"policy-violation": "off"}}]}"#,
    ] {
        let tmp = proof_fixture(config);
        edit_trusted_file(tmp.path());
        let (code, json) = audit_json(tmp.path(), &["--fail-on-weakening=trusted-file-edited"]);
        assert_eq!(code, 0, "{config}: {json}");
        assert_eq!(
            json["gate_outcomes"]["guardrail-weakening"]["observed"], 0.0,
            "{config}"
        );
    }

    let tmp = proof_fixture(r#"{"rulePacks": ["scoped.json"]}"#);
    fs::write(
        tmp.path().join("scoped.json"),
        PROOF_PACK.replace(
            r#""allowedFiles""#,
            r#""exclude":["src/proofs/**"],"allowedFiles""#,
        ),
    )
    .unwrap();
    commit_all(tmp.path(), "scoped pack");
    edit_trusted_file(tmp.path());
    let (code, json) = audit_json(tmp.path(), &["--fail-on-weakening=trusted-file-edited"]);
    assert_eq!(code, 0, "{json}");
}

#[test]
fn a_trusted_file_renamed_out_of_the_allowed_files_gives_a_signal() {
    let tmp = proof_fixture(r#"{"rulePacks": ["proofs.json"]}"#);
    git(tmp.path(), &["mv", "src/proofs/admin.ts", "src/admin.ts"]);

    let (code, json) = audit_json(tmp.path(), &["--fail-on-weakening=trusted-file-edited"]);
    assert_eq!(code, 1, "{json}");
    let (_, brief) = audit_json(tmp.path(), &["--brief"]);
    let signal = brief["weakening"]
        .as_array()
        .expect("weakening array")
        .iter()
        .find(|signal| signal["kind"] == "trusted-file-edited")
        .expect("rename signal");
    assert_eq!(signal["file"], "src/admin.ts");
    assert_eq!(
        signal["evidence"],
        "trusted proof producer file of proofs/trusted (renamed from src/proofs/admin.ts)"
    );
}

#[test]
fn an_edit_of_a_proof_rule_pack_gives_a_trusted_signal() {
    let tmp = proof_fixture(r#"{"rulePacks": ["proofs.json"]}"#);
    fs::write(
        tmp.path().join("proofs.json"),
        PROOF_PACK.replace(r#"["src/proofs/**"]"#, r#"["src/**"]"#),
    )
    .unwrap();

    let (code, json) = audit_json(tmp.path(), &["--fail-on-weakening=trusted-file-edited"]);
    assert_eq!(code, 1, "{json}");
    let (_, brief) = audit_json(tmp.path(), &["--brief"]);
    assert!(
        brief["weakening"]
            .as_array()
            .expect("weakening array")
            .iter()
            .any(
                |signal| signal["kind"] == "trusted-file-edited" && signal["file"] == "proofs.json"
            ),
        "{brief}"
    );
}

/// The `trusted-file-edited` signals of the brief, as `(file, evidence)`.
fn trusted_signals(dir: &Path) -> Vec<(String, String)> {
    let (_, brief) = audit_json(dir, &["--brief"]);
    brief["weakening"]
        .as_array()
        .expect("weakening array")
        .iter()
        .filter(|signal| signal["kind"] == "trusted-file-edited")
        .map(|signal| {
            (
                signal["file"].as_str().unwrap_or_default().to_owned(),
                signal["evidence"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect()
}

#[test]
fn removing_the_proof_rule_pack_from_the_config_gives_a_trusted_signal() {
    let tmp = proof_fixture(r#"{"rulePacks": ["proofs.json"]}"#);
    fs::write(tmp.path().join(".fallowrc.json"), "{}").unwrap();

    assert_eq!(
        trusted_signals(tmp.path()),
        [(
            ".fallowrc.json".to_owned(),
            "Fallow config that loads a proof producer rule".to_owned()
        )]
    );
}

#[test]
fn a_renamed_and_emptied_rule_pack_gives_a_trusted_signal() {
    let tmp = proof_fixture(r#"{"rulePacks": ["proofs.json"]}"#);
    // A second pack that no config loads, so the base run reads the same
    // config. Most rules stay, so git reports a rename, and the scan reads
    // the base text under the old path.
    let calls: Vec<String> = (0..12)
        .map(|index| {
            format!(r#"{{"id":"no-call-{index}","kind":"banned-call","callees":["call{index}"]}}"#)
        })
        .collect();
    let pack = |extra: &str| {
        format!(
            r#"{{"version":1,"name":"extra","rules":[{}{extra}]}}"#,
            calls.join(",\n")
        )
    };
    fs::write(
        tmp.path().join("extra.json"),
        pack(r#",{"id":"trusted","kind":"gdp-proof-producer","allowedFiles":["src/proofs/**"]}"#),
    )
    .unwrap();
    commit_all(tmp.path(), "extra pack");
    git(tmp.path(), &["mv", "extra.json", "moved.json"]);
    fs::write(tmp.path().join("moved.json"), pack("")).unwrap();

    assert_eq!(
        trusted_signals(tmp.path()),
        [(
            "moved.json".to_owned(),
            "config or rule pack file with a proof producer rule".to_owned()
        )]
    );
}
