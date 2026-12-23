//! Cucumber plugin.
//!
//! Detects Cucumber BDD projects and marks step definitions as entry points.
//! Reads each profile of the config for the support files in `import` and
//! `require`, and for the modules in `requireModule`, `loader`, `format` and
//! `plugin`.

use std::path::Path;

use oxc_ast::ast::{
    Declaration, Expression, ObjectExpression, ObjectPropertyKind, Program, Statement,
};

use super::config_modules::{config_dir, credit_module, read_data_config, tool_dir};
use super::config_parser::{self, ParsedConfigAst};
use super::module_request::has_glob_syntax;
use super::{PathRule, Plugin, PluginResult};

const ENABLERS: &[&str] = &["@cucumber/cucumber"];

const ENTRY_PATTERNS: &[&str] = &[
    "features/**/*.{ts,js}",
    "**/*.steps.{ts,js}",
    "step_definitions/**/*.{ts,js}",
    "support/**/*.{ts,js}",
    DEFAULT_MODULE_PATTERN,
];

/// The other support files that cucumber-js loads when a profile names none.
const DEFAULT_MODULE_PATTERN: &str = "features/**/*.{mjs,cjs}";

const CONFIG_PATTERNS: &[&str] = &["cucumber.{js,cjs,mjs,json,yaml,yml}"];

const ALWAYS_USED: &[&str] = &[
    "cucumber.{js,cjs,mjs,ts}",
    "cucumber.config.{js,cjs,mjs,ts}",
    ".cucumber.{js,yml}",
];

/// cucumber-js reads the default export as the default profile and each
/// named export as a named profile.
const CONFIG_FILE_EXPORTS: &[(&str, &[&str])] = &[
    ("cucumber.{js,cjs,mjs,ts}", &["*"]),
    ("cucumber.config.{js,cjs,mjs,ts}", &["*"]),
];

const TOOLING_DEPENDENCIES: &[&str] = &["@cucumber/cucumber"];

/// The formatters that are part of cucumber-js.
const BUILTIN_FORMATTERS: &[&str] = &[
    "html",
    "json",
    "junit",
    "message",
    "pretty",
    "progress",
    "progress-bar",
    "rerun",
    "snippets",
    "summary",
    "usage",
    "usage-json",
];

define_plugin! {
    struct CucumberPlugin => "cucumber",
    enablers: ENABLERS,
    entry_patterns: ENTRY_PATTERNS,
    config_patterns: CONFIG_PATTERNS,
    config_default_export_opt_out: CONFIG_PATTERNS,
    config_file_exports: CONFIG_FILE_EXPORTS,
    always_used: ALWAYS_USED,
    tooling_dependencies: TOOLING_DEPENDENCIES,
    resolve_config(ast, root) {
        let mut result = PluginResult::default();
        // cucumber-js searches only its working directory, so a config above
        // the package does not apply to it.
        if !config_dir(ast, root).starts_with(root) {
            return result;
        }
        super::add_import_referenced_dependencies(&mut result, ast);
        let dir = tool_dir(ast, root);
        let profiles = read_data_config(ast, read_profiles);
        // A root config keeps the support files of a config in a nested package.
        result.accumulate_config_entry_patterns = true;
        // Support files and feature paths in a profile replace the default
        // support files. The defaults stay when another profile names none.
        if dir == root && !profiles.is_empty() && profiles.iter().all(moves_support_files) {
            result.replace_entry_patterns = true;
            result.extend_entry_patterns(
                ENTRY_PATTERNS
                    .iter()
                    .filter(|pattern| **pattern != DEFAULT_MODULE_PATTERN)
                    .copied(),
            );
        }
        for profile in &profiles {
            let is_explicit = names_support_files(profile);
            for (option, value) in profile {
                if !is_explicit || !matches!(option, ProfileOption::Paths) {
                    credit_option(&mut result, (dir, root), *option, value);
                }
            }
        }
        result
    }
}

/// An option of a profile that names files or modules.
#[derive(Clone, Copy)]
enum ProfileOption {
    /// `import`: a path, a folder or a glob of support files.
    Import,
    /// `require`: the same, but a folder gives only its `.js` files.
    Require,
    /// `paths`: the feature files. Without `import` and `require`, each script
    /// in the folder of a feature file is a support file.
    Paths,
    /// `requireModule`, `loader` and `plugin`: a module.
    Module,
    /// `format`: a formatter with an optional output file.
    Format,
}

impl ProfileOption {
    /// The option of a config key.
    fn from_key(key: &str) -> Option<Self> {
        match key {
            "import" => Some(Self::Import),
            "require" => Some(Self::Require),
            "paths" => Some(Self::Paths),
            "requireModule" | "loader" | "plugin" => Some(Self::Module),
            "format" => Some(Self::Format),
            _ => None,
        }
    }

    /// The option of a command-line flag. A profile can be a string or a list
    /// of command-line arguments.
    fn from_flag(flag: &str) -> Option<Self> {
        match flag {
            "--import" | "-i" => Some(Self::Import),
            "--require" | "-r" => Some(Self::Require),
            "--require-module" | "--loader" | "-l" | "--plugin" => Some(Self::Module),
            "--format" | "-f" => Some(Self::Format),
            _ => None,
        }
    }
}

fn credit_option(
    result: &mut PluginResult,
    (dir, root): (&Path, &Path),
    option: ProfileOption,
    value: &str,
) {
    match option {
        ProfileOption::Import | ProfileOption::Require => {
            let path = value.trim_end_matches('/');
            let is_folder = !has_glob_syntax(path) && Path::new(path).extension().is_none();
            let pattern = match option {
                _ if !is_folder => path.to_owned(),
                ProfileOption::Require => format!("{path}/**/*.js"),
                _ => format!("{path}/**/*.{{js,cjs,mjs}}"),
            };
            result
                .entry_patterns
                .push(PathRule::from_extglob(&config_parser::pattern_from_root(
                    dir, root, &pattern,
                )));
        }
        ProfileOption::Paths => {
            if let Some(folder) = feature_folder(value) {
                credit_option(result, (dir, root), ProfileOption::Import, &folder);
            }
        }
        ProfileOption::Module => credit_module(result, dir, value),
        ProfileOption::Format => {
            let formatter = value.strip_prefix('"').map_or_else(
                || value.split(':').next().unwrap_or(value),
                |quoted| quoted.split('"').next().unwrap_or(quoted),
            );
            if !BUILTIN_FORMATTERS.contains(&formatter) {
                credit_module(result, dir, formatter);
            }
        }
    }
}

/// The folder whose scripts cucumber-js loads for a feature path: the literal
/// start of the path, up to its last `features` folder. `None` for a path from
/// the working directory itself and for a rerun file.
fn feature_folder(path: &str) -> Option<String> {
    if path.rsplit('/').next()?.starts_with('@') {
        return None;
    }
    let mut folders: Vec<&str> = path
        .trim_start_matches("./")
        .split('/')
        .take_while(|part| !has_glob_syntax(part) && !part.contains(".feature"))
        .filter(|part| !part.is_empty())
        .collect();
    if let Some(index) = folders.iter().rposition(|part| *part == "features") {
        folders.truncate(index + 1);
    }
    (!folders.is_empty()).then(|| format!("{}/", folders.join("/")))
}

/// The options of one profile.
type Profile = Vec<(ProfileOption, String)>;

fn names_support_files(profile: &Profile) -> bool {
    profile
        .iter()
        .any(|(option, _)| matches!(option, ProfileOption::Import | ProfileOption::Require))
}

/// Whether a profile loads its support files from other places than the default.
fn moves_support_files(profile: &Profile) -> bool {
    names_support_files(profile)
        || profile.iter().any(|(option, value)| {
            matches!(option, ProfileOption::Paths) && feature_folder(value).is_some()
        })
}

/// The options whose object value is not a profile.
const OBJECT_OPTIONS: &[&str] = &["worldParameters", "formatOptions", "pluginOptions"];

/// The profiles of a config. A config object with an option is the default
/// profile itself. Another one holds a profile for each key. An ES module can
/// also export a profile by name. cucumber-js runs an empty default profile
/// when the config has none.
fn read_profiles(ast: &ParsedConfigAst<'_, '_>) -> Vec<Profile> {
    ast.read(|program| {
        let mut profiles = Vec::new();
        let mut has_default = false;
        for config in config_parser::find_config_objects(program) {
            let own = read_profile_object(config);
            if !own.is_empty() {
                has_default = true;
                profiles.push(own);
                continue;
            }
            for property in &config.properties {
                if let ObjectPropertyKind::ObjectProperty(property) = property
                    && let Some(name) = config_parser::property_key_to_string(&property.key)
                    && !OBJECT_OPTIONS.contains(&name.as_str())
                    && let Some(profile) = read_profile(&property.value)
                {
                    has_default |= name == "default";
                    profiles.push(profile);
                }
            }
        }
        profiles.extend(exported_values(program).filter_map(read_profile));
        // A default export can also be a string or a list of arguments.
        let default_arguments = program
            .body
            .iter()
            .filter_map(|statement| match statement {
                Statement::ExportDefaultDeclaration(export) => export.declaration.as_expression(),
                _ => None,
            })
            .filter(|value| config_parser::object_expression(value).is_none())
            .find_map(read_profile);
        has_default |= default_arguments.is_some();
        profiles.extend(default_arguments);
        if !has_default && !profiles.is_empty() {
            profiles.push(Profile::new());
        }
        Some(profiles)
    })
    .unwrap_or_default()
}

fn exported_values<'a>(program: &'a Program<'a>) -> impl Iterator<Item = &'a Expression<'a>> {
    program
        .body
        .iter()
        .filter_map(|statement| match statement {
            Statement::ExportDeclaration(export) => match &export.declaration {
                Declaration::VariableDeclaration(variables) => Some(variables),
                _ => None,
            },
            _ => None,
        })
        .flat_map(|variables| &variables.declarations)
        .filter_map(|variable| variable.init.as_ref())
}

/// The options of a profile, or `None` for a value that is not a profile.
fn read_profile(profile: &Expression<'_>) -> Option<Profile> {
    if let Some(object) = config_parser::object_expression(profile) {
        Some(read_profile_object(object))
    } else if config_parser::array_expression(profile).is_some() {
        Some(read_arguments(
            &config_parser::collect_shallow_string_values(profile),
        ))
    } else {
        config_parser::expression_to_string(profile)
            .map(|command| read_arguments(&split_arguments(&command)))
    }
}

fn read_profile_object(profile: &ObjectExpression<'_>) -> Profile {
    let mut options = Profile::new();
    for property in &profile.properties {
        if let ObjectPropertyKind::ObjectProperty(property) = property
            && let Some(key) = config_parser::property_key_to_string(&property.key)
            && let Some(option) = ProfileOption::from_key(&key)
            && config_parser::object_expression(&property.value).is_none()
        {
            options.extend(
                config_parser::collect_shallow_string_values(&property.value)
                    .into_iter()
                    .map(|value| (option, value)),
            );
        }
    }
    options
}

/// Split a command at spaces. A quoted part keeps its spaces and loses its
/// quotes.
fn split_arguments(command: &str) -> Vec<String> {
    let mut arguments = Vec::new();
    let mut argument = String::new();
    let mut quote = None;
    for character in command.chars() {
        match quote {
            Some(open) if character == open => quote = None,
            None if matches!(character, '"' | '\'') => quote = Some(character),
            None if character.is_whitespace() => {
                arguments.push(std::mem::take(&mut argument));
            }
            _ => argument.push(character),
        }
    }
    arguments.push(argument);
    arguments.retain(|argument| !argument.is_empty());
    arguments
}

fn read_arguments(arguments: &[String]) -> Profile {
    let mut options = Profile::new();
    let mut arguments = arguments.iter();
    while let Some(argument) = arguments.next() {
        let (flag, inline_value) = argument
            .split_once('=')
            .map_or((argument.as_str(), None), |(flag, value)| {
                (flag, Some(value))
            });
        let Some(option) = ProfileOption::from_flag(flag) else {
            continue;
        };
        if let Some(value) = inline_value.or_else(|| arguments.next().map(String::as_str)) {
            options.push((option, value.to_owned()));
        }
    }
    options
}
