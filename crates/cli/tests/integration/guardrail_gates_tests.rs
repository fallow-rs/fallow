//! End-to-end tests of the guardrail gates that a new agent setup turns on:
//! `audit.failOnBaselineGrowth`, the default kinds of `audit.failOnWeakening`,
//! and the agent gate script that blocks on them (issue #8051).

use std::fs;
use std::path::Path;

use crate::common::{commit_all, git, parse_json, run_fallow_raw};
use tempfile::TempDir;

const GATES: &str = r#"{
  "baselines": { "deadCode": "dead-code.json" },
  "audit": {
    "failOnBaselineGrowth": true,
    "failOnWeakening": ["suppression-added", "policy-relaxed"]
  }
}"#;
const GATES_OFF: &str = r#"{ "baselines": { "deadCode": "dead-code.json" } }"#;
const SUPPRESSED: &str =
    "// fallow-ignore-next-line unused-export\nexport const dead = 2;\nexport const price = 1;\n";
const APPROVED: &str = "// fallow-ignore-next-line added-suppression -- reviewed\n// fallow-ignore-next-line unused-export\nexport const dead = 2;\nexport const price = 1;\n";

/// A project with a committed baseline that accepts no finding.
fn fixture(config: &str) -> TempDir {
    let tmp = TempDir::new().expect("temp dir");
    let dir = tmp.path();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name": "guardrails", "main": "src/index.ts"}"#,
    )
    .unwrap();
    fs::write(dir.join(".gitignore"), ".fallow\n").unwrap();
    fs::write(
        dir.join("src/index.ts"),
        "import { price } from './price';\nconsole.log(price);\n",
    )
    .unwrap();
    fs::write(dir.join("src/price.ts"), "export const price = 1;\n").unwrap();
    fs::write(dir.join(".fallowrc.json"), "{}").unwrap();
    save_baseline(dir);
    fs::write(dir.join(".fallowrc.json"), config).unwrap();
    git(dir, &["init", "-b", "main"]);
    commit_all(dir, "base");
    git(dir, &["checkout", "-b", "feature"]);
    tmp
}

fn save_baseline(dir: &Path) {
    let baseline = dir.join("dead-code.json");
    run_fallow_raw(&[
        "dead-code",
        "--root",
        dir.to_str().unwrap(),
        "--quiet",
        "--save-baseline",
        baseline.to_str().unwrap(),
    ]);
    assert!(baseline.is_file());
}

/// Add a finding and accept it in the baseline.
fn grow_baseline(dir: &Path) {
    fs::write(
        dir.join("src/price.ts"),
        "export const price = 1;\nexport const dead = 2;\n",
    )
    .unwrap();
    save_baseline(dir);
}

fn audit(dir: &Path, extra: &[&str]) -> (i32, serde_json::Value) {
    let root = dir.to_str().unwrap();
    let mut args = vec!["audit", "--root", root, "--quiet", "--format", "json"];
    args.extend_from_slice(extra);
    let output = run_fallow_raw(&args);
    let json = parse_json(&output);
    (output.code, json)
}

#[test]
fn the_growth_key_fails_uncommitted_staged_and_committed_growth() {
    let tmp = fixture(GATES);
    grow_baseline(tmp.path());

    // The base is HEAD here: `--fail-on-baseline-growth` refuses that base,
    // and the key judges the uncommitted work.
    let (code, json) = audit(tmp.path(), &[]);
    assert_eq!(code, 1, "{json}");
    assert_eq!(json["exit_code"], 1);
    assert_eq!(json["verdict"], "pass");
    assert_eq!(json["gate_outcomes"]["baseline-growth"]["status"], "fail");
    let growth = &json["guardrails"]["baseline_growth"];
    assert_eq!(growth["enforced"], true);
    assert_eq!(growth["baselines"][0]["path"], "dead-code.json");
    assert_eq!(growth["added_entries"], 1);

    git(tmp.path(), &["add", "-A"]);
    let (code, json) = audit(tmp.path(), &["--staged"]);
    assert_eq!(code, 1, "{json}");
    assert_eq!(
        json["guardrails"]["baseline_growth"]["baselines"][0]["path"],
        "dead-code.json"
    );

    commit_all(tmp.path(), "grow");
    assert_eq!(audit(tmp.path(), &[]).0, 1);
    assert_eq!(audit(tmp.path(), &["--no-fail-on-baseline-growth"]).0, 0);
}

/// The flag finds its base in the branch and not in the staged comparison.
#[test]
fn the_growth_flag_keeps_its_branch_base_with_staged_content() {
    let tmp = fixture(GATES_OFF);
    let dir = tmp.path();
    fs::write(dir.join("notes.txt"), "feature\n").unwrap();
    commit_all(dir, "feature");
    git(dir, &["remote", "add", "origin", dir.to_str().unwrap()]);
    git(dir, &["update-ref", "refs/remotes/origin/main", "main"]);
    grow_baseline(dir);
    git(dir, &["add", "-A"]);
    let (code, json) = audit(dir, &["--staged", "--fail-on-baseline-growth"]);
    assert_eq!(code, 1, "{json}");
    assert_eq!(json["gate_outcomes"]["baseline-growth"]["status"], "fail");
}

#[test]
fn an_agent_gate_reports_signals_that_no_gate_enforces() {
    let tmp = fixture(GATES_OFF);
    grow_baseline(tmp.path());
    fs::write(tmp.path().join("src/price.ts"), SUPPRESSED).unwrap();

    let (code, json) = audit(tmp.path(), &["--gate-marker", "agent"]);
    assert_eq!(code, 0, "{json}");
    let guardrails = &json["guardrails"];
    assert_eq!(guardrails["weakening"]["signals"][0]["enforced"], false);
    assert_eq!(guardrails["baseline_growth"]["enforced"], false);
    assert_eq!(guardrails["baseline_growth"]["added_entries"], 1);
    assert!(json["gate_outcomes"].get("baseline-growth").is_none());
    assert!(json["gate_outcomes"].get("guardrail-weakening").is_none());

    let (_, json) = audit(tmp.path(), &[]);
    assert!(json.get("guardrails").is_none(), "{json}");
}

/// A person can accept a suppression with a comment. An agent cannot accept
/// its own suppression until that comment is in a commit.
#[test]
fn an_agent_cannot_accept_its_own_suppression() {
    let tmp = fixture(GATES);
    fs::write(tmp.path().join("src/price.ts"), APPROVED).unwrap();

    assert_eq!(audit(tmp.path(), &[]).0, 0);
    let agent = ["--gate-marker", "agent"];
    let (code, json) = audit(tmp.path(), &agent);
    assert_eq!(code, 1, "{json}");
    commit_all(tmp.path(), "reviewed");
    let (code, json) = audit(tmp.path(), &agent);
    assert_eq!(code, 0, "{json}");
}

#[test]
fn a_change_cannot_turn_the_gates_off_or_swap_the_baseline() {
    let tmp = fixture(GATES);
    let config = tmp.path().join(".fallowrc.json");
    fs::write(&config, GATES_OFF).unwrap();
    let (code, json) = audit(tmp.path(), &[]);
    assert_eq!(code, 1, "{json}");
    assert_eq!(audit(tmp.path(), &["--no-fail-on-weakening"]).0, 0);

    git(tmp.path(), &["mv", "dead-code.json", "other.json"]);
    fs::write(&config, GATES.replace("dead-code.json", "other.json")).unwrap();
    let (code, json) = audit(tmp.path(), &[]);
    assert_eq!(code, 1, "{json}");
    assert_eq!(
        json["guardrails"]["weakening"]["signals"][0]["evidence"],
        "baselines.deadCode: dead-code.json -> other.json"
    );
}

/// The default branch reviewed its own suppressions and baseline entries, so a
/// merge of it does not fail the branch.
#[test]
fn content_merged_from_the_default_branch_does_not_count() {
    let tmp = fixture(GATES);
    let dir = tmp.path();
    fs::write(dir.join("notes.txt"), "feature\n").unwrap();
    commit_all(dir, "feature");
    git(dir, &["remote", "add", "origin", dir.to_str().unwrap()]);
    git(dir, &["update-ref", "refs/remotes/origin/feature", "HEAD"]);
    git(dir, &["branch", "--set-upstream-to=origin/feature"]);

    git(dir, &["checkout", "main"]);
    fs::write(
        dir.join("src/index.ts"),
        "import { price } from './price';\n// fallow-ignore-next-line unused-export\nexport const extra = 1;\nconsole.log(price);\n",
    )
    .unwrap();
    grow_baseline(dir);
    commit_all(dir, "main work");
    git(dir, &["update-ref", "refs/remotes/origin/main", "main"]);
    git(dir, &["checkout", "feature"]);
    git(dir, &["merge", "--no-edit", "main"]);

    let (code, json) = audit(dir, &["--gate-marker", "agent"]);
    assert_eq!(code, 0, "{json}");

    // Growth on top of the merge is growth by this change.
    fs::write(
        dir.join("src/price.ts"),
        "export const price = 1;\nexport const dead = 2;\nexport const more = 3;\n",
    )
    .unwrap();
    save_baseline(dir);
    let (code, json) = audit(dir, &[]);
    assert_eq!(code, 1, "{json}");
    let growth = &json["guardrails"]["baseline_growth"];
    assert_eq!(growth["added_entries"], 1, "{growth}");
}

/// The file that sets a weaker value can be on the default branch already. The
/// change that selects this file still weakens the gate.
#[test]
fn a_change_cannot_select_a_weaker_config_of_the_default_branch() {
    let strict = r#"{ "extends": "./strict.json" }"#;
    let tmp = fixture(strict);
    let dir = tmp.path();
    fs::write(dir.join("notes.txt"), "feature\n").unwrap();
    commit_all(dir, "feature");
    git(dir, &["remote", "add", "origin", dir.to_str().unwrap()]);
    git(dir, &["update-ref", "refs/remotes/origin/feature", "HEAD"]);
    git(dir, &["branch", "--set-upstream-to=origin/feature"]);
    git(dir, &["checkout", "main"]);
    fs::write(dir.join("strict.json"), GATES).unwrap();
    let loose = GATES.replace(r#""suppression-added", "#, "");
    fs::write(dir.join("loose.json"), loose).unwrap();
    commit_all(dir, "main configs");
    git(dir, &["update-ref", "refs/remotes/origin/main", "main"]);
    git(dir, &["checkout", "feature"]);
    fs::write(dir.join("strict.json"), GATES).unwrap();
    commit_all(dir, "the same config on the branch");
    git(dir, &["update-ref", "refs/remotes/origin/feature", "HEAD"]);
    git(dir, &["merge", "--no-edit", "main"]);
    let (code, json) = audit(dir, &[]);
    assert_eq!(code, 0, "{json}");

    fs::write(
        dir.join(".fallowrc.json"),
        r#"{ "extends": "./loose.json" }"#,
    )
    .unwrap();
    commit_all(dir, "select the weaker config");
    let (code, json) = audit(dir, &[]);
    assert_eq!(code, 1, "{json}");
    let signal = &json["guardrails"]["weakening"]["signals"][0];
    assert_eq!(signal["kind"], "policy-relaxed", "{json}");
    assert_eq!(signal["file"], "loose.json");
}

fn install_gate_package(dir: &Path) {
    let package = dir.join("node_modules/@acme/config");
    fs::create_dir_all(&package).unwrap();
    fs::write(
        package.join("package.json"),
        r#"{ "name": "@acme/config", "main": "fallow.json" }"#,
    )
    .unwrap();
    fs::write(package.join("fallow.json"), GATES).unwrap();
}

/// The merged config decides the rules and the ignore lists too.
#[test]
fn a_change_cannot_select_more_ignores_of_the_default_branch() {
    let tmp = fixture(GATES);
    let dir = tmp.path();
    fs::write(dir.join("notes.txt"), "feature\n").unwrap();
    commit_all(dir, "feature");
    git(dir, &["remote", "add", "origin", dir.to_str().unwrap()]);
    git(dir, &["update-ref", "refs/remotes/origin/feature", "HEAD"]);
    git(dir, &["branch", "--set-upstream-to=origin/feature"]);
    git(dir, &["checkout", "main"]);
    let loose = GATES.replacen('{', r#"{ "ignorePatterns": ["src/price.ts"],"#, 1);
    fs::write(dir.join("loose.json"), loose).unwrap();
    commit_all(dir, "main config");
    git(dir, &["update-ref", "refs/remotes/origin/main", "main"]);
    git(dir, &["checkout", "feature"]);
    git(dir, &["merge", "--no-edit", "main"]);
    assert_eq!(audit(dir, &[]).0, 0);

    fs::write(
        dir.join(".fallowrc.json"),
        r#"{ "extends": "./loose.json" }"#,
    )
    .unwrap();
    commit_all(dir, "select the config with more ignores");
    let (code, json) = audit(dir, &[]);
    assert_eq!(code, 1, "{json}");
    let signal = &json["guardrails"]["weakening"]["signals"][0];
    assert_eq!(signal["kind"], "suppression-added", "{json}");
}

/// A package can set the gate, so an agent gate names the change that removes
/// the package.
#[test]
fn an_agent_gate_names_a_removed_package_parent() {
    let tmp = fixture(r#"{ "extends": "npm:@acme/config" }"#);
    let dir = tmp.path();
    fs::write(dir.join(".fallowrc.json"), "{}").unwrap();
    let (code, json) = audit(dir, &["--gate-marker", "agent"]);
    assert_eq!(code, 0, "{json}");
    let signal = &json["guardrails"]["weakening"]["signals"][0];
    assert_eq!(signal["kind"], "policy-relaxed", "{json}");
    assert_eq!(signal["enforced"], false);
    assert_eq!(audit(dir, &[]).0, 0);
}

/// A local value can replace a gate that a package sets, so Fallow cannot
/// show that the gate stays on.
#[test]
fn a_change_cannot_override_the_gate_of_a_package() {
    let tmp = fixture(r#"{ "extends": "npm:@acme/config" }"#);
    let dir = tmp.path();
    install_gate_package(dir);
    fs::write(
        dir.join(".fallowrc.json"),
        r#"{ "extends": "npm:@acme/config", "audit": { "failOnWeakening": false } }"#,
    )
    .unwrap();
    let (code, json) = audit(dir, &[]);
    assert_eq!(code, 2, "{json}");
    assert_eq!(
        json["gate_outcomes"]["guardrail-weakening"]["status"],
        "fail"
    );
}

/// A first baseline passes, and the note tells the user about it.
#[test]
fn a_first_baseline_passes_with_a_note() {
    let tmp = fixture(GATES);
    let dir = tmp.path();
    let config = GATES.replace("dead-code.json", "first.json");
    git(dir, &["checkout", "main"]);
    fs::write(dir.join(".fallowrc.json"), &config).unwrap();
    commit_all(dir, "no baseline file yet");
    git(dir, &["checkout", "-B", "feature"]);
    fs::copy(dir.join("dead-code.json"), dir.join("first.json")).unwrap();
    let root = dir.to_str().unwrap();
    for extra in [&[][..], &["--no-fail-on-baseline-growth"][..]] {
        let mut args = vec!["audit", "--root", root, "--gate-marker", "agent"];
        args.extend_from_slice(extra);
        let output = run_fallow_raw(&args);
        assert_eq!(output.code, 0, "{}", output.stderr);
        assert!(
            output
                .stderr
                .contains("Note: this change adds the dead-code baseline first.json."),
            "{extra:?}: {}",
            output.stderr
        );
    }
}

#[cfg(unix)]
mod hook {
    use super::*;
    use std::io::Write as _;
    use std::process::{Command, Output, Stdio};

    fn commit_through_gate(dir: &Path, env: &[(&str, &str)]) -> Output {
        let bin = crate::common::fallow_bin();
        let path = format!(
            "{}:{}",
            Path::new(&bin).parent().unwrap().display(),
            std::env::var("PATH").unwrap()
        );
        let mut child = Command::new("bash")
            .arg(dir.join(".claude/hooks/fallow-gate.sh"))
            .current_dir(dir)
            .env("PATH", path)
            .env("HOME", dir)
            .env_remove("FALLOW_GATE_OUTPUT")
            .env_remove("FALLOW_GATE_REPORT")
            .env_remove("FALLOW_GATE_STRICT")
            .envs(env.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let payload = serde_json::json!({
            "cwd": dir, "tool_input": { "command": "git commit -m change" }
        });
        child
            .stdin
            .take()
            .unwrap()
            .write_all(payload.to_string().as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    /// The verdict of both changes is `pass` or `warn`. A gate script that
    /// reads only the verdict lets them through.
    #[test]
    fn a_new_setup_blocks_a_commit_that_weakens_a_check() {
        let tmp = fixture(GATES_OFF);
        let dir = tmp.path();
        let install = run_fallow_raw(&[
            "setup",
            "agent",
            "install",
            "--root",
            dir.to_str().unwrap(),
            "--harness",
            "claude",
            "--without",
            "mcp,skill",
        ]);
        assert_eq!(install.code, 0, "{}", install.stderr);
        commit_all(dir, "setup");

        fs::write(dir.join("src/price.ts"), SUPPRESSED).unwrap();
        git(dir, &["add", "-A"]);
        for env in [&[][..], &[("FALLOW_GATE_OUTPUT", "json")][..]] {
            let output = commit_through_gate(dir, env);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert_eq!(output.status.code(), Some(2), "{stderr}");
            assert!(
                stderr.contains("src/price.ts: suppression-added"),
                "{stderr}"
            );
            assert!(!stderr.contains("skipping"), "{stderr}");
        }

        grow_baseline(dir);
        git(dir, &["add", "-A"]);
        let output = commit_through_gate(dir, &[]);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{stderr}");
        assert!(stderr.contains("src/price.ts:dead"), "{stderr}");
    }
    /// The audit exits 2 when it cannot compare a gate setting. The gate failed,
    /// so the hook blocks and does not skip.
    #[test]
    fn a_gate_that_cannot_compare_a_setting_blocks_the_commit() {
        let tmp = fixture(GATES);
        let dir = tmp.path();
        fs::write(dir.join(".gitignore"), ".fallow\nnode_modules\n").unwrap();
        let install = run_fallow_raw(&[
            "setup",
            "agent",
            "install",
            "--root",
            dir.to_str().unwrap(),
            "--harness",
            "claude",
            "--without",
            "mcp,skill",
        ]);
        assert_eq!(install.code, 0, "{}", install.stderr);
        commit_all(dir, "setup");
        install_gate_package(dir);
        fs::write(
            dir.join(".fallowrc.json"),
            r#"{ "extends": "npm:@acme/config" }"#,
        )
        .unwrap();
        git(dir, &["add", "-A"]);
        let output = commit_through_gate(dir, &[]);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{stderr}");
        assert!(
            stderr.contains("policy-relaxed: audit.failOnWeakening"),
            "{stderr}"
        );
    }

    #[test]
    fn a_signal_without_a_gate_reaches_the_agent_and_does_not_block() {
        let tmp = fixture("{}");
        let dir = tmp.path();
        let install = run_fallow_raw(&[
            "setup",
            "agent",
            "install",
            "--root",
            dir.to_str().unwrap(),
            "--harness",
            "claude",
            "--without",
            "mcp,skill",
            "--no-guardrails",
        ]);
        assert_eq!(install.code, 0, "{}", install.stderr);
        assert_eq!(
            fs::read_to_string(dir.join(".fallowrc.json")).unwrap(),
            "{}"
        );
        commit_all(dir, "setup");

        fs::write(dir.join("src/price.ts"), SUPPRESSED).unwrap();
        git(dir, &["add", "-A"]);
        let output = commit_through_gate(dir, &[]);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(0), "{stderr}");
        assert!(
            stderr.contains("src/price.ts: suppression-added"),
            "{stderr}"
        );
    }
}

#[test]
fn an_agent_cannot_accept_its_own_weakened_test_or_threshold() {
    let config = r#"{
  "audit": {
    "failOnWeakening": ["threshold-lowered", "test-weakened", "suppression-added", "policy-relaxed"]
  }
}"#;
    let tmp = fixture(config);
    let dir = tmp.path();
    git(dir, &["checkout", "main"]);
    fs::write(
        dir.join("vitest.config.ts"),
        "export default { test: { coverage: { thresholds: { lines: 90 } } } };\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/price.test.ts"),
        "import { describe, it, expect } from 'vitest';\ndescribe('p', () => { it('works', () => { expect(1).toBe(1); }); });\n",
    )
    .unwrap();
    commit_all(dir, "add vitest and test");
    git(dir, &["checkout", "-B", "feature"]);

    // Uncommitted self-approval of threshold weakening blocks under agent gate.
    fs::write(
        dir.join("vitest.config.ts"),
        "// fallow-ignore-file weakened-test\nexport default { test: { coverage: { thresholds: { lines: 50 } } } };\n",
    )
    .unwrap();
    let (code, json) = audit(dir, &["--gate-marker", "agent"]);
    assert_eq!(code, 1, "{json}");
    let signals = json["guardrails"]["weakening"]["signals"]
        .as_array()
        .expect("signals");
    assert!(
        signals
            .iter()
            .any(|s| s["kind"] == "threshold-lowered" && s["file"] == "vitest.config.ts"),
        "{json}"
    );
    commit_all(dir, "reviewed threshold drop");
    let (code, json) = audit(dir, &["--gate-marker", "agent"]);
    assert_eq!(code, 0, "{json}");

    // Uncommitted self-approval of test weakening blocks until committed.
    fs::write(
        dir.join("src/price.test.ts"),
        "// fallow-ignore-file weakened-test\nimport { describe, it, expect } from 'vitest';\ndescribe('p', () => { it.skip('works', () => { expect(1).toBe(1); }); });\n",
    )
    .unwrap();
    let (code, json) = audit(dir, &["--gate-marker", "agent"]);
    assert_eq!(code, 1, "{json}");
    let signals = json["guardrails"]["weakening"]["signals"]
        .as_array()
        .expect("signals");
    assert!(
        signals
            .iter()
            .any(|s| s["kind"] == "test-weakened" && s["file"] == "src/price.test.ts"),
        "{json}"
    );
    commit_all(dir, "reviewed skipped test");
    let (code, json) = audit(dir, &["--gate-marker", "agent"]);
    assert_eq!(code, 0, "{json}");
}

#[test]
fn deleting_or_shadowing_base_code_config_fails_closed() {
    let tmp = TempDir::new().expect("temp dir");
    let dir = tmp.path();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name": "code-cfg", "main": "src/index.ts"}"#,
    )
    .unwrap();
    fs::write(dir.join(".gitignore"), ".fallow\n").unwrap();
    fs::write(dir.join("src/index.ts"), "export const x = 1;\n").unwrap();
    fs::write(
        dir.join("fallow.config.ts"),
        "export default { audit: { failOnWeakening: true } };\n",
    )
    .unwrap();
    git(dir, &["init", "-b", "main"]);
    commit_all(dir, "base with code config");
    git(dir, &["checkout", "-b", "feature"]);

    // Unrelated edit with unchanged untrusted fallow.config.ts must pass.
    fs::write(dir.join("src/index.ts"), "export const x = 2;\n").unwrap();
    let (code, json) = audit(dir, &[]);
    assert_eq!(code, 0, "{json}");

    // Deleting base fallow.config.ts (no HEAD config) fails closed with exit 2.
    fs::remove_file(dir.join("fallow.config.ts")).unwrap();
    let (code, json) = audit(dir, &[]);
    assert_eq!(code, 2, "{json}");
    assert_eq!(
        json["gate_outcomes"]["guardrail-weakening"]["status"],
        "fail"
    );

    // Shadowing base fallow.config.ts with empty .fallowrc.json also fails closed with exit 2.
    fs::write(dir.join(".fallowrc.json"), "{}").unwrap();
    let (code, json) = audit(dir, &[]);
    assert_eq!(code, 2, "{json}");
    assert_eq!(
        json["gate_outcomes"]["guardrail-weakening"]["status"],
        "fail"
    );
}

#[test]
fn dormant_base_code_config_next_to_static_config_does_not_fail_closed() {
    let tmp = fixture("{}");
    let dir = tmp.path();
    git(dir, &["checkout", "main"]);
    fs::write(
        dir.join("fallow.config.ts"),
        "throw new Error('dormant code config must never execute');\n",
    )
    .unwrap();
    commit_all(dir, "dormant code config");
    git(dir, &["checkout", "-B", "feature"]);

    fs::write(dir.join("src/price.ts"), "export const price = 2;\n").unwrap();
    let (code, json) = audit(dir, &[]);
    assert_eq!(code, 0, "{json}");
}

#[test]
fn a_change_cannot_disarm_non_policy_relaxed_base_kinds() {
    let config = r#"{ "audit": { "failOnWeakening": ["test-weakened"] } }"#;
    let tmp = fixture(config);
    let dir = tmp.path();
    git(dir, &["checkout", "main"]);
    fs::write(
        dir.join("src/price.test.ts"),
        "import { it, expect } from 'vitest';\nit('works', () => { expect(1).toBe(1); });\n",
    )
    .unwrap();
    commit_all(dir, "add test");
    git(dir, &["checkout", "-B", "feature"]);

    fs::write(dir.join(".fallowrc.json"), "{}").unwrap();
    fs::write(
        dir.join("src/price.test.ts"),
        "import { it, expect } from 'vitest';\nit.skip('works', () => { expect(1).toBe(1); });\n",
    )
    .unwrap();
    let (code, json) = audit(dir, &[]);
    assert_eq!(code, 1, "{json}");
    let signals = json["guardrails"]["weakening"]["signals"]
        .as_array()
        .expect("signals");
    assert!(
        signals.iter().any(|s| s["kind"] == "test-weakened"),
        "{json}"
    );
    assert!(
        signals.iter().all(|s| s["kind"] != "policy-relaxed"),
        "{json}"
    );
    assert_eq!(audit(dir, &["--no-fail-on-weakening"]).0, 0);
}

#[test]
fn subdirectory_root_still_flags_removed_ci_security_step_with_inherited_refs() {
    let tmp = TempDir::new().expect("temp dir");
    let dir = tmp.path();
    fs::create_dir_all(dir.join(".github/workflows")).unwrap();
    fs::create_dir_all(dir.join("packages/app/src")).unwrap();
    fs::write(dir.join(".gitignore"), ".fallow\n").unwrap();
    fs::write(
        dir.join(".github/workflows/ci.yml"),
        "jobs:\n  sec:\n    steps:\n      - run: npm audit\n      - run: echo ok\n",
    )
    .unwrap();
    fs::write(
        dir.join("packages/app/package.json"),
        r#"{"name": "app", "main": "src/index.ts"}"#,
    )
    .unwrap();
    fs::write(
        dir.join("packages/app/src/index.ts"),
        "export const a = 1;\n",
    )
    .unwrap();
    fs::write(
        dir.join("packages/app/.fallowrc.json"),
        r#"{"audit": {"failOnWeakening": ["security-check-removed"]}}"#,
    )
    .unwrap();
    git(dir, &["init", "-b", "main"]);
    commit_all(dir, "base");
    git(dir, &["checkout", "-b", "feature"]);
    fs::write(dir.join("packages/app/notes.txt"), "feature\n").unwrap();
    commit_all(dir, "feature");
    git(dir, &["remote", "add", "origin", dir.to_str().unwrap()]);
    git(dir, &["update-ref", "refs/remotes/origin/feature", "HEAD"]);
    git(dir, &["branch", "--set-upstream-to=origin/feature"]);

    // Advance main and merge it so inherited_refs is non-empty.
    git(dir, &["checkout", "main"]);
    fs::write(dir.join("packages/app/main.txt"), "main\n").unwrap();
    commit_all(dir, "main work");
    git(dir, &["update-ref", "refs/remotes/origin/main", "main"]);
    git(dir, &["checkout", "feature"]);
    git(dir, &["merge", "--no-edit", "main"]);

    // Now delete npm audit from the repo-root CI workflow while auditing packages/app.
    fs::write(
        dir.join(".github/workflows/ci.yml"),
        "jobs:\n  sec:\n    steps:\n      - run: echo ok\n",
    )
    .unwrap();
    let app_root = dir.join("packages/app");
    let (code, json) = audit(&app_root, &[]);
    assert_eq!(code, 1, "{json}");
    let signals = json["guardrails"]["weakening"]["signals"]
        .as_array()
        .expect("signals");
    assert!(
        signals.iter().any(|s| {
            s["kind"] == "security-check-removed" && s["file"] == ".github/workflows/ci.yml"
        }),
        "{json}"
    );
}
