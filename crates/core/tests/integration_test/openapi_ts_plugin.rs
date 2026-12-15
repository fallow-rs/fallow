//! End-to-end tests for `@hey-api/openapi-ts` plugin activation, config file
//! recognition, and `output.postProcess` script/package crediting (issue #6635).

use std::fs;
use std::path::Path;

use super::common::create_config;

fn unused_files(root: &Path, results: &fallow_core::results::AnalysisResults) -> Vec<String> {
    let mut files: Vec<String> = results
        .unused_files
        .iter()
        .map(|f| {
            f.file
                .path
                .strip_prefix(root)
                .unwrap_or(&f.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    files.sort();
    files
}

fn unused_dev_deps(results: &fallow_core::results::AnalysisResults) -> Vec<String> {
    let mut deps: Vec<String> = results
        .unused_dev_dependencies
        .iter()
        .map(|d| d.dep.package_name.clone())
        .collect();
    deps.sort();
    deps
}

#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn hey_api_openapi_ts_credits_config_and_post_process_scripts() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    fs::create_dir_all(root.join("scripts")).unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(root.join("node_modules/@hey-api/openapi-ts")).unwrap();
    fs::create_dir_all(root.join("node_modules/prettier")).unwrap();
    fs::create_dir_all(root.join("node_modules/dprint")).unwrap();
    fs::create_dir_all(root.join("node_modules/unused-control")).unwrap();

    fs::write(
        root.join("package.json"),
        r#"{
  "name": "openapi-ts-repro",
  "private": true,
  "type": "module",
  "main": "src/index.ts",
  "scripts": {
    "gen:api-client": "openapi-ts"
  },
  "devDependencies": {
    "@hey-api/openapi-ts": "^0.99.0",
    "prettier": "^3.0.0",
    "dprint": "^0.47.0",
    "unused-control": "^1.0.0"
  }
}"#,
    )
    .unwrap();
    fs::write(
        root.join("node_modules/@hey-api/openapi-ts/package.json"),
        r#"{"name":"@hey-api/openapi-ts","version":"0.99.0","bin":{"openapi-ts":"./bin/run.js"}}"#,
    )
    .unwrap();
    fs::write(
        root.join("node_modules/prettier/package.json"),
        r#"{"name":"prettier","version":"3.0.0"}"#,
    )
    .unwrap();
    fs::write(
        root.join("node_modules/dprint/package.json"),
        r#"{"name":"dprint","version":"0.47.0"}"#,
    )
    .unwrap();
    fs::write(
        root.join("node_modules/unused-control/package.json"),
        r#"{"name":"unused-control","version":"1.0.0"}"#,
    )
    .unwrap();

    fs::write(root.join("src/index.ts"), "export const app = 1;\n").unwrap();
    fs::write(
        root.join("openapi-ts.config.ts"),
        r#"import { defineConfig } from "@hey-api/openapi-ts";

export default defineConfig({
  input: "./openapi.json",
  output: {
    path: "./generated",
    postProcess: [
      { command: "bun", args: ["fmt", "--no-script", "{{path}}"] },
      { command: "bun", args: ["scripts/patch-api-client.ts"] },
      "prettier",
      { command: "dprint", args: ["fmt", "{{path}}"] },
    ],
  },
});
"#,
    )
    .unwrap();
    fs::write(
        root.join("scripts/patch-api-client.ts"),
        r#"import { writeFileSync } from "node:fs";
import { formatPatch } from "./patch-helper.ts";

writeFileSync("client.gen.ts", formatPatch("// patched\n"));
"#,
    )
    .unwrap();
    fs::write(
        root.join("scripts/patch-helper.ts"),
        "export function formatPatch(text: string): string { return text; }\n",
    )
    .unwrap();
    fs::write(
        root.join("scripts/unused-script.ts"),
        "export const orphan = 42;\n",
    )
    .unwrap();

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");

    assert_eq!(
        unused_files(root, &results),
        vec!["scripts/unused-script.ts"],
        "config and postProcess scripts (plus their imports) should be used, while unrelated unused files stay reported"
    );
    assert_eq!(
        unused_dev_deps(&results),
        vec!["unused-control"],
        "only the unrelated devDependency should remain unused"
    );
}

#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn openapi_typescript_does_not_cross_credit_unused_hey_api_openapi_ts() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(root.join("node_modules/openapi-typescript")).unwrap();
    fs::create_dir_all(root.join("node_modules/@hey-api/openapi-ts")).unwrap();

    fs::write(
        root.join("package.json"),
        r#"{
  "name": "openapi-typescript-only",
  "private": true,
  "type": "module",
  "main": "src/index.ts",
  "scripts": {
    "gen:types": "openapi-typescript schema.yaml -o src/schema.d.ts"
  },
  "devDependencies": {
    "openapi-typescript": "^7.0.0",
    "@hey-api/openapi-ts": "^0.99.0"
  }
}"#,
    )
    .unwrap();
    fs::write(
        root.join("node_modules/openapi-typescript/package.json"),
        r#"{"name":"openapi-typescript","version":"7.0.0","bin":{"openapi-typescript":"./bin/cli.js"}}"#,
    )
    .unwrap();
    fs::write(
        root.join("node_modules/@hey-api/openapi-ts/package.json"),
        r#"{"name":"@hey-api/openapi-ts","version":"0.99.0","bin":{"openapi-ts":"./bin/run.js"}}"#,
    )
    .unwrap();
    fs::write(root.join("src/index.ts"), "export const app = 1;\n").unwrap();

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");

    assert_eq!(
        unused_dev_deps(&results),
        vec!["@hey-api/openapi-ts"],
        "invoking openapi-typescript must not credit an unused @hey-api/openapi-ts dependency"
    );
}

#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn dot_config_openapi_ts_discovers_and_credits_root_relative_post_process_script() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    fs::create_dir_all(root.join(".config")).unwrap();
    fs::create_dir_all(root.join("scripts")).unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(root.join("node_modules/@hey-api/openapi-ts")).unwrap();

    fs::write(
        root.join("package.json"),
        r#"{
  "name": "dot-config-openapi-ts",
  "private": true,
  "type": "module",
  "main": "src/index.ts",
  "devDependencies": {
    "@hey-api/openapi-ts": "^0.99.0"
  }
}"#,
    )
    .unwrap();
    fs::write(
        root.join("node_modules/@hey-api/openapi-ts/package.json"),
        r#"{"name":"@hey-api/openapi-ts","version":"0.99.0","bin":{"openapi-ts":"./bin/run.js"}}"#,
    )
    .unwrap();
    fs::write(root.join("src/index.ts"), "export const app = 1;\n").unwrap();
    fs::write(
        root.join(".config/openapi-ts.ts"),
        r#"export default {
  input: "./openapi.json",
  output: {
    path: "./generated",
    postProcess: [{ command: "bun", args: ["scripts/patch-api-client.ts"] }],
  },
};
"#,
    )
    .unwrap();
    fs::write(
        root.join("scripts/patch-api-client.ts"),
        "export const patched = true;\n",
    )
    .unwrap();
    fs::write(
        root.join("scripts/unused-script.ts"),
        "export const orphan = 1;\n",
    )
    .unwrap();

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");

    assert_eq!(
        unused_files(root, &results),
        vec!["scripts/unused-script.ts"],
        ".config/openapi-ts.ts should credit scripts/patch-api-client.ts from root"
    );
    assert!(
        unused_dev_deps(&results).is_empty(),
        "@hey-api/openapi-ts should be credited by .config/openapi-ts.ts evidence: {:?}",
        unused_dev_deps(&results)
    );
}
