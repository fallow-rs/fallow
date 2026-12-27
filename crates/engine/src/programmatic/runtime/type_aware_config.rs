//! Resolve type-aware requests and reject unsupported host configurations.

use std::borrow::Cow;
use std::path::Path;

use fallow_config::{EnvSnapshot, EnvVar, FallowConfig};
use fallow_types::sourced::Source;

use super::{ProgrammaticResult, load_config_file};
use crate::programmatic::analysis_context::ProgrammaticAnalysisContext;
use crate::programmatic::{AnalysisOptions, TypeAwareOptions, run};
use crate::resolved_run::ResolvedRun;
use fallow_output::ProgrammaticError;

use crate::programmatic::run::TYPE_AWARE_CONFIG_UNSUPPORTED;

const TYPE_AWARE_ENV: &str = EnvVar::TypeAware.name();

/// The command whose type-aware precedence applies.
#[derive(Clone, Copy)]
pub(super) enum TypeAwareCommand {
    /// `dead-code` and `health`: `FALLOW_TYPE_AWARE`, then `typeAware.enabled`.
    Analysis,
    /// `audit`: `FALLOW_TYPE_AWARE`, then `audit.typeAware`, then
    /// `typeAware.enabled`.
    Audit,
}

/// Use the same environment, command and project precedence as the CLI.
pub(super) fn resolved_options(run: &ResolvedRun) -> ProgrammaticResult<TypeAwareOptions> {
    let values = run
        .type_aware()
        .map_err(|error| ProgrammaticError::new(error.message(), 2))?;
    run.validate_type_aware_projects(values)
        .map_err(|message| ProgrammaticError::new(message, 2).with_code("FALLOW_INVALID_INPUT"))?;
    validate_requirement(run, *values.enabled.value())?;
    if !values.enabled.value() {
        return Ok(TypeAwareOptions {
            enabled: Some(false),
            ..Default::default()
        });
    }
    Ok(TypeAwareOptions {
        enabled: Some(*values.enabled.value()),
        projects: values.projects.value().clone(),
        require: *values.require.value(),
    })
}

fn validate_requirement(run: &ResolvedRun, enabled: bool) -> ProgrammaticResult<()> {
    use fallow_config::Surface;
    if enabled || run.type_aware_inputs().require.is_none() {
        return Ok(());
    }
    let (field, switch) = match run.surface() {
        Surface::Cli => ("--type-aware-require", "--type-aware"),
        Surface::Mcp => ("type_aware_require", "type_aware: true"),
        _ => ("typeAware.require", "typeAware.enabled: true"),
    };
    Err(ProgrammaticError::new(format!(
        "{field} requires type-aware analysis. Set {switch}, FALLOW_TYPE_AWARE=1, or typeAware.enabled in config."
    ), 2).with_code("FALLOW_INVALID_INPUT").with_context(field))
}

/// A host may supply the callback for explicit requests and handle
/// configuration requests itself. Only the host can select this policy.
pub(super) fn resolves_refinement(analysis: &AnalysisOptions) -> bool {
    analysis.semantic_refinement.is_some()
        && (analysis.type_aware.enabled.is_some()
            || analysis.gates.type_aware_policy == super::gates::TypeAwarePolicy::Configured)
}

/// Whether a combined host supplies at least one callback for its selected
/// type-aware sections and opts in to resolving inherited settings.
pub(super) fn resolves_combined_type_aware(options: &crate::programmatic::CombinedOptions) -> bool {
    use crate::programmatic::CombinedFlags;
    let dead_code = options.flags.contains(CombinedFlags::DEAD_CODE);
    let health = options.flags.contains(CombinedFlags::HEALTH);
    let has_callback = (dead_code && options.analysis.semantic_refinement.is_some())
        || (health && options.companion.is_some());
    has_callback
        && (options.analysis.type_aware.enabled.is_some()
            || options.analysis.gates.type_aware_policy
                == super::gates::TypeAwarePolicy::Configured)
}

/// Validate against the resolved selection before reading inherited settings.
pub(super) fn reads_refinement(
    analysis: &AnalysisOptions,
    run: &ResolvedRun,
) -> ProgrammaticResult<bool> {
    use crate::resolved_run::AnalysisSlot;
    use fallow_config::{CommandKind, PlannedAnalysis};
    let runs = |kind| matches!(run.analysis(kind), AnalysisSlot::Runs(_));
    let dead_code = runs(PlannedAnalysis::DeadCode);
    let health = runs(PlannedAnalysis::Health);
    let reads = if matches!(run.command(), CommandKind::Combined | CommandKind::Audit) {
        run.validate_type_aware_selection(dead_code, health)
            .map_err(|message| {
                ProgrammaticError::new(message, 2).with_code("FALLOW_INVALID_INPUT")
            })?
    } else {
        dead_code
    };
    Ok(reads && resolves_refinement(analysis))
}

pub(super) fn resolve_for_host(
    analysis: &mut AnalysisOptions,
    run: &ResolvedRun,
) -> ProgrammaticResult<()> {
    if reads_refinement(analysis, run)? {
        analysis.type_aware = resolved_options(run)?;
    }
    Ok(())
}

/// Resolve inherited type-aware settings for a combined host using the
/// callbacks available for its planned dead-code and health sections.
pub(super) fn resolve_for_combined_host(
    options: &mut crate::programmatic::CombinedOptions,
    run: &ResolvedRun,
) -> ProgrammaticResult<()> {
    use crate::resolved_run::AnalysisSlot;
    use fallow_config::PlannedAnalysis;
    let runs = |kind| matches!(run.analysis(kind), AnalysisSlot::Runs(_));
    let dead_code = runs(PlannedAnalysis::DeadCode);
    let health = runs(PlannedAnalysis::Health);
    let reads = run
        .validate_type_aware_selection(dead_code, health)
        .map_err(|message| ProgrammaticError::new(message, 2).with_code("FALLOW_INVALID_INPUT"))?;
    if reads && resolves_combined_type_aware(options) {
        options.analysis.type_aware = resolved_options(run)?;
    }
    Ok(())
}

/// Fail with [`TYPE_AWARE_CONFIG_UNSUPPORTED`] when the environment or the
/// config of `run` turns on type-aware analysis and `type_aware` leaves the
/// choice open.
///
/// # Errors
///
/// Returns [`TYPE_AWARE_CONFIG_UNSUPPORTED`] when a layer turns type-aware
/// analysis on.
pub(super) fn reject_config_type_aware(
    type_aware: &TypeAwareOptions,
    run: &ResolvedRun,
    command: TypeAwareCommand,
) -> ProgrammaticResult<()> {
    if type_aware.enabled.is_some() {
        return Ok(());
    }
    match run_env_layer(run) {
        EnvLayer::Off => Ok(()),
        EnvLayer::On => Err(layer_refusal(TYPE_AWARE_ENV)),
        EnvLayer::Unset => refuse_config_source(run.config(), command),
    }
}

/// The `FALLOW_TYPE_AWARE` layer of a resolved run.
fn run_env_layer(run: &ResolvedRun) -> EnvLayer {
    match run.type_aware() {
        Err(_) => EnvLayer::On,
        Ok(settings) => match settings.enabled.source() {
            Source::Environment { .. } if *settings.enabled.value() => EnvLayer::On,
            Source::Environment { .. } => EnvLayer::Off,
            _ => EnvLayer::Unset,
        },
    }
}

/// Resolve the run of a route, and fail with
/// [`TYPE_AWARE_CONFIG_UNSUPPORTED`] when a layer turns type-aware analysis
/// on and `type_aware` leaves the choice open. The option and
/// `FALLOW_TYPE_AWARE` decide before the run resolves. The config layer reads
/// the config of the run. When the run does not resolve, the check reads the
/// config file at `location`, so a config that parses but does not validate
/// gives the refusal and not the validation error.
///
/// # Errors
///
/// Returns [`TYPE_AWARE_CONFIG_UNSUPPORTED`] when a layer turns type-aware
/// analysis on, and the errors of `resolve` otherwise.
pub(super) fn resolve_run_refusing_type_aware(
    analysis: &AnalysisOptions,
    command: TypeAwareCommand,
    location: ConfigLocation<'_>,
    resolve: impl FnOnce() -> ProgrammaticResult<ResolvedRun>,
) -> ProgrammaticResult<ResolvedRun> {
    if !config_layer_decides(analysis)? {
        return resolve();
    }
    match resolve() {
        Ok(run) => {
            refuse_config_source(run.config(), command)?;
            Ok(run)
        }
        Err(err) => {
            reject_config_type_aware_at(analysis, location, command)?;
            Err(err)
        }
    }
}

/// `fallow dead-code --trace` adds semantic evidence and its completeness
/// exit when type-aware analysis is on. The typed trace has neither, so it
/// refuses a type-aware run from every layer, the `type_aware` option
/// included. `Some(false)` keeps the trace syntactic, as `--no-type-aware`
/// does. The option check comes before the config load.
///
/// # Errors
///
/// Returns [`TYPE_AWARE_CONFIG_UNSUPPORTED`] when the option or a layer turns
/// type-aware analysis on, and the errors of `resolve` otherwise.
pub(super) fn resolve_trace_run(
    analysis: &AnalysisOptions,
    location: ConfigLocation<'_>,
    resolve: impl FnOnce() -> ProgrammaticResult<ResolvedRun>,
) -> ProgrammaticResult<ResolvedRun> {
    if analysis.type_aware.requested() {
        return Err(type_aware_refusal(
            "analysis.typeAware",
            "the programmatic trace has no semantic evidence; run the `fallow` CLI",
        ));
    }
    resolve_run_refusing_type_aware(analysis, TypeAwareCommand::Analysis, location, resolve)
}

/// Where the project config of a run lives.
#[derive(Clone, Copy)]
pub(super) struct ConfigLocation<'a> {
    pub root: &'a Path,
    pub config_path: Option<&'a Path>,
    pub allow_remote_extends: bool,
}

impl<'a> ConfigLocation<'a> {
    /// The config location of a resolved analysis context.
    pub(super) fn of(resolved: &'a ProgrammaticAnalysisContext) -> Self {
        Self {
            root: resolved.root(),
            config_path: resolved.config_path().as_deref(),
            allow_remote_extends: resolved.allow_remote_extends(),
        }
    }
}

/// Return true if the environment or project settings request type-aware
/// analysis and the caller did not set an explicit option.
#[must_use]
pub fn layers_turn_on_type_aware(analysis: &AnalysisOptions) -> bool {
    if analysis.type_aware.enabled.is_some() {
        return false;
    }
    let Ok(root) = crate::programmatic::context::resolve_analysis_root(analysis.root.as_deref())
    else {
        return false;
    };
    let location = ConfigLocation {
        root: &root,
        config_path: analysis.config_path.as_deref(),
        allow_remote_extends: analysis.allow_remote_extends,
    };
    matches!(
        reject_config_type_aware_at(analysis, location, TypeAwareCommand::Analysis),
        Err(err) if err.code.as_deref() == Some(TYPE_AWARE_CONFIG_UNSUPPORTED)
    )
}

/// [`reject_config_type_aware`] for a caller without a resolved run. It
/// reads the config file only when the environment leaves the choice open.
pub(super) fn reject_config_type_aware_at(
    analysis: &AnalysisOptions,
    location: ConfigLocation<'_>,
    command: TypeAwareCommand,
) -> ProgrammaticResult<()> {
    if !config_layer_decides(analysis)? {
        return Ok(());
    }
    let (code_config, env) = super::resolve_programmatic_code_config(analysis)?;
    let config = load_config_file(
        location.root,
        location.config_path,
        location.allow_remote_extends,
        code_config,
        &env,
    )?
    .map(Cow::<FallowConfig>::Owned);
    match config {
        Some(config) => refuse_config_source(&config, command),
        None => Ok(()),
    }
}

/// Whether the config decides type-aware analysis: `false` when the
/// `type_aware` option or `FALLOW_TYPE_AWARE` decides it. The variable comes
/// from the environment snapshot of the call.
///
/// # Errors
///
/// Returns [`TYPE_AWARE_CONFIG_UNSUPPORTED`] when `FALLOW_TYPE_AWARE` turns
/// type-aware analysis on.
fn config_layer_decides(analysis: &AnalysisOptions) -> ProgrammaticResult<bool> {
    // An explicit choice wins over the environment and the config, as the
    // `--type-aware` and `--no-type-aware` flags do.
    if analysis.type_aware.enabled.is_some() {
        return Ok(false);
    }
    match env_layer(&run::host_env(analysis)) {
        EnvLayer::Off => Ok(false),
        EnvLayer::On => Err(layer_refusal(TYPE_AWARE_ENV)),
        EnvLayer::Unset => Ok(true),
    }
}

fn refuse_config_source(
    config: &FallowConfig,
    command: TypeAwareCommand,
) -> ProgrammaticResult<()> {
    config_source(config, command).map_or(Ok(()), |source| Err(layer_refusal(source)))
}

fn layer_refusal(source: &str) -> ProgrammaticError {
    type_aware_refusal(
        source,
        "the programmatic API runs it only when the `type_aware` option requests it; set that option or run the `fallow` CLI",
    )
}

fn type_aware_refusal(source: &str, reason: &str) -> ProgrammaticError {
    ProgrammaticError::new(
        format!("`{source}` turns on type-aware analysis, but {reason}"),
        2,
    )
    .with_code(TYPE_AWARE_CONFIG_UNSUPPORTED)
    .with_context(source)
}

#[derive(Debug, PartialEq, Eq)]
enum EnvLayer {
    Off,
    /// On, or a value the CLI rejects. A caller that falls back to the CLI
    /// then reports the CLI's validation error.
    On,
    Unset,
}

/// The `FALLOW_TYPE_AWARE` layer of a snapshot, with the parse of the CLI.
fn env_layer(env: &EnvSnapshot) -> EnvLayer {
    match env.parse(EnvVar::TypeAware, fallow_config::bool_env_value) {
        Ok(Some(false)) => EnvLayer::Off,
        Ok(Some(true)) | Err(_) => EnvLayer::On,
        Ok(None) => EnvLayer::Unset,
    }
}

fn config_source(config: &FallowConfig, command: TypeAwareCommand) -> Option<&'static str> {
    if matches!(command, TypeAwareCommand::Audit)
        && let Some(enabled) = config.audit.type_aware
    {
        return enabled.then_some("audit.typeAware");
    }
    config.type_aware.enabled.then_some("typeAware.enabled")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_layer_follows_the_cli_values() {
        let layer = |value| env_layer(&EnvSnapshot::from_pairs(&[(TYPE_AWARE_ENV, value)], None));
        for off in ["0", "false", " OFF ", "no"] {
            assert_eq!(layer(off), EnvLayer::Off, "{off}");
        }
        for on in ["1", "true", "yes", "on", "maybe"] {
            assert_eq!(layer(on), EnvLayer::On, "{on}");
        }
        assert_eq!(env_layer(&EnvSnapshot::none()), EnvLayer::Unset);
    }

    /// An explicit choice returns before the environment or the config is
    /// read, as `--type-aware` and `--no-type-aware` win over both. The root
    /// does not exist, so a config read would fail.
    #[test]
    fn explicit_choice_wins_before_the_environment_and_the_config() {
        for enabled in [Some(true), Some(false)] {
            let options = AnalysisOptions {
                type_aware: TypeAwareOptions {
                    enabled,
                    ..TypeAwareOptions::default()
                },
                ..AnalysisOptions::default()
            };
            let location = ConfigLocation {
                root: Path::new("/fallow-no-such-root"),
                config_path: Some(Path::new("/fallow-no-such-root/.fallowrc.json")),
                allow_remote_extends: false,
            };
            assert!(
                reject_config_type_aware_at(&options, location, TypeAwareCommand::Audit).is_ok(),
                "{enabled:?}"
            );
        }
    }

    fn dead_code_with_env(
        root: &Path,
        env: &[(&str, &str)],
        enabled: Option<bool>,
    ) -> ProgrammaticResult<fallow_output::runtime_output::DeadCodeProgrammaticOutput> {
        let options = crate::programmatic::DeadCodeOptions {
            analysis: crate::programmatic::AnalysisOptions {
                root: Some(root.to_path_buf()),
                threads: Some(1),
                no_cache: true,
                type_aware: TypeAwareOptions {
                    enabled,
                    ..TypeAwareOptions::default()
                },
                host: Some(fallow_config::HostInputs {
                    surface: fallow_config::Surface::Api,
                    env: fallow_config::EnvSnapshot::from_pairs(env, Some(root)),
                }),
                ..crate::programmatic::AnalysisOptions::default()
            },
            ..crate::programmatic::DeadCodeOptions::default()
        };
        crate::programmatic::run_dead_code(&options)
    }

    fn project() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir(dir.path().join(".git")).expect("git marker");
        std::fs::write(dir.path().join("package.json"), r#"{"name":"app"}"#).expect("package.json");
        dir
    }

    /// The typed route reads `FALLOW_TYPE_AWARE` from the snapshot of the
    /// host. A value that the CLI rejects gives the refusal code with the
    /// variable as context, so a caller that falls back on the CLI shows the
    /// CLI text.
    #[test]
    fn unknown_value_keeps_the_unsupported_code() {
        let dir = project();
        for value in ["maybe", "on"] {
            let err =
                dead_code_with_env(dir.path(), &[(TYPE_AWARE_ENV, value)], None).expect_err(value);
            assert_eq!(
                err.code.as_deref(),
                Some(TYPE_AWARE_CONFIG_UNSUPPORTED),
                "{value}"
            );
            assert_eq!(err.context.as_deref(), Some(TYPE_AWARE_ENV), "{value}");
        }
        for value in ["off", "0"] {
            assert!(
                dead_code_with_env(dir.path(), &[(TYPE_AWARE_ENV, value)], None).is_ok(),
                "{value}"
            );
        }
        // An explicit option decides before the variable, as before.
        assert!(dead_code_with_env(dir.path(), &[(TYPE_AWARE_ENV, "maybe")], Some(false)).is_ok());
    }

    fn analysis_at(root: &Path, env: &[(&str, &str)], enabled: Option<bool>) -> AnalysisOptions {
        AnalysisOptions {
            root: Some(root.to_path_buf()),
            type_aware: TypeAwareOptions {
                enabled,
                ..TypeAwareOptions::default()
            },
            host: Some(fallow_config::HostInputs {
                surface: fallow_config::Surface::Mcp,
                env: fallow_config::EnvSnapshot::from_pairs(env, Some(root)),
            }),
            ..AnalysisOptions::default()
        }
    }

    /// The MCP server loads the config before the analysis, for the coverage
    /// inputs and for the choice of the task. The user creates the checkout
    /// after a load that refused a path above the package (#6977).
    #[test]
    fn a_config_load_before_the_analysis_sees_a_new_checkout() {
        type Load = fn(&AnalysisOptions) -> bool;

        let config = r#"{"codeowners":"../CODEOWNERS","typeAware":{"enabled":true}}"#;
        let loads: [(&str, Load); 2] = [
            ("health config", |options| {
                matches!(super::super::load_health_config(options), Ok(Some(_)))
            }),
            ("type-aware choice", layers_turn_on_type_aware),
        ];
        for (name, load) in loads {
            let checkout = tempfile::tempdir().expect("temp dir");
            let root = checkout.path().join("app");
            std::fs::create_dir(&root).expect("app dir");
            std::fs::write(root.join("package.json"), r#"{"name":"app"}"#).expect("package.json");
            std::fs::write(root.join(".fallowrc.json"), config).expect("config");
            std::fs::write(checkout.path().join("CODEOWNERS"), "* @team\n").expect("CODEOWNERS");
            let options = analysis_at(&root, &[], None);

            assert!(!load(&options), "{name}: the path leaves the project");
            std::fs::create_dir(checkout.path().join(".git")).expect("git marker");
            assert!(load(&options), "{name}: the path is inside the checkout");
        }
    }

    #[test]
    fn layers_turn_on_type_aware_follows_the_runner_precedence() {
        let plain = project();
        assert!(!layers_turn_on_type_aware(&analysis_at(
            plain.path(),
            &[],
            None
        )));
        assert!(layers_turn_on_type_aware(&analysis_at(
            plain.path(),
            &[(TYPE_AWARE_ENV, "1")],
            None
        )));
        assert!(!layers_turn_on_type_aware(&analysis_at(
            plain.path(),
            &[(TYPE_AWARE_ENV, "1")],
            Some(false)
        )));

        let configured = project();
        std::fs::write(
            configured.path().join(".fallowrc.json"),
            r#"{"typeAware":{"enabled":true}}"#,
        )
        .expect("config");
        assert!(layers_turn_on_type_aware(&analysis_at(
            configured.path(),
            &[],
            None
        )));
        assert!(!layers_turn_on_type_aware(&analysis_at(
            configured.path(),
            &[(TYPE_AWARE_ENV, "0")],
            None
        )));
        assert!(!layers_turn_on_type_aware(&analysis_at(
            configured.path(),
            &[],
            Some(true)
        )));
    }

    #[test]
    fn a_config_that_does_not_load_gives_false() {
        let broken = project();
        std::fs::write(broken.path().join(".fallowrc.json"), "{ not json").expect("config");
        assert!(!layers_turn_on_type_aware(&analysis_at(
            broken.path(),
            &[],
            None
        )));
        assert!(!layers_turn_on_type_aware(&analysis_at(
            Path::new("/fallow-no-such-root"),
            &[],
            None
        )));
    }

    #[test]
    fn audit_key_wins_over_the_top_level_key_for_audit_only() {
        let mut config = FallowConfig::default();
        config.type_aware.enabled = true;
        config.audit.type_aware = Some(false);
        assert_eq!(config_source(&config, TypeAwareCommand::Audit), None);
        assert_eq!(
            config_source(&config, TypeAwareCommand::Analysis),
            Some("typeAware.enabled")
        );

        config.type_aware.enabled = false;
        config.audit.type_aware = Some(true);
        assert_eq!(
            config_source(&config, TypeAwareCommand::Audit),
            Some("audit.typeAware")
        );
        assert_eq!(config_source(&config, TypeAwareCommand::Analysis), None);
    }
}
