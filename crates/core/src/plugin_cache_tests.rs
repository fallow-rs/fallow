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
    let cold_diags: Vec<PathBuf> = fallow_config::workspace_diagnostics_for(&root)
        .into_iter()
        .map(|d| d.path)
        .collect();
    assert!(
        !cold_diags.is_empty(),
        "fixture must emit at least one plugin config diagnostic on the cold run"
    );

    // Clear recorded diagnostics, then run a warm cache hit and verify they are restored.
    crate::publish_cached_plugin_diagnostics(
        &crate::plugins::AggregatedPluginResult::default(),
        &root,
    );
    let discovery_warm = discover_for_test(&config);
    let _warm = prepare_dead_code_backend_prelude(&config, discovery_warm).expect("warm prelude");
    let warm_diags: Vec<PathBuf> = fallow_config::workspace_diagnostics_for(&root)
        .into_iter()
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
        dirs: Vec::new(),
        dir_exists: Vec::new(),
        file_exists: Vec::new(),
        missing: Vec::new(),
        warnings: Vec::new(),
        poisoned: false,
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
        dirs: Vec::new(),
        dir_exists: Vec::new(),
        file_exists: Vec::new(),
        missing: Vec::new(),
        warnings: Vec::new(),
        poisoned: false,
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
        files: Vec::new(),
        dirs: Vec::new(),
        dir_exists: Vec::new(),
        file_exists: Vec::new(),
        missing: vec![created_mid_run],
        warnings: Vec::new(),
        poisoned: false,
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
