//! Next.js `turbopack.resolveAlias` targets.
//!
//! Turbopack replaces every import of an aliased module with the alias
//! target, also an import inside a dependency. The project can therefore have
//! no import of the target file, and the target must stay used.

use super::common::create_config;

fn write(path: &std::path::Path, contents: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create parent dir");
    }
    std::fs::write(path, contents).expect("write file");
}

fn relative_keys<'a>(
    paths: impl Iterator<Item = &'a std::path::Path>,
    root: &std::path::Path,
) -> Vec<String> {
    let mut keys: Vec<String> = paths
        .map(|path| {
            path.strip_prefix(root)
                .unwrap_or(path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    keys.sort();
    keys
}

/// Write a Next.js project whose `next.config.ts` holds `config` as its
/// exported object.
fn write_project(root: &std::path::Path, config: &str) {
    write_project_with(root, "next.config.ts", config);
}

fn write_project_with(root: &std::path::Path, config_name: &str, config: &str) {
    write(
        &root.join("package.json"),
        r#"{
            "name": "repro",
            "private": true,
            "dependencies": { "next": "16.0.0", "react": "19.0.0", "lodash": "4.0.0" }
        }"#,
    );
    write(
        &root.join(config_name),
        &format!("const nextConfig = {config};\n\nexport default nextConfig;\n"),
    );
    write(
        &root.join("app/page.tsx"),
        "export default function Page() {\n  return null;\n}\n",
    );
    write(
        &root.join("src/stubs/picocolors.ts"),
        "export const red = (text: string) => text;\nexport default { red };\n",
    );
    write(
        &root.join("src/stubs/mocha.ts"),
        "export const describe = () => undefined;\n",
    );
    write(
        &root.join("src/stubs/chalk.ts"),
        "export const bold = (text: string) => text;\n",
    );
    write(
        &root.join("src/stubs/mocha/index.ts"),
        "export const it = () => undefined;\n",
    );
    write(&root.join("src/unused.ts"), "export const unused = 1;\n");
}

fn analyze(root: &std::path::Path) -> fallow_core::results::AnalysisResults {
    let mut config = create_config(root.to_path_buf());
    config.include_entry_exports = true;
    crate::run(&config).expect("analysis should succeed")
}

fn unused_files(
    results: &fallow_core::results::AnalysisResults,
    root: &std::path::Path,
) -> Vec<String> {
    relative_keys(
        results.unused_files.iter().map(|f| f.file.path.as_path()),
        root,
    )
}

fn unused_export_files(
    results: &fallow_core::results::AnalysisResults,
    root: &std::path::Path,
) -> Vec<String> {
    let mut keys = relative_keys(
        results
            .unused_exports
            .iter()
            .map(|e| e.export.path.as_path()),
        root,
    );
    keys.dedup();
    keys
}

/// A string target, a conditional target and a package target of
/// `turbopack.resolveAlias`. The local targets are entry points with used
/// exports, and the package target is a used dependency.
#[test]
fn turbopack_resolve_alias_targets_are_used() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write_project(
        root,
        r#"{
  turbopack: {
    resolveAlias: {
      picocolors: "./src/stubs/picocolors.ts",
      mocha: { browser: "./src/stubs/mocha.ts" },
      underscore: "lodash",
      chalk: ["./src/stubs/missing.ts", "./src/stubs/chalk.ts"],
    },
  },
}"#,
    );

    let results = analyze(root);

    assert_eq!(
        unused_files(&results, root),
        vec!["src/stubs/mocha/index.ts", "src/unused.ts"]
    );
    assert!(
        unused_export_files(&results, root)
            .iter()
            .all(|path| !path.starts_with("src/stubs/")),
        "importers of the aliased modules consume every export of a target: {:?}",
        unused_export_files(&results, root)
    );
    let unused_dependencies: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|dep| dep.dep.package_name.as_str())
        .collect();
    assert!(
        !unused_dependencies.contains(&"lodash"),
        "Turbopack loads the package target: {unused_dependencies:?}"
    );
}

/// Next.js 13 to 15 read the same option from `experimental.turbo`.
#[test]
fn experimental_turbo_resolve_alias_targets_are_used() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write_project(
        root,
        r#"{
  experimental: {
    turbo: {
      resolveAlias: {
        picocolors: "./src/stubs/picocolors.ts",
        mocha: "./src/stubs/mocha.ts",
      },
    },
  },
}"#,
    );

    let results = analyze(root);

    assert_eq!(
        unused_files(&results, root),
        vec![
            "src/stubs/chalk.ts",
            "src/stubs/mocha/index.ts",
            "src/unused.ts"
        ]
    );
    assert!(
        unused_export_files(&results, root)
            .iter()
            .all(|path| !path.starts_with("src/stubs/")),
        "{:?}",
        unused_export_files(&results, root)
    );
}

/// Turbopack reads a leading `/` as relative to the project directory. A
/// target without an extension resolves to the first file that exists, so
/// `./src/stubs/mocha` names `mocha.ts` and leaves `mocha/index.ts` unused.
#[test]
fn root_relative_and_extensionless_targets_are_used() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write_project(
        root,
        r#"{
  turbopack: {
    resolveAlias: {
      picocolors: "/src/stubs/picocolors.ts",
      mocha: "./src/stubs/mocha",
    },
  },
}"#,
    );

    let results = analyze(root);

    assert_eq!(
        unused_files(&results, root),
        vec![
            "src/stubs/chalk.ts",
            "src/stubs/mocha/index.ts",
            "src/unused.ts"
        ]
    );
    assert!(
        unused_export_files(&results, root)
            .iter()
            .all(|path| !path.starts_with("src/stubs/")),
        "{:?}",
        unused_export_files(&results, root)
    );
}

/// Next.js also reads `next.config.mts`.
#[test]
fn next_config_mts_targets_are_used() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write_project_with(
        root,
        "next.config.mts",
        r#"{ turbopack: { resolveAlias: { picocolors: "./src/stubs/picocolors.ts" } } }"#,
    );

    let results = analyze(root);

    assert_eq!(
        unused_files(&results, root),
        vec![
            "src/stubs/chalk.ts",
            "src/stubs/mocha.ts",
            "src/stubs/mocha/index.ts",
            "src/unused.ts"
        ]
    );
}
