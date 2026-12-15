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
    config.force_include_entry_exports();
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

/// Conditional `resolveAlias` objects and tsconfig `paths` targets keep both
/// branch targets used as entry points with used exports.
#[test]
fn conditional_expression_and_tsconfig_path_targets_are_used() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(
        &root.join("package.json"),
        r#"{
            "name": "repro",
            "private": true,
            "dependencies": { "next": "16.0.0", "react": "19.0.0" }
        }"#,
    );
    write(
        &root.join("tsconfig.json"),
        r#"{
            "compilerOptions": {
                "paths": {
                    "@/*": ["./src/*"]
                }
            }
        }"#,
    );
    write(
        &root.join("next.config.ts"),
        r#"const nextConfig = {
  turbopack: {
    resolveAlias: process.env.NODE_ENV === "production"
      ? {
          "@/mocks/handlers": "@/mocks/handlers.production",
          "cond-nested": { browser: "@/mocks/browser-shim" },
        }
      : {
          "@/mocks/dev-only": "@/mocks/handlers.dev",
        },
  },
};

export default nextConfig;
"#,
    );
    write(
        &root.join("src/app/page.tsx"),
        "import { handlers } from \"@/mocks/handlers\";\nexport default function Page() {\n  return handlers.length;\n}\n",
    );
    write(
        &root.join("src/mocks/handlers.ts"),
        "export const handlers = ['dev'];\n",
    );
    write(
        &root.join("src/mocks/handlers.production.ts"),
        "export const handlers = [];\nexport const extra = 1;\n",
    );
    write(
        &root.join("src/mocks/handlers.dev.ts"),
        "export const devHandlers = ['local'];\n",
    );
    write(
        &root.join("src/mocks/browser-shim.ts"),
        "export const shim = true;\n",
    );
    write(&root.join("src/unused.ts"), "export const unused = 1;\n");

    let results = analyze(root);

    assert_eq!(unused_files(&results, root), vec!["src/unused.ts"]);
    assert!(
        unused_export_files(&results, root)
            .iter()
            .all(|path| !path.starts_with("src/mocks/")),
        "tsconfig path alias targets must credit all exports: {:?}",
        unused_export_files(&results, root)
    );
    assert!(
        results.unresolved_imports.is_empty(),
        "unexpected unresolved imports: {:?}",
        results.unresolved_imports
    );
}

/// A wildcard alias selects only the stub that a project import matches, both
/// for an uninstalled alias prefix and for an installed dependency.
#[test]
fn wildcard_resolve_alias_credits_only_imported_stubs() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(
        &root.join("package.json"),
        r#"{
            "name": "repro",
            "private": true,
            "dependencies": { "next": "16.0.0", "react": "19.0.0", "installed-pkg": "1.0.0" }
        }"#,
    );
    write(
        &root.join("node_modules/installed-pkg/package.json"),
        r#"{ "name": "installed-pkg", "version": "1.0.0" }"#,
    );
    write(
        &root.join("node_modules/installed-pkg/sub.js"),
        "module.exports = { real: 1 };\n",
    );
    write(
        &root.join("next.config.ts"),
        r#"export default {
  turbopack: {
    resolveAlias: {
      "foo/*": "./src/stubs/*",
      "installed-pkg/*": "./src/pkg-stubs/*",
    },
  },
};
"#,
    );
    write(
        &root.join("app/page.tsx"),
        "import { bar } from \"foo/bar\";\nimport { sub } from \"installed-pkg/sub\";\nexport default function Page() {\n  return [bar, sub];\n}\n",
    );
    write(
        &root.join("src/stubs/bar.ts"),
        "export const bar = 1;\nexport const extra = 2;\n",
    );
    write(
        &root.join("src/stubs/other.ts"),
        "export const other = 3;\n",
    );
    write(
        &root.join("src/pkg-stubs/sub.ts"),
        "export const sub = 4;\nexport const pkgExtra = 5;\n",
    );
    write(
        &root.join("src/pkg-stubs/unselected.ts"),
        "export const unselected = 6;\n",
    );

    let results = analyze(root);

    assert_eq!(
        unused_files(&results, root),
        vec!["src/pkg-stubs/unselected.ts", "src/stubs/other.ts"]
    );
    assert!(
        unused_export_files(&results, root)
            .iter()
            .all(|path| path != "src/stubs/bar.ts" && path != "src/pkg-stubs/sub.ts"),
        "selected wildcard stubs must keep their exports used: {:?}",
        unused_export_files(&results, root)
    );
    assert!(
        results.unresolved_imports.is_empty(),
        "wildcard alias imports must resolve: {:?}",
        results.unresolved_imports
    );
}

/// A target outside the workspace package of `next.config.*` resolves against
/// the workspace prefix and gets the same entry and export credit.
#[test]
fn parent_relative_workspace_resolve_alias_target_is_used() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(
        &root.join("package.json"),
        r#"{
            "name": "monorepo",
            "private": true,
            "workspaces": ["apps/*"]
        }"#,
    );
    write(
        &root.join("apps/web/package.json"),
        r#"{
            "name": "web",
            "private": true,
            "dependencies": { "next": "16.0.0", "react": "19.0.0" }
        }"#,
    );
    write(
        &root.join("apps/web/next.config.ts"),
        r#"export default {
  turbopack: {
    resolveAlias: {
      picocolors: "../../shared/shim.ts",
      mocha: "../../shared/extensionless",
      "shared-stubs/*": "../../shared/stubs/*",
    },
  },
};
"#,
    );
    write(
        &root.join("apps/web/app/page.tsx"),
        "import { red } from \"picocolors\";\nimport { alpha } from \"shared-stubs/alpha\";\nexport default function Page() {\n  return [red('ok'), alpha];\n}\n",
    );
    write(
        &root.join("shared/shim.ts"),
        "export const red = (text: string) => text;\nexport const extra = 1;\n",
    );
    write(
        &root.join("shared/extensionless.ts"),
        "export const describe = () => undefined;\n",
    );
    write(
        &root.join("shared/stubs/alpha.ts"),
        "export const alpha = 1;\nexport const alphaExtra = 2;\n",
    );
    write(
        &root.join("shared/stubs/unselected.ts"),
        "export const unselected = 3;\n",
    );
    write(&root.join("shared/unused.ts"), "export const unused = 1;\n");

    let results = analyze(root);

    assert_eq!(
        unused_files(&results, root),
        vec!["shared/stubs/unselected.ts", "shared/unused.ts"]
    );
    assert!(
        unused_export_files(&results, root).iter().all(|path| {
            path != "shared/shim.ts"
                && path != "shared/extensionless.ts"
                && path != "shared/stubs/alpha.ts"
        }),
        "parent-relative targets must credit all exports: {:?}",
        unused_export_files(&results, root)
    );
    assert!(
        results.unresolved_imports.is_empty(),
        "parent-relative path alias must resolve imports in the workspace: {:?}",
        results.unresolved_imports
    );
}

/// A nested `next.config.ts` read by a root Next.js run scopes its wildcard
/// aliases to its own directory so sibling apps do not credit its stubs.
/// Exact tsconfig `paths` wildcard entries with fallbacks also resolve cleanly.
#[test]
fn nested_next_config_wildcard_aliases_stay_scoped_and_preserve_exact_tsconfig_wildcards() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(
        &root.join("package.json"),
        r#"{
            "name": "monorepo",
            "private": true,
            "dependencies": { "next": "16.0.0", "react": "19.0.0" }
        }"#,
    );
    write(
        &root.join("apps/web/tsconfig.json"),
        r#"{
            "compilerOptions": {
                "paths": {
                    "@/stubs/*": ["./src/missing/*", "./src/stubs/*"]
                }
            }
        }"#,
    );
    write(
        &root.join("apps/web/next.config.ts"),
        r#"export default {
  turbopack: {
    resolveAlias: {
      "foo/*": "@/stubs/*",
    },
  },
};
"#,
    );
    write(
        &root.join("apps/web/app/page.tsx"),
        "import { used } from \"foo/used\";\nexport default function Page() {\n  return used;\n}\n",
    );
    write(
        &root.join("apps/web/src/stubs/used.ts"),
        "export const used = 1;\n",
    );
    write(
        &root.join("apps/web/src/stubs/leaked.ts"),
        "export const leaked = 2;\n",
    );
    write(
        &root.join("apps/admin/app/page.tsx"),
        "import { leaked } from \"foo/leaked\";\nexport default function Admin() {\n  return leaked;\n}\n",
    );

    let mut config = create_config(root.to_path_buf());
    config.force_include_entry_exports();
    config.entry_patterns = vec!["apps/*/app/page.tsx".to_string()];
    let results = crate::run(&config).expect("analysis should succeed");

    assert_eq!(
        unused_files(&results, root),
        vec!["apps/web/src/stubs/leaked.ts"]
    );
}
