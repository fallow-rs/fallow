//! The type tests of Vitest: the files of `test.typecheck.include`.
//!
//! Vitest globs the type tests below `test.dir`, else below the Vitest root.
//! `test.exclude` does not apply to them. A config `typecheck.include`
//! replaces the default include. Vitest passes a `--typecheck` flag only to
//! a config without `test.projects`. An inline project or a project config
//! file does not receive it.

use std::path::{Path, PathBuf};

use oxc_ast::ast::{Expression, ObjectExpression};

use super::script_flags::TypecheckCommand;
use super::{
    PluginResult, VITEST_DEFAULT_TYPECHECK_INCLUDE, lexical_join, push_vitest_include_entries,
};
use crate::plugins::config_parser;

/// What enables the type tests of a config.
#[derive(Clone, PartialEq, Eq)]
pub(super) enum TypecheckSwitch {
    /// Only the config: `test.typecheck.enabled`.
    Config,
    /// A `--typecheck` flag of the command. It overrides `enabled: false`.
    /// The `--typecheck.include` globs of the commands replace the include
    /// of the config. Empty when no command sets them.
    Flag { include: Vec<String> },
}

/// The type test globs of one config. Vitest runs the files of
/// `test.typecheck.include` when `test.typecheck.enabled` is true, or when a
/// script passes `--typecheck`. A config that sets that include therefore
/// gives its globs without `enabled`. A config that sets only `enabled: true`
/// gives the default include. `enabled: false` selects no file, unless the
/// flag enables the type tests. An empty include selects no file.
pub(super) fn typecheck_includes(
    source: &str,
    config_path: &Path,
    switch: &TypecheckSwitch,
) -> Vec<String> {
    // Vitest passes the flag to no test project, and a config with
    // `test.projects` runs only its projects.
    let flag = match switch {
        TypecheckSwitch::Flag { include } if !declares_projects(source, config_path) => {
            if !include.is_empty() {
                return include.clone();
            }
            true
        }
        _ => false,
    };
    if !flag && !source.contains("typecheck") {
        return Vec::new();
    }
    let selects_nothing = config_parser::extract_from_source(source, config_path, |program| {
        let typecheck = config_parser::find_config_object(program)
            .and_then(|config| config_parser::property_object(config, "test"))
            .and_then(|test| config_parser::property_object(test, "typecheck"))?;
        let disabled = !flag
            && config_parser::property_expr(typecheck, "enabled")
                .is_some_and(config_parser::is_disabled_expression);
        let empty_include = config_parser::property_expr(typecheck, "include")
            .and_then(config_parser::array_expression)
            .is_some_and(|include| include.elements.is_empty());
        Some(disabled || empty_include)
    });
    if selects_nothing == Some(true) {
        return Vec::new();
    }
    let includes = config_parser::extract_config_string_array(
        source,
        config_path,
        &["test", "typecheck", "include"],
    );
    if !includes.is_empty() {
        return includes;
    }
    if flag
        || config_parser::extract_config_truthy_bool_or_object(
            source,
            config_path,
            &["test", "typecheck", "enabled"],
        )
    {
        return vec![VITEST_DEFAULT_TYPECHECK_INCLUDE.to_string()];
    }
    Vec::new()
}

/// The `test.typecheck` values of one inline project or of its base config.
#[derive(Clone, Default)]
pub(super) struct ProjectTypecheck {
    /// `typecheck.enabled`. `None` when the config does not set it.
    enabled: Option<bool>,
    /// The `typecheck.include` globs. `None` when the config does not set
    /// them.
    include: Option<Vec<String>>,
}

impl ProjectTypecheck {
    pub(super) fn read(test: Option<&ObjectExpression<'_>>) -> Self {
        let Some(typecheck) =
            test.and_then(|test| config_parser::property_object(test, "typecheck"))
        else {
            return Self::default();
        };
        let enabled = config_parser::property_expr(typecheck, "enabled").and_then(|value| {
            if config_parser::is_disabled_expression(value) {
                Some(false)
            } else if let Expression::BooleanLiteral(boolean) = value {
                Some(boolean.value)
            } else {
                None
            }
        });
        let include = config_parser::property_expr(typecheck, "include").and_then(|value| {
            if config_parser::array_expression(value).is_some() {
                Some(config_parser::expression_to_string_or_array(value))
            } else {
                config_parser::expression_to_string(value).map(|glob| vec![glob])
            }
        });
        Self { enabled, include }
    }

    /// Apply `self` over `base`, as Vite `mergeConfig` merges a project over
    /// its base: the include arrays concatenate, and an own `enabled`
    /// replaces the base value.
    pub(super) fn over(self, base: &Self) -> Self {
        let include = match (base.include.as_ref(), self.include) {
            (Some(base), Some(own)) => Some(base.iter().cloned().chain(own).collect()),
            (base, own) => own.or_else(|| base.cloned()),
        };
        Self {
            enabled: self.enabled.or(base.enabled),
            include,
        }
    }

    /// The type test globs of the project, with the same rules as
    /// [`typecheck_includes`] for a config file.
    pub(super) fn include(&self) -> Vec<String> {
        match (self.enabled, &self.include) {
            (Some(false), _) | (None, None) => Vec::new(),
            (_, Some(include)) => include.clone(),
            (Some(true), None) => vec![VITEST_DEFAULT_TYPECHECK_INCLUDE.to_string()],
        }
    }
}

/// The names of the config files that Vitest finds without `--config`, in
/// the order in which it tries them.
const VITEST_LOOKUP_CONFIGS: &[&str] = &[
    "vitest.config.ts",
    "vitest.config.mts",
    "vitest.config.cts",
    "vitest.config.js",
    "vitest.config.mjs",
    "vitest.config.cjs",
    "vite.config.ts",
    "vite.config.mts",
    "vite.config.cts",
    "vite.config.js",
    "vite.config.mjs",
    "vite.config.cjs",
];

/// The config that Vitest loads without `--config` when it runs in `dir`.
/// Vitest does not look in the parent directories.
fn found_config(dir: &Path) -> Option<PathBuf> {
    VITEST_LOOKUP_CONFIGS
        .iter()
        .map(|name| dir.join(name))
        .find(|path| path.is_file())
}

/// Each Vitest command with a type test flag in the scripts of the
/// `package.json` in `dir`.
fn flag_commands(dir: &Path, project_root: &Path) -> Vec<TypecheckCommand> {
    let Some(manifest) =
        crate::discover::project_read::read_project_file(project_root, &dir.join("package.json"))
    else {
        return Vec::new();
    };
    if !manifest.contains("typecheck") {
        return Vec::new();
    }
    let Ok(manifest) = serde_json::from_str::<serde_json::Value>(&manifest) else {
        return Vec::new();
    };
    manifest
        .get("scripts")
        .and_then(serde_json::Value::as_object)
        .into_iter()
        .flat_map(|scripts| scripts.values())
        .filter_map(serde_json::Value::as_str)
        .filter(|script| script.contains("typecheck"))
        .flat_map(super::script_flags::vitest_typecheck_commands)
        .collect()
}

/// Whether a package script in `run_dir` runs Vitest with `config_path` and a
/// flag that enables the type tests. The script uses the config of its
/// `--config` argument, else the config that Vitest finds in `run_dir`.
pub(super) fn script_switch(
    config_path: &Path,
    run_dir: &Path,
    project_root: &Path,
) -> TypecheckSwitch {
    let config_path = lexical_join(run_dir, &config_path.to_string_lossy());
    let selected: Vec<TypecheckCommand> = flag_commands(run_dir, project_root)
        .into_iter()
        .filter(|command| match command.config_args.first() {
            Some(config) => lexical_join(run_dir, config) == config_path,
            None => found_config(run_dir).is_some_and(|found| found == config_path),
        })
        .collect();
    if selected.is_empty() {
        return TypecheckSwitch::Config;
    }
    // A command without `--typecheck.include` runs the include of the
    // config, so the config include stays.
    let include = if selected.iter().any(|command| command.include.is_empty()) {
        Vec::new()
    } else {
        selected
            .into_iter()
            .flat_map(|command| command.include)
            .collect()
    };
    TypecheckSwitch::Flag { include }
}

/// Register the default type tests of a package script in `root` that runs
/// Vitest with a type test flag and without a config. The config path of
/// the plugin registers the type tests of a script that uses a config.
pub(super) fn add_configless_type_tests(result: &mut PluginResult, scripts: &[&str], root: &Path) {
    let configless: Vec<TypecheckCommand> = scripts
        .iter()
        .filter(|script| script.contains("typecheck"))
        .flat_map(|script| super::script_flags::vitest_typecheck_commands(script))
        .filter(|command| command.config_args.is_empty())
        .collect();
    if configless.is_empty() || found_config(root).is_some() {
        return;
    }
    // A replacing config of the plugin keeps these patterns.
    result.accumulate_config_entry_patterns = true;
    for command in configless {
        if command.include.is_empty() {
            push_vitest_include_entries(result, &[VITEST_DEFAULT_TYPECHECK_INCLUDE], "", root);
        } else {
            push_vitest_include_entries(result, &command.include, "", root);
        }
    }
}

/// Whether the config sets `test.projects` to a value other than
/// `undefined`.
fn declares_projects(source: &str, config_path: &Path) -> bool {
    source.contains("projects")
        && config_parser::extract_from_source(source, config_path, |program| {
            config_parser::find_config_object(program)
                .and_then(|config| config_parser::property_object(config, "test"))
                .and_then(|test| config_parser::property_expr(test, "projects"))
                .filter(|projects| !projects.is_undefined())
                .map(|_| ())
        })
        .is_some()
}
