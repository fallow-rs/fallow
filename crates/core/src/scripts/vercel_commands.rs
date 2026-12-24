//! The commands of a Vercel project config, `vercel.json` or `vercel.ts`.
//!
//! Vercel runs these commands in the directory of the config, as it runs a
//! `package.json` script.

use std::path::Path;

use oxc_ast::ast::{BindingPattern, Declaration, ObjectExpression, Program, Statement};

use fallow_config::ResolvedConfig;

use crate::discover::project_read::read_project_file;
use crate::plugins::config_parser;

/// The command that only `vercel dev` runs.
const DEV_COMMAND: &str = "devCommand";

/// The config fields that hold a shell command.
const COMMAND_FIELDS: &[&str] = &[
    "ignoreCommand",
    "installCommand",
    "buildCommand",
    DEV_COMMAND,
];

/// The files that hold a project config. Vercel accepts one of them.
const CONFIG_FILES: &[&str] = &[
    "vercel.json",
    "vercel.ts",
    "vercel.mts",
    "vercel.js",
    "vercel.mjs",
    "vercel.cjs",
];

/// The commands of the Vercel config in `dir`, each with its field name.
/// Production mode leaves out the command of `vercel dev`. A config that
/// `ignorePatterns` excludes gives nothing.
pub(super) fn config_commands(config: &ResolvedConfig, dir: &Path) -> Vec<(String, String)> {
    let production = config.production();
    let is_ignored = |path: &Path| {
        path.strip_prefix(&config.root)
            .is_ok_and(|relative| config.ignore_patterns.is_match(relative))
    };
    CONFIG_FILES
        .iter()
        .map(|name| dir.join(name))
        .find_map(|path| {
            // Most packages have no such file, and a glob match costs more
            // than the failed read.
            let source = read_project_file(dir, &path)?;
            if is_ignored(&path) {
                return None;
            }
            config_parser::extract_from_source(&source, &path, |program| {
                find_config(program).map(|config| commands(config, production))
            })
        })
        .unwrap_or_default()
}

fn commands(config: &ObjectExpression<'_>, production: bool) -> Vec<(String, String)> {
    COMMAND_FIELDS
        .iter()
        .filter(|field| !production || **field != DEV_COMMAND)
        .filter_map(|field| {
            let command = config_parser::property_expr(config, field)
                .and_then(config_parser::expression_to_command)?;
            Some(((*field).to_owned(), command))
        })
        .collect()
}

/// The default export, or the `config` export that the Vercel documentation
/// uses for `vercel.ts`.
fn find_config<'a>(program: &'a Program<'a>) -> Option<&'a ObjectExpression<'a>> {
    config_parser::find_config_object(program).or_else(|| {
        let local = exported_config_binding(program)?;
        config_parser::find_exported_init(program, Some(local))
            .and_then(config_parser::object_expression)
    })
}

/// The local name of the export `config`.
fn exported_config_binding<'a>(program: &'a Program<'a>) -> Option<&'a str> {
    program.body.iter().find_map(|statement| match statement {
        Statement::ExportDeclaration(export) => {
            match &export.declaration {
                Declaration::VariableDeclaration(variable) => variable
                    .declarations
                    .iter()
                    .find_map(|item| match &item.id {
                        BindingPattern::BindingIdentifier(id) if id.name == "config" => {
                            Some(id.name.as_str())
                        }
                        _ => None,
                    }),
                _ => None,
            }
        }
        Statement::ExportNamedDeclaration(export) => export
            .specifiers
            .iter()
            .find(|specifier| specifier.exported.name() == "config")
            .map(|specifier| specifier.local.name().as_str()),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commands_in(dir: &Path, production: bool, ignored: &[&str]) -> Vec<(String, String)> {
        let config = fallow_config::FallowConfig {
            ignore_patterns: ignored.iter().map(|&pattern| pattern.to_owned()).collect(),
            production: production.into(),
            ..Default::default()
        }
        .resolve(
            dir.to_path_buf(),
            fallow_config::OutputFormat::Human,
            1,
            true,
            true,
            None,
        );
        config_commands(&config, &config.root)
    }

    #[test]
    fn command_fields_of_each_config_form_are_read() {
        for (file, source) in [
            (
                "vercel.json",
                r#"{ "ignoreCommand": "node skip.js", "buildCommand": null, "devCommand": "node dev.js", "crons": [{ "path": "/x" }] }"#,
            ),
            (
                "vercel.ts",
                "export const config: VercelConfig = { ignoreCommand: 'node skip.js' as const, devCommand: 'node dev.js' };",
            ),
            (
                "vercel.ts",
                "const config = { ignoreCommand: 'node old.js' };
                const actual = { ignoreCommand: 'node skip.js', devCommand: 'node dev.js' };
                export { actual as config };",
            ),
        ] {
            let temp = tempfile::tempdir().expect("tempdir");
            std::fs::write(temp.path().join(file), source).expect("write config");
            let ignore = ("ignoreCommand".to_owned(), "node skip.js".to_owned());
            let dev = ("devCommand".to_owned(), "node dev.js".to_owned());
            assert_eq!(
                commands_in(temp.path(), false, &[]),
                [ignore.clone(), dev],
                "{source}"
            );
            assert_eq!(commands_in(temp.path(), true, &[]), [ignore], "{source}");
            assert!(commands_in(temp.path(), false, &["vercel.*"]).is_empty());
        }
    }
}
