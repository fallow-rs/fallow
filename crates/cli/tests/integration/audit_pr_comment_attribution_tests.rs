//! Sticky PR/MR comments of `audit --gate new-only` for inherited,
//! worsened and introduced findings (issue #6637).
//!
//! When an audit passes under `--gate new-only` with only inherited findings,
//! the comment heading follows the passing verdict, inherited findings stay out
//! of the blocking counts and category tables, and they appear in a separate
//! collapsed section. Live `audit` and `fallow report --from` on the saved
//! audit JSON produce the same body for both GitHub and GitLab.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use tempfile::TempDir;

use crate::common::{commit_all, git, parse_json, run_fallow_raw, run_fallow_raw_with_env};

fn write(dir: &Path, path: &str, content: &str) {
    let full = dir.join(path);
    fs::create_dir_all(full.parent().unwrap()).unwrap();
    fs::write(full, content).unwrap();
}

fn write_diff_against_main(dir: &Path) -> std::path::PathBuf {
    let diff_output = std::process::Command::new("git")
        .args(["diff", "--unified=0", "main"])
        .current_dir(dir)
        .output()
        .expect("git diff");
    assert!(diff_output.status.success());
    let diff_file = dir.join("pr.diff");
    fs::write(&diff_file, &diff_output.stdout).unwrap();
    diff_file
}

/// Exact reproduction from issue #6637: a pre-existing circular dependency
/// between `src/a.ts` and `src/b.ts`, with a branch commit that edits `src/b.ts`
/// without introducing any new finding.
fn inherited_cycle_fixture(head_b: &str) -> TempDir {
    let tmp = TempDir::new().expect("tempdir");
    let dir = tmp.path();
    write(
        dir,
        "package.json",
        r#"{"name": "audit-pr-comment-repro", "private": true}"#,
    );
    write(
        dir,
        ".fallowrc.json",
        r#"{"entry": ["src/index.ts"], "rules": {"circular-dependency": "error", "unused-export": "error"}}"#,
    );
    write(
        dir,
        "src/index.ts",
        "import { a } from './a';\nconsole.log(a());\n",
    );
    write(
        dir,
        "src/a.ts",
        "import { b } from './b';\nexport function a() { return b() + 1; }\nexport function a2() { return 2; }\n",
    );
    write(
        dir,
        "src/b.ts",
        "import { a2 } from './a';\nexport function b() { return a2(); }\n",
    );
    git(dir, &["init", "-b", "main"]);
    git(dir, &["config", "core.autocrlf", "false"]);
    commit_all(dir, "baseline");
    git(dir, &["checkout", "-b", "head"]);
    write(dir, "src/b.ts", head_b);
    commit_all(dir, "head");
    tmp
}

fn assert_passing_inherited_cycle_surface(
    dir: &Path,
    saved_path: &str,
    diff_path: &str,
    format: &str,
    change_noun: &str,
) {
    let root = dir.to_str().unwrap();
    let envelope_file = dir.join(format!("{format}-envelope.json"));
    let decision_file = dir.join(format!("{format}-decision.json"));
    let details_file = dir.join(format!("{format}-details.json"));
    let env = [
        ("FALLOW_DIFF_FILE", diff_path),
        (
            "FALLOW_PR_COMMENT_ENVELOPE_FILE",
            envelope_file.to_str().unwrap(),
        ),
        ("FALLOW_PR_DECISION_FILE", decision_file.to_str().unwrap()),
        ("FALLOW_PR_DETAILS_FILE", details_file.to_str().unwrap()),
    ];

    let from_saved = run_fallow_raw_with_env(
        &[
            "report", "--from", saved_path, "--root", root, "--format", format, "--quiet",
        ],
        &env,
    );
    assert_eq!(
        from_saved.code, 0,
        "{format} saved report failed: {}",
        from_saved.stderr
    );

    let live = run_fallow_raw_with_env(
        &[
            "audit",
            "--root",
            root,
            "--changed-since",
            "main",
            "--format",
            format,
            "--quiet",
            "--no-cache",
        ],
        &[("FALLOW_DIFF_FILE", diff_path)],
    );
    assert_eq!(live.code, 0, "{format} live audit failed: {}", live.stderr);
    assert_eq!(
        from_saved.stdout, live.stdout,
        "{format}: live and saved PR comments must match"
    );

    let body = &from_saved.stdout;
    assert!(
        body.contains("### Quality gate passed\n"),
        "{format} heading must follow passing verdict:\n{body}"
    );
    assert!(
        !body.contains("Quality gate failed"),
        "{format} must not claim quality gate failed:\n{body}"
    );
    assert!(
        body.contains(&format!(
            "Fallow audit report, no new findings for this {change_noun} (1 inherited, not gated)."
        )),
        "{format} headline must separate inherited count:\n{body}"
    );
    assert!(
        !body.contains("<summary>Dead code") && !body.contains("<summary>Architecture"),
        "{format} must not put inherited finding in a blocking category table:\n{body}"
    );
    assert!(
        body.contains("<details>\n<summary>Inherited (1, not gated)</summary>"),
        "{format} must list inherited finding in collapsed Inherited section:\n{body}"
    );
    assert!(
        body.contains("fallow/circular-dependency"),
        "{format} inherited section must include the cycle:\n{body}"
    );

    let envelope: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&envelope_file).unwrap()).unwrap();
    assert_eq!(envelope["is_clean"], true, "{format}: {envelope:#}");

    let decision: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&decision_file).unwrap()).unwrap();
    assert_eq!(decision["title"], "Quality gate passed", "{decision:#}");
    assert_eq!(decision["conclusion"], "success", "{decision:#}");
    assert_eq!(
        decision["gates"][0]["observed"], "0 findings",
        "{decision:#}"
    );
    assert_eq!(decision["annotations"].as_array().unwrap().len(), 0);

    let details: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&details_file).unwrap()).unwrap();
    assert_eq!(details["sections"][0]["id"], "findings", "{details:#}");
    assert_eq!(details["sections"][0]["rows"].as_array().unwrap().len(), 0);
    assert_eq!(details["sections"][1]["id"], "inherited", "{details:#}");
    assert_eq!(details["sections"][1]["rows"].as_array().unwrap().len(), 1);
}

#[test]
fn passing_new_only_audit_with_inherited_cycle_renders_passing_pr_comment() {
    let tmp = inherited_cycle_fixture(
        "import { a2 } from './a';\nexport function b() { return a2() * 2; }\n",
    );
    let dir = tmp.path();
    let root = dir.to_str().unwrap();

    let audit_out = run_fallow_raw(&[
        "audit",
        "--root",
        root,
        "--changed-since",
        "main",
        "--format",
        "json",
        "--quiet",
        "--no-cache",
    ]);
    assert_eq!(
        audit_out.code, 0,
        "audit should pass: stderr={}",
        audit_out.stderr
    );
    let audit_json = parse_json(&audit_out);
    assert_eq!(audit_json["verdict"], "pass", "{audit_json:#}");
    assert_eq!(
        audit_json["attribution"]["gate"], "new-only",
        "{audit_json:#}"
    );
    assert_eq!(
        audit_json["attribution"]["dead_code_inherited"], 1,
        "{audit_json:#}"
    );
    assert_eq!(
        audit_json["attribution"]["dead_code_introduced"], 0,
        "{audit_json:#}"
    );

    let saved = dir.join("audit.json");
    fs::write(&saved, &audit_out.stdout).unwrap();
    let saved_path = saved.to_str().unwrap();
    let diff_file = write_diff_against_main(dir);
    let diff_path = diff_file.to_str().unwrap();

    for (format, change_noun) in [
        ("pr-comment-github", "pull request"),
        ("pr-comment-gitlab", "merge request"),
    ] {
        assert_passing_inherited_cycle_surface(dir, saved_path, diff_path, format, change_noun);
    }
}

#[test]
fn failing_new_only_audit_separates_introduced_and_inherited_findings() {
    let tmp = inherited_cycle_fixture(
        "import { a2 } from './a';\nexport function b() { return a2() * 2; }\nexport const freshUnused = 1;\n",
    );
    let dir = tmp.path();
    let root = dir.to_str().unwrap();

    let audit_out = run_fallow_raw(&[
        "audit",
        "--root",
        root,
        "--changed-since",
        "main",
        "--format",
        "json",
        "--quiet",
        "--no-cache",
    ]);
    assert_eq!(audit_out.code, 1, "audit should fail: {}", audit_out.stderr);
    let audit_json = parse_json(&audit_out);
    assert_eq!(audit_json["verdict"], "fail", "{audit_json:#}");
    assert_eq!(audit_json["attribution"]["dead_code_introduced"], 1);
    assert_eq!(audit_json["attribution"]["dead_code_inherited"], 1);

    let saved = dir.join("audit.json");
    fs::write(&saved, &audit_out.stdout).unwrap();
    let saved_path = saved.to_str().unwrap();
    let diff_file = write_diff_against_main(dir);
    let diff_path = diff_file.to_str().unwrap();

    for format in ["pr-comment-github", "pr-comment-gitlab"] {
        let envelope_file = dir.join(format!("{format}-envelope.json"));
        let decision_file = dir.join(format!("{format}-decision.json"));
        let from_saved = run_fallow_raw_with_env(
            &[
                "report", "--from", saved_path, "--root", root, "--format", format, "--quiet",
            ],
            &[
                ("FALLOW_DIFF_FILE", diff_path),
                (
                    "FALLOW_PR_COMMENT_ENVELOPE_FILE",
                    envelope_file.to_str().unwrap(),
                ),
                ("FALLOW_PR_DECISION_FILE", decision_file.to_str().unwrap()),
            ],
        );
        assert_eq!(from_saved.code, 0, "{format}: {}", from_saved.stderr);

        let body = &from_saved.stdout;
        assert!(body.contains("### Quality gate failed\n"), "{body}");
        assert!(
            body.contains("Fallow audit report, 1 finding: 1 error (1 inherited, not gated)."),
            "{format}: headline counts only introduced finding:\n{body}"
        );
        assert!(
            body.contains("<summary>Dead code (1)</summary>"),
            "{format}: introduced finding stays in Dead code table:\n{body}"
        );
        assert!(
            !body.contains("<summary>Architecture"),
            "{format}: inherited cycle stays out of Architecture table:\n{body}"
        );
        assert!(
            body.contains("<details>\n<summary>Inherited (1, not gated)</summary>"),
            "{format}: inherited cycle lands in Inherited section:\n{body}"
        );

        let envelope: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&envelope_file).unwrap()).unwrap();
        assert_eq!(envelope["is_clean"], false, "{format}: {envelope:#}");

        let decision: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&decision_file).unwrap()).unwrap();
        assert_eq!(decision["title"], "Quality gate failed: 1 error");
        assert_eq!(decision["gates"][0]["observed"], "1 finding");
        let annotations = decision["annotations"].as_array().unwrap();
        assert_eq!(annotations.len(), 1, "{format}: {decision:#}");
        assert_eq!(annotations[0]["title"], "fallow/unused-export");
    }
}

#[test]
fn gate_all_audit_keeps_pre_existing_cycle_in_blocking_section() {
    let tmp = inherited_cycle_fixture(
        "import { a2 } from './a';\nexport function b() { return a2() * 2; }\n",
    );
    let dir = tmp.path();
    let root = dir.to_str().unwrap();
    let diff_file = write_diff_against_main(dir);
    let diff_path = diff_file.to_str().unwrap();

    let live = run_fallow_raw_with_env(
        &[
            "audit",
            "--root",
            root,
            "--changed-since",
            "main",
            "--gate",
            "all",
            "--format",
            "pr-comment-github",
            "--quiet",
            "--no-cache",
        ],
        &[("FALLOW_DIFF_FILE", diff_path)],
    );
    assert_eq!(live.code, 1, "gate=all must fail: {}", live.stderr);
    assert!(
        live.stdout.contains("### Quality gate failed\n"),
        "{}",
        live.stdout
    );
    assert!(
        live.stdout
            .contains("Fallow audit report, 1 finding: 1 error."),
        "{}",
        live.stdout
    );
    assert!(
        live.stdout.contains("<summary>Architecture (1)</summary>"),
        "{}",
        live.stdout
    );
    assert!(!live.stdout.contains("Inherited ("), "{}", live.stdout);
}

fn hotspot(name: &str, branches: usize, padding: usize) -> String {
    let mut source = format!("export function {name}(x: number) {{\n  let total = 0;\n");
    for line in 0..padding {
        writeln!(source, "  total += {line};").unwrap();
    }
    for branch in 0..branches {
        writeln!(source, "  if (x === {branch}) return {branch} + total;").unwrap();
    }
    source.push_str("  return -1;\n}\n");
    source
}

#[test]
fn worsened_warn_audit_renders_review_needed_instead_of_failed() {
    let tmp = TempDir::new().expect("tempdir");
    let dir = tmp.path();
    write(
        dir,
        "package.json",
        r#"{"name": "audit-worsened-pr-comment", "private": true}"#,
    );
    write(
        dir,
        ".fallowrc.json",
        r#"{"entry": ["src/index.ts"], "health": {"maxCyclomatic": 15, "maxCognitive": 15, "maxCrap": 999999999, "maxUnitSize": 999999}}"#,
    );
    let base = format!("{}{}", hotspot("work", 20, 2), hotspot("old", 20, 2));
    write(dir, "src/index.ts", &base);
    git(dir, &["init", "-b", "main"]);
    git(dir, &["config", "core.autocrlf", "false"]);
    commit_all(dir, "baseline");
    git(dir, &["checkout", "-b", "head"]);
    let head = format!("{}{}", hotspot("work", 20, 40), hotspot("old", 20, 2));
    write(dir, "src/index.ts", &head);
    commit_all(dir, "head");

    let root = dir.to_str().unwrap();
    let audit_out = run_fallow_raw(&[
        "audit",
        "--root",
        root,
        "--base",
        "main",
        "--format",
        "json",
        "--quiet",
        "--no-cache",
        "--no-css",
        "--skip-analyses",
        "duplication",
    ]);
    assert_eq!(
        audit_out.code, 0,
        "worsened warn passes: {}",
        audit_out.stderr
    );
    let audit_json = parse_json(&audit_out);
    assert_eq!(audit_json["verdict"], "warn", "{audit_json:#}");

    let saved = dir.join("audit.json");
    fs::write(&saved, &audit_out.stdout).unwrap();
    let decision_file = dir.join("decision.json");
    let rendered = run_fallow_raw_with_env(
        &[
            "report",
            "--from",
            saved.to_str().unwrap(),
            "--root",
            root,
            "--format",
            "pr-comment-github",
            "--quiet",
        ],
        &[("FALLOW_PR_DECISION_FILE", decision_file.to_str().unwrap())],
    );
    assert_eq!(rendered.code, 0, "{}", rendered.stderr);
    assert!(
        rendered.stdout.contains("### Review needed\n"),
        "worsened warn must not show Quality gate failed:\n{}",
        rendered.stdout
    );
    assert!(
        !rendered.stdout.contains("Quality gate failed"),
        "{}",
        rendered.stdout
    );
    assert!(
        rendered
            .stdout
            .contains("Fallow audit report, 2 findings: 2 warnings (2 inherited, not gated)."),
        "{}",
        rendered.stdout
    );
    assert!(
        rendered.stdout.contains("| warning | [`fallow/high-"),
        "{}",
        rendered.stdout
    );
    assert!(
        rendered
            .stdout
            .contains("<details>\n<summary>Inherited (2, not gated)</summary>"),
        "{}",
        rendered.stdout
    );

    let decision: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&decision_file).unwrap()).unwrap();
    assert_eq!(
        decision["title"], "Review needed: 2 warnings",
        "{decision:#}"
    );
    assert_eq!(decision["conclusion"], "neutral", "{decision:#}");
    let annotations = decision["annotations"].as_array().unwrap();
    assert_eq!(annotations.len(), 2, "{decision:#}");
    assert_eq!(annotations[0]["level"], "warning", "{decision:#}");
}

fn legacy_complexity_and_stale_duplication_envelope(schema_version: u32) -> serde_json::Value {
    serde_json::json!({
        "schema_version": schema_version,
        "version": "3.58.0",
        "elapsed_ms": 1,
        "kind": "audit",
        "command": "audit",
        "verdict": "pass",
        "changed_files_count": 1,
        "base_ref": "main",
        "summary": {
            "dead_code_findings": 0,
            "dead_code_has_errors": false,
            "complexity_findings": 1,
            "duplication_clone_groups": 0
        },
        "attribution": {
            "gate": "new-only",
            "dead_code_introduced": 0,
            "dead_code_inherited": 0,
            "complexity_introduced": 0,
            "complexity_inherited": 1,
            "duplication_introduced": 0,
            "duplication_inherited": 0,
            "styling_introduced": 0,
            "styling_inherited": 0,
            "duplication_demoted": 0
        },
        "complexity": {
            "findings": [{
                "path": "src/a.ts",
                "name": "legacyWork",
                "line": 1,
                "col": 0,
                "cyclomatic": 22,
                "cognitive": 20,
                "line_count": 50,
                "param_count": 1,
                "exceeded": "both",
                "severity": "critical",
                "introduced": false
            }],
            "summary": {
                "files_analyzed": 1,
                "functions_analyzed": 1,
                "functions_above_threshold": 1,
                "max_cyclomatic_threshold": 15,
                "max_cognitive_threshold": 15
            }
        },
        "duplication": {
            "clone_groups": [],
            "clone_families": [],
            "stale_suppressions": [{
                "path": "src/a.ts",
                "line": 3,
                "col": 0,
                "origin": {
                    "type": "comment",
                    "finding_kind": "code-duplication",
                    "is_file_level": false
                },
                "effective_severity": "error",
                "actions": []
            }],
            "stats": {
                "total_files": 1,
                "files_with_clones": 0,
                "total_lines": 50,
                "duplicated_lines": 0,
                "total_tokens": 100,
                "duplicated_tokens": 0,
                "clone_groups": 0,
                "clone_families": 0,
                "clone_instances": 0,
                "duplication_percentage": 0.0
            }
        }
    })
}

#[test]
fn saved_legacy_complexity_introduced_false_and_duplication_stale_marker_follow_passing_verdict() {
    let tmp = TempDir::new().expect("tempdir");
    let dir = tmp.path();
    let root = dir.to_str().unwrap();

    // Verify both schema 13 (annotation fallback) and schema 15 (native
    // deserialization): complexity finding carries `introduced: false` without
    // an explicit `attribution` field, and `duplication.stale_suppressions`
    // has an `error`-severity marker while the audit verdict is `pass`.
    for schema_version in [13_u32, 15_u32] {
        let envelope = legacy_complexity_and_stale_duplication_envelope(schema_version);
        let saved = dir.join(format!("audit-v{schema_version}.json"));
        fs::write(&saved, serde_json::to_string(&envelope).unwrap()).unwrap();
        let decision_file = dir.join(format!("decision-v{schema_version}.json"));

        let rendered = run_fallow_raw_with_env(
            &[
                "report",
                "--from",
                saved.to_str().unwrap(),
                "--root",
                root,
                "--format",
                "pr-comment-github",
                "--quiet",
            ],
            &[("FALLOW_PR_DECISION_FILE", decision_file.to_str().unwrap())],
        );
        assert_eq!(rendered.code, 0, "v{schema_version}: {}", rendered.stderr);
        assert!(
            rendered.stdout.contains("### Quality gate passed\n"),
            "v{schema_version}: passing audit must not say Quality gate failed:\n{}",
            rendered.stdout
        );
        assert!(
            rendered
                .stdout
                .contains("<details>\n<summary>Inherited (1, not gated)</summary>"),
            "v{schema_version}: legacy introduced=false complexity finding must land in Inherited:\n{}",
            rendered.stdout
        );
        assert!(
            !rendered.stdout.contains("<summary>Health"),
            "v{schema_version}: legacy inherited complexity finding must not land in Health:\n{}",
            rendered.stdout
        );

        let decision: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&decision_file).unwrap()).unwrap();
        assert!(
            decision["title"]
                .as_str()
                .unwrap()
                .starts_with("Quality gate passed"),
            "v{schema_version}: {decision:#}"
        );
        let annotations = decision["annotations"].as_array().unwrap();
        assert!(
            annotations.iter().all(|ann| ann["level"] != "failure"),
            "v{schema_version}: passing audit must not emit failure annotations: {decision:#}"
        );
    }
}

#[test]
fn failed_audit_filtered_to_inherited_hunk_avoids_contradictory_empty_line_and_uses_gitlab_noun() {
    let tmp = inherited_cycle_fixture(
        "import { a2 } from './a';\nexport function b() { return a2() * 2; }\nexport const freshUnused = 1;\n",
    );
    let dir = tmp.path();
    let root = dir.to_str().unwrap();

    let audit_out = run_fallow_raw(&[
        "audit",
        "--root",
        root,
        "--changed-since",
        "main",
        "--format",
        "json",
        "--quiet",
        "--no-cache",
    ]);
    assert_eq!(audit_out.code, 1, "{}", audit_out.stderr);
    let saved = dir.join("audit.json");
    fs::write(&saved, &audit_out.stdout).unwrap();

    // Diff touches only line 2 of `src/b.ts` (so the inherited cycle stays via
    // file-scoped matching, while the introduced unused export on line 3 is
    // outside the hunk).
    let diff = dir.join("hunk.diff");
    fs::write(
        &diff,
        "diff --git a/src/b.ts b/src/b.ts\n\
         --- a/src/b.ts\n\
         +++ b/src/b.ts\n\
         @@ -2 +2 @@\n\
         -export function b() { return a2(); }\n\
         +export function b() { return a2() * 2; }\n",
    )
    .unwrap();
    let decision_file = dir.join("gitlab-decision.json");

    let rendered = run_fallow_raw_with_env(
        &[
            "report",
            "--from",
            saved.to_str().unwrap(),
            "--root",
            root,
            "--format",
            "pr-comment-gitlab",
            "--quiet",
        ],
        &[
            ("FALLOW_DIFF_FILE", diff.to_str().unwrap()),
            ("FALLOW_PR_DECISION_FILE", decision_file.to_str().unwrap()),
        ],
    );
    assert_eq!(rendered.code, 0, "{}", rendered.stderr);
    assert!(
        rendered.stdout.contains("### Quality gate failed\n"),
        "{}",
        rendered.stdout
    );
    assert!(
        rendered.stdout.contains(
            "Fallow audit report, no new findings shown for this merge request (1 inherited, not gated)."
        ),
        "{}",
        rendered.stdout
    );

    let decision: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&decision_file).unwrap()).unwrap();
    assert!(
        decision["details"]["summary_markdown"]
            .as_str()
            .unwrap()
            .contains("no new findings shown for this merge request."),
        "{decision:#}"
    );
}
