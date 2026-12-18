//! Knex.js query builder plugin.
//!
//! Detects Knex projects and marks migration and seed files as entry points.
//! Reads `migrations.directory` and `seeds.directory` from the knexfile, also
//! in each environment block.

use std::path::Path;

use oxc_ast::ast::{Expression, ObjectExpression, ObjectPropertyKind};

use super::{Plugin, PluginResult, config_parser};

const ENABLERS: &[&str] = &["knex"];

const ENTRY_PATTERNS: &[&str] = &[
    "migrations/**/*.{ts,js,mjs,cjs}",
    "seeds/**/*.{ts,js,mjs,cjs}",
];

const CONFIG_PATTERNS: &[&str] = &["knexfile.{ts,js,mjs,cjs,mts,cts}"];

const ALWAYS_USED: &[&str] = CONFIG_PATTERNS;

const TOOLING_DEPENDENCIES: &[&str] = &["knex"];

/// The sections of a knex config that name directories with files to run.
const DIRECTORY_SECTIONS: &[&str] = &["migrations", "seeds"];

/// The extensions of the files in a configured directory when the section has
/// no static `loadExtensions`.
const DEFAULT_EXTENSIONS: &[&str] = &["ts", "js", "mjs", "cjs"];

define_plugin! {
    struct KnexPlugin => "knex",
    enablers: ENABLERS,
    entry_patterns: ENTRY_PATTERNS,
    config_patterns: CONFIG_PATTERNS,
    always_used: ALWAYS_USED,
    tooling_dependencies: TOOLING_DEPENDENCIES,
    resolve_config(config_path, source, root) {
        let mut result = PluginResult::default();
        result.extend_entry_patterns(configured_entry_patterns(source, config_path, root));
        result
    }
}

/// The entry patterns of the directories that the knexfile names. A knexfile
/// holds one config, or one config for each environment.
fn configured_entry_patterns(source: &str, config_path: &Path, root: &Path) -> Vec<String> {
    config_parser::extract_from_source(source, config_path, |program| {
        let config = config_parser::find_config_object(program)?;
        let environments = config
            .properties
            .iter()
            .filter_map(|property| match property {
                ObjectPropertyKind::ObjectProperty(property) => {
                    config_parser::object_expression(&property.value)
                }
                ObjectPropertyKind::SpreadProperty(_) => None,
            });
        let mut patterns = Vec::new();
        for config in std::iter::once(config).chain(environments) {
            for section in DIRECTORY_SECTIONS {
                if let Some(section) = config_parser::property_object(config, section) {
                    push_section_patterns(section, config_path, root, &mut patterns);
                }
            }
        }
        Some(patterns)
    })
    .unwrap_or_default()
}

/// Add one pattern for each directory of a `migrations` or `seeds` section.
/// The knex CLI changes to the directory of the knexfile, so a relative path
/// starts there.
fn push_section_patterns(
    section: &ObjectExpression<'_>,
    config_path: &Path,
    root: &Path,
    patterns: &mut Vec<String>,
) {
    let Some(directory) = config_parser::property_expr(section, "directory") else {
        return;
    };
    let extensions = config_parser::property_expr(section, "loadExtensions")
        .and_then(static_extensions)
        .unwrap_or_else(|| DEFAULT_EXTENSIONS.iter().map(ToString::to_string).collect())
        .join(",");
    for directory in config_parser::expression_to_path_values(directory) {
        let Some(directory) =
            config_parser::normalize_filesystem_config_path(directory, config_path, root)
        else {
            continue;
        };
        let pattern = format!("{}/**/*.{{{extensions}}}", globset::escape(&directory));
        if !patterns.contains(&pattern) {
            patterns.push(pattern);
        }
    }
}

/// The extensions of a static `loadExtensions` array, without the dot. `None`
/// when an element is not static.
fn static_extensions(expr: &Expression<'_>) -> Option<Vec<String>> {
    let extensions = config_parser::array_expression(expr)?
        .elements
        .iter()
        .map(|element| {
            let extension = config_parser::expression_to_string(element.as_expression()?)?;
            Some(globset::escape(extension.strip_prefix('.')?))
        })
        .collect::<Option<Vec<_>>>()?;
    (!extensions.is_empty()).then_some(extensions)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patterns(source: &str) -> Vec<String> {
        configured_entry_patterns(
            source,
            Path::new("/project/knexfile.ts"),
            Path::new("/project"),
        )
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
                "deploy/migrations/**/*.{mjs}",
                "db/extra/**/*.{mjs}",
                "deploy/seeds/**/*.{ts,js,mjs,cjs}",
            ]
        );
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
                    seeds: { directory: "./db/seeds/production" },
                },
            };
            module.exports = config;
        "#;
        assert_eq!(
            patterns(source),
            [
                "db/migrations/**/*.{ts,js,mjs,cjs}",
                "db/seeds/production/**/*.{ts,js,mjs,cjs}",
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
}
