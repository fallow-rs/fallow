//! Kysely plugin.
//!
//! Detects Kysely projects and marks config and migration files as always used.
//! Credits the `up` and `down` exports of migration files. Reads the migration
//! and seed folders from the config of `kysely-ctl`.

use super::{Plugin, PluginResult, UsedExportRule, config_parser};

const ENABLERS: &[&str] = &["kysely", "kysely-ctl"];

const ENTRY_PATTERNS: &[&str] = &["migrations/**/*.{ts,js}", "src/migrations/**/*.{ts,js}"];

const CONFIG_PATTERNS: &[&str] = &[
    "kysely.config.{js,cjs,mjs,ts,mts,cts}",
    ".config/kysely.config.{js,cjs,mjs,ts,mts,cts}",
];

const TOOLING_DEPENDENCIES: &[&str] = &["kysely", "kysely-ctl"];

/// The files that a Kysely migration folder can hold. A `migrationFolder` can
/// sit anywhere, so the rule matches a `migrations` folder at any depth.
const MIGRATION_FILES: &str = "**/migrations/*.{ts,js,mts,mjs,cts,cjs}";

/// The exports that Kysely reads from each migration file.
const MIGRATION_EXPORTS: &[&str] = &["up", "down"];

/// A folder that `kysely-ctl` reads: its config path, its default name and the
/// exports of its files.
struct Folder {
    config_path: [&'static str; 2],
    default_name: &'static str,
    exports: &'static [&'static str],
}

const FOLDERS: &[Folder] = &[
    Folder {
        config_path: ["migrations", "migrationFolder"],
        default_name: "migrations",
        exports: MIGRATION_EXPORTS,
    },
    Folder {
        config_path: ["seeds", "seedFolder"],
        default_name: "seeds",
        exports: &["seed"],
    },
];

define_plugin! {
    struct KyselyPlugin => "kysely",
    enablers: ENABLERS,
    entry_patterns: ENTRY_PATTERNS,
    config_patterns: CONFIG_PATTERNS,
    always_used: CONFIG_PATTERNS,
    tooling_dependencies: TOOLING_DEPENDENCIES,
    used_exports: [(MIGRATION_FILES, MIGRATION_EXPORTS)],
    resolve_config(ast, root) {
        let mut result = PluginResult::default();
        super::add_import_referenced_dependencies(&mut result, ast);
        // The tool resolves a folder from the directory of the config file.
        // Only a default folder is a sibling of `.config`.
        let is_in_dot_config = ast
            .path
            .parent()
            .is_some_and(|dir| dir.ends_with(".config"));
        for folder in FOLDERS {
            let [section, _] = folder.config_path;
            // A custom provider, migrator or seeder reads no folder.
            if ast
                .object_keys(&[section])
                .iter()
                .any(|key| matches!(key.as_str(), "provider" | "migrator" | "seeder"))
            {
                continue;
            }
            let configured = ast.string(&folder.config_path);
            let path = configured.clone().unwrap_or_else(|| {
                let parent = if is_in_dot_config { "../" } else { "" };
                format!("{parent}{}", folder.default_name)
            });
            let resolve = |path: &str| {
                config_parser::normalize_filesystem_config_path(path, ast.path, root)
            };
            let Some(mut dir) = resolve(&path) else {
                continue;
            };
            // Older versions of the tool resolve a folder from the parent of
            // `.config`.
            if is_in_dot_config
                && configured.is_some()
                && !crate::discover::project_read::is_probed_dir_if_cached(&root.join(&dir))
                && let Some(sibling) = resolve(&format!("../{path}"))
                    .filter(|sibling| crate::discover::project_read::is_probed_dir_if_cached(&root.join(sibling)))
            {
                dir = sibling;
            }
            let extensions = if ast.boolean(&[section, "allowJS"]) == Some(true) {
                "*.{ts,mts,cts,js,mjs,cjs}"
            } else {
                "*.{ts,mts,cts}"
            };
            let files = fallow_config::glob_validation::literal_dir_glob(&dir, extensions);
            result.push_entry_pattern(files.clone());
            result
                .used_exports
                .push(UsedExportRule::new(files, folder.exports.iter().copied()));
        }
        result
    }
}
