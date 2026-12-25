use crate::common::{CommandOutput, git, parse_json, run_fallow_raw};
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

    // 1. Legacy v3 baselines without function identities. The second one has
    // the field names of an early release.
    let count_path = root.join("health-count.json");
    for content in [
        r#"{"kind":"health","finding_counts":{"src/index.ts":{"complexity_high":{"count":1}}}}"#,
        r#"{"findings":["src/index.ts:complex:1"],"production_coverage_findings":[],"target_keys":[]}"#,
    ] {
        fs::write(&count_path, content).unwrap();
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
    }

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

/// jscpd counts the test files, so the gate that `fallow migrate` writes must
/// count them too.
#[test]
fn jscpd_threshold_still_counts_copies_in_test_files() {
    let lines: Vec<String> = (1..9)
        .map(|n| format!("  total += list[{n}] * rate + {n};"))
        .collect();
    let copied = format!(
        "export function sum(list, rate) {{\n  let total = 0;\n{}\n  return total;\n}}\n",
        lines.join("\n")
    );
    for (ignore, code) in [("[]", 1), (r#"["test/**"]"#, 0)] {
        for format in [&[][..], &["--toml"]] {
            let dir = TempDir::new().unwrap();
            let root = dir.path().to_str().unwrap();
            let jscpd = format!(
                r#"{{"threshold": 5, "minTokens": 50, "minLines": 5, "ignore": {ignore}}}"#
            );
            for (name, text) in [
                (
                    "package.json",
                    r#"{"name": "jscpd-tests", "main": "src/index.js"}"#,
                ),
                ("src/index.js", "console.log(1);\n"),
                ("test/one.js", copied.as_str()),
                ("test/two.js", copied.as_str()),
                (".jscpd.json", jscpd.as_str()),
            ] {
                let path = dir.path().join(name);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, text).unwrap();
            }
            let migrate = ["migrate", "--root", root];
            let preview =
                run_fallow_raw(&[&migrate[..], &["--dry-run", "--format", "json"]].concat());
            assert_eq!(
                parse_json(&preview)["duplication"]["tests"]["ignore"],
                false
            );
            assert!(
                preview.stderr.contains("counts test files"),
                "{}",
                preview.stderr
            );
            let migrated = run_fallow_raw(&[&migrate[..], format].concat());
            assert_eq!(migrated.code, 0, "{format:?}: {}", migrated.stderr);
            let gate = run_fallow_raw(&["duplication", "--root", root, "--quiet"]);
            assert_eq!(gate.code, code, "{ignore} {format:?}: {}", gate.stderr);
        }
    }
}

/// Write a project with `files` and run `migrate v4` with `args` in it.
fn migrate_project(files: &[(&str, &str)], args: &[&str]) -> (TempDir, CommandOutput) {
    let dir = TempDir::new().unwrap();
    for (name, text) in files {
        let path = dir.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let output = migrate_again(&dir, args);
    (dir, output)
}

fn migrate_again(dir: &TempDir, args: &[&str]) -> CommandOutput {
    let mut all = vec!["migrate", "v4", "--quiet", "--root"];
    all.push(dir.path().to_str().unwrap());
    all.extend(args);
    run_fallow_raw(&all)
}

#[test]
fn a_migrated_v3_config_has_no_weakening_signals() {
    for args in [&["--write"][..], &["--write", "--preserve-v3-defaults"][..]] {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(
            root.join("package.json"),
            r#"{"name":"app","main":"src/index.ts"}"#,
        )
        .unwrap();
        fs::write(root.join("src/index.ts"), "export const a = 1;\n").unwrap();
        fs::write(
            root.join(".fallowrc.json"),
            r#"{
  "rules": {
    "unused-exports": "off",
    "unused-files": "warn",
    "boundary-violation": "off",
    "coverage-gaps": "error",
    "security-sink": "error"
  },
  "overrides": [{ "files": ["src/**"], "rules": { "unused-types": "off", "security-sink": "warn" } }],
  "duplicates": { "threshold": 5 },
  "security": { "categories": { "exclude": ["ssrf"] } },
  "audit": { "failOnWeakening": true }
}
"#,
        )
        .unwrap();
        git(root, &["init", "-q", "-b", "main"]);
        git(root, &["add", "."]);
        git(root, &["commit", "-q", "-m", "v3"]);
        let migrated = migrate_again(&dir, args);
        assert_eq!(migrated.code, 0, "{}", migrated.stderr);
        git(root, &["add", "."]);
        git(root, &["commit", "-q", "-m", "v4"]);

        let audit = |root: &std::path::Path| {
            run_fallow_raw(&[
                "audit",
                "--root",
                root.to_str().unwrap(),
                "--base",
                "HEAD~1",
                "--format",
                "json",
                "--quiet",
            ])
        };
        let clean = audit(root);
        assert_eq!(clean.code, 0, "{args:?}: {}", clean.stdout);
        assert!(!clean.stdout.contains("weakened-test"), "{}", clean.stdout);

        // The same gate still fails on a rule that the next commit turns off.
        let config = root.join(".fallowrc.json");
        let text = fs::read_to_string(&config).unwrap();
        let weaker = text.replacen(r#""unused-file": "warn""#, r#""unused-file": "off""#, 1);
        assert_ne!(text, weaker, "{text}");
        fs::write(&config, weaker).unwrap();
        git(root, &["commit", "-q", "-a", "--amend", "-m", "weaker"]);
        let weak = audit(root);
        assert_eq!(weak.code, 1, "{args:?}: {}", weak.stdout);
        assert!(
            weak.stdout.contains("unused-file: warn -> off"),
            "{}",
            weak.stdout
        );
    }
}

#[test]
fn quoted_and_hook_commands_never_report_a_finished_migration() {
    let (_dir, output) = migrate_project(
        &[
            (
                "package.json",
                r#"{"name":"app","lint-staged":{"*.ts":"fallow dupes"}}"#,
            ),
            (
                ".codex/hooks.json",
                r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"fallow check"}]}]}}"#,
            ),
        ],
        &[],
    );
    assert_eq!(output.code, 0, "{}", output.stderr);
    for expected in [
        "fallow duplication",
        ".codex/hooks.json:1: ",
        "`fallow dead-code`",
    ] {
        assert!(output.stdout.contains(expected), "{}", output.stdout);
    }
    assert!(!output.stdout.contains("No v4 migration changes required"));
}

#[test]
fn a_child_keeps_its_v3_mode_after_an_earlier_migration_of_the_parent() {
    let (dir, output) = migrate_project(
        &[
            ("package.json", r#"{"name":"app"}"#),
            (
                "base.json",
                r#"{"duplication":{"mode":"exact","normalization":{"ignoreIdentifiers":true,"ignoreStringValues":true}}}"#,
            ),
            (
                ".fallowrc.json",
                r#"{"extends":"./base.json","duplication":{"mode":"mild"}}"#,
            ),
        ],
        &["--write"],
    );
    assert_eq!(output.code, 0, "{}", output.stderr);
    let text = fs::read_to_string(dir.path().join(".fallowrc.json")).unwrap();
    let config: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(config["duplication"]["mode"], "exact", "{text}");
    for flag in ["ignoreIdentifiers", "ignoreStringValues"] {
        assert_eq!(
            config["duplication"]["normalization"][flag], false,
            "{text}"
        );
    }
}

#[test]
fn extends_preserves_v3_semantic_and_weak_parent_normalization_in_json_and_toml() {
    use fallow_config::{ConfigLoadOptions, DetectionMode, FallowConfig, ResolvedNormalization};

    // 1. JSON and TOML base with only `duplication.mode = "semantic"` + child extending it:
    // v3 semantic defaulted consistentIdentifiers to false; child must load with false.
    for (base_name, base_body, child_body) in [
        (
            "base.json",
            r#"{"duplication":{"mode":"semantic"}}"#,
            r#"{"extends":"./base.json"}"#,
        ),
        (
            "base.toml",
            "[duplication]\nmode = \"semantic\"\n",
            r#"{"extends":"./base.toml"}"#,
        ),
    ] {
        let (dir, output) = migrate_project(
            &[
                ("package.json", r#"{"name":"app"}"#),
                (base_name, base_body),
                (".fallowrc.json", child_body),
            ],
            &["--write"],
        );
        assert_eq!(output.code, 0, "{base_name}: {}", output.stderr);
        let loaded = FallowConfig::load_for_root(
            &dir.path().join(".fallowrc.json"),
            dir.path(),
            ConfigLoadOptions::new(false),
        )
        .unwrap_or_else(|e| panic!("{base_name} child failed to load: {e}"));
        assert_eq!(loaded.duplication.mode, DetectionMode::Loose, "{base_name}");
        let resolved = ResolvedNormalization::resolve(
            loaded.duplication.mode,
            &loaded.duplication.normalization,
        );
        assert!(resolved.ignore_identifiers, "{base_name}");
        assert!(resolved.ignore_string_values, "{base_name}");
        assert!(resolved.ignore_numeric_values, "{base_name}");
        assert!(
            !resolved.consistent_identifiers,
            "{base_name}: v3 semantic defaulted consistentIdentifiers to false"
        );
    }

    // 2. JSON and TOML parent with only `normalization.ignoreStringValues = false` + `weak` child:
    // child must keep ignoreStringValues = false after migration.
    for (base_name, base_body, child_body) in [
        (
            "base.json",
            r#"{"duplication":{"normalization":{"ignoreStringValues":false}}}"#,
            r#"{"extends":"./base.json","duplication":{"mode":"weak"}}"#,
        ),
        (
            "base.toml",
            "[duplication.normalization]\nignoreStringValues = false\n",
            r#"{"extends":"./base.toml","duplication":{"mode":"weak"}}"#,
        ),
    ] {
        let (dir, output) = migrate_project(
            &[
                ("package.json", r#"{"name":"app"}"#),
                (base_name, base_body),
                (".fallowrc.json", child_body),
            ],
            &["--write"],
        );
        assert_eq!(output.code, 0, "{base_name}: {}", output.stderr);
        let loaded = FallowConfig::load_for_root(
            &dir.path().join(".fallowrc.json"),
            dir.path(),
            ConfigLoadOptions::new(false),
        )
        .unwrap_or_else(|e| panic!("{base_name} weak child failed to load: {e}"));
        assert_eq!(loaded.duplication.mode, DetectionMode::Exact, "{base_name}");
        let resolved = ResolvedNormalization::resolve(
            loaded.duplication.mode,
            &loaded.duplication.normalization,
        );
        assert!(
            !resolved.ignore_string_values,
            "{base_name}: parent ignoreStringValues = false must be preserved for weak child"
        );
    }
}

#[test]
fn extends_preserves_parent_normalization_for_mild_and_semantic_children() {
    use fallow_config::{ConfigLoadOptions, FallowConfig, ResolvedNormalization};

    // 3. Parent with `mode = "mild"` + `normalization.ignoreIdentifiers = true` + extending child:
    // v3 defaulted consistentIdentifiers to false for all modes; child must load with false.
    {
        let (dir, output) = migrate_project(
            &[
                ("package.json", r#"{"name":"app"}"#),
                (
                    "base.json",
                    r#"{"duplication":{"mode":"mild","normalization":{"ignoreIdentifiers":true}}}"#,
                ),
                (".fallowrc.json", r#"{"extends":"./base.json"}"#),
            ],
            &["--write"],
        );
        assert_eq!(output.code, 0, "{}", output.stderr);
        let loaded = FallowConfig::load_for_root(
            &dir.path().join(".fallowrc.json"),
            dir.path(),
            ConfigLoadOptions::new(false),
        )
        .expect("mild+ignoreIdentifiers child should load");
        let resolved = ResolvedNormalization::resolve(
            loaded.duplication.mode,
            &loaded.duplication.normalization,
        );
        assert!(resolved.ignore_identifiers);
        assert!(
            !resolved.consistent_identifiers,
            "v3 defaulted consistentIdentifiers to false for all modes"
        );
    }

    // 4. Parent with ONLY `normalization.ignoreNumericValues = true` + `mild` child:
    // child must keep ignoreNumericValues = true.
    {
        let (dir, output) = migrate_project(
            &[
                ("package.json", r#"{"name":"app"}"#),
                (
                    "base.json",
                    r#"{"duplication":{"normalization":{"ignoreNumericValues":true}}}"#,
                ),
                (
                    ".fallowrc.json",
                    r#"{"extends":"./base.json","duplication":{"mode":"mild"}}"#,
                ),
            ],
            &["--write"],
        );
        assert_eq!(output.code, 0, "{}", output.stderr);
        let loaded = FallowConfig::load_for_root(
            &dir.path().join(".fallowrc.json"),
            dir.path(),
            ConfigLoadOptions::new(false),
        )
        .expect("ignoreNumericValues+mild child should load");
        let resolved = ResolvedNormalization::resolve(
            loaded.duplication.mode,
            &loaded.duplication.normalization,
        );
        assert!(
            resolved.ignore_numeric_values,
            "parent ignoreNumericValues = true must be preserved for mild child"
        );
    }

    // 5. Parent with explicit `consistentIdentifiers = true` + `semantic` child:
    // child must keep consistentIdentifiers = true.
    {
        let (dir, output) = migrate_project(
            &[
                ("package.json", r#"{"name":"app"}"#),
                (
                    "base.json",
                    r#"{"duplication":{"normalization":{"consistentIdentifiers":true}}}"#,
                ),
                (
                    ".fallowrc.json",
                    r#"{"extends":"./base.json","duplication":{"mode":"semantic"}}"#,
                ),
            ],
            &["--write"],
        );
        assert_eq!(output.code, 0, "{}", output.stderr);
        let loaded = FallowConfig::load_for_root(
            &dir.path().join(".fallowrc.json"),
            dir.path(),
            ConfigLoadOptions::new(false),
        )
        .expect("consistentIdentifiers+semantic child should load");
        let resolved = ResolvedNormalization::resolve(
            loaded.duplication.mode,
            &loaded.duplication.normalization,
        );
        assert!(
            resolved.consistent_identifiers,
            "parent consistentIdentifiers = true must be preserved for semantic child"
        );
    }
}

#[test]
fn extends_preserves_parent_normalization_across_multi_level_and_sibling_chains() {
    use fallow_config::{ConfigLoadOptions, FallowConfig, ResolvedNormalization};

    // 6. Unchanged parent with `mode = "exact"` + `normalization.ignoreNumericValues = true` + `mild` child:
    // child must keep ignoreNumericValues = true after migration + reload.
    {
        let (dir, output) = migrate_project(
            &[
                ("package.json", r#"{"name":"app"}"#),
                (
                    "base.json",
                    r#"{"duplication":{"mode":"exact","normalization":{"ignoreNumericValues":true}}}"#,
                ),
                (
                    ".fallowrc.json",
                    r#"{"extends":"./base.json","duplication":{"mode":"mild"}}"#,
                ),
            ],
            &["--write"],
        );
        assert_eq!(output.code, 0, "{}", output.stderr);
        let loaded = FallowConfig::load_for_root(
            &dir.path().join(".fallowrc.json"),
            dir.path(),
            ConfigLoadOptions::new(false),
        )
        .expect("exact+ignoreNumericValues parent with mild child should load");
        let resolved = ResolvedNormalization::resolve(
            loaded.duplication.mode,
            &loaded.duplication.normalization,
        );
        assert!(
            resolved.ignore_numeric_values,
            "unchanged parent exact+ignoreNumericValues=true must survive mild child migration"
        );
    }

    // 7. 3-level chain: base with only `normalization.ignoreNumericValues = true`,
    // intermediate with `mode = "mild"`, leaf with `mode = "exact"`:
    // intermediate reload must preserve ignoreNumericValues = true.
    {
        let (dir, output) = migrate_project(
            &[
                ("package.json", r#"{"name":"app"}"#),
                (
                    "base.json",
                    r#"{"duplication":{"normalization":{"ignoreNumericValues":true}}}"#,
                ),
                (
                    "mid.json",
                    r#"{"extends":"./base.json","duplication":{"mode":"mild"}}"#,
                ),
                (
                    ".fallowrc.json",
                    r#"{"extends":"./mid.json","duplication":{"mode":"exact"}}"#,
                ),
            ],
            &["--write"],
        );
        assert_eq!(output.code, 0, "{}", output.stderr);
        let loaded_mid = FallowConfig::load_for_root(
            &dir.path().join("mid.json"),
            dir.path(),
            ConfigLoadOptions::new(false),
        )
        .expect("mid.json in 3-level chain should load");
        let resolved = ResolvedNormalization::resolve(
            loaded_mid.duplication.mode,
            &loaded_mid.duplication.normalization,
        );
        assert!(
            resolved.ignore_numeric_values,
            "leaf mode must not cause intermediate mild config to drop base ignoreNumericValues=true"
        );
    }
}

#[test]
fn extends_preserves_parent_normalization_across_sibling_extends_branch() {
    use fallow_config::{ConfigLoadOptions, FallowConfig, ResolvedNormalization};

    // 8. Sibling branch in extends array: leaf extends `["loose.json", "mid.json"]`,
    // `mid.json` extends `base.json` (only `ignoreNumericValues = true`) and sets `mode = "mild"`:
    // sibling `loose.json` must not cause `mid.json` to lose `ignoreNumericValues = true`.
    let (dir, output) = migrate_project(
        &[
            ("package.json", r#"{"name":"app"}"#),
            (
                "base.json",
                r#"{"duplication":{"normalization":{"ignoreNumericValues":true}}}"#,
            ),
            ("loose.json", r#"{"duplication":{"mode":"loose"}}"#),
            (
                "mid.json",
                r#"{"extends":"./base.json","duplication":{"mode":"mild"}}"#,
            ),
            (
                ".fallowrc.json",
                r#"{"extends":["./loose.json","./mid.json"]}"#,
            ),
        ],
        &["--write"],
    );
    assert_eq!(output.code, 0, "{}", output.stderr);
    let loaded_mid = FallowConfig::load_for_root(
        &dir.path().join("mid.json"),
        dir.path(),
        ConfigLoadOptions::new(false),
    )
    .expect("mid.json with loose.json sibling should load");
    let resolved = ResolvedNormalization::resolve(
        loaded_mid.duplication.mode,
        &loaded_mid.duplication.normalization,
    );
    assert!(
        resolved.ignore_numeric_values,
        "sibling loose.json must not cause mid.json to drop base ignoreNumericValues=true"
    );
}

#[test]
fn a_truncated_baseline_names_its_key_and_file() {
    for (key, name) in [
        ("deadCode", "deadCode"),
        ("dead_code", "deadCode"),
        ("health", "health"),
        ("dupes", "duplication"),
    ] {
        let config = format!(r#"{{"baselines":{{"{key}":"saved/old.json"}}}}"#);
        let (_dir, output) = migrate_project(
            &[
                ("package.json", r#"{"name":"app"}"#),
                (".fallowrc.json", &config),
                ("saved/old.json", "{"),
            ],
            &[],
        );
        assert_eq!(output.code, 2, "{}", output.stdout);
        let expected = format!("baselines.{name}: The file is not valid JSON");
        assert!(output.stderr.contains(&expected), "{}", output.stderr);
        assert!(output.stderr.contains("--save-baseline saved/old.json"));
        assert!(!output.stderr.contains("migrate v4"), "{}", output.stderr);
    }
}

#[test]
fn a_required_step_is_the_last_part_of_the_report() {
    let files = [
        ("package.json", r#"{"name":"app"}"#),
        (".fallowrc.json", r#"{"baselines":{"health":"old.json"}}"#),
        ("old.json", r#"{"findings":["src/a.ts:run"]}"#),
    ];
    let (_dir, output) = migrate_project(&files, &[]);
    assert_eq!(output.code, 0, "{}", output.stderr);
    let (_, steps) = output
        .stdout
        .split_once("\nRequired steps after the migration:\n")
        .unwrap_or_else(|| panic!("{}", output.stdout));
    assert!(steps.contains("fallow health --save-baseline old.json"));
    assert!(!steps.contains("Note: "), "{steps}");

    let (_dir, output) = migrate_project(&files, &["--format", "json"]);
    let notes = parse_json(&output)["notes"].clone();
    let last = notes.as_array().unwrap().last().unwrap().clone();
    assert!(last.as_str().unwrap().contains("--save-baseline old.json"));
}

#[test]
fn an_empty_toml_config_takes_the_v3_defaults() {
    let (dir, output) = migrate_project(
        &[("package.json", r#"{"name":"app"}"#), ("fallow.toml", "")],
        &["--preserve-v3-defaults", "--write"],
    );
    assert_eq!(output.code, 0, "{}", output.stderr);
    let text = fs::read_to_string(dir.path().join("fallow.toml")).unwrap();
    assert!(text.contains("unresolved-import = \"error\""), "{text}");
}

#[test]
fn managed_agent_files_get_one_note_and_no_edit() {
    let (dir, _) = migrate_project(&[("package.json", r#"{"name":"app"}"#)], &[]);
    let root = dir.path();
    let install = run_fallow_raw(&[
        "setup",
        "agent",
        "install",
        "--harness",
        "claude",
        "--root",
        root.to_str().unwrap(),
        "--quiet",
    ]);
    assert_eq!(install.code, 0, "{}", install.stderr);
    let guide = fs::read_to_string(root.join("AGENTS.md")).unwrap();
    let output = migrate_again(&dir, &["--format", "json", "--write"]);
    assert_eq!(output.code, 0, "{}", output.stderr);
    let report = parse_json(&output);
    let notes: Vec<&str> = report["notes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(serde_json::Value::as_str)
        .filter(|note| {
            ["AGENTS.md", "CLAUDE.md", ".agents/", ".claude/"]
                .iter()
                .any(|file| note.starts_with(file))
        })
        .collect();
    assert!(notes.len() <= 1, "{notes:#?}");
    assert!(
        notes
            .iter()
            .all(|note| note.contains("fallow setup agent install")),
        "{notes:#?}"
    );
    assert_eq!(fs::read_to_string(root.join("AGENTS.md")).unwrap(), guide);
}

/// A script that reads the v3 report can pass without a check, so each run
/// must tell the user, also when the migration has nothing to change.
#[test]
fn each_migration_run_has_one_note_about_scripts_that_read_the_report() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let path = root.to_str().unwrap();
    fs::write(root.join("package.json"), r#"{"name":"app"}"#).unwrap();
    fs::write(
        root.join(".fallowrc.json"),
        r#"{"rules":{"unused-files":"error"}}"#,
    )
    .unwrap();
    let note = "Scripts that read the JSON report or a baseline file must use the v4 fields.";
    for (options, sentence) in [
        (&[][..], "Preview only."),
        (&["--write"], "Applied the v4 migration."),
        (&["--write"], "No v4 migration changes required."),
    ] {
        let run =
            run_fallow_raw(&[&["migrate", "v4", "--root", path, "--quiet"], options].concat());
        assert_eq!(run.code, 0, "{} {}", run.stdout, run.stderr);
        let (_, after) = run.stdout.split_once(sentence).unwrap();
        assert_eq!(after.matches(note).count(), 1, "{}", run.stdout);
        assert_eq!(run.stdout.matches(note).count(), 1, "{}", run.stdout);
    }
    let json = run_fallow_raw(&[
        "migrate", "v4", "--root", path, "--format", "json", "--quiet",
    ]);
    assert_eq!(json.code, 0, "{} {}", json.stdout, json.stderr);
    let notes = parse_json(&json)["notes"].as_array().unwrap().clone();
    let count = notes
        .iter()
        .filter(|n| n.as_str().unwrap().starts_with(note))
        .count();
    assert_eq!(count, 1, "{notes:?}");
}
