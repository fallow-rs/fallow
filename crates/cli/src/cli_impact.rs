use std::path::Path;
use std::process::ExitCode;

use crate::exit_codes::INVALID_INPUT;
use crate::impact;
use crate::report::sink::outln;
use crate::telemetry;

#[derive(Clone, Copy, clap::Subcommand)]
pub enum ImpactCli {
    /// Enable local Impact tracking for this project.
    Enable,
    /// Disable Impact tracking for this project without deleting existing history.
    Disable,
    /// Set the user-wide default for new projects (`on` or `off`). Per-project `enable` or `disable` overrides this default.
    Default {
        /// Use `on` to record in every project by default, or `off` to require `fallow project impact enable` per project.
        #[arg(value_enum)]
        state: ToggleState,
    },
    /// Delete stored Impact history for this project (or all projects with `--all`).
    Reset {
        /// Delete stored Impact history for every project.
        #[arg(long)]
        all: bool,
    },
    /// Show whether Impact tracking is enabled and how much history exists.
    Status,
    /// Print a compact, path-free summary line for shell and editor status bars.
    Statusline,
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub enum ToggleState {
    On,
    Off,
}

/// Row ordering for `fallow project impact --all`.
#[derive(Clone, Copy, clap::ValueEnum)]
pub enum ImpactSortCli {
    /// Most recently recorded project first (default).
    Recent,
    /// Most resolved findings first.
    Resolved,
    /// Most contained commits first.
    Contained,
    /// Alphabetical by project label.
    Name,
}

impl ImpactSortCli {
    const fn to_impact(self) -> impact::CrossRepoSort {
        match self {
            Self::Recent => impact::CrossRepoSort::Recent,
            Self::Resolved => impact::CrossRepoSort::Resolved,
            Self::Contained => impact::CrossRepoSort::Contained,
            Self::Name => impact::CrossRepoSort::Name,
        }
    }
}

/// The `fallow project impact --all` cross-repo view options, bundled so
/// `dispatch_impact` takes one parameter instead of three.
#[derive(Clone, Copy)]
pub struct ImpactCrossRepoOpts {
    pub all: bool,
    pub sort: ImpactSortCli,
    pub limit: Option<usize>,
}

pub fn dispatch_impact(
    root: &Path,
    quiet: bool,
    output: fallow_config::OutputFormat,
    json_style: crate::json_style::JsonStyle,
    subcommand: Option<ImpactCli>,
    cross_repo: ImpactCrossRepoOpts,
) -> ExitCode {
    let ImpactCrossRepoOpts { all, sort, limit } = cross_repo;
    if all {
        if subcommand.is_some() {
            return crate::emit_known_failure(
                "`fallow project impact --all` is a read-only cross-repo view and cannot be combined \
                 with a subcommand",
                INVALID_INPUT,
                output,
                telemetry::FailureReason::Validation,
            );
        }
        return render_impact_all(quiet, output, json_style, sort, limit);
    }
    match subcommand {
        Some(ImpactCli::Enable) => impact_enable(root, quiet, output, json_style),
        Some(ImpactCli::Disable) => impact_disable(root, quiet, output, json_style),
        Some(ImpactCli::Default { state }) => impact_set_default(state, quiet, output, json_style),
        Some(ImpactCli::Reset { all }) => impact_reset(root, all, quiet, output, json_style),
        Some(ImpactCli::Statusline) => render_impact_statusline(root),
        Some(ImpactCli::Status) if matches!(output, fallow_config::OutputFormat::Human) => {
            render_impact_status_human(root, quiet)
        }
        Some(ImpactCli::Status) | None => render_impact_status(root, quiet, output, json_style),
    }
}

/// Render the stable status-bar surface. This deliberately ignores the global
/// output format and quiet flag so callers always receive exactly one
/// path-free plain-text line.
pub fn render_impact_statusline(root: &Path) -> ExitCode {
    let rendered = match impact::load_statusline(root) {
        Ok(store) => impact::render_statusline(&impact::build_report(&store)),
        Err(impact::StatuslineLoadError::DataUnavailable) => {
            impact::render_statusline_unavailable()
        }
        Err(impact::StatuslineLoadError::NewerSchema) => impact::render_statusline_newer_schema(),
    };
    outln!("{rendered}");
    ExitCode::SUCCESS
}

/// Reject formats other than human and JSON before mutating the Impact store.
fn validate_mutation_format(
    subcommand: &str,
    output: fallow_config::OutputFormat,
    json_style: crate::json_style::JsonStyle,
) -> Result<(), ExitCode> {
    if matches!(
        output,
        fallow_config::OutputFormat::Human | fallow_config::OutputFormat::Json
    ) {
        return Ok(());
    }
    Err(crate::emit_known_failure_with_style(
        &format!(
            "`fallow project impact {subcommand}` supports only `--format human` or `--format json`."
        ),
        INVALID_INPUT,
        output,
        json_style,
        telemetry::FailureReason::UnsupportedFormat,
    ))
}

fn emit_mutation_json(
    output: fallow_output::ImpactMutationOutput,
    json_style: crate::json_style::JsonStyle,
) -> ExitCode {
    let value = fallow_output::serialize_impact_mutation_json_output(
        output,
        crate::output_runtime::telemetry_analysis_run_id().as_deref(),
    )
    .unwrap_or_else(|_| serde_json::json!({"error":"failed to serialize impact mutation"}));
    let rendered = json_style
        .serialize_report(value)
        .unwrap_or_else(|_| "{\"error\":\"failed to serialize impact mutation\"}".to_owned());
    outln!("{rendered}");
    ExitCode::SUCCESS
}

/// Enable Fallow Impact for this project; print the first-enable guidance.
fn impact_enable(
    root: &Path,
    quiet: bool,
    output: fallow_config::OutputFormat,
    json_style: crate::json_style::JsonStyle,
) -> ExitCode {
    if let Err(code) = validate_mutation_format("enable", output, json_style) {
        return code;
    }
    let newly = match impact::enable(root) {
        Ok(newly) => newly,
        Err(err) => return refuse_store_change(&err, output, json_style),
    };
    if matches!(output, fallow_config::OutputFormat::Json) {
        return emit_mutation_json(
            fallow_output::ImpactMutationOutput {
                schema_version: fallow_output::ImpactMutationSchemaVersion::V1,
                action: fallow_output::ImpactMutationAction::Enable,
                enabled: Some(true),
                changed: Some(newly),
                default: None,
                scope: None,
                removed: None,
            },
            json_style,
        );
    }
    if !quiet {
        if newly {
            outln!(
                "Fallow Impact enabled for this project. Each `fallow audit` / pre-commit \
                 gate run is recorded in your user config dir (never written into the \
                 repo, never uploaded)."
            );
            outln!(
                "Tip: run `{} init --hooks` (or add `--gate-marker pre-commit` to \
                 your existing hook's `fallow audit` line) so blocked-then-fixed \
                 commits are recorded as contained.",
                crate::report::suggestions::fallow_command()
            );
        } else {
            outln!("Fallow Impact is already enabled.");
        }
    }
    ExitCode::SUCCESS
}

/// Report a store change that was not saved. The store stays unchanged.
fn refuse_store_change(
    err: &impact::StoreWriteError,
    output: fallow_config::OutputFormat,
    json_style: crate::json_style::JsonStyle,
) -> ExitCode {
    let reason = match err {
        impact::StoreWriteError::Read(_) => telemetry::FailureReason::Validation,
        impact::StoreWriteError::NoConfigDir | impact::StoreWriteError::Io { .. } => {
            telemetry::FailureReason::Unknown
        }
    };
    crate::emit_known_failure_with_style(&err.message(), INVALID_INPUT, output, json_style, reason)
}

/// Disable Fallow Impact for this project; history is retained.
fn impact_disable(
    root: &Path,
    quiet: bool,
    output: fallow_config::OutputFormat,
    json_style: crate::json_style::JsonStyle,
) -> ExitCode {
    if let Err(code) = validate_mutation_format("disable", output, json_style) {
        return code;
    }
    let was_enabled = match impact::disable(root) {
        Ok(was_enabled) => was_enabled,
        Err(err) => return refuse_store_change(&err, output, json_style),
    };
    if matches!(output, fallow_config::OutputFormat::Json) {
        return emit_mutation_json(
            fallow_output::ImpactMutationOutput {
                schema_version: fallow_output::ImpactMutationSchemaVersion::V1,
                action: fallow_output::ImpactMutationAction::Disable,
                enabled: Some(false),
                changed: Some(was_enabled),
                default: None,
                scope: None,
                removed: None,
            },
            json_style,
        );
    }
    if !quiet {
        outln!(
            "{}",
            if was_enabled {
                "Fallow Impact disabled. Existing history is retained."
            } else {
                "Fallow Impact was already disabled."
            }
        );
    }
    ExitCode::SUCCESS
}

/// Set the user-global Impact default for new projects.
fn impact_set_default(
    state: ToggleState,
    quiet: bool,
    output: fallow_config::OutputFormat,
    json_style: crate::json_style::JsonStyle,
) -> ExitCode {
    if let Err(code) = validate_mutation_format("default", output, json_style) {
        return code;
    }
    let on = matches!(state, ToggleState::On);
    let changed = match impact::set_global_default(on) {
        Ok(changed) => changed,
        Err(err) => return refuse_store_change(&err, output, json_style),
    };
    let verb = if on { "on" } else { "off" };
    if matches!(output, fallow_config::OutputFormat::Json) {
        return emit_mutation_json(
            fallow_output::ImpactMutationOutput {
                schema_version: fallow_output::ImpactMutationSchemaVersion::V1,
                action: fallow_output::ImpactMutationAction::Default,
                enabled: Some(on),
                changed: Some(changed),
                default: Some(if on {
                    fallow_output::ImpactDefaultState::On
                } else {
                    fallow_output::ImpactDefaultState::Off
                }),
                scope: None,
                removed: None,
            },
            json_style,
        );
    }
    if !quiet {
        let body = if on {
            "New projects now record Impact by default. A per-project `fallow project impact \
             disable` still opts that repo out."
        } else {
            "New projects no longer record by default; run `fallow project impact enable` per \
             project to opt in."
        };
        if changed {
            outln!("Fallow Impact default set to {verb}. {body}");
        } else {
            outln!("Fallow Impact default was already {verb}.");
        }
    }
    ExitCode::SUCCESS
}

/// Reset Impact history for this project, or every project with `--all`.
fn impact_reset(
    root: &Path,
    all: bool,
    quiet: bool,
    output: fallow_config::OutputFormat,
    json_style: crate::json_style::JsonStyle,
) -> ExitCode {
    if let Err(code) = validate_mutation_format("reset", output, json_style) {
        return code;
    }
    let removed = if all {
        match impact::reset_all(root) {
            Ok(removed) => removed,
            Err(err) => return refuse_store_change(&err, output, json_style),
        }
    } else {
        match impact::reset(root) {
            Ok(removed) => removed,
            Err(err) => return refuse_store_change(&err, output, json_style),
        }
    };
    if matches!(output, fallow_config::OutputFormat::Json) {
        return emit_mutation_json(
            fallow_output::ImpactMutationOutput {
                schema_version: fallow_output::ImpactMutationSchemaVersion::V1,
                action: fallow_output::ImpactMutationAction::Reset,
                enabled: None,
                changed: None,
                default: None,
                scope: Some(if all {
                    fallow_output::ImpactResetScope::All
                } else {
                    fallow_output::ImpactResetScope::Project
                }),
                removed: Some(removed),
            },
            json_style,
        );
    }
    if !quiet {
        let message = match (all, removed) {
            (true, true) => "Removed all Fallow Impact history.",
            (true, false) => "No Fallow Impact history to remove.",
            (false, true) => "Removed this project's Fallow Impact history.",
            (false, false) => "No Fallow Impact history for this project.",
        };
        outln!("{message}");
    }
    ExitCode::SUCCESS
}

/// Print the short human view of `fallow project impact status`: the tracking state,
/// the record count, the store file and the store key. Bare `fallow project impact`
/// prints the full report.
fn render_impact_status_human(root: &Path, quiet: bool) -> ExitCode {
    let report = impact::build_report(&impact::load(root));
    let store = impact::store_path(root).map_or_else(
        || "(no user config dir resolved; not persisted)".to_owned(),
        |path| path.display().to_string(),
    );
    let key = impact::resolved_project_key(root);
    outln!("{}", status_human(&report, &store, &key, quiet));
    ExitCode::SUCCESS
}

fn status_human(
    report: &fallow_output::ImpactReport,
    store: &str,
    key: &str,
    quiet: bool,
) -> String {
    use fallow_output::EnabledSource;
    let tracking = match (report.enabled, report.enabled_source) {
        (true, EnabledSource::Project) => "on (enabled for this project)",
        (true, EnabledSource::User) => "on (user-global default)",
        (true, EnabledSource::Default) => "on",
        (false, EnabledSource::Project) => "off (disabled for this project)",
        (false, EnabledSource::User | EnabledSource::Default) => "off",
    };
    let mut out = format!(
        "FALLOW IMPACT STATUS\n\n  Tracking: {tracking}\n  Records: {}\n  Store file: {store}\n  Store key: {key}\n",
        report.record_count
    );
    if !quiet {
        out.push_str(if report.enabled {
            "\nRun `fallow project impact` for the full report."
        } else {
            "\nRun `fallow project impact enable` to turn tracking on."
        });
    }
    out.trim_end().to_owned()
}

fn render_impact_status(
    root: &Path,
    quiet: bool,
    output: fallow_config::OutputFormat,
    json_style: crate::json_style::JsonStyle,
) -> ExitCode {
    let store = impact::load(root);
    let report = impact::build_report(&store);
    let is_human = matches!(output, fallow_config::OutputFormat::Human);
    let rendered = match output {
        fallow_config::OutputFormat::Json => impact::render_json_with_style(&report, json_style),
        fallow_config::OutputFormat::Markdown => impact::render_markdown(&report),
        fallow_config::OutputFormat::Human => impact::render_human(&report),
        fallow_config::OutputFormat::Sarif
        | fallow_config::OutputFormat::Compact
        | fallow_config::OutputFormat::CodeClimate
        | fallow_config::OutputFormat::PrCommentGithub
        | fallow_config::OutputFormat::PrCommentGitlab
        | fallow_config::OutputFormat::ReviewGithub
        | fallow_config::OutputFormat::ReviewGitlab
        | fallow_config::OutputFormat::Badge
        | fallow_config::OutputFormat::GithubAnnotations
        | fallow_config::OutputFormat::GithubSummary => {
            return crate::emit_known_failure(
                "project impact supports human, json, and markdown output",
                INVALID_INPUT,
                output,
                telemetry::FailureReason::UnsupportedFormat,
            );
        }
    };
    outln!("{rendered}");
    if is_human && !quiet {
        outln!("  Store key: {}", impact::resolved_project_key(root));
        match impact::store_path(root) {
            Some(path) => outln!("  Store file: {}", path.display()),
            None => outln!("  Store file: (no user config dir resolved; not persisted)"),
        }
    }
    ExitCode::SUCCESS
}

/// Render the cross-repo `fallow project impact --all` roll-up. Reads the user config
/// dir; never reads `--root`. Human output adds one store-dir discoverability
/// line gated on `is_human && !quiet`; JSON/markdown stay path-free.
fn render_impact_all(
    quiet: bool,
    output: fallow_config::OutputFormat,
    json_style: crate::json_style::JsonStyle,
    sort: ImpactSortCli,
    limit: Option<usize>,
) -> ExitCode {
    let report = impact::aggregate(sort.to_impact());
    let is_human = matches!(output, fallow_config::OutputFormat::Human);
    let rendered = match output {
        fallow_config::OutputFormat::Json => {
            impact::render_cross_repo_json_with_style(&report, json_style)
        }
        fallow_config::OutputFormat::Markdown => impact::render_cross_repo_markdown(&report),
        fallow_config::OutputFormat::Human => impact::render_cross_repo_human(&report, limit),
        fallow_config::OutputFormat::Sarif
        | fallow_config::OutputFormat::Compact
        | fallow_config::OutputFormat::CodeClimate
        | fallow_config::OutputFormat::PrCommentGithub
        | fallow_config::OutputFormat::PrCommentGitlab
        | fallow_config::OutputFormat::ReviewGithub
        | fallow_config::OutputFormat::ReviewGitlab
        | fallow_config::OutputFormat::Badge
        | fallow_config::OutputFormat::GithubAnnotations
        | fallow_config::OutputFormat::GithubSummary => {
            return crate::emit_known_failure(
                "project impact --all supports human, json, and markdown output",
                INVALID_INPUT,
                output,
                telemetry::FailureReason::UnsupportedFormat,
            );
        }
    };
    outln!("{rendered}");
    if is_human
        && !quiet
        && let Some(dir) = impact::store_dir()
    {
        outln!("  Stores: {}", dir.display());
    }
    ExitCode::SUCCESS
}
