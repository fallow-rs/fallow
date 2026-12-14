//! Claim validation (`fallow mutation claims`) through real `node:test`
//! runs on a git repository whose last commit adds a defect back.

use std::fs;
use std::path::{Path, PathBuf};

use fallow_engine::git_fixture::fixture_git as git;
use fallow_output::{MutationClaimRunOutcome, MutationClaimVerdict, MutationClaimsOutput};

use crate::mutation::MutationClaimsOptions;
use crate::{AnalysisOptions, validate_mutation_claims};

const FIXED: &str = "export const ratio = (a, b) => Math.max(a, b) / Math.min(a, b);\n";
const BROKEN: &str = "export const ratio = (a, b) => a / b;\n";

const TEST: &str = "import assert from \"node:assert/strict\";\nimport { test } from \"node:test\";\nimport { ratio } from \"../src/ratio.mjs\";\n\ntest(\"ratio is symmetric\", () => {\n  assert.equal(ratio(4, 2), ratio(2, 4));\n});\n\ntest(\"ratio of equal values\", () => {\n  assert.equal(ratio(3, 3), 1);\n});\n\ntest(\"ratio throws\", () => {\n  null.ratio();\n});\n";

const SPEC: &str = "# Contrast\n\nThe ratio puts the larger value on top,\nso a swap of the two values keeps the ratio.\n";

const FIX_PATCH: &str = "diff --git a/src/ratio.mjs b/src/ratio.mjs\n--- a/src/ratio.mjs\n+++ b/src/ratio.mjs\n@@ -1 +1 @@\n-export const ratio = (a, b) => a / b;\n+export const ratio = (a, b) => Math.max(a, b) / Math.min(a, b);\n";

fn write(root: &Path, file: &str, text: &str) {
    let target = root.join(file);
    fs::create_dir_all(target.parent().expect("parent")).expect("dir");
    fs::write(target, text).expect("write");
}

/// A repository with two commits: the fix (`HEAD~1`) and the defect
/// (`HEAD`). The worktree holds the patch that fixes the defect again.
fn project() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("dir");
    let root = dunce::canonicalize(dir.path()).expect("root");
    write(
        &root,
        "package.json",
        r#"{"name":"p","private":true,"type":"module","scripts":{"test":"node --test test/ratio.test.mjs"}}"#,
    );
    write(
        &root,
        ".fallowrc.json",
        r#"{"entry":["src/ratio.mjs","test/*.test.mjs"],"mutation":{"runner":"node-test"}}"#,
    );
    write(&root, "src/ratio.mjs", FIXED);
    write(&root, "test/ratio.test.mjs", TEST);
    write(&root, "docs/spec.md", SPEC);
    git(&root, &["init", "-q"]);
    git(&root, &["config", "user.email", "test@example.com"]);
    git(&root, &["config", "user.name", "Test"]);
    git(&root, &["config", "commit.gpgsign", "false"]);
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "fix"]);
    write(&root, "src/ratio.mjs", BROKEN);
    git(&root, &["commit", "-q", "-am", "defect"]);
    (dir, root)
}

fn claim(id: &str, test: &str, line: u32, control: &str) -> String {
    claim_in("test/ratio.test.mjs", id, test, line, control)
}

fn claim_in(file: &str, id: &str, test: &str, line: u32, control: &str) -> String {
    format!(
        r#"{{"id":"{id}","test":{{"file":"{file}","id":"{file}::{test}"}},"authority":{{"file":"docs/spec.md","line":{line},"text":"so a swap of the two values keeps the ratio."}},"control":{control}}}"#
    )
}

fn validate(root: &Path, claims: &[String]) -> MutationClaimsOutput {
    let document = format!(
        r#"{{"schema_version":"1","claims":[{}]}}"#,
        claims.join(",")
    );
    validate_mutation_claims(&MutationClaimsOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            ..AnalysisOptions::default()
        },
        document: document.into_bytes(),
        ..MutationClaimsOptions::default()
    })
    .expect("the validation completes")
}

fn verdict(output: &MutationClaimsOutput, id: &str) -> MutationClaimVerdict {
    output
        .claims
        .iter()
        .find(|claim| claim.id == id)
        .map(|claim| claim.verdict)
        .expect("claim")
}

#[test]
fn each_verdict_comes_from_real_runs_and_the_output_does_not_depend_on_order() {
    let (_dir, root) = project();
    write(&root, "fix.patch", FIX_PATCH);
    // A new test of the claim that no commit holds.
    write(
        &root,
        "test/claim.test.mjs",
        &TEST.replace(
            "test(\"ratio is symmetric\"",
            "test(\"swap keeps the ratio\"",
        ),
    );
    let claims = vec![
        claim_in(
            "test/claim.test.mjs",
            "new-test",
            "swap keeps the ratio",
            4,
            r#"{"ref":"HEAD~1"}"#,
        ),
        claim("ref", "ratio is symmetric", 4, r#"{"ref":"HEAD~1"}"#),
        claim("patch", "ratio is symmetric", 4, r#"{"patch":"fix.patch"}"#),
        claim("same-code", "ratio is symmetric", 4, r#"{"ref":"HEAD"}"#),
        claim("stale", "ratio is symmetric", 3, r#"{"ref":"HEAD~1"}"#),
        claim("passes", "ratio of equal values", 4, r#"{"ref":"HEAD~1"}"#),
        claim("throws", "ratio throws", 4, r#"{"ref":"HEAD~1"}"#),
        claim("missing", "no such test", 4, r#"{"ref":"HEAD~1"}"#),
    ];
    let output = validate(&root, &claims);
    assert_eq!(verdict(&output, "ref"), MutationClaimVerdict::Confirmed);
    assert_eq!(
        verdict(&output, "new-test"),
        MutationClaimVerdict::Confirmed
    );
    assert_eq!(verdict(&output, "patch"), MutationClaimVerdict::Confirmed);
    assert_eq!(
        verdict(&output, "same-code"),
        MutationClaimVerdict::FailsOnControl
    );
    assert_eq!(
        verdict(&output, "stale"),
        MutationClaimVerdict::StaleAuthority
    );
    assert_eq!(
        verdict(&output, "passes"),
        MutationClaimVerdict::PassesOnCurrent
    );
    assert_eq!(
        verdict(&output, "throws"),
        MutationClaimVerdict::ErrorNotAssertion
    );
    assert_eq!(
        verdict(&output, "missing"),
        MutationClaimVerdict::ErrorNotAssertion
    );
    let confirmed = output
        .claims
        .iter()
        .find(|claim| claim.id == "ref")
        .expect("ref");
    assert_eq!(
        confirmed.current.runs,
        vec![MutationClaimRunOutcome::Assertion; 3]
    );
    assert_eq!(
        confirmed.control.as_ref().map(|side| side.passes),
        Some(3),
        "the control runs the test of the worktree on the code of the ref"
    );
    assert_eq!(
        confirmed
            .placebo
            .as_ref()
            .map(|side| side.assertion_failures),
        Some(3)
    );
    assert_eq!(output.summary.confirmed, 3);

    let mut reversed = claims;
    reversed.reverse();
    let again = validate(&root, &reversed);
    assert_eq!(
        serde_json::to_string(&output).expect("json"),
        serde_json::to_string(&again).expect("json"),
        "a repeat run with the claims in another order gives the same bytes"
    );
    assert_eq!(
        fs::read_to_string(root.join("src/ratio.mjs")).expect("read"),
        BROKEN
    );
    assert!(
        git_status(&root)
            .lines()
            .all(|line| line == "?? fix.patch" || line == "?? test/claim.test.mjs"),
        "the validation leaves the worktree as it was"
    );
}

#[test]
fn a_test_that_depends_on_the_checkout_is_a_placebo_flip() {
    let (_dir, root) = project();
    // The test fails only in the worktree of the project: it reads an
    // ignored file that a snapshot does not have.
    write(&root, ".gitignore", "local.flag\n");
    write(&root, "local.flag", "on\n");
    write(
        &root,
        "test/ratio.test.mjs",
        "import assert from \"node:assert/strict\";\nimport { existsSync } from \"node:fs\";\nimport { test } from \"node:test\";\n\ntest(\"ratio is symmetric\", () => {\n  assert.equal(existsSync(new URL(\"../local.flag\", import.meta.url)), false);\n});\n",
    );
    let output = validate(
        &root,
        &[claim("env", "ratio is symmetric", 4, r#"{"ref":"HEAD~1"}"#)],
    );
    assert_eq!(verdict(&output, "env"), MutationClaimVerdict::PlaceboFlip);
}

fn refused(root: &Path, claim: &str) -> crate::ProgrammaticError {
    let document = format!(r#"{{"schema_version":"1","claims":[{claim}]}}"#);
    validate_mutation_claims(&MutationClaimsOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            ..AnalysisOptions::default()
        },
        document: document.into_bytes(),
        ..MutationClaimsOptions::default()
    })
    .expect_err("the claim is refused")
}

#[test]
fn invalid_inputs_exit_2_before_any_run() {
    let (_dir, root) = project();
    // The patch fixes the code and also weakens the test, so the control
    // would not run the test of the claim.
    write(&root, "src/ratio.mjs", FIXED);
    write(
        &root,
        "test/ratio.test.mjs",
        &TEST.replace(
            "assert.equal(ratio(4, 2), ratio(2, 4));",
            "assert.ok(ratio(4, 2));",
        ),
    );
    let diff = std::process::Command::new("git")
        .args(["diff"])
        .current_dir(&root)
        .output()
        .expect("git diff");
    write(
        &root,
        "weak.patch",
        &String::from_utf8(diff.stdout).expect("utf8"),
    );
    write(&root, "src/ratio.mjs", BROKEN);
    write(&root, "test/ratio.test.mjs", TEST);
    let outside = tempfile::tempdir().expect("outside");
    fs::write(
        outside.path().join("spec.md"),
        "so a swap of the two values keeps the ratio.\n",
    )
    .expect("write");
    std::os::unix::fs::symlink(outside.path().join("spec.md"), root.join("docs/link.md"))
        .expect("link");
    let cases = [
        claim(
            "bad-ref",
            "ratio is symmetric",
            4,
            r#"{"ref":"no-such-ref"}"#,
        ),
        claim("weak", "ratio is symmetric", 4, r#"{"patch":"weak.patch"}"#),
        claim("linked", "ratio is symmetric", 1, r#"{"ref":"HEAD~1"}"#)
            .replace("docs/spec.md", "docs/link.md"),
    ];
    for case in cases {
        let error = refused(&root, &case);
        assert_eq!(
            error.code.as_deref(),
            Some("FALLOW_MUTATION_CLAIMS_INVALID"),
            "{case}: {}",
            error.message
        );
        assert_eq!(error.exit_code, 2);
    }
}

#[test]
fn each_claim_gets_its_own_control_snapshot() {
    let (_dir, root) = project();
    // Both test files exist only in the worktree. `b` checks that the test
    // file of `a` exists, so `b` passes on the control only when the claim
    // `a` leaks its file into the snapshot of `b`.
    write(&root, "test/a.test.mjs", TEST);
    write(
        &root,
        "test/b.test.mjs",
        "import assert from \"node:assert/strict\";\nimport { existsSync } from \"node:fs\";\nimport { test } from \"node:test\";\nimport { ratio } from \"../src/ratio.mjs\";\n\ntest(\"ratio is symmetric\", () => {\n  assert.equal(ratio(4, 2), ratio(2, 4));\n  assert.ok(existsSync(new URL(\"./a.test.mjs\", import.meta.url)));\n});\n",
    );
    let output = validate(
        &root,
        &[
            claim_in(
                "test/a.test.mjs",
                "a",
                "ratio is symmetric",
                4,
                r#"{"ref":"HEAD~1"}"#,
            ),
            claim_in(
                "test/b.test.mjs",
                "b",
                "ratio is symmetric",
                4,
                r#"{"ref":"HEAD~1"}"#,
            ),
        ],
    );
    assert_eq!(verdict(&output, "a"), MutationClaimVerdict::Confirmed);
    assert_eq!(verdict(&output, "b"), MutationClaimVerdict::FailsOnControl);
}

#[test]
fn a_binary_file_keeps_its_bytes_in_the_control() {
    let (_dir, root) = project();
    fs::write(root.join("logo.png"), b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR").expect("png");
    git(&root, &["add", "logo.png"]);
    git(&root, &["commit", "-q", "-m", "logo"]);
    fs::write(root.join("logo.png"), b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0").expect("png");
    write(
        &root,
        "test/logo.test.mjs",
        "import assert from \"node:assert/strict\";\nimport { statSync } from \"node:fs\";\nimport { test } from \"node:test\";\n\ntest(\"logo is empty\", () => {\n  assert.equal(statSync(new URL(\"../logo.png\", import.meta.url)).size, 0);\n});\n",
    );
    let output = validate(
        &root,
        &[claim_in(
            "test/logo.test.mjs",
            "logo",
            "logo is empty",
            4,
            r#"{"ref":"HEAD"}"#,
        )],
    );
    assert_eq!(
        verdict(&output, "logo"),
        MutationClaimVerdict::FailsOnControl,
        "the control holds the real bytes of the committed file, not a 0-byte stub"
    );
}

#[test]
fn a_file_that_a_test_writes_is_listed_and_stays_out_of_the_snapshots() {
    let (_dir, root) = project();
    write(
        &root,
        "test/write.test.mjs",
        "import assert from \"node:assert/strict\";\nimport { existsSync, writeFileSync } from \"node:fs\";\nimport { test } from \"node:test\";\n\ntest(\"marker exists\", () => {\n  const marker = new URL(\"../marker.txt\", import.meta.url);\n  const seen = existsSync(marker);\n  writeFileSync(marker, \"x\");\n  assert.equal(seen, false);\n});\n",
    );
    let output = validate(
        &root,
        &[claim_in(
            "test/write.test.mjs",
            "write",
            "marker exists",
            4,
            r#"{"ref":"HEAD~1"}"#,
        )],
    );
    assert_eq!(output.changed_paths, vec!["marker.txt".to_owned()]);
    assert_eq!(
        verdict(&output, "write"),
        MutationClaimVerdict::Unstable,
        "the first run passes and the later runs fail, because the test sees its own write"
    );
}

fn git_status(root: &Path) -> String {
    let output = std::process::Command::new("git")
        .args(["status", "--porcelain", "--untracked-files=all"])
        .current_dir(root)
        .output()
        .expect("git status");
    String::from_utf8(output.stdout).expect("utf8")
}

/// A changed file that a tracked link holds cannot be copied into the
/// placebo snapshot. The claim is refused with the claims error code.
#[test]
fn a_changed_tracked_link_is_refused_with_the_claims_code() {
    let (_dir, root) = project();
    write(&root, "linked.txt", "");
    std::os::unix::fs::symlink("linked.txt", root.join("link.txt")).expect("link");
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "link"]);
    fs::remove_file(root.join("link.txt")).expect("remove");
    std::os::unix::fs::symlink("docs/spec.md", root.join("link.txt")).expect("link");
    let error = refused(
        &root,
        &claim("link", "ratio is symmetric", 4, r#"{"ref":"HEAD~2"}"#),
    );
    assert_eq!(
        error.code.as_deref(),
        Some("FALLOW_MUTATION_CLAIMS_INVALID")
    );
    assert_eq!(error.exit_code, 2);
}
