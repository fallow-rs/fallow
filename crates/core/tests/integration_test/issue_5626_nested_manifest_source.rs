//! Issue #5626: a root `exports` target is the `main` file of a nested
//! `package.json` that is not a workspace member. The `source` field of that
//! manifest names the file that the build reads, so that file is a public
//! entry and its exports are used.

use std::path::{Path, PathBuf};

use fallow_config::{FallowConfig, OutputFormat};

/// Write a root package with a sub-path package `sub/` in the layout of
/// `preact/compat`. `sub_manifest` is the `package.json` of `sub/`. The
/// project has one workspace member, `demo/`, and `sub/` is not a member.
/// A project with workspaces does not scan the `exports` directories for
/// nested manifests, so only the root `exports` map names `sub/`.
fn write_project(root: &Path, sub_manifest: &str) {
    std::fs::create_dir_all(root.join("src")).expect("root source directory");
    std::fs::create_dir_all(root.join("demo")).expect("demo directory");
    std::fs::write(root.join("pnpm-workspace.yaml"), "packages:\n  - demo\n")
        .expect("pnpm workspace file");
    std::fs::write(
        root.join("demo/package.json"),
        r#"{ "name": "demo", "private": true, "main": "index.js" }"#,
    )
    .expect("demo manifest");
    std::fs::write(root.join("demo/index.js"), "console.log(1);\n").expect("demo source");
    std::fs::create_dir_all(root.join("sub/src")).expect("sub source directory");
    std::fs::write(
        root.join("package.json"),
        r#"{
  "name": "repro",
  "main": "dist/repro.mjs",
  "source": "src/index.js",
  "exports": {
    ".": "./dist/repro.mjs",
    "./sub": { "types": "./sub/src/index.d.ts", "default": "./sub/dist/x.mjs" }
  }
}"#,
    )
    .expect("root manifest");
    std::fs::write(root.join("src/index.js"), "export const root = 1;\n").expect("root source");
    std::fs::write(root.join("sub/package.json"), sub_manifest).expect("sub manifest");
    std::fs::write(
        root.join("sub/src/index.js"),
        "export { helper } from './helper.js';\nexport const value = 1;\n",
    )
    .expect("sub source");
    std::fs::write(
        root.join("sub/src/helper.js"),
        "export const helper = 2;\nexport const internal = 3;\n",
    )
    .expect("sub helper");
}

fn config(root: &Path, cache_dir: Option<PathBuf>) -> fallow_config::ResolvedConfig {
    let mut config = FallowConfig::default().resolve(
        root.to_path_buf(),
        OutputFormat::Human,
        4,
        cache_dir.is_none(),
        true,
        None,
    );
    if let Some(cache_dir) = cache_dir {
        config.cache_dir = cache_dir;
    }
    config
}

/// Return the unused files and unused exports below `sub/`, as
/// `path` or `path:name` with `/` separators.
fn sub_findings(root: &Path, config: &fallow_config::ResolvedConfig) -> Vec<String> {
    let results = fallow_core::analyze(config).expect("analysis should succeed");
    let relative = |path: &Path| {
        path.strip_prefix(root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/")
    };
    let mut findings: Vec<String> = results
        .unused_files
        .iter()
        .map(|file| relative(&file.file.path))
        .chain(results.unused_exports.iter().map(|export| {
            format!(
                "{}:{}",
                relative(&export.export.path),
                export.export.export_name
            )
        }))
        .filter(|finding| finding.starts_with("sub/"))
        .collect();
    findings.sort();
    findings
}

#[test]
fn nested_manifest_source_is_the_public_entry_of_an_exports_target() {
    let directory = tempfile::tempdir().expect("temporary project directory");
    let root = dunce::canonicalize(directory.path()).expect("canonical root");
    write_project(
        &root,
        r#"{ "source": "src/index.js", "main": "dist/x.mjs", "module": "dist/x.mjs" }"#,
    );

    assert_eq!(
        sub_findings(&root, &config(&root, None)),
        vec!["sub/src/helper.js:internal".to_string()],
        "only the name that `sub/src/index.js` does not export is unused"
    );
}

#[test]
fn nested_manifest_without_source_keeps_the_old_mapping() {
    let directory = tempfile::tempdir().expect("temporary project directory");
    let root = dunce::canonicalize(directory.path()).expect("canonical root");
    write_project(&root, r#"{ "main": "dist/x.mjs" }"#);

    let findings = sub_findings(&root, &config(&root, None));
    assert!(
        findings.contains(&"sub/src/index.js".to_string()),
        "with no `source` field the target maps to no file of `sub/`: {findings:?}"
    );
}

#[test]
fn warm_cache_sees_a_changed_nested_source_field() {
    let directory = tempfile::tempdir().expect("temporary project directory");
    let cache_dir = directory.path().join("cache");
    let root = directory.path().join("project");
    std::fs::create_dir_all(&root).expect("project directory");
    let root = dunce::canonicalize(root).expect("canonical root");
    write_project(&root, r#"{ "main": "dist/x.mjs" }"#);

    let cached = config(&root, Some(cache_dir.clone()));
    assert!(
        sub_findings(&root, &cached).contains(&"sub/src/index.js".to_string()),
        "before the `source` field appears, `sub/src/index.js` is unused"
    );
    assert!(
        cache_dir.join("graph-cache.bin").exists(),
        "the first run must persist the graph cache"
    );

    std::fs::write(
        root.join("sub/package.json"),
        r#"{ "source": "src/index.js", "main": "dist/x.mjs" }"#,
    )
    .expect("sub manifest");
    let cold = sub_findings(&root, &config(&root, None));
    let warm = sub_findings(&root, &cached);
    assert_eq!(
        cold,
        vec!["sub/src/helper.js:internal".to_string()],
        "a cold run reads the new `source` field"
    );
    assert_eq!(
        warm, cold,
        "a warm cache must give the same result as a cold run after the `source` field appears"
    );
}
