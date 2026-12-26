#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

use std::path::Path;

use serde_json::Value;
use tempfile::TempDir;

use crate::common::{parse_analysis, parse_json, run_fallow_in_root};

fn write_file(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, content).unwrap();
}

fn build_monorepo() -> TempDir {
    let dir = TempDir::new().unwrap();
    let root = dir.path();

    write_file(
        root,
        "package.json",
        r#"{
  "name": "mono-root",
  "private": true,
  "workspaces": ["packages/*", "apps/*"],
  "exports": {
    ".": "./root-entry.ts"
  }
}"#,
    );

    // Private workspace with consumed, type-consumed, asset, wildcard, null, and unconsumed exports
    write_file(
        root,
        "packages/shared/package.json",
        r#"{
  "name": "@mono/shared",
  "private": true,
  "exports": {
    ".": "./src/index.ts",
    "./sub": "./src/sub.ts",
    "./types": "./src/types.ts",
    "./legacy": "./src/legacy.ts",
    "./utils/*": "./src/utils/*.ts",
    "./internal": null,
    "./package.json": "./package.json",
    "./styles.css": "./dist/styles.css"
  }
}"#,
    );
    write_file(
        root,
        "packages/shared/src/index.ts",
        "export const rootVal = 1;\n",
    );
    write_file(
        root,
        "packages/shared/src/sub.ts",
        "export const subVal = 2;\n",
    );
    write_file(
        root,
        "packages/shared/src/types.ts",
        "export type SharedType = { id: string };\n",
    );
    write_file(
        root,
        "packages/shared/src/legacy.ts",
        "export const legacyVal = 3;\n",
    );

    // Non-private workspace (should be skipped)
    write_file(
        root,
        "packages/public-lib/package.json",
        r#"{
  "name": "@mono/public-lib",
  "exports": {
    ".": "./src/index.ts",
    "./unused-public": "./src/unused.ts"
  }
}"#,
    );
    write_file(
        root,
        "packages/public-lib/src/index.ts",
        "export const pub = 1;\n",
    );
    write_file(
        root,
        "packages/public-lib/src/unused.ts",
        "export const pubUnused = 2;\n",
    );

    // Private workspace listed in publicPackages (should be skipped)
    write_file(
        root,
        "packages/sdk/package.json",
        r#"{
  "name": "@mono/sdk",
  "private": true,
  "exports": {
    ".": "./src/index.ts",
    "./unused-sdk": "./src/unused.ts"
  }
}"#,
    );
    write_file(root, "packages/sdk/src/index.ts", "export const sdk = 1;\n");
    write_file(
        root,
        "packages/sdk/src/unused.ts",
        "export const sdkUnused = 2;\n",
    );

    // Consumer app workspace
    write_file(
        root,
        "apps/web/package.json",
        r#"{
  "name": "@mono/web",
  "private": true,
  "main": "./src/index.ts",
  "dependencies": {
    "@mono/shared": "workspace:*"
  }
}"#,
    );
    write_file(
        root,
        "apps/web/src/index.ts",
        r"import { rootVal } from '@mono/shared';
import { subVal } from '@mono/shared/sub';
import type { SharedType } from '@mono/shared/types';
const item: SharedType = { id: String(rootVal + subVal) };
console.log(item);
",
    );

    write_file(
        root,
        ".fallowrc.json",
        r#"{
  "publicPackages": ["@mono/sdk"]
}"#,
    );

    dir
}

fn dead_code(root: &Path, extra: &[&str]) -> Value {
    let mut args = vec!["--format", "json", "--quiet", "--no-cache"];
    args.extend_from_slice(extra);
    parse_analysis(&run_fallow_in_root("dead-code", root, &args))
}

#[test]
fn unconsumed_workspace_export_is_off_by_default() {
    let dir = build_monorepo();
    let raw = parse_json(&run_fallow_in_root(
        "dead-code",
        dir.path(),
        &["--format", "json", "--quiet", "--no-cache"],
    ));
    assert!(raw.get("unconsumed_workspace_exports").is_none());
    assert!(raw["summary"].get("unconsumed_workspace_exports").is_none());
    let json = dead_code(dir.path(), &[]);
    assert!(
        json["unconsumed_workspace_exports"]
            .as_array()
            .is_none_or(Vec::is_empty)
    );
}

#[test]
fn reports_only_unconsumed_concrete_private_workspace_exports() {
    let dir = build_monorepo();
    let json = dead_code(dir.path(), &["--only-rules", "unconsumed-workspace-export"]);

    let findings = json["unconsumed_workspace_exports"]
        .as_array()
        .expect("unconsumed_workspace_exports array");
    assert_eq!(
        findings.len(),
        1,
        "expected only ./legacy, got: {findings:?}"
    );
    assert_eq!(json["summary"]["unconsumed_workspace_exports"], 1);

    let f = &findings[0];
    assert_eq!(f["path"], "packages/shared/package.json");
    assert_eq!(f["package_name"], "@mono/shared");
    assert_eq!(f["subpath"], "./legacy");
    assert_eq!(f["target"], "./src/legacy.ts");
    assert_eq!(f["line"], 8);
    assert!(
        f["finding_id"]
            .as_str()
            .unwrap()
            .starts_with("dc1:unconsumed-workspace-export:")
    );
}

#[test]
fn skips_private_config_package_referenced_by_tsconfig_extends() {
    let dir = build_monorepo();
    let root = dir.path();

    write_file(
        root,
        "packages/typescript-config/package.json",
        r#"{
  "name": "@repo/typescript-config",
  "private": true,
  "exports": {
    "./base.json": "./base.json"
  }
}"#,
    );
    write_file(
        root,
        "packages/typescript-config/base.json",
        r#"{ "compilerOptions": { "strict": true } }"#,
    );
    write_file(
        root,
        "apps/web/tsconfig.json",
        r#"{ "extends": "@repo/typescript-config/base.json" }"#,
    );

    let json = dead_code(root, &["--only-rules", "unconsumed-workspace-export"]);
    let findings = json["unconsumed_workspace_exports"]
        .as_array()
        .expect("unconsumed_workspace_exports array");
    assert!(
        !findings
            .iter()
            .any(|f| f["package_name"] == "@repo/typescript-config"),
        "plugin-referenced config package must not be flagged: {findings:?}"
    );
}
