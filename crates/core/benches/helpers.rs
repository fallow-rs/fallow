#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]
#![allow(
    dead_code,
    reason = "each bench target includes this module and uses a different subset of the helpers"
)]

use std::path::PathBuf;

use fallow_config::{BoundaryConfig, FallowConfig, OutputFormat};
use tempfile::TempDir;

#[path = "../../benchmarks/benches/support/threads.rs"]
mod threads;

#[must_use]
pub fn create_test_config(root: PathBuf) -> fallow_config::ResolvedConfig {
    make_config(root, true)
}

#[must_use]
pub fn make_config(root: PathBuf, no_cache: bool) -> fallow_config::ResolvedConfig {
    FallowConfig {
        shared_state_allowlist: Vec::new(),
        type_aware: fallow_config::TypeAwareConfig::default(),
        schema: None,
        minimum_version: None,
        extends: vec![],
        entry: vec![],
        support_entry: vec![],
        ignore_patterns: vec![],
        ignore_workspaces: vec![],
        ignore_findings: vec![],
        framework: vec![],
        workspaces: None,
        ignore_dependencies: vec![],
        ignore_binaries: vec![],
        ignore_command_entries: vec![],
        ignore_unresolved_imports: vec![],
        ignore_exports: vec![],
        ignore_catalog_references: vec![],
        ignore_dependency_overrides: vec![],
        ignore_exports_used_in_file: fallow_config::IgnoreExportsUsedInFileConfig::default(),
        keep_export_tags: fallow_config::KeepExportTags::default(),
        used_class_members: vec![],
        ignore_decorators: vec![],
        unused_component_props: fallow_config::UnusedComponentPropsConfig::default(),
        circular_dependencies: fallow_config::CircularDependenciesConfig::default(),
        effect: fallow_config::EffectConfig::default(),
        test_only_exports: fallow_config::TestOnlyExportsConfig::default(),
        low_signal_tests: fallow_config::LowSignalTestsConfig::default(),
        duplication: fallow_config::DuplicationConfig::default(),
        similar_code: fallow_config::SimilarCodeConfig::default(),
        mutation: fallow_config::MutationConfig::default(),
        health: fallow_config::HealthConfig::default(),
        rules: fallow_config::RulesConfig::default(),
        boundaries: BoundaryConfig::default(),
        production: false.into(),
        plugins: vec![],
        rule_packs: vec![],
        banned_dependencies: fallow_config::BannedDependenciesConfig::default(),
        dynamically_loaded: vec![],
        contract_consumers: vec![],
        markup_extensions: vec![],
        overrides: vec![],
        audit: fallow_config::AuditConfig::default(),
        baselines: fallow_config::BaselinesConfig::default(),
        codeowners: None,
        public_packages: vec![],
        flags: fallow_config::FlagsConfig::default(),
        security: fallow_config::SecurityConfig::default(),
        fix: fallow_config::FixConfig::default(),
        resolve: fallow_config::ResolveConfig::default(),
        sealed: false,
        include_entry_exports: false,
        show_cascade: false,
        auto_imports: false,
        credit_merged_namespaces: false,
        fail_on_parse_error: false,
        cache: fallow_config::CacheConfig::default(),
        paths: fallow_config::ConfigPaths::default(),
        outside_keys: fallow_config::OutsideKeys::default(),
        production_sources: fallow_config::ProductionSources::default(),
        code: None,
    }
    .resolve(
        root,
        OutputFormat::Human,
        threads::bench_threads(),
        no_cache,
        true,
        None,
    )
}

/// Generate a synthetic project with `file_count` source files.
/// Half of the exports are consumed by the entry point, the other half are "dead".
#[must_use]
pub fn create_synthetic_project(
    name: &str,
    file_count: usize,
) -> (TempDir, fallow_config::ResolvedConfig) {
    create_synthetic_project_with_cache(name, file_count, true)
}

/// # Panics
///
/// Panics if temporary directory creation or file writes fail.
#[must_use]
pub fn create_synthetic_project_with_cache(
    name: &str,
    file_count: usize,
    no_cache: bool,
) -> (TempDir, fallow_config::ResolvedConfig) {
    let temp_dir = tempfile::Builder::new()
        .prefix(&format!("fallow-bench-{name}-"))
        .tempdir()
        .unwrap();
    let root = temp_dir.path().to_path_buf();
    std::fs::create_dir_all(root.join("src")).unwrap();

    std::fs::write(
        root.join("package.json"),
        r#"{"name": "bench-project", "main": "src/index.ts", "dependencies": {"react": "^18"}}"#,
    )
    .unwrap();

    for i in 0..file_count {
        let content = format!(
            r"
export const value{i} = {i};
export function fn{i}() {{ return {i}; }}
export type Type{i} = {{ value: number }};
export const helper{i} = () => value{i} + 1;
"
        );
        std::fs::write(root.join(format!("src/module{i}.ts")), content).unwrap();
    }

    let used_count = file_count / 2;
    let imports: Vec<String> = (0..used_count)
        .map(|i| format!("import {{ value{i} }} from './module{i}';"))
        .collect();
    let uses: Vec<String> = (0..used_count)
        .map(|i| format!("console.log(value{i});"))
        .collect();
    std::fs::write(
        root.join("src/index.ts"),
        format!("{}\n{}\n", imports.join("\n"), uses.join("\n")),
    )
    .unwrap();

    let config = make_config(root, no_cache);
    (temp_dir, config)
}

/// Write `contents` to `path` below `root`, with its parent directories.
fn write_fixture(root: &std::path::Path, path: &str, contents: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

/// A monorepo of `package_count` small example packages, each with its own
/// Vite, ESLint and Vitest setup, like the example folder of a library. The
/// plugin, script and hook stages run one time for each package, so the cost
/// grows with the count of packages and not with the size of the code.
///
/// # Panics
///
/// Panics if temporary directory creation or file writes fail.
#[must_use]
pub fn create_plugin_workspace_project(
    package_count: usize,
) -> (TempDir, fallow_config::ResolvedConfig) {
    let temp_dir = tempfile::Builder::new()
        .prefix("fallow-bench-plugin-workspace-")
        .tempdir()
        .unwrap();
    let root = temp_dir.path().to_path_buf();
    write_fixture(
        &root,
        "package.json",
        r#"{"name": "bench-plugin-workspace", "private": true, "workspaces": ["examples/*"],
  "scripts": {"lint": "eslint .", "test": "vitest run"},
  "devDependencies": {"eslint": "^9.0.0", "typescript": "^5.0.0", "vitest": "^3.0.0"}}"#,
    );
    write_fixture(
        &root,
        "pnpm-workspace.yaml",
        "packages:\n  - \"examples/*\"\n",
    );
    let eslint_config = "import js from '@eslint/js';\nexport default [js.configs.recommended];\n";
    write_fixture(&root, "eslint.config.js", eslint_config);
    for index in 0..package_count {
        let dir = format!("examples/example-{index}");
        write_fixture(
            &root,
            &format!("{dir}/package.json"),
            &format!(
                r#"{{"name": "@bench/example-{index}", "private": true, "type": "module",
  "scripts": {{"dev": "vite", "build": "tsc -b && vite build", "test": "vitest run", "lint": "eslint ."}},
  "dependencies": {{"react": "^19.0.0", "react-dom": "^19.0.0"}},
  "devDependencies": {{"@vitejs/plugin-react": "^4.0.0", "eslint": "^9.0.0", "typescript": "^5.0.0", "vite": "^6.0.0", "vitest": "^3.0.0"}}}}"#
            ),
        );
        write_fixture(
            &root,
            &format!("{dir}/vite.config.ts"),
            "import { defineConfig } from 'vite';\nimport react from '@vitejs/plugin-react';\n\nexport default defineConfig({ plugins: [react()] });\n",
        );
        write_fixture(&root, &format!("{dir}/eslint.config.js"), eslint_config);
        write_fixture(
            &root,
            &format!("{dir}/tsconfig.json"),
            r#"{"compilerOptions": {"jsx": "react-jsx", "module": "ESNext", "strict": true}, "include": ["src"]}"#,
        );
        write_fixture(
            &root,
            &format!("{dir}/index.html"),
            r#"<div id="root"></div><script type="module" src="/src/main.tsx"></script>"#,
        );
        write_fixture(
            &root,
            &format!("{dir}/src/main.tsx"),
            "import { createRoot } from 'react-dom/client';\nimport { App } from './App';\n\ncreateRoot(document.getElementById('root')!).render(<App />);\n",
        );
        write_fixture(
            &root,
            &format!("{dir}/src/App.tsx"),
            &format!(
                "export function App() {{\n  return <h1>Example {index}</h1>;\n}}\n\nexport const unusedTitle = 'example {index}';\n"
            ),
        );
        write_fixture(
            &root,
            &format!("{dir}/src/App.test.tsx"),
            "import { test } from 'vitest';\nimport { App } from './App';\n\ntest('renders', () => {\n  App();\n});\n",
        );
    }
    let config = make_config(root, true);
    (temp_dir, config)
}

pub fn analyze(
    config: &fallow_config::ResolvedConfig,
) -> fallow_engine::EngineResult<fallow_core::results::AnalysisResults> {
    fallow_engine::session::AnalysisSession::from_resolved_config(config.clone())?
        .analyze_dead_code()
        .map(|analysis| analysis.results)
}
