//! End-to-end exit-code contract for the `fallow security --gate new` regression
//! gate (issue #886): a new security-sinks candidate on a changed LINE exits 8; a
//! diff that touches the file but not the sink line exits 0; a gate with no diff
//! source hard-errors (exit 2), never a green gate.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap/expect to keep fixture setup concise"
)]

use crate::common::{commit_all, fallow_bin, fixture_path, git};
use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};

/// Run `fallow security --gate <gate>` against `root`, optionally piping
/// `stdin` (a unified diff for `--diff-stdin`). Returns `(exit_code, stdout)`.
fn run_security_gate(
    root: &Path,
    gate: &str,
    extra: &[&str],
    stdin: Option<&str>,
) -> (i32, String) {
    let mut cmd = Command::new(fallow_bin());
    cmd.args(["security", "--gate", gate, "--format", "json", "--quiet"])
        .arg("--root")
        .arg(root)
        .args(extra)
        .env("RUST_LOG", "")
        .env("NO_COLOR", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if stdin.is_some() {
        cmd.stdin(Stdio::piped());
    }
    let mut child = cmd.spawn().unwrap();
    if let Some(text) = stdin {
        child
            .stdin
            .take()
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
    }
    let out = child.wait_with_output().unwrap();
    let code = crate::common::exit_code(&out);
    if matches!(code, 0 | 8) {
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(report["exit_code"], code);
    }
    (
        crate::common::exit_code(&out),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

fn run_security_gate_new(root: &Path, extra: &[&str], stdin: Option<&str>) -> (i32, String) {
    run_security_gate(root, "new", extra, stdin)
}

fn parse_gate(stdout: &str) -> serde_json::Value {
    serde_json::from_str(stdout).expect("security gate output should be valid JSON")
}

fn write_reachability_project(root: &Path, imports_component: bool) {
    std::fs::create_dir_all(root.join("src")).expect("src dir");
    std::fs::write(
        root.join("package.json"),
        r#"{
  "name": "security-newly-reachable-fixture",
  "version": "0.0.0",
  "private": true,
  "main": "src/index.ts",
  "dependencies": {
    "react": "19.0.0"
  }
}
"#,
    )
    .expect("package");
    std::fs::write(
        root.join("tsconfig.json"),
        r#"{
  "compilerOptions": {
    "jsx": "react-jsx"
  },
  "include": ["src"]
}
"#,
    )
    .expect("tsconfig");
    std::fs::write(
        root.join("src/component.tsx"),
        "export const Markup = (props: { html: string }): JSX.Element => {\n  return <div dangerouslySetInnerHTML={{ __html: props.html }} />;\n};\n",
    )
    .expect("component");
    let index = if imports_component {
        "import { Markup } from './component';\n\nexport const render = Markup;\n"
    } else {
        "export const render = () => 'ok';\n"
    };
    std::fs::write(root.join("src/index.ts"), index).expect("index");
}

fn newly_reachable_repo(imports_in_base: bool, imports_in_head: bool) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    git(dir.path(), &["init", "-q"]);
    write_reachability_project(dir.path(), imports_in_base);
    commit_all(dir.path(), "base");
    write_reachability_project(dir.path(), imports_in_head);
    std::fs::write(
        dir.path().join("src/change.ts"),
        format!("export const marker = '{imports_in_base}-{imports_in_head}';\n"),
    )
    .expect("head marker");
    commit_all(dir.path(), "head");
    dir
}

/// Adds the `dangerouslySetInnerHTML` sink line (the fixture's `src/component.tsx`
/// anchor is line 3) as a `+` line, so the gate sees a NEW sink.
const SINK_DIFF: &str = "diff --git a/src/component.tsx b/src/component.tsx\n\
--- a/src/component.tsx\n\
+++ b/src/component.tsx\n\
@@ -2,0 +3,1 @@\n\
+  return <div dangerouslySetInnerHTML={{ __html: props.html }} />;\n";

/// Touches the same file but on line 1 (a comment), NOT the sink line: the
/// pre-existing sink must NOT trip the gate.
const NON_SINK_DIFF: &str = "diff --git a/src/component.tsx b/src/component.tsx\n\
--- a/src/component.tsx\n\
+++ b/src/component.tsx\n\
@@ -0,0 +1,1 @@\n\
+// a fresh comment line\n";

#[test]
fn gate_requires_a_choice_when_the_default_would_hide_a_failure() {
    let root = fixture_path("security-dangerous-html");
    let (code, stdout) = run_security_gate_new(&root, &["--diff-stdin"], Some(SINK_DIFF));
    assert_eq!(code, 2, "{stdout}");
    assert!(parse_gate(&stdout).to_string().contains("--candidates"));
    let (code, stdout) = run_security_gate_new(&root, &["--diff-stdin"], Some(NON_SINK_DIFF));
    assert_eq!(code, 0, "{stdout}");
}

#[test]
fn gate_exits_8_when_diff_adds_a_new_sink() {
    let root = fixture_path("security-dangerous-html");
    let (code, stdout) =
        run_security_gate_new(&root, &["--candidates", "--diff-stdin"], Some(SINK_DIFF));
    assert_eq!(
        code, 8,
        "a new sink in changed lines must exit 8; stdout: {stdout}"
    );
    let gate = parse_gate(&stdout);
    assert_eq!(gate["gate"]["verdict"], "fail");
    assert_eq!(gate["gate"]["new_count"], 1);
}

#[test]
fn gate_exits_0_when_diff_touches_file_but_not_sink_line() {
    let root = fixture_path("security-dangerous-html");
    let (code, stdout) = run_security_gate_new(
        &root,
        &["--candidates", "--diff-stdin"],
        Some(NON_SINK_DIFF),
    );
    assert_eq!(
        code, 0,
        "a pre-existing sink in a touched file (anchor not added) must exit 0; stdout: {stdout}"
    );
    let gate = parse_gate(&stdout);
    assert_eq!(gate["gate"]["verdict"], "pass");
    assert_eq!(gate["gate"]["new_count"], 0);
}

#[test]
fn gate_exits_2_without_a_diff_source() {
    let root = fixture_path("security-dangerous-html");
    let (code, _) = run_security_gate_new(&root, &[], None);
    assert_eq!(
        code, 2,
        "a gate with no diff source must hard-error (exit 2), never a green gate"
    );
}

#[test]
fn gate_supersedes_fail_on_findings_when_no_new_sink() {
    // `--fail-on-findings` alone would exit 1 (the fixture has pre-existing
    // candidates). In gate mode the gate is authoritative: no NEW sink in the
    // changed lines exits 0, NOT 1 (the gate must not re-gate the backlog).
    let root = fixture_path("security-dangerous-html");
    let (code, stdout) = run_security_gate_new(
        &root,
        &["--candidates", "--diff-stdin", "--fail-on-findings"],
        Some(NON_SINK_DIFF),
    );
    assert_eq!(
        code, 0,
        "gate must supersede --fail-on-findings when no new sink; stdout: {stdout}"
    );
}

#[test]
fn newly_reachable_gate_exits_8_when_existing_sink_becomes_entry_reachable() {
    let repo = newly_reachable_repo(false, true);
    let (code, stdout) = run_security_gate(
        repo.path(),
        "newly-reachable",
        &["--candidates", "--changed-since", "HEAD~1", "--no-cache"],
        None,
    );
    assert_eq!(
        code, 8,
        "existing sink becoming entry-reachable must exit 8; stdout: {stdout}"
    );
    let gate = parse_gate(&stdout);
    assert_eq!(gate["gate"]["mode"], "newly-reachable");
    assert_eq!(gate["gate"]["new_count"], 1);
}

#[test]
fn newly_reachable_gate_exits_0_when_sink_was_already_reachable_in_base() {
    let repo = newly_reachable_repo(true, true);
    let (code, stdout) = run_security_gate(
        repo.path(),
        "newly-reachable",
        &["--candidates", "--changed-since", "HEAD~1", "--no-cache"],
        None,
    );
    assert_eq!(
        code, 0,
        "already-reachable sink must not trip newly-reachable gate; stdout: {stdout}"
    );
    let gate = parse_gate(&stdout);
    assert_eq!(gate["gate"]["verdict"], "pass");
}

/// `main` cut the import of the component after the fork. The branch did not
/// make the sink reachable.
#[test]
fn newly_reachable_gate_ignores_later_commits_of_the_base_branch() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    git(root, &["init", "-q", "-b", "main"]);
    write_reachability_project(root, true);
    commit_all(root, "fork point");
    git(root, &["checkout", "-q", "-b", "feature"]);
    std::fs::write(root.join("src/change.ts"), "export const marker = 1;\n").expect("change");
    commit_all(root, "feature");
    git(root, &["checkout", "-q", "main"]);
    write_reachability_project(root, false);
    commit_all(root, "main cuts the import");
    git(root, &["checkout", "-q", "feature"]);

    let (code, stdout) = run_security_gate(
        root,
        "newly-reachable",
        &["--candidates", "--changed-since", "main", "--no-cache"],
        None,
    );
    assert_eq!(code, 0, "stdout: {stdout}");
    assert_eq!(parse_gate(&stdout)["gate"]["new_count"], 0);
}

/// A CI checkout of depth 1 has both tips and no common commit. The gate then
/// compares with the ref, and the log names that commit.
#[test]
fn newly_reachable_gate_without_a_merge_base_names_the_compared_commit() {
    let dir = tempfile::tempdir().expect("tempdir");
    let origin = dir.path().join("origin");
    let clone = dir.path().join("clone");
    std::fs::create_dir(&origin).expect("origin dir");
    git(&origin, &["init", "-q", "-b", "main"]);
    write_reachability_project(&origin, false);
    commit_all(&origin, "first");
    git(&origin, &["checkout", "-q", "-b", "feature"]);
    write_reachability_project(&origin, true);
    commit_all(&origin, "feature");
    let tip = crate::common::git_capture(&origin, &["rev-parse", "main"]);
    let origin_path = origin.to_str().expect("UTF-8 path");
    let clone_path = clone.to_str().expect("UTF-8 path");
    let mut args = vec!["clone", "-q", "--no-local", "--depth", "1"];
    args.extend(["--no-single-branch", origin_path, clone_path]);
    git(dir.path(), &args);

    let mut args = vec!["security", "--gate", "newly-reachable", "--candidates"];
    args.extend(["--root", clone_path, "--changed-since", "origin/main"]);
    args.extend(["--no-cache", "--format", "json", "--quiet"]);
    let output = crate::common::fallow_command()
        .args(args)
        .env_remove("RUST_LOG")
        .output()
        .expect("fallow should run");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(8), "stderr: {stderr}");
    assert!(stderr.contains(tip.trim()), "stderr: {stderr}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(parse_gate(&stdout)["gate"]["new_count"], 1);
}

#[test]
fn newly_reachable_gate_exits_0_when_sink_remains_unreachable_in_head() {
    let repo = newly_reachable_repo(false, false);
    let (code, stdout) = run_security_gate(
        repo.path(),
        "newly-reachable",
        &["--candidates", "--changed-since", "HEAD~1", "--no-cache"],
        None,
    );
    assert_eq!(
        code, 0,
        "unreachable sink must not trip newly-reachable gate; stdout: {stdout}"
    );
    let gate = parse_gate(&stdout);
    assert_eq!(gate["gate"]["new_count"], 0);
}

#[test]
fn newly_reachable_gate_exits_2_with_diff_only_input() {
    let root = fixture_path("security-dangerous-html");
    let (code, _) = run_security_gate(
        &root,
        "newly-reachable",
        &["--diff-stdin"],
        Some(NON_SINK_DIFF),
    );
    assert_eq!(
        code, 2,
        "newly-reachable gate requires a base ref, not only a diff"
    );
}

/// The base side reads the config file of the base commit. The base config
/// ignores the component, so its sink is not reachable on the base side, and
/// the head config analyzes it: the gate reports the sink as newly
/// reachable.
#[test]
fn newly_reachable_gate_reads_the_base_config_on_the_base_side() {
    let dir = tempfile::tempdir().expect("tempdir");
    git(dir.path(), &["init", "-q"]);
    write_reachability_project(dir.path(), true);
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"ignorePatterns": ["src/component.tsx"]}"#,
    )
    .expect("base config");
    commit_all(dir.path(), "base");
    std::fs::write(dir.path().join(".fallowrc.json"), "{}").expect("head config");
    commit_all(dir.path(), "head");
    let (code, stdout) = run_security_gate(
        dir.path(),
        "newly-reachable",
        &["--candidates", "--changed-since", "HEAD~1", "--no-cache"],
        None,
    );
    assert_eq!(code, 8, "stdout: {stdout}");
    assert_eq!(parse_gate(&stdout)["gate"]["verdict"], "fail");
}

/// A base config file that does not load gives the base side the config file
/// of the head run, as the base pass of `fallow audit` does. The sink is
/// reachable on both sides, so the gate passes.
#[test]
fn newly_reachable_gate_reads_the_head_config_when_the_base_config_does_not_load() {
    let dir = tempfile::tempdir().expect("tempdir");
    git(dir.path(), &["init", "-q"]);
    write_reachability_project(dir.path(), true);
    std::fs::write(dir.path().join(".fallowrc.json"), "{ bad").expect("base config");
    commit_all(dir.path(), "base");
    std::fs::write(dir.path().join(".fallowrc.json"), "{}").expect("head config");
    std::fs::write(
        dir.path().join("src/change.ts"),
        "export const marker = 1;\n",
    )
    .expect("head change");
    commit_all(dir.path(), "head");
    let (code, stdout) = run_security_gate(
        dir.path(),
        "newly-reachable",
        &["--candidates", "--changed-since", "HEAD~1", "--no-cache"],
        None,
    );
    assert_eq!(code, 0, "stdout: {stdout}");
    assert_eq!(parse_gate(&stdout)["gate"]["verdict"], "pass");
}

/// The base reads `paths` from an installed tsconfig preset. An edit of the
/// preset in place, with no lockfile change, makes the cached base stale.
#[test]
fn newly_reachable_gate_drops_a_cached_base_when_an_installed_preset_changes() {
    let repo = newly_reachable_repo(true, true);
    let root = repo.path();
    let write = |path: &str, content: &str| {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, content).expect("write");
    };
    let preset = "node_modules/preset/base.json";
    write(".gitignore", "node_modules\n.fallow\n");
    write("tsconfig.json", r#"{"extends": "preset/base.json"}"#);
    write(
        "src/index.ts",
        "import { Markup } from '@app/component';\n\nexport const render = Markup;\n",
    );
    commit_all(root, "alias base");
    write("src/change.ts", "export const marker = 'alias';\n");
    commit_all(root, "alias head");
    let gate = || {
        run_security_gate(
            root,
            "newly-reachable",
            &["--changed-since", "HEAD~1"],
            None,
        )
    };

    write(preset, r#"{"compilerOptions": {"jsx": "react-jsx"}}"#);
    let (code, stdout) = gate();
    assert_eq!(code, 0, "no alias, not reachable; stdout: {stdout}");
    write(
        preset,
        r#"{"compilerOptions": {"jsx": "react-jsx", "paths": {"@app/*": ["${configDir}/src/*"]}}}"#,
    );
    let (code, stdout) = gate();

    assert_eq!(code, 0, "reachable on both sides; stdout: {stdout}");
}

/// An override can turn on a rule that is off for the project. The base of a
/// run that skips this rule has no finding for it, so a later run that selects
/// the rule must not use that base.
#[test]
fn newly_reachable_gate_does_not_share_a_cached_base_between_rule_selections() {
    let repo = newly_reachable_repo(true, true);
    let root = repo.path();
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"rules": {"dangerous-html": "off"}, "overrides": [{"files": ["src/component.tsx"], "rules": {"dangerous-html": "warn"}}]}"#,
    )
    .expect("head config");
    let gate = |args: &[&str]| {
        let args = [&["--candidates", "--changed-since", "HEAD~1"], args].concat();
        run_security_gate(root, "newly-reachable", &args, None)
    };

    gate(&["--skip-rules", "dangerous-html"]);
    let (code, stdout) = gate(&[]);

    assert_eq!(code, 0, "reachable on both sides; stdout: {stdout}");
}
