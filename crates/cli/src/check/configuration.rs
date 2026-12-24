//! Configuration for dead-code and architecture requests.
use crate::check::CheckFlags;
use fallow_engine::resolved_run::SessionAdjustmentsFlags;
use std::path::{Path, PathBuf};

use fallow_engine::resolved_run::{ResolvedRun, SessionAdjustments, TypeAwareSettings};

use super::*;

pub(super) fn prepare_check_config(
    opts: &CheckOptions<'_>,
) -> Result<SessionAdjustments, ExitCode> {
    let config = opts.run.config();
    debug_assert!(
        !opts.flags.contains(CheckFlags::INCLUDE_ENTRY_EXPORTS) || config.include_entry_exports()
    );
    let request = TypeAwareRequest {
        enabled: opts.type_aware,
        config_override: opts.type_aware_config_override,
        projects: opts.type_aware_projects,
        require: opts.type_aware_require,
        finding_filters_active: matches!(
            opts.filters.selection,
            fallow_types::finding_filter_set::Selection::Only(_)
        ),
    };
    let values = type_aware_values(
        Some(opts.run.run()),
        &request,
        &config.type_aware,
        &config.root,
    )
    .map_err(|message| emit_input_error(&message, opts.output))?;
    super::validate_effective_type_aware_options(opts, values.enabled)?;
    super::validate_effective_type_aware_output(opts.output, values.enabled)?;
    let mut rules = config.rules.clone();
    opts.filters.activate_explicit_opt_ins(&mut rules);
    Ok(SessionAdjustments {
        rules: Some(rules),
        type_aware: Some(values.into_section(&config.type_aware)),
        flags: fallow_types::flag_set!(SessionAdjustmentsFlags {
            APPLY_TYPE_AWARE_DEFAULTS: !request.finding_filters_active,
            SHARED_STATE: opts
                .filters
                .selection
                .explicit()
                .includes(Selector::SharedState),
            SHOW_CASCADE: opts.flags.contains(CheckFlags::SHOW_CASCADE),
            FAIL_ON_PARSE_ERROR: opts.flags.contains(CheckFlags::FAIL_ON_PARSE_ERROR),
        }),
        analysis_snapshot: Some(opts.analysis_snapshot),
        ..Default::default()
    })
}

/// The type-aware flags of one command, and the command-scoped config key
/// (`audit.typeAware`).
#[derive(Clone, Copy, Default)]
pub struct TypeAwareRequest<'a> {
    /// `Some(true)` for `--type-aware`, `Some(false)` for `--no-type-aware`.
    pub enabled: Option<bool>,
    /// The command-scoped config key, below the flags and
    /// `FALLOW_TYPE_AWARE`, above `typeAware.enabled`.
    pub config_override: Option<bool>,
    /// `--type-aware-project`. An empty list is not set.
    pub projects: &'a [PathBuf],
    /// `--type-aware-require`.
    pub require: Option<fallow_config::TypeAwareRequire>,
    /// Whether `--<rule>` filter flags select the reported finding
    /// types. See [`ResolvedConfig::apply_type_aware_rule_defaults`].
    pub finding_filters_active: bool,
}

/// The type-aware settings of one command.
pub struct TypeAwareValues {
    /// Whether the command runs the type-aware companion.
    pub enabled: bool,
    /// The TypeScript project configs.
    pub projects: Vec<PathBuf>,
    /// The completeness policy.
    pub require: fallow_config::TypeAwareRequire,
}

impl TypeAwareValues {
    pub fn into_section(
        self,
        section: &fallow_config::TypeAwareConfig,
    ) -> fallow_config::TypeAwareConfig {
        fallow_config::TypeAwareConfig {
            enabled: self.enabled,
            projects: self
                .projects
                .into_iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect(),
            require: self.require,
            require_explicit: section.require_explicit,
            api_entry_points: section.api_entry_points.clone(),
        }
    }
}

impl TypeAwareRequest<'_> {
    // An audit can use the head override with a different base config.
    // Some commands also ignore flags that the run received.
    fn matches_run(&self, run: &ResolvedRun, section: &fallow_config::TypeAwareConfig) -> bool {
        let inputs = run.type_aware_inputs();
        let audit = match run.command() {
            fallow_config::CommandKind::Audit => run.config().audit.type_aware,
            _ => None,
        };
        self.enabled == inputs.enabled.as_ref().map(|input| input.value)
            && self.require == inputs.require.as_ref().map(|input| input.value)
            && self.projects
                == inputs
                    .projects
                    .as_ref()
                    .map_or(&[][..], |input| input.value.as_slice())
            && self.config_override == audit
            && section == &run.config().type_aware
    }
}

/// The type-aware settings of a command. The order is the flags of
/// `request`, then the environment, then the command-scoped key of
/// `request`, then `section`. The environment is the snapshot of `run`;
/// without a run (a benchmark hook or a unit test) it is the process
/// environment.
///
/// The flags and the command-scoped key come from `request`, not from the
/// run inputs: a command that reads no type-aware flag (such as
/// `decision-surface`) passes none, also when the command line has one.
///
/// # Errors
///
/// Returns the message of a `FALLOW_TYPE_AWARE` or
/// `FALLOW_TYPE_AWARE_REQUIRE` value that the command cannot use, and of an
/// explicit list or policy with analysis off or a missing selected tsconfig.
pub fn type_aware_values(
    run: Option<&ResolvedRun>,
    request: &TypeAwareRequest<'_>,
    section: &fallow_config::TypeAwareConfig,
    root: &Path,
) -> Result<TypeAwareValues, String> {
    let command_settings;
    let settings = if let Some(run) = run.filter(|run| request.matches_run(run, section)) {
        run.type_aware().map_err(|err| err.message())?
    } else {
        command_settings = command_type_aware_settings(run, request, section, root)?;
        &command_settings
    };
    validate_settings(run, settings, root)?;
    Ok(TypeAwareValues {
        enabled: *settings.enabled.value(),
        projects: settings.projects.value().clone(),
        require: *settings.require.value(),
    })
}

/// Check the type-aware decisions shown by `config show --resolved` against
/// the same inputs as the selected analyses.
pub fn validate_resolved_type_aware_inputs(run: &ResolvedRun) -> Result<(), String> {
    use fallow_config::PlannedAnalysis;
    use fallow_engine::resolved_run::AnalysisSlot;
    let runs = |kind| matches!(run.analysis(kind), AnalysisSlot::Runs(_));
    if run.validate_type_aware_selection(
        runs(PlannedAnalysis::DeadCode),
        runs(PlannedAnalysis::Health),
    )? {
        let settings = run.type_aware().map_err(|error| error.message())?;
        validate_settings(Some(run), settings, run.root().value())?;
    }
    validate_external_code(run)
}

/// Check that the run of the command line reads
/// `--type-aware-run-external-code`. Internal passes, such as the base side of
/// an audit, can turn type-aware analysis off, so they must not call this.
///
/// # Errors
///
/// Returns the message when type-aware analysis is off, and when no selected
/// analysis reads it.
pub fn validate_external_code(run: &ResolvedRun) -> Result<(), String> {
    use fallow_config::{CommandKind, PlannedAnalysis};
    use fallow_engine::resolved_run::AnalysisSlot;
    if !fallow_type_aware::external_code_permitted() {
        return Ok(());
    }
    // An invalid setting gets its own error from the command.
    let Ok(settings) = run.type_aware() else {
        return Ok(());
    };
    if !settings.enabled.value() {
        return Err(RUN_EXTERNAL_CODE_DISABLED_MESSAGE.to_owned());
    }
    let runs = |kind| matches!(run.analysis(kind), AnalysisSlot::Runs(_));
    let reads = match run.command() {
        CommandKind::Audit => runs(PlannedAnalysis::DeadCode),
        CommandKind::Combined => runs(PlannedAnalysis::DeadCode) || runs(PlannedAnalysis::Health),
        CommandKind::Duplication => false,
        _ => true,
    };
    validate_external_code_reader(reads)
}

/// Reject `--type-aware-run-external-code` when no analysis of the run reads
/// it. A baseline prune selects its analyses from the baseline files, so it
/// calls this after that selection.
///
/// # Errors
///
/// Returns the message when `reads` is false and the flag is given.
pub fn validate_external_code_reader(reads: bool) -> Result<(), String> {
    if reads || !fallow_type_aware::external_code_permitted() {
        return Ok(());
    }
    Err("--type-aware-run-external-code has no effect, because this run skips the analyses that read it. Remove the option or include the dead-code analysis.".to_owned())
}

fn validate_settings(
    run: Option<&ResolvedRun>,
    settings: &TypeAwareSettings,
    root: &Path,
) -> Result<(), String> {
    if let Some(run) = run {
        run.validate_type_aware_projects(settings)?;
    } else {
        settings.validate_projects(root, fallow_config::Surface::Cli)?;
    }
    if !settings.enabled.value()
        && matches!(
            settings.require.source(),
            fallow_types::sourced::Source::Given { .. }
        )
    {
        return Err(TYPE_AWARE_REQUIRE_DISABLED_MESSAGE.to_owned());
    }
    Ok(())
}

fn command_type_aware_settings(
    run: Option<&ResolvedRun>,
    request: &TypeAwareRequest<'_>,
    section: &fallow_config::TypeAwareConfig,
    root: &Path,
) -> Result<TypeAwareSettings, String> {
    let inputs = fallow_config::TypeAwareInputs {
        enabled: request.enabled.map(|on| given(on, "--type-aware")),
        projects: (!request.projects.is_empty())
            .then(|| given(request.projects.to_vec(), "--type-aware-project")),
        require: request
            .require
            .map(|require| given(require, "--type-aware-require")),
    };
    // The resolver reads the command-scoped key for an audit only.
    let command = if request.config_override.is_some() {
        fallow_config::CommandKind::Audit
    } else {
        fallow_config::CommandKind::DeadCode
    };
    let captured;
    let env = if let Some(run) = run {
        run.env()
    } else {
        captured = fallow_config::EnvSnapshot::capture();
        &captured
    };
    fallow_engine::resolved_run::decide_type_aware(
        command,
        &inputs,
        env,
        fallow_engine::resolved_run::TypeAwareConfigInput {
            section,
            audit: request.config_override,
            file: run.and_then(|run| run.config_file().value().as_deref()),
            root: Some(root),
        },
    )
    .map_err(|err| err.message())
}

/// Error message when `--type-aware-require` is passed while effective
/// type-aware analysis is off.
const TYPE_AWARE_REQUIRE_DISABLED_MESSAGE: &str = "--type-aware-require requires --type-aware, FALLOW_TYPE_AWARE=1, or typeAware.enabled in config";

/// Error message when `--type-aware-run-external-code` is passed while
/// effective type-aware analysis is off.
const RUN_EXTERNAL_CODE_DISABLED_MESSAGE: &str = "--type-aware-run-external-code requires --type-aware, FALLOW_TYPE_AWARE=1, or typeAware.enabled in config";

const fn given<T>(value: T, flag: &'static str) -> fallow_types::sourced::Given<T> {
    fallow_types::sourced::Given {
        value,
        origin: fallow_types::sourced::Origin::Flag(flag),
    }
}

/// Write the type-aware settings of a command into `config`, with the rule
/// defaults of a type-aware run. An input error prints with the output format
/// and gives exit code 2.
///
/// # Errors
///
/// Returns exit code 2 for a `FALLOW_TYPE_AWARE` or
/// `FALLOW_TYPE_AWARE_REQUIRE` value that the command cannot use.
pub fn apply_type_aware_overrides_from(
    run: Option<&ResolvedRun>,
    output: OutputFormat,
    request: &TypeAwareRequest<'_>,
    config: &mut ResolvedConfig,
) -> Result<(), ExitCode> {
    let values = type_aware_values(run, request, &config.type_aware, &config.root)
        .map_err(|message| emit_input_error(&message, output))?;
    config.type_aware = values.into_section(&config.type_aware);
    config.apply_type_aware_rule_defaults(request.finding_filters_active);
    Ok(())
}
