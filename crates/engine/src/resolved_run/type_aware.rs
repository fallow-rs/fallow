//! The type-aware settings of a run: on or off, the TypeScript project
//! configs and the completeness policy, each with its source.
//!
//! The order is the given input (a flag or an option), then the environment
//! (`FALLOW_TYPE_AWARE`, `FALLOW_TYPE_AWARE_PROJECTS`,
//! `FALLOW_TYPE_AWARE_REQUIRE`), then the config. For an audit,
//! `audit.typeAware` comes before `typeAware.enabled`.

use std::path::{Component, Path, PathBuf};

use fallow_config::{
    CommandKind, EnvProblem, EnvSnapshot, EnvVar, Surface, TypeAwareConfig, TypeAwareInputs,
    TypeAwareRequire, bool_env_value,
};
use fallow_types::sourced::{Given, Scope, Source, Sourced};
use rustc_hash::FxHashSet;

use super::resolve::{InputField, InputProblem, ResolveError};

/// The type-aware settings of one run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeAwareSettings {
    /// Whether the run refines its findings with the type-aware companion.
    pub enabled: Sourced<bool>,
    /// The TypeScript project configs. Config entries are relative to the
    /// root.
    pub projects: Sourced<Vec<PathBuf>>,
    /// The completeness policy.
    pub require: Sourced<TypeAwareRequire>,
}

impl TypeAwareSettings {
    /// Validate only the projects this analysis will use. An inherited list
    /// stays dormant while analysis is off.
    ///
    /// # Errors
    ///
    /// Returns an input error for an explicit list with analysis disabled
    /// or for a missing tsconfig in the selected list.
    pub fn validate_projects(&self, root: &Path, surface: Surface) -> Result<(), String> {
        let projects = self.projects.value();
        let Some(first) = projects.first() else {
            return Ok(());
        };
        let (field, switch) = match surface {
            Surface::Cli => ("--type-aware-project", "--type-aware"),
            Surface::Mcp => ("type_aware_projects", "type_aware: true"),
            Surface::Node => ("typeAware.projects", "typeAware.enabled: true"),
            Surface::Api => (
                "analysis.type_aware.projects",
                "analysis.type_aware.enabled",
            ),
            Surface::Lsp => ("fallow.typeAware.projects", "fallow.typeAware.enabled"),
        };
        if !self.enabled.value() {
            if matches!(self.projects.source(), Source::Given { .. }) {
                return Err(format!(
                    "{field} {} has no effect, because type-aware analysis is off for this run. Set {switch}, FALLOW_TYPE_AWARE=1, or typeAware.enabled in the config.",
                    first.display()
                ));
            }
            return Ok(());
        }
        let config;
        let source = match self.projects.source() {
            Source::Given { .. } => field,
            Source::Environment { name } => name,
            Source::ConfigFile { file, key } => {
                config = format!("{key} in {}", file.display());
                &config
            }
            _ => "typeAware.projects",
        };
        validate_project_paths(root, projects, source)
    }
}

/// Check literal tsconfig paths, including explicit CLI paths supplied
/// before the command decides whether it will run an analysis.
///
/// # Errors
///
/// Names the source and first missing or directory entry, relative to the
/// project root or at its absolute path.
pub fn validate_project_paths(
    root: &Path,
    projects: &[PathBuf],
    source: &str,
) -> Result<(), String> {
    for path in projects {
        let resolved = root.join(path);
        if !resolved.exists() {
            return Err(format!(
                "The project '{}' selected by {source} does not exist. Correct the path or remove the entry.",
                path.display()
            ));
        }
        if resolved.is_dir() {
            return Err(format!(
                "The project '{}' selected by {source} is a directory. Pass a tsconfig.json file path instead.",
                path.display()
            ));
        }
    }
    Ok(())
}

/// The type-aware settings of one run, with the first variable whose value
/// the run cannot use.
#[derive(Debug, Clone)]
pub(super) struct TypeAwareDecision {
    settings: TypeAwareSettings,
    problem: Option<(EnvVar, EnvProblem)>,
}

impl TypeAwareDecision {
    /// The settings, or the error of the first variable whose value the run
    /// cannot use.
    pub(super) fn result(&self) -> Result<&TypeAwareSettings, ResolveError> {
        match self.problem {
            Some((var, problem)) => Err(env_error(var, problem)),
            None => Ok(&self.settings),
        }
    }
}

impl super::ResolvedRun {
    /// Check explicit settings against the passes that will actually run.
    /// Return whether a pass reads them. A baseline prune can select fewer
    /// passes than its configured plan.
    ///
    /// # Errors
    ///
    /// An explicit project or policy requires enablement first. Without a
    /// reader, inherited settings (including invalid variables) stay dormant.
    pub fn validate_type_aware_selection(
        &self,
        dead_code: bool,
        health: bool,
    ) -> Result<bool, String> {
        use fallow_types::sourced::Origin;
        let command = super::resolve::run_command(self.command());
        if command.reads_type_aware(dead_code, health) {
            return Ok(true);
        }
        let inputs = self.type_aware_inputs();
        let Some(origin) = inputs
            .projects
            .as_ref()
            .map(|p| p.origin)
            .or_else(|| inputs.require.map(|p| p.origin))
            .or_else(|| inputs.enabled.map(|p| p.origin))
        else {
            return Ok(false);
        };
        let field = match origin {
            Origin::Flag(name)
            | Origin::ToolParam(name)
            | Origin::ApiOption(name)
            | Origin::NodeOption(name)
            | Origin::EditorSetting(name) => name,
        };
        let settings = &self.type_aware.settings;
        if !settings.enabled.value() {
            if inputs.projects.is_some() {
                self.validate_type_aware_projects(settings)?;
            }
            if inputs.require.is_some() {
                let switch = match self.surface() {
                    Surface::Cli => "--type-aware",
                    Surface::Mcp => "type_aware: true",
                    _ => "typeAware.enabled: true",
                };
                return Err(format!(
                    "{field} requires {switch}, FALLOW_TYPE_AWARE=1, or typeAware.enabled in config"
                ));
            }
        }
        let reason = match self.command() {
            CommandKind::BaselinesPrune => "this prune runs only the duplication analysis",
            CommandKind::Audit => "this audit skips the dead-code analysis",
            _ => "this run skips the dead-code and health analyses",
        };
        Err(format!(
            "{field} has no effect, because {reason}. Remove the option or include an analysis that uses it."
        ))
    }
}

/// The config input of [`decide_type_aware`].
#[derive(Debug, Clone, Copy)]
pub struct TypeAwareConfigInput<'a> {
    /// The `typeAware` section of the config.
    pub section: &'a TypeAwareConfig,
    /// The `audit.typeAware` key of the config.
    pub audit: Option<bool>,
    /// The config file, for the source of a config value.
    pub file: Option<&'a Path>,
    /// The analysis root used to deduplicate relative and absolute project paths.
    pub root: Option<&'a Path>,
}

/// Decide the type-aware settings of a run of `command` from the given
/// inputs, the environment snapshot and the config.
///
/// `env` holds only the variables that the run reads. A given completeness
/// policy hides the value of `FALLOW_TYPE_AWARE_REQUIRE`; a given on or off
/// value does not hide the value of `FALLOW_TYPE_AWARE`.
///
/// # Errors
///
/// Returns [`ResolveError::Input`] with [`InputField::Env`] for a
/// `FALLOW_TYPE_AWARE` or `FALLOW_TYPE_AWARE_REQUIRE` value that the run
/// cannot use.
pub fn decide_type_aware(
    command: CommandKind,
    given: &TypeAwareInputs,
    env: &EnvSnapshot,
    config: TypeAwareConfigInput<'_>,
) -> Result<TypeAwareSettings, ResolveError> {
    let decision = decision(command, given, env, config);
    decision.result().cloned()
}

pub(super) fn decision(
    command: CommandKind,
    given: &TypeAwareInputs,
    env: &EnvSnapshot,
    config: TypeAwareConfigInput<'_>,
) -> TypeAwareDecision {
    let mut problem = None;
    let env_enabled = keep_first_problem(
        &mut problem,
        EnvVar::TypeAware,
        env.parse(EnvVar::TypeAware, bool_env_value),
    );
    let env_require = if given.require.is_some() {
        None
    } else {
        keep_first_problem(
            &mut problem,
            EnvVar::TypeAwareRequire,
            env.parse(EnvVar::TypeAwareRequire, TypeAwareRequire::from_env_value),
        )
    };
    let config_key = |key| {
        config
            .file
            .map_or(Source::Derived { from: "config" }, |file| {
                Source::ConfigFile {
                    file: file.to_path_buf(),
                    key,
                }
            })
    };
    let environment = |var: EnvVar| Source::Environment { name: var.name() };
    let audit = if command == CommandKind::Audit {
        config.audit
    } else {
        None
    };
    let enabled = match (&given.enabled, env_enabled, audit) {
        (Some(given), _, _) => given_value(given),
        (None, Some(on), _) => sourced(on, environment(EnvVar::TypeAware)),
        (None, None, Some(on)) => sourced(on, config_key("audit.typeAware")),
        (None, None, None) if config.section.enabled => {
            sourced(true, config_key("typeAware.enabled"))
        }
        (None, None, None) => sourced(
            false,
            Source::Default {
                rule: "type-aware-off",
            },
        ),
    };
    let projects = match (&given.projects, env.paths(EnvVar::TypeAwareProjects)) {
        (Some(given), _) => sourced(
            deduplicate_project_paths(given.value.clone(), config.root),
            Source::Given {
                origin: given.origin,
            },
        ),
        (None, Some(paths)) => sourced(
            deduplicate_project_paths(paths, config.root),
            environment(EnvVar::TypeAwareProjects),
        ),
        (None, None) if !config.section.projects.is_empty() => sourced(
            deduplicate_project_paths(
                config.section.projects.iter().map(PathBuf::from).collect(),
                config.root,
            ),
            config_key("typeAware.projects"),
        ),
        (None, None) => sourced(
            Vec::new(),
            Source::Default {
                rule: "no-projects",
            },
        ),
    };
    let require = match (&given.require, env_require) {
        (Some(given), _) => given_value(given),
        (None, Some(require)) => sourced(require, environment(EnvVar::TypeAwareRequire)),
        (None, None)
            if config.section.require_explicit
                || config.section.require != TypeAwareRequire::BestEffort =>
        {
            sourced(config.section.require, config_key("typeAware.require"))
        }
        (None, None) => sourced(
            config.section.require,
            Source::Default {
                rule: "best-effort",
            },
        ),
    };
    TypeAwareDecision {
        settings: TypeAwareSettings {
            enabled,
            projects,
            require,
        },
        problem,
    }
}

fn normalize_project_path(path: &Path) -> PathBuf {
    let mut components = Vec::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match components.last() {
                Some(Component::Normal(_)) => {
                    components.pop();
                }
                Some(Component::RootDir) => {}
                _ => components.push(component),
            },
            _ => components.push(component),
        }
    }
    if components.is_empty() {
        PathBuf::from(".")
    } else {
        components.into_iter().collect()
    }
}

fn deduplication_key(path: &Path, root: Option<&Path>) -> PathBuf {
    let Some(root) = root else {
        return path.to_path_buf();
    };
    let resolved = normalize_project_path(&root.join(path));
    std::fs::canonicalize(&resolved).unwrap_or(resolved)
}

fn deduplicate_project_paths(paths: Vec<PathBuf>, root: Option<&Path>) -> Vec<PathBuf> {
    let mut seen = FxHashSet::default();
    let mut deduplicated = Vec::with_capacity(paths.len());
    for path in paths {
        let normalized = normalize_project_path(&path);
        let key = deduplication_key(&normalized, root);
        if seen.insert(key) {
            deduplicated.push(normalized);
        }
    }
    deduplicated
}

/// The parsed value, or `None` with the problem kept when no earlier
/// variable has one.
fn keep_first_problem<T>(
    problem: &mut Option<(EnvVar, EnvProblem)>,
    var: EnvVar,
    result: Result<Option<T>, EnvProblem>,
) -> Option<T> {
    result.unwrap_or_else(|err| {
        problem.get_or_insert((var, err));
        None
    })
}

const fn sourced<T>(value: T, source: Source) -> Sourced<T> {
    Sourced::new(value, source, Scope::Global)
}

fn given_value<T: Clone>(given: &Given<T>) -> Sourced<T> {
    Sourced::new(
        given.value.clone(),
        Source::Given {
            origin: given.origin,
        },
        Scope::Global,
    )
}

/// The input error of a variable, with the text of the CLI.
fn env_error(var: EnvVar, problem: EnvProblem) -> ResolveError {
    let name = var.name();
    let (problem, message) = match (var, problem) {
        (_, EnvProblem::NotUnicode) => (
            InputProblem::NotUnicode,
            format!("{name} must be valid UTF-8"),
        ),
        (EnvVar::TypeAwareRequire, EnvProblem::InvalidValue) => (
            InputProblem::InvalidValue,
            format!("{name} must be best-effort or complete"),
        ),
        (_, EnvProblem::InvalidValue) => (
            InputProblem::InvalidValue,
            format!("{name} must be one of true, false, 1, 0, yes, no, on, or off"),
        ),
    };
    ResolveError::Input {
        field: InputField::Env(var),
        problem,
        message,
    }
}

#[cfg(test)]
#[path = "type_aware_tests.rs"]
mod tests;
