use crate::common::{parse_json, run_fallow_raw};
use std::fs;
use tempfile::TempDir;

#[test]
fn migrate_v4_rewrites_include_dupes_and_notes_bare_duplication_overrides() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join(".github/workflows")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{
  "name": "v3-scripts",
  "scripts": {
    "dead-check": "fallow check --include-dupes",
    "dead-code": "fallow dead-code --include-dupes",
    "combined": "fallow --dupes-mode weak --dupes-near --dupes-min-tokens 20 --dupes-min-lines 4 --dupes-no-ignore-symlinks --dupes-ignore-imports"
  }
}
"#,
    )
    .unwrap();
    fs::write(
        root.join(".github/workflows/ci.yml"),
        "\
name: CI
on: push
jobs:
  lint:
    runs-on: ubuntu-latest
    steps:
      - run: fallow check --include-dupes
      - run: fallow dead-code --include-dupes
      - run: fallow --dupes-mode weak --dupes-ignore-imports
",
    )
    .unwrap();

    let write_out = run_fallow_raw(&[
        "migrate",
        "v4",
        "--write",
        "--root",
        root.to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(write_out.code, 0, "stderr: {}", write_out.stderr);
    let report = parse_json(&write_out);
    let notes: Vec<&str> = report["notes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();

    let pkg = fs::read_to_string(root.join("package.json")).unwrap();
    assert!(
        pkg.contains("fallow dead-code --include-duplication"),
        "{pkg}"
    );
    assert!(!pkg.contains("--include-dupes"), "{pkg}");
    assert!(
        notes
            .iter()
            .any(|note| note.contains("require fallow 4.0 or newer")),
        "expected v4 floor note when introducing --include-duplication: {notes:#?}"
    );

    let workflow = fs::read_to_string(root.join(".github/workflows/ci.yml")).unwrap();
    assert_eq!(
        workflow
            .matches("fallow dead-code --include-duplication")
            .count(),
        2,
        "{workflow}"
    );
    assert!(!workflow.contains("--include-dupes"), "{workflow}");

    for expected in [
        "package.json:",
        "duplication.mode",
        "duplication.near: true",
        "duplication.minTokens",
        "duplication.minLines",
        "duplication.ignoreSymlinks: false",
        "duplication.ignoreImports: true",
        ".github/workflows/ci.yml:9:",
    ] {
        assert!(
            notes.iter().any(|note| note.contains(expected)),
            "missing `{expected}` in notes: {notes:#?}"
        );
    }

    // Second preview must be empty after the rewrite.
    let second = run_fallow_raw(&[
        "migrate",
        "v4",
        "--root",
        root.to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(second.code, 0, "stderr: {}", second.stderr);
    let second_report = parse_json(&second);
    assert_eq!(second_report["changes"].as_array().unwrap().len(), 0);
}

#[test]
fn migrate_v4_skips_non_utf8_source_and_workflow_files_without_aborting() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(root.join(".github/workflows")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name": "latin1-repo", "main": "src/index.ts"}"#,
    )
    .unwrap();
    fs::write(
        root.join(".fallowrc.json"),
        r#"{"rules": {"unused-files": "error"}}"#,
    )
    .unwrap();
    let raw_source = b"export const caf\xe9 = 1;\n";
    let raw_workflow = b"name: caf\xe9\non: push\n";
    fs::write(root.join("src/index.ts"), raw_source).unwrap();
    fs::write(root.join(".github/workflows/legacy.yml"), raw_workflow).unwrap();

    let out = run_fallow_raw(&[
        "migrate",
        "v4",
        "--write",
        "--root",
        root.to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    let report = parse_json(&out);
    let notes: Vec<&str> = report["notes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();

    // Config upgraded while both non-UTF-8 files kept their exact raw bytes.
    let upgraded_cfg: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(root.join(".fallowrc.json")).unwrap()).unwrap();
    assert_eq!(upgraded_cfg["rules"]["unused-file"], "error");
    assert!(upgraded_cfg["rules"].get("unused-files").is_none());
    assert_eq!(fs::read(root.join("src/index.ts")).unwrap(), raw_source);
    assert_eq!(
        fs::read(root.join(".github/workflows/legacy.yml")).unwrap(),
        raw_workflow
    );
    assert!(
        notes
            .iter()
            .any(|note| note.contains("src/index.ts") && note.contains("UTF-8")),
        "missing src/index.ts non-UTF-8 note: {notes:#?}"
    );
    assert!(
        notes
            .iter()
            .any(|note| note.contains(".github/workflows/legacy.yml") && note.contains("UTF-8")),
        "missing workflow non-UTF-8 note: {notes:#?}"
    );
}

#[cfg(unix)]
#[test]
fn migrate_v4_rejects_refused_config_symlinks_instead_of_silent_noop() {
    use std::os::unix::fs::symlink;

    let outside = TempDir::new().unwrap();
    fs::write(
        outside.path().join("external.json"),
        r#"{"rules": {"unused-files": "error"}}"#,
    )
    .unwrap();

    for (label, target) in [
        ("outside-root", outside.path().join("external.json")),
        ("dangling", std::path::PathBuf::from("missing-config.json")),
        ("self-loop", std::path::PathBuf::from(".fallowrc.json")),
    ] {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        fs::write(root.join("package.json"), r#"{"name": "symlink-test"}"#).unwrap();
        symlink(&target, root.join(".fallowrc.json")).unwrap();

        let out = run_fallow_raw(&[
            "migrate",
            "v4",
            "--root",
            root.to_str().unwrap(),
            "--format",
            "json",
            "--quiet",
        ]);
        assert_eq!(
            out.code, 2,
            "{label}: expected exit 2, got {} stdout={} stderr={}",
            out.code, out.stdout, out.stderr
        );
    }

    // Valid internal symlink stays supported and updates its target.
    let valid_dir = TempDir::new().unwrap();
    let root = valid_dir.path();
    fs::write(root.join("package.json"), r#"{"name": "valid-link"}"#).unwrap();
    fs::create_dir_all(root.join("config")).unwrap();
    fs::write(
        root.join("config/fallow.json"),
        r#"{"rules": {"unused-files": "error"}}"#,
    )
    .unwrap();
    symlink("config/fallow.json", root.join(".fallowrc.json")).unwrap();

    let out = run_fallow_raw(&[
        "migrate",
        "v4",
        "--write",
        "--root",
        root.to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    let upgraded_link: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(root.join("config/fallow.json")).unwrap())
            .unwrap();
    assert_eq!(upgraded_link["rules"]["unused-file"], "error");
    assert!(upgraded_link["rules"].get("unused-files").is_none());
}

#[test]
fn migrate_v4_gitlab_inherited_command_with_include_dupes_gets_manual_hint() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::write(root.join("package.json"), r#"{"name": "gitlab-inherited"}"#).unwrap();
    fs::write(
        root.join(".gitlab-ci.yml"),
        "\
variables:
  FALLOW_COMMAND: dead-code

.fallow:
  script:
    - fallow

check_dupes:
  extends: .fallow
  variables:
    FALLOW_ARGS: --include-dupes
",
    )
    .unwrap();

    let out = run_fallow_raw(&[
        "migrate",
        "v4",
        "--root",
        root.to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(out.code, 0, "stderr: {}", out.stderr);
    let report = parse_json(&out);
    let notes: Vec<&str> = report["notes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(
        notes
            .iter()
            .any(|note| note.contains("FALLOW_ARGS") && note.contains("--include-duplication")),
        "expected manual hint for inherited GitLab FALLOW_ARGS --include-dupes: {notes:#?}"
    );
}

#[test]
fn health_unupgradable_legacy_baselines_point_to_recovery_instead_of_migrate_v4() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name": "legacy-health", "main": "src/index.ts"}"#,
    )
    .unwrap();
    fs::write(
        root.join("src/index.ts"),
        "export function complex(x: number) { if (x > 1) { if (x > 2) { return 3; } } return x; }\n",
    )
    .unwrap();

    // 1. Legacy v3 count baseline (non-empty finding_counts, no identity_finding_counts).
    let count_path = root.join("health-count.json");
    fs::write(
        &count_path,
        r#"{"kind":"health","finding_counts":{"src/index.ts":{"complexity_high":{"count":1}}}}"#,
    )
    .unwrap();
    let count_out = run_fallow_raw(&[
        "health",
        "--root",
        root.to_str().unwrap(),
        "--baseline",
        count_path.to_str().unwrap(),
        "--quiet",
    ]);
    assert_eq!(count_out.code, 2, "stderr: {}", count_out.stderr);
    assert!(
        count_out.stderr.contains(
            "From the project root, save a v4 identity baseline with `fallow health --save-baseline health-count.json`"
        ),
        "stderr: {}",
        count_out.stderr
    );
    assert!(
        count_out.stderr.contains("remove `--baseline`"),
        "stderr: {}",
        count_out.stderr
    );
    assert!(
        count_out.stderr.contains("--no-baseline"),
        "stderr: {}",
        count_out.stderr
    );
    assert!(
        !count_out.stderr.contains("migrate v4"),
        "stderr should not loop back to migrate v4: {}",
        count_out.stderr
    );

    // 2. Legacy v3 ambiguous identity baseline (missing file_lines_categories: true).
    let ambig_path = root.join("health-ambig.json");
    fs::write(
        &ambig_path,
        r#"{"kind":"health","identity_finding_counts":{"src/index.ts\u0000complex":{"complexity_high":{"count":1}}}}"#,
    )
    .unwrap();
    let ambig_out = run_fallow_raw(&[
        "health",
        "--root",
        root.to_str().unwrap(),
        "--baseline",
        ambig_path.to_str().unwrap(),
        "--quiet",
    ]);
    assert_eq!(ambig_out.code, 2, "stderr: {}", ambig_out.stderr);
    assert!(
        ambig_out
            .stderr
            .contains("--save-baseline health-ambig.json"),
        "stderr: {}",
        ambig_out.stderr
    );
    assert!(
        ambig_out.stderr.contains("--no-baseline"),
        "stderr: {}",
        ambig_out.stderr
    );
    assert!(
        !ambig_out.stderr.contains("migrate v4"),
        "stderr should not loop back to migrate v4: {}",
        ambig_out.stderr
    );
}

#[test]
fn jscpd_import_is_stable_across_migrate_v4_for_zero_threshold_and_ignore_identifiers() {
    let duplicate_ts = "\
export function computeOne(a: number, b: number, c: number) {
  const step1 = a + b;
  const step2 = step1 * c;
  const step3 = step2 - a;
  const step4 = step3 + b * 2;
  const step5 = step4 - c * 3;
  return step5 + step1;
}

export function computeTwo(a: number, b: number, c: number) {
  const step1 = a + b;
  const step2 = step1 * c;
  const step3 = step2 - a;
  const step4 = step3 + b * 2;
  const step5 = step4 - c * 3;
  return step5 + step1;
}
";

    for (label, jscpd_json, expect_zero_gate) in [
        ("ignore-ident-true", r#"{"ignoreIdentifiers": true}"#, false),
        (
            "ignore-ident-consistent",
            r#"{"ignoreIdentifiers": "consistent"}"#,
            false,
        ),
        (
            "ignore-ident-blind",
            r#"{"ignoreIdentifiers": "blind", "ignoreLiterals": true}"#,
            false,
        ),
        (
            "threshold-zero",
            r#"{"threshold": 0, "minTokens": 10, "minLines": 3}"#,
            true,
        ),
        (
            "threshold-zero-and-ident",
            r#"{"threshold": 0, "ignoreIdentifiers": true, "minTokens": 10, "minLines": 3}"#,
            true,
        ),
    ] {
        for use_toml in [false, true] {
            let dir = TempDir::new().unwrap();
            let root = dir.path();
            fs::create_dir_all(root.join("src")).unwrap();
            fs::write(
                root.join("package.json"),
                r#"{"name": "jscpd-stable", "main": "src/dup.ts"}"#,
            )
            .unwrap();
            fs::write(root.join("src/dup.ts"), duplicate_ts).unwrap();
            fs::write(root.join(".jscpd.json"), jscpd_json).unwrap();

            let mut migrate_args = vec!["migrate", "--root", root.to_str().unwrap()];
            if use_toml {
                migrate_args.push("--toml");
            }
            let migrated = run_fallow_raw(&migrate_args);
            assert_eq!(
                migrated.code, 0,
                "{label} toml={use_toml} migrate failed: {}",
                migrated.stderr
            );

            // Immediate follow-up `migrate v4` preview must be an empty no-op.
            let preview = run_fallow_raw(&[
                "migrate",
                "v4",
                "--root",
                root.to_str().unwrap(),
                "--format",
                "json",
                "--quiet",
            ]);
            assert_eq!(
                preview.code, 0,
                "{label} toml={use_toml} migrate v4 failed: {}",
                preview.stderr
            );
            let report = parse_json(&preview);
            assert_eq!(
                report["changes"].as_array().unwrap().len(),
                0,
                "{label} toml={use_toml} expected 0 changes, got: {}",
                preview.stdout
            );

            if expect_zero_gate {
                let dup_before = run_fallow_raw(&[
                    "duplication",
                    "--root",
                    root.to_str().unwrap(),
                    "--format",
                    "json",
                    "--quiet",
                ]);
                assert_eq!(
                    dup_before.code, 1,
                    "{label} toml={use_toml} threshold: 0 must fail on duplicate functions: stdout={} stderr={}",
                    dup_before.stdout, dup_before.stderr
                );
            }
        }
    }
}
