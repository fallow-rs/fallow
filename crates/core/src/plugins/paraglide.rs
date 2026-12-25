//! Paraglide JS plugin.
//!
//! Paraglide JS 2 reads its compiler options from `paraglide.config.{js,mjs,ts,cjs}`
//! inside the inlang project directory. The default directory is
//! `./project.inlang`. The `project` option of `paraglideVitePlugin` and the
//! `--project` flag of `paraglide-js compile` can name another directory. No
//! module imports the config file, so the plugin keeps it reachable.
//!
//! The inlang project settings (`<project>/settings.json`) load plugin
//! modules by path. A path into `node_modules` names an installed package.
//!
//! The Vite plugin reads the `project` option through
//! [`credit_project`], so a Vite config alone never counts as evidence
//! that the project runs Paraglide JS.

use std::path::Path;

use super::{Plugin, PluginResult, config_parser};

const ENABLERS: &[&str] = &[PACKAGE];

/// The config file names that Paraglide JS checks inside the project
/// directory (`CONFIG_FILE_NAMES` in
/// `dist/services/config/discover-config-file.js`).
const CONFIG_FILE_GLOB: &str = "paraglide.config.{js,mjs,ts,cjs}";

const CONFIG_PATTERNS: &[&str] = &[
    "**/*.inlang/paraglide.config.{js,mjs,ts,cjs}",
    "project.inlang/settings.json",
];
const ALWAYS_USED: &[&str] = &["**/*.inlang/paraglide.config.{js,mjs,ts,cjs}"];
const TOOLING_DEPENDENCIES: &[&str] = &[PACKAGE];
const PACKAGE: &str = "@inlang/paraglide-js";
const VITE_PLUGIN_EXPORT: &str = "paraglideVitePlugin";

pub struct ParaglidePlugin;

impl Plugin for ParaglidePlugin {
    fn name(&self) -> &'static str {
        "paraglide"
    }

    fn enablers(&self) -> &'static [&'static str] {
        ENABLERS
    }

    fn config_patterns(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn always_used(&self) -> &'static [&'static str] {
        ALWAYS_USED
    }

    fn tooling_dependencies(&self) -> &'static [&'static str] {
        TOOLING_DEPENDENCIES
    }

    fn resolve_config(
        &self,
        ast: &config_parser::ParsedConfigAst<'_, '_>,
        root: &Path,
    ) -> PluginResult {
        let config_path = ast.path;
        let source = ast.source;
        let mut result = PluginResult::default();

        if is_paraglide_config(config_path) {
            credit_package_imports(&mut result, ast);
            if let Some(project_dir) = config_path.parent() {
                credit_settings_modules(&mut result, root, project_dir);
            }
            return result;
        }

        if config_path
            .file_name()
            .is_some_and(|name| name == "settings.json")
        {
            result
                .referenced_dependencies
                .extend(settings_module_packages(source));
        }

        result
    }
}

/// Keep the config file of the project directory that a static `project`
/// option of `paraglideVitePlugin` names, and credit the packages that its
/// settings load. The Vite plugin calls this for each Vite config.
#[cfg(test)]
fn credit_vite_project(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
) {
    ast.query(|ast| credit_project(result, ast, root));
}

pub(super) fn credit_project(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
) {
    let Some(project_dir) = vite_project_dir(ast, root) else {
        return;
    };
    credit_settings_modules(result, root, &root.join(&project_dir));
    result.always_used_files.push(format!(
        "{}/{CONFIG_FILE_GLOB}",
        globset::escape(&project_dir)
    ));
}

fn is_paraglide_config(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            matches!(
                name,
                "paraglide.config.js"
                    | "paraglide.config.mjs"
                    | "paraglide.config.ts"
                    | "paraglide.config.cjs"
            )
        })
}

/// Credit the packages that `<project_dir>/settings.json` loads. Config
/// discovery cannot match `*.inlang/settings.json`, so the plugin reads the
/// file of each project directory that it knows.
fn credit_settings_modules(result: &mut PluginResult, root: &Path, project_dir: &Path) {
    if let Some(source) =
        crate::discover::project_read::read_project_file(root, &project_dir.join("settings.json"))
    {
        result
            .referenced_dependencies
            .extend(settings_module_packages(&source));
    }
}

/// The packages that the `modules` list of inlang settings loads from
/// `node_modules`, such as `./node_modules/@inlang/plugin-i18next/dist/index.js`.
/// A URL module names no installed package.
fn settings_module_packages(source: &str) -> Vec<String> {
    let Ok(settings) = serde_json::from_str::<serde_json::Value>(source) else {
        return Vec::new();
    };
    settings
        .get("modules")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .filter_map(node_modules_package)
        .collect()
}

/// The package name after the last `node_modules` path component of a module
/// path. Both `/` and `\\` separate components.
pub(super) fn node_modules_package(module: &str) -> Option<String> {
    if module.contains("://") {
        return None;
    }
    let components: Vec<&str> = module.split(['/', '\\']).collect();
    let index = components
        .iter()
        .rposition(|component| *component == "node_modules")?;
    let name = components.get(index + 1)?;
    let package = if name.starts_with('@') {
        format!("{name}/{}", components.get(index + 2)?)
    } else {
        (*name).to_string()
    };
    (!name.is_empty() && !name.starts_with('.') && !package.ends_with('/')).then_some(package)
}

/// Credit the packages that the config file imports, such as a shared
/// strategy helper. Paraglide JS loads the file at build time.
fn credit_package_imports(result: &mut PluginResult, ast: &config_parser::ParsedConfigAst<'_, '_>) {
    for specifier in ast.imports_and_requires() {
        if !specifier.starts_with('.') && !specifier.starts_with('/') && !specifier.is_empty() {
            result
                .referenced_dependencies
                .push(crate::resolve::extract_package_name(&specifier));
        }
    }
}

/// The root-relative project directory that a static `project` option of
/// `paraglideVitePlugin` names. Paraglide JS resolves the option against the
/// Vite root: the `root` option when the config sets it, otherwise the
/// directory of the config file.
fn vite_project_dir(ast: &config_parser::ParsedConfigAst<'_, '_>, root: &Path) -> Option<String> {
    let config_path = ast.path;
    let raw = ast.vite_plugin_option_path(PACKAGE, VITE_PLUGIN_EXPORT, &["project"])?;
    let base = super::vite::vite_root(ast, root).map_or_else(
        || config_path.to_path_buf(),
        |dir| root.join(dir).join("vite.config"),
    );
    let normalized = config_parser::normalize_config_path(&raw, &base, root)?;
    let trimmed = normalized.trim_end_matches('/');
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn resolve(source: &str) -> PluginResult {
        let root = Path::new("/project");
        let mut result = PluginResult::default();
        config_parser::ParsedConfigAst::with(source, &root.join("vite.config.ts"), |ast| {
            credit_vite_project(&mut result, ast, root);
        });
        result
    }

    #[test]
    fn static_vite_project_option_keeps_its_config_file_used() {
        let result = resolve(
            r#"
            import { defineConfig } from "vite";
            import { paraglideVitePlugin } from "@inlang/paraglide-js";
            export default defineConfig({
              plugins: [paraglideVitePlugin({ project: "./i18n/app", outdir: "./src/paraglide" })],
            });
            "#,
        );
        assert_eq!(
            result.always_used_files,
            vec!["i18n/app/paraglide.config.{js,mjs,ts,cjs}".to_string()]
        );
    }

    #[test]
    fn vite_root_option_is_the_base_of_the_project_path() {
        let result = resolve(
            r#"
            import * as paraglide from "@inlang/paraglide-js";
            export default {
              root: "web",
              plugins: [paraglide.paraglideVitePlugin({ project: "./i18n" })],
            };
            "#,
        );
        assert_eq!(
            result.always_used_files,
            vec!["web/i18n/paraglide.config.{js,mjs,ts,cjs}".to_string()]
        );
    }

    #[test]
    fn glob_characters_in_the_project_path_stay_literal() {
        let result = resolve(
            r#"
            import { paraglideVitePlugin } from "@inlang/paraglide-js";
            export default { plugins: [paraglideVitePlugin({ project: "./i18n/[ab]" })] };
            "#,
        );
        assert_eq!(
            result.always_used_files,
            vec!["i18n/[[]ab[]]/paraglide.config.{js,mjs,ts,cjs}".to_string()]
        );
    }

    #[test]
    fn unrelated_call_with_project_option_is_ignored() {
        let result = resolve(
            r#"
            import { paraglideWebpackPlugin } from "@inlang/paraglide-js";
            import other from "@inlang/paraglide-js";
            export default {
              plugins: [paraglideWebpackPlugin({ project: "./a" }), other({ project: "./b" })],
            };
            "#,
        );
        assert!(result.always_used_files.is_empty());
    }

    #[test]
    fn settings_modules_in_node_modules_are_credited() {
        let packages = settings_module_packages(
            r#"{
              "baseLocale": "en",
              "modules": [
                "./node_modules/@inlang/plugin-i18next/dist/index.js",
                "../node_modules/inlang-plugin-local/index.js",
                "https://cdn.jsdelivr.net/npm/@inlang/plugin-message-format@4/dist/index.js",
                "./plugins/custom.js",
                "./local_node_modules/foo/index.js",
                ".\\node_modules\\inlang-plugin-windows\\index.js"
              ]
            }"#,
        );
        assert_eq!(
            packages,
            vec![
                "@inlang/plugin-i18next".to_string(),
                "inlang-plugin-local".to_string(),
                "inlang-plugin-windows".to_string()
            ]
        );
    }

    #[test]
    fn config_file_package_imports_are_credited() {
        let root = Path::new("/project");
        let result = ParaglidePlugin.resolve_fixture(
            &root.join("project.inlang/paraglide.config.ts"),
            "import { strategy } from \"@acme/i18n-strategy/paraglide\";\n\
             import local from \"./local\";\n\
             export default { strategy, local };\n",
            root,
        );
        assert_eq!(
            result.referenced_dependencies,
            vec!["@acme/i18n-strategy".to_string()]
        );
    }
}
