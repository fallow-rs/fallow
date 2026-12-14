//! `fallow mutation verify-tests` through real `node:test` runs on a git
//! repository whose last commit fixes a defect and changes its tests.

use std::fs;
use std::path::{Path, PathBuf};

use fallow_engine::git_fixture::{fixture_git as git, fixture_git_capture};
use fallow_output::{
    MutationVerifyTestFileStatus, MutationVerifyTestVerdict as V, MutationVerifyTestsOutput,
};

use crate::mutation::MutationVerifyTestsOptions;
use crate::{AnalysisOptions, ProgrammaticError, verify_mutation_tests};

const BROKEN: &str = "export const ratio = (a, b) => a / b;\n";
const FIXED: &str = "export const ratio = (a, b) => Math.max(a, b) / Math.min(a, b);\nexport const half = (a) => a / 2;\n";

const OLD_TEST: &str = "import assert from \"node:assert/strict\";\nimport { test } from \"node:test\";\nimport { ratio } from \"../src/ratio.mjs\";\n\ntest(\"ratio of equal values\", () => {\n  assert.equal(ratio(3, 3), 1);\n});\n";

const NEW_TEST: &str = "import assert from \"node:assert/strict\";\nimport { test } from \"node:test\";\nimport { ratio } from \"../src/ratio.mjs\";\n\ntest(\"ratio of equal values\", () => {\n  assert.equal(ratio(3, 3), 1);\n});\n\ntest(\"ratio is symmetric\", () => {\n  assert.equal(ratio(4, 2), ratio(2, 4));\n});\n";

const HALF_TEST: &str = "import assert from \"node:assert/strict\";\nimport { test } from \"node:test\";\nimport { half } from \"../src/ratio.mjs\";\n\ntest(\"half\", () => {\n  assert.equal(half(4), 2);\n});\n";

fn write(root: &Path, file: &str, text: &str) {
    let target = root.join(file);
    fs::create_dir_all(target.parent().expect("parent")).expect("dir");
    fs::write(target, text).expect("write");
}

/// A repository whose `base` branch holds the defect and whose `HEAD`
/// commit fixes it.
fn project() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("dir");
    let root = dunce::canonicalize(dir.path()).expect("root");
    write(
        &root,
        "package.json",
        r#"{"name":"p","private":true,"type":"module","scripts":{"test":"node --test test/"}}"#,
    );
    write(
        &root,
        ".fallowrc.json",
        r#"{"entry":["src/ratio.mjs","test/*.test.mjs"],"mutation":{"runner":"node-test"}}"#,
    );
    write(&root, "src/ratio.mjs", BROKEN);
    write(&root, "test/ratio.test.mjs", OLD_TEST);
    git(&root, &["init", "-q"]);
    git(&root, &["config", "user.email", "test@example.com"]);
    git(&root, &["config", "user.name", "Test"]);
    git(&root, &["config", "commit.gpgsign", "false"]);
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "base"]);
    git(&root, &["branch", "base"]);
    (dir, root)
}

fn commit(root: &Path, files: &[(&str, &str)]) {
    for (file, text) in files {
        write(root, file, text);
    }
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", "change"]);
}

fn verify(root: &Path, base: &str) -> Result<MutationVerifyTestsOutput, ProgrammaticError> {
    verify_mutation_tests(&MutationVerifyTestsOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            no_cache: true,
            ..AnalysisOptions::default()
        },
        base: Some(base.to_owned()),
        ..MutationVerifyTestsOptions::default()
    })
}

fn verdicts(output: &MutationVerifyTestsOutput) -> Vec<(String, V)> {
    output
        .test_files
        .iter()
        .flat_map(|file| &file.tests)
        .map(|test| (test.test_id.clone(), test.verdict))
        .collect()
}

#[test]
fn a_test_that_fails_on_base_and_passes_on_head_is_fail_to_pass() {
    let (_dir, root) = project();
    commit(
        &root,
        &[
            ("src/ratio.mjs", FIXED),
            ("test/ratio.test.mjs", NEW_TEST),
            ("test/half.test.mjs", HALF_TEST),
        ],
    );
    let output = verify(&root, "base").expect("verify");
    assert!(output.production_changed);
    assert_eq!(
        verdicts(&output),
        [
            ("test/half.test.mjs::half".to_owned(), V::SetupOrImportError),
            (
                "test/ratio.test.mjs::ratio is symmetric".to_owned(),
                V::FailToPass
            ),
            (
                "test/ratio.test.mjs::ratio of equal values".to_owned(),
                V::PassesOnBase
            ),
        ],
        "a missing export on base is a load error, not an assertion"
    );
    let symmetric = &output.test_files[1].tests[0];
    assert_eq!(symmetric.base.as_ref().expect("base").assertion_failures, 3);
    assert_eq!(symmetric.head.passes, 3);
    assert!(output.summary.passed);
    assert_eq!(output.summary.fail_to_pass, 1);
    assert!(output.changed_paths.is_empty());
    let head = fixture_git_capture(&root, &["rev-parse", "base"]);
    assert_eq!(output.base.commit, head.trim());
}

#[test]
fn a_test_change_that_misses_the_production_change_fails_the_gate() {
    let (_dir, root) = project();
    commit(&root, &[("src/ratio.mjs", FIXED)]);
    write(
        &root,
        "test/ratio.test.mjs",
        &OLD_TEST.replace("ratio(3, 3)", "ratio(5, 5)"),
    );
    let output = verify(&root, "base").expect("verify");
    assert_eq!(
        verdicts(&output),
        [(
            "test/ratio.test.mjs::ratio of equal values".to_owned(),
            V::PassesOnBase
        )],
        "an uncommitted test change counts as head"
    );
    assert!(!output.summary.passed);
}

#[test]
fn a_test_only_change_runs_on_head_only_and_bad_refs_exit_2() {
    let (_dir, root) = project();
    commit(&root, &[("test/ratio.test.mjs", NEW_TEST)]);
    let output = verify(&root, "base").expect("verify");
    assert!(!output.production_changed);
    assert_eq!(
        verdicts(&output),
        [
            (
                "test/ratio.test.mjs::ratio is symmetric".to_owned(),
                V::FailsOnHead
            ),
            (
                "test/ratio.test.mjs::ratio of equal values".to_owned(),
                V::PassesOnBase
            ),
        ],
        "a red test-only change runs on head"
    );
    assert!(!output.summary.passed);
    assert!(
        output.test_files[0]
            .tests
            .iter()
            .all(|test| test.base.is_none())
    );

    write(
        &root,
        "test/ratio.test.mjs",
        OLD_TEST.replace("(3, 3)", "(5, 5)").as_str(),
    );
    let green = verify(&root, "base").expect("verify");
    assert_eq!(
        green.test_files[0].status,
        MutationVerifyTestFileStatus::Ran
    );
    assert!(green.summary.passed);

    let unchanged = verify(&root, "HEAD").expect("verify");
    assert_eq!(
        unchanged.test_files.len(),
        1,
        "the worktree change is selected"
    );

    for base in ["no-such-ref", "--output=x", " "] {
        let error = verify(&root, base).expect_err("invalid base");
        assert_eq!(error.exit_code, 2, "{base}: {error:?}");
        assert_eq!(
            error.code.as_deref(),
            Some("FALLOW_MUTATION_VERIFY_TESTS_INVALID"),
            "{base}: {error:?}"
        );
    }
}

#[test]
fn a_throw_outside_the_tests_is_an_error_not_a_pass() {
    let (_dir, root) = project();
    let test = format!(
        "{NEW_TEST}\nimport {{ after }} from \"node:test\";\nafter(() => {{\n  throw new Error(\"broken teardown\");\n}});\n"
    );
    commit(
        &root,
        &[("src/ratio.mjs", FIXED), ("test/ratio.test.mjs", &test)],
    );
    let output = verify(&root, "base").expect("verify");
    assert!(
        verdicts(&output)
            .iter()
            .all(|(_, verdict)| *verdict == V::SetupOrImportError),
        "{:?}",
        verdicts(&output)
    );
    assert!(!output.summary.passed);
}

#[test]
fn a_production_change_that_the_worktree_undoes_does_not_count() {
    let (_dir, root) = project();
    commit(&root, &[("src/ratio.mjs", FIXED)]);
    write(&root, "src/ratio.mjs", BROKEN);
    write(
        &root,
        "test/ratio.test.mjs",
        OLD_TEST.replace("(3, 3)", "(5, 5)").as_str(),
    );
    let output = verify(&root, "base").expect("verify");
    assert!(!output.production_changed);
    assert!(output.summary.passed);
}

#[test]
fn a_worktree_link_that_replaces_a_source_file_runs_its_target() {
    let (_dir, root) = project();
    commit(&root, &[("test/ratio.test.mjs", NEW_TEST)]);
    write(&root, "src/fixed.mjs", FIXED);
    fs::remove_file(root.join("src/ratio.mjs")).expect("remove");
    std::os::unix::fs::symlink("fixed.mjs", root.join("src/ratio.mjs")).expect("link");
    let output = verify(&root, "base").expect("verify");
    assert_eq!(
        verdicts(&output),
        [
            (
                "test/ratio.test.mjs::ratio is symmetric".to_owned(),
                V::FailToPass
            ),
            (
                "test/ratio.test.mjs::ratio of equal values".to_owned(),
                V::PassesOnBase
            ),
        ]
    );
}

#[test]
fn a_workspace_package_runs_the_code_of_each_side() {
    let (_dir, root) = project();
    write(
        &root,
        "package.json",
        r#"{"name":"p","private":true,"type":"module","workspaces":["packages/*"],"scripts":{"test":"node --test test/"}}"#,
    );
    write(&root, ".gitignore", "node_modules/\n");
    write(
        &root,
        "packages/lib/package.json",
        r#"{"name":"lib","type":"module","main":"index.mjs"}"#,
    );
    write(&root, "packages/lib/index.mjs", BROKEN);
    fs::create_dir_all(root.join("node_modules")).expect("node_modules");
    std::os::unix::fs::symlink("../packages/lib", root.join("node_modules/lib")).expect("link");
    commit(&root, &[]);
    git(&root, &["branch", "-f", "base"]);
    commit(
        &root,
        &[
            ("packages/lib/index.mjs", FIXED),
            (
                "test/lib.test.mjs",
                &NEW_TEST.replace("\"../src/ratio.mjs\"", "\"lib\""),
            ),
        ],
    );
    let output = verify(&root, "base").expect("verify");
    assert_eq!(
        verdicts(&output),
        [
            (
                "test/lib.test.mjs::ratio is symmetric".to_owned(),
                V::FailToPass
            ),
            (
                "test/lib.test.mjs::ratio of equal values".to_owned(),
                V::PassesOnBase
            ),
        ],
        "the base side imports the base version of the workspace package"
    );
    assert!(
        fs::symlink_metadata(root.join("node_modules/lib"))
            .expect("link")
            .file_type()
            .is_symlink(),
        "the project link stays as it was"
    );
}
