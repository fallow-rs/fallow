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
        Plugin, jest::JestPlugin, nuxt::NuxtPlugin, vite::VitePlugin, vitest::VitestPlugin,
    };
    use std::sync::atomic::Ordering;

    #[test]
    fn each_resolver_parses_its_config_once() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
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
        let count = PARSE_COUNT.with(std::sync::Arc::clone);
        for (plugin, name, source) in cases {
            count.store(0, Ordering::Relaxed);
            let result = plugin.resolve_config(&root.join(name), source, root);
            assert_eq!(count.load(Ordering::Relaxed), 1, "{name}");
            assert!(!result.referenced_dependencies.is_empty(), "{name}");
        }
    }
}
