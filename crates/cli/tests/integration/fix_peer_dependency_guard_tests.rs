//! Dependency removal safety when installed manifests are absent.
//!
//! Peer-dependency credit reads installed `package.json` files under
//! `node_modules`. When a package root uses external packages whose installed
//! manifests are missing, peer relationships are unknown, so `dead-code`
//! marks dependency removals manual with `incomplete-peer-dependencies` and
//! `fallow fix` withholds them instead of removing a required peer.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

use std::fs;
use std::path::Path;

use crate::common::{fixture_path, parse_analysis, parse_json, run_fallow_in_root};

fn copy_dir_recursive(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        if entry.file_name() == ".fallow" {
            continue;
        }
        let target = dst.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir_recursive(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn write_peer_fixture(root: &Path) {
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("pnpm-lock.yaml"), "lockfileVersion: '9.0'\n").unwrap();
    fs::write(
        root.join("package.json"),
        r#"{
  "name": "peer-guard-fixture",
  "private": true,
  "type": "module",
  "main": "src/index.js",
  "devDependencies": {
    "rollup-plugin-esbuild": "^6.2.1",
    "esbuild": "^0.25.0",
    "unused-control": "^1.0.0"
  }
}"#,
    )
    .unwrap();
    fs::write(
        root.join("src/index.js"),
        "import esbuildPlugin from 'rollup-plugin-esbuild';\nexport const build = () => esbuildPlugin();\n",
    )
    .unwrap();
}

fn install_peer_fixture_manifests(root: &Path) {
    let plugin_dir = root.join("node_modules/rollup-plugin-esbuild");
    let esbuild_dir = root.join("node_modules/esbuild");
    let control_dir = root.join("node_modules/unused-control");
    for dir in [&plugin_dir, &esbuild_dir, &control_dir] {
        fs::create_dir_all(dir).unwrap();
    }
    fs::write(
        plugin_dir.join("package.json"),
        r#"{"name":"rollup-plugin-esbuild","version":"6.2.1","peerDependencies":{"esbuild":">=0.18"}}"#,
    )
    .unwrap();
    fs::write(
        esbuild_dir.join("package.json"),
        r#"{"name":"esbuild","version":"0.25.0"}"#,
    )
    .unwrap();
    fs::write(
        control_dir.join("package.json"),
        r#"{"name":"unused-control","version":"1.0.0"}"#,
    )
    .unwrap();
}

fn assert_before_install(root: &Path) {
    let dead_code_before = run_fallow_in_root(
        "dead-code",
        root,
        &["--format", "json", "--quiet", "--no-cache"],
    );
    let analysis_before = parse_analysis(&dead_code_before);
    let dev_before = analysis_before["unused_dev_dependencies"]
        .as_array()
        .expect("unused_dev_dependencies array");
    let esbuild_finding = dev_before
        .iter()
        .find(|finding| finding["package_name"] == "esbuild")
        .expect("esbuild is reported before install");
    assert_eq!(
        esbuild_finding["reachability_caveats"],
        serde_json::json!(["incomplete-peer-dependencies"]),
        "{esbuild_finding}"
    );
    let remove_action = esbuild_finding["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|action| action["type"] == "remove-dependency")
        .expect("remove-dependency action");
    assert_eq!(
        remove_action["auto_fixable"],
        serde_json::json!(false),
        "uncertain dependency removal must be manual when peer closure is incomplete: {remove_action}"
    );
    assert!(
        remove_action["note"]
            .as_str()
            .is_some_and(|note| note.to_ascii_lowercase().contains("install")),
        "action note must explain how to restore peer evidence: {remove_action}"
    );

    let fix_before = run_fallow_in_root("fix", root, &["--dry-run", "--format", "json", "--quiet"]);
    assert_eq!(fix_before.code, 0, "stderr: {}", fix_before.stderr);
    let preview_before = parse_json(&fix_before);
    assert_eq!(
        preview_before["plan"]["files"],
        serde_json::json!([]),
        "dry-run plan must not edit package.json while peer closure is incomplete: {preview_before}"
    );
    let esbuild_fix = preview_before["fixes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|fix| fix["package"] == "esbuild")
        .expect("esbuild withholding record");
    assert_eq!(esbuild_fix["skipped"], true, "{esbuild_fix}");
    assert_eq!(esbuild_fix["applied"], false, "{esbuild_fix}");
    assert_eq!(
        esbuild_fix["skip_reason"], "low_confidence_incomplete_analysis",
        "{esbuild_fix}"
    );
    assert_eq!(
        esbuild_fix["reachability_caveats"],
        serde_json::json!(["incomplete-peer-dependencies"]),
        "{esbuild_fix}"
    );
    assert!(
        esbuild_fix["help"]
            .as_str()
            .is_some_and(|help| help.contains("pnpm install")),
        "withheld dependency help must guide installing dependencies: {esbuild_fix}"
    );
}

fn assert_after_install(root: &Path) {
    let dead_code_after = run_fallow_in_root(
        "dead-code",
        root,
        &["--format", "json", "--quiet", "--no-cache"],
    );
    let analysis_after = parse_analysis(&dead_code_after);
    let dev_after = analysis_after["unused_dev_dependencies"]
        .as_array()
        .expect("unused_dev_dependencies array");
    assert!(
        !dev_after
            .iter()
            .any(|finding| finding["package_name"] == "esbuild"),
        "installed peer dependency must not be flagged: {analysis_after}"
    );
    let control_finding = dev_after
        .iter()
        .find(|finding| finding["package_name"] == "unused-control")
        .expect("genuinely unused control dependency stays reported");
    assert!(
        control_finding.get("reachability_caveats").is_none(),
        "complete peer closure must not caveat genuinely unused dependency: {control_finding}"
    );
    let control_action = control_finding["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|action| action["type"] == "remove-dependency")
        .expect("control remove-dependency action");
    assert_eq!(
        control_action["auto_fixable"],
        serde_json::json!(true),
        "genuinely unused installed dependency stays auto-fixable: {control_action}"
    );

    let fix_after = run_fallow_in_root("fix", root, &["--dry-run", "--format", "json", "--quiet"]);
    assert_eq!(fix_after.code, 0, "stderr: {}", fix_after.stderr);
    let preview_after = parse_json(&fix_after);
    let control_fix = preview_after["fixes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|fix| fix["package"] == "unused-control")
        .expect("control dependency proposed for removal");
    assert!(
        control_fix.get("skipped").is_none(),
        "control dependency must be planned, not skipped: {control_fix}"
    );
    assert!(
        !preview_after["fixes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|fix| fix["package"] == "esbuild"),
        "installed peer dependency must never appear in fix plan: {preview_after}"
    );
    assert_eq!(
        preview_after["plan"]["files"].as_array().unwrap().len(),
        1,
        "package.json edit is planned for the unused control dependency: {preview_after}"
    );
}

#[test]
fn missing_install_withholds_peer_removal_and_install_restores_control_auto_fix() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_peer_fixture(root);
    assert_before_install(root);
    install_peer_fixture_manifests(root);
    assert_after_install(root);
}

#[test]
fn peer_closure_caveat_is_scoped_to_affected_package_roots() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("packages/installed/src")).unwrap();
    fs::create_dir_all(root.join("packages/installed/node_modules/used-a")).unwrap();
    fs::create_dir_all(root.join("packages/missing/src")).unwrap();

    fs::write(
        root.join("package.json"),
        r#"{"name":"monorepo","private":true,"workspaces":["packages/*"]}"#,
    )
    .unwrap();
    fs::write(
        root.join("packages/installed/package.json"),
        r#"{"name":"@repo/installed","main":"src/index.js","dependencies":{"used-a":"1.0.0","dead-a":"1.0.0"}}"#,
    )
    .unwrap();
    fs::write(
        root.join("packages/installed/src/index.js"),
        "import 'used-a';\n",
    )
    .unwrap();
    fs::write(
        root.join("packages/installed/node_modules/used-a/package.json"),
        r#"{"name":"used-a","version":"1.0.0"}"#,
    )
    .unwrap();

    fs::write(
        root.join("packages/missing/package.json"),
        r#"{"name":"@repo/missing","main":"src/index.js","dependencies":{"used-b":"1.0.0","peer-b":"1.0.0"}}"#,
    )
    .unwrap();
    fs::write(
        root.join("packages/missing/src/index.js"),
        "import 'used-b';\n",
    )
    .unwrap();

    let output = run_fallow_in_root("fix", root, &["--dry-run", "--format", "json", "--quiet"]);
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let preview = parse_json(&output);
    let fixes = preview["fixes"].as_array().unwrap();

    let dead_a = fixes
        .iter()
        .find(|fix| fix["package"] == "dead-a")
        .expect("installed workspace unused dep is planned");
    assert!(
        dead_a.get("skipped").is_none(),
        "installed workspace with complete peer closure stays auto-removable: {dead_a}"
    );

    let peer_b = fixes
        .iter()
        .find(|fix| fix["package"] == "peer-b")
        .expect("uninstalled workspace dep is reported as withheld");
    assert_eq!(peer_b["skipped"], true, "{peer_b}");
    assert_eq!(
        peer_b["reachability_caveats"],
        serde_json::json!(["incomplete-peer-dependencies"]),
        "{peer_b}"
    );
}

#[test]
fn missing_unlisted_required_transitive_peer_withholds_downstream_peer_removal() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    copy_dir_recursive(&fixture_path("peer-chain-through-unlisted-peer"), root);
    fs::remove_dir_all(root.join("node_modules/req-mid")).unwrap();

    // Removing the installed `req-mid` manifest hides its peer requirement on
    // `leaf-d`, even though `req-mid` is not listed in the root `package.json`.
    let dead_code = run_fallow_in_root(
        "dead-code",
        root,
        &["--format", "json", "--quiet", "--no-cache"],
    );
    let analysis = parse_analysis(&dead_code);
    let leaf_d_finding = analysis["unused_dependencies"]
        .as_array()
        .expect("unused_dependencies array")
        .iter()
        .find(|finding| finding["package_name"] == "leaf-d")
        .expect("leaf-d is reported when req-mid manifest is absent");
    assert_eq!(
        leaf_d_finding["reachability_caveats"],
        serde_json::json!(["incomplete-peer-dependencies"]),
        "{leaf_d_finding}"
    );
    let action = leaf_d_finding["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["type"] == "remove-dependency")
        .expect("remove-dependency action");
    assert_eq!(action["auto_fixable"], serde_json::json!(false), "{action}");

    let fix = run_fallow_in_root("fix", root, &["--dry-run", "--format", "json", "--quiet"]);
    assert_eq!(fix.code, 0, "stderr: {}", fix.stderr);
    let preview = parse_json(&fix);
    assert_eq!(
        preview["plan"]["files"],
        serde_json::json!([]),
        "package.json must not be edited while a required transitive peer manifest is absent: {preview}"
    );
    let leaf_d_fix = preview["fixes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["package"] == "leaf-d")
        .expect("leaf-d withholding record");
    assert_eq!(leaf_d_fix["skipped"], true, "{leaf_d_fix}");
    assert_eq!(leaf_d_fix["applied"], false, "{leaf_d_fix}");
    assert_eq!(
        leaf_d_fix["reachability_caveats"],
        serde_json::json!(["incomplete-peer-dependencies"]),
        "{leaf_d_fix}"
    );
}
