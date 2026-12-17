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
        r#"{"entry": ["src/index.ts"], "ignore": ["dist/**"]}"#,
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
    let legacy_findings = parse_json(&legacy);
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

    let body = parse_json(&list);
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
    let findings = parse_json(&dead_code);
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
    let findings = parse_json(&check);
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

#[test]
fn migrate_v4_previews_then_applies_config_and_all_baselines() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = r#"{
        // Keep this project setting.
        "entry": ["src/index.ts"],
        "workspaces": {"packages":["tools/*"]},
        "audit": {"deadCodeBaseline":"dead.json","dupesBaseline":"dup.json","healthBaseline":"health.json","dupes":true},
        "duplicates": {"mode":"weak","minTokens":75,"threshold":0,"tests":{"minLines":9}},
        "health": {"maxCyclomatic":17,"ignore":["lib/**"],"crapCoverage":"measured",
            "thresholdOverrides":[{"files":["src/**"],"maxCyclomatic":12,"reason":"Local limit"}]},
        "regression": {"baseline":{"totalIssues":3,"unusedExports":2}},
        "rules": {"unused-exportss":"off"},
        "overrides": [{"files":["src/**"],"rules":{"unused_files":"warn"}}],
    }"#;
    let dead = r#"{"kind":"dead-code","identity":"dc1","scope_reasons":["production"],
        "unused_files":[],"unused_exports":["unused-export:a.ts:x","unused-export:a.ts:x"],
        "unused_types":[],"unused_dependencies":[],"unused_dev_dependencies":[]}"#;
    let health = r#"{"file_lines_categories":true,"identity_finding_counts":{"a.ts\u0000run":{"complexity_high":{"count":2}}},
        "runtime_coverage_findings":["id"],"target_keys":["a.ts:size"]}"#;
    let dupes = r#"{"clone_groups":["a.ts:1-9"],"normalized_clone_fingerprints":["dup:0123abcd0123abcd:2"]}"#;
    let files = [
        (".fallowrc.jsonc", source),
        ("dead.json", dead),
        ("health.json", health),
        ("dup.json", dupes),
    ];
    for (name, content) in files {
        fs::write(root.join(name), content).unwrap();
    }
    let run = |arg| {
        run_fallow_raw(&[
            "migrate",
            "v4",
            arg,
            "--preserve-v3-defaults",
            "--root",
            root.to_str().unwrap(),
            "--format",
            "json",
            "--quiet",
        ])
    };
    let preview = run("--dry-run");
    assert_eq!(preview.code, 0, "{} {}", preview.stdout, preview.stderr);
    let output = parse_json(&preview);
    assert_eq!(output["dry_run"], true);
    assert_eq!(output["changes"].as_array().unwrap().len(), 5);
    assert!(preview.stdout.contains("overrides[0].rules.unused_files"));
    assert!(
        preview
            .stdout
            .contains("audit.dupesBaseline moves to baselines.duplication. Both `fallow duplication` and bare `fallow` will compare against dup.json and hide matching findings, as `fallow audit` does."),
        "{}",
        preview.stdout
    );
    for (name, content) in files {
        assert_eq!(fs::read_to_string(root.join(name)).unwrap(), content);
    }
    assert!(!root.join("fallow-regression.json").exists());
    let write = run("--write");
    assert_eq!(write.code, 0, "{} {}", write.stdout, write.stderr);
    assert_eq!(parse_json(&write)["changes"], output["changes"]);
    let read = |name| fs::read_to_string(root.join(name)).unwrap();
    let json = |name| serde_json::from_str::<serde_json::Value>(&read(name)).unwrap();
    let text = read(".fallowrc.jsonc");
    assert!(text.contains("// Keep this project setting."));
    let config: serde_json::Value = fallow_config::jsonc::parse_to_value(&text).unwrap();
    assert_eq!(
        config["workspaces"],
        serde_json::json!({"patterns":["tools/*"]})
    );
    assert_eq!(
        config["baselines"],
        serde_json::json!({"dead_code":"dead.json","health":"health.json","duplication":"dup.json"})
    );
    assert_eq!(config["duplication"]["mode"], "exact");
    assert!(config.get("duplicates").is_none());
    assert_eq!(config["audit"], serde_json::json!({"duplication":true}));
    assert_eq!(config["rules"]["unused-export"], "off");
    assert_eq!(config["rules"]["unused-file"], "error");
    assert!(config["rules"].get("coverage-gaps").is_none());
    assert_eq!(config["rules"]["high-cyclomatic-complexity"], "error");
    assert_eq!(config["rules"]["high-cognitive-complexity"], "error");
    assert_eq!(config["rules"]["high-crap-score"], "error");
    assert_eq!(config["rules"]["long-file"], "error");
    assert_eq!(config["rules"]["missing-suppression-reason"], "off");
    assert_eq!(config["rules"]["boundary-coverage"], "error");
    assert!(config["rules"].get("unused-exports").is_none());
    assert!(config["rules"].get("coverage-gap").is_none());
    assert!(config["rules"].get("security-sink").is_none());
    assert!(config["rules"].get("security-sinks").is_none());
    assert!(config["rules"].get("security-client-server-leak").is_none());
    assert!(config["rules"].get("server-leaks").is_none());
    assert!(config["rules"].get("private-type-leak").is_none());
    assert_eq!(config["overrides"][0]["rules"]["unused-file"], "warn");
    assert!(config.get("regression").is_none());
    let counts = json("fallow-regression.json");
    assert_eq!(counts["schema_version"], 3);
    assert!(counts.get("check").is_none());
    assert_eq!(counts["dead_code"]["total_findings"], 3);
    assert!(counts["dead_code"].get("total_issues").is_none());
    assert_eq!(counts["dead_code"]["unused_exports"], 2);
    let code = &json("dead.json")["dead_code"];
    assert_eq!(code["settings"]["production"], true);
    assert_eq!(code["settings"]["type_aware"], false);
    assert_eq!(
        code["settings"]["thresholds"]["include_entry_exports"],
        false
    );
    assert_eq!(code["identity"], "dc1");
    assert_eq!(
        code["unused_exports"],
        serde_json::json!(["unused-export:a.ts:x", "unused-export:a.ts:x"])
    );
    let health = &json("health.json")["health"];
    let limits = &health["settings"]["thresholds"];
    assert_eq!(limits["max_cyclomatic"], 17);
    assert_eq!(limits["ignore"][0], "lib/**");
    assert_eq!(limits["crap_coverage"], "measured");
    assert_eq!(limits["threshold_overrides"][0]["max_cyclomatic"], 12);
    assert!(limits["threshold_overrides"][0].get("reason").is_none());
    assert_eq!(
        health["identity_finding_counts"]["a.ts\0run"]["complexity_high"]["count"],
        2
    );
    assert_eq!(health["target_keys"][0], "a.ts:size");
    assert_eq!(health["runtime_coverage_findings"][0], "id");
    let dupes = &json("dup.json")["duplication"];
    // The v4 reader compares the complete settings object, including mode defaults.
    assert_eq!(
        dupes["settings"],
        serde_json::json!({
            "mode":"exact", "production":false, "type_aware":false,
            "thresholds":{
                "min_tokens":75, "min_lines":5, "min_occurrences":2, "threshold":null,
                "tests":{"ignore":false, "min_lines":9},
                "normalization":{
                    "ignore_identifiers":false, "locals_only":false, "ignore_string_values":true,
                    "ignore_numeric_values":false, "consistent_identifiers":false
                },
                "ignore_imports":true, "cross_language":false, "skip_local":false,
                "ignore_symlinks":false, "ignore_defaults":true, "ignore":[], "ignored_clones":[]
            }
        })
    );
    assert_eq!(
        dupes["normalized_clone_fingerprints"][0],
        "dup:0123abcd0123abcd:2"
    );
    let again = run("--write");
    assert_eq!(again.code, 0, "{}", again.stdout);
    assert_eq!(parse_json(&again)["changes"], serde_json::json!([]));
}

#[test]
fn migrate_v4_toml_keeps_inline_settings_and_previews_by_default() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fallow.toml");
    let source = "# Keep\r\nduplicates = {threshold = 2.5}\r\n[[overrides]]\r\nfiles = ['src/**']\r\n[overrides.rules]\r\nunused_files = 'warn'\r\n";
    fs::write(&path, source).unwrap();
    let args = [
        "migrate",
        "v4",
        "--root",
        dir.path().to_str().unwrap(),
        "--write",
    ];
    let conflict = run_fallow_raw(&[
        "migrate",
        "v4",
        "--write",
        "--dry-run",
        "--root",
        dir.path().to_str().unwrap(),
    ]);
    assert_eq!(conflict.code, 2);
    let preview = run_fallow_raw(&args[..4]);
    assert_eq!(preview.code, 0, "{}", preview.stderr);
    assert!(preview.stdout.contains("--- v3/fallow.toml"));
    assert!(preview.stdout.contains("+++ v4/fallow.toml"));
    assert_eq!(fs::read_to_string(&path).unwrap(), source);
    let write = run_fallow_raw(&args);
    assert_eq!(write.code, 0, "{}", write.stderr);
    let result = fs::read_to_string(path).unwrap();
    assert!(result.starts_with("# Keep\r\n"));
    let value: toml::Value = fallow_config::toml_input::from_str(&result).unwrap();
    assert_eq!(value["duplication"]["mode"].as_str(), Some("exact"));
    assert_eq!(
        value["overrides"][0]["rules"]["unused-file"].as_str(),
        Some("warn")
    );
}

#[test]
fn migrate_v4_invalid_inputs_leave_all_files_in_place() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let original = r#"{"identity_finding_counts":{},"target_keys":[]}"#;
    fs::write(root.join("health.json"), original).unwrap();
    fs::write(root.join("fallow-regression.json"), "keep").unwrap();
    for config in [
        r#"{"baselines":{"health":"health.json","dupes":"health.json"}}"#,
        r#"{"baselines":{"health":"health.json","dupes":"../outside.json"}}"#,
        r#"{"rules":{"not-a-real-rule":"off"}}"#,
        r#"{"regression":{"baseline":{"totalIssues":42}}}"#,
    ] {
        let path = root.join(".fallowrc.json");
        fs::write(&path, config).unwrap();
        let output = run_fallow_raw(&[
            "migrate",
            "v4",
            "--write",
            "--root",
            root.to_str().unwrap(),
            "--format",
            "json",
            "--quiet",
        ]);
        assert_eq!(output.code, 2, "{config}: {}", output.stdout);
        assert_eq!(parse_json(&output)["error"], true);
        assert_eq!(fs::read_to_string(&path).unwrap(), config);
        assert_eq!(
            fs::read_to_string(root.join("health.json")).unwrap(),
            original
        );
        assert_eq!(
            fs::read_to_string(root.join("fallow-regression.json")).unwrap(),
            "keep"
        );
    }
}

#[test]
fn migrate_v4_resolves_inherited_rules_without_editing_the_base() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let parent = r#"{"rules":{"unused-export":"off"},"duplicates":{"threshold":5}}"#;
    fs::write(root.join("base.json"), parent).unwrap();
    let path = root.join("custom.json");
    let run = || {
        run_fallow_raw(&[
            "migrate",
            "v4",
            "--write",
            "--preserve-v3-defaults",
            "--root",
            root.to_str().unwrap(),
            "--config",
            "custom.json",
            "--format",
            "json",
        ])
    };
    for input in [
        r#"{"extends":"./base.json","duplicates":{"threshold":0}}"#,
        r#"{"extends":"./base.json","rules":{"unused-exportss":"warn"}}"#,
    ] {
        fs::write(&path, input).unwrap();
        let result = run();
        assert_eq!(result.code, 2, "{}", result.stdout);
        assert_eq!(fs::read_to_string(&path).unwrap(), input);
    }
    // A base config with v3 names needs its own migration first.
    fs::write(&path, r#"{"extends":"./base.json"}"#).unwrap();
    let result = run();
    assert_eq!(result.code, 2, "{}", result.stdout);
    let parent = r#"{"rules":{"unused-export":"off"},"duplication":{"threshold":5}}"#;
    fs::write(root.join("base.json"), parent).unwrap();
    let result = run();
    assert_eq!(result.code, 0, "{}", result.stdout);
    let config: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(config["extends"], "./base.json");
    assert_eq!(config["duplication"]["mode"], "exact");
    assert_eq!(config["duplication"]["ignoreSymlinks"], false);
    assert!(config.get("duplicates").is_none());
    assert!(config["rules"].get("unused-export").is_none());
    assert_eq!(config["rules"]["unused-type"], "error");
    assert_eq!(parse_json(&run())["changes"], serde_json::json!([]));
    assert_eq!(fs::read_to_string(root.join("base.json")).unwrap(), parent);
}

#[test]
#[cfg(unix)]
fn migrate_v4_does_not_follow_external_baseline_links() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    fs::create_dir(&root).unwrap();
    let target = dir.path().join("external.json");
    let original = r#"{"clone_groups":[]}"#;
    fs::write(&target, original).unwrap();
    std::os::unix::fs::symlink(&target, root.join("dup.json")).unwrap();
    let config = r#"{"audit":{"dupesBaseline":"dup.json"}}"#;
    fs::write(root.join(".fallowrc.json"), config).unwrap();
    for flag in ["--write", "--dry-run"] {
        let result = run_fallow_raw(&["migrate", "v4", flag, "--root", root.to_str().unwrap()]);
        assert_eq!(result.code, 2, "{}", result.stdout);
        assert!(result.stderr.contains("dup.json"), "{}", result.stderr);
    }
    assert_eq!(fs::read_to_string(&target).unwrap(), original);
    assert_eq!(
        fs::read_to_string(root.join(".fallowrc.json")).unwrap(),
        config
    );
}

#[test]
#[cfg(unix)]
fn migrate_v4_reads_absolute_paths_below_a_linked_root() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real");
    fs::create_dir(&real).unwrap();
    let root = dir.path().join("linked");
    std::os::unix::fs::symlink(&real, &root).unwrap();
    fs::write(
        root.join(".fallowrc.json"),
        r#"{"rules":{"unused-exports":"warn"}}"#,
    )
    .unwrap();
    let counts = r#"{"schema_version":2,"fallow_version":"3.58.0","timestamp":"t","check":{"total_issues":1}}"#;
    fs::write(root.join("counts.json"), counts).unwrap();
    let config = root.join(".fallowrc.json");
    let baseline = root.join("counts.json");
    for (flag, path) in [("--config", &config), ("--regression-baseline", &baseline)] {
        let output = run_fallow_raw(&[
            "migrate",
            "v4",
            "--root",
            root.to_str().unwrap(),
            flag,
            path.to_str().unwrap(),
            "--format",
            "json",
            "--quiet",
        ]);
        assert_eq!(output.code, 0, "{flag}: {}", output.stdout);
        let changes = parse_json(&output)["changes"].to_string();
        let name = path.file_name().unwrap().to_str().unwrap();
        assert!(changes.contains(name), "{flag}: {changes}");
    }
}

#[test]
fn migrate_v4_recovers_one_full_fingerprint_from_each_v3_key() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name":"example","main":"src/index.ts"}"#,
    )
    .unwrap();
    fs::write(
        root.join("src/index.ts"),
        r#"export const start = () => import("./impl");"#,
    )
    .unwrap();
    for file in ["src/impl.ts", "src/more.ts"] {
        fs::write(
            root.join(file),
            r#"export const surplus = 1;
export function process(input: string) {
  let total = 0;
  if (input.length > 10) {
    total += input.length;
  } else if (input === "one") {
    total += 1;
  }
  return total;
}
"#,
        )
        .unwrap();
    }
    let path = root.join(".fallowrc.json");
    let baseline = root.join("dup.json");
    for (field, key) in [
        ("clone_groups", "src/impl.ts:1-9|src/more.ts:1-9"),
        ("clone_fingerprints", "dup:aedfe2d4:2"),
        ("normalized_clone_fingerprints", "dup:6b4b42b6:2"),
    ] {
        fs::write(&path, r#"{"entry":["src/index.ts"],"duplicates":{"mode":"weak","minTokens":10,"minLines":3,"ignoredClones":["dup:6b4b42b6:2"]},"baselines":{"dupes":"dup.json"}}"#).unwrap();
        fs::write(&baseline, serde_json::json!({(field):[key]}).to_string()).unwrap();
        let result =
            run_fallow_raw(&["migrate", "v4", "--write", "--root", root.to_str().unwrap()]);
        assert_eq!(result.code, 0, "{field}: {}", result.stderr);
        let read = |file| {
            serde_json::from_str::<serde_json::Value>(&fs::read_to_string(file).unwrap()).unwrap()
        };
        let config = read(&path);
        let full = &config["duplication"]["ignoredClones"][0];
        let fingerprint = full.as_str().unwrap();
        assert_eq!(fingerprint.len(), "dup:0123456789abcdef:2".len());
        assert!(fingerprint.ends_with("6b4b42b6:2"));
        let file = read(&baseline);
        assert_eq!(
            file["duplication"]["normalized_clone_fingerprints"][0],
            *full
        );
        assert_eq!(
            file["duplication"]["settings"]["thresholds"]["ignored_clones"][0],
            *full
        );
    }
}

#[test]
fn migrate_v4_upgrades_the_default_and_the_named_regression_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join(".fallowrc.json"), "{}").unwrap();
    fs::create_dir(root.join("ci")).unwrap();
    let default = serde_json::json!({"schema_version":1,"fallow_version":"2.0.0",
        "timestamp":"2026-01-01T00:00:00Z","check":{"total_issues":4,"unused_files":4}});
    let named = serde_json::json!({"schema_version":2,"fallow_version":"3.58.0",
        "timestamp":"2026-02-01T00:00:00Z","check":{"total_issues":1,"unused_exports":1},
        "flags":{"distinct_flags":2}});
    fs::write(root.join("fallow-regression.json"), default.to_string()).unwrap();
    fs::write(root.join("ci/counts.json"), named.to_string()).unwrap();
    let run = |extra: &[&str]| {
        let mut args = vec![
            "migrate",
            "v4",
            "--write",
            "--root",
            root.to_str().unwrap(),
            "--format",
            "json",
            "--quiet",
        ];
        args.extend_from_slice(extra);
        run_fallow_raw(&args)
    };
    let output = run(&["--regression-baseline", "ci/counts.json"]);
    assert_eq!(output.code, 0, "{} {}", output.stdout, output.stderr);
    for (name, old) in [
        ("fallow-regression.json", &default),
        ("ci/counts.json", &named),
    ] {
        let file: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(root.join(name)).unwrap()).unwrap();
        assert_eq!(file["schema_version"], 3, "{name}");
        assert_eq!(
            file["dead_code"]["total_findings"], old["check"]["total_issues"],
            "{name}"
        );
        assert!(file.get("check").is_none(), "{name}");
        assert_eq!(file["timestamp"], old["timestamp"], "{name}");
    }
    let flags: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(root.join("ci/counts.json")).unwrap()).unwrap();
    assert_eq!(flags["flags"], named["flags"]);
    let again = run(&["--regression-baseline", "ci/counts.json"]);
    assert_eq!(again.code, 0, "{}", again.stdout);
    assert_eq!(parse_json(&again)["changes"], serde_json::json!([]));
    fs::write(root.join("ci/other.json"), r#"{"check":{}}"#).unwrap();
    let invalid = run(&["--regression-baseline", "ci/other.json"]);
    assert_eq!(invalid.code, 2, "{}", invalid.stdout);
    let missing = run(&["--regression-baseline", "ci/missing.json"]);
    assert_eq!(missing.code, 2, "{}", missing.stdout);
}

#[test]
fn migrate_v4_handles_shared_and_inherited_inputs() {
    let run = |root: &std::path::Path, extra: &[&str]| {
        let mut args = vec!["migrate", "v4", "--write", "--root", root.to_str().unwrap()];
        args.extend_from_slice(extra);
        args.extend(["--format", "json", "--quiet"]);
        run_fallow_raw(&args)
    };
    // The embedded counts and the named file are the same new file.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join(".fallowrc.json"),
        r#"{"regression":{"baseline":{"totalIssues":1}}}"#,
    )
    .unwrap();
    let output = run(root, &["--regression-baseline", "fallow-regression.json"]);
    assert_eq!(output.code, 0, "{}", output.stdout);
    assert!(root.join("fallow-regression.json").exists());

    // A project without a Fallow config.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("ci")).unwrap();
    let old = serde_json::json!({"schema_version":2,"fallow_version":"3.58.0",
        "timestamp":"t","check":{"total_issues":1}});
    fs::write(root.join("ci/counts.json"), old.to_string()).unwrap();
    let output = run(root, &["--regression-baseline", "ci/counts.json"]);
    assert_eq!(output.code, 0, "{}", output.stdout);
    let file: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(root.join("ci/counts.json")).unwrap()).unwrap();
    assert_eq!(file["dead_code"]["total_findings"], 1);
    assert!(!root.join(".fallowrc.json").exists());

    // Two analyses use one container with the names of an earlier v3 build.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join(".fallowrc.json"),
        r#"{"baselines":{"deadCode":"all.json","health":"all.json"}}"#,
    )
    .unwrap();
    let shared = serde_json::json!({"version":4,
        "deadCode":{"settings":{"mode":"dead-code","production":false,"typeAware":false,
            "thresholds":{"includeEntryExports":false}},"identity":"dc1","unused_files":[],
            "unused_exports":[],"unused_types":[],"unused_dependencies":[],"unused_dev_dependencies":[]},
        "health":{"settings":{"mode":"identity","production":false,"typeAware":false,
            "thresholds":{"maxCyclomatic":20}},"identity_finding_counts":{}}});
    fs::write(root.join("all.json"), shared.to_string()).unwrap();
    let output = run(root, &[]);
    assert_eq!(output.code, 0, "{}", output.stdout);
    let file: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(root.join("all.json")).unwrap()).unwrap();
    assert!(file.get("deadCode").is_none());
    assert_eq!(file["dead_code"]["settings"]["type_aware"], false);
    assert_eq!(
        file["health"]["settings"]["thresholds"]["max_cyclomatic"],
        20
    );

    // A base config from a package gets a note, because the user cannot edit it.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let package = root.join("node_modules/@acme/fallow-config");
    fs::create_dir_all(&package).unwrap();
    fs::write(
        package.join("package.json"),
        r#"{"name":"@acme/fallow-config","version":"1.0.0","main":"fallow.json"}"#,
    )
    .unwrap();
    fs::write(
        package.join("fallow.json"),
        r#"{"duplicates":{"minLines":5}}"#,
    )
    .unwrap();
    fs::write(
        root.join(".fallowrc.json"),
        r#"{"extends":"npm:@acme/fallow-config"}"#,
    )
    .unwrap();
    let output = run(root, &[]);
    assert_eq!(output.code, 0, "{}", output.stdout);
    assert!(
        output.stdout.contains("node_modules/@acme/fallow-config"),
        "{}",
        output.stdout
    );

    // The migration of a child does not edit its base config.
    for base in [
        r#"{"workspaces":{"packages":["packages/*"]}}"#,
        r#"{"baselines":{"deadCode":"dead.json"}}"#,
        r#"{"rules":{"unused-exports":"off"}}"#,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("base.json"), base).unwrap();
        fs::write(root.join(".fallowrc.json"), r#"{"extends":"./base.json"}"#).unwrap();
        let output = run(root, &[]);
        assert_eq!(output.code, 2, "{base}: {}", output.stdout);
        assert!(output.stdout.contains("base.json"), "{}", output.stdout);
    }
}

fn copy_tree(from: &std::path::Path, to: &std::path::Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// The report without values that change from run to run or with the byte
/// length of a rewritten comment.
fn stable_report(stdout: &str) -> serde_json::Value {
    fn strip(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Object(map) => {
                for key in ["elapsed_ms", "analysis_run_id", "span_start", "span_end"] {
                    map.remove(key);
                }
                map.values_mut().for_each(strip);
            }
            serde_json::Value::Array(items) => items.iter_mut().for_each(strip),
            _ => {}
        }
    }
    let mut value: serde_json::Value = serde_json::from_str(stdout).unwrap();
    strip(&mut value);
    value
}

/// Run a nested pnpm project with suppression comments before and after
/// `migrate v4 --write`, and return the migrated config.
fn assert_migration_keeps_report(config: &str, extra: &[&str]) -> String {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    copy_tree(
        &crate::common::fixture_path("pnpm-nested-workspace-members"),
        root,
    );
    fs::write(root.join(".fallowrc.json"), config).unwrap();
    let nested = root.join("site/pnpm-workspace.yaml");
    let yaml = fs::read_to_string(&nested).unwrap().replace(
        "  unused-in-site:",
        "  # fallow-ignore-next-line catalog\n  unused-in-site:",
    );
    fs::write(&nested, yaml).unwrap();
    let app = root.join("packages/app/src");
    fs::write(
        app.join("index.ts"),
        "import \"react\";\nimport { b } from './a';\nconsole.log(b);\n",
    )
    .unwrap();
    fs::write(
        app.join("a.ts"),
        "// fallow-ignore-next-line circular-dependencies -- the cycle is on purpose\n\
         import { c } from './b';\nexport const b = c;\n",
    )
    .unwrap();
    fs::write(
        app.join("b.ts"),
        "import { b } from './a';\nexport const c = 1;\nexport const d = () => b;\n",
    )
    .unwrap();
    let root_arg = root.to_str().unwrap();
    let report = || {
        let run = run_fallow_raw(&[
            "--root",
            root_arg,
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ]);
        assert!(run.code <= 1, "{}", run.stderr);
        stable_report(&run.stdout)
    };
    let before = report();
    let mut args = vec!["migrate", "v4", "--root", root_arg, "--write"];
    args.extend_from_slice(extra);
    let write = run_fallow_raw(&args);
    assert_eq!(write.code, 0, "{}", write.stderr);
    assert!(
        fs::read_to_string(&nested)
            .unwrap()
            .contains("# fallow-ignore-next-line unused-catalog-entry\n"),
    );
    assert!(
        fs::read_to_string(app.join("a.ts"))
            .unwrap()
            .starts_with("// fallow-ignore-next-line circular-dependency -- the cycle"),
    );
    assert_eq!(report(), before);
    fs::read_to_string(root.join(".fallowrc.json")).unwrap()
}

#[test]
fn migrate_v4_suppression_rewrite_keeps_the_report() {
    assert_migration_keeps_report("{}\n", &[]);
}

#[test]
fn migrate_v4_with_v3_severities_keeps_the_report() {
    let config = r#"{"rules": {"unused-exports": "warn", "require-suppression-reason": "warn",
        "boundary-violation": "warn", "coverage-gaps": "warn",
        "complexity-cyclomatic": "warn", "complexity-file-lines": "warn",
        "security-sink": "off", "security-client-server-leak": "warn"},
        "overrides": [{"files": ["site/**"], "rules": {
            "unused-catalog-entries": "warn",
            "security-sink": "off",
            "security-client-server-leak": "off"
        }}]}
"#;
    let migrated = assert_migration_keeps_report(config, &["--preserve-v3-defaults"]);
    for code in [
        "\"unused-export\"",
        "\"missing-suppression-reason\"",
        "\"boundary-call-violation\"",
        "\"coverage-gaps\"",
        "\"weakened-test\"",
        "\"high-cyclomatic-complexity\"",
        "\"high-cognitive-complexity\"",
        "\"high-crap-score\"",
        "\"long-file\"",
        "\"server-leaks\"",
        "\"security-sinks\"",
    ] {
        assert!(migrated.contains(code), "{code} in {migrated}");
    }
    let parsed: serde_json::Value = serde_json::from_str(&migrated).unwrap();
    assert!(parsed["rules"].get("security-sinks").is_none());
    assert!(parsed["rules"].get("security-sink").is_none());
    assert_eq!(parsed["rules"]["server-leaks"], "warn");
    assert_eq!(parsed["overrides"][0]["rules"]["security-sinks"], "off");
    assert_eq!(parsed["overrides"][0]["rules"]["server-leaks"], "off");
    assert_eq!(
        parsed["security"]["candidates"],
        serde_json::json!(["security-sinks", "server-leaks"])
    );
}

#[test]
fn migrate_v4_stops_when_removing_top_level_security_off_exposes_inherited_rule() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("base.json"),
        r#"{"rules": {"security-sinks": "error"}}"#,
    )
    .unwrap();
    fs::write(
        root.join(".fallowrc.json"),
        r#"{"extends": "./base.json", "rules": {"security-sink": "off"}}"#,
    )
    .unwrap();
    let output = run_fallow_raw(&[
        "migrate",
        "v4",
        "--root",
        root.to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(output.code, 2, "{}\n{}", output.stdout, output.stderr);
    let message = parse_json(&output)["message"].as_str().unwrap().to_owned();
    assert!(
        message.contains("Removing rules.security-sink would expose an inherited value"),
        "{message}"
    );
}

#[test]
fn migrate_v4_preserve_v3_defaults_creates_config_when_missing_and_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("package.json"),
        r#"{"name": "no-config-preserve", "main": "src/index.ts"}"#,
    )
    .unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/index.ts"), "export const x = 1;\n").unwrap();

    let preview = run_fallow_raw(&[
        "migrate",
        "v4",
        "--dry-run",
        "--preserve-v3-defaults",
        "--root",
        root.to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(preview.code, 0, "{}\n{}", preview.stdout, preview.stderr);
    let preview_json = parse_json(&preview);
    assert_eq!(preview_json["dry_run"], true);
    assert_eq!(preview_json["changes"].as_array().unwrap().len(), 1);
    assert_eq!(preview_json["changes"][0]["path"], ".fallowrc.json");
    assert!(!root.join(".fallowrc.json").exists());

    let write = run_fallow_raw(&[
        "migrate",
        "v4",
        "--write",
        "--preserve-v3-defaults",
        "--root",
        root.to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(write.code, 0, "{}\n{}", write.stdout, write.stderr);
    let created: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(root.join(".fallowrc.json")).unwrap()).unwrap();
    assert_eq!(
        created["security"]["candidates"],
        serde_json::json!(["security-sinks", "server-leaks"])
    );
    assert!(created["rules"].get("security-sinks").is_none());
    assert!(created["rules"].get("server-leaks").is_none());
    assert!(created["rules"].get("private-type-leak").is_none());
    assert_eq!(created["rules"]["high-cyclomatic-complexity"], "error");
    assert!(created["rules"].get("coverage-gaps").is_none());

    let again = run_fallow_raw(&[
        "migrate",
        "v4",
        "--write",
        "--preserve-v3-defaults",
        "--root",
        root.to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(again.code, 0, "{}\n{}", again.stdout, again.stderr);
    assert!(parse_json(&again)["changes"].as_array().unwrap().is_empty());
}
