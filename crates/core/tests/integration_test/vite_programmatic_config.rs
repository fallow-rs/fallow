//! End-to-end integration tests for programmatic Vite `configFile` loading
//! (`build`, `createServer`, `preview`, `resolveConfig`, `createBuilder`)
//! (issue #5751).

use std::fs;
use std::path::Path;

use fallow_config::{FallowConfig, OutputFormat, RulesConfig};

use super::common::{create_config, create_production_config};

fn write_file(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dirs");
    }
    fs::write(path, content).expect("write test file");
}

fn relative(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn unused_files(results: &fallow_core::results::AnalysisResults, root: &Path) -> Vec<String> {
    let mut files: Vec<String> = results
        .unused_files
        .iter()
        .map(|f| relative(&f.file.path, root))
        .collect();
    files.sort();
    files
}

fn unused_exports(
    results: &fallow_core::results::AnalysisResults,
    root: &Path,
) -> Vec<(String, String)> {
    let mut exports: Vec<(String, String)> = results
        .unused_exports
        .iter()
        .map(|e| (relative(&e.export.path, root), e.export.export_name.clone()))
        .collect();
    exports.sort();
    exports
}

fn create_config_with_options(
    root: std::path::PathBuf,
    entry: Vec<String>,
    include_entry_exports: bool,
) -> fallow_config::ResolvedConfig {
    let mut config = FallowConfig {
        entry,
        include_entry_exports,
        rules: RulesConfig::default(),
        ..FallowConfig::default()
    };
    config.production = false.into();
    config.resolve(root, OutputFormat::Human, 4, true, true, None)
}

#[test]
fn root_build_script_credits_custom_vite_config_and_default_export() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    write_file(
        root,
        "package.json",
        r#"{
  "name": "root-vite-programmatic",
  "devDependencies": { "vite": "^6.0.0", "tsx": "^4.0.0" },
  "scripts": { "build:preview": "tsx scripts/build-preview.ts" }
}"#,
    );
    write_file(
        root,
        "scripts/build-preview.ts",
        r#"import { build } from "vite";

await build({ configFile: "./vite.preview.config.ts" });
"#,
    );
    write_file(
        root,
        "config/preview-helper.ts",
        r#"export const previewOutDir = "dist/preview";
"#,
    );
    write_file(
        root,
        "vite.preview.config.ts",
        r#"import { defineConfig } from "vite";
import { previewOutDir } from "./config/preview-helper";

export const unusedHelperExport = 42;
export default defineConfig({ build: { outDir: previewOutDir } });
"#,
    );
    write_file(
        root,
        "vite.dead.config.ts",
        r#"import { defineConfig } from "vite";

export default defineConfig({ build: { outDir: "dist/dead" } });
"#,
    );

    // Exercise both package.json script entry discovery (`entry: []`) and explicit `entry: ["scripts/**"]`
    // with `--include-entry-exports` enabled. `config/preview-helper.ts` sits outside `scripts/` so it
    // is reachable only through `vite.preview.config.ts`.
    for entry in [vec![], vec!["scripts/**".into()]] {
        let config = create_config_with_options(root.to_path_buf(), entry, true);
        let results = fallow_core::analyze(&config).expect("analysis should succeed");

        assert_eq!(
            unused_files(&results, root),
            vec!["vite.dead.config.ts"],
            "referenced config and its transitive helper stay live; unreferenced vite.*.config.ts stays unused"
        );
        assert_eq!(
            unused_exports(&results, root),
            vec![(
                "vite.preview.config.ts".to_string(),
                "unusedHelperExport".to_string()
            )],
            "default export is credited even with --include-entry-exports, while extra dead exports stay reported"
        );
        assert!(results.unresolved_imports.is_empty());
    }
}

#[test]
fn workspace_build_script_resolves_package_local_vite_config() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    write_file(
        root,
        "package.json",
        r#"{
  "name": "monorepo",
  "private": true,
  "workspaces": ["packages/*"],
  "devDependencies": { "vite": "^6.0.0" }
}"#,
    );
    write_file(
        root,
        "packages/web/package.json",
        r#"{
  "name": "@repo/web",
  "scripts": { "build:preview": "node scripts/build-preview.mjs" }
}"#,
    );
    write_file(
        root,
        "packages/web/scripts/build-preview.mjs",
        r#"import { build } from "vite";

await build({ configFile: "./vite.preview.config.ts" });
"#,
    );
    write_file(
        root,
        "packages/web/vite.preview.config.ts",
        r#"import { defineConfig } from "vite";

export default defineConfig({ build: { outDir: "dist/preview" } });
"#,
    );

    let config = create_config(root.to_path_buf());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    assert!(
        unused_files(&results, root).is_empty(),
        "workspace package config should resolve against packages/web"
    );
    assert!(
        unused_exports(&results, root).is_empty(),
        "workspace package config default export should be credited"
    );
    assert!(results.unresolved_imports.is_empty());
}

#[test]
fn unreachable_script_does_not_keep_custom_vite_config_alive() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    write_file(
        root,
        "package.json",
        r#"{
  "name": "unreachable-script-test",
  "main": "src/index.ts",
  "devDependencies": { "vite": "^6.0.0" }
}"#,
    );
    write_file(root, "src/index.ts", "export const app = 1;\n");
    write_file(
        root,
        "scripts/dead-build.ts",
        r#"import { build } from "vite";

await build({ configFile: "./vite.orphan.config.ts" });
"#,
    );
    write_file(
        root,
        "vite.orphan.config.ts",
        r#"import { defineConfig } from "vite";

export default defineConfig({ build: { outDir: "dist/orphan" } });
"#,
    );

    let config = create_config(root.to_path_buf());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    assert_eq!(
        unused_files(&results, root),
        vec!["scripts/dead-build.ts", "vite.orphan.config.ts"],
        "a dead script must not keep its referenced config file alive"
    );
}

#[test]
fn path_resolve_dirname_credits_default_export_of_vite_config() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    write_file(
        root,
        "package.json",
        r#"{
  "name": "path-resolve-vite-config",
  "devDependencies": { "vite": "^6.0.0" },
  "scripts": { "build:custom": "node scripts/build.mjs" }
}"#,
    );
    write_file(
        root,
        "scripts/build.mjs",
        r#"import path from "node:path";
import { build } from "vite";

const inlineDir = import.meta.dirname;
await build({ configFile: path.resolve(inlineDir, "../vite.inline.config.ts") });

const boundConfig = path.resolve(import.meta.dirname, "../vite.bound.config.ts");
await build({ configFile: boundConfig });
"#,
    );
    write_file(
        root,
        "vite.inline.config.ts",
        r#"import { defineConfig } from "vite";
export default defineConfig({ build: { outDir: "dist/inline" } });
"#,
    );
    write_file(
        root,
        "vite.bound.config.ts",
        r#"import { defineConfig } from "vite";
export default defineConfig({ build: { outDir: "dist/bound" } });
"#,
    );

    let config = create_config_with_options(root.to_path_buf(), vec![], true);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    assert!(unused_files(&results, root).is_empty());
    assert!(
        unused_exports(&results, root).is_empty(),
        "path.resolve(__dirname, ...) passed to build({{ configFile }}) must credit default export"
    );
}

#[test]
fn unresolvable_config_file_does_not_report_unresolved_import() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    write_file(
        root,
        "package.json",
        r#"{
  "name": "speculative-missing-config",
  "devDependencies": { "vite": "^6.0.0" },
  "scripts": { "build:preview": "node scripts/build.mjs" }
}"#,
    );
    write_file(
        root,
        "scripts/build.mjs",
        r#"import { build } from "vite";

await build({ configFile: "./generated/vite.runtime.config.ts" });
"#,
    );

    let config = create_config(root.to_path_buf());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    assert!(
        results.unresolved_imports.is_empty(),
        "speculative configFile must not fabricate unresolved-import findings"
    );
    assert!(
        results.unlisted_dependencies.is_empty(),
        "speculative configFile must not fabricate unlisted-dependency findings"
    );
}

#[test]
fn production_mode_does_not_promote_dev_script_config_to_production_entry() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    write_file(
        root,
        "package.json",
        r#"{
  "name": "prod-mode-vite-config",
  "main": "src/index.ts",
  "devDependencies": { "vite": "^6.0.0" },
  "scripts": { "build:preview": "node scripts/build.mjs" }
}"#,
    );
    write_file(root, "src/index.ts", "export const app = 1;\n");
    write_file(
        root,
        "scripts/build.mjs",
        r#"import { build } from "vite";

await build({ configFile: "./vite.preview.config.ts" });
"#,
    );
    write_file(
        root,
        "vite.preview.config.ts",
        r#"import { defineConfig } from "vite";

export default defineConfig({ build: { outDir: "dist/preview" } });
"#,
    );

    let config = create_production_config(root.to_path_buf());
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    assert!(
        results.dev_dependencies_in_production.is_empty(),
        "programmatic configFile must not pull dev config into production dependency scope"
    );
}
