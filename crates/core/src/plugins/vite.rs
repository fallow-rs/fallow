//! Vite bundler plugin.
//!
//! Detects Vite projects and marks conventional entry points and config files.
//! Parses vite config to extract entry points, dependency references, and SSR externals.

use super::config_parser;
use super::{Plugin, PluginResult};

const CONFIG_EXPORTS: &[&str] = &["default"];

/// Vite ships the CSS integrations but not the implementation packages: naming
/// one under either of these keys makes the build fail until the project
/// installs it itself. The value-to-package rules are catalogue rows under the
/// `vite-css-implementation` surface.
const CSS_IMPLEMENTATION_SELECTOR_PATHS: &[&[&str]] =
    &[&["css", "transformer"], &["build", "cssMinify"]];

fn additional_data_entry_pattern(
    root: &std::path::Path,
    source: &fallow_extract::css::CssImportSource,
) -> Option<String> {
    let normalized = source.normalized.trim_start_matches("./");
    if normalized.is_empty()
        || normalized.starts_with('/')
        || is_additional_data_package_import(root, source, normalized)
    {
        return None;
    }
    // Sass resolves `@use "src/styles/tokens"` to `_tokens.scss`, `tokens.scss`
    // or a directory index. An entry pattern is a glob, so it must name the
    // file that Sass loads, not the specifier text.
    Some(local_style_candidate(root, normalized).unwrap_or_else(|| normalized.to_string()))
}

fn additional_data_package_name(
    root: &std::path::Path,
    source: &fallow_extract::css::CssImportSource,
) -> Option<String> {
    let normalized = source.normalized.trim_start_matches("./");
    is_additional_data_package_import(root, source, normalized)
        .then(|| crate::resolve::extract_package_name(normalized))
}

fn is_additional_data_package_import(
    root: &std::path::Path,
    source: &fallow_extract::css::CssImportSource,
    normalized: &str,
) -> bool {
    let raw = source.raw.strip_prefix("pkg:").unwrap_or(&source.raw);
    if raw.starts_with('.') || raw.starts_with('/') || raw.contains(':') {
        return false;
    }
    local_style_candidate(root, normalized).is_none()
}

/// The root-relative path of the local style file that a preprocessor loads
/// for `normalized`: the exact file, then `<name>.<ext>`, the `_<name>.<ext>`
/// partial, and the `<name>/_index.<ext>` and `<name>/index.<ext>` indexes.
fn local_style_candidate(root: &std::path::Path, normalized: &str) -> Option<String> {
    let path = std::path::Path::new(normalized);
    if root.join(path).is_file() {
        return Some(normalized.to_string());
    }

    let has_style_ext = path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        matches!(
            e.to_ascii_lowercase().as_str(),
            "css" | "scss" | "sass" | "less" | "stylus"
        )
    });
    if has_style_ext {
        return None;
    }

    let file_name = path.file_name().and_then(|name| name.to_str())?;
    let parent = normalized
        .rsplit_once('/')
        .map(|(parent, _)| parent)
        .filter(|parent| !parent.is_empty());
    let with_parent =
        |name: &str| parent.map_or_else(|| name.to_string(), |p| format!("{p}/{name}"));

    ["scss", "sass", "css", "less", "stylus"]
        .iter()
        .flat_map(|ext| {
            [
                with_parent(&format!("{file_name}.{ext}")),
                with_parent(&format!("_{file_name}.{ext}")),
                format!("{normalized}/_index.{ext}"),
                format!("{normalized}/index.{ext}"),
            ]
        })
        .find(|candidate| root.join(candidate).is_file())
}

/// Credit the CSS implementation package named under one of the CSS keys.
///
/// The first key that carries a catalogued value wins; Vite loads one
/// implementation, so a second credit would exempt a package it never requires.
fn add_css_implementation_dependency(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
) {
    for selector in CSS_IMPLEMENTATION_SELECTOR_PATHS {
        let Some(value) = ast.string(selector) else {
            continue;
        };
        if super::credit_config_value(
            super::config_value_credits::CreditSurface::ViteCssImplementation,
            &value,
            result,
        ) {
            break;
        }
    }
}

/// Credit the Sass settings file that `vite-plugin-vuetify` loads from
/// `styles.configFile`. No module imports that file, so it is an entry.
fn add_vuetify_config_file(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &std::path::Path,
) {
    let config_path = ast.path;
    let Some(raw) =
        ast.vite_plugin_option_path("vite-plugin-vuetify", "default", &["styles", "configFile"])
    else {
        return;
    };
    // The plugin resolves the file against the Vite root: the `root` option
    // when the config sets it, otherwise the config directory.
    let base = vite_root(ast, root).map_or_else(
        || config_path.to_path_buf(),
        |dir| root.join(dir).join("vite.config"),
    );
    if let Some(normalized) = config_parser::normalize_config_path(&raw, &base, root) {
        result.push_entry_pattern(normalized);
    }
}

/// The root-relative directory that the Vite `root` option names, if the
/// config sets it.
pub(super) fn vite_root(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &std::path::Path,
) -> Option<String> {
    let config_path = ast.path;
    let raw = ast.path(&["root"])?;
    let vite_root = config_parser::normalize_filesystem_config_path(&raw, config_path, root)?;
    Some(vite_root.trim_end_matches('/').to_string())
}

/// Vite entries that sit under its root directory.
const ROOT_ENTRY_PATTERNS: &[&str] = &[
    "src/main.{ts,tsx,js,jsx}",
    "src/index.{ts,tsx,js,jsx}",
    "index.html",
];

/// Re-base the default entries under the directory that the `root` option names.
///
/// Vite resolves `root` as a filesystem path and reads `index.html` from it.
/// The static entry patterns stay at the config directory, so this adds only
/// the entries under a root other than that directory.
fn add_root_entry_patterns(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &std::path::Path,
) {
    let config_path = ast.path;
    let Some(vite_root) = vite_root(ast, root) else {
        return;
    };
    let vite_root = vite_root.as_str();
    let config_dir = config_path
        .parent()
        .and_then(|dir| dir.strip_prefix(root).ok())
        .map(config_parser::path_to_config_string)
        .unwrap_or_default();
    if vite_root.is_empty() || vite_root == config_dir {
        return;
    }
    result.extend_entry_patterns(
        ROOT_ENTRY_PATTERNS
            .iter()
            .map(|pattern| format!("{vite_root}/{pattern}")),
    );
}

/// Vite config file names. A package with one build per target names each
/// config `vite.config.<target>.ts` and runs it with `vite build -c`.
const CONFIG_PATTERNS: &[&str] = &[
    "vite.config.{ts,js,mts,mjs}",
    "vite.config.{cts,cjs}",
    "vite.config.*.{ts,js,mts,mjs}",
    "vite.config.*.{cts,cjs}",
];

/// Vite config files in any directory. A workspace package can keep its own
/// config while only the root manifest lists `vite`. When no script of that
/// package calls `vite`, the workspace run does not activate this plugin. These
/// patterns make the nested config an entry point, so its local imports stay
/// reachable.
const ALWAYS_USED: &[&str] = &[
    "**/vite.config.{ts,js,mts,mjs}",
    "**/vite.config.{cts,cjs}",
    "**/vite.config.*.{ts,js,mts,mjs}",
    "**/vite.config.*.{cts,cjs}",
];

/// The dependency lists of a Vite config, as key paths below the config root.
const DEPENDENCY_LIST_KEYS: &[&[&str]] = &[
    &["optimizeDeps", "include"],
    &["optimizeDeps", "exclude"],
    &["ssr", "external"],
    &["ssr", "noExternal"],
];

/// Credit the packages in the `optimizeDeps` and `ssr` lists of a Vite config.
///
/// `prefix` is the key path of the Vite config object inside the file: empty
/// for `vite.config.*`, and `["vite"]` for the `vite` block of a `VitePress`
/// config. An `optimizeDeps` entry can name a nested dependency as
/// `'parent > child'`. Vite resolves `child` from `parent`, so the entry
/// credits `parent`.
pub(super) fn credit_dependency_lists(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    prefix: &[&str],
) {
    for keys in DEPENDENCY_LIST_KEYS {
        let path: Vec<&str> = prefix.iter().chain(keys.iter()).copied().collect();
        for spec in ast.string_array(&path) {
            let parent = spec.split('>').next().unwrap_or(&spec).trim();
            if !parent.is_empty() {
                result
                    .referenced_dependencies
                    .push(crate::resolve::extract_package_name(parent));
            }
        }
    }
}

/// The packages that turn on the Vite plugin. A Vite+ project can list only
/// `vite-plus`, which runs Vite and reads the same `vite.config.*`.
const ENABLERS: &[&str] = &["vite", "rolldown-vite", "vite-plus"];

pub struct VitePlugin;

impl Plugin for VitePlugin {
    fn name(&self) -> &'static str {
        "vite"
    }

    fn enablers(&self) -> &'static [&'static str] {
        ENABLERS
    }

    fn entry_patterns(&self) -> &'static [&'static str] {
        ROOT_ENTRY_PATTERNS
    }

    fn config_patterns(&self) -> &'static [&'static str] {
        CONFIG_PATTERNS
    }

    fn always_used(&self) -> &'static [&'static str] {
        ALWAYS_USED
    }

    fn tooling_dependencies(&self) -> &'static [&'static str] {
        &["vite", "@vitejs/plugin-react", "@vitejs/plugin-vue"]
    }

    fn virtual_module_prefixes(&self) -> &'static [&'static str] {
        &["virtual:"]
    }

    fn used_exports(&self) -> Vec<(&'static str, &'static [&'static str])> {
        vec![
            ("vite.config.{ts,js,mts,mjs}", CONFIG_EXPORTS),
            ("vite.config.{cts,cjs}", CONFIG_EXPORTS),
            ("vite.config.*.{ts,js,mts,mjs}", CONFIG_EXPORTS),
            ("vite.config.*.{cts,cjs}", CONFIG_EXPORTS),
        ]
    }

    fn resolve_package_json(
        &self,
        pkg: &fallow_config::PackageJson,
        root: &std::path::Path,
    ) -> PluginResult {
        let mut result = PluginResult::default();
        result.set_production_output_bundling(super::production_output::vite_package_bundling(
            pkg, root,
        ));
        result
    }

    fn resolve_config(
        &self,
        ast: &config_parser::ParsedConfigAst<'_, '_>,
        root: &std::path::Path,
    ) -> PluginResult {
        let config_path = ast.path;
        ast.query(|ast| resolve_vite(ast, root)).unwrap_or_else(|| {
            let mut result = PluginResult::default();
            result.set_config_production_output_bundling(
                config_path,
                root,
                super::ProductionOutputBundling::ExternalRuntime,
            );
            result
        })
    }
}

fn resolve_vite(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &std::path::Path,
) -> PluginResult {
    let config_path = ast.path;
    let mut result = PluginResult::default();

    let imports = ast.imports();
    for imp in &imports {
        let dep = crate::resolve::extract_package_name(imp);
        result.referenced_dependencies.push(dep);
    }
    super::unocss::credit_icon_collection(&mut result, ast);
    result
        .referenced_dependencies
        .extend(ast.vite_plugin_option_dependencies());

    result
        .referenced_dependencies
        .extend(super::react_compiler::dependencies(ast, &[&["plugins"]]));

    super::module_federation::apply_bundler_options(
        &mut result,
        ast,
        root,
        super::module_federation::FederationBase::default(),
        "vite",
    );

    add_resolve_aliases(&mut result, ast, &["resolve", "alias"], root);

    super::test_alias::credit_regex_alias_packages(&mut result, ast, &["resolve", "alias"]);
    super::test_alias::apply_test_block_aliases(&mut result, ast, root);

    add_root_entry_patterns(&mut result, ast, root);

    add_bundler_inputs(&mut result, ast, root, &[]);
    add_environment_bundler_inputs(&mut result, ast, root);

    let lib_entry = ast.string_or_array(&["build", "lib", "entry"]);
    // Vite resolves `lib.entry` against its root with `path.resolve`, so the
    // value is a path only and never names a package.
    result.extend_entry_paths(
        lib_entry
            .into_iter()
            .map(|entry| root_relative_input(entry, config_path, root)),
    );

    credit_dependency_lists(&mut result, ast, &[]);

    add_css_implementation_dependency(&mut result, ast);

    add_vuetify_config_file(&mut result, ast, root);

    super::paraglide::credit_project(&mut result, ast, root);

    for preprocessor in ["scss", "sass", "less", "stylus"] {
        let body =
            ast.string_or_array(&["css", "preprocessorOptions", preprocessor, "additionalData"]);
        let is_scss_like = matches!(preprocessor, "scss" | "sass");
        for blob in body {
            for spec in fallow_extract::css::extract_css_import_sources(&blob, is_scss_like) {
                if let Some(dep) = additional_data_package_name(root, &spec) {
                    result.referenced_dependencies.push(dep);
                }
                if let Some(pattern) = additional_data_entry_pattern(root, &spec) {
                    result.push_entry_pattern(pattern);
                }
            }
        }
    }

    result.set_config_production_output_bundling(
        config_path,
        root,
        super::production_output::vite_config_bundling(ast, root),
    );

    result
}

/// Read the alias entries at `alias_path`, such as `resolve.alias`.
pub(super) fn add_resolve_aliases(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    alias_path: &[&str],
    root: &std::path::Path,
) {
    let config_path = ast.path;
    for (find, raw, is_bare) in ast.aliases_kinded(alias_path) {
        if is_bare
            && super::alias_replacement::credit_package_alias(
                result,
                &find,
                &raw,
                config_path,
                root,
            )
        {
            continue;
        }
        let replacement = config_parser::path_from_config_string(&raw);
        let replacement_str = config_parser::path_to_config_string(&replacement);
        let Some(normalized) =
            config_parser::normalize_alias_target(&replacement, config_path, root).or_else(|| {
                config_parser::parent_relative_config_path(&replacement_str, config_path, root)
            })
        else {
            continue;
        };
        super::alias_replacement::push_path_alias(result, &find, normalized, config_path, root);
    }
}

/// A Vite input value as a project-root-relative path.
///
/// Vite reads an input relative to the directory of its config. A root run
/// also reads a config in a workspace package, so `src/main.ts` names
/// `<package>/src/main.ts` and not `<root>/src/main.ts`.
fn root_relative_input(
    value: String,
    config_path: &std::path::Path,
    root: &std::path::Path,
) -> String {
    config_parser::normalize_config_path(&value, config_path, root).unwrap_or(value)
}

/// Register a Vite bundler `input` value as an entry path, and credit
/// the package that an ambiguous bare value names.
///
/// This applies the rules of `extend_entry_patterns_and_dependencies`, with
/// the config directory as the base of each value.
fn extend_config_relative_input(
    result: &mut PluginResult,
    values: Vec<String>,
    config_path: &std::path::Path,
    root: &std::path::Path,
) {
    let config_dir = config_path.parent().unwrap_or(root);
    for value in values {
        if let Some(request) = super::module_request(&value)
            && !super::names_project_file(config_dir, request)
        {
            result
                .referenced_dependencies
                .push(crate::resolve::extract_package_name(request));
        }
        result.push_entry_path(root_relative_input(value, config_path, root));
    }
}

/// The names of the bundler options object inside a Vite `build` block.
///
/// Vite 8 bundles with Rolldown and names the object `rolldownOptions`. It
/// still reads `rollupOptions`, the name of Vite 7 and earlier, as an alias.
pub(super) const BUNDLER_OPTIONS_KEYS: &[&str] = &["rollupOptions", "rolldownOptions"];

/// Register the bundler `input` entries of the `build` block under `prefix`.
fn add_bundler_inputs(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &std::path::Path,
    prefix: &[&str],
) {
    let config_path = ast.path;
    for options_key in BUNDLER_OPTIONS_KEYS {
        let mut path = prefix.to_vec();
        path.extend(["build", options_key, "input"]);
        let input = ast.string_or_array(&path);
        extend_config_relative_input(result, input, config_path, root);
    }
}

/// Register the bundler `input` entries of each Vite environment.
///
/// Vite 6 and later read the build options of each environment from
/// `environments.<name>.build`, in addition to the top-level `build`.
fn add_environment_bundler_inputs(
    result: &mut PluginResult,
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &std::path::Path,
) {
    for name in ast.object_keys(&["environments"]) {
        add_bundler_inputs(result, ast, root, &["environments", &name]);
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn vite_plus_dependency_enables_the_vite_plugin() {
        let root = Path::new("/project");
        for dep in ["vite", "rolldown-vite", "vite-plus"] {
            assert!(
                VitePlugin.is_enabled_with_deps(&[dep.to_string()], root),
                "{dep} must enable the Vite plugin"
            );
        }
        assert!(!VitePlugin.is_enabled_with_deps(&["vitest".to_string()], root));
    }

    #[test]
    fn resolve_config_ssr_external() {
        let source = r#"
            export default {
                ssr: {
                    external: ["lodash", "express"],
                    noExternal: ["my-ui-lib"]
                }
            };
        "#;
        let plugin = VitePlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("vite.config.ts"),
            source,
            std::path::Path::new("/project"),
        );
        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"lodash".to_string()));
        assert!(deps.contains(&"express".to_string()));
        assert!(deps.contains(&"my-ui-lib".to_string()));
    }

    #[test]
    fn resolve_config_optimize_deps_exclude() {
        let source = r#"
            export default {
                optimizeDeps: {
                    include: ["react"],
                    exclude: ["@my/heavy-dep"]
                }
            };
        "#;
        let plugin = VitePlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("vite.config.ts"),
            source,
            std::path::Path::new("/project"),
        );
        let deps = &result.referenced_dependencies;
        assert!(deps.contains(&"react".to_string()));
        assert!(deps.contains(&"@my/heavy-dep".to_string()));
    }

    #[test]
    fn resolve_config_credits_the_parent_of_a_nested_optimize_deps_entry() {
        let deps = resolve_vite_deps(
            r"
            export default {
                optimizeDeps: {
                    include: ['mermaid > @braintree/sanitize-url', '@scope/ui > dayjs'],
                },
            };
            ",
        );
        assert!(deps.contains(&"mermaid".to_string()), "{deps:?}");
        assert!(deps.contains(&"@scope/ui".to_string()), "{deps:?}");
        assert!(
            !deps.iter().any(|dep| dep.contains('>') || dep == "dayjs"),
            "{deps:?}"
        );
    }

    fn resolve_vite_deps(source: &str) -> Vec<String> {
        VitePlugin
            .resolve_fixture(Path::new("vite.config.ts"), source, Path::new("/project"))
            .referenced_dependencies
    }

    #[test]
    fn resolve_config_credits_react_swc_plugin_tuple_heads() {
        let deps = resolve_vite_deps(
            r#"
            import { defineConfig } from "vite";
            import react from "@vitejs/plugin-react-swc";

            export default defineConfig(({ mode }) => {
                return {
                    plugins: [
                        react({
                            plugins: [
                                ["@lingui/swc-plugin", {}],
                                ["@acme/swc-plugin/wasm", {}],
                                ["./local-plugin.wasm", {}],
                                "plain-string-entry",
                            ],
                        }),
                    ],
                };
            });
        "#,
        );
        assert!(deps.contains(&"@lingui/swc-plugin".to_string()), "{deps:?}");
        assert!(deps.contains(&"@acme/swc-plugin".to_string()), "{deps:?}");
        assert!(
            !deps.iter().any(|dep| dep.contains("local-plugin")),
            "a relative SWC plugin path is not a package: {deps:?}"
        );
        assert!(
            !deps.contains(&"plain-string-entry".to_string()),
            "SWC reads only [name, options] tuples: {deps:?}"
        );
    }

    #[test]
    fn resolve_config_credits_wyw_babel_options_inside_a_wrapper_call() {
        let deps = resolve_vite_deps(
            r#"
            import { defineConfig } from "vite";
            import wyw from "@wyw-in-js/vite";
            import { wrap } from "./wrap";

            export default defineConfig({
                plugins: [
                    wrap(
                        wyw({
                            babelOptions: {
                                presets: ["@babel/preset-typescript"],
                                plugins: ["@babel/plugin-transform-export-namespace-from"],
                            },
                        }),
                    ),
                ],
            });
        "#,
        );
        assert!(
            deps.contains(&"@babel/preset-typescript".to_string()),
            "{deps:?}"
        );
        assert!(
            deps.contains(&"@babel/plugin-transform-export-namespace-from".to_string()),
            "{deps:?}"
        );
    }

    #[test]
    fn resolve_config_ignores_plugin_options_of_an_unknown_plugin() {
        let deps = resolve_vite_deps(
            r#"
            import { defineConfig } from "vite";
            import other from "vite-plugin-other";

            export default defineConfig({
                plugins: [
                    other({
                        plugins: [["swc-plugin-not-read", {}]],
                        babelOptions: { presets: ["babel-preset-not-read"] },
                    }),
                ],
            });
        "#,
        );
        assert!(
            !deps.contains(&"swc-plugin-not-read".to_string()),
            "{deps:?}"
        );
        assert!(
            !deps.contains(&"babel-preset-not-read".to_string()),
            "{deps:?}"
        );
    }

    #[test]
    fn resolve_config_credits_react_babel_plugin_dependencies() {
        let source = r#"
            import { defineConfig } from "vite";
            import react from "@vitejs/plugin-react";

            export default defineConfig({
                plugins: [
                    react({
                        babel: {
                            plugins: [["module:@preact/signals-react-transform", {}]],
                            presets: ["@babel/preset-react"],
                        },
                    }),
                ],
            });
        "#;
        let plugin = VitePlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("vite.config.ts"),
            source,
            std::path::Path::new("/project"),
        );
        let deps = &result.referenced_dependencies;
        assert!(
            deps.contains(&"@preact/signals-react-transform".to_string()),
            "React Babel plugin dependency should be credited: {deps:?}"
        );
        assert!(
            deps.contains(&"@babel/preset-react".to_string()),
            "React Babel preset dependency should be credited: {deps:?}"
        );
    }

    #[test]
    fn resolve_config_extracts_aliases() {
        let source = r#"
            import { defineConfig } from 'vite';
            import { fileURLToPath, URL } from 'node:url';

            export default defineConfig({
                resolve: {
                    alias: {
                        "@": fileURLToPath(new URL("./src", import.meta.url))
                    }
                }
            });
        "#;
        let plugin = VitePlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("/project/vite.config.ts"),
            source,
            std::path::Path::new("/project"),
        );

        assert_eq!(
            result.path_aliases,
            vec![("@".to_string(), "src".to_string())]
        );
    }

    #[test]
    fn package_aliases_credit_the_replacement_and_provide_the_original() {
        let result = VitePlugin.resolve_fixture(
            std::path::Path::new("/project/vite.config.ts"),
            r#"export default {
                resolve: { alias: { react: "preact/compat", "@": "./src" } },
            };"#,
            std::path::Path::new("/project"),
        );
        assert_eq!(result.referenced_dependencies, ["preact"]);
        assert_eq!(
            result.path_aliases,
            [
                ("react".to_string(), "npm:preact/compat".to_string()),
                ("@".to_string(), "src".to_string()),
            ]
        );
        assert_eq!(result.provided_dependencies.len(), 1);
    }

    #[test]
    fn resolve_config_reads_alias_shapes_behind_functions_and_calls() {
        for source in [
            r#"export default defineConfig(() => {
                const base = { resolve: { alias: { "@": "/src" } } };
                return mergeConfig(base, {});
            });"#,
            r#"function config() { return { resolve: { alias: { "@": "/src" } } }; }
               export default defineConfig(config);"#,
            r#"export default defineConfig({
                resolve: { alias: { "@": path.join(process.cwd(), "src") } },
            });"#,
            r#"export default defineConfig({
                resolve: { alias: { "@": __dirname + "/src" } },
            });"#,
        ] {
            let result = VitePlugin.resolve_fixture(
                std::path::Path::new("/project/vite.config.ts"),
                source,
                std::path::Path::new("/project"),
            );
            assert_eq!(
                result.path_aliases,
                [("@".to_string(), "src".to_string())],
                "{source}"
            );
        }
        let regex = VitePlugin.resolve_fixture(
            std::path::Path::new("/project/vite.config.ts"),
            r#"export default defineConfig({ resolve: { alias: [
                { find: /^~\//, replacement: path.resolve(__dirname, "src") + "/" },
            ] } });"#,
            std::path::Path::new("/project"),
        );
        assert_eq!(regex.path_aliases, [("~/".to_string(), "src".to_string())]);
    }

    #[test]
    fn resolve_config_credits_replacement_exports_of_unrouted_alias_keys() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        let pkg = root.join("node_modules/pkg");
        std::fs::create_dir_all(&pkg).expect("create package dir");
        std::fs::write(pkg.join("package.json"), r#"{ "name": "pkg" }"#).expect("write manifest");
        let source = r#"
            export default {
                resolve: {
                    alias: {
                        "./clock.js": "/src/stubs/clock.ts",
                        pkg: "/src/stubs/pkg.ts",
                        "@lib": "/src/lib/index.ts",
                        "@": "/src"
                    }
                }
            };
        "#;
        let result = VitePlugin.resolve_fixture(&root.join("vite.config.prod.ts"), source, root);

        assert_eq!(
            result.entry_export_credits,
            vec![
                crate::plugins::UsedExportRule::new("src/stubs/clock.ts", ["*"]),
                crate::plugins::UsedExportRule::new("src/stubs/pkg.ts", ["*"]),
            ]
        );
    }

    #[test]
    fn resolve_config_reads_alias_replacement_through_local_path_helper() {
        let source = r"
            import { defineConfig } from 'vite';
            import { fileURLToPath, URL } from 'node:url';
            import path from 'node:path';

            const here = (p: string) => fileURLToPath(new URL(p, import.meta.url));
            function fromRoot(p) { return path.resolve(__dirname, p); }

            export default defineConfig({
                resolve: {
                    alias: [
                        { find: 'local-a', replacement: here('src/a.ts') },
                        { find: 'local-b', replacement: fromRoot('lib/b.ts') },
                    ]
                }
            });
        ";
        let plugin = VitePlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("/project/vite.config.ts"),
            source,
            std::path::Path::new("/project"),
        );

        assert_eq!(
            result.path_aliases,
            vec![
                ("local-a".to_string(), "src/a.ts".to_string()),
                ("local-b".to_string(), "lib/b.ts".to_string()),
            ]
        );
    }

    #[test]
    fn resolve_config_reads_alias_with_regex_find() {
        let source = r"
            import { fileURLToPath, URL } from 'node:url';
            const p = (rel: string) => fileURLToPath(new URL(rel, import.meta.url));
            export default {
                resolve: {
                    alias: [
                        { find: /^node:module$/, replacement: p('./src/shim.ts') },
                        { find: /^@\/(.*)$/, replacement: p('./src/$1') },
                        { find: /^#\//, replacement: '/src/lib/' },
                        { find: /^%\//, replacement: '/src/lib' },
                        { find: /^~lib\/(.+)$/u, replacement: '/lib/$1' },
                        { find: /\.svg$/, replacement: './src/svg.ts' },
                        { find: /^Pkg$/i, replacement: './src/pkg.ts' },
                        { find: /^@app\/(.*)$/, replacement: './src/app.ts' },
                        { find: /^@x\/(.*)$/, replacement: './src/$1/index.ts' },
                        {
                            find: /^regex\/(.*)/,
                            replacement: `${path.resolve(import.meta.dirname, 'dir')}/$1`,
                        },
                        { find: /^=replace\/(.*)/, replacement: `${dirname}/$1` },
                    ]
                }
            };
        ";
        let result = VitePlugin.resolve_fixture(
            std::path::Path::new("/project/vite.config.ts"),
            source,
            std::path::Path::new("/project"),
        );

        assert_eq!(
            result.path_aliases,
            vec![
                ("node:module$".to_string(), "src/shim.ts".to_string()),
                ("@".to_string(), "src".to_string()),
                ("#/".to_string(), "src/lib".to_string()),
                ("~lib".to_string(), "lib".to_string()),
                ("regex".to_string(), "dir".to_string()),
            ]
        );
    }

    /// Vite applies `/^@scope\/ui$/` to `@scope/ui` and loads
    /// `@scope/ui/styles.css` from the package.
    #[test]
    fn exact_regex_alias_of_a_declared_package_captures_no_subpath() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        std::fs::write(
            root.join("package.json"),
            r#"{ "dependencies": { "@scope/ui": "1.0.0", "react": "1.0.0" } }"#,
        )
        .expect("write manifest");
        std::fs::create_dir_all(root.join("src/ui")).expect("create dir");
        std::fs::write(root.join("src/ui/index.ts"), "export {};").expect("write file");
        let result = VitePlugin.resolve_fixture(
            &root.join("vite.config.ts"),
            r"export default { resolve: { alias: [
                { find: /^@scope\/ui$/, replacement: path.resolve(__dirname, 'src/ui') },
                { find: /^react$/, replacement: 'preact/compat' },
                { find: /^virtual$/, replacement: path.resolve(__dirname, 'src/virtual.ts') },
            ] } };",
            root,
        );
        assert_eq!(
            result.path_aliases,
            [
                ("react$".to_string(), "npm:preact/compat".to_string()),
                ("virtual$".to_string(), "src/virtual.ts".to_string()),
            ]
        );
        assert_eq!(result.entry_patterns, vec!["src/ui/index.ts"]);
        assert_eq!(
            result.entry_export_credits,
            [crate::plugins::UsedExportRule::new(
                "src/ui/index.ts",
                ["*"]
            )]
        );
        let provides = |specifier: &str| {
            result
                .provided_dependencies
                .iter()
                .any(|rule| rule.covers_specifier(specifier))
        };
        assert!(provides("@scope/ui") && provides("react"));
        assert!(!provides("@scope/ui/styles.css") && !provides("react/jsx-runtime"));
    }

    #[test]
    fn resolve_config_reads_regex_find_through_spread_and_test_projects() {
        let source = r#"
            const shared = [{ find: /^virtual-a$/, replacement: './src/a.ts' }];
            export default {
                resolve: { alias: [...shared] },
                test: {
                    projects: [
                        {
                            test: { name: "unit" },
                            resolve: { alias: [{ find: /^virtual-b$/, replacement: './mock/b.ts' }] },
                        },
                    ],
                },
            };
        "#;
        let result = VitePlugin.resolve_fixture(
            std::path::Path::new("/project/vite.config.ts"),
            source,
            std::path::Path::new("/project"),
        );

        for pair in [("virtual-a$", "src/a.ts"), ("virtual-b$", "mock/b.ts")] {
            assert!(
                result
                    .path_aliases
                    .contains(&(pair.0.to_string(), pair.1.to_string())),
                "{pair:?} missing: {:?}",
                result.path_aliases
            );
        }
    }

    #[test]
    fn resolve_config_skips_alias_helper_with_two_parameters_or_a_condition() {
        let source = r"
            const two = (base, p) => path.resolve(base, p);
            const pick = (p) => (process.env.X ? p : './other');
            export default {
                resolve: {
                    alias: {
                        'two-a': two(__dirname, 'src/a.ts'),
                        'pick-b': pick('./src/b.ts'),
                    }
                }
            };
        ";
        let plugin = VitePlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("/project/vite.config.ts"),
            source,
            std::path::Path::new("/project"),
        );

        assert!(result.path_aliases.is_empty(), "{:?}", result.path_aliases);
    }

    /// Issue #2806: Vite reads a leading `/` as relative to the project root.
    #[test]
    fn resolve_config_reads_a_leading_slash_alias_as_root_relative() {
        let source = r#"
            export default {
                resolve: { alias: { "@": "/src" } },
            };
        "#;
        let plugin = VitePlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("/project/vite.config.ts"),
            source,
            std::path::Path::new("/project"),
        );

        assert_eq!(
            result.path_aliases,
            vec![("@".to_string(), "src".to_string())]
        );
    }

    #[test]
    fn resolve_config_extracts_embedded_test_alias_and_project_resolve_alias() {
        let source = r#"
            import { defineConfig } from 'vite';
            export default defineConfig({
                resolve: { alias: { "@": "./src" } },
                test: {
                    alias: { vscode: "./test/mock/vscode.ts" },
                    projects: [
                        { test: { name: "browser" }, resolve: { alias: { "test-alias-from-vite": "./mock/to.ts" } } }
                    ]
                }
            });
        "#;
        let plugin = VitePlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("/project/vite.config.ts"),
            source,
            std::path::Path::new("/project"),
        );
        assert!(
            result
                .path_aliases
                .contains(&("vscode".to_string(), "test/mock/vscode.ts".to_string())),
            "test.alias in vite.config must be extracted: {:?}",
            result.path_aliases
        );
        assert!(
            result
                .path_aliases
                .contains(&("test-alias-from-vite".to_string(), "mock/to.ts".to_string())),
            "test.projects[*].resolve.alias in vite.config must be extracted: {:?}",
            result.path_aliases
        );
        assert!(
            result
                .path_aliases
                .contains(&("@".to_string(), "src".to_string())),
            "top-level resolve.alias unchanged: {:?}",
            result.path_aliases
        );
    }

    #[test]
    fn resolve_config_additional_data_marks_package_imports_as_referenced_dependencies() {
        let tmp = tempfile::tempdir().expect("create temp dir");
        let source = r#"
            import { defineConfig } from 'vite';

            export default defineConfig({
                css: {
                    preprocessorOptions: {
                        scss: { additionalData: `@use "bootstrap/scss/functions"; @use "bulma";` },
                    },
                },
            });
        "#;
        let plugin = VitePlugin;
        let result = plugin.resolve_fixture(&tmp.path().join("vite.config.ts"), source, tmp.path());

        assert!(
            result
                .referenced_dependencies
                .contains(&"bootstrap".to_string()),
            "additionalData package imports should credit the package dependency"
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"bulma".to_string()),
            "bare additionalData package imports should credit the package dependency"
        );
        assert!(
            !result
                .entry_patterns
                .iter()
                .any(|rule| rule.pattern == "bootstrap/scss/functions"),
            "package imports should not be seeded as project entry globs"
        );
        assert!(
            !result
                .entry_patterns
                .iter()
                .any(|rule| rule.pattern == "bulma"),
            "bare package imports should not be seeded as project entry globs"
        );
    }

    #[test]
    fn resolve_config_additional_data_reads_package_prefixes() {
        let tmp = tempfile::tempdir().expect("create temp dir");
        let result = VitePlugin.resolve_fixture(
            &tmp.path().join("vite.config.ts"),
            r#"export default { css: { preprocessorOptions: { scss: {
                additionalData: `@use "pkg:bootstrap/scss/functions"; @import "~@scope/ui/theme";`,
            } } } };"#,
            tmp.path(),
        );
        for package in ["bootstrap", "@scope/ui"] {
            assert!(
                result
                    .referenced_dependencies
                    .iter()
                    .any(|name| name == package),
                "{package} missing: {:?}",
                result.referenced_dependencies
            );
        }
        assert!(result.entry_patterns.is_empty());
    }

    #[test]
    fn resolve_config_reads_rollup_input_of_each_environment() {
        let source = r#"
            import path from "path";
            import { defineConfig } from "vite";

            export default defineConfig({
                environments: {
                    client: {
                        build: {
                            rollupOptions: {
                                input: {
                                    index: path.resolve(__dirname, "index.html"),
                                    second: path.resolve(__dirname, "second.html"),
                                },
                            },
                        },
                    },
                    sw: {
                        consumer: "client",
                        build: { rollupOptions: { input: "src/sw-main.ts" } },
                    },
                },
            });
        "#;
        let result = VitePlugin.resolve_fixture(
            Path::new("/project/vite.config.ts"),
            source,
            Path::new("/project"),
        );
        let patterns: Vec<&str> = result
            .entry_patterns
            .iter()
            .map(|rule| rule.pattern.as_str())
            .collect();
        for expected in ["index.html", "second.html", "src/sw-main.ts"] {
            assert!(
                patterns.contains(&expected),
                "environment input {expected} should be an entry: {patterns:?}"
            );
        }
    }

    #[test]
    fn resolve_config_reads_rollup_input_relative_to_a_package_config() {
        let source = r#"
            import path from "path";
            import { defineConfig } from "vite";

            export default defineConfig({
                build: {
                    lib: { entry: "src/lib.ts" },
                    rollupOptions: { input: { third: "src/third.ts", page: "index.html" } },
                },
                environments: {
                    sw: {
                        build: {
                            rollupOptions: {
                                input: { second: path.resolve(__dirname, "src/second.ts") },
                            },
                        },
                    },
                },
            });
        "#;
        let result = VitePlugin.resolve_fixture(
            Path::new("/project/packages/app/vite.config.ts"),
            source,
            Path::new("/project"),
        );
        let patterns: Vec<&str> = result
            .entry_patterns
            .iter()
            .map(|rule| rule.pattern.as_str())
            .collect();
        for expected in [
            "packages/app/src/second.ts",
            "packages/app/src/third.ts",
            "packages/app/index.html",
            "packages/app/src/lib.ts",
        ] {
            assert!(
                patterns.contains(&expected),
                "input {expected} should be an entry below the package: {patterns:?}"
            );
        }
        assert!(
            !patterns.contains(&"src/third.ts"),
            "an input must not resolve from the project root: {patterns:?}"
        );
    }

    #[test]
    fn resolve_config_rollup_input_evaluates_path_helpers() {
        let source = r#"
            import { resolve, join } from "node:path";
            import path from "node:path";
            import { defineConfig } from "vite";

            export default defineConfig({
                build: {
                    rollupOptions: {
                        input: {
                            app: resolve(__dirname, "src/app.ts"),
                            modal: path.resolve(__dirname, "src/modal.ts"),
                            tabs: join(__dirname, "src/tabs.ts"),
                            timetable: resolve(import.meta.dirname, "src/timetable.ts"),
                            styles: resolve(__dirname, "src/index.css"),
                        },
                    },
                },
            });
        "#;
        let plugin = VitePlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("/project/vite.config.ts"),
            source,
            std::path::Path::new("/project"),
        );
        let patterns: Vec<&str> = result
            .entry_patterns
            .iter()
            .map(|rule| rule.pattern.as_str())
            .collect();
        for expected in [
            "src/app.ts",
            "src/modal.ts",
            "src/tabs.ts",
            "src/timetable.ts",
            "src/index.css",
        ] {
            assert!(
                patterns.contains(&expected),
                "rollupOptions.input path-helper entry {expected} should be extracted: {patterns:?}"
            );
        }
    }

    #[test]
    fn resolve_config_lib_entry_evaluates_path_helper() {
        let source = r#"
            import { resolve } from "node:path";
            import { defineConfig } from "vite";

            export default defineConfig({
                build: {
                    lib: {
                        entry: resolve(__dirname, "src/index.ts"),
                    },
                },
            });
        "#;
        let plugin = VitePlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("/project/vite.config.ts"),
            source,
            std::path::Path::new("/project"),
        );
        assert!(
            result
                .entry_patterns
                .iter()
                .any(|rule| rule.pattern == "src/index.ts"),
            "build.lib.entry path-helper call should be extracted: {:?}",
            result.entry_patterns
        );
    }

    fn entry_pattern_strings(result: &PluginResult) -> Vec<&str> {
        result
            .entry_patterns
            .iter()
            .map(|rule| rule.pattern.as_str())
            .collect()
    }

    #[test]
    fn resolve_config_evaluates_a_local_path_helper_call() {
        let source = r"
            import { fileURLToPath } from 'node:url';
            import { resolve } from 'node:path';

            const fromHere = (rel: string) => fileURLToPath(new URL(rel, import.meta.url));
            function fromDir(rel) {
                return resolve(__dirname, rel);
            }
            const viaPathname = function (rel) { return new URL(rel, import.meta.url).pathname; };

            export default {
                resolve: { alias: { 'some-mod': fromHere('./src/stub.ts') } },
                build: {
                    rollupOptions: {
                        input: {
                            main: fromHere('./src/main.ts'),
                            second: fromDir('src/second.ts'),
                            third: viaPathname('./src/third.ts'),
                        },
                    },
                },
            };
        ";
        let result = VitePlugin.resolve_fixture(
            std::path::Path::new("/project/vite.config.ts"),
            source,
            std::path::Path::new("/project"),
        );

        let patterns = entry_pattern_strings(&result);
        for expected in ["src/main.ts", "src/second.ts", "src/third.ts"] {
            assert!(
                patterns.contains(&expected),
                "local helper call {expected} should be an entry: {patterns:?}"
            );
        }
        assert_eq!(
            result.path_aliases,
            vec![("some-mod".to_string(), "src/stub.ts".to_string())]
        );
    }

    #[test]
    fn resolve_config_ignores_a_local_helper_with_an_unsupported_body() {
        let source = r"
            const base = 'src';
            const fromBase = (rel) => `${base}/${rel}`;
            const twoArgs = (dir, rel) => dir + rel;
            const nested = (rel) => fromBase(rel);

            export default {
                resolve: { alias: { 'some-mod': fromBase('stub.ts') } },
                build: {
                    rollupOptions: {
                        input: {
                            a: fromBase('a.ts'),
                            b: twoArgs('src', '/b.ts'),
                            c: nested('c.ts'),
                        },
                    },
                },
            };
        ";
        let result = VitePlugin.resolve_fixture(
            std::path::Path::new("/project/vite.config.ts"),
            source,
            std::path::Path::new("/project"),
        );

        let patterns = entry_pattern_strings(&result);
        for unexpected in ["a.ts", "src/a.ts", "src/b.ts", "c.ts", "src/c.ts"] {
            assert!(
                !patterns.contains(&unexpected),
                "an unsupported helper body must yield nothing, found {unexpected}: {patterns:?}"
            );
        }
        assert!(result.path_aliases.is_empty(), "{:?}", result.path_aliases);
    }

    #[test]
    fn resolve_config_react_babel_plugin_tuple_references_react_compiler_dependency() {
        let source = r#"
            import { defineConfig } from "vite";
            import react from "@vitejs/plugin-react";

            export default defineConfig({
                plugins: [
                    react({
                        babel: {
                            plugins: [["react-compiler", { target: "19" }]],
                        },
                    }),
                ],
            });
        "#;
        let plugin = VitePlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("/project/vite.config.ts"),
            source,
            std::path::Path::new("/project"),
        );

        assert!(
            result
                .referenced_dependencies
                .contains(&"babel-plugin-react-compiler".to_string())
        );
    }

    #[test]
    fn resolve_config_rolldown_babel_plugin_references_react_compiler_dependency() {
        let source = r#"
            import { defineConfig } from "vite";
            import { babel } from "@rolldown/plugin-babel";

            export default defineConfig({
                plugins: [
                    babel({
                        babel: {
                            plugins: ["babel-plugin-react-compiler"],
                        },
                    }),
                ],
            });
        "#;
        let plugin = VitePlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("/project/vite.config.ts"),
            source,
            std::path::Path::new("/project"),
        );

        assert!(
            result
                .referenced_dependencies
                .contains(&"babel-plugin-react-compiler".to_string())
        );
    }

    #[test]
    fn resolve_config_requires_imported_vite_plugin_call_provenance() {
        let source = r#"
            import { defineConfig } from "vite";

            function react(options) {
                return options;
            }

            export default defineConfig({
                plugins: [
                    react({
                        babel: {
                            plugins: ["babel-plugin-react-compiler"],
                        },
                    }),
                ],
            });
        "#;
        let plugin = VitePlugin;
        let result = plugin.resolve_fixture(
            std::path::Path::new("/project/vite.config.ts"),
            source,
            std::path::Path::new("/project"),
        );

        assert!(
            !result
                .referenced_dependencies
                .contains(&"babel-plugin-react-compiler".to_string())
        );
    }

    #[test]
    fn resolve_config_vuetify_styles_config_file_is_an_entry() {
        let source = r"
            import { defineConfig } from 'vite';
            import vuetify from 'vite-plugin-vuetify';

            export default defineConfig({
                plugins: [vuetify({ styles: { configFile: './src/styles/settings.scss' } })],
            });
        ";
        let result = VitePlugin.resolve_fixture(
            Path::new("/project/web/vite.config.ts"),
            source,
            Path::new("/project"),
        );
        assert!(
            entry_pattern_strings(&result).contains(&"web/src/styles/settings.scss"),
            "{:?}",
            result.entry_patterns
        );
    }

    #[test]
    fn resolve_config_vuetify_config_file_is_read_against_the_vite_root() {
        let source = r"
            import path from 'path';
            import { defineConfig } from 'vite';
            import vuetify from 'vite-plugin-vuetify';

            export default defineConfig(({ command }) => ({
                root: path.resolve(__dirname, 'src'),
                plugins: [vuetify({ styles: { configFile: 'settings.scss' } })],
            }));
        ";
        let result = VitePlugin.resolve_fixture(
            Path::new("/project/dev/vite.config.mjs"),
            source,
            Path::new("/project"),
        );
        assert!(
            entry_pattern_strings(&result).contains(&"dev/src/settings.scss"),
            "{:?}",
            result.entry_patterns
        );
    }

    #[test]
    fn resolve_config_ignores_config_file_of_a_local_vuetify_function() {
        let source = r"
            import { defineConfig } from 'vite';

            const vuetify = (options) => ({ name: 'local', options });

            export default defineConfig({
                plugins: [vuetify({ styles: { configFile: 'src/styles/settings.scss' } })],
            });
        ";
        let result = VitePlugin.resolve_fixture(
            Path::new("/project/vite.config.ts"),
            source,
            Path::new("/project"),
        );
        assert!(
            !entry_pattern_strings(&result).contains(&"src/styles/settings.scss"),
            "{:?}",
            result.entry_patterns
        );
    }

    #[test]
    fn resolve_config_additional_data_keeps_existing_local_style_entries() {
        let tmp = tempfile::tempdir().expect("create temp dir");
        std::fs::create_dir_all(tmp.path().join("src/styles")).expect("create styles dir");
        std::fs::write(tmp.path().join("src/styles/_tokens.scss"), "$primary: red;")
            .expect("write local partial");

        let source = r#"
            import { defineConfig } from 'vite';

            export default defineConfig({
                css: {
                    preprocessorOptions: {
                        scss: { additionalData: `@use "src/styles/tokens";` },
                    },
                },
            });
        "#;
        let plugin = VitePlugin;
        let result = plugin.resolve_fixture(&tmp.path().join("vite.config.ts"), source, tmp.path());

        assert!(
            result
                .entry_patterns
                .iter()
                .any(|rule| rule.pattern == "src/styles/_tokens.scss"),
            "a local style reference should credit the partial that Sass loads: {:?}",
            result.entry_patterns
        );
        assert!(
            !result.referenced_dependencies.contains(&"src".to_string()),
            "local style references should not be misclassified as packages"
        );
    }

    #[test]
    fn resolve_config_lightningcss_transformer_credits_dependency() {
        let source = r#"export default defineConfig({ css: { transformer: "lightningcss" } });"#;
        let result = VitePlugin.resolve_fixture(
            Path::new("/project/vite.config.ts"),
            source,
            Path::new("/project"),
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"lightningcss".to_string()),
            "{:?}",
            result.referenced_dependencies
        );
    }

    #[test]
    fn resolve_config_lightningcss_css_minify_credits_dependency() {
        let source = r#"export default defineConfig({ build: { cssMinify: "lightningcss" } });"#;
        let result = VitePlugin.resolve_fixture(
            Path::new("/project/vite.config.ts"),
            source,
            Path::new("/project"),
        );
        assert!(
            result
                .referenced_dependencies
                .contains(&"lightningcss".to_string())
        );
    }

    #[test]
    fn resolve_config_default_css_pipeline_does_not_credit_lightningcss() {
        let source = r#"export default defineConfig({ css: { transformer: "postcss" }, build: { cssMinify: "esbuild" } });"#;
        let result = VitePlugin.resolve_fixture(
            Path::new("/project/vite.config.ts"),
            source,
            Path::new("/project"),
        );
        assert!(
            !result
                .referenced_dependencies
                .contains(&"lightningcss".to_string()),
            "the default pipeline must not exempt an unused lightningcss"
        );
    }

    #[test]
    fn resolve_config_lightningcss_string_under_another_key_does_not_credit_dependency() {
        let source = r#"export default defineConfig({ define: { __CSS_ENGINE__: "lightningcss" }, build: { minify: "lightningcss" } });"#;
        let result = VitePlugin.resolve_fixture(
            Path::new("/project/vite.config.ts"),
            source,
            Path::new("/project"),
        );
        assert!(
            !result
                .referenced_dependencies
                .contains(&"lightningcss".to_string()),
            "only the two selector keys make the package load-bearing"
        );
    }

    #[test]
    fn resolve_config_reads_inline_module_federation_options() {
        let source = r#"
            import { federation } from "@module-federation/vite";

            export default defineConfig({
                plugins: [
                    federation({
                        name: "host",
                        exposes: { "./Button": "./src/Button.tsx" },
                        remotes: { checkout: "checkout@https://example.test/remoteEntry.js" },
                    }),
                ],
            });
        "#;
        let result = VitePlugin.resolve_fixture(
            Path::new("/project/vite.config.ts"),
            source,
            Path::new("/project"),
        );

        assert!(
            result
                .entry_patterns
                .iter()
                .any(|rule| rule.pattern == "src/Button.tsx")
        );
        assert_eq!(result.provided_dependencies.len(), 1);
        assert!(result.provided_dependencies[0].covers_specifier("checkout/Button"));
    }

    /// `build.rollupOptions.input` reads a bare value through both channels,
    /// while `build.lib.entry` is a path that vite resolves against its root,
    /// so it never credits a package (issue #2753).
    #[test]
    fn a_bare_rollup_input_credits_the_package_and_lib_entry_stays_a_path() {
        let source = r#"
            export default {
                build: {
                    rollupOptions: { input: "my-lib/client" },
                    lib: { entry: "src/lib" },
                },
            };
        "#;
        let result =
            VitePlugin.resolve_fixture(Path::new("vite.config.ts"), source, Path::new("/project"));
        assert!(
            result
                .referenced_dependencies
                .contains(&"my-lib".to_string()),
            "got {:?}",
            result.referenced_dependencies
        );
        assert!(
            !result.referenced_dependencies.contains(&"src".to_string()),
            "lib.entry is a path only, got {:?}",
            result.referenced_dependencies
        );
        let patterns: Vec<&str> = result
            .entry_patterns
            .iter()
            .map(|rule| rule.pattern.as_str())
            .collect();
        assert!(patterns.contains(&"my-lib/client"), "got {patterns:?}");
        assert!(
            patterns
                .iter()
                .any(|pattern| pattern.starts_with("src/lib.{")),
            "an extensionless lib entry resolves to the file, got {patterns:?}"
        );
    }

    fn any_pattern_matches(patterns: &[&str], name: &str) -> bool {
        patterns.iter().any(|pattern| {
            globset::Glob::new(pattern).is_ok_and(|glob| glob.compile_matcher().is_match(name))
        })
    }

    /// A package with one vite build per target names each config
    /// `vite.config.<target>.ts` and runs it with `vite build -c`.
    #[test]
    fn named_vite_config_variants_are_config_files() {
        let plugin = VitePlugin;
        let used_export_patterns: Vec<&str> = plugin
            .used_exports()
            .iter()
            .map(|(pattern, _)| *pattern)
            .collect();
        for name in [
            "vite.config.ts",
            "vite.config.node.ts",
            "vite.config.define.mts",
            "vite.config.browser.js",
            "vite.config.utils.mjs",
        ] {
            assert!(
                any_pattern_matches(plugin.config_patterns(), name),
                "{name}"
            );
            assert!(any_pattern_matches(plugin.always_used(), name), "{name}");
            assert!(any_pattern_matches(&used_export_patterns, name), "{name}");
        }
        for name in [
            "vitest.config.ts",
            "vite.configs.ts",
            "vite.config.node.json",
            "vite-env.d.ts",
        ] {
            assert!(
                !any_pattern_matches(plugin.config_patterns(), name),
                "{name}"
            );
            assert!(!any_pattern_matches(plugin.always_used(), name), "{name}");
        }
    }

    fn entry_patterns_for(source: &str) -> Vec<String> {
        VitePlugin
            .resolve_fixture(
                Path::new("/project/vite.config.ts"),
                source,
                Path::new("/project"),
            )
            .entry_patterns
            .iter()
            .map(|rule| rule.pattern.clone())
            .collect()
    }

    const REBASED_WEB_ENTRIES: &[&str] = &[
        "web/index.html",
        "web/src/main.{ts,tsx,js,jsx}",
        "web/src/index.{ts,tsx,js,jsx}",
    ];

    #[test]
    fn resolve_config_root_rebases_the_default_entries() {
        for source in [
            r#"export default { root: "./web" };"#,
            r#"export default { root: "web/" };"#,
            r#"
                import { resolve } from "node:path";
                export default { root: resolve(__dirname, "web") };
            "#,
            r#"
                import { fileURLToPath, URL } from "node:url";
                export default { root: fileURLToPath(new URL("./web", import.meta.url)) };
            "#,
        ] {
            let patterns = entry_patterns_for(source);
            for expected in REBASED_WEB_ENTRIES {
                assert!(
                    patterns.iter().any(|pattern| pattern == expected),
                    "root should re-base the entry {expected}: {patterns:?} for {source}"
                );
            }
        }
    }

    #[test]
    fn resolve_config_root_is_read_relative_to_the_config_directory() {
        let result = VitePlugin.resolve_fixture(
            Path::new("/project/config/vite.config.ts"),
            r#"export default { root: "../web" };"#,
            Path::new("/project"),
        );
        assert!(
            result
                .entry_patterns
                .iter()
                .any(|rule| rule.pattern == "web/index.html"),
            "got {:?}",
            result.entry_patterns
        );
    }

    #[test]
    fn resolve_config_without_a_nested_root_adds_no_rebased_entries() {
        for source in [
            "export default { build: { outDir: \"dist\" } };",
            r#"export default { root: "." };"#,
            r#"export default { root: "./" };"#,
        ] {
            let patterns = entry_patterns_for(source);
            assert!(
                !patterns
                    .iter()
                    .any(|pattern| pattern.ends_with("index.html")),
                "no root means no extra entry: {patterns:?} for {source}"
            );
        }
    }

    /// Vite 8 names the bundler options `rolldownOptions` (issue #5385).
    #[test]
    fn resolve_config_reads_rolldown_options_input_in_each_form() {
        let cases = [
            (
                r#"export default { build: { rolldownOptions: { input: "src/single.ts" } } };"#,
                vec!["src/single.ts"],
            ),
            (
                r#"export default { build: { rolldownOptions: { input: ["index.html", "second.html"] } } };"#,
                vec!["index.html", "second.html"],
            ),
            (
                r#"
                import { resolve } from "node:path";
                import { defineConfig } from "vite";
                export default defineConfig({
                    build: {
                        rolldownOptions: {
                            input: { app: resolve(__dirname, "src/app.ts"), page: "page.html" },
                        },
                    },
                });
                "#,
                vec!["src/app.ts", "page.html"],
            ),
            (
                r#"
                import { defineConfig } from "vite";
                export default defineConfig({
                    environments: {
                        client: { build: { rolldownOptions: { input: ["client.html"] } } },
                        sw: { build: { rolldownOptions: { input: "src/sw-main.ts" } } },
                    },
                });
                "#,
                vec!["client.html", "src/sw-main.ts"],
            ),
            (
                r#"
                export default {
                    build: {
                        rollupOptions: { input: "src/old-name.ts" },
                        rolldownOptions: { input: "src/new-name.ts" },
                    },
                };
                "#,
                vec!["src/old-name.ts", "src/new-name.ts"],
            ),
        ];
        for (source, expected) in cases {
            let result = VitePlugin.resolve_fixture(
                Path::new("/project/vite.config.ts"),
                source,
                Path::new("/project"),
            );
            let patterns: Vec<&str> = result
                .entry_patterns
                .iter()
                .map(|rule| rule.pattern.as_str())
                .collect();
            for entry in expected {
                assert!(
                    patterns.contains(&entry),
                    "rolldownOptions.input {entry} should be an entry: {patterns:?} for {source}"
                );
            }
        }
    }

    #[test]
    fn resolve_config_keeps_parent_relative_alias_and_export_credit() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("apps/web");
        let pkg = dir.path().join("node_modules/pkg");
        std::fs::create_dir_all(&root).expect("create workspace dir");
        std::fs::create_dir_all(&pkg).expect("create package dir");
        std::fs::write(pkg.join("package.json"), r#"{ "name": "pkg" }"#).expect("write manifest");
        let source = r#"
            import path from "node:path";
            export default {
                resolve: {
                    alias: {
                        "@shared": path.resolve(__dirname, "../../shared"),
                        pkg: "../../shared/shim.ts",
                    },
                },
            };
        "#;
        let result = VitePlugin.resolve_fixture(&root.join("vite.config.ts"), source, &root);

        assert_eq!(
            result.path_aliases,
            vec![
                ("@shared".to_string(), "../../shared".to_string()),
                ("pkg".to_string(), "../../shared/shim.ts".to_string()),
            ]
        );
        assert_eq!(result.entry_patterns.len(), 1);
        assert_eq!(result.entry_patterns[0].pattern, "../../shared/shim.ts");
        assert!(result.entry_patterns[0].parent_relative);
        assert_eq!(result.entry_export_credits.len(), 1);
        assert_eq!(
            result.entry_export_credits[0].path.pattern,
            "../../shared/shim.ts"
        );
        assert!(result.entry_export_credits[0].path.parent_relative);
    }
}
