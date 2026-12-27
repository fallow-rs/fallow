//! The steps of a config load: validate, flatten the production mode,
//! resolve with the environment, and collect the workspace metadata.
//!
//! [`super::resolve::resolve_run`] and the `config_for_project*` entry
//! points of [`crate::project_config`] call the same steps, so each step has
//! one implementation.

use std::path::{Path, PathBuf};

use fallow_config::{
    AnalysisSnapshot, CommandKind, ConfigInputs, ConfigInputsSnapshot, EnvSnapshot, EnvVar,
    FallowConfig, ResolvedConfig, WorkspaceDiagnostic, WorkspaceInfo,
};
use rustc_hash::FxHashSet;

use crate::project_config::ResolveOptions;
use crate::{EngineError, EngineResult};

/// The resolved config of one production mode, with its workspace metadata.
#[derive(Debug)]
pub struct ModeEntry {
    /// The resolved config.
    pub config: ResolvedConfig,
    /// The plugin files, rule packs and `autoDiscover` directories that
    /// resolution read.
    pub inputs: ConfigInputs,
    /// The content of [`Self::inputs`] just before resolution read them.
    pub inputs_before_resolve: ConfigInputsSnapshot,
    /// The workspaces under the root.
    pub workspaces: Vec<WorkspaceInfo>,
    /// The diagnostics of workspace discovery.
    pub workspace_diagnostics: Vec<WorkspaceDiagnostic>,
    /// The wall time of workspace discovery, in milliseconds.
    pub workspace_discovery_ms: f64,
}

/// The run settings that a surface gives and that win over the environment.
#[derive(Debug, Clone, Default)]
pub struct GivenSettings {
    /// The max file size in megabytes.
    pub max_file_size_mb: Option<u32>,
    /// The cache directory. A relative path resolves from the project root.
    pub cache_dir: Option<PathBuf>,
    /// Whether dead code reports the exports of entry files.
    pub include_entry_exports: Option<bool>,
    /// Whether the run reads `workspaces.changedSince`.
    pub package_baselines: Option<bool>,
}

impl GivenSettings {
    /// The snapshot without the variables that a given setting replaces. A
    /// given `package_baselines` must remove `FALLOW_PACKAGE_BASELINES`,
    /// because [`apply_env_overrides_from`] clears the baselines and
    /// [`Self::apply`] cannot get them back.
    #[must_use]
    pub(crate) fn env_for_steps(&self, env: &EnvSnapshot) -> EnvSnapshot {
        env.clone().retain(|var| match var {
            EnvVar::MaxFileSize => self.max_file_size_mb.is_none(),
            EnvVar::CacheDir => self.cache_dir.is_none(),
            EnvVar::PackageBaselines => self.package_baselines.is_none(),
            _ => true,
        })
    }

    /// Write the given settings on a config that the steps resolved.
    pub(crate) fn apply(&self, config: &mut ResolvedConfig) {
        if let Some(mb) = self.max_file_size_mb {
            config.max_file_size_bytes = fallow_config::resolve_max_file_size_bytes(Some(mb));
        }
        if let Some(dir) = &self.cache_dir {
            config.override_cache_dir(dir.clone());
        }
        // A given `true` wins over each workspace setting, as the
        // `--include-entry-exports` flag does.
        match self.include_entry_exports {
            Some(true) => config.force_include_entry_exports(),
            Some(false) => {
                config.runtime = config
                    .runtime
                    .without(fallow_config::ResolvedConfigFlags::INCLUDE_ENTRY_EXPORTS);
            }
            None => {}
        }
        if self.package_baselines == Some(false) {
            config.workspace_changed_since.clear();
        }
    }
}

/// The workspace metadata: the workspaces, their diagnostics and the wall time
/// of the discovery in milliseconds.
type WorkspaceMetadata = (Vec<WorkspaceInfo>, Vec<WorkspaceDiagnostic>, f64);

/// Set the `production` setting of `config` to `on` for every analysis. A
/// config from a file keeps its production `ignore` globs. A config without a
/// file gets the bool form.
pub(crate) fn flatten_production(config: &mut FallowConfig, from_file: bool, on: bool) {
    config.production = if from_file {
        config.production.for_run(on)
    } else {
        on.into()
    };
}

/// Put a cache directory outside the root in a subdirectory of the root, as
/// [`ResolvedConfig::scope_shared_cache_dir_to_root`] does. Returns whether
/// the directory changed.
pub(crate) fn scope_cache_dir_to_root(config: &mut ResolvedConfig) -> bool {
    let shared = config.cache_dir.clone();
    config.scope_shared_cache_dir_to_root();
    config.cache_dir != shared
}

/// Resolve `config` for `root` and collect its workspace metadata. A
/// workspace discovery error is an error.
#[cfg(any(test, feature = "testing"))]
pub(crate) fn mode_entry(
    root: &Path,
    config: FallowConfig,
    options: ResolveOptions,
    env: &EnvSnapshot,
) -> EngineResult<ModeEntry> {
    mode_entry_with_rule_pack_root(root, root, config, options, env)
}

/// Resolve `config` for `root`, reading `rulePacks` from `rule_pack_root`,
/// and collect its workspace metadata. A workspace discovery error is an
/// error.
pub(crate) fn mode_entry_with_rule_pack_root(
    root: &Path,
    rule_pack_root: &Path,
    config: FallowConfig,
    options: ResolveOptions,
    env: &EnvSnapshot,
) -> EngineResult<ModeEntry> {
    let (inputs, inputs_before_resolve, mut config) =
        resolve_with_inputs(root, rule_pack_root, config, options, env);
    let (workspaces, workspace_diagnostics, workspace_discovery_ms) =
        collect_workspace_metadata(&config)?;
    crate::core_backend::configure_markdown_sources(&mut config, &workspaces);
    Ok(ModeEntry {
        config,
        inputs,
        inputs_before_resolve,
        workspaces,
        workspace_diagnostics,
        workspace_discovery_ms,
    })
}

/// [`mode_entry`], with no workspaces when the workspace discovery fails.
#[cfg(any(test, feature = "testing"))]
pub(crate) fn mode_entry_lossy(
    root: &Path,
    config: FallowConfig,
    options: ResolveOptions,
    env: &EnvSnapshot,
) -> ModeEntry {
    mode_entry_lossy_with_rule_pack_root(root, root, config, options, env)
}

/// Resolve `config` for `root`, reading `rulePacks` from `rule_pack_root`,
/// with no workspaces when workspace discovery fails.
pub(crate) fn mode_entry_lossy_with_rule_pack_root(
    root: &Path,
    rule_pack_root: &Path,
    config: FallowConfig,
    options: ResolveOptions,
    env: &EnvSnapshot,
) -> ModeEntry {
    let (inputs, inputs_before_resolve, mut config) =
        resolve_with_inputs(root, rule_pack_root, config, options, env);
    let (workspaces, workspace_diagnostics, workspace_discovery_ms) =
        collect_workspace_metadata(&config).unwrap_or_default();
    crate::core_backend::configure_markdown_sources(&mut config, &workspaces);
    ModeEntry {
        config,
        inputs,
        inputs_before_resolve,
        workspaces,
        workspace_diagnostics,
        workspace_discovery_ms,
    }
}

fn resolve_with_inputs(
    root: &Path,
    rule_pack_root: &Path,
    config: FallowConfig,
    options: ResolveOptions,
    env: &EnvSnapshot,
) -> (ConfigInputs, ConfigInputsSnapshot, ResolvedConfig) {
    let inputs = ConfigInputs::with_rule_pack_root(root, rule_pack_root, &config);
    let inputs_before_resolve = inputs.snapshot();
    let resolved = resolve_with_env_and_rule_pack_root(config, root, rule_pack_root, options, env);
    (inputs, inputs_before_resolve, resolved)
}

/// Resolve the config for `root`, then apply the environment variables that
/// `env` gives.
pub(crate) fn resolve_with_env_from(
    config: FallowConfig,
    root: &Path,
    options: ResolveOptions,
    env: &EnvSnapshot,
) -> ResolvedConfig {
    resolve_with_env_and_rule_pack_root(config, root, root, options, env)
}

fn resolve_with_env_and_rule_pack_root(
    config: FallowConfig,
    root: &Path,
    rule_pack_root: &Path,
    options: ResolveOptions,
    env: &EnvSnapshot,
) -> ResolvedConfig {
    let mut resolved = config.resolve_with_rule_pack_root(
        root.to_path_buf(),
        rule_pack_root,
        options.output,
        options.threads,
        options.no_cache,
        options.quiet,
        None,
    );
    apply_env_overrides_from(&mut resolved, env);
    resolved
}

/// The `FALLOW_MAX_FILE_SIZE` value in megabytes, when it is a valid number.
pub(crate) fn max_file_size_env(env: &EnvSnapshot) -> Option<u32> {
    env.get(EnvVar::MaxFileSize)
        .and_then(|raw| raw.to_str().and_then(|raw| raw.trim().parse::<u32>().ok()))
}

/// Apply the environment variables that every host honors. The CLI, the LSP,
/// the MCP server and the Node bindings all load config through these steps,
/// so a variable applied here has the same meaning on each surface.
pub(crate) fn apply_env_overrides_from(config: &mut ResolvedConfig, env: &EnvSnapshot) {
    if let Some(max_file_size_mb) = max_file_size_env(env) {
        config.max_file_size_bytes =
            fallow_config::resolve_max_file_size_bytes(Some(max_file_size_mb));
    }
    if let Some(dir) = env
        .get(EnvVar::CacheDir)
        .map(std::ffi::OsStr::to_os_string)
        .and_then(fallow_config::cache_dir_from_env_value)
    {
        config.override_cache_dir(dir);
    }
    if let Some(mb) = env
        .get(EnvVar::CacheMaxSize)
        .and_then(fallow_config::cache_max_size_from_env_value)
    {
        config.cache_max_size_mb = Some(mb);
    }
    config.apply_package_baselines_env(env.get(EnvVar::PackageBaselines));
}

/// Discover the workspaces of a resolved config.
///
/// # Errors
///
/// Returns an error when the root manifest cannot be parsed.
pub(crate) fn collect_workspace_metadata(
    config: &ResolvedConfig,
) -> EngineResult<WorkspaceMetadata> {
    let start = std::time::Instant::now();
    let (workspaces, diagnostics) = fallow_config::discover_workspaces_with_config(
        &config.root,
        &config.ignore_patterns,
        &config.workspace_patterns,
        &config.ignore_workspaces,
    )
    .map_err(|err| EngineError::new(err.to_string()))?;
    let diagnostics = with_undeclared_workspace_diagnostics(config, &workspaces, diagnostics);
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    Ok((workspaces, diagnostics, elapsed_ms))
}

fn with_undeclared_workspace_diagnostics(
    config: &ResolvedConfig,
    workspaces: &[WorkspaceInfo],
    mut diagnostics: Vec<WorkspaceDiagnostic>,
) -> Vec<WorkspaceDiagnostic> {
    let mut existing: FxHashSet<PathBuf> = diagnostics
        .iter()
        .map(|diagnostic| {
            dunce::canonicalize(&diagnostic.path).unwrap_or_else(|_| diagnostic.path.clone())
        })
        .collect();
    let mut undeclared = fallow_config::find_undeclared_workspaces_with_workspace_ignores(
        &config.root,
        workspaces,
        &config.ignore_patterns,
        &config.ignore_workspaces,
    );
    undeclared.retain(|diagnostic| {
        existing.insert(
            dunce::canonicalize(&diagnostic.path).unwrap_or_else(|_| diagnostic.path.clone()),
        )
    });
    fallow_config::sort_undeclared_workspaces(&mut undeclared);
    diagnostics.extend(undeclared);
    diagnostics
}

/// Validate the config of a run of `command`.
///
/// - `plugin-check` reports each external plugin, also a plugin that fails
///   validation, so it validates only the boundaries and the rule packs. It
///   does not evaluate the detection of a plugin that fails validation.
/// - A coverage upload reads the project as the config file gives it, so it
///   validates only the globs of the external plugins, which reach the disk.
/// - Each other command validates the external plugins, the boundaries and
///   the rule packs.
pub(crate) fn validate_command_config(
    command: CommandKind,
    root: &Path,
    rule_pack_root: &Path,
    config: &FallowConfig,
    snapshot: AnalysisSnapshot,
) -> EngineResult<()> {
    match command {
        CommandKind::PluginCheck => {
            validate_snapshot_boundaries_and_rule_packs(root, rule_pack_root, config, snapshot)
        }
        CommandKind::CoverageUpload => validate_external_plugins(root, config),
        _ => {
            validate_external_plugins(root, config)?;
            validate_snapshot_boundaries_and_rule_packs(root, rule_pack_root, config, snapshot)
        }
    }
}

/// Validate the globs of the external plugins.
fn validate_external_plugins(root: &Path, config: &FallowConfig) -> EngineResult<()> {
    fallow_config::discover_and_validate_external_plugins(config.config_base(root), &config.plugins)
        .map(drop)
        .map_err(|errors| joined_config_errors("invalid external plugin definition", &errors))
}

/// Validate the external plugins, the boundaries and the rule packs.
#[cfg(any(test, feature = "testing"))]
pub(crate) fn validate_config(root: &Path, config: &FallowConfig) -> EngineResult<()> {
    validate_external_plugins(root, config)?;
    validate_boundaries_and_rule_packs(root, config)
}

/// Validate the boundaries and the rule packs.
#[cfg(any(test, feature = "testing"))]
pub(crate) fn validate_boundaries_and_rule_packs(
    root: &Path,
    config: &FallowConfig,
) -> EngineResult<()> {
    validate_snapshot_boundaries_and_rule_packs(root, root, config, AnalysisSnapshot::Current)
}

/// Validate the boundaries and the rule packs of the given revision.
fn validate_snapshot_boundaries_and_rule_packs(
    root: &Path,
    rule_pack_root: &Path,
    config: &FallowConfig,
    snapshot: AnalysisSnapshot,
) -> EngineResult<()> {
    config
        .validate_snapshot_boundaries(root, snapshot)
        .map_err(|errors| joined_config_errors("invalid boundary configuration", &errors))?;
    let rule_pack_root = config.rule_pack_base(root, rule_pack_root);
    let packs = fallow_config::load_rule_packs(rule_pack_root, &config.rule_packs)
        .map_err(|errors| joined_config_errors("invalid rule pack", &errors))?;
    // The base revision of `audit --base` evaluates the rule packs of the
    // head. A pack zone that only the head defines matches no base file, and
    // the head run already validated the zone names.
    let zone_errors = if snapshot.is_base() {
        Vec::new()
    } else {
        fallow_config::validate_rule_pack_zones_from(
            root,
            rule_pack_root,
            &config.boundaries,
            &config.rule_packs,
            &packs,
        )
    };
    if !zone_errors.is_empty() {
        return Err(joined_config_errors("invalid rule pack", &zone_errors));
    }
    if !config.banned_dependencies.is_empty()
        && packs
            .iter()
            .any(|pack| pack.name == fallow_types::suppress::BANNED_DEPENDENCIES_PACK)
    {
        return Err(EngineError::new(format!(
            "invalid rule pack:\n  - rule pack name '{}' is reserved when `bannedDependencies` is configured; rename the rule pack",
            fallow_types::suppress::BANNED_DEPENDENCIES_PACK
        )));
    }
    if let Some(code) = &config.code
        && !code.manifest.rules.is_empty()
    {
        let pack_names: Vec<&str> = packs.iter().map(|pack| pack.name.as_str()).collect();
        fallow_config::validate_code_custom_rules(
            &code.config_path,
            &code.manifest.rules,
            &pack_names,
        )
        .map_err(|err| EngineError::with_code(err.kind.error_code(), err.message))?;
    }
    let banned_zone_errors = fallow_config::validate_banned_dependency_zones(
        root,
        &config.boundaries,
        &config.banned_dependencies,
    );
    if !banned_zone_errors.is_empty() {
        return Err(joined_config_errors(
            "invalid bannedDependencies configuration",
            &banned_zone_errors,
        ));
    }
    Ok(())
}

fn joined_config_errors(label: &str, errors: &[impl ToString]) -> EngineError {
    let joined = errors
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n  - ");
    EngineError::new(format!("{label}:\n  - {joined}"))
}
