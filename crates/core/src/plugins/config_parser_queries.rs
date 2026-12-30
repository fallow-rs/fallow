//! Field queries on a single config program.

use super::*;

impl ParsedConfigAst<'_, '_> {
    pub(crate) fn read<T>(&self, read: impl FnOnce(&Program<'_>) -> Option<T>) -> Option<T> {
        self.program().and_then(read)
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

    pub(crate) fn imports_and_requires(&self) -> Vec<String> {
        self.read(|program| {
            let mut sources = Vec::new();
            for stmt in &program.body {
                match stmt {
                    Statement::ImportDeclaration(decl) => {
                        sources.push(decl.source.value.text().into_owned());
                    }
                    Statement::ExpressionStatement(expr) => {
                        if let Expression::CallExpression(call) = &expr.expression
                            && is_require_call(call)
                            && let Some(s) = get_require_source(call)
                        {
                            sources.push(s);
                        }
                    }
                    _ => {}
                }
            }
            Some(sources)
        })
        .unwrap_or_default()
    }

    pub(crate) fn command(&self, prop_path: &[&str]) -> Option<String> {
        self.read(|program| read_last_config(program, prop_path, get_nested_command_from_object))
    }

    pub(crate) fn shallow_strings_or_object_property(
        &self,
        key: &str,
        object_property: &str,
    ) -> Vec<String> {
        self.read(|program| {
            read_each_config(program, |obj| {
                let prop = find_property(obj, key)?;
                Some(collect_shallow_string_or_object_property_values(
                    &prop.value,
                    object_property,
                ))
            })
        })
        .unwrap_or_default()
    }

    pub(crate) fn object_nested_string_or_array(
        &self,
        object_path: &[&str],
        inner_path: &[&str],
    ) -> Vec<String> {
        self.object_nested(object_path, |value_obj| {
            get_nested_string_or_array(value_obj, inner_path, PathScope::Bare)
        })
    }

    pub(crate) fn object_nested_strings(
        &self,
        object_path: &[&str],
        inner_path: &[&str],
    ) -> Vec<String> {
        self.object_nested(object_path, |value_obj| {
            get_nested_string_from_object(value_obj, inner_path).map(|s| vec![s])
        })
    }

    /// The `(key, target)` alias pairs in the object at `object_path` that a
    /// plain `key: 'target'` pair does not show: every string of an array
    /// value, and every string or array string of a condition object value.
    /// Reads both branches of conditional expressions and expanded spreads.
    pub(crate) fn object_nested_alias_targets(
        &self,
        object_path: &[&str],
    ) -> Vec<(String, String)> {
        self.read(|program| {
            read_each_config(program, |obj| {
                let expr = get_nested_expression(obj, object_path)?;
                let mut state = NestedAliasState::default();
                let targets = collect_object_nested_alias_targets(program, expr, &mut state, 0);
                (!targets.is_empty()).then_some(targets)
            })
        })
        .unwrap_or_default()
    }

    /// Shared helper for object-nested extraction.
    fn object_nested(
        &self,
        object_path: &[&str],
        extract_fn: impl Fn(&ObjectExpression<'_>) -> Option<Vec<String>>,
    ) -> Vec<String> {
        self.read(|program| {
            read_each_config(program, |obj| {
                let obj_expr = get_nested_expression(obj, object_path)?;
                let Expression::ObjectExpression(target_obj) = obj_expr else {
                    return None;
                };
                let mut results = Vec::new();
                for prop in &target_obj.properties {
                    if let ObjectPropertyKind::ObjectProperty(p) = prop
                        && let Expression::ObjectExpression(value_obj) = &p.value
                        && let Some(values) = extract_fn(value_obj)
                    {
                        results.extend(values);
                    }
                }
                if results.is_empty() {
                    None
                } else {
                    Some(results)
                }
            })
        })
        .unwrap_or_default()
    }

    pub(crate) fn require_strings(&self, key: &str) -> Vec<String> {
        self.read(|program| {
            read_each_config(program, |obj| {
                let prop = find_property(obj, key)?;
                Some(collect_require_sources(&prop.value))
            })
        })
        .unwrap_or_default()
    }

    pub(crate) fn array_object_command_pairs(
        &self,
        array_path: &[&str],
        primary_key: &str,
        secondary_key: &str,
    ) -> Vec<(String, Option<String>)> {
        self.read(|program| {
            read_each_config(program, |obj| {
                let array_expr = get_nested_expression(obj, array_path)?;
                let Expression::ArrayExpression(arr) = array_expr else {
                    return None;
                };

                let mut results = Vec::new();
                for element in &arr.elements {
                    let Some(Expression::ObjectExpression(item)) = element.as_expression() else {
                        continue;
                    };
                    let Some(primary) = find_property(item, primary_key)
                        .and_then(|prop| expression_to_command(&prop.value))
                    else {
                        continue;
                    };
                    let secondary = find_property(item, secondary_key)
                        .and_then(|prop| expression_to_path_string(&prop.value));
                    results.push((primary, secondary));
                }

                (!results.is_empty()).then_some(results)
            })
        })
        .unwrap_or_default()
    }

    pub(crate) fn lazy_imports_in_array(&self, prop_path: &[&str]) -> Vec<String> {
        self.read(|program| {
            read_each_config(program, |obj| {
                let array_expr = get_nested_expression(obj, prop_path)?;
                let Expression::ArrayExpression(arr) = array_expr else {
                    return None;
                };
                let mut specs = Vec::new();
                for element in &arr.elements {
                    let Some(expr) = element.as_expression() else {
                        continue;
                    };
                    if let Some(spec) = lazy_import_specifier(expr) {
                        specs.push(spec);
                    }
                }
                (!specs.is_empty()).then_some(specs)
            })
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

    /// A boolean literal, or `None` for a missing key or any other value.
    pub(crate) fn boolean(&self, prop_path: &[&str]) -> Option<bool> {
        self.read(|program| {
            read_last_config(
                program,
                prop_path,
                |obj, path| match get_nested_expression(obj, path)? {
                    Expression::BooleanLiteral(boolean) => Some(boolean.value),
                    _ => None,
                },
            )
        })
    }

    /// A numeric literal, or `None` for a missing key or any other value.
    pub(crate) fn number(&self, prop_path: &[&str]) -> Option<f64> {
        self.read(|program| {
            read_last_config(
                program,
                prop_path,
                |obj, path| match get_nested_expression(obj, path)? {
                    Expression::NumericLiteral(number) => Some(number.value),
                    _ => None,
                },
            )
        })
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

    pub(crate) fn babel_options_packages(&self) -> Vec<String> {
        self.read(|program| {
            read_each_config(program, |obj| {
                Some(fallow_extract::collect_babel_options_packages(obj))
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
        self.plugin_option_dependencies(VITE_PLUGIN_OPTION_READERS)
    }

    pub(crate) fn rollup_plugin_option_dependencies(&self) -> Vec<String> {
        self.plugin_option_dependencies(ROLLUP_PLUGIN_OPTION_READERS)
    }

    fn plugin_option_dependencies(&self, readers: &[PluginOptionReader]) -> Vec<String> {
        let readers: Vec<(&PluginOptionReader, &str, &'static str)> = readers
            .iter()
            .map(|reader| (reader, reader.package, reader.export))
            .collect();
        vite_plugin_call::extract_vite_plugin_option_deps(self, &readers, |call, active, deps| {
            read_plugin_option_call(call, active, 0, deps);
        })
    }
}

/// A bundler plugin package whose options object names other packages as strings.
struct PluginOptionReader {
    package: &'static str,
    export: &'static str,
    read: fn(&ObjectExpression<'_>, &mut Vec<String>),
}

/// The Vite plugins whose options name packages that the plugin loads at
/// build time. The list is closed so that an unknown plugin option never
/// credits a package.
const VITE_PLUGIN_OPTION_READERS: &[PluginOptionReader] = &[
    PluginOptionReader {
        package: "@vitejs/plugin-react",
        export: "default",
        read: collect_vite_react_babel_dependencies,
    },
    PluginOptionReader {
        package: "@vitejs/plugin-react-swc",
        export: "default",
        read: collect_vite_react_swc_dependencies,
    },
    PluginOptionReader {
        package: "@wyw-in-js/vite",
        export: "default",
        read: collect_wyw_babel_options_dependencies,
    },
];

/// Rollup plugins whose options object names Babel presets or plugins loaded
/// at build time.
const ROLLUP_PLUGIN_OPTION_READERS: &[PluginOptionReader] = &[
    PluginOptionReader {
        package: "@rollup/plugin-babel",
        export: "default",
        read: collect_babel_plugin_and_preset_dependencies,
    },
    PluginOptionReader {
        package: "@rollup/plugin-babel",
        export: "babel",
        read: collect_babel_plugin_and_preset_dependencies,
    },
    PluginOptionReader {
        package: "@rollup/plugin-babel",
        export: "getBabelOutputPlugin",
        read: collect_babel_plugin_and_preset_dependencies,
    },
    PluginOptionReader {
        package: "rollup-plugin-babel",
        export: "default",
        read: collect_babel_plugin_and_preset_dependencies,
    },
];

fn read_plugin_option_call(
    call: &CallExpression<'_>,
    bindings: &[(PluginImportBindings, &PluginOptionReader)],
    depth: usize,
    deps: &mut Vec<String>,
) {
    if let Some((_, reader)) = bindings
        .iter()
        .find(|(imports, _)| is_plugin_binding_call(call, imports))
    {
        if let Some(Expression::ObjectExpression(options)) =
            call.arguments.first().and_then(Argument::as_expression)
        {
            (reader.read)(options, deps);
        }
        return;
    }
    if depth >= MAX_VITE_PLUGIN_WRAPPER_DEPTH {
        return;
    }
    for argument in &call.arguments {
        if let Some(Expression::CallExpression(inner)) = argument.as_expression() {
            read_plugin_option_call(inner, bindings, depth + 1, deps);
        }
    }
}

const MAX_NESTED_ALIAS_STEPS: usize = 4_096;
const MAX_NESTED_ALIAS_PAIRS: usize = 4_096;

#[derive(Default)]
struct NestedAliasState {
    steps: usize,
    resolved: rustc_hash::FxHashMap<(String, usize), Vec<(String, String)>>,
    active: rustc_hash::FxHashSet<String>,
}

impl NestedAliasState {
    fn step(&mut self) -> bool {
        if self.steps >= MAX_NESTED_ALIAS_STEPS {
            return false;
        }
        self.steps += 1;
        true
    }
}

fn extend_nested_targets(out: &mut Vec<(String, String)>, more: Vec<(String, String)>) {
    let room = MAX_NESTED_ALIAS_PAIRS.saturating_sub(out.len());
    out.extend(more.into_iter().take(room));
}

/// Walk an alias-map expression (object, conditional, spread, or local
/// constant) and collect nested `(find, target)` pairs within bounded steps,
/// memoizing identifier spreads so repeated self-spreads finish in linear time.
fn collect_object_nested_alias_targets(
    program: &Program<'_>,
    expr: &Expression<'_>,
    state: &mut NestedAliasState,
    depth: usize,
) -> Vec<(String, String)> {
    if !state.step() || depth >= MAX_ALIAS_RESOLVE_DEPTH {
        return Vec::new();
    }
    match expr.get_inner_expression() {
        Expression::ObjectExpression(aliases) => {
            let mut out = Vec::new();
            for prop in &aliases.properties {
                match prop {
                    ObjectPropertyKind::ObjectProperty(prop) => {
                        if let Some(find) = property_key_to_string(&prop.key) {
                            nested_alias_targets(&find, &prop.value, 0, &mut out);
                        }
                    }
                    ObjectPropertyKind::MethodProperty(_) => {}
                    ObjectPropertyKind::SpreadProperty(spread) => {
                        let more = collect_object_nested_alias_targets(
                            program,
                            &spread.argument,
                            state,
                            depth,
                        );
                        extend_nested_targets(&mut out, more);
                    }
                }
            }
            out
        }
        Expression::ConditionalExpression(cond) => {
            let mut out =
                collect_object_nested_alias_targets(program, &cond.consequent, state, depth);
            let alt = collect_object_nested_alias_targets(program, &cond.alternate, state, depth);
            extend_nested_targets(&mut out, alt);
            out
        }
        Expression::Identifier(id) => {
            resolve_identifier_nested_alias_targets(program, id.name.as_str(), state, depth)
        }
        _ => Vec::new(),
    }
}

fn resolve_identifier_nested_alias_targets(
    program: &Program<'_>,
    name: &str,
    state: &mut NestedAliasState,
    depth: usize,
) -> Vec<(String, String)> {
    let key = (name.to_owned(), depth);
    if let Some(cached) = state.resolved.get(&key) {
        return cached.clone();
    }
    if !state.active.insert(name.to_owned()) {
        return Vec::new();
    }
    let targets = find_variable_init_expression(program, name).map_or_default(|init| {
        collect_object_nested_alias_targets(program, init, state, depth + 1)
    });
    state.active.remove(name);
    state.resolved.insert(key, targets.clone());
    targets
}

/// The strings of an array alias value, or of each condition of an object
/// alias value. A plain string value gives nothing, because the pair reader
/// already reads it.
fn nested_alias_targets(
    find: &str,
    value: &Expression<'_>,
    depth: usize,
    out: &mut Vec<(String, String)>,
) {
    if depth >= MAX_ALIAS_RESOLVE_DEPTH {
        return;
    }
    match value.get_inner_expression() {
        Expression::ArrayExpression(_) => alias_target_strings(find, value, 0, out),
        Expression::ObjectExpression(conditions) => {
            for condition in &conditions.properties {
                if let ObjectPropertyKind::ObjectProperty(condition) = condition {
                    alias_target_strings(find, &condition.value, 0, out);
                }
            }
        }
        Expression::ConditionalExpression(cond) => {
            nested_alias_targets(find, &cond.consequent, depth + 1, out);
            nested_alias_targets(find, &cond.alternate, depth + 1, out);
        }
        _ => {}
    }
}

/// The string of a string literal, or every string of an array literal.
fn alias_target_strings(
    find: &str,
    expr: &Expression<'_>,
    depth: usize,
    out: &mut Vec<(String, String)>,
) {
    if depth >= MAX_ALIAS_RESOLVE_DEPTH {
        return;
    }
    match expr.get_inner_expression() {
        Expression::StringLiteral(s) => out.push((find.to_owned(), s.value.text().into_owned())),
        Expression::ArrayExpression(arr) => arr
            .elements
            .iter()
            .filter_map(ArrayExpressionElement::as_expression)
            .for_each(|element| alias_target_strings(find, element, depth + 1, out)),
        Expression::ConditionalExpression(cond) => {
            alias_target_strings(find, &cond.consequent, depth + 1, out);
            alias_target_strings(find, &cond.alternate, depth + 1, out);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::super::PARSE_COUNT;
    use crate::plugins::{
        Plugin, PluginResult, adonis::AdonisPlugin, angular::AngularPlugin, babel::BabelPlugin,
        docusaurus::DocusaurusPlugin, electron::ElectronPlugin, eslint::EslintPlugin,
        jasmine::JasminePlugin, jest::JestPlugin, nextjs::NextJsPlugin, nuxt::NuxtPlugin,
        nx::NxPlugin, oxlint::OxlintPlugin, playwright::PlaywrightPlugin, postcss::PostCssPlugin,
        serverless_framework::ServerlessFrameworkPlugin, storybook::StorybookPlugin,
        stryker::StrykerPlugin, sveltekit::SvelteKitPlugin, tailwind::TailwindPlugin,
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
        resolve_with_count(plugin, project.path(), name, source, 1)
    }

    fn resolve_with_count(
        plugin: &dyn Plugin,
        root: &std::path::Path,
        name: &str,
        source: &str,
        expected: usize,
    ) -> PluginResult {
        // Keep the small fixture parses on one thread so the counter also sees nested files.
        const STACK: usize = 2 * 1024 * 1024;
        std::thread::scope(|scope| {
            std::thread::Builder::new()
                .stack_size(STACK)
                .spawn_scoped(scope, || {
                    fallow_extract::register_thread_stack(STACK);
                    let count = PARSE_COUNT.with(std::sync::Arc::clone);
                    count.store(0, Ordering::Relaxed);
                    let result = plugin.resolve_fixture(&root.join(name), source, root);
                    assert_eq!(count.load(Ordering::Relaxed), expected, "{name}");
                    result
                })
                .unwrap()
                .join()
                .unwrap()
        })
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

    #[test]
    fn workspace_configs_read_entries_and_dependencies_once() {
        let project = resolve_once(
            &NxPlugin,
            "project.json",
            r#"{
            "targets":{"build":{"executor":"@nx/vite:build","options":{"main":"src/main.ts"}}}
        }"#,
        );
        assert_eq!(project.entry_patterns, ["src/main.ts"]);
        assert_eq!(project.referenced_dependencies, ["@nx/vite"]);

        let workspace = resolve_once(
            &NxPlugin,
            "nx.json",
            r#"{
            "plugins":[{"plugin":"@nx/js"}],"targetDefaults":{"@nx/vite:build":{}}
        }"#,
        );
        assert_eq!(workspace.referenced_dependencies, ["@nx/js", "@nx/vite"]);

        let collection = resolve_once(
            &NxPlugin,
            "executors.json",
            r#"{
            "executors":{"build":{"implementation":"./build.ts#run","schema":"./schema.json"}}
        }"#,
        );
        assert_eq!(collection.entry_patterns, ["build.ts"]);
        assert_eq!(collection.always_used_files, ["schema.json"]);

        let angular = resolve_once(
            &AngularPlugin,
            "angular.json",
            r#"{
            "projects":{"app":{"architect":{"build":{"options":{
                "styles":[{"input":"./style.css"}],"browser":"./main.ts"
            }}}}}
        }"#,
        );
        assert_eq!(angular.entry_patterns, ["style.css", "main.ts"]);
    }

    #[test]
    fn nx_repeats_entries_without_another_collection_parse() {
        let project = tempfile::tempdir().expect("project");
        let root = project.path();
        let tools = root.join("tools");
        std::fs::create_dir(&tools).unwrap();
        std::fs::write(
            tools.join("package.json"),
            r#"{"executors":"./tasks.json"}"#,
        )
        .unwrap();
        std::fs::write(
            tools.join("tasks.json"),
            r#"{
            "executors":{"build":{"implementation":"./build.ts","schema":"./schema.json"}}
        }"#,
        )
        .unwrap();
        let result = resolve_with_count(
            &NxPlugin,
            root,
            "project.json",
            r#"{
            "targets":{"a":{"executor":"./tools:build"},"b":{"executor":"./tools:build"}}
        }"#,
            2,
        );
        assert_eq!(result.entry_patterns, ["tools/build.ts", "tools/build.ts"]);
        assert_eq!(
            result.always_used_files,
            ["tools/schema.json", "tools/schema.json"]
        );
    }

    #[test]
    fn oxlint_reads_each_file_in_a_preset_cycle_once() {
        let project = tempfile::tempdir().expect("project");
        let root = project.path();
        let path = root.join("oxlint.config.ts");
        let source = "import base from './base.ts'; export default { extends: [base], jsPlugins: ['primary'] };";
        std::fs::write(&path, source).unwrap();
        std::fs::write(
            root.join("base.ts"),
            "import root from './oxlint.config.ts'; export default { extends: [root], jsPlugins: ['preset'] };",
        ).unwrap();
        let result = resolve_with_count(&OxlintPlugin, root, "oxlint.config.ts", source, 2);
        assert!(result.referenced_dependencies.ends_with(&[
            "primary".to_owned(),
            "preset".to_owned(),
            "primary".to_owned()
        ]));
    }

    #[test]
    fn adonis_reads_each_rc_format_once() {
        let legacy = resolve_once(
            &AdonisPlugin,
            ".adonisrc.json",
            r#"{
            "providers":[{"file":"@adonisjs/lucid"}],"types":["./env.ts"]
        }"#,
        );
        assert_eq!(legacy.referenced_dependencies, ["@adonisjs/lucid"]);
        assert_eq!(legacy.always_used_files, ["env.ts"]);

        let modern = resolve_once(
            &AdonisPlugin,
            "adonisrc.ts",
            r"
            export default defineConfig({ providers: [() => import('@adonisjs/lucid')],
                hooks: { onBuildStarting: [() => import('@adonisjs/vite/build_hook')] } });
        ",
        );
        assert_eq!(
            modern.referenced_dependencies,
            ["@adonisjs/lucid", "@adonisjs/vite"]
        );
    }

    #[test]
    fn test_runners_read_commands_and_modules_once() {
        let playwright = resolve_once(
            &PlaywrightPlugin,
            "playwright.config.ts",
            r"
            export default defineConfig({ reporter: [['custom-reporter']], testDir: './tests',
                webServer: [{ command: 'node server.js', cwd: './app' }] });
        ",
        );
        assert_eq!(playwright.referenced_dependencies, ["custom-reporter"]);
        assert!(
            playwright
                .setup_files
                .iter()
                .any(|file| file.ends_with("app/server.js"))
        );

        let jasmine = resolve_once(
            &JasminePlugin,
            "spec/support/jasmine.jsonc",
            r#"{"requires":["helpers"],"loader":"loader"} // config"#,
        );
        assert_eq!(jasmine.referenced_dependencies, ["helpers", "loader"]);

        let stryker = resolve_once(
            &StrykerPlugin,
            "stryker.conf.cjs",
            "require('setup'); module.exports = { testRunner: 'mocha' };",
        );
        assert_eq!(
            stryker.referenced_dependencies,
            ["setup", "@stryker-mutator/mocha-runner"]
        );
    }

    #[test]
    fn build_tools_read_imports_and_plugin_options_once() {
        let cases: &[(&dyn Plugin, &str, &str, &[&str])] = &[
            (
                &TailwindPlugin,
                "tailwind.config.cjs",
                "module.exports = { plugins: [require('forms')], presets: ['theme'] };",
                &["forms", "theme"],
            ),
            (
                &PostCssPlugin,
                "postcss.config.js",
                "import helper from 'helper'; export default { plugins: { autoprefixer: {} } };",
                &["helper", "autoprefixer"],
            ),
            (
                &SvelteKitPlugin,
                "svelte.config.js",
                "import adapter from 'adapter'; export default { preprocess: require('preprocess') };",
                &["adapter", "preprocess"],
            ),
            (
                &BabelPlugin,
                ".babelrc",
                r#"{"presets":["@babel/env"],"plugins":["@babel/transform-runtime"]}"#,
                &["@babel/preset-env", "@babel/plugin-transform-runtime"],
            ),
            (
                &OxlintPlugin,
                "oxlint.config.mts",
                "import base from 'base'; export default { jsPlugins: ['plugin'] };",
                &["base", "plugin"],
            ),
            (
                &ServerlessFrameworkPlugin,
                "serverless.ts",
                "import tool from 'tool'; export default { plugins: ['plugin'], build: { esbuild: {} } };",
                &["tool", "plugin", "esbuild"],
            ),
        ];
        for &(plugin, name, source, expected) in cases {
            assert_eq!(
                resolve_once(plugin, name, source).referenced_dependencies,
                expected,
                "{name}"
            );
        }
    }

    #[test]
    fn electron_reads_node_and_renderer_sections_once() {
        let result = resolve_once(
            &ElectronPlugin,
            "electron.vite.config.ts",
            r"
            const input = './app.ts';
            export default defineConfig({ main: { build: { rollupOptions: { input } } }, renderer: {} });
        ",
        );
        assert_eq!(result.entry_patterns, ["app.ts", "src/renderer/index.html"]);
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn registry_shares_one_parse_between_vite_and_vitest() {
        use crate::plugins::PluginRegistry;

        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        let manifest = root.join("package.json");
        std::fs::write(
            &manifest,
            r#"{"devDependencies":{"vite":"1","vitest":"1"}}"#,
        )
        .unwrap();
        let config = root.join("vite.config.ts");
        std::fs::write(
            &config,
            r"
                const entry = './src/main.ts';
                export default {
                    build: { lib: { entry } },
                    test: { environment: 'happy-dom' }
                };
            ",
        )
        .unwrap();
        let pkg = fallow_config::PackageJson::load(&manifest).unwrap();
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()
            .unwrap();
        pool.install(|| {
            let count = PARSE_COUNT.with(std::sync::Arc::clone);
            let result = PluginRegistry::default()
                .try_run(&pkg, root, &[config])
                .unwrap();
            assert_eq!(count.load(Ordering::Relaxed), 1);
            assert!(
                result
                    .entry_patterns
                    .iter()
                    .any(|(rule, plugin)| plugin == "vite" && rule.pattern == "src/main.ts")
            );
            assert!(
                result
                    .referenced_dependencies
                    .iter()
                    .any(|dep| dep == "happy-dom")
            );
        });
    }

    #[test]
    fn nested_alias_targets_repeated_self_spreads_finish_in_bounded_time() {
        let spreads = vec!["...shared"; 14].join(", ");
        let source = format!(
            "const shared = {{ {spreads} }};\n\
             export default {{ turbopack: {{ resolveAlias: {{ mocha: {{ browser: './a.ts' }}, ...shared }} }} }};"
        );
        let started = std::time::Instant::now();
        let targets = super::super::ParsedConfigAst::with(
            &source,
            std::path::Path::new("next.config.ts"),
            |ast| ast.object_nested_alias_targets(&["turbopack", "resolveAlias"]),
        );
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "took {:?}",
            started.elapsed()
        );
        assert_eq!(targets, vec![("mocha".to_string(), "./a.ts".to_string())]);
    }
}
