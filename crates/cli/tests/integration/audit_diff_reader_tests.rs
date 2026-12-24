//! The review brief reads renames from the diff of the run, with no
//! `--diff-file`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use std::fs;
use std::process::Command;

use serde_json::Value;
use tempfile::TempDir;

use crate::common::{commit_all, fallow_bin, git, git_capture};

#[test]
fn a_moved_manifest_adds_no_dependency_to_the_brief() {
    let tmp = TempDir::new().expect("temp dir");
    let dir = tmp.path();
    fs::create_dir_all(dir.join("packages/a/src")).unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name":"root","private":true,"workspaces":["packages/*"]}"#,
    )
    .unwrap();
    fs::write(
        dir.join("packages/a/package.json"),
        r#"{"name":"pkg","main":"src/index.ts","dependencies":{"left-pad":"^1.3.0"}}"#,
    )
    .unwrap();
    fs::write(
        dir.join("packages/a/src/index.ts"),
        "import leftPad from 'left-pad';\nexport const a = () => leftPad('x', 2);\n",
    )
    .unwrap();
    git(dir, &["init", "-b", "main"]);
    commit_all(dir, "base");
    git(dir, &["checkout", "-b", "head"]);
    git(dir, &["mv", "packages/a", "packages/b"]);
    commit_all(dir, "move package");

    let renames = git_capture(dir, &["diff", "--name-status", "main"]);
    assert!(
        renames.contains("packages/a/package.json\tpackages/b/package.json"),
        "fixture: git must report the manifest as a rename, got:\n{renames}"
    );

    let output = Command::new(fallow_bin())
        .args(["audit", "--brief", "--base", "main", "--format", "json"])
        .current_dir(dir)
        .output()
        .expect("review runs");
    let brief: Value = serde_json::from_slice(&output.stdout).expect("review brief JSON");
    assert!(brief["deltas"].is_object(), "fixture: no deltas in {brief}");
    let added = brief["deltas"]["dependency_added"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        !added
            .iter()
            .any(|key| key == "packages/b/package.json::left-pad"),
        "a moved manifest adds no dependency, got {added:?}"
    );
}

/// The typed decision-surface route (the `decision_surface` MCP tool) reads
/// the base manifest of a moved package under its pre-rename path, so the
/// move adds no dependency decision.
#[test]
fn a_moved_manifest_adds_no_dependency_on_the_typed_decision_route() {
    let tmp = TempDir::new().expect("temp dir");
    let dir = tmp.path();
    fs::create_dir_all(dir.join("packages/a/src")).unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name":"root","private":true,"workspaces":["packages/*"]}"#,
    )
    .unwrap();
    fs::write(
        dir.join("packages/a/package.json"),
        r#"{"name":"pkg","main":"src/index.ts","dependencies":{"left-pad":"^1.3.0"}}"#,
    )
    .unwrap();
    fs::write(
        dir.join("packages/a/src/index.ts"),
        "import leftPad from 'left-pad';\nexport const a = () => leftPad('x', 2);\n",
    )
    .unwrap();
    git(dir, &["init", "-b", "main"]);
    commit_all(dir, "base");
    git(dir, &["checkout", "-b", "head"]);
    git(dir, &["mv", "packages/a", "packages/b"]);
    commit_all(dir, "move package");

    let output = fallow_engine::programmatic::run_decision_surface(
        &fallow_engine::programmatic::DecisionSurfaceOptions {
            analysis: fallow_engine::programmatic::AnalysisOptions {
                root: Some(dir.to_path_buf()),
                ..Default::default()
            },
            base: Some("main".to_string()),
            max_decisions: None,
        },
    )
    .expect("typed decision surface runs");

    let keys: Vec<&str> = output
        .surface
        .decisions
        .iter()
        .filter(|d| d.category == fallow_output::DecisionCategory::Dependency)
        .map(|d| d.signal_key.as_str())
        .collect();
    assert!(
        keys.is_empty(),
        "a moved manifest adds no dependency decision, got {keys:?}"
    );
}

/// A workspace repository whose `head` branch adds the internal edge
/// `@acme/app -> @acme/shared` and the new workspace package `@acme/billing`.
fn workspace_change_fixture(dir: &std::path::Path) {
    fs::create_dir_all(dir.join("packages/shared/src")).unwrap();
    fs::create_dir_all(dir.join("packages/app/src")).unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name":"root","private":true,"workspaces":["packages/*"]}"#,
    )
    .unwrap();
    fs::write(
        dir.join("packages/shared/package.json"),
        r#"{"name":"@acme/shared","main":"src/index.ts"}"#,
    )
    .unwrap();
    fs::write(
        dir.join("packages/shared/src/index.ts"),
        "export const shared = () => 42;\n",
    )
    .unwrap();
    fs::write(
        dir.join("packages/app/package.json"),
        r#"{"name":"@acme/app","main":"src/index.ts","dependencies":{}}"#,
    )
    .unwrap();
    fs::write(
        dir.join("packages/app/src/index.ts"),
        "export const app = () => 1;\n",
    )
    .unwrap();

    git(dir, &["init", "-b", "main"]);
    commit_all(dir, "base");
    git(dir, &["checkout", "-b", "head"]);

    // Add a workspace:* edge in packages/app (and import it so dead-code stays clean)
    // plus a brand new workspace package packages/billing.
    fs::write(
        dir.join("packages/app/package.json"),
        "{\n  \"name\": \"@acme/app\",\n  \"main\": \"src/index.ts\",\n  \"dependencies\": {\n    \"@acme/shared\": \"workspace:*\"\n  }\n}\n",
    )
    .unwrap();
    fs::write(
        dir.join("packages/app/src/index.ts"),
        "import { shared } from '@acme/shared';\nexport const app = () => shared();\n",
    )
    .unwrap();
    fs::create_dir_all(dir.join("packages/billing/src")).unwrap();
    fs::write(
        dir.join("packages/billing/package.json"),
        r#"{"name":"@acme/billing","main":"src/index.ts"}"#,
    )
    .unwrap();
    fs::write(
        dir.join("packages/billing/src/index.ts"),
        "export const invoice = () => 100;\n",
    )
    .unwrap();
    commit_all(dir, "add workspace edge and billing package");
}

#[test]
fn workspace_package_and_workspace_edge_surface_in_audit_brief_and_audit() {
    let tmp = TempDir::new().expect("temp dir");
    let dir = tmp.path();
    workspace_change_fixture(dir);

    // 1. fallow audit --brief --format json
    let brief_json_out = Command::new(fallow_bin())
        .args(["audit", "--brief", "--base", "main", "--format", "json"])
        .current_dir(dir)
        .output()
        .expect("audit --brief json runs");
    assert!(
        brief_json_out.status.success(),
        "audit --brief json must succeed: stderr={}",
        String::from_utf8_lossy(&brief_json_out.stderr)
    );
    let brief: Value = serde_json::from_slice(&brief_json_out.stdout).expect("brief JSON");
    assert_eq!(
        brief["deltas"]["dependency_added"],
        serde_json::json!([]),
        "workspace:* must not be reported as third-party: {brief}"
    );
    assert_eq!(
        brief["deltas"]["workspace_dependency_added"],
        serde_json::json!(["packages/app/package.json::@acme/shared"]),
        "brief JSON must report workspace_dependency_added: {brief}"
    );
    assert_eq!(
        brief["deltas"]["workspace_package_added"],
        serde_json::json!(["packages/billing/package.json::@acme/billing"]),
        "brief JSON must report workspace_package_added: {brief}"
    );
    let dep_decision = brief["decisions"]["decisions"]
        .as_array()
        .and_then(|arr| arr.iter().find(|d| d["category"] == "dependency"))
        .expect("dependency decision present");
    let question = dep_decision["question"].as_str().unwrap_or("");
    assert!(
        question.contains("internal workspace dependency"),
        "expected internal workspace framing, got: {question}"
    );
    assert!(
        !question.contains("third-party"),
        "workspace edge must not say third-party: {question}"
    );

    // 2. fallow audit --brief (human output)
    let brief_human_out = Command::new(fallow_bin())
        .args(["audit", "--brief", "--base", "main"])
        .current_dir(dir)
        .output()
        .expect("audit --brief human runs");
    assert!(brief_human_out.status.success());
    let brief_stderr = String::from_utf8_lossy(&brief_human_out.stderr);
    assert!(
        brief_stderr
            .contains("new workspace package: @acme/billing (packages/billing/package.json)"),
        "brief human must report new workspace package:\n{brief_stderr}"
    );
    assert!(
        brief_stderr.contains("new workspace dependency: @acme/shared (packages/app/package.json)"),
        "brief human must report new workspace edge:\n{brief_stderr}"
    );
    assert!(
        !brief_stderr.contains("new third-party dependency"),
        "brief human must not report third-party dependency:\n{brief_stderr}"
    );

    // 3. fallow audit --format json reports the same advisories in
    // `workspace_changes`, and they do not fail the default gate.
    let audit = audit_json(dir, &[]);
    assert_eq!(audit["workspace_changes"], expected_workspace_changes());

    // 4. fallow audit (human output) prints the advisory section.
    let audit_human_out = Command::new(fallow_bin())
        .args(["audit", "--base", "main"])
        .current_dir(dir)
        .output()
        .expect("audit human runs");
    assert!(audit_human_out.status.success());
    let audit_stdout = String::from_utf8_lossy(&audit_human_out.stdout);
    assert!(
        audit_stdout
            .contains("new workspace package: @acme/billing (packages/billing/package.json)")
            && audit_stdout
                .contains("new workspace dependency: @acme/shared (packages/app/package.json)"),
        "audit human must report the workspace changes:\n{audit_stdout}"
    );
}

fn expected_workspace_changes() -> Value {
    serde_json::json!({
        "workspace_package_added": ["packages/billing/package.json::@acme/billing"],
        "workspace_dependency_added": ["packages/app/package.json::@acme/shared"],
    })
}

fn audit_json(dir: &std::path::Path, extra: &[&str]) -> Value {
    let output = Command::new(fallow_bin())
        .args(["audit", "--base", "main", "--format", "json"])
        .args(extra)
        .current_dir(dir)
        .output()
        .expect("audit json runs");
    assert!(
        output.status.success(),
        "advisory workspace changes must not fail the audit {extra:?}: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("audit JSON")
}

/// The workspace changes come from the shared audit runner, not from the
/// dead-code result or the base snapshot.
#[test]
fn workspace_changes_survive_domain_selection_and_the_all_gate() {
    let tmp = TempDir::new().expect("temp dir");
    let dir = tmp.path();
    workspace_change_fixture(dir);
    for extra in [
        &["--skip-analyses", "dead-code"][..],
        &["--only-analyses", "duplication"][..],
        &["--gate", "all"][..],
    ] {
        let audit = audit_json(dir, extra);
        assert_eq!(
            audit["workspace_changes"],
            expected_workspace_changes(),
            "audit {extra:?} must keep the workspace changes: {audit}"
        );
    }
}

/// The typed audit (the route of the MCP `audit` tool) reports the same
/// workspace changes as the CLI.
#[test]
fn typed_audit_reports_the_cli_workspace_changes() {
    let tmp = TempDir::new().expect("temp dir");
    let dir = tmp.path();
    workspace_change_fixture(dir);
    let output =
        fallow_engine::programmatic::run_audit(&fallow_engine::programmatic::AuditOptions {
            analysis: fallow_engine::programmatic::AnalysisOptions {
                root: Some(dir.to_path_buf()),
                ..Default::default()
            },
            base: Some("main".to_string()),
            ..Default::default()
        })
        .expect("typed audit runs");
    let typed = fallow_engine::programmatic::serialize_audit_programmatic_json(output)
        .expect("typed audit JSON");
    assert_eq!(typed["workspace_changes"], expected_workspace_changes());
    assert_eq!(
        typed["workspace_changes"],
        audit_json(dir, &[])["workspace_changes"]
    );
}

/// Git pairs a new manifest with any base file of similar text. A template
/// JSON file that becomes a workspace manifest still adds a new package.
#[test]
fn a_manifest_renamed_from_a_template_file_is_a_new_workspace_package() {
    let tmp = TempDir::new().expect("temp dir");
    let dir = tmp.path();
    let manifest = r#"{"name":"@acme/billing","main":"src/index.ts"}"#;
    fs::create_dir_all(dir.join("fixtures")).unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name":"root","private":true,"workspaces":["packages/*"]}"#,
    )
    .unwrap();
    fs::write(dir.join("fixtures/template.json"), manifest).unwrap();
    git(dir, &["init", "-b", "main"]);
    commit_all(dir, "base");
    git(dir, &["checkout", "-b", "head"]);
    fs::create_dir_all(dir.join("packages/billing/src")).unwrap();
    git(
        dir,
        &[
            "mv",
            "fixtures/template.json",
            "packages/billing/package.json",
        ],
    );
    fs::write(
        dir.join("packages/billing/src/index.ts"),
        "export const invoice = () => 100;\n",
    )
    .unwrap();
    commit_all(dir, "add billing package");

    let renames = git_capture(dir, &["diff", "--name-status", "main"]);
    assert!(
        renames.contains("fixtures/template.json\tpackages/billing/package.json"),
        "fixture: git must report the template as a rename, got:\n{renames}"
    );

    let output = Command::new(fallow_bin())
        .args(["audit", "--brief", "--base", "main", "--format", "json"])
        .current_dir(dir)
        .output()
        .expect("audit --brief runs");
    let brief: Value = serde_json::from_slice(&output.stdout).expect("brief JSON");
    assert_eq!(
        brief["deltas"]["workspace_package_added"],
        serde_json::json!(["packages/billing/package.json::@acme/billing"]),
        "a manifest renamed from a template is a new workspace package: {brief}"
    );
}

/// Git gives both manifest versions, so the brief reports the manifest
/// deltas also under the `all` gate, which makes no base snapshot.
#[test]
fn the_all_gate_brief_keeps_the_workspace_deltas() {
    let tmp = TempDir::new().expect("temp dir");
    let dir = tmp.path();
    workspace_change_fixture(dir);
    let brief = audit_json(dir, &["--brief", "--gate", "all"]);
    assert_eq!(
        brief["deltas"]["workspace_package_added"],
        serde_json::json!(["packages/billing/package.json::@acme/billing"]),
        "{brief}"
    );
    assert_eq!(
        brief["deltas"]["workspace_dependency_added"],
        serde_json::json!(["packages/app/package.json::@acme/shared"]),
        "{brief}"
    );
}

/// A workspace selection limits the workspace changes to its manifests.
#[test]
fn a_workspace_selection_limits_the_workspace_changes() {
    let tmp = TempDir::new().expect("temp dir");
    let dir = tmp.path();
    workspace_change_fixture(dir);
    let audit = audit_json(dir, &["--workspace", "@acme/app"]);
    assert_eq!(
        audit["workspace_changes"],
        serde_json::json!({
            "workspace_dependency_added": ["packages/app/package.json::@acme/shared"],
        }),
        "{audit}"
    );
}

/// The base manifest is the merge-base version. A base branch that removed an
/// edge after the fork does not make that edge new on the feature branch.
#[test]
fn a_base_branch_that_moved_on_adds_no_workspace_dependency() {
    let tmp = TempDir::new().expect("temp dir");
    let dir = tmp.path();
    fs::create_dir_all(dir.join("packages/shared/src")).unwrap();
    fs::create_dir_all(dir.join("packages/app/src")).unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name":"root","private":true,"workspaces":["packages/*"]}"#,
    )
    .unwrap();
    fs::write(
        dir.join("packages/shared/package.json"),
        r#"{"name":"@acme/shared","main":"src/index.ts"}"#,
    )
    .unwrap();
    fs::write(
        dir.join("packages/shared/src/index.ts"),
        "export const shared = () => 42;\n",
    )
    .unwrap();
    let app = |description: &str, dependency: bool| {
        let dependencies = if dependency {
            r#"{"@acme/shared":"workspace:*"}"#
        } else {
            "{}"
        };
        format!(
            r#"{{"name":"@acme/app","description":"{description}","main":"src/index.ts","dependencies":{dependencies}}}"#
        )
    };
    fs::write(dir.join("packages/app/package.json"), app("one", true)).unwrap();
    fs::write(
        dir.join("packages/app/src/index.ts"),
        "import { shared } from '@acme/shared';\nexport const app = () => shared();\n",
    )
    .unwrap();
    git(dir, &["init", "-b", "main"]);
    commit_all(dir, "base");
    git(dir, &["checkout", "-b", "head"]);
    fs::write(dir.join("packages/app/package.json"), app("two", true)).unwrap();
    commit_all(dir, "describe the app");
    git(dir, &["checkout", "main"]);
    fs::write(dir.join("packages/app/package.json"), app("one", false)).unwrap();
    commit_all(dir, "drop the edge on main");
    git(dir, &["checkout", "head"]);

    let audit = audit_json(dir, &[]);
    assert!(audit["workspace_changes"].is_null(), "{audit}");
}

/// Move `packages/app` to `packages/web` across a commit (the manifest
/// deletion) and the index (the manifest at its new path), and add the new
/// workspace package `@acme/extra` as a positive control.
fn split_move_fixture(dir: &std::path::Path) {
    workspace_change_fixture(dir);
    let manifest = fs::read_to_string(dir.join("packages/app/package.json")).unwrap();
    git(dir, &["branch", "-m", "head", "feature"]);
    git(dir, &["checkout", "-b", "move"]);
    git(dir, &["rm", "-q", "packages/app/package.json"]);
    commit_all(dir, "remove the app manifest");
    fs::create_dir_all(dir.join("packages/web")).unwrap();
    fs::write(dir.join("packages/web/package.json"), &manifest).unwrap();
    git(dir, &["mv", "packages/app/src", "packages/web/src"]);
    git(dir, &["add", "packages/web/package.json"]);
    add_extra_package(dir);
}

fn add_extra_package(dir: &std::path::Path) {
    fs::create_dir_all(dir.join("packages/extra/src")).unwrap();
    fs::write(
        dir.join("packages/extra/package.json"),
        r#"{"name":"@acme/extra","main":"src/index.ts"}"#,
    )
    .unwrap();
    fs::write(
        dir.join("packages/extra/src/index.ts"),
        "export const extra = () => 1;\n",
    )
    .unwrap();
    git(dir, &["add", "packages/extra"]);
}

/// The workspace changes of a run over `split_move_fixture`: only the
/// positive control is new.
fn assert_only_the_control_is_new(output: &std::process::Output) {
    assert!(
        output.status.success(),
        "audit must succeed: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let audit: Value = serde_json::from_slice(&output.stdout).expect("audit JSON");
    assert_eq!(audit["kind"], "audit", "{audit}");
    assert_eq!(
        audit["workspace_changes"],
        serde_json::json!({
            "workspace_package_added": ["packages/extra/package.json::@acme/extra"],
        }),
        "a moved package and its existing edges are not new: {audit}"
    );
}

/// A move that spans a commit and the index keeps the package old.
#[test]
fn a_move_across_a_commit_and_the_index_keeps_a_package_old() {
    let tmp = TempDir::new().expect("temp dir");
    let dir = tmp.path();
    split_move_fixture(dir);
    assert_only_the_control_is_new(&audit_output(dir, None));
}

fn audit_output(dir: &std::path::Path, diff: Option<&str>) -> std::process::Output {
    let mut command = Command::new(fallow_bin());
    command
        .args(["audit", "--base", "feature", "--format", "json"])
        .current_dir(dir)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    if diff.is_some() {
        command
            .arg("--diff-stdin")
            .stdin(std::process::Stdio::piped());
    }
    let mut child = command.spawn().expect("audit runs");
    if let Some(diff) = diff {
        use std::io::Write as _;
        child
            .stdin
            .take()
            .expect("stdin")
            .write_all(diff.as_bytes())
            .expect("write diff");
    }
    child.wait_with_output().expect("audit output")
}

/// The diff of `--diff-stdin` decides the move of a manifest that it
/// touches. Git pairs the new manifest with a deleted template of the same
/// text, so without the diff the package reads as new. The supplied diff,
/// limited to `packages/`, pairs it with the old manifest.
#[test]
fn a_shared_diff_rename_decides_a_manifest_move() {
    let tmp = TempDir::new().expect("temp dir");
    let dir = tmp.path();
    workspace_change_fixture(dir);
    let manifest = fs::read_to_string(dir.join("packages/app/package.json")).unwrap();
    let moved = manifest.replace(
        "\"main\": \"src/index.ts\",",
        "\"main\": \"src/index.ts\",\n  \"private\": true,",
    );
    assert_ne!(moved, manifest, "fixture: the moved manifest must differ");
    fs::create_dir_all(dir.join("fixtures")).unwrap();
    fs::write(dir.join("fixtures/template.json"), &moved).unwrap();
    commit_all(dir, "add a template");
    git(dir, &["branch", "-m", "head", "feature"]);
    git(dir, &["checkout", "-b", "move"]);
    git(
        dir,
        &[
            "rm",
            "-q",
            "packages/app/package.json",
            "fixtures/template.json",
        ],
    );
    fs::create_dir_all(dir.join("packages/web")).unwrap();
    fs::write(dir.join("packages/web/package.json"), &moved).unwrap();
    git(dir, &["mv", "packages/app/src", "packages/web/src"]);
    git(dir, &["add", "packages/web/package.json"]);
    add_extra_package(dir);

    let git_pairing = git_capture(dir, &["diff", "--cached", "-M", "--name-status", "feature"]);
    assert!(
        git_pairing.contains("fixtures/template.json\tpackages/web/package.json"),
        "fixture: git must pair the manifest with the template, got:\n{git_pairing}"
    );
    let without_diff: Value =
        serde_json::from_slice(&audit_output(dir, None).stdout).expect("audit JSON");
    assert!(
        without_diff["workspace_changes"]["workspace_package_added"]
            .as_array()
            .is_some_and(|added| added
                .iter()
                .any(|key| key == "packages/web/package.json::@acme/app")),
        "fixture: without the diff the package reads as new: {without_diff}"
    );

    let diff = git_capture(
        dir,
        &["diff", "--cached", "-M", "feature", "--", "packages/"],
    );
    assert!(
        diff.contains("rename from packages/app/package.json"),
        "fixture: the supplied diff must pair the old manifest, got:\n{diff}"
    );
    assert_only_the_control_is_new(&audit_output(dir, Some(&diff)));
}

/// A package that moves onto the path of a retired package keeps the
/// manifest it moved from: only the dependency that the move adds is new.
#[test]
fn a_package_moved_onto_a_retired_path_keeps_its_own_base() {
    let tmp = TempDir::new().expect("temp dir");
    let dir = tmp.path();
    let manifest = |name: &str, dependencies: &str| {
        format!(
            "{{\n  \"name\": \"{name}\",\n  \"main\": \"src/index.ts\",\n  \"dependencies\": {{\n{dependencies}\n  }}\n}}\n"
        )
    };
    fs::write(
        dir.join("package.json"),
        r#"{"name":"root","private":true,"workspaces":["packages/*"]}"#,
    )
    .unwrap();
    for (package, name) in [
        ("shared", "@acme/shared"),
        ("kept", "@acme/kept"),
        ("new", "@acme/new"),
    ] {
        fs::create_dir_all(dir.join(format!("packages/{package}/src"))).unwrap();
        fs::write(
            dir.join(format!("packages/{package}/package.json")),
            manifest(name, ""),
        )
        .unwrap();
        fs::write(
            dir.join(format!("packages/{package}/src/index.ts")),
            "export const value = () => 1;\n",
        )
        .unwrap();
    }
    fs::create_dir_all(dir.join("packages/app/src")).unwrap();
    fs::write(
        dir.join("packages/app/package.json"),
        manifest("@acme/app", "    \"@acme/kept\": \"workspace:*\""),
    )
    .unwrap();
    fs::write(
        dir.join("packages/app/src/index.ts"),
        "export const app = () => 1;\n",
    )
    .unwrap();
    fs::create_dir_all(dir.join("packages/web/src")).unwrap();
    fs::write(
        dir.join("packages/web/package.json"),
        manifest("@acme/web", "    \"@acme/new\": \"workspace:*\""),
    )
    .unwrap();
    fs::write(
        dir.join("packages/web/src/index.ts"),
        "export const web = () => 1;\n",
    )
    .unwrap();
    git(dir, &["init", "-b", "main"]);
    commit_all(dir, "base");
    git(dir, &["checkout", "-b", "feature"]);
    git(dir, &["rm", "-r", "-q", "packages/web"]);
    commit_all(dir, "retire web");
    git(dir, &["mv", "packages/app", "packages/web"]);
    fs::write(
        dir.join("packages/web/package.json"),
        manifest(
            "@acme/app",
            "    \"@acme/kept\": \"workspace:*\",\n    \"@acme/shared\": \"workspace:*\"",
        ),
    )
    .unwrap();
    git(dir, &["add", "-A"]);
    let renames = git_capture(dir, &["diff", "--cached", "--name-status", "-M", "HEAD"]);
    assert!(
        renames.contains("packages/app/package.json\tpackages/web/package.json"),
        "fixture: git must report the staged move, got:\n{renames}"
    );

    // Only the advisory is under test; the fixture has unused dependencies.
    let audit = audit_json(dir, &["--only-analyses", "duplication"]);
    assert_eq!(
        audit["workspace_changes"],
        serde_json::json!({
            "workspace_dependency_added": ["packages/web/package.json::@acme/shared"],
        }),
        "{audit}"
    );
}

/// The added dependencies, the added workspace packages and the decision keys
/// that the typed brief and the typed decision surface give.
fn typed_manifest_keys(
    dir: &std::path::Path,
    workspace: Option<Vec<String>>,
) -> (Value, Value, Vec<String>) {
    use fallow_engine::programmatic::{
        AnalysisOptions, AuditOptions, DecisionSurfaceOptions, run_audit_brief,
        run_decision_surface,
    };
    let analysis = AnalysisOptions {
        root: Some(dir.to_path_buf()),
        workspace,
        no_cache: true,
        ..AnalysisOptions::default()
    };
    let brief = run_audit_brief(AuditOptions {
        analysis: analysis.clone(),
        base: Some("main".to_string()),
        ..AuditOptions::default()
    })
    .expect("typed brief runs");
    let surface = run_decision_surface(&DecisionSurfaceOptions {
        analysis,
        base: Some("main".to_string()),
        max_decisions: None,
    })
    .expect("typed decision surface runs")
    .surface;
    let decisions = surface
        .decisions
        .into_iter()
        .map(|decision| decision.signal_key)
        .collect();
    let deltas = &brief["deltas"];
    (
        deltas["dependency_added"].clone(),
        deltas["workspace_package_added"].clone(),
        decisions,
    )
}

fn write_package(dir: &std::path::Path, package: &str, dependencies: &str) {
    let text =
        format!(r#"{{"name":"{package}","main":"index.js","dependencies":{{{dependencies}}}}}"#);
    fs::write(dir.join(format!("packages/{package}/package.json")), text).unwrap();
}

/// Commit the packages `a` and `b`, which have no dependency, on `main`.
fn two_package_repo(dir: &std::path::Path) {
    fs::write(
        dir.join("package.json"),
        r#"{"name":"root","private":true,"workspaces":["packages/*"]}"#,
    )
    .unwrap();
    for package in ["a", "b"] {
        fs::create_dir_all(dir.join("packages").join(package)).unwrap();
        fs::write(
            dir.join(format!("packages/{package}/index.js")),
            "console.log(1);\n",
        )
        .unwrap();
        write_package(dir, package, "");
    }
    git(dir, &["init", "-b", "main"]);
    commit_all(dir, "base");
}

/// The typed brief and the typed decision surface read the manifests that the
/// CLI brief reads.
#[test]
fn typed_routes_apply_the_workspace_selection_and_ignored_workspaces() {
    let tmp = TempDir::new().expect("temp dir");
    let dir = tmp.path();
    two_package_repo(dir);
    write_package(dir, "a", r#""dep-a":"^1.0.0""#);
    write_package(dir, "b", r#""dep-b":"^1.0.0""#);
    let a = "packages/a/package.json::dep-a";
    let b = "packages/b/package.json::dep-b";

    let (added, _, decisions) = typed_manifest_keys(dir, None);
    assert_eq!(added, serde_json::json!([a, b]), "control: both packages");
    assert_eq!(decisions, [a, b], "control: both packages");

    let (added, _, decisions) = typed_manifest_keys(dir, Some(vec!["a".to_string()]));
    assert_eq!(added, serde_json::json!([a]), "selection");
    assert_eq!(decisions, [a], "selection");

    fs::write(
        dir.join(".fallowrc.json"),
        r#"{"ignoreWorkspaces":["packages/b"]}"#,
    )
    .unwrap();
    let (added, _, decisions) = typed_manifest_keys(dir, None);
    assert_eq!(added, serde_json::json!([a]), "ignored workspace");
    assert_eq!(decisions, [a], "ignored workspace");
}

/// Git pairs a new manifest with a template file of the same text. The package
/// and its dependency are still new.
#[test]
fn typed_routes_read_a_manifest_from_a_template_as_new() {
    let tmp = TempDir::new().expect("temp dir");
    let dir = tmp.path();
    fs::create_dir_all(dir.join("templates")).unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name":"root","private":true,"workspaces":["packages/*"]}"#,
    )
    .unwrap();
    fs::write(
        dir.join("templates/package.tpl.json"),
        r#"{"name":"@acme/new","main":"index.js","dependencies":{"dep-new":"^1.0.0"}}"#,
    )
    .unwrap();
    git(dir, &["init", "-b", "main"]);
    commit_all(dir, "base");
    git(dir, &["checkout", "-b", "head"]);
    fs::create_dir_all(dir.join("packages/new")).unwrap();
    git(
        dir,
        &[
            "mv",
            "templates/package.tpl.json",
            "packages/new/package.json",
        ],
    );
    fs::write(dir.join("packages/new/index.js"), "console.log(1);\n").unwrap();
    commit_all(dir, "add a package from the template");

    let renames = git_capture(dir, &["diff", "--name-status", "main"]);
    assert!(
        renames.contains("templates/package.tpl.json\tpackages/new/package.json"),
        "fixture: git must report the template as a rename, got:\n{renames}"
    );
    let (added, packages, decisions) = typed_manifest_keys(dir, None);
    let dependency = "packages/new/package.json::dep-new";
    assert_eq!(added, serde_json::json!([dependency]));
    assert_eq!(
        packages,
        serde_json::json!(["packages/new/package.json::@acme/new"])
    );
    assert_eq!(decisions, [dependency]);
}

/// A merge of the base branch that has no commit yet brings in the work of the
/// base branch. That work is no change of this branch.
#[test]
fn typed_routes_and_the_cli_leave_out_what_a_pending_merge_brings_in() {
    let tmp = TempDir::new().expect("temp dir");
    let dir = tmp.path();
    two_package_repo(dir);
    git(dir, &["checkout", "-b", "head"]);
    write_package(dir, "a", r#""dep-a":"^1.0.0","b":"workspace:*""#);
    fs::write(
        dir.join("packages/a/index.js"),
        "import 'dep-a';\nimport 'b';\n",
    )
    .unwrap();
    commit_all(dir, "change a");
    git(dir, &["checkout", "main"]);
    write_package(dir, "b", r#""dep-b":"^1.0.0","a":"workspace:*""#);
    commit_all(dir, "change b on main");
    git(dir, &["checkout", "head"]);
    git(dir, &["merge", "--no-ff", "--no-commit", "main"]);
    let expected = serde_json::json!(["packages/a/package.json::dep-a"]);

    let (typed, _, decisions) = typed_manifest_keys(dir, None);
    assert_eq!(typed, expected, "typed brief");
    assert!(!decisions.is_empty(), "control: package a has decisions");
    assert!(
        decisions
            .iter()
            .all(|key| key.starts_with("packages/a/package.json::")),
        "typed decision surface: {decisions:?}"
    );
    let brief = audit_json(dir, &["--brief"]);
    assert_eq!(brief["deltas"]["dependency_added"], expected, "CLI brief");
    let audit = audit_json(dir, &[]);
    assert_eq!(
        audit["workspace_changes"]["workspace_dependency_added"],
        serde_json::json!(["packages/a/package.json::b"]),
        "CLI audit"
    );
}
