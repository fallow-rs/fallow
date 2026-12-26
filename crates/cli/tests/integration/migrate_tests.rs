#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use crate::common::{
    CommandOutput, fallow_bin, git, parse_json, run_fallow_raw, run_fallow_raw_in_dir,
};
use std::fs;
use std::path::Path;
use std::process::Command;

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
        "project",
        "info",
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
    let check = run_fallow_raw(&["dead-code", "--only-rules", "unused-deps", "--root", root]);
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
        migrate_stderr.contains("unused-dev-dependency"),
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
        "project",
        "info",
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
        "audit": {"deadCodeBaseline":"dead.json","dupesBaseline":"dup.json","healthBaseline":"health.json","dupes":true},
        "duplicates": {"mode":"weak",
            // Ignore small examples.
            "minTokens":75},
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
    let duplication = r#"{"clone_groups":["a.ts:1-9"],"normalized_clone_fingerprints":["dup:0123abcd0123abcd:2"]}"#;
    let files = [
        (".fallowrc.jsonc", source),
        ("dead.json", dead),
        ("health.json", health),
        ("dup.json", duplication),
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
    assert!(text.contains("// Ignore small examples."));
    let config: serde_json::Value = fallow_config::jsonc::parse_to_value(&text).unwrap();
    assert_eq!(config["audit"], serde_json::json!({"duplication":true}));
    assert_eq!(
        config["baselines"],
        serde_json::json!({"deadCode":"dead.json","health":"health.json","duplication":"dup.json"})
    );
    assert_eq!(config["duplication"]["mode"], "exact");
    assert_eq!(config["rules"]["unused-export"], "off");
    assert_eq!(config["rules"]["unused-file"], "error");
    assert_eq!(config["overrides"][0]["rules"]["unused-file"], "warn");
    assert!(config.get("regression").is_none());
    let counts = json("fallow-regression.json");
    assert_eq!(counts["schema_version"], 3);
    assert_eq!(counts["dead_code"]["total_findings"], 3);
    assert_eq!(counts["dead_code"]["unused_exports"], 2);
    let code = &json("dead.json")["dead_code"];
    assert_eq!(code["settings"]["production"], true);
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
    let duplication = &json("dup.json")["duplication"];
    assert_eq!(duplication["settings"]["mode"], "exact");
    assert_eq!(duplication["settings"]["thresholds"]["min_tokens"], 75);
    assert_eq!(
        duplication["settings"]["thresholds"]["ignore_symlinks"],
        false
    );
    assert!(duplication["settings"]["thresholds"]["threshold"].is_null());
    assert_eq!(
        duplication["settings"]["thresholds"]["normalization"]["ignore_string_values"],
        true
    );
    assert_eq!(
        duplication["normalized_clone_fingerprints"][0],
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
    let parent = r#"{"rules":{"unused-export":"off"},"duplication":{"threshold":5}}"#;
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
    fs::write(
        &path,
        r#"{"extends":"./base.json","duplicates":{"minLines":7}}"#,
    )
    .unwrap();
    let result = run();
    assert_eq!(result.code, 0, "{}", result.stdout);
    let config: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(config["extends"], "./base.json");
    assert_eq!(config["duplication"]["minLines"], 7);
    assert_eq!(config["duplication"]["mode"], "exact");
    assert_eq!(config["duplication"]["ignoreSymlinks"], false);
    assert!(config["rules"].get("unused-exports").is_none());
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
        fs::write(&path, r#"{"entry":["src/index.ts"],"rules":{"code-duplication":"off"},"duplicates":{"mode":"weak","minTokens":10,"minLines":3,"ignoredClones":["dup:6b4b42b6:2"]},"baselines":{"dupes":"dup.json"}}"#).unwrap();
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
fn issue_6708_package_runs_accept_projected_baseline_settings() {
    let dir = tempfile::tempdir().unwrap();
    let top = dir.path();
    let app = top.join("packages/app");
    fs::create_dir_all(&app).unwrap();
    fs::create_dir(top.join(".git")).unwrap();
    let config = top.join(".fallowrc.json");
    fs::write(&config, r#"{
        "baselines":{"duplication":"dup.json","health":"health.json"},
        "duplicates":{"ignore":["packages/app/gen/**","other/**"],
            "ignoredClones":["dup:0123abcd0123abcd:2"]},
        "health":{"ignore":["packages/app/out/**"],
            "thresholdOverrides":[{"files":["packages/app/src/**"],"maxCyclomatic":15,"reason":"App"}]}
    }"#).unwrap();
    fs::write(app.join("package.json"), "{}").unwrap();
    fs::write(app.join("index.ts"), "export const ok = 1;").unwrap();
    fs::write(app.join("dup.json"), r#"{"clone_groups":["a.ts:1-9"],"normalized_clone_fingerprints":["dup:0123abcd0123abcd:2"]}"#).unwrap();
    fs::write(
        app.join("health.json"),
        r#"{"file_lines_categories":true,"identity_finding_counts":{},"target_keys":[]}"#,
    )
    .unwrap();
    let migrate = |root: &std::path::Path| {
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
        assert_eq!(output.code, 0, "{} {}", output.stdout, output.stderr);
        parse_json(&output)["changes"].as_array().unwrap().len()
    };
    assert_eq!(migrate(top), 1);
    let shared = fs::read(&config).unwrap();
    assert_eq!(migrate(&app), 2);
    assert_eq!(migrate(&app), 0);
    assert_eq!(fs::read(config).unwrap(), shared);
    assert!(!app.join(".fallowrc.json").exists());
    for command in ["duplication", "health"] {
        let output = run_fallow_raw(&[
            command,
            "--root",
            app.to_str().unwrap(),
            "--report-only",
            "--format",
            "json",
            "--quiet",
        ]);
        assert_eq!(output.code, 0, "{} {}", output.stdout, output.stderr);
    }
}

#[test]
fn issue_6708_named_regression_belongs_to_the_package() {
    let dir = tempfile::tempdir().unwrap();
    let top = dir.path();
    let app = top.join("packages/app");
    fs::create_dir_all(&app).unwrap();
    fs::create_dir(top.join(".git")).unwrap();
    let config = r#"{"duplicates":{"ignore":["packages/app/gen/**"]}}"#;
    fs::write(top.join(".fallowrc.json"), config).unwrap();
    let counts = app.join("counts.json");
    fs::write(&counts, r#"{"schema_version":1,"fallow_version":"2.0.0","timestamp":"2026-01-01T00:00:00Z","check":{"total_issues":4,"unused_files":4}}"#).unwrap();
    let output = run_fallow_raw(&[
        "migrate",
        "v4",
        "--write",
        "--root",
        app.to_str().unwrap(),
        "--regression-baseline",
        "counts.json",
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(output.code, 0, "{} {}", output.stdout, output.stderr);
    let file: serde_json::Value = serde_json::from_slice(&fs::read(counts).unwrap()).unwrap();
    assert_eq!(file["schema_version"], 3);
    assert_eq!(file["dead_code"]["total_findings"], 4);
    assert!(!app.join(".fallowrc.json").exists());
    assert_eq!(
        fs::read_to_string(top.join(".fallowrc.json")).unwrap(),
        config
    );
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
fn migrate_v4_upgrades_a_custom_regression_file_without_replacing_counts() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let path = root.join("saved counts.json");
    for version in [1, 2] {
        let source = serde_json::json!({
            "schema_version":version,
            "timestamp":"2025-01-01T00:00:00Z",
            "fallow_version":"3.58.0",
            "check":{"unused_exports":27},
            "git_sha":"abc123"
        })
        .to_string();
        fs::write(&path, &source).unwrap();
        let run = |arg| {
            run_fallow_raw(&[
                "migrate",
                "v4",
                "--root",
                root.to_str().unwrap(),
                "--format",
                "json",
                "--quiet",
                "--regression-baseline",
                "saved counts.json",
                arg,
            ])
        };
        let preview = run("--dry-run");
        assert_eq!(preview.code, 0, "{}", preview.stdout);
        assert_eq!(fs::read_to_string(&path).unwrap(), source);
        let write = run("--write");
        assert_eq!(write.code, 0, "{}", write.stdout);
        assert_eq!(
            parse_json(&preview)["changes"],
            parse_json(&write)["changes"]
        );
        let after: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(after["schema_version"], 3);
        assert_eq!(after["dead_code"]["unused_exports"], 27);
        assert_eq!(after["timestamp"], "2025-01-01T00:00:00Z");
        assert_eq!(after["git_sha"], "abc123");
        assert!(after.get("check").is_none());
        assert!(!root.join("fallow-regression.json").exists());
        assert_eq!(
            parse_json(&run("--write"))["changes"],
            serde_json::json!([])
        );
    }
}

#[test]
fn migrate_v4_clean_project_is_a_no_op() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let package = r#"{"scripts":{"check":"fallow dead-code --only-rules unused-export"}}"#;
    fs::write(root.join("package.json"), package).unwrap();
    for mode in ["--dry-run", "--write"] {
        let result = run_fallow_raw(&[
            "migrate",
            "v4",
            mode,
            "--root",
            root.to_str().unwrap(),
            "--format",
            "json",
            "--quiet",
        ]);
        assert_eq!(result.code, 0, "{}", result.stdout);
        assert_eq!(parse_json(&result)["changes"], serde_json::json!([]));
        assert_eq!(
            fs::read_to_string(root.join("package.json")).unwrap(),
            package
        );
        assert_eq!(fs::read_dir(root).unwrap().count(), 1);
    }
}

#[test]
fn migrate_v4_accepts_a_regression_file_with_only_entry_weights() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let path = root.join("weights.json");
    let source = r#"{"schema_version":2,"timestamp":"2025-01-01T00:00:00Z","fallow_version":"3.58.0","entry_weight":{"entries":[]}}"#;
    fs::write(&path, source).unwrap();
    let run = |file| {
        run_fallow_raw(&[
            "migrate",
            "v4",
            "--write",
            "--root",
            root.to_str().unwrap(),
            "--format",
            "json",
            "--quiet",
            "--regression-baseline",
            file,
        ])
    };
    let missing = run("missing.json");
    assert_eq!(missing.code, 2, "{}", missing.stdout);
    assert!(missing.stdout.contains("missing.json"));
    let write = run(path.to_str().unwrap());
    assert_eq!(write.code, 0, "{}", write.stdout);
    let after: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(after["schema_version"], 3);
    assert_eq!(after["entry_weight"]["entries"], serde_json::json!([]));
}

fn run_v4_migration(root: &std::path::Path, mode: &str) -> serde_json::Value {
    let output = run_fallow_raw(&[
        "migrate",
        "v4",
        mode,
        "--root",
        root.to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(output.code, 0, "{} {}", output.stdout, output.stderr);
    parse_json(&output)
}

#[test]
fn migrate_v4_follows_catalog_owners_and_preserves_yaml_strings() {
    let project = crate::common::copy_fixture("pnpm-nested-workspace-members");
    let root = project.path();
    let catalog = root.join("site/pnpm-workspace.yaml");
    let example = root.join("docs/examples/pnpm-workspace.yaml");
    fs::create_dir_all(example.parent().unwrap()).unwrap();
    let mut before = fs::read_to_string(&catalog).unwrap().replace(
        "  unused-in-site:",
        "  # fallow-ignore-next-line catalog\n  unused-in-site:",
    );
    before.push_str("about: |\n  # fallow-ignore-next-line catalog\n");
    let expected = before.replacen("next-line catalog", "next-line unused-catalog-entry", 1);
    let findings = || {
        let output = run_fallow_raw(&[
            "dead-code",
            "--root",
            root.to_str().unwrap(),
            "--no-cache",
            "--report-only",
            "--quiet",
            "--format",
            "json",
        ]);
        assert_eq!(output.code, 0, "{}", output.stderr);
        parse_json(&output)["findings"].take()
    };
    fs::write(&catalog, &expected).unwrap();
    let canonical = findings();
    for path in [&catalog, &example] {
        fs::write(path, &before).unwrap();
    }
    let preview = run_v4_migration(root, "--dry-run");
    assert_eq!(fs::read_to_string(&catalog).unwrap(), before);
    assert_eq!(preview["changes"].as_array().unwrap().len(), 1);
    assert_eq!(preview["changes"][0]["path"], "site/pnpm-workspace.yaml");
    let write = run_v4_migration(root, "--write");
    assert_eq!(write["changes"], preview["changes"]);
    assert_eq!(fs::read_to_string(example).unwrap(), before);
    assert_eq!(fs::read_to_string(&catalog).unwrap(), expected);
    assert_eq!(findings(), canonical);
    assert_eq!(
        run_v4_migration(root, "--write")["changes"],
        serde_json::json!([])
    );
}

#[test]
fn migrate_v4_counts_changed_comments_and_preserves_source_bytes() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let source = root.join("index.ts");
    let ignored = root.join("node_modules/example/index.ts");
    let before = concat!(
        "\u{feff}// fallow-ignore-file coverage-gaps, weakened-tests -- café\r\n",
        "// fallow-ignore-next-line policy-violations:pack/id, unused-exprt\r\n",
        "export const message = '// fallow-ignore-file coverage-gaps';\r\n"
    );
    fs::write(root.join("package.json"), r#"{"main":"index.ts"}"#).unwrap();
    fs::create_dir_all(ignored.parent().unwrap()).unwrap();
    fs::write(&source, before).unwrap();
    fs::write(&ignored, before).unwrap();
    let preview = run_v4_migration(root, "--dry-run");
    assert_eq!(fs::read_to_string(&source).unwrap(), before);
    let notes = preview["notes"].to_string();
    assert!(notes.contains("index.ts:2: unused-exprt"), "{notes}");
    assert!(
        notes.contains("index.ts: 2 suppression comments"),
        "{notes}"
    );
    let write = run_v4_migration(root, "--write");
    assert_eq!(write["changes"], preview["changes"]);
    assert_eq!(fs::read_to_string(ignored).unwrap(), before);
    assert_eq!(
        fs::read_to_string(source).unwrap(),
        before
            .replace(
                "coverage-gaps, weakened-tests",
                "coverage-gaps, weakened-test"
            )
            .replace("policy-violations:pack/id", "policy-violation:pack/id")
    );
    assert_eq!(
        run_v4_migration(root, "--dry-run")["changes"],
        serde_json::json!([])
    );
}

#[test]
fn migrate_v4_plans_workspace_commands_and_recursive_local_includes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let initial = [
        (
            "package.json",
            r#"{"workspaces":["packages/*"],"scripts":{"lint":"pnpm exec fallow dead-code --unused-files --unused-exports"}}"#,
        ),
        (
            "packages/app/package.json",
            "{\r\n  \"name\": \"app\",\r\n  \"scripts\": { \"ci\": \"npx fallow --skip dupes,health\" }\r\n}\r\n",
        ),
        (
            ".gitlab-ci.yml",
            "include:\n  - local: '/ci/*.yml'\nvariables:\n  FALLOW_SKIP: dupes\n",
        ),
        (
            "ci/job.yml",
            "include: .gitlab-ci.yml\njob:\n  variables:\n    FALLOW_ISSUE_TYPES:    'unused-exports' # public\n  script:\n    - fallow architecture --cycles\n",
        ),
        (
            ".github/workflows/check.yaml",
            "jobs:\n  lint:\n    steps:\n      - run: |\n          fallow dead-code --unused-deps\n      - uses: fallow-rs/fallow@v3\n        with:\n          command: architecture\n          issue-types:  'cycles,policy' # limits\n",
        ),
        (
            "scripts/verify.sh",
            "#!/bin/sh\nfallow dead-code --unused-files\n",
        ),
        ("other/unrelated.yml", "variables:\n  FALLOW_SKIP: dupes\n"),
    ];
    for (name, text) in initial {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let preview = run_v4_migration(root, "--dry-run");
    let notes = preview["notes"].to_string();
    assert!(
        notes.contains("scripts/verify.sh:2:") && notes.contains("--only-rules unused-file"),
        "{notes}"
    );
    for (name, text) in initial {
        assert_eq!(fs::read_to_string(root.join(name)).unwrap(), text);
    }
    let result = run_v4_migration(root, "--write");
    assert_eq!(result["changes"], preview["changes"]);
    assert_eq!(result["changes"].as_array().unwrap().len(), 5, "{result}");
    for (name, text) in initial {
        let expected = match name {
            "package.json" => text.replace(
                "--unused-files --unused-exports",
                "--only-rules unused-file,unused-export",
            ),
            "packages/app/package.json" => {
                text.replace("--skip dupes,health", "--skip-analyses duplication,health")
            }
            ".gitlab-ci.yml" => {
                text.replace("FALLOW_SKIP: dupes", "FALLOW_SKIP_ANALYSES: duplication")
            }
            "ci/job.yml" => text
                .replace(
                    "FALLOW_ISSUE_TYPES:    'unused-exports'",
                    "FALLOW_ONLY_RULES:    'unused-export'",
                )
                .replace("--cycles", "--only-rules cycles"),
            ".github/workflows/check.yaml" => text
                .replace("--unused-deps", "--only-rules unused-deps,misplaced-deps")
                .replace(
                    "issue-types:  'cycles,policy'",
                    "only-rules:  'cycles,policy-violation'",
                ),
            _ => text.to_owned(),
        };
        assert_eq!(
            fs::read_to_string(root.join(name)).unwrap(),
            expected,
            "{name}"
        );
    }
    assert_eq!(
        run_v4_migration(root, "--write")["changes"],
        serde_json::json!([])
    );
}

#[test]
fn migrate_v4_lists_expressions_and_unsafe_commands_with_replacements() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let files = [
        (
            "package.json",
            "{\n  \"scripts\": {\"ci\": \"fallow dead-code --unused-files $FLAGS\"}\n}\n",
            2,
            "--only-rules unused-file",
        ),
        (
            ".github/workflows/test.yml",
            "jobs:\n  lint:\n    steps:\n      - uses: fallow-rs/fallow@v3\n        with:\n          command: dead-code\n          issue-types: ${{ inputs.rules }}\n      - run: echo ${{ steps.lint.outputs.issues }}\n",
            7,
            "only-rules",
        ),
        (
            ".gitlab-ci.yml",
            "variables:\n  FALLOW_SKIP: $FALLOW_EXCLUDE\n",
            2,
            "FALLOW_SKIP_ANALYSES",
        ),
        (
            "Makefile",
            "lint:\n\tfallow architecture --cycles\n",
            2,
            "--only-rules cycles",
        ),
    ];
    for (name, text, _, _) in files {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let report = run_v4_migration(root, "--write");
    assert_eq!(report["changes"], serde_json::json!([]));
    let notes = report["notes"].as_array().unwrap();
    for (name, text, line, replacement) in files {
        assert_eq!(fs::read_to_string(root.join(name)).unwrap(), text);
        assert!(
            notes
                .iter()
                .filter_map(serde_json::Value::as_str)
                .any(|note| note.starts_with(&format!("{name}:{line}:"))
                    && note.contains(replacement)),
            "{notes:?}"
        );
    }
    assert!(
        notes
            .iter()
            .filter_map(serde_json::Value::as_str)
            .all(|note| !note.starts_with(".github/workflows/test.yml:8:"))
    );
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
    assert!(file["dead_code"]["analysis_identity"].is_object());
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

    // The migration upgrades local extended parents before children.
    for base in [
        r#"{"workspaces":{"packages":["packages/*"]}}"#,
        r#"{"baselines":{"dead_code":"dead.json"}}"#,
        r#"{"duplication":{"mode":"weak"}}"#,
        r#"{"rules":{"unused-exports":"off"}}"#,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("base.json"), base).unwrap();
        fs::write(root.join(".fallowrc.json"), r#"{"extends":"./base.json"}"#).unwrap();
        let output = run(root, &[]);
        assert_eq!(output.code, 0, "{base}: {}", output.stdout);
        let first = parse_json(&output);
        let changed: Vec<&str> = first["changes"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|c| c["path"].as_str())
            .collect();
        assert_eq!(changed, vec!["base.json"], "{base}: {}", output.stdout);
        let second = run(root, &[]);
        assert_eq!(second.code, 0, "{base}: {}", second.stdout);
        assert_eq!(
            parse_json(&second)["changes"],
            serde_json::json!([]),
            "{base}: {}",
            second.stdout
        );
    }
}

fn run_migrate_v4_write(root: &std::path::Path) -> crate::common::CommandOutput {
    run_fallow_raw(&[
        "migrate",
        "v4",
        "--write",
        "--root",
        root.to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
    ])
}

#[test]
fn migrate_v4_notes_old_function_names_of_decorated_members() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("package.json"), r#"{"name":"app","main":"a.ts"}"#).unwrap();
    fs::write(
        root.join("a.ts"),
        "export class A { @Query(() => A) load() {} @Query() save() {} }\n",
    )
    .unwrap();
    fs::write(root.join("b.ts"), "export default [() => 1];\n").unwrap();
    fs::write(
        root.join(".fallowrc.json"),
        r#"{"baselines":{"health":"health.json"}}"#,
    )
    .unwrap();
    let baseline = |path: &str, name: &str| {
        serde_json::json!({
            "kind": "health",
            "file_lines_categories": true,
            "finding_counts": {path: {"complexity_high": {"count": 1}}},
            "identity_finding_counts": {
                format!("{path}\0{name}"): {"complexity_high": {"count": 1}}
            }
        })
        .to_string()
    };
    let is_noted = |root: &Path| {
        let output = run_migrate_v4_write(root);
        assert_eq!(output.code, 0, "{} {}", output.stdout, output.stderr);
        let notes = parse_json(&output)["notes"].to_string();
        notes.contains("health.json can have old function names in 1 file")
            && notes.contains("run `fallow health --save-baseline health.json`")
    };
    for (path, name, noted) in [
        ("a.ts", "<anonymous>", true),
        ("a.ts", "<arrow>", false),
        ("a.ts", "load", true),
        ("a.ts", "save", false),
        ("b.ts", "<arrow>", false),
    ] {
        fs::write(root.join("health.json"), baseline(path, name)).unwrap();
        assert_eq!(is_noted(root), noted, "{path} {name}");
    }

    // The migration of 3.59 writes the version 4 format with the old names.
    fs::write(root.join("health.json"), baseline("a.ts", "<anonymous>")).unwrap();
    assert!(is_noted(root));
    assert!(is_noted(root), "the second run reads the converted file");

    let both = run_fallow_raw(&[
        "migrate",
        "v4",
        "--baseline",
        "health.json",
        "--root",
        root.to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
    ]);
    let notes = parse_json(&both)["notes"].to_string();
    assert_eq!(
        notes.matches("can have old function names").count(),
        1,
        "the config and `--baseline` name one file: {notes}"
    );
}

#[test]
fn migrate_v4_leaves_legacy_health_baseline_without_identities_and_allows_resave() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(root.join("fallow-baselines")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name":"app","main":"src/index.ts"}"#,
    )
    .unwrap();
    fs::write(root.join("src/index.ts"), "export const ok = 1;\n").unwrap();
    fs::write(
        root.join(".fallowrc.json"),
        r#"{"audit":{"healthBaseline":"fallow-baselines/health.json"},"duplicates":{"minTokens":50}}"#,
    )
    .unwrap();
    let legacy_health = r#"{"finding_counts":{"src/index.ts":{"complexity_high":{"count":1}}},"runtime_coverage_findings":[],"target_keys":[]}"#;
    fs::write(root.join("fallow-baselines/health.json"), legacy_health).unwrap();

    let first = run_migrate_v4_write(root);
    assert_eq!(first.code, 0, "{} {}", first.stdout, first.stderr);
    let first_json = parse_json(&first);
    let notes: Vec<&str> = first_json["notes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(serde_json::Value::as_str)
        .collect();
    let health_notes: Vec<&&str> = notes
        .iter()
        .filter(|note| {
            note.contains("fallow-baselines/health.json")
                && (note.contains("v3 health baseline")
                    || note.contains("left it unchanged")
                    || note.contains("unconverted"))
        })
        .collect();
    assert_eq!(health_notes.len(), 1, "{notes:#?}");
    assert!(
        health_notes[0].contains("From the project root, run `fallow health --save-baseline fallow-baselines/health.json`")
            && health_notes[0].contains("--no-baseline"),
        "{notes:#?}"
    );
    assert!(
        !notes.iter().any(|note| note.contains("<path>")),
        "{notes:#?}"
    );
    assert_eq!(
        fs::read_to_string(root.join("fallow-baselines/health.json")).unwrap(),
        legacy_health
    );

    let second = run_migrate_v4_write(root);
    assert_eq!(second.code, 0, "{} {}", second.stdout, second.stderr);
    assert_eq!(parse_json(&second)["changes"], serde_json::json!([]));

    // Execute the printed recovery command from the project root without rewriting its path.
    let resave = Command::new(fallow_bin())
        .current_dir(root)
        .args([
            "health",
            "--save-baseline",
            "fallow-baselines/health.json",
            "--quiet",
        ])
        .env("RUST_LOG", "")
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    assert!(
        resave.status.success(),
        "{} {}",
        String::from_utf8_lossy(&resave.stdout),
        String::from_utf8_lossy(&resave.stderr)
    );
    let saved: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(root.join("fallow-baselines/health.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(saved["version"], 4);
    assert!(saved["health"].is_object());

    let check = run_fallow_raw(&[
        "--root",
        root.to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
    ]);
    assert!(
        check.code == 0 || check.code == 1,
        "code {}: {} {}",
        check.code,
        check.stdout,
        check.stderr
    );
}

#[test]
fn migrate_v4_drops_drifted_duplication_baseline_keys_and_allows_resave() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(root.join(".fallow-baselines")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name":"app","main":"src/index.ts"}"#,
    )
    .unwrap();
    fs::write(
        root.join("src/index.ts"),
        r#"export const start = () => import("./impl");"#,
    )
    .unwrap();
    let sample = "export const surplus = 1;\nexport function process(input: string) {\n  let total = 0;\n  if (input.length > 10) {\n    total += input.length;\n  } else if (input === \"one\") {\n    total += 1;\n  }\n  return total;\n}\n";
    for file in ["src/impl.ts", "src/more.ts"] {
        fs::write(root.join(file), sample).unwrap();
    }
    fs::write(
        root.join(".fallowrc.json"),
        r#"{"entry":["src/index.ts"],"duplicates":{"mode":"weak","minTokens":10,"minLines":3},"baselines":{"dupes":".fallow-baselines/dupes.json"}}"#,
    )
    .unwrap();
    let dupes_path = root.join(".fallow-baselines/dupes.json");
    fs::write(
        &dupes_path,
        r#"{"normalized_clone_fingerprints":["dup:6b4b42b6:2","dup:deadbeef:3"]}"#,
    )
    .unwrap();

    let migrate = || {
        run_fallow_raw(&[
            "migrate",
            "v4",
            "--write",
            "--root",
            root.to_str().unwrap(),
            "--format",
            "json",
            "--quiet",
        ])
    };
    let first = migrate();
    assert_eq!(first.code, 0, "{} {}", first.stdout, first.stderr);
    let first_json = parse_json(&first);
    let notes: Vec<&str> = first_json["notes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(serde_json::Value::as_str)
        .collect();
    assert!(
        notes.iter().any(|note| {
            note.contains(".fallow-baselines/dupes.json")
                && note.contains("dup:deadbeef:3")
                && note.contains("fallow duplication --save-baseline .fallow-baselines/dupes.json")
        }),
        "{notes:#?}"
    );
    assert!(
        !notes.iter().any(|note| note.contains("<path>")),
        "{notes:#?}"
    );

    let upgraded: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&dupes_path).unwrap()).unwrap();
    assert_eq!(upgraded["version"], 4);
    let keys = upgraded["duplication"]["normalized_clone_fingerprints"]
        .as_array()
        .unwrap();
    assert_eq!(keys.len(), 1);
    assert!(keys[0].as_str().unwrap().ends_with("6b4b42b6:2"));

    let second = migrate();
    assert_eq!(second.code, 0, "{} {}", second.stdout, second.stderr);
    assert_eq!(parse_json(&second)["changes"], serde_json::json!([]));

    // Saving over a legacy v3 dupes.json directly also succeeds.
    fs::write(
        &dupes_path,
        r#"{"clone_groups":["src/stale.ts:1-10|src/other.ts:1-10"]}"#,
    )
    .unwrap();
    let resave = run_fallow_raw(&[
        "duplication",
        "--root",
        root.to_str().unwrap(),
        "--save-baseline",
        dupes_path.to_str().unwrap(),
        "--quiet",
    ]);
    assert_eq!(resave.code, 0, "{} {}", resave.stdout, resave.stderr);
    let resaved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&dupes_path).unwrap()).unwrap();
    assert_eq!(resaved["version"], 4);
    assert!(resaved["duplication"].is_object());
}

/// Write two files with one clone group. Return its full v4 key.
pub fn write_clone_pair(root: &std::path::Path) -> String {
    let body = |name: &str| {
        let lines: Vec<String> = (0..14)
            .map(|i| format!("  const v{i} = items.filter((x) => x.id === {i}).length;\n"))
            .collect();
        format!(
            "export function {name}(items) {{\n{}  return v0 + v13;\n}}\n",
            lines.concat()
        )
    };
    fs::create_dir_all(root).unwrap();
    fs::write(root.join("package.json"), r#"{"name":"app","main":"a.js"}"#).unwrap();
    fs::write(
        root.join("a.js"),
        format!("import {{ two }} from './b.js';\ntwo([]);\n{}", body("one")),
    )
    .unwrap();
    fs::write(root.join("b.js"), body("two")).unwrap();
    let report = parse_json(&run_fallow_raw(&[
        "duplication",
        "--root",
        root.to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
    ]));
    assert_eq!(report["findings"].as_array().unwrap().len(), 1);
    let fingerprint = report["findings"][0]["details"]["fingerprint"].as_str();
    format!("{}:2", fingerprint.unwrap())
}

#[test]
fn migrate_v4_omits_unmatched_ignored_clones_and_keeps_the_comments() {
    let extends = "{\n  \"extends\": \"./base.jsonc\"\n}\n";
    let jsonc = "{\n  \"duplicates\": {\n    // Why mild\n    \"mode\": \"mild\",\n    \"ignoredClones\": [\n      // Collision handle\n      \"HANDLE\", // same handle\n      // Deleted code\n      \"dup:deadbeef:2\",\n      // Shared body\n      \"SHORT\"\n    ]\n  }\n}\n";
    let toml = "[duplicates]\n# Why mild\nmode = \"mild\" # same line\n# About the list\nignoredClones = [\n  # Collision handle\n  \"HANDLE\", # same handle\n  # Shared body\n  \"SHORT\",\n  # Deleted code\n  \"dup:deadbeef:2\",\n]\n";
    for (files, edited, root) in [
        (vec![(".fallowrc.jsonc", jsonc)], ".fallowrc.jsonc", "."),
        (vec![("fallow.toml", toml)], "fallow.toml", "."),
        (
            vec![(".fallowrc.json", extends), ("base.jsonc", jsonc)],
            "base.jsonc",
            ".",
        ),
        (
            vec![("packages/app/.fallowrc.jsonc", jsonc)],
            "packages/app/.fallowrc.jsonc",
            "packages/app",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join(root);
        let full = write_clone_pair(&root);
        let short = format!("dup:{}", &full["dup:".len() + 8..]);
        // V3.59 accepts this handle, but it reports the clone of the handle.
        let handle = full.replace(":2", "-2:2");
        for (name, text) in &files {
            let text = text.replace("SHORT", &short).replace("HANDLE", &handle);
            fs::write(dir.path().join(name), text).unwrap();
        }
        let path = root.to_str().unwrap();
        let shown = edited.rsplit('/').next().unwrap();
        let migrate = |options: &[&str]| {
            let args = [&["migrate", "v4", "--root", path, "--quiet"], options].concat();
            let run = run_fallow_raw(&args);
            assert_eq!(run.code, 0, "{edited}: {} {}", run.stdout, run.stderr);
            run
        };
        let prefix = format!("{shown}: omits 2 keys from duplication.ignoredClones (");
        let omitted = |text: &str| {
            text.split_once(&prefix)
                .and_then(|(_, rest)| rest.split_once(')'))
                .is_some_and(|(keys, rest)| {
                    keys == format!("{handle}, dup:deadbeef:2")
                        && rest.contains("fallow duplication --format json --quiet")
                })
        };
        let before = fs::read_to_string(dir.path().join(edited)).unwrap();
        for (options, unchanged) in [
            (&["--format", "human"][..], true),
            (&["--format", "json"], true),
            (&["--write", "--format", "json"], false),
        ] {
            let run = migrate(options);
            assert!(omitted(&run.stdout), "{options:?}: {}", run.stdout);
            let now = fs::read_to_string(dir.path().join(edited)).unwrap();
            assert_eq!(now == before, unchanged, "{options:?}: {now}");
        }

        let migrated = fs::read_to_string(dir.path().join(edited)).unwrap();
        assert!(!migrated.contains("dup:deadbeef"), "{migrated}");
        assert!(!migrated.contains(&handle), "{migrated}");
        let lines: Vec<&str> = migrated.lines().map(str::trim).collect();
        let shared = lines.iter().position(|line| line.ends_with(" Shared body"));
        assert!(
            lines[shared.unwrap() + 1].starts_with(&format!("\"{full}\"")),
            "{migrated}"
        );
        for line in before.lines() {
            if let Some(start) = line.find("# ").or_else(|| line.find("// ")) {
                assert!(
                    migrated.contains(&line[start..]),
                    "lost {line} in {migrated}"
                );
            }
        }

        let run = run_fallow_raw(&["duplication", "--root", path, "--format", "json", "--quiet"]);
        assert_eq!(run.code, 0, "{edited}: {} {}", run.stdout, run.stderr);
        assert_eq!(parse_json(&run)["findings"], serde_json::json!([]));
        let again = migrate(&["--write", "--format", "json"]);
        assert_eq!(parse_json(&again)["changes"], serde_json::json!([]));
        assert!(!again.stdout.contains("omits"), "{}", again.stdout);
    }
}

#[test]
fn migrate_v4_package_baseline_agrees_with_the_shared_config() {
    let keys = r#""duplicates":{"ignoredClones":["SHORT","dup:deadbeef:2"]}"#;
    let baseline = r#""baselines":{"dupes":"dupes.json"}"#;
    // V3 also reads the mode name `exact`, so a v3 parent can have it.
    let exact = r#"{"duplication":{"mode":"exact"}}"#;
    for (base, config) in [
        (None, format!("{{{keys},{baseline}}}")),
        (
            Some(exact),
            format!(r#"{{"extends":"./base.json",{keys},{baseline}}}"#),
        ),
        (
            Some(exact),
            format!(r#"{{"extends":"./base.json",{baseline}}}"#),
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        // The clone is in the shared root only, so the package run cannot see it.
        let short = format!("dup:{}", &write_clone_pair(root)["dup:".len() + 8..]);
        let app = root.join("packages/app");
        fs::create_dir_all(&app).unwrap();
        fs::write(app.join("package.json"), r#"{"name":"lib","main":"i.js"}"#).unwrap();
        fs::write(app.join("i.js"), "export const answer = 42;\n").unwrap();
        let saved = r#"{"normalized_clone_fingerprints":[]}"#;
        fs::write(app.join("dupes.json"), saved).unwrap();
        fs::write(root.join(".fallowrc.json"), config.replace("SHORT", &short)).unwrap();
        if let Some(base) = base {
            fs::write(root.join("base.json"), base).unwrap();
        }

        for path in [app.as_path(), root] {
            let path = path.to_str().unwrap();
            let run = run_fallow_raw(&["migrate", "v4", "--write", "--root", path, "--quiet"]);
            assert_eq!(run.code, 0, "{path}: {} {}", run.stdout, run.stderr);
        }
        let run = run_fallow_raw(&["duplication", "--root", app.to_str().unwrap(), "--quiet"]);
        assert_eq!(run.code, 0, "{config}: {} {}", run.stdout, run.stderr);
    }
}

/// A shared config with the v3 mode name `exact` in its parent. The v4
/// baseline of the shared root records the file set, so the shared migration
/// keeps that file set. A package run can come before or after it.
#[test]
fn migrate_v4_package_baseline_agrees_with_the_recorded_files_of_the_shared_root() {
    for package_first in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let app = root.join("packages/app");
        fs::create_dir_all(&app).unwrap();
        for package in [root, app.as_path()] {
            fs::write(
                package.join("package.json"),
                r#"{"name":"lib","main":"i.js"}"#,
            )
            .unwrap();
            fs::write(package.join("i.js"), "export const answer = 42;\n").unwrap();
        }
        fs::write(
            app.join("dupes.json"),
            r#"{"normalized_clone_fingerprints":[]}"#,
        )
        .unwrap();
        fs::write(
            root.join("base.json"),
            r#"{"duplication":{"mode":"exact"}}"#,
        )
        .unwrap();
        let config = root.join(".fallowrc.json");
        fs::write(&config, r#"{"extends":"./base.json"}"#).unwrap();
        let shared = root.to_str().unwrap();
        let file = root.join("dupes.json");
        let save = [
            "duplication",
            "--root",
            shared,
            "--quiet",
            "--save-baseline",
            file.to_str().unwrap(),
        ];
        let run = run_fallow_raw(&save);
        assert_eq!(run.code, 0, "{} {}", run.stdout, run.stderr);
        let named = r#"{"extends":"./base.json","baselines":{"duplication":"dupes.json"}}"#;
        fs::write(&config, named).unwrap();

        let app = app.to_str().unwrap();
        let order = if package_first {
            [app, shared]
        } else {
            [shared, app]
        };
        for path in order {
            let run = run_fallow_raw(&["migrate", "v4", "--write", "--root", path, "--quiet"]);
            assert_eq!(run.code, 0, "{path}: {} {}", run.stdout, run.stderr);
        }
        for path in order {
            let run = run_fallow_raw(&["duplication", "--root", path, "--quiet"]);
            assert_eq!(run.code, 0, "{path}: {} {}", run.stdout, run.stderr);
        }
    }
}

#[test]
fn migrate_v4_package_run_does_not_stop_on_a_rule_conflict_of_the_shared_config() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let app = root.join("packages/app");
    fs::create_dir_all(&app).unwrap();
    let regression = r#"{"schema_version":1,"fallow_version":"2.0.0","timestamp":"2026-01-01T00:00:00Z","check":{"total_issues":4,"unused_files":4}}"#;
    for (path, text) in [
        (
            root.join("base.json"),
            r#"{"rules":{"test-only-export":"warn"}}"#,
        ),
        (
            root.join(".fallowrc.json"),
            r#"{"extends":"./base.json","baselines":{"dupes":"dupes.json"},"rules":{"test-only-export":"off"}}"#,
        ),
        (app.join("package.json"), r#"{"name":"lib","main":"i.js"}"#),
        (app.join("i.js"), "export const answer = 42;\n"),
        (app.join("fallow-regression.json"), regression),
        (
            app.join("dupes.json"),
            r#"{"normalized_clone_fingerprints":[]}"#,
        ),
    ] {
        fs::write(path, text).unwrap();
    }

    let path = app.to_str().unwrap();
    let args = ["migrate", "v4", "--root", path, "--format", "json"];
    let run = run_fallow_raw(&args);
    assert_eq!(run.code, 0, "{} {}", run.stdout, run.stderr);
    let changes = &parse_json(&run)["changes"];
    for (index, file) in ["fallow-regression.json", "dupes.json"].iter().enumerate() {
        assert_eq!(changes[index]["path"], *file, "{changes}");
    }
}

/// The config of the run is the last one. A key can also be valid only with
/// the settings of a config between the run and the config that has the key.
#[test]
fn migrate_v4_finds_the_clone_of_an_inherited_key_with_the_settings_of_a_child() {
    let child = r#"{"extends":"./base.json","duplicates":{"minTokens":50}}"#;
    let last = r#"{"extends":"./.fallowrc.json","duplicates":{"minTokens":1000}}"#;
    for (name, last) in [(".fallowrc.json", None), ("ci.json", Some(last))] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = root.to_str().unwrap();
        let full = write_clone_pair(root);
        let short = format!("dup:{}", &full["dup:".len() + 8..]);
        let base = format!(
            r#"{{"duplicates":{{"minTokens":1000,"ignoredClones":["dup:deadbeef:2","{short}"]}}}}"#
        );
        fs::write(root.join("base.json"), base).unwrap();
        fs::write(root.join(".fallowrc.json"), child).unwrap();
        if let Some(last) = last {
            fs::write(root.join(name), last).unwrap();
        }

        let config = root.join(name);
        let run = run_fallow_raw(&[
            "migrate",
            "v4",
            "--write",
            "--root",
            path,
            "--config",
            config.to_str().unwrap(),
            "--quiet",
        ]);
        assert_eq!(run.code, 0, "{} {}", run.stdout, run.stderr);
        assert!(
            run.stdout
                .contains("base.json: omits 1 key from duplication.ignoredClones (dup:deadbeef:2)"),
            "{}",
            run.stdout
        );
        let report =
            run_fallow_raw(&["duplication", "--root", path, "--format", "json", "--quiet"]);
        assert_eq!(parse_json(&report)["findings"], serde_json::json!([]));
    }
}

/// V3 analyzes test files also with the mode name `exact`.
#[test]
fn migrate_v4_keeps_the_clone_key_of_test_files_for_each_mode_name() {
    for (base, config) in [
        ("{}", r#"{"extends":"./base.json","duplicates":{KEYS}}"#),
        (r#"{"duplicates":{KEYS}}"#, r#"{"extends":"./base.json"}"#),
        ("{}", r#"{"duplication":{KEYS}}"#),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = root.to_str().unwrap();
        let full = write_clone_pair(root);
        let keys = format!(
            r#""mode":"exact","ignoredClones":["dup:{}"]"#,
            &full["dup:".len() + 8..]
        );
        fs::create_dir(root.join("tests")).unwrap();
        for file in ["a.js", "b.js"] {
            fs::rename(root.join(file), root.join("tests").join(file)).unwrap();
        }
        fs::write(root.join("base.json"), base.replace("KEYS", &keys)).unwrap();
        let entry = root.join(".fallowrc.json");
        fs::write(&entry, config.replace("KEYS", &keys)).unwrap();

        let run = run_fallow_raw(&["migrate", "v4", "--write", "--root", path, "--quiet"]);
        assert_eq!(run.code, 0, "{} {}", run.stdout, run.stderr);
        assert!(!run.stdout.contains(": omits "), "{config}: {}", run.stdout);
        let written = [entry, root.join("base.json")].map(|file| fs::read_to_string(file).unwrap());
        assert!(written.concat().contains(&full), "{written:?}");
    }
}

#[test]
fn migrate_v4_leaves_a_dead_code_baseline_without_source_files_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let path = root.to_str().unwrap();
    write_clone_pair(root);
    fs::write(
        root.join(".fallowrc.json"),
        r#"{"baselines":{"deadCode":"base.json"},"rules":{"unused-exports":"error"}}"#,
    )
    .unwrap();
    let baseline = r#"{"unused_files":["old.js"],"unused_exports":["b.js:x"],"unused_types":[],"unused_dependencies":["left-pad","isbot"],"unused_dev_dependencies":["react-dom"],"identity":null}"#;
    fs::write(root.join("base.json"), baseline).unwrap();

    let args = ["migrate", "v4", "--root", path, "--format", "json"];
    for options in [&[][..], &["--write"]] {
        let run = run_fallow_raw(&[&args, options].concat());
        assert_eq!(run.code, 0, "{} {}", run.stdout, run.stderr);
        for text in [
            "base.json is a v3 dead-code baseline",
            "2 in unused_dependencies, 1 in unused_dev_dependencies",
            "fallow dead-code --save-baseline base.json",
        ] {
            assert!(run.stdout.contains(text), "{}", run.stdout);
        }
    }
    assert_eq!(
        fs::read_to_string(root.join("base.json")).unwrap(),
        baseline
    );

    // The documented step must work on the migrated project.
    fs::remove_file(root.join("base.json")).unwrap();
    let save = run_fallow_raw(&[
        "dead-code",
        "--root",
        path,
        "--save-baseline",
        root.join("base.json").to_str().unwrap(),
        "--quiet",
    ]);
    assert!(
        root.join("base.json").exists(),
        "{} {}",
        save.stdout,
        save.stderr
    );
    let run = run_fallow_raw(&["dead-code", "--root", path, "--quiet"]);
    assert_eq!(run.code, 0, "{} {}", run.stdout, run.stderr);
}

/// The arguments of the last migration command in a load error.
fn printed_migration(message: &str) -> Vec<String> {
    let command = message
        .split('`')
        .rfind(|part| part.starts_with("fallow migrate v4") && part.contains("--baseline"))
        .unwrap_or_else(|| panic!("no migration command: {message}"));
    let mut args = Vec::new();
    let quote = if cfg!(windows) { '"' } else { '\'' };
    for (index, part) in command.split(quote).enumerate() {
        if index % 2 == 1 {
            args.push(part.to_owned());
        } else {
            args.extend(part.split_whitespace().map(str::to_owned));
        }
    }
    args.split_off(1)
}

/// Run `args` with a v3 baseline and follow the printed command in the same
/// directory. The analysis must then read the converted file.
fn follow_printed_migration(cwd: &Path, args: &[&str]) -> CommandOutput {
    let run = |args: &[&str]| {
        run_fallow_raw_in_dir(cwd, &[args, &["--format", "json", "--quiet"]].concat())
    };
    let failed = run(args);
    assert_eq!(failed.code, 2, "{args:?}: {}", failed.stdout);
    let message = parse_json(&failed)["message"].as_str().unwrap().to_owned();
    let printed = printed_migration(&message);
    let printed: Vec<&str> = printed.iter().map(String::as_str).collect();
    let first = run(&printed);
    assert_eq!(first.code, 0, "{message}: {}", first.stdout);
    let again = run(&printed);
    assert_eq!(parse_json(&again)["changes"], serde_json::json!([]));
    let passed = run(args);
    assert_ne!(passed.code, 2, "{args:?}: {message}: {}", passed.stdout);
    passed
}

/// A command option can name a v3 baseline that the config does not name. The
/// load error must print a command that converts this file.
#[test]
fn a_v3_baseline_error_prints_the_command_that_converts_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();
    let root = cwd.join("pkg");
    fs::create_dir(&root).unwrap();
    let full = write_clone_pair(&root);
    let short = format!("dup:{}", &full["dup:".len() + 8..]);
    fs::write(root.join("dead.js"), "export const dead = 1;\n").unwrap();
    for config in [root.join("ci.json"), cwd.join("shared.json")] {
        let settings = r#"{"health":{"maxCyclomatic":9},"duplication":{"minTokens":18}}"#;
        fs::write(config, settings).unwrap();
    }
    let health = r#"{"file_lines_categories":true,"identity_finding_counts":{}}"#;
    let empty_health = r#"{"runtime_coverage_findings":[],"target_keys":[]}"#;
    let duplication = format!(r#"{{"normalized_clone_fingerprints":["{short}"]}}"#);
    let dead_code = r#"{"unused_files":["dead.js"],"unused_exports":[],"unused_types":[],"unused_dependencies":[],"unused_dev_dependencies":[]}"#;
    for (command, content) in [
        ("dead-code", dead_code),
        ("architecture", dead_code),
        ("health", health),
        ("health", empty_health),
        ("duplication", duplication.as_str()),
        ("", dead_code),
    ] {
        for (dir, prefix) in [(cwd, "pkg/"), (root.as_path(), "")] {
            let parent = dir.join("shared.json");
            let configs = [
                None,
                Some(format!("{prefix}ci.json")),
                (dir == cwd).then(|| parent.to_str().unwrap().to_owned()),
            ];
            for config in configs {
                // The migration must not select a file of this name in the
                // working directory.
                fs::write(cwd.join("old base.json"), dead_code).unwrap();
                fs::write(root.join("old base.json"), content).unwrap();
                let file = format!("{prefix}old base.json");
                let mut args = vec!["--baseline", file.as_str()];
                if !command.is_empty() {
                    args.insert(0, command);
                }
                if !prefix.is_empty() {
                    args.extend(["--root", "pkg"]);
                }
                if let Some(config) = &config {
                    args.extend(["--config", config]);
                }
                let passed = follow_printed_migration(dir, &args);
                let other = fs::read_to_string(cwd.join("old base.json")).unwrap();
                assert_eq!(other, dead_code, "{args:?}");
                if matches!(command, "dead-code" | "duplication") {
                    let findings = &parse_json(&passed)["findings"];
                    assert_eq!(findings, &serde_json::json!([]), "{args:?}");
                }
            }
        }
    }
}

/// `migrate v4` of Fallow 3.59 records `tests.ignore: false` in the baseline and
/// does not write it to the config, so v4 refuses the baseline. The settings
/// error must name the second migration, and the migration must repair it.
#[test]
fn a_project_that_fallow_3_migrated_gets_the_command_that_repairs_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_clone_pair(root);
    let config = |tests: &str| {
        let text = format!(
            r#"{{"baselines":{{"duplication":"base.json"}},"duplication":{{"mode":"exact","ignoreSymlinks":false{tests}}}}}"#
        );
        fs::write(root.join(".fallowrc.json"), text).unwrap();
    };
    config(r#","tests":{"ignore":false}"#);
    let save = ["duplication", "--save-baseline", "base.json", "--quiet"];
    let saved = run_fallow_raw_in_dir(root, &save);
    assert_ne!(saved.code, 2, "{}", saved.stderr);
    let before = fs::read_to_string(root.join("base.json")).unwrap();
    config("");
    follow_printed_migration(root, &["duplication"]);

    // The kind of the file comes from the section that has data.
    let null = before.replacen('{', r#"{"dead_code":null,"#, 1);
    fs::write(root.join("base.json"), null).unwrap();
    config("");
    follow_printed_migration(root, &["duplication"]);
}

/// A save keeps the other sections of the file, so it must read a v3 dead-code
/// baseline before it writes. Its error needs the same command.
#[test]
fn a_save_over_a_v3_baseline_prints_the_command_that_converts_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_clone_pair(root);
    for command in ["dead-code", "health"] {
        fs::write(
            root.join("base.json"),
            r#"{"unused_files":[],"unused_exports":[],"unused_types":[],"unused_dependencies":[],"unused_dev_dependencies":[]}"#,
        )
        .unwrap();
        follow_printed_migration(root, &[command, "--save-baseline", "base.json"]);
        let saved = fs::read_to_string(root.join("base.json")).unwrap();
        let saved: serde_json::Value = serde_json::from_str(&saved).unwrap();
        assert!(saved["dead_code"].is_object(), "{command}: {saved}");
    }
}

/// The migration refuses a path with a `..` step, so the advice resolves it.
/// The second file is in the format that `fallow@3 migrate v4` writes.
#[test]
fn a_prune_of_a_v3_baseline_prints_the_command_that_converts_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_clone_pair(root);
    fs::create_dir(root.join("ci")).unwrap();
    let v3 = r#"{"unused_files":[],"unused_exports":[],"unused_types":[],"unused_dependencies":[],"unused_dev_dependencies":[]}"#;
    let early = r#"{"version":4,"deadCode":{"settings":{"mode":"dead-code","production":false,"typeAware":false,"thresholds":{"includeEntryExports":false}},"identity":"dc1","unused_files":[],"unused_exports":[],"unused_types":[],"unused_dependencies":[],"unused_dev_dependencies":[]}}"#;
    let file = root.join("ci/../base.json");
    let prune = [
        "config",
        "baselines",
        "prune",
        "--dead-code-baseline",
        "base.json",
    ];
    for content in [v3, early] {
        fs::write(root.join("base.json"), content).unwrap();
        let refused = run_fallow_raw_in_dir(root, &prune);
        assert_eq!(refused.code, 2, "{}", refused.stdout);
        let text = format!("{}{}", refused.stdout, refused.stderr);
        let expected = ["migrate", "v4", "--baseline", "base.json", "--write"];
        assert_eq!(printed_migration(&text), expected, "{text}");
        follow_printed_migration(root, &["dead-code", "--baseline", file.to_str().unwrap()]);
        let pruned = run_fallow_raw_in_dir(root, &prune);
        assert_ne!(pruned.code, 2, "{}{}", pruned.stdout, pruned.stderr);
    }
}

/// `audit --staged` reads a temporary copy of the index. The advice must name
/// the file in the checkout.
#[test]
fn a_staged_audit_with_a_v3_baseline_prints_a_command_for_the_checkout() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_clone_pair(root);
    let health = r#"{"file_lines_categories":true,"identity_finding_counts":{}}"#;
    fs::write(root.join("base.json"), health).unwrap();
    git(root, &["init", "-q"]);
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "first"]);
    fs::write(root.join("new.js"), "console.log(2);\n").unwrap();
    git(root, &["add", "-A"]);
    let args = ["audit", "--staged", "--health-baseline", "base.json"];
    let failed = run_fallow_raw_in_dir(root, &args);
    assert_eq!(failed.code, 2, "{}", failed.stdout);
    assert!(
        failed.stderr.contains("Then stage the file."),
        "{}",
        failed.stderr
    );
    let printed = printed_migration(&failed.stderr);
    assert_eq!(
        printed,
        ["migrate", "v4", "--baseline", "base.json", "--write"]
    );
    let printed: Vec<&str> = printed.iter().map(String::as_str).collect();
    assert_eq!(run_fallow_raw_in_dir(root, &printed).code, 0);
    git(root, &["add", "base.json"]);
    let passed = run_fallow_raw_in_dir(root, &args);
    assert_ne!(passed.code, 2, "{}", passed.stderr);
}

/// The migration reads only files in the project root, so the advice for
/// another file starts with a move.
#[test]
fn a_v3_baseline_outside_the_root_gets_advice_that_works() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("pkg");
    fs::create_dir(&root).unwrap();
    write_clone_pair(&root);
    let outside = dir.path().join("base.json");
    fs::write(
        &outside,
        r#"{"unused_files":[],"unused_exports":[],"unused_types":[],"unused_dependencies":[],"unused_dev_dependencies":[]}"#,
    )
    .unwrap();
    let args = [
        "dead-code",
        "--baseline",
        "../base.json",
        "--format",
        "json",
        "--quiet",
    ];
    let failed = run_fallow_raw_in_dir(&root, &args);
    assert_eq!(failed.code, 2, "{}", failed.stdout);
    let message = parse_json(&failed)["message"].as_str().unwrap().to_owned();
    assert!(
        message.contains("Move the file to the project root"),
        "{message}"
    );
    fs::rename(&outside, root.join("base.json")).unwrap();
    let printed = printed_migration(&message);
    let printed: Vec<&str> = printed.iter().map(String::as_str).collect();
    let migrated = run_fallow_raw_in_dir(&root, &printed);
    assert_eq!(migrated.code, 0, "{}", migrated.stderr);
    fs::rename(root.join("base.json"), &outside).unwrap();
    let passed = run_fallow_raw_in_dir(&root, &args);
    assert_ne!(passed.code, 2, "{}", passed.stdout);
}

#[test]
fn migrate_v4_refuses_a_named_file_that_is_no_baseline() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_clone_pair(root);
    fs::write(root.join("data.json"), r#"{"unused_files":["a.js"]}"#).unwrap();
    let run = run_fallow_raw(&[
        "migrate",
        "v4",
        "--write",
        "--root",
        root.to_str().unwrap(),
        "--baseline",
        "data.json",
        "--quiet",
    ]);
    assert_eq!(run.code, 2, "{}", run.stdout);
    assert!(
        run.stderr.contains("data.json: Expected a Fallow baseline"),
        "{}",
        run.stderr
    );
}

#[test]
fn migrate_v4_omits_unparsed_collision_clone_keys_and_refuses_ambiguous_legacy_shapes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(root.join(".fallow-baselines")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name":"app","main":"src/index.ts"}"#,
    )
    .unwrap();
    fs::write(root.join("src/index.ts"), "export const answer = 42;\n").unwrap();
    fs::write(
        root.join(".fallowrc.json"),
        r#"{"entry":["src/index.ts"],"baselines":{"dupes":".fallow-baselines/dupes.json"}}"#,
    )
    .unwrap();
    let dupes_path = root.join(".fallow-baselines/dupes.json");
    fs::write(
        &dupes_path,
        r#"{"normalized_clone_fingerprints":["dup:c77b3abb6f87acd9-r1:2"]}"#,
    )
    .unwrap();

    let first = run_fallow_raw(&[
        "migrate",
        "v4",
        "--write",
        "--root",
        root.to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(first.code, 0, "{} {}", first.stdout, first.stderr);
    let upgraded: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&dupes_path).unwrap()).unwrap();
    assert_eq!(upgraded["version"], 4);
    assert_eq!(
        upgraded["duplication"]["normalized_clone_fingerprints"],
        serde_json::json!([])
    );

    // An all-dropped upgraded baseline loads cleanly during duplication analysis.
    let dup_run = Command::new(fallow_bin())
        .current_dir(root)
        .args(["duplication", "--format", "json", "--quiet"])
        .env("RUST_LOG", "")
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    assert!(
        dup_run.status.success(),
        "{} {}",
        String::from_utf8_lossy(&dup_run.stdout),
        String::from_utf8_lossy(&dup_run.stderr)
    );

    let second = run_fallow_raw(&[
        "migrate",
        "v4",
        "--write",
        "--root",
        root.to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(second.code, 0, "{} {}", second.stdout, second.stderr);
    assert_eq!(parse_json(&second)["changes"], serde_json::json!([]));

    // Mixed-kind payloads configured as dupes must be refused without overwriting.
    let mixed_dir = tempfile::tempdir().unwrap();
    let mixed_root = mixed_dir.path();
    fs::create_dir_all(mixed_root.join("src")).unwrap();
    fs::write(
        mixed_root.join("package.json"),
        r#"{"name":"app","main":"src/index.ts"}"#,
    )
    .unwrap();
    fs::write(mixed_root.join("src/index.ts"), "export const ok = 1;\n").unwrap();
    fs::write(
        mixed_root.join(".fallowrc.json"),
        r#"{"entry":["src/index.ts"],"baselines":{"dupes":"ambiguous.json"}}"#,
    )
    .unwrap();
    let ambiguous_body = r#"{"kind":"health","finding_counts":{},"clone_groups":["stale"]}"#;
    fs::write(mixed_root.join("ambiguous.json"), ambiguous_body).unwrap();
    let mixed_run = run_fallow_raw(&[
        "migrate",
        "v4",
        "--write",
        "--root",
        mixed_root.to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(
        mixed_run.code, 2,
        "{} {}",
        mixed_run.stdout, mixed_run.stderr
    );
    assert_eq!(
        fs::read_to_string(mixed_root.join("ambiguous.json")).unwrap(),
        ambiguous_body
    );
}

fn setup_duplication_matrix_project(
    files: [&str; 2],
    config: &serde_json::Value,
    baseline: Option<&str>,
) -> tempfile::TempDir {
    let clone_code = "\
export function computeScore(items: number[]): number {
  let total = 0;
  for (const item of items) {
    if (item > 10) {
      total += item * 2;
    } else if (item > 0) {
      total += item;
    } else {
      total -= 1;
    }
  }
  return total;
}
";
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("package.json"), r#"{"name":"matrix"}"#).unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(root.join("tests")).unwrap();
    fs::write(root.join("src/index.ts"), "export const ok = 1;\n").unwrap();
    for file in files {
        fs::write(root.join(file), clone_code).unwrap();
    }
    fs::write(root.join(".fallowrc.json"), config.to_string()).unwrap();
    if let Some(body) = baseline {
        fs::write(root.join("dup.json"), body).unwrap();
    }
    dir
}

/// Matrix: (`tests/` vs `*.test.ts`) x (default `ignoreDefaults` vs `ignoreDefaults: false`),
/// verifying both threshold gates and converted duplication baselines preserve v3 semantics.
#[test]
fn migrate_v4_preserves_duplication_test_file_matrix_for_gates_and_baselines() {
    let run_dupes = |root: &std::path::Path| {
        run_fallow_raw(&[
            "duplication",
            "--root",
            root.to_str().unwrap(),
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ])
    };
    let clone_count = |run: &crate::common::CommandOutput| {
        let report = parse_json(run);
        report["stats"]["clone_groups"]
            .as_u64()
            .unwrap_or_else(|| panic!("missing stats.clone_groups (code={}): {report}", run.code))
    };

    for (files, ignore_defaults_false, expect_detected) in [
        (["tests/a.ts", "tests/b.ts"], false, true),
        (["src/a.test.ts", "src/b.test.ts"], false, false),
        (["tests/a.ts", "tests/b.ts"], true, true),
        (["src/a.test.ts", "src/b.test.ts"], true, true),
    ] {
        // 1. Threshold gate case
        let mut dup_cfg = serde_json::json!({ "minTokens": 10, "minLines": 3, "threshold": 1.0 });
        if ignore_defaults_false {
            dup_cfg["ignoreDefaults"] = serde_json::json!(false);
        }
        let dir = setup_duplication_matrix_project(
            files,
            &serde_json::json!({ "duplicates": dup_cfg }),
            None,
        );
        let root = dir.path();
        let mig = run_fallow_raw(&["migrate", "v4", "--write", "--root", root.to_str().unwrap()]);
        assert_eq!(mig.code, 0, "{files:?}: {}", mig.stderr);

        let run = run_dupes(root);
        let groups = clone_count(&run);
        assert_eq!(
            groups > 0,
            expect_detected,
            "{files:?} ignoreDefaults={ignore_defaults_false}"
        );
        assert_eq!(
            run.code,
            i32::from(expect_detected),
            "{files:?} threshold gate"
        );

        // 2. Converted duplication baseline case (no settings mismatch on subsequent run)
        let mut dup_cfg = serde_json::json!({ "minTokens": 10, "minLines": 3 });
        if ignore_defaults_false {
            dup_cfg["ignoreDefaults"] = serde_json::json!(false);
        }
        let dir = setup_duplication_matrix_project(
            files,
            &serde_json::json!({ "duplicates": dup_cfg, "baselines": { "dupes": "dup.json" } }),
            Some(r#"{"clone_groups":[]}"#),
        );
        let root = dir.path();
        let mig = run_fallow_raw(&["migrate", "v4", "--write", "--root", root.to_str().unwrap()]);
        assert_eq!(mig.code, 0, "baseline {files:?}: {}", mig.stderr);

        let run = run_dupes(root);
        assert_ne!(run.code, 2, "baseline {files:?}: {}", run.stderr);
        assert_eq!(clone_count(&run) > 0, expect_detected, "baseline {files:?}");
    }

    // Only matching v3 test patterns are added to duplication.ignore, so the next run
    // reports no duplication-ignore-unmatched diagnostic and a second migration stays clean.
    let dir = setup_duplication_matrix_project(
        ["src/a.spec.ts", "src/b.spec.ts"],
        &serde_json::json!({ "duplicates": { "minTokens": 10, "minLines": 3, "threshold": 1.0 } }),
        None,
    );
    let root = dir.path();
    let mig = run_fallow_raw(&["migrate", "v4", "--write", "--root", root.to_str().unwrap()]);
    assert_eq!(mig.code, 0, "spec-only migrate: {}", mig.stderr);
    let migrated_cfg: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(root.join(".fallowrc.json")).unwrap()).unwrap();
    assert_eq!(
        migrated_cfg["duplication"]["ignore"],
        serde_json::json!(["**/*.spec.*"])
    );
    let dead_code_diags = |root: &std::path::Path| -> Vec<serde_json::Value> {
        let out = run_fallow_raw(&[
            "dead-code",
            "--root",
            root.to_str().unwrap(),
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ]);
        parse_json(&out)["workspace_diagnostics"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|d| d["kind"] == "duplication-ignore-unmatched")
            .collect()
    };
    assert!(
        dead_code_diags(root).is_empty(),
        "migrated ignore list must not trigger duplication-ignore-unmatched"
    );
    let second = parse_json(&run_fallow_raw(&[
        "migrate",
        "v4",
        "--format",
        "json",
        "--quiet",
        "--root",
        root.to_str().unwrap(),
    ]));
    assert!(
        second["changes"].as_array().unwrap().is_empty(),
        "second migrate should be clean: {second}"
    );
    // Positive control: adding an unmatched glob produces duplication-ignore-unmatched.
    let mut with_dead = migrated_cfg;
    with_dead["duplication"]["ignore"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!("**/__mocks__/**"));
    fs::write(root.join(".fallowrc.json"), with_dead.to_string()).unwrap();
    assert!(
        !dead_code_diags(root).is_empty(),
        "unmatched glob positive control must report duplication-ignore-unmatched"
    );
}

#[test]
fn migrate_from_jscpd_scans_project_root_not_config_parent() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(root.join("configs")).unwrap();
    fs::write(root.join("src/a.spec.ts"), "export const x = 1;\n").unwrap();
    fs::write(root.join(".jscpd.json"), r#"{"threshold": 5}"#).unwrap();
    fs::write(root.join("configs/jscpd.json"), r#"{"threshold": 5}"#).unwrap();

    for from_arg in [".jscpd.json", "configs/jscpd.json"] {
        let out = run_fallow_raw_in_dir(
            root,
            &[
                "migrate",
                "--dry-run",
                "--from",
                from_arg,
                "--format",
                "json",
            ],
        );
        assert_eq!(out.code, 0, "{from_arg}: {} {}", out.stdout, out.stderr);
        let warning_text = format!("{}{}", out.stdout, out.stderr);
        assert!(
            warning_text.contains("**/*.spec.*"),
            "{from_arg} should suggest matching **/*.spec.*: {warning_text}"
        );
        assert!(
            !warning_text.contains("**/*.test.*") && !warning_text.contains("**/__mocks__/**"),
            "{from_arg} must not suggest unmatched patterns: {warning_text}"
        );
    }
}

#[test]
fn migrate_v4_inherited_exact_mode_keeps_child_tests_ignore_false_in_converted_baseline() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name":"app","main":"src/index.ts"}"#,
    )
    .unwrap();
    fs::write(root.join("src/index.ts"), "export const ok = 1;\n").unwrap();
    fs::write(
        root.join("base.json"),
        r#"{"duplication":{"mode":"exact","ignoreSymlinks":false}}"#,
    )
    .unwrap();
    fs::write(
        root.join(".fallowrc.json"),
        r#"{"extends":["./base.json"],"duplicates":{"ignoreDefaults":false},"baselines":{"dupes":"dup.json"}}"#,
    )
    .unwrap();
    fs::write(root.join("dup.json"), r#"{"clone_groups":[]}"#).unwrap();

    let mig = run_fallow_raw(&[
        "migrate",
        "v4",
        "--write",
        "--root",
        root.to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(mig.code, 0, "{} {}", mig.stdout, mig.stderr);

    let baseline: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(root.join("dup.json")).unwrap()).unwrap();
    assert_eq!(
        baseline["duplication"]["settings"]["thresholds"]["tests"]["ignore"],
        false
    );

    let run = run_fallow_raw(&[
        "duplication",
        "--root",
        root.to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(run.code, 0, "{} {}", run.stdout, run.stderr);
}

#[test]
fn migrate_v4_upgrades_chained_local_toml_extends_and_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join(".config")).unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/index.ts"), "export const ok = 1;\n").unwrap();
    fs::write(
        root.join(".config/grandparent.toml"),
        "[rules]\nunused-exports = \"warn\"\n",
    )
    .unwrap();
    fs::write(
        root.join(".config/fallow.toml"),
        "extends = [\"./grandparent.toml\"]\n\n[duplicates]\nminTokens = 60\n",
    )
    .unwrap();
    fs::write(
        root.join("fallow.toml"),
        "extends = [\"./.config/fallow.toml\"]\n\n[rules]\nunused-files = \"off\"\n",
    )
    .unwrap();

    let first = run_migrate_v4_write(root);
    assert_eq!(first.code, 0, "{} {}", first.stdout, first.stderr);
    let first_json = parse_json(&first);
    let changed: Vec<&str> = first_json["changes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["path"].as_str())
        .collect();
    assert_eq!(
        changed,
        vec![
            ".config/grandparent.toml",
            ".config/fallow.toml",
            "fallow.toml"
        ]
    );

    let second = run_migrate_v4_write(root);
    assert_eq!(second.code, 0, "{} {}", second.stdout, second.stderr);
    assert_eq!(parse_json(&second)["changes"], serde_json::json!([]));

    let check = run_fallow_raw(&[
        "--root",
        root.to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
    ]);
    assert!(
        check.code == 0 || check.code == 1,
        "code {}: {} {}",
        check.code,
        check.stdout,
        check.stderr
    );
}

#[test]
fn migrate_v4_reports_secondary_config_hints() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    fs::write(
        root.join(".fallowrc.json"),
        r#"{"rules":{"unused-exports":"warn"}}"#,
    )
    .unwrap();
    fs::write(
        root.join(".fallowrc.pr.json"),
        r#"{"duplicates":{"minTokens":40}}"#,
    )
    .unwrap();
    fs::write(
        root.join("fallow-prod.json"),
        r#"{"rules":{"unused-files":"error"}}"#,
    )
    .unwrap();
    fs::write(
        root.join(".fallowrc.clean.json"),
        r#"{"rules":{"unused-file":"warn"}}"#,
    )
    .unwrap();
    fs::write(
        root.join(".fallowrc.eslint.json"),
        r#"{"rules":{"no-console":"error"}}"#,
    )
    .unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name":"app","scripts":{"check:prod":"fallow --config fallow-prod.json"}}"#,
    )
    .unwrap();

    let preview = run_fallow_raw(&[
        "migrate",
        "v4",
        "--root",
        root.to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(preview.code, 0, "{} {}", preview.stdout, preview.stderr);
    let json = parse_json(&preview);
    let notes: Vec<&str> = json["notes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(serde_json::Value::as_str)
        .collect();

    assert!(
        notes
            .iter()
            .any(|n| n.contains("Secondary config .fallowrc.pr.json")
                && n.contains("fallow migrate v4 --write --config .fallowrc.pr.json")),
        "{notes:#?}"
    );
    assert!(
        notes
            .iter()
            .any(|n| n.contains("Secondary config fallow-prod.json")
                && n.contains("fallow migrate v4 --write --config fallow-prod.json")),
        "{notes:#?}"
    );
    assert!(
        !notes.iter().any(|n| n.contains(".fallowrc.clean.json")),
        "{notes:#?}"
    );
    assert!(
        !notes.iter().any(|n| n.contains(".fallowrc.eslint.json")),
        "{notes:#?}"
    );
}

#[test]
fn migrate_v4_reports_child_config_hints() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for sub in [
        "packages/app",
        "packages/lib",
        "packages/clean",
        "packages/hidden",
        "packages/precedence",
        "node_modules/ignored-pkg",
    ] {
        fs::create_dir_all(root.join(sub)).unwrap();
    }

    fs::write(
        root.join(".fallowrc.json"),
        r#"{"rules":{"unused-exports":"warn"}}"#,
    )
    .unwrap();
    fs::write(
        root.join("packages/app/fallow.toml"),
        "[rules]\nunused-exports = \"warn\"\n",
    )
    .unwrap();
    fs::write(
        root.join("packages/lib/.fallowrc.json"),
        r#"{"duplicates":{"mode":"weak"}}"#,
    )
    .unwrap();
    fs::write(
        root.join("packages/clean/.fallowrc.json"),
        r#"{"rules":{"unused-file":"warn"}}"#,
    )
    .unwrap();
    fs::write(
        root.join("packages/hidden/.fallow.toml"),
        "[rules]\nunused-exports = \"warn\"\n",
    )
    .unwrap();
    fs::write(
        root.join("packages/precedence/.fallowrc.json"),
        r#"{"rules":{"unused-file":"warn"}}"#,
    )
    .unwrap();
    fs::write(
        root.join("packages/precedence/fallow.toml"),
        "[rules]\nunused-exports = \"warn\"\n",
    )
    .unwrap();
    fs::write(
        root.join("node_modules/ignored-pkg/fallow.toml"),
        "[rules]\nunused-exports = \"warn\"\n",
    )
    .unwrap();

    let preview = run_fallow_raw(&[
        "migrate",
        "v4",
        "--root",
        root.to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(preview.code, 0, "{} {}", preview.stdout, preview.stderr);
    let json = parse_json(&preview);
    let notes: Vec<&str> = json["notes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(serde_json::Value::as_str)
        .collect();

    assert!(
        notes.iter().any(|n| n.contains("packages/app/fallow.toml")
            && n.contains("packages/hidden/.fallow.toml")
            && n.contains("packages/lib/.fallowrc.json")
            && n.contains("fallow migrate v4 --write --root packages/app")
            && n.contains("fallow migrate v4 --write --root packages/hidden")
            && n.contains("fallow migrate v4 --write --root packages/lib")),
        "{notes:#?}"
    );
    assert!(
        !notes.iter().any(|n| n.contains("packages/clean")),
        "{notes:#?}"
    );
    assert!(
        !notes.iter().any(|n| n.contains("packages/precedence")),
        "{notes:#?}"
    );
    assert!(
        !notes.iter().any(|n| n.contains("ignored-pkg")),
        "{notes:#?}"
    );
}

#[test]
fn migrate_v4_reports_task_runner_and_github_action_version_hints() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join(".github/workflows")).unwrap();
    fs::write(
        root.join("ci-mise.json"),
        r#"{"rules":{"unused-exports":"warn"}}"#,
    )
    .unwrap();
    fs::write(
        root.join("ci-just.json"),
        r#"{"rules":{"unused-files":"warn"}}"#,
    )
    .unwrap();
    fs::write(
        root.join("mise.toml"),
        "# run = \"fallow dupes\"\n[tasks.dupes]\ndescription = \"Replaces fallow dupes\"\nrun = \"fallow dupes\"\n[tasks.ci]\nrun = \"fallow --config ci-mise.json\" # fallow dupes\n",
    )
    .unwrap();
    fs::write(
        root.join("justfile"),
        "# @fallow dupes\ncheck:\n  @fallow dupes\nci:\n  @fallow --config ci-just.json\n",
    )
    .unwrap();
    fs::write(
        root.join(".github/workflows/ci.yml"),
        "jobs:\n  check:\n    steps:\n      - uses: fallow-rs/fallow@v3\n        with:\n          version: 3.20.0\n      - uses: fallow-rs/fallow@v3.59.0\n",
    )
    .unwrap();

    let preview = run_fallow_raw(&[
        "migrate",
        "v4",
        "--root",
        root.to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(preview.code, 0, "{} {}", preview.stdout, preview.stderr);
    let json = parse_json(&preview);
    let notes: Vec<&str> = json["notes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(serde_json::Value::as_str)
        .collect();

    assert!(
        notes
            .iter()
            .any(|n| n.contains("mise.toml:4:") && n.contains("fallow duplication")),
        "{notes:#?}"
    );
    assert!(
        !notes.iter().any(|n| n.contains("mise.toml:1:")
            || n.contains("mise.toml:3:")
            || n.contains("mise.toml:6:")),
        "{notes:#?}"
    );
    assert!(
        notes
            .iter()
            .any(|n| n.contains("justfile:3:") && n.contains("fallow duplication")),
        "{notes:#?}"
    );
    assert!(
        !notes.iter().any(|n| n.contains("justfile:1:")),
        "{notes:#?}"
    );
    assert!(
        notes
            .iter()
            .any(|n| n.contains("Secondary config ci-mise.json")
                && n.contains("fallow migrate v4 --write --config ci-mise.json")),
        "{notes:#?}"
    );
    assert!(
        notes
            .iter()
            .any(|n| n.contains("Secondary config ci-just.json")
                && n.contains("fallow migrate v4 --write --config ci-just.json")),
        "{notes:#?}"
    );
    assert!(
        notes.iter().any(|n| n.contains(".github/workflows/ci.yml:4:")
            && n.contains("fallow-rs/fallow@v4")),
        "{notes:#?}"
    );
    assert!(
        notes
            .iter()
            .any(|n| n.contains(".github/workflows/ci.yml:6:") && n.contains("version: 3.20.0")),
        "{notes:#?}"
    );
    assert!(
        notes
            .iter()
            .any(|n| n.contains(".github/workflows/ci.yml:7:")
                && n.contains("fallow-rs/fallow@v3.59.0")
                && n.contains("fallow-rs/fallow@v4")),
        "{notes:#?}"
    );
}

#[test]
fn migrate_v4_extends_containment_normalization_and_overrides() {
    // Outside-root parent is refused before reading (invalid JSON never leaks a parse error).
    {
        let outer = tempfile::tempdir().unwrap();
        let project = outer.path().join("project");
        fs::create_dir_all(&project).unwrap();
        fs::write(outer.path().join("outside.json"), "{{{ not valid json").unwrap();
        fs::write(
            project.join(".fallowrc.json"),
            r#"{"extends":"../outside.json"}"#,
        )
        .unwrap();
        let out = run_migrate_v4_write(&project);
        assert_eq!(out.code, 2, "{} {}", out.stdout, out.stderr);
        assert!(out.stdout.contains("outside the project"), "{}", out.stdout);
    }

    // Weak parent + strict child preserves child's effective string normalization.
    {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("base.json"), r#"{"duplicates":{"mode":"weak"}}"#).unwrap();
        fs::write(
            root.join(".fallowrc.json"),
            r#"{"extends":"./base.json","duplicates":{"mode":"strict"}}"#,
        )
        .unwrap();
        let out = run_migrate_v4_write(root);
        assert_eq!(out.code, 0, "{} {}", out.stdout, out.stderr);
        let base: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(root.join("base.json")).unwrap()).unwrap();
        let child: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(root.join(".fallowrc.json")).unwrap())
                .unwrap();
        assert_eq!(base["duplication"]["mode"], "exact");
        assert_eq!(
            base["duplication"]["normalization"]["ignoreStringValues"],
            true
        );
        assert_eq!(child["duplication"]["mode"], "exact");
        assert_eq!(
            child["duplication"]["normalization"]["ignoreStringValues"],
            false
        );
        let second = run_migrate_v4_write(root);
        assert_eq!(second.code, 0, "{} {}", second.stdout, second.stderr);
        assert_eq!(parse_json(&second)["changes"], serde_json::json!([]));
    }

    // Parent and child overriding renamed rules and baseline keys do not conflict.
    {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(
            root.join("base.json"),
            r#"{"rules":{"unused-exports":"warn"},"baselines":{"deadCode":"base.json"}}"#,
        )
        .unwrap();
        fs::write(
            root.join(".fallowrc.json"),
            r#"{"extends":"./base.json","rules":{"unused-exports":"error"},"baselines":{"deadCode":"child.json"}}"#,
        )
        .unwrap();
        let out = run_migrate_v4_write(root);
        assert_eq!(out.code, 0, "{} {}", out.stdout, out.stderr);
        let base: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(root.join("base.json")).unwrap()).unwrap();
        let child: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(root.join(".fallowrc.json")).unwrap())
                .unwrap();
        assert_eq!(base["rules"]["unused-export"], "warn");
        assert_eq!(base["baselines"]["deadCode"], "base.json");
        assert_eq!(child["rules"]["unused-export"], "error");
        assert_eq!(child["baselines"]["deadCode"], "child.json");
    }
}

#[test]
fn migrate_v4_extends_extensionless_toml_version_floor_and_regression_collision() {
    // Extensionless TOML parent upgrades as TOML matching config discovery.
    {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("base"), "[rules]\nunused-exports = \"warn\"\n").unwrap();
        fs::write(root.join(".fallowrc.json"), r#"{"extends":"./base"}"#).unwrap();
        let out = run_migrate_v4_write(root);
        assert_eq!(out.code, 0, "{} {}", out.stdout, out.stderr);
        let upgraded = fs::read_to_string(root.join("base")).unwrap();
        assert!(upgraded.contains("unused-export = \"warn\""), "{upgraded}");
    }

    // Already-upgraded parent with duplication.tests.ignore sets the 4.0 version floor.
    {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(
            root.join("base.json"),
            r#"{"duplication":{"mode":"exact","tests":{"ignore":false}}}"#,
        )
        .unwrap();
        fs::write(root.join(".fallowrc.json"), r#"{"extends":"./base.json"}"#).unwrap();
        let preview = run_fallow_raw(&[
            "migrate",
            "v4",
            "--root",
            root.to_str().unwrap(),
            "--format",
            "json",
            "--quiet",
        ]);
        assert_eq!(preview.code, 0, "{} {}", preview.stdout, preview.stderr);
        let notes: Vec<String> = parse_json(&preview)["notes"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect();
        assert!(
            notes
                .iter()
                .any(|n| n.contains("fallow 4.0 and later")
                    && n.contains("duplication.tests.ignore")),
            "{notes:#?}"
        );
        assert!(
            !notes.iter().any(|n| n.contains("fallow 3.59 and later")),
            "{notes:#?}"
        );
    }

    // Conflicting embedded regression.baseline in parent and child names both files.
    {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(
            root.join("base.json"),
            r#"{"regression":{"baseline":{"totalIssues":1}}}"#,
        )
        .unwrap();
        fs::write(
            root.join(".fallowrc.json"),
            r#"{"extends":"./base.json","regression":{"baseline":{"totalIssues":2}}}"#,
        )
        .unwrap();
        let out = run_migrate_v4_write(root);
        assert_eq!(out.code, 2, "{} {}", out.stdout, out.stderr);
        assert!(
            out.stdout.contains("base.json")
                && out.stdout.contains(".fallowrc.json")
                && out.stdout.contains("fallow-regression.json"),
            "{}",
            out.stdout
        );
    }
}

#[test]
fn migrate_dry_run_format_json_emits_strict_json_without_comments() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("knip.json"), r#"{"entry":["src/index.ts"]}"#).unwrap();

    let json_out = run_fallow_raw(&[
        "migrate",
        "--dry-run",
        "--format",
        "json",
        "--root",
        root.to_str().unwrap(),
    ]);
    assert_eq!(
        json_out.code, 0,
        "stdout: {}\nstderr: {}",
        json_out.stdout, json_out.stderr
    );
    let parsed: serde_json::Value = serde_json::from_str(&json_out.stdout).unwrap_or_else(|err| {
        panic!(
            "migrate --dry-run --format json must emit strict JSON ({err}):\n{}",
            json_out.stdout
        )
    });
    assert_eq!(parsed["entry"], serde_json::json!(["src/index.ts"]));
    assert!(parsed.get("$schema").is_some(), "{parsed}");
    assert!(!json_out.stdout.contains("// Migrated from"));

    let jsonc_out = run_fallow_raw(&["migrate", "--dry-run", "--root", root.to_str().unwrap()]);
    assert_eq!(
        jsonc_out.code, 0,
        "stdout: {}\nstderr: {}",
        jsonc_out.stdout, jsonc_out.stderr
    );
    assert!(
        jsonc_out.stdout.contains("// Migrated from knip.json"),
        "default preview must preserve JSONC comment:\n{}",
        jsonc_out.stdout
    );
}

#[test]
fn migrate_dry_run_format_json_empty_root_emits_json_error_envelope() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    let out = run_fallow_raw(&[
        "migrate",
        "--dry-run",
        "--format",
        "json",
        "--root",
        root.to_str().unwrap(),
    ]);
    assert_eq!(
        out.code, 2,
        "stdout: {}\nstderr: {}",
        out.stdout, out.stderr
    );
    let json: serde_json::Value = serde_json::from_str(&out.stdout).unwrap_or_else(|err| {
        panic!(
            "migrate --dry-run --format json must emit a JSON error envelope on stdout ({err}):\nstdout: {}\nstderr: {}",
            out.stdout, out.stderr
        )
    });
    assert_eq!(json["error"], true, "{json}");
    assert_eq!(json["exit_code"], 2, "{json}");
    assert!(
        json["message"]
            .as_str()
            .is_some_and(|m| m.contains("No knip, jscpd, or stylelint configuration found")),
        "{json}"
    );
}

fn write_production_baseline_fixture(
    root: &std::path::Path,
    config_json: &str,
    scope_reasons: Option<&[&str]>,
) {
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name":"app","type":"module","main":"src/index.js"}"#,
    )
    .unwrap();
    fs::write(
        root.join("src/index.js"),
        "export function run() { return 1; }\n",
    )
    .unwrap();
    fs::write(root.join(".fallowrc.json"), config_json).unwrap();

    let mut dead_code = serde_json::json!({
        "unused_files": [],
        "unused_exports": [],
        "unused_types": [],
        "unused_dependencies": [],
        "unused_dev_dependencies": []
    });
    let mut dupes = serde_json::json!({
        "kind": "dupes",
        "normalized_clone_fingerprints": []
    });
    let mut health = serde_json::json!({
        "kind": "health",
        "identity_finding_counts": {}
    });
    if let Some(reasons) = scope_reasons {
        dead_code["scope_reasons"] = serde_json::json!(reasons);
        dupes["scope_reasons"] = serde_json::json!(reasons);
        health["scope_reasons"] = serde_json::json!(reasons);
    }
    fs::write(root.join("dead.json"), dead_code.to_string()).unwrap();
    fs::write(root.join("dupes.json"), dupes.to_string()).unwrap();
    fs::write(root.join("health.json"), health.to_string()).unwrap();
}

#[test]
fn migrate_v4_rejects_mismatched_production_baselines_without_writing() {
    // Global production: true with unmarked baselines fails atomically.
    {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let original_config = r#"{"production":true,"duplicates":{"mode":"semantic"},"baselines":{"deadCode":"dead.json","dupes":"dupes.json","health":"health.json"}}"#;
        write_production_baseline_fixture(root, original_config, None);
        let original_dead = fs::read_to_string(root.join("dead.json")).unwrap();
        let original_dupes = fs::read_to_string(root.join("dupes.json")).unwrap();
        let original_health = fs::read_to_string(root.join("health.json")).unwrap();

        let out = run_migrate_v4_write(root);
        assert_eq!(
            out.code, 2,
            "stdout: {}\nstderr: {}",
            out.stdout, out.stderr
        );
        let err = parse_json(&out);
        let message = err["message"].as_str().unwrap_or_default();
        assert!(message.contains("dead.json"), "{message}");
        assert!(message.contains("non-production"), "{message}");
        assert!(message.contains("production"), "{message}");
        assert!(
            message.contains("move or remove dead.json"),
            "recovery message should instruct removing the legacy file first: {message}"
        );
        assert!(
            message.contains("fallow migrate v4 --write"),
            "recovery message should instruct migrating config before saving: {message}"
        );
        assert!(
            message.contains("fallow dead-code --save-baseline dead.json"),
            "{message}"
        );
        // Planning error prevents all writes atomically.
        assert_eq!(
            fs::read_to_string(root.join(".fallowrc.json")).unwrap(),
            original_config
        );
        assert_eq!(
            fs::read_to_string(root.join("dead.json")).unwrap(),
            original_dead
        );
        assert_eq!(
            fs::read_to_string(root.join("dupes.json")).unwrap(),
            original_dupes
        );
        assert_eq!(
            fs::read_to_string(root.join("health.json")).unwrap(),
            original_health
        );
    }

    // Per-analysis production settings reject unmarked baselines atomically.
    for (original_config, expected_path, expected_save) in [
        (
            r#"{"production":{"deadCode":true},"baselines":{"deadCode":"dead.json","dupes":"dupes.json","health":"health.json"}}"#,
            "dead.json",
            "fallow dead-code --save-baseline dead.json",
        ),
        (
            r#"{"production":{"dupes":true},"baselines":{"deadCode":"dead.json","dupes":"dupes.json","health":"health.json"}}"#,
            "dupes.json",
            "fallow duplication --save-baseline dupes.json",
        ),
        (
            r#"{"production":{"health":true},"baselines":{"health":"health.json"}}"#,
            "health.json",
            "fallow health --save-baseline health.json",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_production_baseline_fixture(root, original_config, None);

        let out = run_migrate_v4_write(root);
        assert_eq!(
            out.code, 2,
            "stdout: {}\nstderr: {}",
            out.stdout, out.stderr
        );
        let message = parse_json(&out)["message"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        assert!(message.contains(expected_path), "{message}");
        assert!(message.contains(expected_save), "{message}");
        assert_eq!(
            fs::read_to_string(root.join(".fallowrc.json")).unwrap(),
            original_config
        );
    }
}

/// An early v3 health baseline has no `kind` and records no mode.
#[test]
fn migrate_v4_rejects_an_early_health_baseline_in_production_mode() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_clone_pair(root);
    let config = r#"{"production":true,"baselines":{"health":"health.json"}}"#;
    let health = r#"{"runtime_coverage_findings":[],"target_keys":[]}"#;
    fs::write(root.join(".fallowrc.json"), config).unwrap();
    fs::write(root.join("health.json"), health).unwrap();
    let out = run_migrate_v4_write(root);
    assert_eq!(out.code, 2, "{}{}", out.stdout, out.stderr);
    let message = parse_json(&out)["message"].to_string();
    assert!(message.contains("non-production"), "{message}");
    let after = fs::read_to_string(root.join("health.json")).unwrap();
    assert_eq!(after, health);
}

#[test]
fn migrate_v4_accepts_matching_production_baselines_and_loads_in_subsequent_runs() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let config = r#"{"production":true,"duplicates":{"mode":"semantic"},"baselines":{"deadCode":"dead.json","dupes":"dupes.json","health":"health.json"}}"#;
    write_production_baseline_fixture(root, config, Some(&["production"]));

    let out = run_migrate_v4_write(root);
    assert_eq!(
        out.code, 0,
        "stdout: {}\nstderr: {}",
        out.stdout, out.stderr
    );

    for subcommand in ["dead-code", "duplication", "health"] {
        let run = run_fallow_raw(&[
            subcommand,
            "--root",
            root.to_str().unwrap(),
            "--format",
            "json",
            "--quiet",
        ]);
        assert_eq!(
            run.code, 0,
            "{subcommand} should load migrated production baseline cleanly; stdout: {}\nstderr: {}",
            run.stdout, run.stderr
        );
    }

    // Standalone `migrate --from` stays independent of project config production mode.
    let standalone_path = root.join("standalone.json");
    fs::write(
        &standalone_path,
        r#"{"kind":"health","identity_finding_counts":{}}"#,
    )
    .unwrap();
    let standalone = run_fallow_raw(&[
        "migrate",
        "--from",
        standalone_path.to_str().unwrap(),
        "--root",
        root.to_str().unwrap(),
        "--quiet",
    ]);
    assert_eq!(
        standalone.code, 0,
        "standalone migrate --from must stay independent; stdout: {}\nstderr: {}",
        standalone.stdout, standalone.stderr
    );
}

#[test]
fn migrate_v4_reports_invalid_baseline_not_production_mismatch_for_malformed_payloads() {
    for payload in ["{}", "null"] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(
            root.join(".fallowrc.json"),
            r#"{"production":true,"baselines":{"deadCode":"dead.json"}}"#,
        )
        .unwrap();
        fs::write(root.join("dead.json"), payload).unwrap();

        let out = run_migrate_v4_write(root);
        assert_eq!(
            out.code, 2,
            "payload {payload}: stdout: {}\nstderr: {}",
            out.stdout, out.stderr
        );
        let message = parse_json(&out)["message"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        assert!(
            !message.contains("does not match configured production mode"),
            "malformed payload {payload} must not report production mismatch: {message}"
        );
    }
}

#[test]
fn migrate_v4_upgrades_extended_json_and_toml_parents_with_only_email_mode_hash() {
    for (parent_name, parent_body) in [
        (
            "base.json",
            "{\"health\":{\"ownership\":{\"emailMode\":\"hash\"}}}\n",
        ),
        ("base.toml", "[health.ownership]\nemailMode = \"hash\"\n"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join(parent_name), parent_body).unwrap();
        fs::write(
            root.join(".fallowrc.json"),
            format!("{{\"extends\":\"./{parent_name}\"}}\n"),
        )
        .unwrap();

        let first = run_migrate_v4_write(root);
        assert_eq!(
            first.code, 0,
            "{parent_name}: stdout: {}\nstderr: {}",
            first.stdout, first.stderr
        );
        let first_json = parse_json(&first);
        let changed: Vec<&str> = first_json["changes"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|c| c["path"].as_str())
            .collect();
        assert_eq!(changed, vec![parent_name], "{parent_name}");

        let rewritten = fs::read_to_string(root.join(parent_name)).unwrap();
        assert!(
            rewritten.contains("anonymized") && !rewritten.contains("hash"),
            "{parent_name}: {rewritten}"
        );

        let loaded = fallow_config::FallowConfig::load_for_root(
            &root.join(".fallowrc.json"),
            root,
            fallow_config::ConfigLoadOptions::new(false),
        )
        .unwrap_or_else(|e| panic!("{parent_name}: failed to load after migration: {e}"));
        assert_eq!(
            loaded.health.ownership.email_mode,
            fallow_config::EmailMode::Anonymized,
            "{parent_name}"
        );

        let second = run_fallow_raw(&[
            "migrate",
            "v4",
            "--root",
            root.to_str().unwrap(),
            "--format",
            "json",
            "--quiet",
        ]);
        assert_eq!(
            second.code, 0,
            "{parent_name} second preview: stdout: {}\nstderr: {}",
            second.stdout, second.stderr
        );
        assert_eq!(
            parse_json(&second)["changes"],
            serde_json::json!([]),
            "{parent_name}"
        );
    }
}
