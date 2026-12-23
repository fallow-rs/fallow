//! The database schema files of `@nuxthub/core`.
//!
//! The module builds the schema from the files in `server/db/` of the app and
//! of its layers, and no source file has to import them (issue #7211). It does
//! this only when the `hub.db` option selects a dialect. A file with the name
//! of another dialect, such as `schema.mysql.ts`, stays out of the schema.

use std::path::Path;

use oxc_ast::ast::Expression;

use super::module_files::{LayerDirs, ModuleOptions, add_files};
use super::{PluginResult, config_parser};

const DIALECTS: &[&str] = &["postgresql", "sqlite", "mysql"];

/// The value of the `db` option.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Database {
    Off,
    Dialect(String),
    /// The option has a value that is not static.
    Unreadable,
}

/// The `db` option of one `hub` object. `None` when the object does not have it.
pub(super) struct DatabaseOption(Option<Database>);

pub(super) fn options() -> ModuleOptions<DatabaseOption> {
    ModuleOptions::new("@nuxthub/core", "hub", |options| {
        DatabaseOption(read_database(options))
    })
}

fn read_database(options: &Expression<'_>) -> Option<Database> {
    let Some(options) = config_parser::object_expression(options) else {
        return Some(Database::Unreadable);
    };
    let Some(database) = config_parser::find_property(options, "db") else {
        return config_parser::has_spread(options).then_some(Database::Unreadable);
    };
    let value = database.value.get_inner_expression();
    if config_parser::is_disabled_expression(value) {
        return Some(Database::Off);
    }
    let dialect = match value {
        Expression::ObjectExpression(database) => config_parser::find_property(database, "dialect")
            .and_then(|dialect| config_parser::expression_to_string(&dialect.value)),
        value => config_parser::expression_to_string(value),
    };
    Some(dialect.map_or(Database::Unreadable, Database::Dialect))
}

pub(super) fn add_entries(
    result: &mut PluginResult,
    options: &ModuleOptions<DatabaseOption>,
    layers: &[LayerDirs],
    root: &Path,
) {
    for variant in options.variants() {
        let dialects = match variant.into_iter().find_map(|option| option.0.as_ref()) {
            None | Some(Database::Off) => continue,
            Some(Database::Dialect(dialect)) => vec![dialect.as_str()],
            Some(Database::Unreadable) => DIALECTS.to_vec(),
        };
        let excluded: Vec<String> = DIALECTS
            .iter()
            .filter(|dialect| !dialects.contains(dialect))
            .map(|dialect| format!("db/schema/*.{dialect}.ts"))
            .collect();
        for server_dir in layers.iter().flat_map(|layer| &layer.server_dirs) {
            add_files(result, root, server_dir, "db/schema.ts", &[], &["*"]);
            for dialect in &dialects {
                let files = format!("db/schema.{dialect}.ts");
                add_files(result, root, server_dir, &files, &[], &["*"]);
            }
            add_files(
                result,
                root,
                server_dir,
                "db/schema/*.ts",
                &excluded,
                &["*"],
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::NuxtPlugin;
    use crate::plugins::Plugin;

    fn schema_files(options: &str) -> Vec<(String, Vec<String>)> {
        let temp = tempfile::tempdir().expect("project");
        let source = format!(
            "export default defineNuxtConfig({{ modules: ['@nuxthub/core'], {options} }});\n"
        );
        NuxtPlugin
            .resolve_fixture(&temp.path().join("nuxt.config.ts"), &source, temp.path())
            .entry_patterns
            .into_iter()
            .map(|rule| (rule.pattern, rule.exclude_globs))
            .collect()
    }

    #[test]
    fn the_dialect_selects_the_schema_files() {
        let sqlite = [
            ("server/db/schema.ts".to_string(), vec![]),
            ("server/db/schema.sqlite.ts".to_string(), vec![]),
            (
                "server/db/schema/*.ts".to_string(),
                vec![
                    "server/db/schema/*.postgresql.ts".to_string(),
                    "server/db/schema/*.mysql.ts".to_string(),
                ],
            ),
        ];
        assert_eq!(schema_files("hub: { db: 'sqlite' }"), sqlite);
        assert_eq!(
            schema_files("hub: { db: { dialect: 'sqlite', driver: 'd1' } }"),
            sqlite
        );
        let every_dialect = schema_files("hub: { db: process.env.DB }");
        assert!(every_dialect.contains(&("server/db/schema.mysql.ts".to_string(), vec![])));
        assert!(every_dialect.contains(&("server/db/schema/*.ts".to_string(), vec![])));
    }

    #[test]
    fn a_hub_without_a_database_has_no_schema_files() {
        assert_eq!(schema_files("hub: { kv: true }"), []);
        assert_eq!(schema_files("hub: { db: false }"), []);
    }

    /// A module that the config imports has no name in `modules`, so the `hub`
    /// key and the manifest show that it is NuxtHub.
    #[test]
    fn an_imported_module_needs_a_declared_package() {
        let has_schema = |dependency: &str| {
            let temp = tempfile::tempdir().expect("project");
            std::fs::write(
                temp.path().join("package.json"),
                format!(r#"{{ "dependencies": {{ "{dependency}": "*" }} }}"#),
            )
            .expect("manifest");
            let result = NuxtPlugin.resolve_fixture(
                &temp.path().join("nuxt.config.ts"),
                "import hub from '../src/module';\n\
                 export default defineNuxtConfig({ modules: [hub], hub: { db: 'sqlite' } });\n",
                temp.path(),
            );
            !result.entry_patterns.is_empty()
        };
        assert!(has_schema("@nuxthub/core"));
        assert!(!has_schema("other"));
    }

    #[test]
    fn a_database_of_one_environment_has_schema_files() {
        let files = schema_files("hub: { kv: true }, $production: { hub: { db: 'mysql' } }");
        assert!(files.contains(&("server/db/schema.mysql.ts".to_string(), vec![])));
    }
}
