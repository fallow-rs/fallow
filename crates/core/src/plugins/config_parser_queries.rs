//! Field queries on a single config program.

use super::*;

impl ParsedConfigAst<'_, '_> {
    pub(crate) fn read<T>(&self, read: impl FnOnce(&Program<'_>) -> Option<T>) -> Option<T> {
        self.program.and_then(read)
    }

    pub(crate) fn imports(&self) -> Vec<String> {
        self.read(|program| {
            let mut sources = Vec::new();
            for stmt in &program.body {
                if let Statement::ImportDeclaration(decl) = stmt {
                    sources.push(decl.source.value.text().into_owned());
                }
            }
            Some(sources)
        })
        .unwrap_or_default()
    }

    pub(crate) fn string_array(&self, prop_path: &[&str]) -> Vec<String> {
        self.read(|program| {
            read_each_config(program, |obj| {
                get_nested_string_array_from_object(obj, prop_path)
            })
        })
        .unwrap_or_default()
    }

    pub(crate) fn string(&self, prop_path: &[&str]) -> Option<String> {
        self.read(|program| read_last_config(program, prop_path, get_nested_string_from_object))
    }

    pub(crate) fn property_strings(&self, key: &str) -> Vec<String> {
        self.read(|program| {
            read_each_config(program, |obj| {
                let mut values = Vec::new();
                if let Some(prop) = find_property(obj, key) {
                    collect_all_string_values(&prop.value, &mut values);
                }
                Some(values)
            })
        })
        .unwrap_or_default()
    }

    pub(crate) fn shallow_strings(&self, key: &str) -> Vec<String> {
        self.read(|program| {
            read_each_config(program, |obj| {
                let prop = find_property(obj, key)?;
                Some(collect_shallow_string_values(&prop.value))
            })
        })
        .unwrap_or_default()
    }

    pub(crate) fn nested_shallow_strings(&self, outer_path: &[&str], key: &str) -> Vec<String> {
        self.read(|program| {
            read_each_config(program, |obj| {
                let nested = get_nested_expression(obj, outer_path)?;
                if let Expression::ObjectExpression(nested_obj) = nested {
                    let prop = find_property(nested_obj, key)?;
                    Some(collect_shallow_string_values(&prop.value))
                } else {
                    None
                }
            })
        })
        .unwrap_or_default()
    }

    pub(crate) fn truthy_bool_or_object(&self, prop_path: &[&str]) -> bool {
        self.read(|program| {
            read_last_config(program, prop_path, |obj, key_path| {
                let expr = get_nested_expression(obj, key_path)?;
                Some(is_truthy_bool_or_object(expr))
            })
        })
        .unwrap_or(false)
    }

    pub(crate) fn object_keys(&self, prop_path: &[&str]) -> Vec<String> {
        self.read(|program| read_each_config(program, |obj| get_nested_object_keys(obj, prop_path)))
            .unwrap_or_default()
    }

    pub(crate) fn string_or_array(&self, prop_path: &[&str]) -> Vec<String> {
        self.read(|program| {
            read_each_config(program, |obj| {
                get_nested_string_or_array(obj, prop_path, PathScope::Program(program))
            })
        })
        .unwrap_or_default()
    }

    pub(crate) fn path(&self, prop_path: &[&str]) -> Option<PathBuf> {
        self.read(|program| {
            read_last_config(program, prop_path, |obj, key_path| {
                let expr = get_nested_expression(obj, key_path)?;
                expression_to_path(expr)
            })
        })
    }

    /// Extract the string values of each key, one entry per object element of an
    /// array.
    ///
    /// Each entry holds one value list per key, in the order of `keys`. A missing
    /// key gives an empty list. Use this function when values of one element must
    /// stay together, for example a `rootDir` and the paths that it anchors.
    #[must_use]
    pub(crate) fn array_object_fields(
        &self,
        array_path: &[&str],
        keys: &[&str],
    ) -> Vec<Vec<Vec<String>>> {
        self.read(|program| {
            read_each_config(program, |obj| {
                let Expression::ArrayExpression(arr) = get_nested_expression(obj, array_path)?
                else {
                    return None;
                };
                let elements = arr
                    .elements
                    .iter()
                    .filter_map(|element| match element.as_expression() {
                        Some(Expression::ObjectExpression(element_obj)) => Some(
                            keys.iter()
                                .map(|key| {
                                    get_nested_string_or_array(
                                        element_obj,
                                        &[key],
                                        PathScope::Program(program),
                                    )
                                    .unwrap_or_default()
                                })
                                .collect(),
                        ),
                        _ => None,
                    })
                    .collect();
                Some(elements)
            })
        })
        .unwrap_or_default()
    }

    pub(crate) fn path_aliases(&self, prop_path: &[&str]) -> Vec<(String, PathBuf)> {
        self.aliases_kinded(prop_path)
            .into_iter()
            .map(|(find, replacement, _is_bare)| (find, path_from_config_string(&replacement)))
            .collect()
    }

    pub(crate) fn aliases_kinded(&self, prop_path: &[&str]) -> Vec<(String, String, bool)> {
        self.read(|program| {
            read_each_config(program, |obj| {
                let expr = get_nested_expression(obj, prop_path)?;
                let mut state = AliasResolveState::default();
                let aliases = resolve_alias_pairs_kinded(program, self.path, expr, &mut state, 0);
                (!aliases.is_empty()).then_some(aliases)
            })
        })
        .unwrap_or_default()
    }

    pub(crate) fn array_nested_aliases_kinded(
        &self,
        array_path: &[&str],
        alias_path: &[&str],
    ) -> Vec<(String, String, bool)> {
        self.read(|program| {
            read_each_config(program, |obj| {
                let array_expr = get_nested_expression(obj, array_path)?;
                let Expression::ArrayExpression(arr) = array_expr else {
                    return None;
                };
                let mut results = Vec::new();
                for element in &arr.elements {
                    if let Some(Expression::ObjectExpression(element_obj)) = element.as_expression()
                        && let Some(alias_expr) = get_nested_expression(element_obj, alias_path)
                    {
                        results.extend(alias_constant::expression_to_alias_pairs_kinded(
                            alias_expr,
                            PathScope::Program(program),
                        ));
                    }
                }
                (!results.is_empty()).then_some(results)
            })
        })
        .unwrap_or_default()
    }

    pub(crate) fn default_export_array_aliases_kinded(
        &self,
        alias_path: &[&str],
    ) -> Vec<(String, String, bool)> {
        self.read(|program| {
            let arr = find_default_export_array(program)?;
            let mut results = Vec::new();
            for element in &arr.elements {
                if let Some(Expression::ObjectExpression(element_obj)) = element.as_expression()
                    && let Some(alias_expr) = get_nested_expression(element_obj, alias_path)
                {
                    results.extend(alias_constant::expression_to_alias_pairs_kinded(
                        alias_expr,
                        PathScope::Program(program),
                    ));
                }
            }
            (!results.is_empty()).then_some(results)
        })
        .unwrap_or_default()
    }

    pub(crate) fn default_export_unreachable(&self) -> bool {
        self.read(|program| {
            let reachable = find_config_object(program).is_some()
                || find_default_export_array(program).is_some();
            Some(reachable)
        })
        .is_some_and(|reachable| !reachable)
    }

    pub(crate) fn array_object_strings(&self, array_path: &[&str], key: &str) -> Vec<String> {
        self.read(|program| {
            read_each_config(program, |obj| {
                let array_expr = get_nested_expression(obj, array_path)?;
                let Expression::ArrayExpression(arr) = array_expr else {
                    return None;
                };

                let mut results = Vec::new();
                for element in &arr.elements {
                    let Some(expr) = element.as_expression() else {
                        continue;
                    };
                    match expr {
                        Expression::ObjectExpression(item) => {
                            if let Some(prop) = find_property(item, key)
                                && let Some(value) = expression_to_path_string(&prop.value)
                            {
                                results.push(value);
                            }
                        }
                        _ => {
                            if let Some(value) = expression_to_path_string(expr) {
                                results.push(value);
                            }
                        }
                    }
                }

                (!results.is_empty()).then_some(results)
            })
        })
        .unwrap_or_default()
    }

    /// Storybook accepts a path or an object with a `from` path and an optional `to` mount.
    pub(crate) fn static_dir_entries(&self, array_path: &[&str]) -> Vec<(String, Option<String>)> {
        self.read(|program| {
            read_each_config(program, |obj| {
                let array_expr = get_nested_expression(obj, array_path)?;
                let Expression::ArrayExpression(arr) = array_expr else {
                    return None;
                };

                let mut results = Vec::new();
                for element in &arr.elements {
                    let Some(expr) = element.as_expression() else {
                        continue;
                    };
                    match expr {
                        Expression::ObjectExpression(item) => {
                            if let Some(from) = property_string(item, "from") {
                                let to = property_string(item, "to");
                                results.push((from, to));
                            }
                        }
                        _ => {
                            if let Some(from) = expression_to_path_string(expr) {
                                results.push((from, None));
                            }
                        }
                    }
                }

                (!results.is_empty()).then_some(results)
            })
        })
        .unwrap_or_default()
    }

    pub(crate) fn array_tuple_heads(&self, array_path: &[&str]) -> Vec<String> {
        self.read(|program| {
            read_each_config(program, |obj| {
                let Expression::ArrayExpression(entries) = get_nested_expression(obj, array_path)?
                else {
                    return None;
                };
                let heads = entries
                    .elements
                    .iter()
                    .filter_map(|entry| match entry.as_expression() {
                        Some(Expression::ArrayExpression(tuple)) => tuple
                            .elements
                            .first()
                            .and_then(ArrayExpressionElement::as_expression)
                            .and_then(expression_to_string),
                        _ => None,
                    })
                    .collect();
                Some(heads)
            })
        })
        .unwrap_or_default()
    }

    /// Keep each package once, in the order of its first SWC plugin tuple.
    pub(crate) fn swc_plugin_dependencies(&self, array_path: &[&str]) -> Vec<String> {
        self.array_tuple_heads(array_path)
            .iter()
            .filter_map(|raw| config_string_package_name(raw))
            .fold(Vec::new(), |mut deps, dep| {
                push_unique_string(&mut deps, dep);
                deps
            })
    }

    pub(crate) fn vite_plugin_option_dependencies(&self) -> Vec<String> {
        let readers: Vec<(&VitePluginOptionReader, &str)> = VITE_PLUGIN_OPTION_READERS
            .iter()
            .map(|reader| (reader, reader.package))
            .collect();
        vite_plugin_call::extract_vite_plugin_option_deps(self, &readers, |call, active, deps| {
            read_vite_plugin_call(call, active, 0, deps);
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::PARSE_COUNT;
    use crate::plugins::{
        Plugin, PluginResult, docusaurus::DocusaurusPlugin, eslint::EslintPlugin, jest::JestPlugin,
        nextjs::NextJsPlugin, nuxt::NuxtPlugin, storybook::StorybookPlugin,
        tanstack_router::TanstackRouterPlugin, vite::VitePlugin, vitest::VitestPlugin,
        webpack::WebpackPlugin,
    };
    use std::sync::atomic::Ordering;

    #[test]
    fn each_resolver_parses_its_config_once() {
        let cases: &[(&dyn Plugin, &str, &str)] = &[
            (
                &VitePlugin,
                "vite.config.ts",
                r"
                import react from '@vitejs/plugin-react';
                const alias = { app: './src' };
                export default defineConfig(() => {
                    const entry = './src/main.ts';
                    return { resolve: { alias }, plugins: [react()], build: { lib: { entry } },
                        test: { alias }, css: { transformer: 'lightningcss' } };
                });
            ",
            ),
            (
                &VitestPlugin,
                "vitest.config.ts",
                r"
                const unit = { test: { setupFiles: './setup.ts', alias: { app: './src' } } };
                export default { test: { projects: [unit], environment: 'happy-dom',
                    reporters: ['custom-reporter'], typecheck: { enabled: true },
                    coverage: { provider: 'v8' }, include: ['src/*.test.ts'] } };
            ",
            ),
            (
                &NuxtPlugin,
                "nuxt.config.ts",
                r"
                export default defineNuxtConfig({ srcDir: 'app', modules: [['custom-module', {}]],
                    plugins: [{ src: './client.ts' }], components: [{ path: './ui' }],
                    imports: { dirs: ['./stores'] }, dir: { pages: 'routes' } });
            ",
            ),
            (
                &JestPlugin,
                "jest.config.ts",
                r"
                export default { projects: [{ runner: 'custom-runner', setupFiles: ['./setup.ts'] }],
                    testMatch: ['**/*.spec.ts'], transform: { ts: 'ts-jest' },
                    moduleNameMapper: { a: 'mapped-package' }, reporters: ['custom-reporter'] };
            ",
            ),
            (
                &JestPlugin,
                "package.json",
                r#"{ "jest": {
                "testEnvironment": "jsdom", "reporters": ["custom-reporter"],
                "projects": [{"runner": "custom-runner"}] } }"#,
            ),
        ];
        for &(plugin, name, source) in cases {
            let result = resolve_once(plugin, name, source);
            assert!(!result.referenced_dependencies.is_empty(), "{name}");
        }
    }

    fn resolve_once(plugin: &dyn Plugin, name: &str, source: &str) -> PluginResult {
        let project = tempfile::tempdir().expect("project");
        let root = project.path();
        let count = PARSE_COUNT.with(std::sync::Arc::clone);
        count.store(0, Ordering::Relaxed);
        let result = plugin.resolve_config(&root.join(name), source, root);
        assert_eq!(count.load(Ordering::Relaxed), 1, "{name}");
        result
    }

    #[test]
    fn webpack_reads_each_config_in_export_order() {
        let result = resolve_once(
            &WebpackPlugin,
            "config/webpack.client.js",
            r"
            import tool from 'tool';
            export default [
                { entry: './a.js', plugins: [require('first')], externals: ['react'] },
                { entry: './b.js', plugins: [require('first')], externals: ['vue', 'react'],
                  module: { rules: [{ loader: 'ts-loader' }] } }
            ];
        ",
        );
        assert_eq!(result.entry_patterns, ["a.js", "b.js"]);
        assert_eq!(
            result.referenced_dependencies,
            ["tool", "first", "react", "vue", "ts-loader"]
        );
    }

    #[test]
    fn eslint_reads_overrides_and_resolvers_after_the_root_config() {
        let config = r#"{
            "plugins": ["react"],
            "overrides": [{ "parser": "custom", "plugins": ["vue"] }],
            "settings": { "import/resolver": ["node", "typescript"] }
        }"#;
        for (name, source) in [
            ("eslint.config.js", format!("export default {config};")),
            (".eslintrc.json", format!("{config} // end")),
            (".eslintrc.jsonc", format!("{config} // end")),
        ] {
            let result = resolve_once(&EslintPlugin, name, &source);
            assert_eq!(
                result.referenced_dependencies,
                [
                    "eslint-plugin-react",
                    "custom",
                    "eslint-plugin-vue",
                    "eslint-import-resolver-typescript"
                ]
            );
        }
    }

    #[test]
    fn router_keeps_virtual_routes_relative_to_the_route_directory() {
        let result = resolve_once(
            &TanstackRouterPlugin,
            "tsr.config.json",
            r#"{
            "routesDirectory": "pages", "generatedRouteTree": "tree.ts",
            "virtualRouteConfig": { "file": "home.tsx" }
        }"#,
        );
        assert_eq!(
            result.entry_patterns,
            [
                "pages/home.tsx",
                "tree.ts",
                "src/server.{ts,tsx,js,jsx}",
                "src/client.{ts,tsx,js,jsx}",
                "src/router.{ts,tsx,js,jsx}"
            ]
        );
    }

    #[test]
    fn docusaurus_credits_imports_and_literal_plugins() {
        let result = resolve_once(
            &DocusaurusPlugin,
            "docusaurus.config.ts",
            r"
            import theme from 'theme';
            const extra = 'custom-plugin';
            export default { plugins: ['content-pages', extra] };
        ",
        );
        assert_eq!(
            result.referenced_dependencies,
            ["@docusaurus/plugin-content-pages", "theme"]
        );
    }

    #[test]
    fn next_preserves_partial_extensions_and_unique_swc_packages() {
        let result = resolve_once(
            &NextJsPlugin,
            "next.config.mjs",
            r"
            import helper from 'helper';
            export default { pageExtensions: ['mdx', ...extra], transpilePackages: ['ui'],
                experimental: { swcPlugins: [['swc/a', {}], ['swc/b', {}], ['./local', {}]] },
                reactCompiler: {} };
        ",
        );
        assert!(!result.replace_entry_patterns);
        assert!(!result.entry_patterns.is_empty());
        assert_eq!(
            result.referenced_dependencies,
            ["helper", "ui", "swc", "babel-plugin-react-compiler"]
        );
    }

    #[test]
    fn storybook_reads_object_and_string_options_together() {
        let result = resolve_once(
            &StorybookPlugin,
            ".rnstorybook/main.ts",
            r"
            export default { addons: ['addon'], deviceAddons: [{name: 'device'}],
                framework: {name: 'framework'}, stories: [{directory: '../src', files: '*.stories.ts'}],
                staticDirs: [{from: '../public', to: '/images'}], core: {builder: 'builder'},
                typescript: {reactDocgen: 'react-docgen'} };
        ",
        );
        assert_eq!(
            result.referenced_dependencies,
            ["addon", "device", "framework", "builder", "react-docgen"]
        );
        assert_eq!(result.entry_patterns, ["src/*.stories.ts"]);
        assert_eq!(result.static_dir_mappings[0].1, "/images");
    }
}
