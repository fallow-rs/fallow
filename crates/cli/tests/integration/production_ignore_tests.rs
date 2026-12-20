#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

//! `production.ignore` leaves paths out of discovery in production mode only
//! (issue #4622). The default run keeps the paths.

use std::path::Path;

use crate::common::{execute_command, fallow_command, parse_json, run_fallow_in_root};
use tempfile::TempDir;

fn write(root: &Path, relative: &str, contents: &str) {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

/// `src/index.js` is the entry point. `scripts/seed.js` and `src/orphan.js`
/// have no importers, so each is an unused file.
fn fixture(production: &str) -> TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{ "name": "repro", "private": true, "type": "module" }"#,
    );
    write(root, "src/index.js", "console.log(1);\n");
    write(root, "src/orphan.js", "export const orphan = 1;\n");
    write(root, "scripts/seed.js", "export const seed = 1;\n");
    write(
        root,
        ".fallowrc.json",
        &format!(r#"{{ "entry": ["src/index.js"], "production": {production} }}"#),
    );
    dir
}

fn unused_files(root: &Path, extra: &[&str]) -> Vec<String> {
    let mut args = vec!["--format", "json", "--quiet"];
    args.extend_from_slice(extra);
    let output = run_fallow_in_root("dead-code", root, &args);
    assert!(
        output.code == 0 || output.code == 1,
        "dead-code should not crash. stdout: {}\nstderr: {}",
        output.stdout,
        output.stderr
    );
    let json = crate::common::parse_analysis(&output);
    let mut files: Vec<String> = json["unused_files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["path"].as_str().unwrap().replace('\\', "/"))
        .collect();
    files.sort();
    files
}

const OBJECT_WITH_IGNORE: &str = r#"{ "deadCode": true, "ignore": ["scripts/**"] }"#;

#[test]
fn production_ignore_drops_paths_in_production_mode() {
    let dir = fixture(OBJECT_WITH_IGNORE);
    assert_eq!(unused_files(dir.path(), &[]), vec!["src/orphan.js"]);
}

#[test]
fn production_ignore_applies_with_the_production_flag() {
    let dir = fixture(r#"{ "ignore": ["scripts/**"] }"#);
    assert_eq!(
        unused_files(dir.path(), &["--production"]),
        vec!["src/orphan.js"]
    );
}

#[test]
fn production_ignore_keeps_paths_in_the_default_run() {
    let dir = fixture(r#"{ "ignore": ["scripts/**"] }"#);
    assert_eq!(
        unused_files(dir.path(), &[]),
        vec!["scripts/seed.js", "src/orphan.js"]
    );
    let dir = fixture(OBJECT_WITH_IGNORE);
    assert_eq!(
        unused_files(dir.path(), &["--no-production"]),
        vec!["scripts/seed.js", "src/orphan.js"]
    );
}

fn health_files_analyzed(root: &Path) -> u64 {
    let output = run_fallow_in_root("health", root, &["--format", "json", "--quiet"]);
    assert!(
        output.code == 0 || output.code == 1,
        "health should not crash. stdout: {}\nstderr: {}",
        output.stdout,
        output.stderr
    );
    parse_json(&output)["summary"]["files_analyzed"]
        .as_u64()
        .unwrap()
}

#[test]
fn production_ignore_follows_the_per_analysis_scope() {
    let dir = fixture(r#"{ "deadCode": true, "health": false, "ignore": ["scripts/**"] }"#);
    assert_eq!(
        health_files_analyzed(dir.path()),
        3,
        "health is not in production mode, so it keeps scripts/"
    );
    let dir = fixture(r#"{ "health": true, "ignore": ["scripts/**"] }"#);
    assert_eq!(
        health_files_analyzed(dir.path()),
        2,
        "health in production mode drops scripts/"
    );
}

/// A project with four boundary zones:
/// - `app`: `src/app.ts`, kept in every mode;
/// - `test-kit`: `test-kit/helper.ts`, which `production.ignore` removes;
/// - `scratch`: `.scratch/check.test.ts`, in a hidden folder that discovery
///   never opens, so the zone is empty in every mode;
/// - `missing`: a pattern that matches no file.
fn zone_project() -> TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{ "name": "repro", "private": true, "type": "module" }"#,
    );
    write(root, "src/app.ts", "console.log(1);\n");
    write(root, "test-kit/helper.ts", "export const h = 1;\n");
    write(root, "test-kit-typo/helper.ts", "export const t = 1;\n");
    write(root, ".scratch/check.test.ts", "export const c = 1;\n");
    write(
        root,
        ".fallowrc.json",
        r#"{
          "entry": ["src/app.ts"],
          "production": { "ignore": ["test-kit/**", "test-kit-typo/**"] },
          "boundaries": {
            "zones": [
              { "name": "app", "patterns": ["src/**"] },
              { "name": "test-kit", "patterns": ["test-kit/**"], "publicFiles": ["test-kit/helper.ts"] },
              { "name": "test-kit-typo", "patterns": ["test-kit-typo/**"], "publicFiles": ["test-kit-typo/typo.ts"] },
              { "name": "scratch", "patterns": [".scratch/**"] },
              { "name": "missing", "patterns": ["lib/**"], "publicFiles": ["lib/index.ts"] }
            ],
            "rules": [{ "from": "app", "allow": ["app"] }],
            "calls": {
              "forbidden": [
                { "from": "test-kit", "callee": "eval" },
                { "from": "missing", "callee": "eval" }
              ]
            }
          }
        }"#,
    );
    dir
}

/// The unused files and the stderr of a `dead-code` run with `extra` flags.
fn zone_run(root: &Path, extra: &[&str]) -> (Vec<String>, String) {
    // `fallow_command` sets an empty `RUST_LOG`, which hides the warning.
    let mut cmd = fallow_command();
    cmd.env_remove("RUST_LOG")
        .arg("dead-code")
        .arg("--root")
        .arg(root)
        .args(["--no-cache", "--format", "json"])
        .args(extra);
    let output = execute_command(cmd);
    assert!(
        output.code == 0 || output.code == 1,
        "dead-code should not crash. stdout: {}\nstderr: {}",
        output.stdout,
        output.stderr
    );
    let json = crate::common::parse_analysis(&output);
    let files = json["unused_files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["path"].as_str().unwrap().replace('\\', "/"))
        .collect();
    (files, output.stderr)
}

fn warns_for(stderr: &str, zone: &str) -> bool {
    stderr.contains(&format!("boundary zone '{zone}' matched 0 files"))
}

fn warns_for_call_zone(stderr: &str, zone: &str) -> bool {
    stderr.contains(&format!(
        "boundaries.calls.forbidden references zone '{zone}'"
    ))
}

fn warns_for_public_files(stderr: &str, zone: &str) -> bool {
    stderr.contains(&format!("boundary zone '{zone}' sets publicFiles"))
}

fn warns_for_rule(stderr: &str, pack: &str, rule: &str) -> bool {
    stderr.contains(&format!(
        "rule pack '{pack}': rule '{rule}' has `files` globs that matched no analyzed file"
    ))
}

fn warns_for_banned_dep(stderr: &str, key: &str) -> bool {
    stderr.contains(&format!(
        "bannedDependencies['{key}']: `files` globs matched no analyzed file or manifest"
    ))
}

/// A zone whose files production mode removes is empty by design in a
/// production run, so that run does not warn about it. A zone that is empty
/// in every mode still warns (issue #6167).
#[test]
fn production_run_warns_only_for_zones_that_are_empty_in_every_mode() {
    let dir = zone_project();

    let (files, stderr) = zone_run(dir.path(), &[]);
    assert!(
        files.contains(&"test-kit/helper.ts".to_owned()),
        "{files:?}"
    );
    assert!(!warns_for(&stderr, "test-kit"), "stderr:\n{stderr}");
    assert!(warns_for(&stderr, "scratch"), "stderr:\n{stderr}");
    assert!(warns_for(&stderr, "missing"), "stderr:\n{stderr}");
    assert!(
        !warns_for_call_zone(&stderr, "test-kit"),
        "stderr:\n{stderr}"
    );
    assert!(warns_for_call_zone(&stderr, "missing"), "stderr:\n{stderr}");
    assert!(
        !warns_for_public_files(&stderr, "test-kit"),
        "stderr:\n{stderr}"
    );
    assert!(!warns_for(&stderr, "test-kit-typo"), "stderr:\n{stderr}");
    assert!(
        warns_for_public_files(&stderr, "test-kit-typo"),
        "stderr:\n{stderr}"
    );
    assert!(
        warns_for_public_files(&stderr, "missing"),
        "stderr:\n{stderr}"
    );

    let (files, stderr) = zone_run(dir.path(), &["--production"]);
    assert!(
        !files.contains(&"test-kit/helper.ts".to_owned()),
        "{files:?}"
    );
    assert!(!warns_for(&stderr, "test-kit"), "stderr:\n{stderr}");
    assert!(!warns_for(&stderr, "test-kit-typo"), "stderr:\n{stderr}");
    assert!(warns_for(&stderr, "scratch"), "stderr:\n{stderr}");
    assert!(warns_for(&stderr, "missing"), "stderr:\n{stderr}");
    assert!(
        !warns_for_call_zone(&stderr, "test-kit"),
        "stderr:\n{stderr}"
    );
    assert!(warns_for_call_zone(&stderr, "missing"), "stderr:\n{stderr}");
    assert!(
        !warns_for_public_files(&stderr, "test-kit"),
        "stderr:\n{stderr}"
    );
    assert!(
        warns_for_public_files(&stderr, "test-kit-typo"),
        "stderr:\n{stderr}"
    );
    assert!(
        warns_for_public_files(&stderr, "missing"),
        "stderr:\n{stderr}"
    );
}

/// A project whose rule pack and `bannedDependencies` rules target:
/// - `src/**/*.test.ts` (excluded by built-in production test patterns);
/// - `test-kit/**` (excluded by `production.ignore`);
/// - `src/override-off.test.ts` (disabled by a per-file `policy-violation: "off"` override);
/// - `.scratch/**/*.test.ts` (hidden folder discovery never opens);
/// - `missing/**`, self-excluded globs, and a zone with no files (always empty).
fn policy_project() -> TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("node_modules")).unwrap();
    write(
        root,
        "package.json",
        r#"{ "name": "repro", "private": true, "type": "module", "scripts": { "test": "node --test" } }"#,
    );
    write(root, "src/app.ts", "console.log(1);\n");
    write(
        root,
        "src/app.test.ts",
        "import \"./app\";\nimport \"../test-kit/helper\";\n",
    );
    write(root, "src/override-off.test.ts", "import \"./app\";\n");
    write(root, "test-kit/helper.ts", "export const h = 1;\n");
    write(root, ".scratch/check.test.ts", "export const c = 1;\n");
    write(
        root,
        "pack.json",
        r#"{
          "version": 1,
          "name": "check",
          "rules": [
            {
              "id": "test-only",
              "kind": "banned-import",
              "specifiers": ["foo"],
              "files": ["src/**/*.test.ts"],
              "message": "Avoid foo in tests.",
              "severity": "error"
            },
            {
              "id": "ignored-only",
              "kind": "banned-import",
              "specifiers": ["foo"],
              "files": ["test-kit/**"],
              "message": "Avoid foo in test-kit.",
              "severity": "error"
            },
            {
              "id": "override-off-only",
              "kind": "banned-import",
              "specifiers": ["foo"],
              "files": ["src/override-off.test.ts"],
              "message": "Disabled by override.",
              "severity": "error"
            },
            {
              "id": "self-excluded",
              "kind": "banned-import",
              "specifiers": ["foo"],
              "files": ["src/**/*.test.ts"],
              "exclude": ["src/**/*.test.ts"],
              "message": "Self-excluded rule.",
              "severity": "error"
            },
            {
              "id": "wrong-zone",
              "kind": "banned-import",
              "specifiers": ["foo"],
              "files": ["src/**/*.test.ts"],
              "zones": ["missing"],
              "message": "Wrong zone rule.",
              "severity": "error"
            },
            {
              "id": "hidden-only",
              "kind": "banned-import",
              "specifiers": ["foo"],
              "files": [".scratch/**/*.test.ts"],
              "message": "Hidden folder rule.",
              "severity": "error"
            },
            {
              "id": "missing-glob",
              "kind": "banned-import",
              "specifiers": ["foo"],
              "files": ["missing/**"],
              "message": "Missing glob rule.",
              "severity": "error"
            }
          ]
        }"#,
    );
    write(
        root,
        ".fallowrc.json",
        r#"{
          "entry": ["src/app.ts"],
          "production": { "ignore": ["test-kit/**"] },
          "rulePacks": ["pack.json"],
          "rules": { "policy-violation": "error" },
          "overrides": [
            {
              "files": ["src/override-off.test.ts"],
              "rules": { "policy-violation": "off" }
            }
          ],
          "boundaries": {
            "zones": [
              { "name": "app", "patterns": ["src/**"] },
              { "name": "missing", "patterns": ["lib/**"] }
            ],
            "rules": [{ "from": "app", "allow": ["app"] }]
          },
          "bannedDependencies": {
            "test-only-dep": {
              "files": ["src/**/*.test.ts"],
              "reason": "Avoid test-only-dep in tests."
            },
            "missing-dep": {
              "files": ["missing/**"],
              "reason": "Avoid missing-dep."
            }
          }
        }"#,
    );
    dir
}

/// Rule-pack and `bannedDependencies` `files` globs that only match files
/// removed by production mode must not warn in `--production`, while selectors
/// that match no analyzable file in any mode still warn (issue #6608).
#[test]
fn production_run_warns_only_for_policy_globs_empty_in_every_mode() {
    let dir = policy_project();

    for extra in [&[][..], &["--production"][..]] {
        let (_, stderr) = zone_run(dir.path(), extra);
        assert!(
            !warns_for_rule(&stderr, "check", "test-only"),
            "extra={extra:?} stderr:\n{stderr}"
        );
        assert!(
            !warns_for_rule(&stderr, "check", "ignored-only"),
            "extra={extra:?} stderr:\n{stderr}"
        );
        assert!(
            warns_for_rule(&stderr, "check", "override-off-only"),
            "extra={extra:?} stderr:\n{stderr}"
        );
        assert!(
            warns_for_rule(&stderr, "check", "self-excluded"),
            "extra={extra:?} stderr:\n{stderr}"
        );
        assert!(
            warns_for_rule(&stderr, "check", "wrong-zone"),
            "extra={extra:?} stderr:\n{stderr}"
        );
        assert!(
            warns_for_rule(&stderr, "check", "hidden-only"),
            "extra={extra:?} stderr:\n{stderr}"
        );
        assert!(
            warns_for_rule(&stderr, "check", "missing-glob"),
            "extra={extra:?} stderr:\n{stderr}"
        );
        assert!(
            !warns_for_banned_dep(&stderr, "test-only-dep"),
            "extra={extra:?} stderr:\n{stderr}"
        );
        assert!(
            warns_for_banned_dep(&stderr, "missing-dep"),
            "extra={extra:?} stderr:\n{stderr}"
        );
    }
}
