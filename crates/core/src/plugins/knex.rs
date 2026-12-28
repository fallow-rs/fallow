//! Knex.js query builder plugin.
//!
//! Detects Knex projects and marks migration and seed files as entry points.
//! Reads `migrations.directory` and `seeds.directory` from the knexfile, also
//! in each environment block.

use std::path::{Path, PathBuf};

use oxc_ast::ast::{Expression, ObjectExpression, ObjectPropertyKind, Program};

use super::{Plugin, PluginResult, config_parser};

const ENABLERS: &[&str] = &["knex"];

const ENTRY_PATTERNS: &[&str] = &[
    "migrations/**/*.{ts,js,mjs,cjs}",
    "seeds/**/*.{ts,js,mjs,cjs}",
];

const CONFIG_PATTERNS: &[&str] = &["knexfile.{ts,js,mjs,cjs,mts,cts}"];

const ALWAYS_USED: &[&str] = CONFIG_PATTERNS;

const TOOLING_DEPENDENCIES: &[&str] = &["knex"];

/// The sections of a knex config that name directories with files to run. The
/// name is also the default directory of the section.
const DIRECTORY_SECTIONS: &[&str] = &["migrations", "seeds"];

/// The source extensions that knex loads when a section has no
/// `loadExtensions`.
const DEFAULT_EXTENSIONS: &[&str] = &["js", "cjs", "ts"];

/// The extensions of a section whose `loadExtensions` is not static.
const UNKNOWN_EXTENSIONS: &[&str] = &["js", "cjs", "mjs", "ts", "cts", "mts"];

define_plugin! {
    struct KnexPlugin => "knex",
    enablers: ENABLERS,
    entry_patterns: ENTRY_PATTERNS,
    config_patterns: CONFIG_PATTERNS,
    always_used: ALWAYS_USED,
    tooling_dependencies: TOOLING_DEPENDENCIES,
    resolve_config(ast, root) {
        let mut result = PluginResult::default();
        result.extend_entry_patterns(configured_entry_patterns(ast, root));
        result
    }
}

/// The entry patterns of the directories that the knexfile names. A knexfile
/// holds one config, or one config for each environment.
fn configured_entry_patterns(
    ast: &config_parser::ParsedConfigAst<'_, '_>,
    root: &Path,
) -> Vec<String> {
    ast.read(|program| {
        let config = config_parser::find_config_object(program)?;
        let environments = config
            .properties
            .iter()
            .filter_map(|property| match property {
                ObjectPropertyKind::ObjectProperty(property) => {
                    config_parser::object_expression(&property.value)
                }
                ObjectPropertyKind::MethodProperty(_) | ObjectPropertyKind::SpreadProperty(_) => {
                    None
                }
            });
        let mut patterns = Vec::new();
        for config in std::iter::once(config).chain(environments) {
            for section in DIRECTORY_SECTIONS {
                if let Some(object) = config_parser::property_object(config, section) {
                    push_section_patterns(program, section, object, ast.path, root, &mut patterns);
                }
            }
        }
        Some(patterns)
    })
    .unwrap_or_default()
}

/// Add one pattern for each directory of the `migrations` or `seeds` section
/// `name`. With `--knexfile`, the knex CLI changes to the directory of the
/// knexfile, so a relative path starts there.
///
/// Knex loads the direct children of a directory. Only `seeds` has an option,
/// `recursive`, for the files below them.
fn push_section_patterns(
    program: &Program<'_>,
    name: &str,
    section: &ObjectExpression<'_>,
    config_path: &Path,
    root: &Path,
    patterns: &mut Vec<String>,
) {
    let extensions = load_extensions(section);
    if extensions.is_empty() {
        return;
    }
    let depth = if name == "seeds" && is_recursive(section) {
        "**/*"
    } else {
        "*"
    };
    let directories = match config_parser::property_expr(section, "directory") {
        Some(directory) => config_parser::expression_to_path_values_in_program(directory, program),
        None => vec![PathBuf::from(name)],
    };
    for directory in directories {
        let Some(prefix) = directory_prefix(&directory, config_path, root) else {
            continue;
        };
        for extension in &extensions {
            let pattern = format!("{prefix}{depth}.{extension}");
            if !patterns.contains(&pattern) {
                patterns.push(pattern);
            }
        }
    }
}

/// The glob text before the file name: the directory from the project root
/// with a slash, or an empty text for the project root. `None` for a directory
/// outside the project.
fn directory_prefix(directory: &Path, config_path: &Path, root: &Path) -> Option<String> {
    if let Some(relative) =
        config_parser::normalize_filesystem_config_path(directory, config_path, root)
    {
        return Some(format!("{}/", globset::escape(&relative)));
    }
    let base = config_path.parent()?;
    (config_parser::lexical_normalize(&base.join(directory)) == root).then(String::new)
}

/// True when the section can load files below the direct children. An option
/// that is not static counts as true.
fn is_recursive(section: &ObjectExpression<'_>) -> bool {
    match config_parser::property_expr(section, "recursive") {
        None => false,
        Some(Expression::BooleanLiteral(recursive)) => recursive.value,
        Some(_) => true,
    }
}

/// The extensions that a section loads, without the dot, as glob text. Knex
/// compares each value with `path.extname`, so a value without a dot, or with a
/// second dot, matches no file.
fn load_extensions(section: &ObjectExpression<'_>) -> Vec<String> {
    let owned = |extensions: &[&str]| extensions.iter().map(ToString::to_string).collect();
    let Some(value) = config_parser::property_expr(section, "loadExtensions") else {
        return owned(DEFAULT_EXTENSIONS);
    };
    let Some(extensions) = static_strings(value) else {
        return owned(UNKNOWN_EXTENSIONS);
    };
    extensions
        .iter()
        .filter_map(|extension| extension.strip_prefix('.'))
        .filter(|extension| !extension.is_empty() && !extension.contains(['.', '/']))
        .map(globset::escape)
        .collect()
}

/// The strings of an array. `None` when the value is not an array or when an
/// element is not static.
fn static_strings(expr: &Expression<'_>) -> Option<Vec<String>> {
    config_parser::array_expression(expr)?
        .elements
        .iter()
        .map(|element| config_parser::expression_to_string(element.as_expression()?))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patterns(source: &str) -> Vec<String> {
        config_parser::ParsedConfigAst::with(source, Path::new("/project/knexfile.ts"), |ast| {
            configured_entry_patterns(ast, Path::new("/project"))
        })
    }

    #[test]
    fn reads_directories_and_load_extensions() {
        let source = r#"
            import path from "node:path";
            export default {
                client: "sqlite3",
                migrations: {
                    directory: ["./deploy/migrations", path.join(__dirname, "/db", "/extra")],
                    loadExtensions: [".mjs"],
                },
                seeds: { directory: "deploy/seeds" },
            };
        "#;
        assert_eq!(
            patterns(source),
            [
                "deploy/migrations/*.mjs",
                "db/extra/*.mjs",
                "deploy/seeds/*.js",
                "deploy/seeds/*.cjs",
                "deploy/seeds/*.ts",
            ]
        );
    }

    #[test]
    fn reads_a_directory_joined_to_a_dirname_constant() {
        let source = r#"
            import path from "node:path";
            import { fileURLToPath } from "node:url";
            const dirname = path.dirname(fileURLToPath(import.meta.url));
            export default {
                client: "pg",
                migrations: { directory: path.join(dirname, "db/migrations"), loadExtensions: [".js"] },
            };
        "#;
        assert_eq!(patterns(source), ["db/migrations/*.js"]);
    }

    #[test]
    fn ignores_a_local_path_helper() {
        let source = r#"
            import path from "node:path";
            let folder = (x) => path.join(import.meta.dirname, "stale", x);
            folder = (x) => path.join(import.meta.dirname, "real", x);
            export default { client: "pg", migrations: { directory: folder("db") } };
        "#;
        assert!(patterns(source).is_empty(), "{:?}", patterns(source));
    }

    /// A helper lookup reads the top-level statements, so one lookup for each
    /// directory makes the work quadratic in the size of the config.
    #[test]
    fn many_directories_look_up_no_local_helper() {
        let statements = "setup();\n".repeat(200);
        let directories = r#"resolve("db"), "#.repeat(200);
        let source = format!(
            "import {{ resolve }} from \"node:path\";\n{statements}\
             export default {{ migrations: {{ directory: [{directories}], loadExtensions: [\".js\"] }} }};"
        );
        // A large source can parse on another thread, and the count is
        // thread-local, so the closure reads it.
        let (patterns, lookups) =
            config_parser::ParsedConfigAst::with(&source, Path::new("/repo/knexfile.js"), |ast| {
                config_parser::take_helper_lookups();
                let patterns = configured_entry_patterns(ast, Path::new("/repo"));
                (patterns, config_parser::take_helper_lookups())
            });
        assert_eq!(patterns, ["db/*.js"]);
        assert_eq!(lookups, 0);
    }

    #[test]
    fn reads_each_environment_block() {
        let source = r#"
            const migrations = { directory: "./db/migrations", loadExtensions: [ext] };
            const config: Record<string, Knex.Config> = {
                development: { client: "sqlite3", migrations },
                production: {
                    client: "pg",
                    migrations,
                    seeds: {
                        directory: "./db/seeds/production",
                        loadExtensions: [".ts"],
                        recursive: true,
                    },
                },
            };
            module.exports = config;
        "#;
        assert_eq!(
            patterns(source),
            [
                "db/migrations/*.js",
                "db/migrations/*.cjs",
                "db/migrations/*.mjs",
                "db/migrations/*.ts",
                "db/migrations/*.cts",
                "db/migrations/*.mts",
                "db/seeds/production/**/*.ts",
            ]
        );
    }

    #[test]
    fn skips_a_directory_outside_the_project_and_a_dynamic_directory() {
        let source = r#"
            module.exports = {
                migrations: { directory: "../other/migrations" },
                seeds: { directory: process.env.SEEDS },
            };
        "#;
        assert!(patterns(source).is_empty(), "{:?}", patterns(source));
    }

    #[test]
    fn uses_the_default_directory_and_the_project_root() {
        let source = r#"
            module.exports = {
                migrations: { loadExtensions: [".mts"] },
                seeds: { directory: ".", loadExtensions: [".mjs", "ts"] },
            };
        "#;
        assert_eq!(patterns(source), ["migrations/*.mts", "*.mjs"]);
        let empty = r#"module.exports = { seeds: { directory: "db", loadExtensions: [] } };"#;
        assert!(patterns(empty).is_empty(), "{:?}", patterns(empty));
    }
}
