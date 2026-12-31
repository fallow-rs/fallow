use std::path::{Path, PathBuf};

use fallow_config::{FallowConfig, OutputFormat, ResolvedConfig};

use super::{PLUGIN_SCRIPT_CACHE_FILE, try_load};
use crate::test_config::analyze;
use crate::{
    AnalysisDiscovery, PluginScriptInput, load_workspace_packages, new_analysis_progress,
    prepare_dead_code_backend_prelude,
};

fn resolve_cached_config(root: &Path, config: FallowConfig) -> ResolvedConfig {
    config.resolve(
        root.to_path_buf(),
        OutputFormat::Human,
        2,
        false,
        true,
        None,
    )
}

fn discover_for_test(config: &ResolvedConfig) -> AnalysisDiscovery {
    let workspaces = fallow_config::discover_workspaces(&config.root);
    let root_pkg = fallow_config::load_dir_package_json(&config.root);
    let (files, config_candidates) =
        crate::discover::discover_files_and_config_candidates(config, &[]);
    AnalysisDiscovery::from_parts(files, workspaces, root_pkg, config_candidates, 0.0, 0.0)
}

fn try_load_for_project(config: &ResolvedConfig) -> Option<crate::plugins::AggregatedPluginResult> {
    let discovery = discover_for_test(config);
    let progress = new_analysis_progress(config);
    let workspace_pkgs = load_workspace_packages(&discovery.workspaces);
    let input = PluginScriptInput {
        config,
        progress: &progress,
        files: discovery.files(),
        workspaces: &discovery.workspaces,
        root_pkg: discovery.root_pkg.as_ref(),
        workspace_pkgs: &workspace_pkgs,
        config_candidates: &discovery.config_candidates,
    };
    try_load(&input).map(|(result, _)| result)
}

fn unused_file_names(root: &Path, results: &crate::results::AnalysisResults) -> Vec<String> {
    let mut names: Vec<String> = results
        .unused_files
        .iter()
        .map(|entry| {
            entry
                .file
                .path
                .strip_prefix(root)
                .unwrap_or(&entry.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    names.sort();
    names
}

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create parent dir");
    }
    std::fs::write(path, content).expect("write file");
}

#[test]
fn warm_hit_and_one_changed_source_file_keeps_plugin_cache_warm_with_fresh_findings() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dunce::canonicalize(dir.path()).expect("canonical root");
    write_file(
        &root.join("package.json"),
        r#"{
            "name": "app",
            "main": "src/index.ts",
            "scripts": { "build": "node src/index.ts" }
        }"#,
    );
    write_file(&root.join("src/index.ts"), "export const main = 1;\n");
    write_file(&root.join("src/helper.ts"), "export const helper = 2;\n");

    let config = resolve_cached_config(&root, FallowConfig::default());
    let cold = analyze(config.clone());
    assert_eq!(unused_file_names(&root, &cold), vec!["src/helper.ts"]);
    assert!(
        config.cache_dir.join(PLUGIN_SCRIPT_CACHE_FILE).is_file(),
        "cold run must persist plugin-script-cache.bin"
    );

    // Unchanged warm run hits the plugin + script cache and matches cold findings.
    assert!(
        try_load_for_project(&config).is_some(),
        "unchanged warm run must hit plugin + script cache"
    );
    let warm = analyze(config.clone());
    assert_eq!(unused_file_names(&root, &warm), vec!["src/helper.ts"]);

    // Edit one existing source file (not read by any plugin): plugin cache still hits,
    // while dead-code analysis picks up the new import with zero stale findings.
    write_file(
        &root.join("src/index.ts"),
        "import { helper } from './helper';\nexport const main = helper;\n",
    );
    assert!(
        try_load_for_project(&config).is_some(),
        "editing a plain source file should keep the plugin + script cache warm"
    );
    let after_edit = analyze(config);
    assert!(
        unused_file_names(&root, &after_edit).is_empty(),
        "changed source file must update dead-code findings immediately"
    );
}

#[test]
fn deleting_one_source_file_invalidates_plugin_cache_and_updates_findings() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dunce::canonicalize(dir.path()).expect("canonical root");
    write_file(
        &root.join("package.json"),
        r#"{ "name": "app", "main": "src/index.ts" }"#,
    );
    write_file(&root.join("src/index.ts"), "export const main = 1;\n");
    write_file(&root.join("src/dead.ts"), "export const dead = 2;\n");

    let config = resolve_cached_config(&root, FallowConfig::default());
    let cold = analyze(config.clone());
    assert_eq!(unused_file_names(&root, &cold), vec!["src/dead.ts"]);
    assert!(try_load_for_project(&config).is_some());

    // Delete one source file.
    std::fs::remove_file(root.join("src/dead.ts")).expect("delete source file");
    assert!(
        try_load_for_project(&config).is_none(),
        "deleting a discovered source file must invalidate the plugin + script cache"
    );

    let after_delete = analyze(config.clone());
    assert!(unused_file_names(&root, &after_delete).is_empty());
    assert!(
        try_load_for_project(&config).is_some(),
        "cache should refresh after the miss run"
    );
}

#[test]
fn changing_fallow_config_invalidates_plugin_cache() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dunce::canonicalize(dir.path()).expect("canonical root");
    write_file(
        &root.join("package.json"),
        r#"{
            "name": "app",
            "main": "src/index.ts",
            "scripts": { "seed": "node src/seed.ts" }
        }"#,
    );
    write_file(&root.join("src/index.ts"), "export const main = 1;\n");
    write_file(&root.join("src/seed.ts"), "export const seed = 2;\n");

    let config_a = resolve_cached_config(&root, FallowConfig::default());
    let cold = analyze(config_a.clone());
    assert!(unused_file_names(&root, &cold).is_empty());
    assert!(try_load_for_project(&config_a).is_some());

    // Change fallow config (`ignore_command_entries` ignores `node` script entry points).
    let fallow_cfg_b = FallowConfig {
        ignore_command_entries: vec!["node".to_owned()],
        ..FallowConfig::default()
    };
    let config_b = resolve_cached_config(&root, fallow_cfg_b);
    assert!(
        try_load_for_project(&config_b).is_none(),
        "changing fallow config must invalidate the plugin + script cache"
    );

    let after_cfg = analyze(config_b);
    assert_eq!(unused_file_names(&root, &after_cfg), vec!["src/seed.ts"]);
}

#[test]
fn changing_plugin_config_file_invalidates_plugin_cache() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dunce::canonicalize(dir.path()).expect("canonical root");
    write_file(
        &root.join("package.json"),
        r#"{
            "name": "app",
            "devDependencies": { "vite": "^6.0.0" }
        }"#,
    );
    write_file(
        &root.join("vite.config.ts"),
        r#"export default { build: { rollupOptions: { input: "src/entry-a.ts" } } };"#,
    );
    write_file(&root.join("src/entry-a.ts"), "export const a = 1;\n");
    write_file(&root.join("src/entry-b.ts"), "export const b = 2;\n");

    let config = resolve_cached_config(&root, FallowConfig::default());
    let cold = analyze(config.clone());
    assert_eq!(unused_file_names(&root, &cold), vec!["src/entry-b.ts"]);
    assert!(try_load_for_project(&config).is_some());

    // Edit vite.config.ts to switch the entry point from entry-a.ts to entry-b.ts.
    write_file(
        &root.join("vite.config.ts"),
        r#"export default { build: { rollupOptions: { input: "src/entry-b.ts" } } };"#,
    );
    assert!(
        try_load_for_project(&config).is_none(),
        "editing vite.config.ts must invalidate the plugin + script cache"
    );

    let after_edit = analyze(config);
    assert_eq!(
        unused_file_names(&root, &after_edit),
        vec!["src/entry-a.ts"]
    );
}

#[test]
fn changing_manifest_of_oclif_package_outside_workspaces_invalidates_plugin_cache() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dunce::canonicalize(dir.path()).expect("canonical root");
    write_file(
        &root.join("package.json"),
        r#"{
            "name": "root",
            "private": true,
            "workspaces": ["packages/*"],
            "dependencies": { "@oclif/core": "^4.0.0", "@oclif/plugin-help": "^6.0.0" }
        }"#,
    );
    write_file(&root.join("packages/a/package.json"), r#"{ "name": "a" }"#);
    write_file(&root.join("tools/cli/package.json"), r#"{ "name": "cli" }"#);
    write_file(
        &root.join("tools/cli/.oclifrc.json"),
        r#"{ "plugins": ["@oclif/plugin-*"], "commands": "./src/commands" }"#,
    );
    write_file(
        &root.join("tools/cli/src/commands/hello.ts"),
        "export default class Hello {}\n",
    );

    let config = resolve_cached_config(&root, FallowConfig::default());
    let _cold = analyze(config.clone());
    assert!(try_load_for_project(&config).is_some());

    write_file(
        &root.join("tools/cli/package.json"),
        r#"{ "name": "cli", "dependencies": { "@oclif/plugin-help": "^6.0.0" } }"#,
    );
    assert!(
        try_load_for_project(&config).is_none(),
        "the plugin globs match the dependencies of this manifest"
    );
}

#[test]
fn adding_new_plugin_config_file_invalidates_missed_probe_cache() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dunce::canonicalize(dir.path()).expect("canonical root");
    write_file(
        &root.join("package.json"),
        r#"{
            "name": "app",
            "devDependencies": { "vite": "^6.0.0" }
        }"#,
    );
    write_file(
        &root.join("src/custom-entry.ts"),
        "export const custom = 1;\n",
    );

    let config = resolve_cached_config(&root, FallowConfig::default());
    let cold = analyze(config.clone());
    assert_eq!(unused_file_names(&root, &cold), vec!["src/custom-entry.ts"]);
    assert!(try_load_for_project(&config).is_some());

    // Add a brand-new vite.config.ts where none existed on the cold run.
    write_file(
        &root.join("vite.config.ts"),
        r#"export default { build: { rollupOptions: { input: "src/custom-entry.ts" } } };"#,
    );
    assert!(
        try_load_for_project(&config).is_none(),
        "adding a new plugin config file must invalidate the missed-probe cache"
    );

    let after_add = analyze(config);
    assert!(
        unused_file_names(&root, &after_add).is_empty(),
        "newly added vite.config.ts must be parsed and mark src/custom-entry.ts as used"
    );
}

#[test]
fn changing_package_json_scripts_and_dependencies_invalidates_plugin_cache() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dunce::canonicalize(dir.path()).expect("canonical root");
    write_file(
        &root.join("package.json"),
        r#"{
            "name": "app",
            "main": "src/index.ts",
            "dependencies": {},
            "scripts": { "start": "node src/index.ts" }
        }"#,
    );
    write_file(&root.join("src/index.ts"), "export const main = 1;\n");
    write_file(&root.join("src/seed.ts"), "export const seed = 2;\n");

    let config = resolve_cached_config(&root, FallowConfig::default());
    let cold = analyze(config.clone());
    assert_eq!(unused_file_names(&root, &cold), vec!["src/seed.ts"]);
    assert!(try_load_for_project(&config).is_some());

    // 1. Edit package.json scripts.
    write_file(
        &root.join("package.json"),
        r#"{
            "name": "app",
            "main": "src/index.ts",
            "dependencies": {},
            "scripts": { "start": "node src/index.ts", "seed": "node src/seed.ts" }
        }"#,
    );
    assert!(
        try_load_for_project(&config).is_none(),
        "editing package.json scripts must invalidate the plugin + script cache"
    );
    let after_scripts = analyze(config.clone());
    assert!(unused_file_names(&root, &after_scripts).is_empty());
    assert!(try_load_for_project(&config).is_some());

    // 2. Edit package.json dependencies (activate vitest plugin).
    write_file(
        &root.join("package.json"),
        r#"{
            "name": "app",
            "main": "src/index.ts",
            "dependencies": {},
            "devDependencies": { "vitest": "^3.0.0" },
            "scripts": { "start": "node src/index.ts", "seed": "node src/seed.ts" }
        }"#,
    );
    assert!(
        try_load_for_project(&config).is_none(),
        "editing package.json dependencies must invalidate the plugin + script cache"
    );
    let discovery = discover_for_test(&config);
    let prelude = prepare_dead_code_backend_prelude(&config, discovery).expect("prelude");
    let cached = try_load_for_project(&config).expect("refreshed cache");
    assert!(
        cached.active_plugins.iter().any(|name| name == "vitest"),
        "refreshed cache must include newly activated vitest plugin"
    );
    drop(prelude);
}

#[test]
fn warm_cache_hit_replays_plugin_config_diagnostics() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dunce::canonicalize(dir.path()).expect("canonical root");
    write_file(
        &root.join("package.json"),
        r#"{
            "name": "app",
            "devDependencies": { "webpack": "^5.0.0" }
        }"#,
    );
    write_file(
        &root.join("webpack.config.js"),
        r"const { ModuleFederationPlugin } = require('webpack').container;
module.exports = {
  plugins: [new ModuleFederationPlugin({ name: 'app', exposes: makeExposes() })],
};
",
    );
    write_file(&root.join("src/index.ts"), "export const main = 1;\n");

    let config = resolve_cached_config(&root, FallowConfig::default());
    let discovery_cold = discover_for_test(&config);
    let _cold = prepare_dead_code_backend_prelude(&config, discovery_cold).expect("cold prelude");
    let cold_diags: Vec<PathBuf> = fallow_config::workspace_diagnostics_for(&config)
        .into_iter()
        .filter(|d| d.kind.is_plugin_stage())
        .map(|d| d.path)
        .collect();
    assert!(
        !cold_diags.is_empty(),
        "fixture must emit at least one plugin config diagnostic on the cold run"
    );

    // Clear recorded diagnostics, then run a warm cache hit and verify they are restored.
    crate::publish_cached_plugin_diagnostics(
        &crate::plugins::AggregatedPluginResult::default(),
        &config,
    );
    assert!(
        fallow_config::workspace_diagnostics_for(&config)
            .into_iter()
            .all(|d| !d.kind.is_plugin_stage())
    );
    let discovery_warm = discover_for_test(&config);
    let _warm = prepare_dead_code_backend_prelude(&config, discovery_warm).expect("warm prelude");
    let warm_diags: Vec<PathBuf> = fallow_config::workspace_diagnostics_for(&config)
        .into_iter()
        .filter(|d| d.kind.is_plugin_stage())
        .map(|d| d.path)
        .collect();
    assert_eq!(warm_diags, cold_diags);
}

#[test]
fn mid_run_file_edit_and_unsettled_mtime_refuse_to_poison_cache() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dunce::canonicalize(dir.path()).expect("canonical root");
    write_file(
        &root.join("package.json"),
        r#"{ "name": "app", "main": "src/index.ts" }"#,
    );
    write_file(&root.join("src/index.ts"), "export const main = 1;\n");
    let workflow = root.join(".github/workflows/ci.yml");
    write_file(
        &workflow,
        "jobs:\n  test:\n    steps:\n      - run: npm test\n",
    );

    let config = resolve_cached_config(&root, FallowConfig::default());
    let discovery = discover_for_test(&config);
    let progress = new_analysis_progress(&config);
    let workspace_pkgs = load_workspace_packages(&discovery.workspaces);
    let input = PluginScriptInput {
        config: &config,
        progress: &progress,
        files: discovery.files(),
        workspaces: &discovery.workspaces,
        root_pkg: discovery.root_pkg.as_ref(),
        workspace_pkgs: &workspace_pkgs,
        config_candidates: &discovery.config_candidates,
    };

    // Case 1: observed bytes hash differs from disk bytes at save time (mid-run edit).
    let stale_trace = crate::discover::project_read::RecordedReadTrace {
        files: vec![(workflow.clone(), Some(0xDEAD_BEEF))],
        ..Default::default()
    };
    let future_read_start = fallow_types::source_fingerprint::now_ns() + 10_000_000_000;
    super::save(
        &input,
        &crate::plugins::AggregatedPluginResult::default(),
        stale_trace,
        future_read_start,
    );
    assert!(
        !config.cache_dir.join(PLUGIN_SCRIPT_CACHE_FILE).exists(),
        "mid-run byte mismatch must refuse to write plugin-script-cache.bin"
    );

    // Case 2: file mtime >= read_started_ns (modified during the run).
    let read_started_before_write = 1_u64;
    let fresh_trace = crate::discover::project_read::RecordedReadTrace {
        files: vec![(workflow, None)],
        ..Default::default()
    };
    super::save(
        &input,
        &crate::plugins::AggregatedPluginResult::default(),
        fresh_trace,
        read_started_before_write,
    );
    assert!(
        !config.cache_dir.join(PLUGIN_SCRIPT_CACHE_FILE).exists(),
        "mtime >= read_started_ns must refuse to write plugin-script-cache.bin"
    );

    // Case 3: path observed missing now exists at save time.
    let created_mid_run = root.join("src/index.ts");
    let missing_race_trace = crate::discover::project_read::RecordedReadTrace {
        missing: vec![created_mid_run],
        ..Default::default()
    };
    super::save(
        &input,
        &crate::plugins::AggregatedPluginResult::default(),
        missing_race_trace,
        future_read_start,
    );
    assert!(
        !config.cache_dir.join(PLUGIN_SCRIPT_CACHE_FILE).exists(),
        "path created mid-run after negative probe must refuse to write plugin-script-cache.bin"
    );
}

#[test]
fn adding_nested_manifest_entries_file_invalidates_plugin_cache() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dunce::canonicalize(dir.path()).expect("canonical root");
    write_file(
        &root.join("package.json"),
        r#"{
            "name": "app",
            "dependencies": { "custom-router": "^1.0.0" }
        }"#,
    );
    write_file(&root.join("apps/x/src/page.ts"), "export const page = 1;\n");

    let ext_plugin: fallow_config::ExternalPluginDef = serde_json::from_str(
        r#"{
            "name": "custom-router",
            "enablers": ["custom-router"],
            "manifestEntries": [{
                "manifests": "**/routes.json",
                "entries": [{ "path": "${entry}" }]
            }]
        }"#,
    )
    .expect("parse external plugin");

    let mut config = resolve_cached_config(&root, FallowConfig::default());
    config.external_plugins = vec![ext_plugin];

    let cold = analyze(config.clone());
    assert_eq!(unused_file_names(&root, &cold), vec!["apps/x/src/page.ts"]);
    assert!(try_load_for_project(&config).is_some());

    // Add nested apps/x/routes.json matched by manifestEntries `**/routes.json`.
    write_file(
        &root.join("apps/x/routes.json"),
        r#"{ "entry": "src/page.ts" }"#,
    );
    assert!(
        try_load_for_project(&config).is_none(),
        "adding nested manifest matched by manifestEntries must invalidate plugin cache"
    );

    let after_add = analyze(config);
    assert!(
        unused_file_names(&root, &after_add).is_empty(),
        "newly added apps/x/routes.json must seed apps/x/src/page.ts as used"
    );
}

#[test]
fn warm_cache_stores_plugin_stage_warning_advisories() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dunce::canonicalize(dir.path()).expect("canonical root");
    write_file(
        &root.join("package.json"),
        r#"{
            "name": "astro-app",
            "dependencies": { "astro": "^5.0.0" }
        }"#,
    );
    write_file(&root.join("src/index.ts"), "export const a = 1;\n");

    let config = resolve_cached_config(&root, FallowConfig::default());
    let discovery = discover_for_test(&config);
    let _cold = prepare_dead_code_backend_prelude(&config, discovery).expect("cold prelude");

    let store = super::load_store(config.cache_target()).expect("load saved plugin cache");
    assert!(
        store
            .warnings
            .iter()
            .any(|w| w.message.contains("Astro project missing .astro/ types")),
        "saved plugin cache must capture meta-framework prerequisite warnings for warm replay"
    );

    // Creating `.astro/` must invalidate the cache so the warning disappears.
    std::fs::create_dir_all(root.join(".astro")).expect("create .astro");
    assert!(
        try_load_for_project(&config).is_none(),
        "creating .astro/ must invalidate plugin cache"
    );
}

#[test]
fn postcard_roundtrip_preserves_untagged_used_class_member_rules() {
    use fallow_config::{ScopedUsedClassMemberRule, UsedClassMemberRule};

    let mut runtime = crate::plugins::AggregatedPluginResult::default();
    runtime
        .used_class_members
        .push(UsedClassMemberRule::Name("agInit".to_owned()));
    runtime
        .used_class_members
        .push(UsedClassMemberRule::Scoped(ScopedUsedClassMemberRule {
            extends: Some("Component".to_owned()),
            implements: None,
            members: vec!["render".to_owned(), "componentDidMount".to_owned()],
        }));

    let cached =
        super::CachedAggregatedPluginResult::from_runtime(&runtime).expect("encode runtime");
    let bytes = postcard::to_allocvec(&cached).expect("serialize cached result");
    let decoded: super::CachedAggregatedPluginResult =
        postcard::from_bytes(&bytes).expect("deserialize cached result");
    let restored = decoded.into_runtime();
    assert_eq!(restored.used_class_members, runtime.used_class_members);
}

#[test]
fn damaged_payload_bit_flip_is_rejected_by_checksum() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dunce::canonicalize(dir.path()).expect("canonical root");
    write_file(
        &root.join("package.json"),
        r#"{ "name": "app", "main": "src/index.ts" }"#,
    );
    write_file(&root.join("src/index.ts"), "export const main = 1;\n");

    let config = resolve_cached_config(&root, FallowConfig::default());
    let _ = analyze(config.clone());
    let cache_path = config.cache_dir.join(PLUGIN_SCRIPT_CACHE_FILE);
    assert!(try_load_for_project(&config).is_some());

    let mut bytes = std::fs::read(&cache_path).expect("read cache file");
    let last = bytes.len() - 1;
    bytes[last] ^= 0x01;
    std::fs::write(&cache_path, &bytes).expect("write damaged cache");
    assert!(
        try_load_for_project(&config).is_none(),
        "bit flip in plugin-script-cache.bin payload must fail checksum verification"
    );
}

#[test]
fn tailwind_v4_unloaded_config_invalidates_on_css_config_directive_and_entry_config() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dunce::canonicalize(dir.path()).expect("canonical root");
    write_file(
        &root.join("package.json"),
        r#"{
            "name": "app",
            "main": "src/index.ts",
            "devDependencies": { "tailwindcss": "^4.0.0" }
        }"#,
    );
    write_file(
        &root.join("src/index.ts"),
        "import './styles.css';\nexport const main = 1;\n",
    );
    write_file(&root.join("src/styles.css"), "@import 'tailwindcss';\n");
    write_file(&root.join("tailwind.config.js"), "module.exports = {};\n");

    let config = resolve_cached_config(&root, FallowConfig::default());
    let cold = analyze(config.clone());
    assert_eq!(unused_file_names(&root, &cold), vec!["tailwind.config.js"]);
    assert!(try_load_for_project(&config).is_some());

    // Adding `@config` to the stylesheet must invalidate the plugin cache and credit the config.
    write_file(
        &root.join("src/styles.css"),
        "@import 'tailwindcss';\n@config '../tailwind.config.js';\n",
    );
    assert!(
        try_load_for_project(&config).is_none(),
        "editing CSS read by Tailwind 4 unloaded-config check must invalidate plugin cache"
    );
    let after_css = analyze(config.clone());
    assert!(unused_file_names(&root, &after_css).is_empty());

    // Reverting CSS and adding `tailwind.config.js` to `entry` must also invalidate the cache.
    write_file(&root.join("src/styles.css"), "@import 'tailwindcss';\n");
    let _ = analyze(config.clone());
    assert!(try_load_for_project(&config).is_some());

    let entry_cfg = resolve_cached_config(
        &root,
        FallowConfig {
            entry: vec!["tailwind.config.js".to_owned()],
            ..FallowConfig::default()
        },
    );
    assert!(
        try_load_for_project(&entry_cfg).is_none(),
        "changing entry config must invalidate Tailwind 4 unloaded_config_files cache"
    );
    let after_entry = analyze(entry_cfg);
    assert!(unused_file_names(&root, &after_entry).is_empty());
}

#[test]
fn postcard_roundtrip_preserves_new_plugin_result_fields() {
    use fallow_graph::resolve::{PreprocessorSyntax, ScopedPathAlias, StyleLoadPaths};

    use crate::plugins::marked_files::{BasedGlob, CallMark, TemplateMark};
    use crate::plugins::{AggregatedPluginResult, MarkedFileRule, MochaFiles, PathRule};

    let mut runtime = AggregatedPluginResult::default();
    runtime
        .unloaded_config_files
        .insert(PathBuf::from("/project/tailwind.config.js"));
    runtime
        .test_alias_files
        .push((PathBuf::from("/project/src/mock.ts"), "vitest".to_owned()));
    runtime.style_load_paths.push(StyleLoadPaths {
        config_dir: PathBuf::from("/project/apps/web"),
        syntax: PreprocessorSyntax::Scss,
        dirs: vec![PathBuf::from("/project/apps/web/styles")],
        has_unknown_dirs: true,
    });
    runtime.scoped_path_aliases.push(ScopedPathAlias {
        scope: "apps/web".to_owned(),
        prefix: "@/".to_owned(),
        replacement: "apps/web/src".to_owned(),
        fallback_scope: Some("packages/shared".to_owned()),
    });
    runtime.mocha_files.push(MochaFiles::from_parts(
        PathBuf::from("/project"),
        PathBuf::from("/project/packages/a"),
        vec![PathRule::new("packages/a/test/**/*.spec.ts")],
        vec![PathBuf::from("/project/packages/a/test/setup.ts")],
        true,
    ));
    runtime.marked_files.push((
        MarkedFileRule {
            include: vec![
                BasedGlob::new(Path::new("/project"), "src/**/*.figma.tsx")
                    .expect("valid based glob"),
            ],
            exclude: vec![
                BasedGlob::new(Path::new("/project"), "src/ignored/**").expect("valid based glob"),
            ],
            call: CallMark {
                callee: "figma.connect",
                extensions: &["tsx", "jsx"],
            },
            template: TemplateMark {
                suffixes: &[
                    ".figma.ts",
                    ".figma.js",
                    ".figma.template.ts",
                    ".figma.template.js",
                ],
                directives: &["url=", "component=", "source="],
            },
            unless_config_below: Some((PathBuf::from("/project"), "figma.config.json")),
        },
        "figma-code-connect".to_owned(),
    ));

    let cached =
        super::CachedAggregatedPluginResult::from_runtime(&runtime).expect("encode runtime");
    let bytes = postcard::to_allocvec(&cached).expect("serialize cached result");
    let decoded: super::CachedAggregatedPluginResult =
        postcard::from_bytes(&bytes).expect("deserialize cached result");
    let restored = decoded.into_runtime();

    assert_eq!(
        restored.unloaded_config_files,
        runtime.unloaded_config_files
    );
    assert_eq!(restored.test_alias_files, runtime.test_alias_files);
    assert_eq!(restored.style_load_paths, runtime.style_load_paths);
    assert_eq!(restored.scoped_path_aliases, runtime.scoped_path_aliases);
    assert_eq!(restored.mocha_files.len(), 1);
    assert_eq!(
        restored.mocha_files[0].selects(Path::new("/project/packages/a/test/unit.spec.ts")),
        Some(true)
    );
    assert_eq!(
        restored.mocha_files[0].selects(Path::new("/project/packages/a/src/app.ts")),
        Some(false)
    );
    assert!(restored.mocha_files[0].exports);
    assert_eq!(restored.marked_files.len(), 1);
    assert_eq!(restored.marked_files[0].1, "figma-code-connect");
    assert_eq!(
        restored.marked_files[0].0.call,
        runtime.marked_files[0].0.call
    );
    assert_eq!(
        restored.marked_files[0].0.template,
        runtime.marked_files[0].0.template
    );
    assert_eq!(
        restored.marked_files[0].0.unless_config_below,
        runtime.marked_files[0].0.unless_config_below
    );
    assert_eq!(
        restored.marked_files[0]
            .0
            .can_be_template(Path::new("/project/src/Button.figma.ts")),
        runtime.marked_files[0]
            .0
            .can_be_template(Path::new("/project/src/Button.figma.ts"))
    );
}

#[test]
fn manifest_edit_before_read_start_refuses_to_save_stale_cache() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dunce::canonicalize(dir.path()).expect("canonical root");
    write_file(
        &root.join("package.json"),
        r#"{ "name": "app", "main": "src/index.ts" }"#,
    );
    write_file(&root.join("src/index.ts"), "export const main = 1;\n");

    let config = resolve_cached_config(&root, FallowConfig::default());
    let discovery = discover_for_test(&config);
    let progress = new_analysis_progress(&config);
    let workspace_pkgs = load_workspace_packages(&discovery.workspaces);
    let input = PluginScriptInput {
        config: &config,
        progress: &progress,
        files: discovery.files(),
        workspaces: &discovery.workspaces,
        root_pkg: discovery.root_pkg.as_ref(),
        workspace_pkgs: &workspace_pkgs,
        config_candidates: &discovery.config_candidates,
    };

    // Edit package.json on disk after discovery already loaded the old manifest,
    // with a future `read_started_ns` so mtime alone would not reject the save.
    write_file(
        &root.join("package.json"),
        r#"{ "name": "app", "main": "src/index.ts", "scripts": { "build": "node src/index.ts" } }"#,
    );
    let future_read_start = fallow_types::source_fingerprint::now_ns() + 10_000_000_000;
    super::save(
        &input,
        &crate::plugins::AggregatedPluginResult::default(),
        crate::discover::project_read::RecordedReadTrace::default(),
        future_read_start,
    );
    assert!(
        !config.cache_dir.join(PLUGIN_SCRIPT_CACHE_FILE).exists(),
        "stale in-memory manifest must refuse to write plugin-script-cache.bin"
    );
}

#[test]
fn cache_dir_at_or_above_root_skips_plugin_cache_without_mutating_root() {
    let dir = tempfile::tempdir().expect("tempdir");
    let parent = dunce::canonicalize(dir.path()).expect("canonical parent");
    let root = parent.join("app");
    write_file(
        &root.join("package.json"),
        r#"{ "name": "app", "main": "src/index.ts" }"#,
    );
    write_file(&root.join("src/index.ts"), "export const main = 1;\n");

    for cache_dir in [root.clone(), parent] {
        let mut config = resolve_cached_config(&root, FallowConfig::default());
        config.cache_dir = cache_dir.clone();
        let discovery = discover_for_test(&config);
        let _prelude = prepare_dead_code_backend_prelude(&config, discovery).expect("prelude");
        assert!(
            !cache_dir.join(PLUGIN_SCRIPT_CACHE_FILE).exists(),
            "cache_dir containing root must skip plugin-script-cache.bin"
        );
        assert!(
            !cache_dir.join(".gitignore").exists(),
            "cache_dir containing root must not write a cache .gitignore"
        );
        assert!(try_load_for_project(&config).is_none());
    }
}

#[test]
fn forged_manifest_path_outside_scope_is_rejected() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dunce::canonicalize(dir.path()).expect("canonical root");
    write_file(
        &root.join("package.json"),
        r#"{ "name": "app", "main": "src/index.ts" }"#,
    );
    write_file(&root.join("src/index.ts"), "export const main = 1;\n");

    let config = resolve_cached_config(&root, FallowConfig::default());
    let _ = analyze(config.clone());
    let mut store = super::load_store(config.cache_target()).expect("saved cache");
    assert!(try_load_for_project(&config).is_some());

    // Tamper with a manifest path and re-frame with a valid checksum.
    store.manifest.watched_missing.push(
        root.join("../outside-secret-probe")
            .to_string_lossy()
            .into_owned(),
    );
    super::save_store(&store, config.cache_target());
    assert!(
        try_load_for_project(&config).is_none(),
        "manifest containing `..` traversal must be rejected before filesystem calls"
    );
}

#[cfg(unix)]
#[test]
fn outside_scope_lockfile_symlink_refuses_cache_save() {
    use std::os::unix::fs::symlink;

    let outer = tempfile::tempdir().expect("outer tempdir");
    let outer_path = dunce::canonicalize(outer.path()).expect("canonical outer");
    let secret = outer_path.join("outside.lock");
    write_file(&secret, "external lockfile content\n");

    let dir = tempfile::tempdir().expect("project tempdir");
    let root = dunce::canonicalize(dir.path()).expect("canonical root");
    write_file(
        &root.join("package.json"),
        r#"{ "name": "app", "main": "src/index.ts" }"#,
    );
    write_file(&root.join("src/index.ts"), "export const main = 1;\n");
    symlink(&secret, root.join("yarn.lock")).expect("create escaping symlink");

    let config = resolve_cached_config(&root, FallowConfig::default());
    let discovery = discover_for_test(&config);
    let _prelude = prepare_dead_code_backend_prelude(&config, discovery).expect("prelude");
    assert!(
        !config.cache_dir.join(PLUGIN_SCRIPT_CACHE_FILE).exists(),
        "escaping lockfile symlink must refuse plugin cache save"
    );
}

#[cfg(unix)]
#[test]
fn chmod_execute_bit_on_mise_task_invalidates_plugin_cache() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().expect("tempdir");
    let root = dunce::canonicalize(dir.path()).expect("canonical root");
    write_file(
        &root.join("package.json"),
        r#"{ "name": "app", "main": "src/index.ts" }"#,
    );
    write_file(&root.join("src/index.ts"), "export const main = 1;\n");
    let task_file = root.join("mise-tasks/build.ts");
    write_file(&task_file, "export const task = 1;\n");
    std::fs::set_permissions(&task_file, std::fs::Permissions::from_mode(0o644))
        .expect("clear exec bit");

    let config = resolve_cached_config(&root, FallowConfig::default());
    let cold = analyze(config.clone());
    assert_eq!(unused_file_names(&root, &cold), vec!["mise-tasks/build.ts"]);
    assert!(try_load_for_project(&config).is_some());

    // Setting +x changes mode/ctime without changing mtime or content hash.
    std::fs::set_permissions(&task_file, std::fs::Permissions::from_mode(0o755))
        .expect("set exec bit");
    assert!(
        try_load_for_project(&config).is_none(),
        "chmod +x on mise task script must invalidate plugin cache"
    );
    let after_chmod = analyze(config);
    assert!(
        unused_file_names(&root, &after_chmod).is_empty(),
        "executable mise task script must be marked as used"
    );
}

#[test]
fn linked_git_worktree_info_exclude_invalidates_plugin_cache() {
    let dir = tempfile::tempdir().expect("tempdir");
    let base = dunce::canonicalize(dir.path()).expect("canonical base");
    let main_git = base.join("main-repo/.git");
    let wt_git = main_git.join("worktrees/wt");
    let wt = base.join("wt");
    write_file(&main_git.join("info/exclude"), "apps/x/routes.json\n");
    write_file(&wt_git.join("commondir"), "../..\n");
    write_file(&wt.join(".git"), &format!("gitdir: {}\n", wt_git.display()));
    write_file(
        &wt.join("package.json"),
        r#"{
            "name": "app",
            "main": "src/index.ts",
            "dependencies": { "custom-router": "^1.0.0" }
        }"#,
    );
    write_file(&wt.join("src/index.ts"), "export const main = 1;\n");
    write_file(&wt.join("apps/x/src/page.ts"), "export const page = 1;\n");
    write_file(
        &wt.join("apps/x/routes.json"),
        r#"{ "entry": "src/page.ts" }"#,
    );

    let ext_plugin: fallow_config::ExternalPluginDef = serde_json::from_str(
        r#"{
            "name": "custom-router",
            "enablers": ["custom-router"],
            "manifestEntries": [{
                "manifests": "apps/**/routes.json",
                "entries": [{ "path": "${entry}" }]
            }]
        }"#,
    )
    .expect("parse external plugin");

    let mut config = resolve_cached_config(&wt, FallowConfig::default());
    config.external_plugins = vec![ext_plugin];

    let cold = analyze(config.clone());
    assert_eq!(unused_file_names(&wt, &cold), vec!["apps/x/src/page.ts"]);
    assert!(try_load_for_project(&config).is_some());

    // Clearing the common git dir info/exclude must invalidate the worktree cache.
    write_file(&main_git.join("info/exclude"), "");
    assert!(
        try_load_for_project(&config).is_none(),
        "clearing common .git/info/exclude in a linked worktree must invalidate plugin cache"
    );
    let after_clear = analyze(config);
    assert!(unused_file_names(&wt, &after_clear).is_empty());
}

fn collect_non_test_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n == "tests") {
                continue;
            }
            collect_non_test_rs_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !name.ends_with("_tests.rs") && name != "tests.rs" {
                out.push(path);
            }
        }
    }
}

fn has_raw_path_probe(trimmed: &str) -> bool {
    if trimmed.contains("expand_disk_glob(") {
        return true;
    }
    const METADATA_SUFFIXES: &[&str] = &[
        "file_type()",
        "file_type",
        "metadata",
        "meta",
        "kind",
        "|t| t",
        "|t| !t",
        "|ft| ft",
        "|ft| !ft",
    ];
    for needle in [".is_file()", ".is_dir()", ".exists()"] {
        if let Some(pos) = trimmed.find(needle) {
            let before = &trimmed[..pos];
            if !METADATA_SUFFIXES
                .iter()
                .any(|suffix| before.ends_with(suffix))
            {
                return true;
            }
        }
    }
    false
}

fn find_raw_probe_violations(file: &Path, violations: &mut Vec<String>) {
    let source = std::fs::read_to_string(file).expect("read source");
    let lines: Vec<&str> = source.lines().collect();
    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed == "#[cfg(test)]"
            && lines.get(idx + 1).is_some_and(|next| {
                let next = next.trim();
                next.starts_with("mod tests") || next.starts_with("pub mod tests")
            })
        {
            break;
        }
        if trimmed.starts_with("//") {
            continue;
        }
        if has_raw_path_probe(trimmed) {
            violations.push(format!("{}:{}: {trimmed}", file.display(), idx + 1));
        }
    }
}

#[test]
fn plugins_and_scripts_route_path_probes_through_project_read() {
    let manifest_dir =
        PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    collect_non_test_rs_files(&manifest_dir.join("src/plugins"), &mut files);
    collect_non_test_rs_files(&manifest_dir.join("src/scripts"), &mut files);
    files.sort();

    let mut violations = Vec::new();
    for file in files {
        find_raw_probe_violations(&file, &mut violations);
    }
    assert!(
        violations.is_empty(),
        "raw filesystem probes in plugins/ or scripts/ must go through discover::project_read:\n{}",
        violations.join("\n")
    );
}

#[cfg(unix)]
#[test]
fn glob_through_folder_symlink_chain_invalidates_when_middle_link_changes() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().expect("tempdir");
    let root = dunce::canonicalize(dir.path()).expect("canonical root");
    write_file(
        &root.join("package.json"),
        r#"{ "name": "app", "main": "src/index.js" }"#,
    );
    write_file(&root.join("src/index.js"), "console.log(1);\n");
    write_file(&root.join("src/fw/a.js"), "export default 1;\n");
    write_file(&root.join("v1/r.txt"), "r\n");
    write_file(&root.join("v2/x.conf"), "x\n");
    std::fs::create_dir_all(root.join("infra")).expect("create infra");
    symlink("v1", root.join("mid")).expect("link mid -> v1");
    symlink("../mid", root.join("infra/l")).expect("link infra/l -> ../mid");

    let ext_plugin: fallow_config::ExternalPluginDef = serde_json::from_str(
        r#"{
            "name": "my-fw",
            "detection": { "type": "fileExists", "pattern": "infra/*/x.conf" },
            "entryPoints": ["src/fw/*.js"]
        }"#,
    )
    .expect("parse external plugin");

    let mut config = resolve_cached_config(&root, FallowConfig::default());
    config.external_plugins = vec![ext_plugin];

    let cold = analyze(config.clone());
    assert_eq!(unused_file_names(&root, &cold), vec!["src/fw/a.js"]);
    assert!(try_load_for_project(&config).is_some());

    // Retargeting the middle symlink `mid` -> `v2` must invalidate the cache.
    std::fs::remove_file(root.join("mid")).expect("remove old mid");
    symlink("v2", root.join("mid")).expect("link mid -> v2");
    assert!(
        try_load_for_project(&config).is_none(),
        "retargeting middle symlink in disk glob chain must invalidate plugin cache"
    );
    let after_retarget = analyze(config);
    assert!(unused_file_names(&root, &after_retarget).is_empty());
}

#[cfg(unix)]
#[test]
fn script_symlink_chain_leaving_and_returning_to_scope_refuses_stale_cache() {
    use std::os::unix::fs::symlink;

    let outer = tempfile::tempdir().expect("outer tempdir");
    let outer_path = dunce::canonicalize(outer.path()).expect("canonical outer");
    let root = outer_path.join("proj");
    write_file(
        &root.join("package.json"),
        r#"{
            "name": "app",
            "main": "src/index.js",
            "scripts": { "build": "sh scripts/build.sh" },
            "devDependencies": { "rimraf": "1.0.0" }
        }"#,
    );
    write_file(&root.join("src/index.js"), "console.log(1);\n");
    write_file(
        &root.join("node_modules/rimraf/package.json"),
        r#"{ "name": "rimraf", "version": "1.0.0" }"#,
    );
    write_file(&root.join("scripts/a.sh"), "echo hi\n");
    write_file(&root.join("scripts/b.sh"), "rimraf dist\n");

    let ext_link = outer_path.join("ext-helper");
    symlink(root.join("scripts/a.sh"), &ext_link).expect("link ext -> scripts/a.sh");
    symlink(&ext_link, root.join("scripts/build.sh")).expect("link build.sh -> ext");

    let config = resolve_cached_config(&root, FallowConfig::default());
    let cold = analyze(config.clone());
    assert_eq!(
        cold.unused_dev_dependencies
            .iter()
            .map(|d| d.dep.package_name.as_str())
            .collect::<Vec<_>>(),
        vec!["rimraf"]
    );
    assert!(
        !config.cache_dir.join(PLUGIN_SCRIPT_CACHE_FILE).exists(),
        "symlink chain bouncing outside scope must poison trace and skip cache save"
    );

    std::fs::remove_file(&ext_link).expect("remove ext link");
    symlink(root.join("scripts/b.sh"), &ext_link).expect("link ext -> scripts/b.sh");
    let after_retarget = analyze(config);
    assert!(after_retarget.unused_dev_dependencies.is_empty());
}

#[cfg(unix)]
#[test]
fn script_folder_symlink_ending_outside_root_refuses_stale_cache() {
    use std::os::unix::fs::symlink;

    let outer = tempfile::tempdir().expect("outer tempdir");
    let outer_path = dunce::canonicalize(outer.path()).expect("canonical outer");
    let root = outer_path.join("p");
    write_file(&outer_path.join("o1/s/build.sh"), "echo hi\n");
    write_file(
        &root.join("package.json"),
        r#"{
            "name": "app",
            "main": "src/index.js",
            "scripts": { "build": "sh scripts/build.sh" },
            "devDependencies": { "rimraf": "1.0.0" }
        }"#,
    );
    write_file(&root.join("src/index.js"), "console.log(1);\n");
    write_file(
        &root.join("node_modules/rimraf/package.json"),
        r#"{ "name": "rimraf", "version": "1.0.0" }"#,
    );
    write_file(&root.join("v/s/build.sh"), "rimraf dist\n");
    symlink("o1", outer_path.join("ext")).expect("link ext -> o1");
    symlink("../ext/s", root.join("scripts")).expect("link scripts -> ../ext/s");

    let config = resolve_cached_config(&root, FallowConfig::default());
    let cold = analyze(config.clone());
    assert_eq!(
        cold.unused_dev_dependencies
            .iter()
            .map(|d| d.dep.package_name.as_str())
            .collect::<Vec<_>>(),
        vec!["rimraf"]
    );
    assert!(
        !config.cache_dir.join(PLUGIN_SCRIPT_CACHE_FILE).exists(),
        "script link resolving outside project root must poison trace and skip cache save"
    );

    std::fs::remove_file(outer_path.join("ext")).expect("remove ext link");
    symlink("p/v", outer_path.join("ext")).expect("retarget ext -> p/v");
    let after_retarget = analyze(config);
    assert!(after_retarget.unused_dev_dependencies.is_empty());
}

#[cfg(unix)]
#[test]
fn script_symlink_to_monorepo_sibling_outside_root_refuses_stale_cache() {
    use std::os::unix::fs::symlink;

    let repo = tempfile::tempdir().expect("repo tempdir");
    let repo_path = dunce::canonicalize(repo.path()).expect("canonical repo");
    std::fs::create_dir_all(repo_path.join(".git")).expect("create .git dir");
    let root = repo_path.join("p");
    write_file(&repo_path.join("shared/build.sh"), "echo hi\n");
    write_file(
        &root.join("package.json"),
        r#"{
            "name": "app",
            "main": "src/index.js",
            "scripts": { "build": "sh scripts/build.sh" },
            "devDependencies": { "rimraf": "1.0.0" }
        }"#,
    );
    write_file(&root.join("src/index.js"), "console.log(1);\n");
    write_file(
        &root.join("node_modules/rimraf/package.json"),
        r#"{ "name": "rimraf", "version": "1.0.0" }"#,
    );
    write_file(&root.join("scripts/b.sh"), "rimraf dist\n");
    symlink("../../shared/build.sh", root.join("scripts/build.sh"))
        .expect("link build.sh -> ../../shared/build.sh");

    let config = resolve_cached_config(&root, FallowConfig::default());
    let cold = analyze(config.clone());
    assert_eq!(
        cold.unused_dev_dependencies
            .iter()
            .map(|d| d.dep.package_name.as_str())
            .collect::<Vec<_>>(),
        vec!["rimraf"]
    );
    assert!(
        try_load_for_project(&config).is_some(),
        "in-repo symlink target outside project root should still save cache"
    );

    std::fs::remove_file(repo_path.join("shared/build.sh")).expect("remove shared/build.sh");
    symlink("../p/scripts/b.sh", repo_path.join("shared/build.sh"))
        .expect("replace shared/build.sh with symlink back into project");
    assert!(
        try_load_for_project(&config).is_none(),
        "replacing watched sibling file with symlink back into project must invalidate cache"
    );
    let after_replace = analyze(config);
    assert!(after_replace.unused_dev_dependencies.is_empty());
}

#[test]
fn monorepo_workspace_parent_relative_script_still_saves_plugin_cache() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dunce::canonicalize(dir.path()).expect("canonical root");
    write_file(
        &root.join("package.json"),
        r#"{ "name": "mono", "private": true, "workspaces": ["packages/*"] }"#,
    );
    write_file(&root.join("scripts/x.sh"), "echo hi\n");
    write_file(
        &root.join("packages/a/package.json"),
        r#"{
            "name": "pkg-a",
            "main": "src/index.ts",
            "scripts": { "check": "bash ../../scripts/x.sh" }
        }"#,
    );
    write_file(
        &root.join("packages/a/src/index.ts"),
        "export const a = 1;\n",
    );

    let config = resolve_cached_config(&root, FallowConfig::default());
    let _ = analyze(config.clone());
    assert!(
        config.cache_dir.join(PLUGIN_SCRIPT_CACHE_FILE).is_file(),
        "monorepo workspace script invoking ../../scripts/x.sh must still persist plugin cache"
    );
    assert!(try_load_for_project(&config).is_some());
}

#[cfg(unix)]
#[test]
fn moving_script_parent_folder_into_project_with_symlink_invalidates_cache() {
    use std::os::unix::fs::symlink;

    let repo = tempfile::tempdir().expect("repo tempdir");
    let repo_path = dunce::canonicalize(repo.path()).expect("canonical repo");
    std::fs::create_dir_all(repo_path.join(".git")).expect("create .git dir");
    let root = repo_path.join("p");
    write_file(&repo_path.join("shared/build.sh"), "rimraf dist\n");
    write_file(
        &root.join("package.json"),
        r#"{
            "name": "app",
            "main": "src/index.js",
            "scripts": { "build": "sh scripts/build.sh" },
            "devDependencies": { "rimraf": "1.0.0" }
        }"#,
    );
    write_file(&root.join("src/index.js"), "console.log(1);\n");
    write_file(
        &root.join("node_modules/rimraf/package.json"),
        r#"{ "name": "rimraf", "version": "1.0.0" }"#,
    );
    std::fs::create_dir_all(root.join("scripts")).expect("create scripts dir");
    symlink("../../shared/build.sh", root.join("scripts/build.sh"))
        .expect("link build.sh -> ../../shared/build.sh");

    let config = resolve_cached_config(&root, FallowConfig::default());
    let cold = analyze(config.clone());
    assert_eq!(
        cold.unused_dev_dependencies
            .iter()
            .map(|d| d.dep.package_name.as_str())
            .collect::<Vec<_>>(),
        vec!["rimraf"]
    );
    assert!(try_load_for_project(&config).is_some());

    // Move `shared` inside `p/scripts/shared` and leave a compat symlink at `shared`.
    std::fs::rename(repo_path.join("shared"), root.join("scripts/shared"))
        .expect("move shared into project");
    symlink("p/scripts/shared", repo_path.join("shared")).expect("leave compat symlink");
    assert!(
        try_load_for_project(&config).is_none(),
        "moving watched script parent folder into project must invalidate plugin cache"
    );
    let after_move = analyze(config);
    assert!(after_move.unused_dev_dependencies.is_empty());
}

#[cfg(unix)]
#[test]
fn moving_script_parent_folder_out_of_project_with_symlink_invalidates_cache() {
    use std::os::unix::fs::symlink;

    let repo = tempfile::tempdir().expect("repo tempdir");
    let repo_path = dunce::canonicalize(repo.path()).expect("canonical repo");
    std::fs::create_dir_all(repo_path.join(".git")).expect("create .git dir");
    let root = repo_path.join("p");
    write_file(
        &root.join("package.json"),
        r#"{
            "name": "app",
            "main": "src/index.js",
            "scripts": { "build": "sh scripts/x/build.sh" },
            "devDependencies": { "rimraf": "1.0.0" }
        }"#,
    );
    write_file(&root.join("src/index.js"), "console.log(1);\n");
    write_file(
        &root.join("node_modules/rimraf/package.json"),
        r#"{ "name": "rimraf", "version": "1.0.0" }"#,
    );
    write_file(&root.join("scripts/x/build.sh"), "rimraf dist\n");

    let config = resolve_cached_config(&root, FallowConfig::default());
    let cold = analyze(config.clone());
    assert!(cold.unused_dev_dependencies.is_empty());
    assert!(try_load_for_project(&config).is_some());

    // Move `p/scripts/x` out to `shared` and leave a symlink inside `p/scripts/x`.
    std::fs::rename(root.join("scripts/x"), repo_path.join("shared"))
        .expect("move x out of project");
    symlink("../../../shared", root.join("scripts/x")).expect("leave symlink to shared");
    assert!(
        try_load_for_project(&config).is_none(),
        "moving watched script parent folder out of project must invalidate plugin cache"
    );
    let after_move = analyze(config);
    assert_eq!(
        after_move
            .unused_dev_dependencies
            .iter()
            .map(|d| d.dep.package_name.as_str())
            .collect::<Vec<_>>(),
        vec!["rimraf"]
    );
}

#[test]
fn canonical_package_json_digest_is_order_independent_and_sensitive() {
    let first: fallow_config::PackageJson = serde_json::from_str(
        r#"{
            "name": "app",
            "scripts": { "build": "tsc", "lint": "eslint ." },
            "dependencies": { "alpha": "1.0.0", "beta": "2.0.0" },
            "exports": { "./b": "./dist/b.js", "./a": { "import": "./a.mjs", "require": "./a.cjs" } }
        }"#,
    )
    .expect("parse first package.json");
    let reordered: fallow_config::PackageJson = serde_json::from_str(
        r#"{
            "exports": { "./a": { "require": "./a.cjs", "import": "./a.mjs" }, "./b": "./dist/b.js" },
            "dependencies": { "beta": "2.0.0", "alpha": "1.0.0" },
            "scripts": { "lint": "eslint .", "build": "tsc" },
            "name": "app"
        }"#,
    )
    .expect("parse reordered package.json");
    let modified: fallow_config::PackageJson = serde_json::from_str(
        r#"{
            "name": "app",
            "scripts": { "build": "tsc", "lint": "eslint src" },
            "dependencies": { "alpha": "1.0.0", "beta": "2.0.0" },
            "exports": { "./b": "./dist/b.js", "./a": { "import": "./a.mjs", "require": "./a.cjs" } }
        }"#,
    )
    .expect("parse modified package.json");

    assert_eq!(
        super::compute_manifests_digest(Some(&first), &[]),
        super::compute_manifests_digest(Some(&reordered), &[]),
        "reordered JSON keys must hash identically"
    );
    assert_ne!(
        super::compute_manifests_digest(Some(&first), &[]),
        super::compute_manifests_digest(Some(&modified), &[]),
        "edited manifest value must change digest"
    );

    // Distinct nested arrays whose element count shares a low byte with a type
    // tag must still hash differently because the end sentinel precedes the count.
    let seq_a: fallow_config::PackageJson = serde_json::from_str(
        r#"{"exports":[[1,1,1,1,1,1,1,1,1,1],1,1,-5.486124068793689e+303,[1,1,1,1,1,1,1,1,1,1,18374686479671623680,1,1]]}"#,
    )
    .expect("parse seq_a");
    let seq_b: fallow_config::PackageJson = serde_json::from_str(
        r#"{"exports":[[1,1,1,1,1,1,1,1,1,1,18374686479671623680,1,1],[1,1,1,1,1,1,1,1,1,1],1,1,-5.486124068793689e+303]}"#,
    )
    .expect("parse seq_b");
    assert_ne!(
        super::compute_manifests_digest(Some(&seq_a), &[]),
        super::compute_manifests_digest(Some(&seq_b), &[]),
        "distinct nested sequences must not collide on framing bytes"
    );
}

#[cfg(unix)]
#[test]
fn is_clean_below_scope_rejects_traversal_and_prefix_collisions() {
    let base = Path::new("/tmp/project");
    assert!(super::is_clean_below_scope(base, base));
    assert!(super::is_clean_below_scope(
        Path::new("/tmp/project/src/a.ts"),
        base
    ));
    assert!(!super::is_clean_below_scope(
        Path::new("/tmp/project2/src/a.ts"),
        base
    ));
    assert!(!super::is_clean_below_scope(
        Path::new("/tmp/project/"),
        base
    ));
    assert!(!super::is_clean_below_scope(
        Path::new("/tmp/project/src//a.ts"),
        base
    ));
    assert!(!super::is_clean_below_scope(
        Path::new("/tmp/project/./a.ts"),
        base
    ));
    assert!(!super::is_clean_below_scope(
        Path::new("/tmp/project/src/../a.ts"),
        base
    ));
    assert!(!super::is_clean_below_scope(
        Path::new("relative/a.ts"),
        base
    ));
}

#[cfg(windows)]
#[test]
fn is_clean_below_scope_windows_separators_and_unc_prefix_collisions() {
    let base = Path::new(r"C:\project");
    assert!(super::is_clean_below_scope(base, base));
    assert!(super::is_clean_below_scope(
        Path::new(r"C:\project\src\a.ts"),
        base
    ));
    assert!(!super::is_clean_below_scope(
        Path::new(r"C:\project\src/a.ts"),
        base
    ));
    assert!(!super::is_clean_below_scope(
        Path::new(r"C:\project\src\..\a.ts"),
        base
    ));
    assert!(!super::is_clean_below_scope(
        Path::new(r"C:\project\src\\a.ts"),
        base
    ));
    assert!(!super::is_clean_below_scope(
        Path::new(r"C:\project2\src\a.ts"),
        base
    ));

    let unc_base = Path::new(r"\\server\share");
    assert!(super::is_clean_below_scope(
        Path::new(r"\\server\share\src\a.ts"),
        unc_base
    ));
    assert!(!super::is_clean_below_scope(
        Path::new(r"\\server\share2\src\a.ts"),
        unc_base
    ));
}

#[test]
fn unreadable_sibling_json_entries_do_not_disable_plugin_cache() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dunce::canonicalize(dir.path()).expect("canonical root");
    write_file(
        &root.join("package.json"),
        r#"{"name":"repro","private":true,"devDependencies":{"@tsconfig/node22":"22.0.0"}}"#,
    );
    write_file(
        &root.join("node.json"),
        r#"{"extends":"@tsconfig/node22/tsconfig.json"}"#,
    );
    std::fs::create_dir_all(root.join("data.json")).expect("create directory named data.json");
    let huge = std::fs::File::create(root.join("huge.json")).expect("create huge.json");
    huge.set_len(fallow_io::read_guard::DEFAULT_MAX_READ_BYTES + 1)
        .expect("set huge.json length above read limit");

    #[cfg(unix)]
    let outside_dir = tempfile::tempdir().expect("outside tempdir");
    #[cfg(unix)]
    {
        write_file(
            &outside_dir.path().join("external.json"),
            r#"{"extends":"@tsconfig/node22/tsconfig.json"}"#,
        );
        std::os::unix::fs::symlink(
            outside_dir.path().join("external.json"),
            root.join("outside.json"),
        )
        .expect("create escaping symlink");
        std::os::unix::fs::symlink(root.join("missing-target.json"), root.join("dangling.json"))
            .expect("create dangling symlink");
    }

    let config = resolve_cached_config(&root, FallowConfig::default());
    let cold = analyze(config.clone());
    assert!(
        cold.unused_dev_dependencies.is_empty(),
        "node.json must credit @tsconfig/node22, got unused: {:?}",
        cold.unused_dev_dependencies
    );
    assert!(
        config.cache_dir.join(PLUGIN_SCRIPT_CACHE_FILE).is_file(),
        "unreadable sibling *.json entries must not disable plugin-script-cache.bin"
    );
    assert!(
        try_load_for_project(&config).is_some(),
        "unchanged warm run must hit plugin + script cache"
    );

    #[cfg(unix)]
    {
        std::fs::remove_file(root.join("dangling.json")).expect("remove dangling symlink");
        std::os::unix::fs::symlink(root.join("node.json"), root.join("dangling.json"))
            .expect("retarget dangling symlink");
        assert!(
            try_load_for_project(&config).is_none(),
            "retargeting a watched symlink must invalidate plugin + script cache"
        );
    }
}

#[cfg(unix)]
#[test]
fn pnpm_global_virtual_store_saves_hits_invalidates_on_retarget_and_refuses_escape() {
    use std::os::unix::fs::symlink;

    const HASH_V1: &str = "0123456789abcdef0123456789abcdef";
    const HASH_V2: &str = "fedcba9876543210fedcba9876543210";

    let outer = tempfile::tempdir().expect("outer tempdir");
    let outer_path = dunce::canonicalize(outer.path()).expect("canonical outer");
    let root = outer_path.join("project");
    let store = outer_path.join("pnpm-store/v11");
    std::fs::create_dir_all(store.join("files")).expect("create store files dir");
    write_file(&store.join("index.db"), "pnpm-index");

    let pkg_v1 = store
        .join("links/@/rimraf/1.0.0")
        .join(HASH_V1)
        .join("node_modules/rimraf");
    write_file(
        &pkg_v1.join("package.json"),
        r#"{ "name": "rimraf", "version": "1.0.0", "bin": { "rimraf": "bin.js" } }"#,
    );
    let pkg_v2 = store
        .join("links/@/rimraf/2.0.0")
        .join(HASH_V2)
        .join("node_modules/rimraf");
    write_file(
        &pkg_v2.join("package.json"),
        r#"{ "name": "rimraf", "version": "2.0.0", "bin": { "rimraf": "bin.js" } }"#,
    );

    write_file(
        &root.join("package.json"),
        r#"{
            "name": "app",
            "main": "src/index.ts",
            "scripts": { "clean": "rimraf dist" },
            "devDependencies": { "rimraf": "^1.0.0" }
        }"#,
    );
    write_file(&root.join("src/index.ts"), "export const main = 1;\n");
    std::fs::create_dir_all(root.join("node_modules")).expect("create node_modules");
    symlink(&pkg_v1, root.join("node_modules/rimraf")).expect("link rimraf v1");

    let config = resolve_cached_config(&root, FallowConfig::default());
    let cold = analyze(config.clone());
    assert!(cold.unused_dev_dependencies.is_empty());
    assert!(
        config.cache_dir.join(PLUGIN_SCRIPT_CACHE_FILE).is_file(),
        "pnpm global virtual store must persist plugin-script-cache.bin"
    );
    assert!(
        try_load_for_project(&config).is_some(),
        "unchanged pnpm global virtual store run must hit plugin + script cache"
    );

    // Retarget node_modules/rimraf to a new store entry (upgrade/reinstall).
    std::fs::remove_file(root.join("node_modules/rimraf")).expect("remove v1 link");
    symlink(&pkg_v2, root.join("node_modules/rimraf")).expect("link rimraf v2");
    assert!(
        try_load_for_project(&config).is_none(),
        "retargeting a pnpm global-store package must invalidate plugin + script cache"
    );

    // Refresh cache on v2, then edit the store manifest in place.
    let _ = analyze(config.clone());
    assert!(try_load_for_project(&config).is_some());
    write_file(
        &pkg_v2.join("package.json"),
        r#"{ "name": "rimraf", "version": "2.0.1", "bin": { "rimraf": "bin.js" } }"#,
    );
    assert!(
        try_load_for_project(&config).is_none(),
        "in-place edit of a watched pnpm global-store manifest must invalidate cache"
    );

    // Refresh cache on edited v2, then retarget to a non-store outside directory.
    let _ = analyze(config.clone());
    assert!(try_load_for_project(&config).is_some());

    let outside = outer_path.join("outside-pkg");
    write_file(
        &outside.join("package.json"),
        r#"{ "name": "rimraf", "version": "9.9.9", "bin": { "rimraf": "bin.js" } }"#,
    );
    std::fs::remove_file(root.join("node_modules/rimraf")).expect("remove v2 link");
    symlink(&outside, root.join("node_modules/rimraf")).expect("link escaping outside pkg");
    assert!(
        try_load_for_project(&config).is_none(),
        "retargeting node_modules symlink outside a global store must invalidate cache"
    );
    std::fs::remove_file(config.cache_dir.join(PLUGIN_SCRIPT_CACHE_FILE))
        .expect("remove old cache file");
    let _ = analyze(config.clone());
    assert!(
        !config.cache_dir.join(PLUGIN_SCRIPT_CACHE_FILE).exists(),
        "non-store escaping symlink in node_modules must still refuse plugin-script-cache.bin save"
    );
}

#[cfg(unix)]
#[test]
fn bun_global_store_saves_hits_and_invalidates_on_retarget() {
    use std::os::unix::fs::symlink;

    let outer = tempfile::tempdir().expect("outer tempdir");
    let outer_path = dunce::canonicalize(outer.path()).expect("canonical outer");
    let root = outer_path.join("project");
    let cache = outer_path.join("bun-cache");
    write_file(&cache.join("11e2af7323ef853b.npm"), "manifest");

    let entry_v1 = "rimraf@1.0.0-0123456789abcdef";
    let stored_v1 = cache.join("links").join(entry_v1);
    write_file(
        &stored_v1.join("node_modules/rimraf/package.json"),
        r#"{ "name": "rimraf", "version": "1.0.0", "bin": { "rimraf": "bin.js" } }"#,
    );
    let entry_v2 = "rimraf@2.0.0-fedcba9876543210";
    let stored_v2 = cache.join("links").join(entry_v2);
    write_file(
        &stored_v2.join("node_modules/rimraf/package.json"),
        r#"{ "name": "rimraf", "version": "2.0.0", "bin": { "rimraf": "bin.js" } }"#,
    );

    write_file(
        &root.join("package.json"),
        r#"{
            "name": "app",
            "main": "src/index.ts",
            "scripts": { "clean": "rimraf dist" },
            "devDependencies": { "rimraf": "^1.0.0" }
        }"#,
    );
    write_file(&root.join("src/index.ts"), "export const main = 1;\n");
    std::fs::create_dir_all(root.join("node_modules/.bun")).expect("create node_modules/.bun");
    let local_v1 = root.join("node_modules/.bun").join(entry_v1);
    symlink(&stored_v1, &local_v1).expect("link .bun v1");
    symlink(
        local_v1.join("node_modules/rimraf"),
        root.join("node_modules/rimraf"),
    )
    .expect("link rimraf -> .bun v1");

    let config = resolve_cached_config(&root, FallowConfig::default());
    let cold = analyze(config.clone());
    assert!(cold.unused_dev_dependencies.is_empty());
    assert!(
        config.cache_dir.join(PLUGIN_SCRIPT_CACHE_FILE).is_file(),
        "Bun global store must persist plugin-script-cache.bin"
    );
    assert!(
        try_load_for_project(&config).is_some(),
        "unchanged Bun global store run must hit plugin + script cache"
    );

    // Retarget to v2 in Bun global store.
    let local_v2 = root.join("node_modules/.bun").join(entry_v2);
    symlink(&stored_v2, &local_v2).expect("link .bun v2");
    std::fs::remove_file(root.join("node_modules/rimraf")).expect("remove rimraf v1 link");
    symlink(
        local_v2.join("node_modules/rimraf"),
        root.join("node_modules/rimraf"),
    )
    .expect("link rimraf -> .bun v2");
    assert!(
        try_load_for_project(&config).is_none(),
        "retargeting a Bun global-store package must invalidate plugin + script cache"
    );
}

#[cfg(unix)]
#[test]
fn pnpm_global_store_bin_shim_target_saves_and_refuses_non_store_target() {
    use std::os::unix::fs::symlink;

    const HASH: &str = "0123456789abcdef0123456789abcdef";

    let outer = tempfile::tempdir().expect("outer tempdir");
    let outer_path = dunce::canonicalize(outer.path()).expect("canonical outer");
    let root = outer_path.join("project");
    let store = outer_path.join("pnpm-store/v11");
    std::fs::create_dir_all(store.join("files")).expect("create store files dir");
    write_file(&store.join("index.db"), "pnpm-index");

    let pkg = store
        .join("links/@/custom-pkg/1.0.0")
        .join(HASH)
        .join("node_modules/custom-pkg");
    write_file(
        &pkg.join("package.json"),
        r#"{ "name": "custom-pkg", "version": "1.0.0" }"#,
    );
    let bin_js = pkg.join("bin.js");
    write_file(&bin_js, "console.log('ok');\n");

    write_file(
        &root.join("package.json"),
        r#"{
            "name": "app",
            "main": "src/index.ts",
            "scripts": { "run-cli": "custom-cli" },
            "devDependencies": { "custom-pkg": "^1.0.0" }
        }"#,
    );
    write_file(&root.join("src/index.ts"), "export const main = 1;\n");
    std::fs::create_dir_all(root.join("node_modules/.bin")).expect("create .bin");
    symlink(&pkg, root.join("node_modules/custom-pkg")).expect("link custom-pkg");
    write_file(
        &root.join("node_modules/.bin/custom-cli"),
        &format!("#!/bin/sh\n# cmd-shim-target={}\n", bin_js.display()),
    );

    let config = resolve_cached_config(&root, FallowConfig::default());
    let cold = analyze(config.clone());
    assert!(cold.unused_dev_dependencies.is_empty());
    assert!(
        config.cache_dir.join(PLUGIN_SCRIPT_CACHE_FILE).is_file(),
        "pnpm global-store .bin shim must still persist plugin-script-cache.bin"
    );
    assert!(try_load_for_project(&config).is_some());

    // Pointing a relative .bin shim at a non-store outside file must invalidate and refuse cache save.
    let outside_bin = outer_path.join("outside/bin.js");
    write_file(&outside_bin, "console.log('outside');\n");
    write_file(
        &root.join("node_modules/.bin/custom-cli"),
        "#!/bin/sh\nexec node \"$basedir/../../../outside/bin.js\" \"$@\"\n",
    );
    assert!(
        try_load_for_project(&config).is_none(),
        "editing .bin shim must invalidate plugin + script cache"
    );
    std::fs::remove_file(config.cache_dir.join(PLUGIN_SCRIPT_CACHE_FILE))
        .expect("remove old cache");
    let _ = analyze(config.clone());
    assert!(
        !config.cache_dir.join(PLUGIN_SCRIPT_CACHE_FILE).exists(),
        "non-store escaping .bin shim target must refuse plugin-script-cache.bin save"
    );
}

#[cfg(unix)]
#[test]
fn shim_targeting_global_store_through_project_link_invalidates_on_relink() {
    use std::os::unix::fs::symlink;

    const HASH_V1: &str = "0123456789abcdef0123456789abcdef";
    const HASH_V2: &str = "fedcba9876543210fedcba9876543210";

    let outer = tempfile::tempdir().expect("outer tempdir");
    let outer_path = dunce::canonicalize(outer.path()).expect("canonical outer");
    let root = outer_path.join("project");
    let store = outer_path.join("pnpm-store/v11");
    std::fs::create_dir_all(store.join("files")).expect("create store files dir");
    write_file(&store.join("index.db"), "pnpm-index");

    let pkg_v1 = store
        .join("links/@/rimraf/1.0.0")
        .join(HASH_V1)
        .join("node_modules/rimraf");
    write_file(&pkg_v1.join("package.json"), r#"{ "name": "rimraf" }"#);
    write_file(&pkg_v1.join("bin.js"), "console.log('v1');\n");

    let pkg_v2 = store
        .join("links/@/rimraf/2.0.0")
        .join(HASH_V2)
        .join("node_modules/rimraf");
    write_file(&pkg_v2.join("package.json"), r#"{ "name": "rimraf" }"#);
    write_file(&pkg_v2.join("bin.js"), "console.log('v2');\n");

    write_file(
        &root.join("package.json"),
        r#"{
            "name": "app",
            "main": "src/index.ts",
            "scripts": { "clean": "rimraf dist" },
            "devDependencies": { "zalias": "^1.0.0" }
        }"#,
    );
    write_file(&root.join("src/index.ts"), "export const main = 1;\n");
    std::fs::create_dir_all(root.join("node_modules/.bin")).expect("create .bin");
    symlink(&pkg_v1, root.join("node_modules/zalias")).expect("link zalias -> v1");
    symlink(&pkg_v1, root.join("node_modules/rimraf")).expect("link rimraf -> v1");
    write_file(
        &root.join("node_modules/.bin/rimraf"),
        "#!/bin/sh\nexec node \"$basedir/../rimraf/bin.js\" \"$@\"\n",
    );

    let config = resolve_cached_config(&root, FallowConfig::default());
    let cold = analyze(config.clone());
    assert!(cold.unused_dev_dependencies.is_empty());
    assert!(try_load_for_project(&config).is_some());

    // Relink node_modules/rimraf to v2 while zalias stays on v1.
    std::fs::remove_file(root.join("node_modules/rimraf")).expect("remove rimraf v1 link");
    symlink(&pkg_v2, root.join("node_modules/rimraf")).expect("link rimraf -> v2");
    assert!(
        try_load_for_project(&config).is_none(),
        "relinking node_modules/rimraf behind an in-scope shim target must invalidate cache"
    );
    let after_relink = analyze(config);
    assert_eq!(
        after_relink
            .unused_dev_dependencies
            .iter()
            .map(|d| d.dep.package_name.as_str())
            .collect::<Vec<_>>(),
        vec!["zalias"]
    );
}
