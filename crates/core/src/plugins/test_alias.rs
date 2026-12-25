//! Shared Vitest/Vite alias extraction.
//!
//! Vitest merges `test.alias` and `resolve.alias` across object and workspace configs,
//! so both plugins route aliases through this helper to keep the fixes aligned.

use std::path::Path;

use super::PluginResult;
use super::alias_replacement::{
    alias_target_is_source_file, credit_exact_package_alias, credit_package_alias,
    credit_unrouted_replacement, is_bare_package_specifier, split_exact_key,
};
use super::config_parser;

/// Apply one alias entry to the plugin result.
///
/// Path aliases feed `path_aliases`, source-file targets seed `test_alias_files`, and
/// bare-package aliases are credited as referenced dependencies. Bare-string
/// package-to-package aliases are special-cased so they credit both packages.
pub(super) fn process_test_alias(
    result: &mut PluginResult,
    find: &str,
    replacement: &str,
    replacement_is_bare_string_literal: bool,
    config_path: &Path,
    root: &Path,
) {
    let (key, _) = split_exact_key(find);
    let find_is_pkg = is_bare_package_specifier(key);

    if find_is_pkg && replacement_is_bare_string_literal && is_bare_package_specifier(replacement) {
        if !credit_package_alias(result, find, replacement, config_path, root) {
            result
                .referenced_dependencies
                .push(crate::resolve::extract_package_name(replacement));
        }
        result
            .referenced_dependencies
            .push(crate::resolve::extract_package_name(key));
        return;
    }

    let Some(normalized) = config_parser::normalize_alias_target(replacement, config_path, root)
        .or_else(|| config_parser::parent_relative_config_path(replacement, config_path, root))
    else {
        return;
    };

    if !credit_exact_package_alias(result, find, &normalized, config_path, root) {
        result
            .path_aliases
            .push((find.to_owned(), normalized.clone()));
        credit_unrouted_replacement(result, key, &normalized, config_path, root);
    }
    if alias_target_is_source_file(&normalized) {
        result
            .test_alias_files
            .push(config_parser::lexical_normalize(&root.join(&normalized)));
    }
    if find_is_pkg {
        result
            .referenced_dependencies
            .push(crate::resolve::extract_package_name(key));
    }

    tracing::debug!(find, target = %normalized, "test alias extracted");
}

/// Credit the packages that regex alias entries at `prop_path` name as their
/// replacement.
pub(super) fn credit_regex_alias_packages(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    prop_path: &[&str],
) {
    result
        .referenced_dependencies
        .extend(ast.regex_alias_packages(prop_path));
}

/// Extract and apply the Vitest test-block aliases shared by the Vitest and Vite plugins.
pub(super) fn apply_test_block_aliases(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
) {
    let config_path = ast.path;
    if !ast.source.contains("alias") {
        return;
    }
    for (find, replacement, is_bare) in ast.aliases_kinded(&["test", "alias"]) {
        process_test_alias(result, &find, &replacement, is_bare, config_path, root);
    }
    credit_regex_alias_packages(result, ast, &["test", "alias"]);
    if !ast.source.contains("projects") {
        return;
    }
    for (find, replacement, is_bare) in
        ast.array_nested_aliases_kinded(&["test", "projects"], &["test", "alias"])
    {
        process_test_alias(result, &find, &replacement, is_bare, config_path, root);
    }
    for (find, replacement, is_bare) in
        ast.array_nested_aliases_kinded(&["test", "projects"], &["resolve", "alias"])
    {
        process_test_alias(result, &find, &replacement, is_bare, config_path, root);
    }
}

/// Extract and apply aliases from a `vitest.workspace.{ts,js}` array file.
#[cfg(test)]
fn apply_workspace_array_aliases(
    result: &mut PluginResult,
    source: &str,
    config_path: &Path,
    root: &Path,
) {
    config_parser::ParsedConfigAst::with(source, config_path, |ast| {
        ast.query(|ast| {
            apply_workspace_aliases(result, ast, root);
        })
    });
}

pub(super) fn apply_workspace_aliases(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
) {
    let config_path = ast.path;
    if !ast.source.contains("alias") {
        return;
    }
    for alias_path in [["test", "alias"], ["resolve", "alias"]] {
        for (find, replacement, is_bare) in ast.default_export_array_aliases_kinded(&alias_path) {
            process_test_alias(result, &find, &replacement, is_bare, config_path, root);
        }
    }
}

/// Emit a debug line when a Vitest/Vite config is not statically reachable.
pub(super) fn debug_unreachable_config(ast: &config_parser::ParsedConfigAst<'_, '_>) {
    let config_path = ast.path;
    if !tracing::enabled!(tracing::Level::DEBUG) {
        return;
    }
    if ast.default_export_unreachable() {
        tracing::debug!(
            config = %config_path.display(),
            "test/resolve aliases not extracted: config default export is not a statically \
             reachable object or array (e.g. mergeConfig / imported base config)"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> std::path::PathBuf {
        std::path::PathBuf::from("/project/vitest.config.ts")
    }
    fn root() -> std::path::PathBuf {
        std::path::PathBuf::from("/project")
    }

    #[test]
    fn path_specifier_key_credits_every_replacement_export() {
        for find in ["./clock.js", "../src/clock", "/abs/clock.js"] {
            let mut result = PluginResult::default();
            process_test_alias(
                &mut result,
                find,
                "./test/stubs/clock.ts",
                false,
                &cfg(),
                &root(),
            );
            assert_eq!(
                result.entry_export_credits,
                vec![crate::plugins::UsedExportRule::new(
                    "test/stubs/clock.ts",
                    ["*"]
                )],
                "key `{find}` must credit the replacement exports"
            );
        }
    }

    #[test]
    fn bare_or_directory_alias_adds_no_entry_export_credit() {
        let mut result = PluginResult::default();
        process_test_alias(
            &mut result,
            "vscode",
            "./mock/vscode.ts",
            false,
            &cfg(),
            &root(),
        );
        process_test_alias(&mut result, "@", "src", false, &cfg(), &root());
        assert!(
            result.entry_export_credits.is_empty(),
            "the resolver routes these imports through the alias: {:?}",
            result.entry_export_credits
        );
    }

    #[test]
    fn installed_bare_key_credits_every_replacement_export() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        let pkg = root.join("node_modules/@scope/pkg");
        std::fs::create_dir_all(&pkg).expect("create package dir");
        std::fs::write(pkg.join("package.json"), r#"{ "name": "@scope/pkg" }"#)
            .expect("write manifest");
        let config_path = root.join("vitest.config.ts");

        let mut result = PluginResult::default();
        process_test_alias(
            &mut result,
            "@scope/pkg",
            "./mocks/pkg.ts",
            false,
            &config_path,
            root,
        );
        for find in ["@lib", "~/lib", "missing-pkg"] {
            process_test_alias(
                &mut result,
                find,
                "./src/lib/index.ts",
                false,
                &config_path,
                root,
            );
        }
        assert_eq!(
            result.entry_export_credits,
            vec![crate::plugins::UsedExportRule::new("mocks/pkg.ts", ["*"])],
            "only the installed package key credits the replacement exports"
        );
    }

    #[test]
    fn hoisted_bare_key_credits_replacement_of_nested_config() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        let pkg = root.join("node_modules/pkg");
        std::fs::create_dir_all(&pkg).expect("create package dir");
        std::fs::write(pkg.join("package.json"), r#"{ "name": "pkg" }"#).expect("write manifest");
        let config_path = root.join("packages/app/vitest.config.ts");

        let mut result = PluginResult::default();
        process_test_alias(
            &mut result,
            "pkg",
            "./mocks/pkg.ts",
            false,
            &config_path,
            root,
        );
        assert_eq!(
            result.entry_export_credits,
            vec![crate::plugins::UsedExportRule::new(
                "packages/app/mocks/pkg.ts",
                ["*"]
            )],
            "a package hoisted above the config directory is installed"
        );
    }

    #[test]
    fn package_to_package_credits_both_and_maps_the_import() {
        let mut result = PluginResult::default();
        process_test_alias(&mut result, "lodash-es", "lodash", true, &cfg(), &root());
        assert_eq!(
            result.path_aliases,
            [("lodash-es".to_string(), "npm:lodash".to_string())]
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"lodash".to_string())
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"lodash-es".to_string())
        );
    }

    #[test]
    fn path_builder_directory_alias_is_path_not_package_even_without_src_on_disk() {
        let mut result = PluginResult::default();
        process_test_alias(&mut result, "@", "src", false, &cfg(), &root());
        assert_eq!(
            result.path_aliases,
            vec![("@".to_string(), "src".to_string())],
            "path-expression directory alias must emit a path alias"
        );
    }

    #[test]
    fn bare_string_directory_alias_residual_is_package_to_package() {
        let mut result = PluginResult::default();
        process_test_alias(&mut result, "@", "src", true, &cfg(), &root());
        assert!(
            result.path_aliases.is_empty(),
            "bare-string `@`->`src` is treated as package-to-package (documented residual)"
        );
    }

    #[test]
    fn kinded_extractor_flags_string_literal_vs_path_expression() {
        let source = r#"
            import { resolve } from "node:path";
            export default {
                resolve: {
                    alias: {
                        "@": resolve(__dirname, "src"),
                        "lodash-es": "lodash",
                        "@rel": "./src/x",
                        "@url": new URL("./mock.ts", import.meta.url)
                    }
                }
            };
        "#;
        let aliases = config_parser::ParsedConfigAst::with(
            source,
            std::path::Path::new("/project/vitest.config.ts"),
            |ast| ast.aliases_kinded(&["resolve", "alias"]),
        );
        let is_bare = |key: &str| {
            aliases
                .iter()
                .find(|(f, _, _)| f == key)
                .map(|(_, _, b)| *b)
        };
        assert_eq!(
            is_bare("@"),
            Some(false),
            "path.resolve(...) is a path expr"
        );
        assert_eq!(
            is_bare("lodash-es"),
            Some(true),
            "bare string literal is package-to-package eligible"
        );
        assert_eq!(
            is_bare("@rel"),
            Some(false),
            "./-prefixed literal is a path"
        );
        assert_eq!(is_bare("@url"), Some(false), "new URL(...) is a path expr");
    }

    #[test]
    fn workspace_array_aliases_extracted_from_define_workspace() {
        let source = r#"
            import { defineWorkspace } from "vitest/config";
            export default defineWorkspace([
                { test: { alias: { vscode: "./test/mock/vscode.ts" } } },
                { resolve: { alias: { "@scope/pkg": "./__mocks__/pkg.ts" } } }
            ]);
        "#;
        let mut result = PluginResult::default();
        apply_workspace_array_aliases(
            &mut result,
            source,
            std::path::Path::new("/project/vitest.workspace.ts"),
            std::path::Path::new("/project"),
        );
        assert!(
            result
                .path_aliases
                .contains(&("vscode".to_string(), "test/mock/vscode.ts".to_string())),
            "workspace element test.alias should be extracted: {:?}",
            result.path_aliases
        );
        assert!(
            result
                .path_aliases
                .contains(&("@scope/pkg".to_string(), "__mocks__/pkg.ts".to_string())),
            "workspace element resolve.alias should be extracted: {:?}",
            result.path_aliases
        );
    }
}
