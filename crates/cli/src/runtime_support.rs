use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{LazyLock, Mutex};

use fallow_config::{FallowConfig, OutputFormat, PartialRulesConfig, RulesConfig};
use fallow_engine::project_config::{ConfigFile, ConfigFileOptions};
use fallow_output::GroupByMode;
use rustc_hash::FxHashSet;

static CONFIG_LOADED_LOGGED: LazyLock<Mutex<FxHashSet<PathBuf>>> =
    LazyLock::new(|| Mutex::new(FxHashSet::default()));

/// Analysis types for `--only-analyses` and `--skip-analyses`.
#[derive(Clone, PartialEq, Eq, clap::ValueEnum)]
pub enum AnalysisKind {
    DeadCode,
    Duplication,
    Health,
    /// The architecture findings of the dead-code analysis: import cycles,
    /// boundary violations and rule-pack policy violations.
    Architecture,
}

/// Grouping mode for `--group-by`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum GroupBy {
    /// Group by CODEOWNERS file ownership (first owner, last matching rule).
    #[value(alias = "team", alias = "codeowner")]
    Owner,
    /// Group by first directory component of the file path.
    Directory,
    /// Group by workspace package (monorepo).
    #[value(alias = "workspace", alias = "pkg")]
    Package,
    /// Group by GitLab CODEOWNERS section name (`[Section]` headers).
    /// Stable across reviewer rotation; produces distinct groups when
    /// multiple sections share a common default owner.
    #[value(alias = "gl-section")]
    Section,
}

impl From<GroupBy> for GroupByMode {
    fn from(value: GroupBy) -> Self {
        match value {
            GroupBy::Owner => Self::Owner,
            GroupBy::Directory => Self::Directory,
            GroupBy::Package => Self::Package,
            GroupBy::Section => Self::Section,
        }
    }
}

/// Build an `OwnershipResolver` from CLI `--group-by` and config settings.
///
/// Returns `None` when no grouping is requested. Returns `Err(ExitCode)` when
/// `--group-by owner` is requested but no CODEOWNERS file can be found.
///
/// `workspace_patterns` is the `workspaces.patterns` config value. `--group-by
/// package` adds these patterns to the manifest patterns.
pub fn build_ownership_resolver(
    group_by: Option<GroupBy>,
    root: &Path,
    codeowners: Option<crate::codeowners::CodeOwnersPath<'_>>,
    workspace_patterns: &[String],
    ignore_workspaces: &fallow_config::IgnoreWorkspacesMatcher,
    output: OutputFormat,
) -> Result<Option<crate::report::OwnershipResolver>, ExitCode> {
    build_ownership_resolver_for_mode(
        group_by.map(Into::into),
        root,
        codeowners,
        workspace_patterns,
        ignore_workspaces,
        output,
    )
}

/// Build an `OwnershipResolver` from a typed output grouping mode.
pub fn build_ownership_resolver_for_mode(
    group_by: Option<GroupByMode>,
    root: &Path,
    codeowners: Option<crate::codeowners::CodeOwnersPath<'_>>,
    workspace_patterns: &[String],
    ignore_workspaces: &fallow_config::IgnoreWorkspacesMatcher,
    output: OutputFormat,
) -> Result<Option<crate::report::OwnershipResolver>, ExitCode> {
    fallow_engine::programmatic::gates::grouping::resolve_grouping(
        group_by,
        root,
        codeowners,
        workspace_patterns,
        ignore_workspaces,
    )
    .map_err(|message| crate::error::emit_input_error(&message, output))
}

/// Emit a terse `"loaded config: <path>"` line on stderr so users can verify
/// which config was picked up. Suppressed for non-human output formats (so
/// JSON/SARIF/markdown consumers get clean machine-readable output) and when
/// `--quiet` is set.
fn log_config_loaded(path: &Path, output: OutputFormat, quiet: bool) {
    if quiet || !matches!(output, OutputFormat::Human) {
        return;
    }
    if !should_log_config_loaded(path) {
        return;
    }
    errln!("loaded config: {}", path.display());
}

pub fn warn_ignored_plugins(notices: &[fallow_config::WorkspaceDiagnostic]) {
    for notice in notices {
        if matches!(
            notice.kind,
            fallow_config::WorkspaceDiagnosticKind::PluginFilesIgnored { .. }
        ) {
            errln!("Warning: {}", notice.message);
        }
    }
}

pub fn explain_config_paths(config: &FallowConfig) {
    if let Some(base) = &config.paths.config_root {
        errln!("config_above_root (config_root = {})", base.display());
        for glob in &config.paths.dropped {
            errln!("  dropped glob {glob:?} outside the analysis root");
        }
    }
}

fn should_log_config_loaded(path: &Path) -> bool {
    let key = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    CONFIG_LOADED_LOGGED
        .lock()
        .is_ok_and(|mut logged| logged.insert(key))
}

/// The side effects of a config load for a resolved run: the `loaded config`
/// line, the config shape of the telemetry, the cache notice candidate, the
/// stash and the notice of the workspace diagnostics, the notes of the run
/// notices, the warning for an unknown security category and the workspace
/// patterns of the output.
///
/// `given_config` is the `--config` path as the user wrote it, so the line
/// names an explicit file as given.
pub fn on_run_resolved(
    run: &fallow_engine::resolved_run::ResolvedRun,
    given_config: Option<&Path>,
    output: OutputFormat,
    quiet: bool,
) {
    let config_file = run.config_file().value().as_deref();
    if let Some(path) = given_config.or(config_file) {
        log_config_loaded(path, output, quiet);
    }
    crate::run_facts::observe(|facts| {
        facts.note_config_shape(config_shape_for(run.config(), config_file.is_some()));
    });
    let root = run.root().value();
    let settings = run.settings();
    crate::cache_notice::record_candidate(
        root,
        settings.cache_dir.value(),
        output,
        quiet,
        *settings.no_cache.value(),
    );
    let runnable = [
        fallow_config::PlannedAnalysis::DeadCode,
        fallow_config::PlannedAnalysis::Health,
        fallow_config::PlannedAnalysis::Duplication,
    ]
    .into_iter()
    .find_map(|analysis| match run.analysis(analysis) {
        fallow_engine::resolved_run::AnalysisSlot::Runs(runnable) => Some(runnable),
        fallow_engine::resolved_run::AnalysisSlot::Skipped { .. } => None,
    });
    if let Some(runnable) = runnable {
        // The notice and the stash hold the diagnostics of workspace
        // discovery only. The session adds the undeclared workspaces to its
        // own list, so they reach the reports without the notice.
        let diagnostics: Vec<_> = runnable
            .workspace_diagnostics()
            .iter()
            .filter(|diagnostic| {
                !matches!(
                    diagnostic.kind,
                    fallow_config::WorkspaceDiagnosticKind::UndeclaredWorkspace
                )
            })
            .cloned()
            .collect();
        let discovered = diagnostics
            .iter()
            .filter(|diagnostic| !diagnostic.kind.is_run_notice())
            .count();
        if discovered > 0 && matches!(output, OutputFormat::Human) && !quiet {
            errln!("{}", workspace_diagnostics_notice(discovered));
        }
        fallow_config::stash_workspace_diagnostics(runnable.config(), diagnostics);
        crate::output_runtime::set_workspace_patterns(&runnable.config().workspace_patterns);
        crate::output_runtime::set_has_workspaces(root, !runnable.workspaces().is_empty());
    }
    crate::report::notices::print_run_notices(run.notices(), output, quiet);
}

/// Load the config file through the engine loader with an explicit
/// [`fallow_config::CodeConfigTrust`]: the file at `config_path`, else the
/// discovered file. A load error prints on the error channel of `output` and
/// gives exit code 2.
pub fn load_config_file_with_trust(
    root: &Path,
    config_path: Option<&Path>,
    allow_remote_extends: bool,
    code_config: fallow_config::CodeConfigTrust,
    output: OutputFormat,
) -> Result<ConfigFile, ExitCode> {
    let env = fallow_config::EnvSnapshot::capture();
    fallow_engine::project_config::load_config_file(
        root,
        config_path,
        ConfigFileOptions::new(allow_remote_extends, code_config, &env),
    )
    .map_err(|err| {
        if err.is_code_error() {
            let programmatic = fallow_engine::programmatic::run::programmatic_error(
                &fallow_engine::resolved_run::ResolveError::ConfigLoad(err),
            );
            return crate::error::emit_programmatic_error(
                &programmatic,
                output,
                crate::error::requested_json_style(),
            );
        }
        crate::error::emit_input_error(&err.command_line_message(root, None), output)
    })
}

/// The config inputs of a command line: the `--config` path and the trust
/// policy of `--allow-remote-extends` and `--code-config`. A command that
/// reads optional settings passes all of them to each config load, so every
/// load reads the same file with the same policy.
#[derive(Debug, Clone, Copy, Default)]
pub struct ConfigFlags<'a> {
    /// The `--config` path. `None` lets discovery find the config.
    pub path: Option<&'a Path>,
    /// Permit `https://` entries in the `extends` chain.
    pub allow_remote_extends: bool,
    /// Explicit `--code-config` policy, if given.
    pub code_config: Option<fallow_config::CodeConfigTrust>,
}

impl ConfigFlags<'_> {
    /// The load options of these flags.
    #[must_use]
    pub fn file_options(self) -> ConfigFileOptions {
        let env = fallow_config::EnvSnapshot::capture();
        let trust = crate::run_inputs::resolved_cli_code_config_trust(self.code_config, &env);
        ConfigFileOptions::new(self.allow_remote_extends, trust, &env)
    }

    /// The `--config` file, when it loads.
    #[must_use]
    pub fn explicit(self, root: &Path) -> Option<FallowConfig> {
        self.path
            .and_then(|path| loaded_config(root, Some(path), self.file_options()))
    }

    /// The config that discovery finds from `root`, when it loads.
    #[must_use]
    pub fn discovered(self, root: &Path) -> Option<FallowConfig> {
        loaded_config(root, None, self.file_options())
    }
}

impl<'a> ConfigFlags<'a> {
    /// The config flags of `cli`.
    #[must_use]
    pub fn from_cli(cli: &'a crate::cli_args::Cli) -> Self {
        Self {
            path: cli.config.as_deref(),
            allow_remote_extends: cli.allow_remote_extends,
            code_config: cli.code_config.map(Into::into),
        }
    }
}

/// The config file at `config_path`, else the discovered config file. `None`
/// when the file does not load or when no file exists. A caller that reads
/// one optional setting uses this, so a broken config never stops it.
pub fn loaded_config(
    root: &Path,
    config_path: Option<&Path>,
    options: ConfigFileOptions,
) -> Option<FallowConfig> {
    let file = fallow_engine::project_config::load_config_file(root, config_path, options).ok()?;
    file.path.map(|_| file.config)
}

/// Render the one-line stderr notice that workspace discovery produced
/// diagnostics.
///
/// Built by name so the wording is unit testable rather than only observable
/// through a subprocess. The notice names the dedicated `fallow project workspaces`
/// command rather than the equivalent `fallow project workspaces`: both print
/// the same per-entry block, and the dedicated command is the shorter, more
/// direct spelling: at the four-digit count this treats as the realistic
/// ceiling it leaves ten columns of the eighty-column terminal budget, against
/// three for `fallow project workspaces`. The pinning test measures the chosen
/// spelling; the alternative's figure is stated here because nothing measures
/// it.
fn workspace_diagnostics_notice(count: usize) -> String {
    format!(
        "fallow: {count} workspace discovery diagnostic{}. Run `fallow project workspaces`.",
        crate::report::plural(count)
    )
}

fn config_shape_for(
    config: &FallowConfig,
    loaded_user_config: bool,
) -> crate::telemetry::ConfigShape {
    if !config.plugins.is_empty() || !config.framework.is_empty() {
        return crate::telemetry::ConfigShape::PluginsEnabled;
    }
    if config.rules != RulesConfig::default()
        || config
            .overrides
            .iter()
            .any(|entry| partial_rules_config_has_values(&entry.rules))
    {
        return crate::telemetry::ConfigShape::CustomRules;
    }
    if loaded_user_config {
        return crate::telemetry::ConfigShape::CustomConfig;
    }
    crate::telemetry::ConfigShape::Default
}

fn partial_rules_config_has_values(rules: &PartialRulesConfig) -> bool {
    serde_json::to_value(rules)
        .ok()
        .and_then(|value| value.as_object().map(|object| !object.is_empty()))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_flags_read_the_explicit_file_and_keep_the_discovered_file_apart() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::create_dir(root.join(".git")).expect("git marker");
        std::fs::write(
            root.join(".fallowrc.json"),
            r#"{"entry":["discovered.ts"]}"#,
        )
        .expect("discovered config");
        let explicit = root.join("ci.json");
        std::fs::write(&explicit, r#"{"entry":["explicit.ts"]}"#).expect("explicit config");
        let flags = ConfigFlags {
            path: Some(&explicit),
            allow_remote_extends: true,
            code_config: None,
        };

        assert!(flags.file_options().allow_remote_extends);
        assert_eq!(
            flags.explicit(root).expect("explicit").entry,
            ["explicit.ts"]
        );
        assert_eq!(
            flags.discovered(root).expect("discovered").entry,
            ["discovered.ts"]
        );
        assert!(ConfigFlags::default().explicit(root).is_none());
    }

    /// The notice promises a route, so pin the exact sentence in both
    /// spellings: `fallow project workspaces` prints the per-entry block this line
    /// summarises, and a rename of that command must fail here rather than
    /// leave the warning pointing at nothing.
    ///
    /// The count is the only part that grows, so these two strings are also
    /// the narrowest and widest plausible renderings: 66 columns at one
    /// diagnostic, 70 once a monorepo drives the count to four digits. That
    /// leaves ten columns of headroom under the eighty-column terminal
    /// budget, so pinning the strings byte for byte is the width guard as
    /// well; a rewording that spends the headroom fails here.
    #[test]
    fn workspace_diagnostics_notice_pins_wording_and_route() {
        assert_eq!(
            workspace_diagnostics_notice(1),
            "fallow: 1 workspace discovery diagnostic. Run `fallow project workspaces`."
        );
        assert_eq!(
            workspace_diagnostics_notice(1234),
            "fallow: 1234 workspace discovery diagnostics. Run `fallow project workspaces`."
        );
    }

    #[test]
    fn a_config_load_error_names_only_an_explicit_path() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        let path = dir.path().join(".fallowrc.json");
        std::fs::write(&path, r#"{ "production": "yes" }"#).unwrap();

        let cause = FallowConfig::load(&path).expect_err("wrong type");
        let explicit = fallow_engine::project_config::load_config_file(
            dir.path(),
            Some(&path),
            ConfigFileOptions::default(),
        )
        .expect_err("wrong type");
        assert_eq!(
            explicit.command_line_message(dir.path(), None),
            format!("failed to load config '{}': {cause}", path.display())
        );

        let cause = FallowConfig::find_and_load(dir.path()).expect_err("wrong type");
        let discovered = fallow_engine::project_config::load_config_file(
            dir.path(),
            None,
            ConfigFileOptions::default(),
        )
        .expect_err("wrong type");
        assert_eq!(discovered.command_line_message(dir.path(), None), cause);
    }

    #[test]
    fn config_loaded_notice_dedupes_by_config_path() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first.fallow.json");
        let second = dir.path().join("second.fallow.json");
        std::fs::write(&first, "{}").unwrap();
        std::fs::write(&second, "{}").unwrap();

        assert!(should_log_config_loaded(&first));
        assert!(!should_log_config_loaded(&first));
        assert!(should_log_config_loaded(&second));
    }
}
