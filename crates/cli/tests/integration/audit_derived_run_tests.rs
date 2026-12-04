//! A derived run of `fallow audit` must see the same project as a plain run
//! on the checkout. The base pass analyzes the base commit in a separate
//! worktree, and `audit --staged` analyzes the staged tree in a separate
//! worktree. When such a worktree loses an input of the checkout (an
//! installed `node_modules`, a generated tsconfig, the config file), the
//! audit reports other findings than the project has.
//!
//! Each test commits a fixture, then adds one empty line at the end of each
//! source file and each `package.json`. The change keeps every finding. So
//! the audit must report no introduced finding, and it must report the same
//! dead code as `fallow dead-code` on the checkout.
//!
//! The change has two constraints:
//!
//! - Audit reports only the findings of changed files, so the change touches
//!   every compared file. A change to a README alone leaves no finding to
//!   compare.
//! - Audit skips the base pass when each changed source keeps its token
//!   stream, and reuses the head run as the base. A change of whitespace in
//!   source files only would test that shortcut, not the base pass. The
//!   change of each `package.json` makes the base pass run, and each
//!   committed test asserts that the base pass stored a snapshot.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use serde_json::Value;

use crate::common::{commit_all, copy_fixture, git, git_capture, parse_json, run_fallow_raw};

/// The file extensions of the source files that the test changes.
const SOURCE_EXTENSIONS: &[&str] = &[
    "ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs", "vue", "svelte", "astro", "css", "scss",
];

/// The fixture that has a workspace, a tsconfig alias that an installed
/// package defines, a `production` object per analysis, and findings of dead
/// code, duplication, and complexity.
const PARITY_FIXTURE: &str = "derived-run-parity";

/// Whether the test changes and compares the file at `path`: a source file
/// or a `package.json`.
fn is_compared_path(path: &str) -> bool {
    let path = Path::new(path);
    path.file_name().is_some_and(|name| name == "package.json")
        || path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| SOURCE_EXTENSIONS.contains(&ext))
}

/// Copy `fixture`, commit it as the base, and return the temp dir. The copy
/// ignores `node_modules`, as a real repository does, so a derived worktree
/// gets the installed packages only from the checkout.
fn commit_fixture(fixture: &str) -> tempfile::TempDir {
    let tmp = copy_fixture(fixture);
    let dir = tmp.path();
    let gitignore = dir.join(".gitignore");
    let mut ignored = fs::read_to_string(&gitignore).unwrap_or_default();
    if !ignored.lines().any(|line| line == "node_modules") {
        ignored.push_str("\nnode_modules\n");
        fs::write(&gitignore, ignored).unwrap();
    }
    git(dir, &["init", "-b", "main"]);
    commit_all(dir, "base");
    tmp
}

/// Add an empty line at the end of each tracked compared file and stage it.
fn stage_whitespace_change(dir: &Path) {
    let tracked = git_capture(dir, &["ls-files"]);
    let files: Vec<&str> = tracked
        .lines()
        .filter(|file| is_compared_path(file))
        .collect();
    assert!(
        files.iter().any(|file| !file.ends_with("package.json")),
        "the fixture must have a source file"
    );
    for file in files {
        let path = dir.join(file);
        let mut source = fs::read_to_string(&path).unwrap();
        source.push('\n');
        fs::write(&path, source).unwrap();
    }
    git(dir, &["add", "."]);
}

fn run_json(dir: &Path, args: &[&str]) -> Value {
    let root = dir.to_str().unwrap();
    let mut full = vec![args[0], "--root", root];
    full.extend_from_slice(&args[1..]);
    full.extend_from_slice(&["--format", "json", "--quiet"]);
    parse_json(&run_fallow_raw(&full))
}

/// The `finding_id` of each finding in `value` whose `path` is a compared
/// file. The test changes no other file, and audit leaves out the findings of
/// an unchanged file.
fn compared_finding_ids(value: &Value) -> BTreeSet<String> {
    fn collect(value: &Value, ids: &mut BTreeSet<String>) {
        match value {
            Value::Object(map) => {
                if let (Some(Value::String(id)), Some(Value::String(path))) =
                    (map.get("finding_id"), map.get("path"))
                    && is_compared_path(path)
                {
                    ids.insert(id.clone());
                }
                map.values().for_each(|child| collect(child, ids));
            }
            Value::Array(items) => items.iter().for_each(|child| collect(child, ids)),
            _ => {}
        }
    }
    let mut ids = BTreeSet::new();
    collect(value, &mut ids);
    ids
}

fn count(attribution: &Value, key: &str) -> u64 {
    attribution[key]
        .as_u64()
        .unwrap_or_else(|| panic!("attribution.{key} must be a number: {attribution}"))
}

/// Assert that `audit` reports no introduced finding, inherits at least one
/// finding, and reports the dead code of a plain run on the checkout.
fn assert_audit_matches_checkout(fixture: &str, dir: &Path, audit: &Value) {
    let attribution = &audit["attribution"];
    let object = attribution
        .as_object()
        .expect("attribution must be an object");
    let introduced = object.iter().any(|(key, value)| {
        (key.ends_with("_introduced") || key.as_str() == "complexity_worsened")
            && value.as_u64() != Some(0)
    });
    assert!(
        !introduced,
        "{fixture}: a change of whitespace only must introduce no finding, \
         so the base pass saw another project than the head run: {attribution}"
    );
    let inherited: u64 = object
        .iter()
        .filter(|(key, _)| key.ends_with("_inherited"))
        .filter_map(|(_, value)| value.as_u64())
        .sum();
    assert!(
        inherited > 0,
        "{fixture}: the base pass must report the findings of the head run: {attribution}"
    );
    let checkout = compared_finding_ids(&run_json(dir, &["dead-code"]));
    assert!(
        !checkout.is_empty(),
        "{fixture}: the fixture must have dead code, or the comparison proves nothing"
    );
    assert_eq!(
        compared_finding_ids(&audit["dead_code"]),
        checkout,
        "{fixture}: the audit must report the dead code of the checkout"
    );
    assert_eq!(audit["verdict"], "pass", "{fixture}: {audit}");
}

/// Whether the base pass of an audit in `dir` stored a snapshot.
fn base_snapshot_stored(dir: &Path) -> bool {
    fs::read_dir(dir.join(".fallow/cache"))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("audit-base-v")
        })
        .filter_map(|entry| fs::read_dir(entry.path()).ok())
        .flatten()
        .filter_map(Result::ok)
        .any(|entry| entry.path().extension().is_some_and(|ext| ext == "bin"))
}

/// Commit the whitespace change and audit it against its parent.
fn committed_no_op_audit(fixture: &str) -> (tempfile::TempDir, Value) {
    let tmp = commit_fixture(fixture);
    let dir = tmp.path();
    stage_whitespace_change(dir);
    commit_all(dir, "add an empty line to each compared file");
    let audit = run_json(dir, &["audit", "--base", "HEAD~1"]);
    assert!(
        base_snapshot_stored(dir),
        "{fixture}: the base pass must run, not the shortcut that reuses the head run"
    );
    (tmp, audit)
}

fn assert_committed_no_op_audit(fixture: &str) {
    let (tmp, audit) = committed_no_op_audit(fixture);
    assert_audit_matches_checkout(fixture, tmp.path(), &audit);
}

#[test]
fn no_op_audit_of_a_workspace_matches_the_checkout() {
    assert_committed_no_op_audit("finding-ids-workspaces");
}

#[test]
fn no_op_audit_of_a_framework_workspace_with_installed_packages_matches_the_checkout() {
    assert_committed_no_op_audit("issue-546-storybook-runtime-resources");
}

#[test]
fn no_op_audit_of_a_plugin_monorepo_matches_the_checkout() {
    assert_committed_no_op_audit("pinia-store-members-monorepo");
}

#[test]
fn no_op_audit_of_a_framework_project_matches_the_checkout() {
    assert_committed_no_op_audit("astro-project");
}

/// Each analysis of the base pass reports a finding on this fixture, so a
/// pass covers dead code, duplication, and complexity.
#[test]
fn no_op_audit_with_an_installed_alias_and_a_production_object_matches_the_checkout() {
    let (tmp, audit) = committed_no_op_audit(PARITY_FIXTURE);
    assert_audit_matches_checkout(PARITY_FIXTURE, tmp.path(), &audit);
    let attribution = &audit["attribution"];
    for inherited in [
        "dead_code_inherited",
        "duplication_inherited",
        "complexity_inherited",
    ] {
        assert!(count(attribution, inherited) > 0, "{attribution}");
    }
}

/// `audit --staged` analyzes the staged tree in a worktree, so its head pass
/// is a derived run too.
#[test]
fn no_op_staged_audit_matches_the_checkout() {
    let tmp = commit_fixture(PARITY_FIXTURE);
    let dir = tmp.path();
    stage_whitespace_change(dir);
    let audit = run_json(dir, &["audit", "--staged"]);
    assert!(
        base_snapshot_stored(dir),
        "the base pass must run, not the shortcut that reuses the head run"
    );
    assert_audit_matches_checkout(PARITY_FIXTURE, dir, &audit);
}

/// The guard must detect an introduced finding, or a pass proves nothing.
#[test]
fn audit_with_a_new_unused_file_reports_an_introduced_finding() {
    let tmp = commit_fixture(PARITY_FIXTURE);
    let dir = tmp.path();
    fs::write(
        dir.join("packages/app/src/new-unused.ts"),
        "export const newUnused = (): number => 2;\n",
    )
    .unwrap();
    commit_all(dir, "add an unused file");
    let audit = run_json(dir, &["audit", "--base", "HEAD~1"]);
    assert_eq!(
        count(&audit["attribution"], "dead_code_introduced"),
        1,
        "{audit}"
    );
}
