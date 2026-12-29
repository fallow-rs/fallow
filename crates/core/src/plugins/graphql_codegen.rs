//! GraphQL Codegen plugin.
//!
//! Detects GraphQL Codegen projects and marks config files as always used.
//! Parses codegen config to extract referenced dependencies, the `documents`
//! globs, the local GraphQL `schema` files, and the modules in `plugins` and
//! `preset`. The plugin reads the globs and the schema at the top level and in
//! each output of `generates`, and the modules in each output only. The codegen
//! run reads these files, so no import reaches them.

use std::path::Path;

use oxc_ast::ast::{Expression, ObjectExpression, ObjectPropertyKind};

use super::config_modules::{package_dir, reachable_dependencies, read_data_config};
use super::graphql_config::names_graphql_files;
use super::module_request::{has_source_extension, is_local_module_specifier, push_local_module};
use super::{PathRule, Plugin, PluginResult, config_parser};

const ENABLERS: &[&str] = &["@graphql-codegen/cli"];

const CODEGEN_CONFIG_PATTERN: &str = "codegen*.{ts,js,cjs,mjs}";

/// The data formats have no exports.
const CODEGEN_DATA_PATTERN: &str = "codegen.{yml,yaml,json}";

const CONFIG_PATTERNS: &[&str] = &[
    CODEGEN_CONFIG_PATTERN,
    CODEGEN_DATA_PATTERN,
    "graphql.config.{ts,js,cjs,mjs}",
];

/// Config discovery matches `codegen*` in every directory, so it also matches
/// source files such as `src/codegenUtils.ts`. These patterns get no
/// unanchored `default` export credit. `graphql.config.*` keeps the credit.
const UNCREDITED_CONFIG_PATTERNS: &[&str] = &[CODEGEN_CONFIG_PATTERN, CODEGEN_DATA_PATTERN];

const ALWAYS_USED: &[&str] = &[
    "codegen*.{ts,js,cjs,mjs,yml,yaml}",
    "graphql.config.{ts,js,cjs,mjs,yml,yaml}",
];

/// Only a `codegen*` file at the project or workspace package root gets the
/// `default` export credit. A root helper such as `codegenUtils.ts` gets it
/// too, which is a small false-negative risk.
const CONFIG_FILE_EXPORTS: &[(&str, &[&str])] = &[(CODEGEN_CONFIG_PATTERN, &["default"])];

const TOOLING_DEPENDENCIES: &[&str] = &[
    "@graphql-codegen/cli",
    "@graphql-codegen/typescript",
    "@graphql-codegen/typescript-operations",
    "@graphql-codegen/typescript-react-query",
];

define_plugin! {
    struct GraphqlCodegenPlugin => "graphql-codegen",
    enablers: ENABLERS,
    config_patterns: CONFIG_PATTERNS,
    config_default_export_opt_out: UNCREDITED_CONFIG_PATTERNS,
    config_file_exports: CONFIG_FILE_EXPORTS,
    always_used: ALWAYS_USED,
    tooling_dependencies: TOOLING_DEPENDENCIES,
    config_base: super::registry::ConfigBase::WorkingDirectory,
    resolve_config(ast, root) {
        let mut result = PluginResult::default();
        crate::plugins::add_import_referenced_dependencies(&mut result, ast);
        let declared = reachable_dependencies(ast, root);
        let package_dir = package_dir(ast, root);
        for scope in read_data_config(ast, read_scopes) {
            push_rules(&mut result, &scope.documents, root, |_| true);
            push_rules(&mut result, &scope.schema, root, names_graphql_files);
            for plugin in &scope.plugins {
                credit_loaded_module(&mut result, package_dir, &declared, plugin, PLUGIN_NAMES);
            }
            for preset in &scope.presets {
                credit_loaded_module(&mut result, package_dir, &declared, preset, PRESET_NAMES);
            }
        }
        result
    },
}

/// The prefix and suffix pairs that codegen tries around a plugin name, in
/// order. Codegen tries the name as written last.
const PLUGIN_NAMES: &[(&str, &str)] = &[
    ("@graphql-codegen/", ""),
    ("@graphql-codegen/", "-template"),
    ("@graphql-codegen/", "-plugin"),
    ("graphql-codegen-", ""),
    ("graphql-codegen-", "-template"),
    ("graphql-codegen-", "-plugin"),
    ("codegen-", ""),
    ("codegen-", "-template"),
];

/// The prefix and suffix pairs that codegen tries around a preset name.
const PRESET_NAMES: &[(&str, &str)] =
    &[("@graphql-codegen/", ""), ("@graphql-codegen/", "-preset")];

/// Credit the module that codegen loads for a plugin or preset name: a local
/// file from the working directory, the first declared package of the names
/// that codegen tries, or else the name as written.
fn credit_loaded_module(
    result: &mut PluginResult,
    dir: &Path,
    declared: &[String],
    name: &str,
    affixes: &[(&str, &str)],
) {
    if is_local_module_specifier(name) || (has_source_extension(name) && !name.starts_with('@')) {
        push_local_module(result, dir, name);
        return;
    }
    let package = affixes
        .iter()
        .map(|(prefix, suffix)| format!("{prefix}{name}{suffix}"))
        .find(|candidate| declared.contains(candidate))
        .unwrap_or_else(|| crate::resolve::extract_package_name(name));
    result.referenced_dependencies.push(package);
}

/// The `documents` and `schema` pointers and the loaded modules of one config
/// scope: the top level or one output of `generates`.
#[derive(Default)]
struct Scope {
    documents: Vec<String>,
    schema: Vec<String>,
    plugins: Vec<String>,
    presets: Vec<String>,
}

/// Read the top-level scope and the scope of each output of each config.
///
/// Codegen adds the top-level pointers to the pointers of each output, so a
/// top-level negated glob also applies to the globs of each output.
fn read_scopes(ast: &config_parser::ParsedConfigAst<'_, '_>) -> Vec<Scope> {
    ast.read(|program| {
        let mut scopes = Vec::new();
        for config in config_parser::find_config_objects(program) {
            // Codegen reads plugins and presets only from the outputs.
            let top = Scope {
                plugins: Vec::new(),
                presets: Vec::new(),
                ..read_scope(config)
            };
            let top_excludes = |pointers: &[String]| -> Vec<String> {
                pointers
                    .iter()
                    .filter(|pointer| pointer.starts_with('!'))
                    .cloned()
                    .collect()
            };
            let (document_excludes, schema_excludes) =
                (top_excludes(&top.documents), top_excludes(&top.schema));
            if let Some(generates) = config_parser::property_object(config, "generates") {
                for property in &generates.properties {
                    if let ObjectPropertyKind::ObjectProperty(output) = property
                        && let Some(output) = config_parser::object_expression(&output.value)
                    {
                        let mut scope = read_scope(output);
                        if !scope.documents.is_empty() {
                            scope.documents.extend(document_excludes.iter().cloned());
                        }
                        if !scope.schema.is_empty() {
                            scope.schema.extend(schema_excludes.iter().cloned());
                        }
                        scopes.push(scope);
                    }
                }
            }
            scopes.push(top);
        }
        Some(scopes)
    })
    .unwrap_or_default()
}

fn read_scope(object: &ObjectExpression<'_>) -> Scope {
    let pointers = |key| {
        let mut values = Vec::new();
        if let Some(value) = config_parser::property_expr(object, key) {
            pointer_strings(value, &mut values);
        }
        values
    };
    Scope {
        documents: pointers("documents"),
        schema: pointers("schema"),
        plugins: config_parser::property_expr(object, "plugins").map_or_default(plugin_names),
        presets: config_parser::property_string(object, "preset")
            .into_iter()
            .collect(),
    }
}

/// The names in a codegen `plugins` value: a string, a map from a name to its
/// options, or an array of these. Codegen reads only the first key of a map in
/// an array.
fn plugin_names(value: &Expression<'_>) -> Vec<String> {
    let mut names = Vec::new();
    let Some(array) = config_parser::array_expression(value) else {
        pointer_strings(value, &mut names);
        return names;
    };
    for element in array
        .elements
        .iter()
        .filter_map(|item| item.as_expression())
    {
        let mut keys = Vec::new();
        pointer_strings(element, &mut keys);
        names.extend(keys.into_iter().next());
    }
    names
}

/// The pointers of a codegen `documents` or `schema` value: a string, an
/// array, or a map from a pointer to its loader options. An array element
/// can be a string or such a map.
fn pointer_strings(value: &Expression<'_>, out: &mut Vec<String>) {
    let push_map_keys = |object: &ObjectExpression<'_>, out: &mut Vec<String>| {
        out.extend(object.properties.iter().filter_map(|property| {
            match property {
                ObjectPropertyKind::ObjectProperty(property) => property
                    .key
                    .static_name()
                    .and_then(|name| name.as_str().map(str::to_owned)),
                ObjectPropertyKind::MethodProperty(_) | ObjectPropertyKind::SpreadProperty(_) => {
                    None
                }
            }
        }));
    };
    if let Some(pointer) = config_parser::expression_to_string(value) {
        out.push(pointer);
    } else if let Some(array) = config_parser::array_expression(value) {
        for element in array
            .elements
            .iter()
            .filter_map(|element| element.as_expression())
        {
            if let Some(pointer) = config_parser::expression_to_string(element) {
                out.push(pointer);
            } else if let Some(object) = config_parser::object_expression(element) {
                push_map_keys(object, out);
            }
        }
    } else if let Some(object) = config_parser::object_expression(value) {
        push_map_keys(object, out);
    }
}

/// Add an entry rule for each pointer of one scope that `credit` accepts.
/// Each negated pointer of the scope becomes an excluded glob of each rule.
fn push_rules(
    result: &mut PluginResult,
    pointers: &[String],
    root: &Path,
    credit: impl Fn(&str) -> bool,
) {
    let excludes: Vec<String> = pointers
        .iter()
        .filter_map(|pointer| pointer.strip_prefix('!'))
        .filter_map(|pointer| resolve_pointer(pointer, root))
        .map(|(pattern, _)| pattern)
        .collect();
    // The flag also resolves the `../` segments of the excluded globs.
    let excludes_parent = excludes.iter().any(|pattern| pattern.starts_with("../"));
    for pointer in pointers {
        if pointer.starts_with('!') || !credit(pointer) {
            continue;
        }
        let Some((pattern, parent_relative)) = resolve_pointer(pointer, root) else {
            continue;
        };
        let mut rule = PathRule::from_extglob(&pattern).with_excluded_extglobs(excludes.clone());
        rule.parent_relative = parent_relative || excludes_parent;
        result.entry_patterns.push(rule);
    }
}

/// Resolve a pointer to a pattern relative to `root`.
///
/// Codegen resolves a relative pointer from its working directory, which is
/// the package root, not the directory of the config file. A URL and an
/// absolute path outside the project give `None`. A pointer to a file of the
/// project outside `root`, such as `../../shared/*.graphql` in a workspace package,
/// gives a parent-relative pattern (`true`).
fn resolve_pointer(pointer: &str, root: &Path) -> Option<(String, bool)> {
    if pointer.contains("://") {
        return None;
    }
    let root = config_parser::lexical_normalize(root);
    let pointer_path = config_parser::path_from_config_string(pointer);
    let candidate = config_parser::lexical_normalize(&root.join(&pointer_path));
    if let Ok(relative) = candidate.strip_prefix(&root) {
        let pattern = config_parser::path_to_config_string(relative);
        return (!pattern.is_empty()).then_some((pattern, false));
    }
    // A leading `/` has no drive prefix on Windows, so check the text too.
    if pointer_path.is_absolute() || pointer.starts_with('/') {
        return super::config_modules::project_path_outside(&pointer_path, &root)
            .map(|pattern| (pattern, true));
    }
    config_parser::parent_relative_path(&candidate, &root).map(|pattern| (pattern, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matches(patterns: &[&str], name: &str) -> bool {
        patterns.iter().any(|pattern| {
            globset::Glob::new(pattern).is_ok_and(|glob| glob.compile_matcher().is_match(name))
        })
    }

    #[test]
    fn named_and_commonjs_codegen_configs_are_config_files() {
        assert!(matches(CONFIG_PATTERNS, "codegen.cjs"));
        assert!(matches(CONFIG_PATTERNS, "codegen-metadata.cjs"));
        assert!(matches(CONFIG_PATTERNS, "codegen.ts"));
        assert!(matches(ALWAYS_USED, "codegen-admin.cjs"));
        assert!(!matches(CONFIG_PATTERNS, "codegen-utils.md"));
    }

    #[test]
    fn documents_globs_are_entry_patterns() {
        let source = r"
            module.exports = {
              schema: 'http://localhost:3000/graphql',
              documents: [
                './src/modules/**/graphql/**/*.ts',
                '!./src/generated/**',
              ],
              generates: {},
            };
        ";
        let result = GraphqlCodegenPlugin.resolve_fixture(
            std::path::Path::new("codegen.cjs"),
            source,
            std::path::Path::new("/project"),
        );
        let patterns: Vec<&str> = result
            .entry_patterns
            .iter()
            .map(|rule| rule.pattern.as_str())
            .collect();
        assert_eq!(patterns, vec!["src/modules/**/graphql/**/*.ts"]);
        assert!(!result.replace_entry_patterns);
    }

    #[test]
    fn single_documents_string_is_an_entry_pattern() {
        let source = "module.exports = { documents: 'src/**/*.graphql' };";
        let result = GraphqlCodegenPlugin.resolve_fixture(
            std::path::Path::new("codegen.cjs"),
            source,
            std::path::Path::new("/project"),
        );
        assert_eq!(result.entry_patterns.len(), 1);
    }

    fn rules(config_path: &str, root: &str, source: &str) -> Vec<(String, Vec<String>, bool)> {
        let mut rules: Vec<_> = GraphqlCodegenPlugin
            .resolve_fixture(
                std::path::Path::new(config_path),
                source,
                std::path::Path::new(root),
            )
            .entry_patterns
            .into_iter()
            .map(|rule| (rule.pattern, rule.exclude_globs, rule.parent_relative))
            .collect();
        rules.sort();
        rules
    }

    fn patterns(source: &str) -> Vec<String> {
        rules("/project/codegen.ts", "/project", source)
            .into_iter()
            .map(|(pattern, _, _)| pattern)
            .collect()
    }

    #[test]
    fn output_level_documents_and_schema_are_entry_patterns() {
        let source = r"
            const config = {
              schema: 'schema.graphql',
              generates: {
                'src/gql/': { preset: 'client', documents: ['src/**/*.graphql'] },
                'server/gql.ts': { documents: 'server/**/*.gql', schema: 'server/schema.graphqls' },
                'schema.ts': { plugins: ['typescript'] },
              },
            };
            export default config;
        ";
        assert_eq!(
            patterns(source),
            vec![
                "schema.graphql",
                "server/**/*.gql",
                "server/schema.graphqls",
                "src/**/*.graphql",
            ]
        );
    }

    #[test]
    fn wrapped_outputs_and_pointer_maps_are_read() {
        let source = r"
            export default {
              generates: {
                'a/': { documents: { 'a/**/*.graphql': { noRequire: true } } } as const,
                'b/': ({ documents: [{ 'b/*.graphql': {} }, 'c/*.graphql'] }) satisfies object,
              },
            };
        ";
        assert_eq!(
            patterns(source),
            vec!["a/**/*.graphql", "b/*.graphql", "c/*.graphql"]
        );
    }

    #[test]
    fn negated_pointers_exclude_files_of_their_scope() {
        let source = r"
            export default {
              documents: ['!**/*.generated.graphql'],
              generates: {
                'src/gql/': { documents: ['src/**/*.graphql', '!src/gql/**'] },
              },
            };
        ";
        let rules = rules("/project/codegen.ts", "/project", source);
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].0, "src/**/*.graphql");
        assert_eq!(rules[0].1, vec!["src/gql/**", "**/*.generated.graphql"]);
    }

    #[test]
    fn schema_credit_skips_urls_and_non_graphql_files() {
        let source = r"
            export default {
              schema: ['https://api.example.com/graphql', 'schema.json', 'src/schema.ts', 'a.graphql'],
              generates: { 'out/': { schema: { 'https://api.example.com/graphql': {} } } },
            };
        ";
        assert_eq!(patterns(source), vec!["a.graphql"]);
    }

    #[test]
    fn pointers_resolve_from_the_root_not_the_config_directory() {
        let source = "export default { schema: './schema.graphql', documents: 'src/*.graphql' };";
        assert_eq!(
            rules("/project/tools/codegen.ts", "/project", source)
                .into_iter()
                .map(|(pattern, _, _)| pattern)
                .collect::<Vec<_>>(),
            vec!["schema.graphql", "src/*.graphql"]
        );
    }

    #[test]
    fn pointers_above_the_root_are_parent_relative() {
        let source = r"
            export default {
              generates: {
                'src/gql/': {
                  documents: ['../../shared/queries/*.graphql', '/outside/*.graphql'],
                  schema: '/repo/packages/app/schema.graphql',
                },
              },
            };
        ";
        assert_eq!(
            rules(
                "/repo/packages/app/codegen.ts",
                "/repo/packages/app",
                source
            ),
            vec![
                (
                    "../../shared/queries/*.graphql".to_string(),
                    Vec::new(),
                    true
                ),
                ("schema.graphql".to_string(), Vec::new(), false),
            ]
        );
    }
}
