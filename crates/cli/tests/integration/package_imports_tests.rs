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

fn build_package_imports_project() -> TempDir {
    let dir = TempDir::new().unwrap();
    let root = dir.path();

    write_file(
        root,
        "package.json",
        r##"{
  "name": "pkg-imports-demo",
  "private": true,
  "type": "module",
  "main": "./src/index.ts",
  "imports": {
    "#used": "./src/used.ts",
    "#wild/*": "./src/wild/*.ts",
    "#unused": "./src/unused.ts",
    "#unused-wild/*": "./src/unused-wild/*.ts",
    "#blocked": null,
    "#external": "node:path",
    "#missing-import": "./src/does-not-exist.ts"
  },
  "exports": {
    ".": {
      "types": "./dist/index.d.ts",
      "import": "./dist/index.js"
    },
    "./missing-export": "./src/missing-export.ts",
    "./dist-missing": "./dist/no-source.js",
    "./wild/*": "./src/wild/*.ts",
    "./restricted": null,
    "./package.json": "./package.json"
  }
}"##,
    );
    write_file(
        root,
        "tsconfig.json",
        r#"{"compilerOptions":{"rootDir":"src","outDir":"dist"}}"#,
    );
    write_file(
        root,
        "src/index.ts",
        r"import { usedVal } from '#used';
import { wildVal } from '#wild/item';
export const total = usedVal + wildVal;
",
    );
    write_file(root, "src/used.ts", "export const usedVal = 1;\n");
    write_file(root, "src/wild/item.ts", "export const wildVal = 2;\n");
    write_file(root, "src/unused.ts", "export const unusedVal = 3;\n");

    dir
}

fn dead_code(root: &Path, extra: &[&str]) -> Value {
    let mut args = vec!["--format", "json", "--quiet", "--no-cache"];
    args.extend_from_slice(extra);
    parse_analysis(&run_fallow_in_root("dead-code", root, &args))
}

#[test]
fn package_import_and_missing_target_rules_are_off_by_default() {
    let dir = build_package_imports_project();
    let raw = parse_json(&run_fallow_in_root(
        "dead-code",
        dir.path(),
        &["--format", "json", "--quiet", "--no-cache"],
    ));
    assert!(raw.get("unused_package_imports").is_none());
    assert!(raw.get("missing_package_targets").is_none());
    assert!(raw["summary"].get("unused_package_imports").is_none());
    assert!(raw["summary"].get("missing_package_targets").is_none());
}

#[test]
fn reports_unused_package_imports_and_skips_in_production_mode() {
    let dir = build_package_imports_project();
    let json = dead_code(dir.path(), &["--only-rules", "unused-package-import"]);

    let findings = json["unused_package_imports"]
        .as_array()
        .expect("unused_package_imports array");
    let specifiers: Vec<&str> = findings
        .iter()
        .map(|f| f["specifier"].as_str().unwrap())
        .collect();
    assert_eq!(
        specifiers,
        vec!["#unused", "#unused-wild/*", "#external", "#missing-import"],
        "unexpected unused_package_imports: {findings:?}"
    );
    assert_eq!(json["summary"]["unused_package_imports"], 4);

    // Production mode skips unused-package-import and warns on stderr.
    let prod_out = run_fallow_in_root(
        "dead-code",
        dir.path(),
        &[
            "--format",
            "json",
            "--no-cache",
            "--production",
            "--only-rules",
            "unused-package-import",
        ],
    );
    let prod_json = parse_analysis(&prod_out);
    assert!(
        prod_json["unused_package_imports"]
            .as_array()
            .is_none_or(Vec::is_empty)
    );
    assert!(
        prod_out.stderr.contains("unused-package-import"),
        "expected production warning on stderr, got: {}",
        prod_out.stderr
    );
}

#[test]
fn reports_missing_package_targets_and_accounts_for_dist_sources() {
    let dir = build_package_imports_project();
    let json = dead_code(dir.path(), &["--only-rules", "missing-package-target"]);

    let findings = json["missing_package_targets"]
        .as_array()
        .expect("missing_package_targets array");
    let keys: Vec<(&str, &str, &str)> = findings
        .iter()
        .map(|f| {
            (
                f["field"].as_str().unwrap(),
                f["specifier"].as_str().unwrap(),
                f["target"].as_str().unwrap(),
            )
        })
        .collect();
    // `./dist/index.d.ts` and `./dist/index.js` map to `src/index.ts`, so they
    // must NOT be reported. `#external` is a bare specifier, `./wild/*` is a
    // wildcard, `./restricted` is null, and `./package.json` is skipped.
    assert_eq!(
        keys,
        vec![
            ("imports", "#missing-import", "./src/does-not-exist.ts"),
            ("exports", "./missing-export", "./src/missing-export.ts"),
            ("exports", "./dist-missing", "./dist/no-source.js"),
        ],
        "unexpected missing_package_targets: {findings:?}"
    );
    assert_eq!(json["summary"]["missing_package_targets"], 3);
}

#[test]
fn missing_package_target_skips_gitignored_dist_targets() {
    let dir = build_package_imports_project();
    // Mark as a git repository that ignores dist/.
    std::fs::create_dir_all(dir.path().join(".git")).unwrap();
    write_file(dir.path(), ".gitignore", "dist/\n");

    let json = dead_code(dir.path(), &["--only-rules", "missing-package-target"]);
    let findings = json["missing_package_targets"]
        .as_array()
        .expect("missing_package_targets array");
    let targets: Vec<&str> = findings
        .iter()
        .map(|f| f["target"].as_str().unwrap())
        .collect();
    assert_eq!(
        targets,
        vec!["./src/does-not-exist.ts", "./src/missing-export.ts"],
        "gitignored dist/ targets should be skipped: {findings:?}"
    );
}

#[test]
fn unused_package_import_credits_glob_resolve_and_interpolated_dynamic_imports() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();

    write_file(
        root,
        "package.json",
        r##"{
  "name": "dynamic-hash-demo",
  "private": true,
  "type": "module",
  "main": "./src/index.ts",
  "imports": {
    "#locales/*.js": "./src/locales/*.js",
    "#worker": "./src/worker.ts",
    "#meta-worker": "./src/meta-worker.ts",
    "#tpl/*.js": "./src/tpl/*.js",
    "#concat/*.js": "./src/concat/*.js",
    "#dead": "./src/dead.ts"
  }
}"##,
    );
    write_file(
        root,
        "src/index.ts",
        r"export async function load(lang: string) {
  const globbed = import.meta.glob('#locales/*.js');
  const resolvedA = require.resolve('#worker');
  const resolvedB = import.meta.resolve('#meta-worker');
  const tplMod = await import(`#tpl/${lang}.js`);
  const concatMod = await import('#concat/' + lang + '.js');
  return { globbed, resolvedA, resolvedB, tplMod, concatMod };
}
",
    );
    write_file(root, "src/worker.ts", "export const w = 1;\n");
    write_file(root, "src/meta-worker.ts", "export const mw = 2;\n");
    write_file(root, "src/dead.ts", "export const d = 3;\n");

    let json = dead_code(root, &["--only-rules", "unused-package-import"]);
    let findings = json["unused_package_imports"]
        .as_array()
        .expect("unused_package_imports array");
    let specifiers: Vec<&str> = findings
        .iter()
        .map(|f| f["specifier"].as_str().unwrap())
        .collect();
    assert_eq!(
        specifiers,
        vec!["#dead"],
        "only #dead should be reported as unused: {findings:?}"
    );
}

#[test]
fn missing_package_target_skips_partly_built_gitignored_dist_and_reports_missing_root_index() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();

    // Git repository ignoring dist/, with dist/foo.d.ts present and dist/foo.js missing.
    std::fs::create_dir_all(root.join(".git")).unwrap();
    write_file(root, ".gitignore", "dist/\n");
    write_file(
        root,
        "package.json",
        r#"{
  "name": "partly-built-demo",
  "exports": {
    ".": "./index.js",
    "./foo": {
      "types": "./dist/foo.d.ts",
      "import": "./dist/foo.js"
    }
  }
}"#,
    );
    write_file(root, "src/index.ts", "export const root = 1;\n");
    write_file(root, "src/entries/foo.ts", "export const foo = 2;\n");
    write_file(root, "dist/foo.d.ts", "export declare const foo: number;\n");

    let json = dead_code(root, &["--only-rules", "missing-package-target"]);
    let findings = json["missing_package_targets"]
        .as_array()
        .expect("missing_package_targets array");
    let targets: Vec<&str> = findings
        .iter()
        .map(|f| f["target"].as_str().unwrap())
        .collect();
    assert_eq!(
        targets,
        vec!["./index.js"],
        "partly built gitignored dist/foo.js must be skipped while missing root ./index.js is reported: {findings:?}"
    );
}

#[test]
fn unused_package_import_abstains_on_wildcards_with_opaque_dynamic_import_but_reports_exact() {
    for source in [
        "export const load = (n: string) => import(n);\n",
        "export const load = async (n: string) => { await import(n); };\n",
    ] {
        let dir = TempDir::new().unwrap();
        let root = dir.path();

        write_file(
            root,
            "package.json",
            r##"{
  "name": "opaque-import-demo",
  "private": true,
  "type": "module",
  "main": "./src/index.ts",
  "imports": {
    "#x/*": "./src/x/*.ts",
    "#dead": "./src/dead.ts"
  }
}"##,
        );
        write_file(root, "src/index.ts", source);
        write_file(root, "src/dead.ts", "export const dead = 1;\n");

        let json = dead_code(root, &["--only-rules", "unused-package-import"]);
        let findings = json["unused_package_imports"]
            .as_array()
            .expect("unused_package_imports array");
        let specifiers: Vec<&str> = findings
            .iter()
            .map(|f| f["specifier"].as_str().unwrap())
            .collect();
        assert_eq!(
            specifiers,
            vec!["#dead"],
            "opaque dynamic import ({source:?}) should abstain on #x/* while still reporting exact #dead: {findings:?}"
        );
    }
}
