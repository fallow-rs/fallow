#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use crate::common::{parse_json, run_fallow_raw};
use std::fs;

/// Create a temp dir with a knip config for migration testing.
fn migrate_temp_dir(suffix: &str, config_name: &str, config_content: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "fallow-migrate-test-{}-{}",
        std::process::id(),
        suffix
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name": "migrate-test", "main": "src/index.ts"}"#,
    )
    .unwrap();
    fs::write(dir.join(config_name), config_content).unwrap();
    dir
}

fn cleanup(dir: &std::path::Path) {
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn migrate_dry_run_outputs_config() {
    let dir = migrate_temp_dir(
        "dryrun",
        "knip.json",
        r#"{"entry": ["src/index.ts"], "ignore": ["dist/**"], "rules":{"files":"warn"}}"#,
    );
    let output = run_fallow_raw(&[
        "migrate",
        "--dry-run",
        "--root",
        dir.to_str().unwrap(),
        "--quiet",
    ]);
    assert_eq!(
        output.code, 0,
        "migrate --dry-run should exit 0, stderr: {}",
        output.stderr
    );
    assert!(
        output.stdout.contains("entry") || output.stdout.contains("$schema"),
        "dry-run should output the migrated config"
    );
    assert!(
        output.stdout.contains("\"unused-file\""),
        "{}",
        output.stdout
    );
    assert!(!output.stdout.contains("\"unused-files\""));
    cleanup(&dir);
}

#[test]
fn migrate_dry_run_toml_output() {
    let dir = migrate_temp_dir("toml", "knip.json", r#"{"entry": ["src/index.ts"]}"#);
    let output = run_fallow_raw(&[
        "migrate",
        "--dry-run",
        "--toml",
        "--root",
        dir.to_str().unwrap(),
        "--quiet",
    ]);
    assert_eq!(output.code, 0, "migrate --dry-run --toml should exit 0");
    assert!(
        output.stdout.contains('='),
        "TOML output should use = syntax"
    );
    cleanup(&dir);
}

#[test]
fn migrate_writes_fallowrc_json_when_source_is_knip_json() {
    let dir = migrate_temp_dir("out-json", "knip.json", r#"{"entry": ["src/index.ts"]}"#);
    let output = run_fallow_raw(&["migrate", "--root", dir.to_str().unwrap(), "--quiet"]);
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    assert!(
        dir.join(".fallowrc.json").exists(),
        ".fallowrc.json should be written for knip.json source"
    );
    assert!(
        !dir.join(".fallowrc.jsonc").exists(),
        ".fallowrc.jsonc should NOT be written for knip.json source"
    );
    cleanup(&dir);
}

/// Issue #1794: with a local `node_modules/fallow/schema.json` present,
/// `fallow migrate` writes the local schema path instead of the remote URL,
/// and the migrated config still loads through the real config loader.
#[test]
fn migrate_schema_prefers_local_when_node_modules_fallow_present() {
    let dir = migrate_temp_dir(
        "schema-local",
        "knip.json",
        r#"{"entry": ["src/index.ts"]}"#,
    );
    fs::create_dir_all(dir.join("node_modules/fallow")).unwrap();
    fs::write(dir.join("node_modules/fallow/schema.json"), "{}").unwrap();

    let output = run_fallow_raw(&["migrate", "--root", dir.to_str().unwrap(), "--quiet"]);
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);

    let config_path = dir.join(".fallowrc.json");
    let content = fs::read_to_string(&config_path).unwrap();
    assert!(
        content.contains("\"$schema\": \"./node_modules/fallow/schema.json\""),
        "expected local schema path with node_modules/fallow present, got: {content}"
    );
    assert!(!content.contains("raw.githubusercontent.com"));

    fallow_config::FallowConfig::load(&config_path)
        .unwrap_or_else(|e| panic!("migrated output with local schema must load: {e:?}"));
    cleanup(&dir);
}

#[test]
fn migrate_auto_writes_fallowrc_jsonc_when_source_is_knip_jsonc() {
    let dir = migrate_temp_dir(
        "out-jsonc-auto",
        "knip.jsonc",
        "{\n  // header comment\n  \"entry\": [\"src/index.ts\"]\n}\n",
    );
    let output = run_fallow_raw(&["migrate", "--root", dir.to_str().unwrap(), "--quiet"]);
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    assert!(
        dir.join(".fallowrc.jsonc").exists(),
        ".fallowrc.jsonc should be written when source is knip.jsonc"
    );
    assert!(
        !dir.join(".fallowrc.json").exists(),
        ".fallowrc.json should NOT be written when source is knip.jsonc"
    );
    cleanup(&dir);
}

#[test]
fn migrate_explicit_jsonc_flag_overrides_json_source() {
    let dir = migrate_temp_dir(
        "out-jsonc-flag",
        "knip.json",
        r#"{"entry": ["src/index.ts"]}"#,
    );
    let output = run_fallow_raw(&[
        "migrate",
        "--jsonc",
        "--root",
        dir.to_str().unwrap(),
        "--quiet",
    ]);
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    assert!(
        dir.join(".fallowrc.jsonc").exists(),
        "--jsonc must force .fallowrc.jsonc even when source is knip.json"
    );
    assert!(!dir.join(".fallowrc.json").exists());
    cleanup(&dir);
}

#[test]
fn migrate_jsonc_and_toml_are_mutually_exclusive() {
    let dir = migrate_temp_dir("exclusive", "knip.json", r#"{"entry": ["src/index.ts"]}"#);
    let output = run_fallow_raw(&[
        "migrate",
        "--jsonc",
        "--toml",
        "--dry-run",
        "--root",
        dir.to_str().unwrap(),
        "--quiet",
    ]);
    assert_ne!(
        output.code, 0,
        "clap should reject --jsonc and --toml together"
    );
    assert!(
        output.stderr.contains("cannot be used with") || output.stderr.contains("conflicts"),
        "expected clap conflict error, got stderr: {}",
        output.stderr
    );
    cleanup(&dir);
}

#[test]
fn migrate_existing_fallowrc_jsonc_blocks_run() {
    let dir = migrate_temp_dir(
        "blocked-jsonc",
        "knip.json",
        r#"{"entry": ["src/index.ts"]}"#,
    );
    fs::write(dir.join(".fallowrc.jsonc"), "{}").unwrap();
    let output = run_fallow_raw(&["migrate", "--root", dir.to_str().unwrap(), "--quiet"]);
    assert_eq!(
        output.code, 2,
        "migrate should refuse to overwrite existing .fallowrc.jsonc"
    );
    assert!(
        output.stderr.contains(".fallowrc.jsonc already exists"),
        "stderr should mention the blocking file, got: {}",
        output.stderr
    );
    cleanup(&dir);
}

#[test]
fn migrate_typescript_knip_config_only_reports_conversion_hint() {
    for name in ["knip.ts", "knip.config.ts"] {
        let suffix = format!("ts-only-{}", name.replace('.', "-"));
        let dir = migrate_temp_dir(
            &suffix,
            name,
            "export default { entry: ['src/index.ts'] };\n",
        );
        let output = run_fallow_raw(&[
            "migrate",
            "--dry-run",
            "--root",
            dir.to_str().unwrap(),
            "--quiet",
        ]);
        assert_eq!(output.code, 2, "stderr: {}", output.stderr);
        assert!(
            output.stderr.contains(name),
            "stderr must name {name}, got: {}",
            output.stderr
        );
        assert!(
            output.stderr.contains("Convert to knip.json first"),
            "stderr must contain the conversion hint, got: {}",
            output.stderr
        );
        assert!(
            output.stdout.trim().is_empty(),
            "dry-run must print no config, got: {}",
            output.stdout
        );
        cleanup(&dir);
    }
}

/// Build a fixture where a plugin-owned entry imports one source file while a
/// second source file is unused and ignored only at reporting time.
fn graph_preserving_fixture(suffix: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "fallow-migrate-roundtrip-{}-{}",
        std::process::id(),
        suffix
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    fs::write(
        dir.join("package.json"),
        r#"{"name": "graph-preserving-fixture", "devDependencies": {"vitest": "latest"}}"#,
    )
    .unwrap();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("vitest.config.ts"),
        "import './src/feature';\nexport default {};\n",
    )
    .unwrap();
    fs::write(dir.join("src/feature.ts"), "export const feature = true;\n").unwrap();
    fs::write(dir.join("src/hidden.ts"), "export const hidden = true;\n").unwrap();

    dir
}

#[test]
fn migrate_knip_ignore_suppresses_findings_without_removing_files() {
    let dir = graph_preserving_fixture("ignore-findings");
    fs::write(
        dir.join("knip.json"),
        r#"{"ignore": ["vitest.config.ts", "src/hidden.ts"]}"#,
    )
    .unwrap();

    fs::write(
        dir.join(".fallowrc.json"),
        r#"{"ignorePatterns":["vitest.config.ts","src/hidden.ts"]}"#,
    )
    .unwrap();
    let legacy = run_fallow_raw(&[
        "dead-code",
        "--format",
        "json",
        "--root",
        dir.to_str().unwrap(),
        "--quiet",
    ]);
    let legacy_findings = crate::common::parse_analysis(&legacy);
    assert!(
        legacy_findings["unused_files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|finding| finding["path"] == "src/feature.ts"),
        "fixture must reproduce the old graph-removing migration"
    );
    fs::remove_file(dir.join(".fallowrc.json")).unwrap();

    let migrate = run_fallow_raw(&["migrate", "--root", dir.to_str().unwrap(), "--quiet"]);
    assert_eq!(
        migrate.code, 0,
        "migrate should exit 0, stderr: {}",
        migrate.stderr
    );
    assert!(
        dir.join(".fallowrc.json").exists(),
        ".fallowrc.json should be written"
    );
    let migrated = fs::read_to_string(dir.join(".fallowrc.json")).unwrap();
    assert!(migrated.contains("\"ignoreFindings\""));
    assert!(!migrated.contains("\"ignorePatterns\""));

    let list = run_fallow_raw(&[
        "list",
        "--files",
        "--format",
        "json",
        "--root",
        dir.to_str().unwrap(),
        "--quiet",
    ]);
    assert_eq!(
        list.code, 0,
        "list --files should exit 0, stderr: {}",
        list.stderr
    );

    let body = crate::common::parse_analysis(&list);
    let files: Vec<String> = body
        .get("files")
        .and_then(|v| v.as_array())
        .expect("list --files JSON should carry a files array")
        .iter()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();

    let normalized: Vec<String> = files.iter().map(|f| f.replace('\\', "/")).collect();
    assert!(
        normalized.iter().any(|path| path == "src/hidden.ts"),
        "ignored findings must not remove their source file from discovery: {normalized:?}"
    );
    assert!(
        normalized.iter().any(|path| path == "vitest.config.ts"),
        "an ignored entry must stay discovered so its imports remain reachable: {normalized:?}"
    );

    let dead_code = run_fallow_raw(&[
        "dead-code",
        "--format",
        "json",
        "--root",
        dir.to_str().unwrap(),
        "--quiet",
    ]);
    let findings = crate::common::parse_analysis(&dead_code);
    let unused_files = findings["unused_files"].as_array().unwrap();
    assert!(
        unused_files
            .iter()
            .all(|finding| finding["path"] != "src/hidden.ts"),
        "ignored source finding leaked into dead-code output: {unused_files:?}"
    );
    assert!(
        unused_files
            .iter()
            .all(|finding| finding["path"] != "src/feature.ts"),
        "the imported source should remain reachable through the plugin entry: {unused_files:?}"
    );

    cleanup(&dir);
}

#[test]
fn migrate_knip_ignore_warns_for_invalid_entries_without_dropping_valid_patterns() {
    let dir = migrate_temp_dir(
        "ignore-warning",
        "knip.json",
        r#"{"ignore": ["src/**", 7, null, "!src/keep.ts"]}"#,
    );
    let output = run_fallow_raw(&["migrate", "--dry-run", "--root", dir.to_str().unwrap()]);

    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    assert!(output.stdout.contains("\"ignoreFindings\""));
    assert!(output.stdout.contains("\"!src/keep.ts\""));
    assert!(!output.stdout.contains("\"ignorePatterns\""));
    assert!(output.stderr.contains("Warnings (2):"));
    assert!(output.stderr.contains("ignore[1]"));
    assert!(output.stderr.contains("ignore[2]"));

    cleanup(&dir);
}

/// Marker phrase of the note that states how knip's `ignore` scope differs
/// from fallow's `ignoreFindings`.
const IGNORE_SCOPE_NOTE_MARKER: &str =
    "knip's ignore also suppresses dependency and manifest issues";

#[test]
fn migrate_knip_states_ignore_scope_difference_once_even_without_ignore() {
    let dir = migrate_temp_dir(
        "ignore-scope-note",
        "knip.json",
        r#"{"entry": ["src/index.ts"]}"#,
    );
    let output = run_fallow_raw(&["migrate", "--dry-run", "--root", dir.to_str().unwrap()]);

    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    assert!(
        !output.stdout.contains("ignoreFindings"),
        "the note must not change the generated config: {}",
        output.stdout
    );
    assert_eq!(
        output.stderr.matches(IGNORE_SCOPE_NOTE_MARKER).count(),
        1,
        "expected exactly one ignore-scope note, got stderr: {}",
        output.stderr
    );

    cleanup(&dir);
}

#[test]
fn migrate_without_knip_omits_ignore_scope_note() {
    let dir = migrate_temp_dir(
        "ignore-scope-note-jscpd",
        ".jscpd.json",
        r#"{"minTokens": 100}"#,
    );
    let output = run_fallow_raw(&["migrate", "--dry-run", "--root", dir.to_str().unwrap()]);

    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    assert!(
        !output.stderr.contains(IGNORE_SCOPE_NOTE_MARKER),
        "a jscpd-only migration should not mention knip's ignore: {}",
        output.stderr
    );

    cleanup(&dir);
}

/// Project with one unused `devDependencies` entry and a knip config.
fn unused_dev_dependency_fixture(suffix: &str, knip_config: &str) -> std::path::PathBuf {
    let dir = migrate_temp_dir(suffix, "knip.json", knip_config);
    fs::write(
        dir.join("package.json"),
        r#"{"name": "probe", "private": true, "devDependencies": {"left-pad": "1.3.0"}}"#,
    )
    .unwrap();
    fs::write(dir.join("index.ts"), "").unwrap();
    dir
}

/// Marker phrase of the note that names the rules that the migration sets to
/// `error`.
const SEVERITY_NOTE_MARKER: &str = "the migrated config sets these rules to `error`";

/// Run `migrate`, then the dependency gate on the migrated project.
fn migrate_then_check_unused_deps(dir: &std::path::Path) -> (String, crate::common::CommandOutput) {
    let root = dir.to_str().unwrap();
    let migrate = run_fallow_raw(&["migrate", "--root", root]);
    assert_eq!(migrate.code, 0, "stderr: {}", migrate.stderr);
    let check = run_fallow_raw(&["dead-code", "--unused-deps", "--root", root]);
    (migrate.stderr, check)
}

#[test]
fn migrate_knip_include_dependencies_still_fails_on_unused_dev_dependency() {
    let dir =
        unused_dev_dependency_fixture("gate-include", r#"{"include": ["files", "dependencies"]}"#);
    let (_, check) = migrate_then_check_unused_deps(&dir);

    assert_eq!(
        check.code, 1,
        "knip fails on the unused devDependency, so the migrated gate must too: {}",
        check.stdout
    );
    assert!(check.stdout.contains("left-pad"), "{}", check.stdout);

    cleanup(&dir);
}

#[test]
fn migrate_knip_without_rules_still_fails_on_unused_dev_dependency() {
    let dir = unused_dev_dependency_fixture("gate-defaults", r#"{"entry": ["index.ts"]}"#);
    let (migrate_stderr, check) = migrate_then_check_unused_deps(&dir);

    assert_eq!(
        check.code, 1,
        "knip fails on the unused devDependency, so the migrated gate must too: {}",
        check.stdout
    );
    assert_eq!(
        migrate_stderr.matches(SEVERITY_NOTE_MARKER).count(),
        1,
        "expected exactly one severity note, got stderr: {migrate_stderr}"
    );
    assert!(
        migrate_stderr.contains("unused-dev-dependencies"),
        "the note must name the rules: {migrate_stderr}"
    );

    cleanup(&dir);
}

#[test]
fn migrate_without_knip_omits_severity_note() {
    let dir = migrate_temp_dir(
        "severity-note-jscpd",
        ".jscpd.json",
        r#"{"minTokens": 100}"#,
    );
    let output = run_fallow_raw(&["migrate", "--dry-run", "--root", dir.to_str().unwrap()]);

    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    assert!(
        !output.stderr.contains(SEVERITY_NOTE_MARKER),
        "a jscpd-only migration sets no rule severity: {}",
        output.stderr
    );

    cleanup(&dir);
}

/// Monorepo fixture whose per-workspace knip settings decide the findings.
fn workspace_settings_fixture(suffix: &str) -> std::path::PathBuf {
    let dir = migrate_temp_dir(
        suffix,
        "knip.json",
        r#"{
            "workspaces": {
                "apps/server": {
                    "entry": ["src/bin.ts!"],
                    "ignoreIssues": {"src/ops/*.ts": ["exports"]}
                },
                "packages/*": {"ignore": ["src/generated/**"]}
            }
        }"#,
    );
    fs::write(
        dir.join("package.json"),
        r#"{"name": "migrate-workspaces", "private": true, "workspaces": ["apps/*", "packages/*"]}"#,
    )
    .unwrap();
    let files = [
        ("apps/server/package.json", r#"{"name": "server"}"#),
        (
            "apps/server/src/bin.ts",
            "import { start } from './start';\nimport { query } from './ops/queries';\nstart(query);\n",
        ),
        (
            "apps/server/src/start.ts",
            "export const start = (value: number) => value;\nexport const unusedStart = 2;\n",
        ),
        ("apps/server/src/orphan.ts", "export const orphan = 1;\n"),
        (
            "apps/server/src/ops/queries.ts",
            "export const query = 1;\nexport const unusedQuery = 2;\n",
        ),
        (
            "packages/lib/package.json",
            r#"{"name": "lib", "main": "src/index.ts"}"#,
        ),
        ("packages/lib/src/index.ts", "export const lib = 1;\n"),
        (
            "packages/lib/src/generated/api.ts",
            "export const api = 1;\n",
        ),
    ];
    for (rel, content) in files {
        let path = dir.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
    }
    dir
}

#[test]
fn migrate_knip_workspace_settings_keep_their_effect_after_migration() {
    let dir = workspace_settings_fixture("workspace-settings");

    let migrate = run_fallow_raw(&["migrate", "--root", dir.to_str().unwrap(), "--quiet"]);
    assert_eq!(migrate.code, 0, "stderr: {}", migrate.stderr);
    let migrated = fs::read_to_string(dir.join(".fallowrc.json")).unwrap();
    assert!(
        migrated.contains("\"apps/server/src/bin.ts\""),
        "{migrated}"
    );
    assert!(
        migrated.contains("\"packages/*/src/generated/**\""),
        "{migrated}"
    );
    assert!(
        migrated.contains("\"apps/server/src/ops/*.ts\""),
        "{migrated}"
    );

    let check = run_fallow_raw(&[
        "dead-code",
        "--format",
        "json",
        "--root",
        dir.to_str().unwrap(),
        "--quiet",
        "--no-cache",
    ]);
    let findings = crate::common::parse_analysis(&check);
    let unused_files: Vec<String> = findings["unused_files"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|finding| finding["path"].as_str())
        .map(|path| path.replace('\\', "/"))
        .collect();
    assert_eq!(
        unused_files,
        ["apps/server/src/orphan.ts"],
        "the migrated workspace entry and ignore must keep their effect"
    );
    let unused_exports: Vec<String> = findings["unused_exports"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|finding| finding["export_name"].as_str())
        .map(str::to_owned)
        .collect();
    assert!(
        unused_exports.contains(&"unusedStart".to_string()),
        "an export outside the ignoreIssues glob must stay reported: {unused_exports:?}"
    );
    assert!(
        !unused_exports.contains(&"unusedQuery".to_string()),
        "the migrated ignoreIssues glob must hide this export: {unused_exports:?}"
    );

    cleanup(&dir);
}

#[test]
fn migrate_no_config_exits_2() {
    let dir = std::env::temp_dir().join(format!("fallow-migrate-noconfig-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("package.json"), r#"{"name": "no-config"}"#).unwrap();

    let output = run_fallow_raw(&[
        "migrate",
        "--dry-run",
        "--root",
        dir.to_str().unwrap(),
        "--quiet",
    ]);
    assert_eq!(
        output.code, 2,
        "migrate with no source config should exit 2"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// Fixture for entry-glob conformance: a Next.js-shaped tree where the knip
/// `entry` globs select a known subset and the rest must stay out of scope.
fn entry_glob_fixture(suffix: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "fallow-migrate-roundtrip-{}-{}",
        std::process::id(),
        suffix
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    fs::write(
        dir.join("package.json"),
        r#"{"name": "roundtrip-fixture", "main": "app/page.tsx"}"#,
    )
    .unwrap();

    let matched = [
        "app/layout.tsx",
        "app/page.tsx",
        "app/api/route.ts",
        "components/button.tsx",
        "components/card.tsx",
        "lib/utils.ts",
        "lib/db.ts",
        // Matches `lib/**/*.ts` like any other file there; knip selects it too.
        "lib/db.test.ts",
        "pages/_app.tsx",
        "pages/api/hello.ts",
    ];
    let unmatched = [
        "__tests__/utils.test.ts",
        "dist/bundle.js",
        "node_modules/foo/index.js",
        "scripts/build.ts",
    ];

    for rel in matched.iter().chain(unmatched.iter()) {
        let path = dir.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "export const x = 1;\n").unwrap();
    }

    dir
}

/// Migrated knip `entry` globs must scope the same file set knip documents.
///
/// This is the entry half of the former `migrate_roundtrip_globs_match_knip_documented_semantics`.
/// Its `ignore` half moved to `migrate_knip_ignore_suppresses_findings_without_removing_files`
/// when `ignore` started migrating to `ignoreFindings`, which deliberately no
/// longer narrows the file set. Entry-glob scoping did not change, so it keeps
/// its own end-to-end guard: a brace-expansion or globset regression in the
/// migrator's pattern copy would otherwise go unnoticed.
///
/// Asserts on `list --entry-points`, not `list --files`: discovery is scoped by
/// `ignorePatterns`, so the file list would measure the ignore path rather than
/// the entry globs this test is about.
#[test]
fn migrate_roundtrip_entry_globs_match_knip_documented_semantics() {
    let knip = r#"{
        "entry": [
            "app/**/*.{ts,tsx}",
            "pages/**/*.{ts,tsx}",
            "components/**/*.{ts,tsx}",
            "lib/**/*.ts"
        ]
    }"#;

    let dir = entry_glob_fixture("entry-globs");
    fs::write(dir.join("knip.json"), knip).unwrap();

    let migrate = run_fallow_raw(&["migrate", "--root", dir.to_str().unwrap(), "--quiet"]);
    assert_eq!(
        migrate.code, 0,
        "migrate should exit 0, stderr: {}",
        migrate.stderr
    );
    assert!(
        dir.join(".fallowrc.json").exists(),
        ".fallowrc.json should be written"
    );

    let list = run_fallow_raw(&[
        "list",
        "--entry-points",
        "--format",
        "json",
        "--root",
        dir.to_str().unwrap(),
        "--quiet",
    ]);
    assert_eq!(
        list.code, 0,
        "list --entry-points should exit 0, stderr: {}",
        list.stderr
    );

    let body = parse_json(&list);
    let entries: Vec<String> = body
        .get("entry_points")
        .and_then(|v| v.as_array())
        .expect("list --entry-points JSON should carry an entry_points array")
        .iter()
        .filter_map(|v| v.get("path").and_then(|p| p.as_str()).map(str::to_owned))
        .collect();

    let expected: Vec<&str> = vec![
        "app/api/route.ts",
        "app/layout.tsx",
        "app/page.tsx",
        "components/button.tsx",
        "components/card.tsx",
        "lib/db.test.ts",
        "lib/db.ts",
        "lib/utils.ts",
        "pages/_app.tsx",
        "pages/api/hello.ts",
    ];

    let normalised: Vec<String> = entries.iter().map(|f| f.replace('\\', "/")).collect();
    assert_eq!(
        normalised, expected,
        "fallow's entry set diverged from knip's documented entry-glob \
         semantics, including `{{ts,tsx}}` brace expansion. If knip recently \
         changed engines this is real drift; otherwise check fallow's globset \
         or the migrator's pattern copy."
    );

    cleanup(&dir);
}
