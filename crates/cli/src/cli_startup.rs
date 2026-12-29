use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::OnceLock;

use fallow_engine::validate;
use fallow_output::host::error_emit::{InfoKind, emit_info_with_style};
use fallow_types::ANALYSIS_DIAGNOSTIC_LOG_TARGET;
use tracing_subscriber::filter::{LevelFilter, Targets};

use crate::cli_format::{
    Format, FormatConfig, format_from_env, format_was_explicit, parse_format_arg,
    resolve_format_with_matches, unknown_env_format_error,
};
use crate::exit_codes::INVALID_INPUT;
use crate::removed_options::{self, RemovedOption};
use crate::run_facts::{TelemetryRun, record_run_epilogue};
use crate::{
    Cli, Command, emit_known_failure, emit_known_failure_with_style, rayon_pool, regression,
    report, telemetry,
};

/// Build the tracing filter for the CLI.
///
/// Human output should stay clean by default, even when stderr is redirected to a
/// file or captured by an agent. Internal INFO-level tracing is therefore opt-in
/// via `RUST_LOG`, while warnings remain visible. An explicitly empty `RUST_LOG`
/// disables tracing entirely, which keeps the test harness deterministic.
///
/// The filter reads `target=level` and `level` directives. It skips a directive
/// that it cannot read, such as a span or field filter, and keeps the others.
///
/// A quiet run (`--quiet`, `--ci` or `FALLOW_QUIET`) also hides the warnings
/// under [`ANALYSIS_DIAGNOSTIC_LOG_TARGET`]. The JSON envelope carries those
/// facts, and the stderr lines only add noise to a quiet run. Other warnings,
/// such as an unknown key under `workspaces`, stay visible. An explicit
/// `RUST_LOG` always wins.
pub fn build_tracing_filter(rust_log: Option<&str>, quiet: bool) -> Targets {
    match rust_log.map(str::trim) {
        Some(value) => parse_targets_lossy(value),
        None if quiet => Targets::new()
            .with_default(LevelFilter::WARN)
            .with_target(ANALYSIS_DIAGNOSTIC_LOG_TARGET, LevelFilter::OFF),
        None => Targets::new().with_default(LevelFilter::WARN),
    }
}

/// Parse comma-separated `RUST_LOG` directives, without the ones that do not
/// parse. No directive gives a filter that disables every target.
pub fn parse_targets_lossy(value: &str) -> Targets {
    let readable: Vec<&str> = value
        .split(',')
        .map(str::trim)
        .filter(|directive| !directive.is_empty() && directive.parse::<Targets>().is_ok())
        .collect();
    // An empty string parses to a filter that enables every target.
    if readable.is_empty() {
        return Targets::new();
    }
    readable.join(",").parse().unwrap_or_default()
}

/// Decide whether tracing lines on stderr carry ANSI color codes.
///
/// The fmt layer colors by default, also when stderr is a file or a pipe. An
/// agent or a log file then gets raw escape codes around each warning. Color
/// stays on only for a terminal, and `NO_COLOR` with a value turns it off.
/// `CLICOLOR_FORCE` with a value other than `0` turns it on, as it does for
/// the report output, so a forced-color pipe gets colored warnings too.
#[must_use]
pub fn tracing_uses_ansi(
    stderr_is_terminal: bool,
    no_color: Option<&OsStr>,
    clicolor_force: Option<&OsStr>,
) -> bool {
    if clicolor_force.is_some_and(|value| value != "0") {
        return true;
    }
    stderr_is_terminal && no_color.is_none_or(OsStr::is_empty)
}

/// Set up tracing for the CLI. `quiet` is the resolved quiet mode of the run.
pub fn setup_tracing(quiet: bool) {
    use std::io::IsTerminal as _;
    use tracing_subscriber::layer::SubscriberExt as _;
    use tracing_subscriber::util::SubscriberInitExt as _;

    let rust_log = std::env::var("RUST_LOG").ok();
    let ansi = tracing_uses_ansi(
        std::io::stderr().is_terminal(),
        std::env::var_os("NO_COLOR").as_deref(),
        std::env::var_os("CLICOLOR_FORCE").as_deref(),
    );
    // The builder alone keeps INFO and above. The target filter decides.
    tracing_subscriber::fmt()
        .with_max_level(tracing_subscriber::filter::LevelFilter::TRACE)
        .with_writer(move || crate::log_writer::EscapedStderr::new(ansi))
        .with_ansi(ansi)
        .with_target(false)
        // A failed write otherwise calls `eprintln!`, which panics.
        .log_internal_errors(false)
        .with_timer(tracing_subscriber::fmt::time::uptime())
        .finish()
        .with(build_tracing_filter(rust_log.as_deref(), quiet))
        .init();
}

pub fn validate_inputs(
    cli: &Cli,
    output: fallow_config::OutputFormat,
    json_style: crate::json_style::JsonStyle,
) -> Result<(PathBuf, usize), ExitCode> {
    let needs_coverage = match &cli.command {
        Some(Command::Health(args)) => args.runtime_coverage.is_some(),
        Some(Command::Audit(args)) => args.runtime_coverage.is_some(),
        Some(Command::Security(args)) => {
            args.subcommand.is_none() && args.runtime_coverage.is_some()
        }
        _ => false,
    };
    if needs_coverage {
        crate::ext_dispatch::validate_coverage(output)?;
    }
    validate_input_flags(cli, output, json_style)?;
    fallow_type_aware::set_run_external_code(cli.type_aware_run_external_code);
    if (cli.type_aware_run_external_code || run_reads_type_aware(cli))
        && let Err(message) = fallow_type_aware::effective_run_external_code()
    {
        return Err(emit_known_failure_with_style(
            &message,
            INVALID_INPUT,
            output,
            json_style,
            telemetry::FailureReason::Validation,
        ));
    }
    let root = resolve_validated_root(cli, output, json_style)?;
    validate_input_git_refs(cli, output, json_style)?;
    if let Some(message) = missing_type_aware_project(cli, &root) {
        return Err(emit_known_failure_with_style(
            &message,
            INVALID_INPUT,
            output,
            json_style,
            telemetry::FailureReason::Validation,
        ));
    }

    let threads = match cli.threads {
        Some(n) if n > fallow_engine::thread_pool::MAX_THREADS => {
            crate::run_facts::observe(|facts| {
                facts.note_failure_reason(telemetry::FailureReason::Validation);
            });
            return Err(crate::error::emit_programmatic_error(
                &fallow_output::ProgrammaticError::new(
                    format!(
                        "--threads must be at most {} (got {n}); pass 0 for automatic sizing",
                        fallow_engine::thread_pool::MAX_THREADS
                    ),
                    INVALID_INPUT.get(),
                )
                .with_code("FALLOW_INVALID_THREADS")
                .with_context("analysis.threads"),
                output,
                json_style,
            ));
        }
        other => fallow_engine::thread_pool::resolve_worker_threads(other),
    };

    let pool_result =
        crate::process_clock::time(crate::process_clock::ProcessSpan::ThreadPool, || {
            rayon_pool::configure_global_pool(threads)
        });
    if let Err(err) = pool_result {
        crate::run_facts::observe(|facts| {
            facts.note_failure_reason(telemetry::FailureReason::Config);
        });
        return Err(crate::error::emit_programmatic_error(
            &fallow_output::ProgrammaticError::new(err.to_string(), INVALID_INPUT.get())
                .with_code("FALLOW_THREAD_POOL_INIT_FAILED")
                .with_context("analysis.threads")
                .with_help("Retry with a smaller --threads count (1 to 256, or 0 for automatic)."),
            output,
            json_style,
        ));
    }

    Ok((root, threads))
}

/// The error for a `--type-aware-project` path that does not exist relative
/// to the project root (or at its absolute path) when `--type-aware` is on
/// the command line. The check runs at startup, so it also fails a run in
/// which no command reads the project, such as an audit with no changed file.
/// The environment and the config can turn type-aware analysis on too; the
/// command that reads the project checks those sources when it resolves its
/// type-aware settings.
fn missing_type_aware_project(cli: &Cli, root: &Path) -> Option<String> {
    if !cli.type_aware {
        return None;
    }
    fallow_engine::resolved_run::validate_project_paths(
        root,
        &cli.type_aware_project,
        "--type-aware-project",
    )
    .err()
}

/// Reject unsupported security globals, control characters in path-shaped flags,
/// and the `--workspace`/`--changed-workspaces` mutual exclusion.
fn validate_input_flags(
    cli: &Cli,
    output: fallow_config::OutputFormat,
    json_style: crate::json_style::JsonStyle,
) -> Result<(), ExitCode> {
    let validation_failure = |message: &str| {
        emit_known_failure_with_style(
            message,
            INVALID_INPUT,
            output,
            json_style,
            telemetry::FailureReason::Validation,
        )
    };

    // Only `clear` requires an explicit root (it deletes unconditionally);
    // `prune` applies the same policy every audit applies and defaults to cwd.
    if matches!(
        &cli.command,
        Some(Command::Config(crate::cli_args::ConfigCli::Cache {
            subcommand: crate::CacheCli::Clear { .. }
        }))
    ) && cli.root.is_none()
    {
        return Err(validation_failure(
            "`fallow config cache clear` requires an explicit `--root <path>`.",
        ));
    }

    if let Some(patterns) = cli.group.as_deref() {
        for pattern in patterns {
            if let Err(e) = validate::validate_no_control_chars(pattern, "--group") {
                return Err(validation_failure(&e));
            }
        }
        if let Err(e) = fallow_engine::health::validate_group_filter(patterns) {
            return Err(validation_failure(&e));
        }
    }

    if let Some(Command::Flags(args)) = &cli.command
        && args.retirement
        && let Some(message) = crate::flags::retirement_age_conflict_error(
            args.flag_age,
            args.min_age,
            args.max_flag_age,
        )
    {
        return Err(validation_failure(&message));
    }

    if matches!(&cli.command, Some(Command::SimilarCode { .. }))
        && let Some(flag) = crate::similar_code_help::unsupported_similar_code_option(cli)
    {
        return Err(validation_failure(&format!(
            "{flag} is not valid with this `fallow similar-code` command."
        )));
    }

    if let Some(ref config_path) = cli.config
        && let Some(s) = config_path.to_str()
        && let Err(e) = validate::validate_no_control_chars(s, "--config")
    {
        return Err(validation_failure(&e));
    }
    if let Some(ref ws_patterns) = cli.workspace {
        for ws in ws_patterns {
            if let Err(e) = validate::validate_no_control_chars(ws, "--workspace") {
                return Err(validation_failure(&e));
            }
        }
        let has_non_empty = ws_patterns.iter().any(|pattern| {
            let trimmed = pattern.trim();
            trimmed
                .strip_prefix('!')
                .map_or(!trimmed.is_empty(), |neg| !neg.trim().is_empty())
        });
        if !has_non_empty {
            return Err(validation_failure(
                "invalid --workspace: workspace selector cannot be empty",
            ));
        }
    }
    if let Some(ref git_ref) = cli.changed_since
        && let Err(e) = validate::validate_no_control_chars(git_ref, "--changed-since")
    {
        return Err(validation_failure(&e));
    }
    if let Some(ref git_ref) = cli.changed_workspaces
        && let Err(e) = validate::validate_no_control_chars(git_ref, "--changed-workspaces")
    {
        return Err(validation_failure(&e));
    }

    if cli.workspace.is_some() && cli.changed_workspaces.is_some() {
        return Err(validation_failure(
            "--workspace and --changed-workspaces are mutually exclusive. \
             Pick one: --workspace for explicit package names/globs, \
             --changed-workspaces for git-derived monorepo CI scoping.",
        ));
    }

    Ok(())
}

/// Resolve `--root` (or cwd), then validate it as an analysis root.
fn resolve_validated_root(
    cli: &Cli,
    output: fallow_config::OutputFormat,
    json_style: crate::json_style::JsonStyle,
) -> Result<PathBuf, ExitCode> {
    let given = cli.root.is_some();
    let raw_root = if let Some(root) = cli.root.clone() {
        root
    } else {
        std::env::current_dir().map_err(|err| {
            emit_known_failure_with_style(
                &format!("Failed to get current directory: {err}"),
                INVALID_INPUT,
                output,
                json_style,
                telemetry::FailureReason::Config,
            )
        })?
    };
    let validated = if given {
        validate::validate_root(&raw_root)
    } else {
        validate::validate_current_dir_root(&raw_root)
    };
    validated.map_err(|e| {
        crate::run_facts::observe(|facts| {
            facts.note_failure_reason(telemetry::FailureReason::Config);
        });
        crate::error::emit_programmatic_error(
            &fallow_output::ProgrammaticError::new(e, 2)
                .with_code("FALLOW_INVALID_ROOT")
                .with_help("Pass --root with an existing, readable project directory."),
            output,
            json_style,
        )
    })
}

/// Validate `--changed-since` / `--changed-workspaces` as well-formed git refs.
fn validate_input_git_refs(
    cli: &Cli,
    output: fallow_config::OutputFormat,
    json_style: crate::json_style::JsonStyle,
) -> Result<(), ExitCode> {
    let validation_failure = |message: &str| {
        emit_known_failure_with_style(
            message,
            INVALID_INPUT,
            output,
            json_style,
            telemetry::FailureReason::Validation,
        )
    };

    if let Some(ref git_ref) = cli.changed_since
        && let Err(e) = validate::validate_git_ref(git_ref)
    {
        let message = if matches!(cli.command, Some(Command::Audit(_)))
            && validate::is_git_null_oid(git_ref)
        {
            crate::audit::base_ref::format_explicit_null_oid_error(git_ref, &e)
        } else {
            format!("invalid --changed-since: {e}")
        };
        return Err(validation_failure(&message));
    }

    if let Some(ref git_ref) = cli.changed_workspaces
        && let Err(e) = validate::validate_git_ref(git_ref)
    {
        return Err(validation_failure(&format!(
            "invalid --changed-workspaces: {e}"
        )));
    }

    Ok(())
}

/// Find the first positional (non-flag) token in argv, which is the invoked
/// subcommand name. Skips global flags and their values so `fallow --root /p
/// review` still resolves to `review`. Returns `None` when there is no
/// positional token (bare `fallow`, or only flags).
fn first_subcommand_token<I>(args: I) -> Option<String>
where
    I: IntoIterator<Item = String>,
{
    command_token(args).map(|(name, _)| name)
}

fn command_token(args: impl IntoIterator<Item = String>) -> Option<(String, bool)> {
    let mut skip_next = false;
    let mut args = args.into_iter().skip(1);
    while let Some(arg) = args.next() {
        if skip_next {
            skip_next = false;
            continue;
        }
        if arg == "--" {
            break;
        }
        if arg.starts_with('-') {
            skip_next = matches!(
                arg.as_str(),
                "--for"
                    | "--only"
                    | "--skip"
                    | "--output"
                    | "--coverage"
                    | "--coverage-root"
                    | "--trend-from"
                    | "--churn-file"
            ) || global_flag_consumes_next(&arg);
            continue;
        }
        return if arg == "help" {
            args.next().map(|name| (name, true))
        } else {
            Some((arg, false))
        };
    }
    None
}

fn global_flag_consumes_next(arg: &str) -> bool {
    if arg.starts_with("--") {
        return !arg.contains('=') && global_value_options().iter().any(|name| name == arg);
    }
    // A value can follow a short flag in the same token, as in `-qrpath`.
    let mut shorts = arg.chars().skip(1);
    while let Some(short) = shorts.next() {
        if global_value_options()
            .iter()
            .any(|name| name.strip_prefix('-').is_some_and(|s| s.starts_with(short)))
        {
            return shorts.next().is_none();
        }
    }
    false
}

/// Every spelling (long, short, and aliases) of a top-level `Cli` option that
/// takes a value. The list comes from the clap definition, so a boolean flag
/// never makes the scan skip the subcommand name that follows it.
fn global_value_options() -> &'static [String] {
    static OPTIONS: OnceLock<Vec<String>> = OnceLock::new();
    OPTIONS.get_or_init(|| {
        <Cli as clap::CommandFactory>::command()
            .get_arguments()
            .filter(|arg| !arg.is_positional() && arg.get_action().takes_values())
            .flat_map(option_spellings)
            .collect()
    })
}

fn option_spellings(arg: &clap::Arg) -> Vec<String> {
    let longs = arg
        .get_long()
        .into_iter()
        .chain(arg.get_all_aliases().unwrap_or_default())
        .map(|long| format!("--{long}"));
    let shorts = arg
        .get_short()
        .into_iter()
        .chain(arg.get_all_short_aliases().unwrap_or_default())
        .map(|short| format!("-{short}"));
    longs.chain(shorts).collect()
}

/// Filter the actual argument vector before quoting it. A quoted path can
/// contain spaces or shell operators that must stay in the same argument.
fn filter_replacement(command: &str, words: &mut Vec<&str>) -> Result<(), String> {
    use crate::migrate::v4::{invocations::unread_args, unread::Target};
    let end = words
        .iter()
        .position(|word| *word == "--")
        .unwrap_or(words.len());
    let options = &words[..end];
    let Some(target) = Target::from_command(command, |flag| {
        options
            .iter()
            .any(|arg| arg.split('=').next() == Some(flag))
    }) else {
        return Ok(());
    };
    let target = target.with_selection(command, options);
    for removal in unread_args::removals(target, options)?.into_iter().rev() {
        let keep = (!removal.keep.is_empty()).then_some(removal.keep);
        words.splice(removal.first..=removal.last, keep);
    }
    Ok(())
}

/// The new command can already contain an option that the old one has.
fn keeps_argument(view: &crate::migrate::v4::paths::Row, arg: &str) -> bool {
    let repeated = arg.starts_with("--") && view.new.split(' ').any(|word| word == arg);
    !repeated && crate::migrate::v4::paths::keep_argument(view, arg)
}

/// The optional root path would otherwise accept an old command as a file.
fn removed_command(argv: &[std::ffi::OsString], start: usize, help: bool) -> Option<String> {
    use crate::migrate::v4::paths::{self, Kind};
    let name = argv.get(start)?.to_str()?;
    let row = paths::lookup(name)?;
    let mut args: Vec<_> = argv.iter().map(|arg| arg.to_string_lossy()).collect();
    let mut tokens = args[start..].iter().map(ToString::to_string);
    let child = command_token(&mut tokens).map(|(name, _)| name);
    let remaining = tokens.len();
    let hint = match (name, child.as_deref()) {
        ("baselines", Some("prune")) => {
            crate::cli_startup_hints::update_prune_selector(&mut args[start + 1..]);
            None
        }
        ("config", _) => {
            crate::cli_startup_hints::update_config_for(&mut args[start + 1..]);
            None
        }
        ("agent", Some("install" | "uninstall")) => {
            crate::cli_startup_hints::update_legacy_harness(&mut args[start + 1..])
        }
        _ => None,
    };
    let tail = &args[start + 1..];
    let child_index = tail.len().checked_sub(remaining + 1);
    if paths::preserved(row, child.as_deref())
        || (name == "config"
            && (help
                || tail.first().is_some_and(|arg| arg == "help")
                || tail
                    .iter()
                    .any(|arg| matches!(arg.as_ref(), "--help" | "-h"))))
    {
        return None;
    }
    let options = tail
        .iter()
        .take_while(|arg| *arg != "--")
        .map(AsRef::as_ref)
        .collect::<Vec<_>>();
    let replacement = |target: &str| {
        if row.kind == Kind::Removed {
            format!("`fallow {name}` was removed. {}", row.advice(target))
        } else {
            format!("`fallow {name}` moved to {target}.")
        }
    };
    let mut commands = Vec::new();
    for view in paths::views(row, &options) {
        let mut words = vec!["fallow"];
        words.extend(args[1..start].iter().map(AsRef::as_ref));
        words.extend(
            view.new
                .split_whitespace()
                .take_while(|word| !help || !word.starts_with('-')),
        );
        for (index, arg) in tail.iter().enumerate() {
            if index >= options.len() || keeps_argument(view, arg) {
                words.push(if Some(index) == child_index {
                    row.child(arg).unwrap_or(arg)
                } else {
                    arg
                });
            }
        }
        let command = match (view.new, child.as_deref()) {
            ("project workspaces", _) if name == "workspaces" => "workspaces",
            ("project impact", Some("statusline")) => "project impact statusline",
            ("config rule-pack", Some("test")) => "config rule-pack test",
            ("config baselines", Some("prune")) => "config baselines prune",
            _ => view.new,
        };
        if let Err(reason) = filter_replacement(command, &mut words) {
            let target = replacement(&format!("`fallow {}`", view.new));
            return Some(format!("{target} {reason}"));
        }
        let line = words
            .into_iter()
            .map(fallow_engine::shell_quote::shell_quote)
            .collect::<Vec<_>>()
            .join(" ");
        commands.push(format!(
            "`{}`",
            fallow_types::display_text::display_text(&line)
        ));
    }
    let target = commands.join(" and ");
    Some(if let Some(message) = hint {
        format!("{message} Run {target}.")
    } else {
        replacement(&target)
    })
}

fn removed_value_hint(flag: &str, value: Option<&clap::error::ContextValue>) -> Option<String> {
    let clap::error::ContextValue::String(value) = value? else {
        return None;
    };
    match (flag, value.as_str()) {
        ("--harness", _) => crate::cli_startup_hints::harness_hint(value),
        ("--only-analyses" | "--skip-analyses", "check") => Some(format!(
            "`{flag} check` was removed. Use `{flag} dead-code`."
        )),
        ("--only-analyses" | "--skip-analyses" | "--kind" | "--for", "dupes") => Some(format!(
            "`{flag} dupes` was removed. Use `{flag} duplication`."
        )),
        (option, value)
            if option == removed_options::EMAIL_HASH.option
                && value == removed_options::EMAIL_HASH.value =>
        {
            Some(removed_options::EMAIL_HASH.error())
        }
        _ => None,
    }
}

/// Use clap's rejected argument so valid command options and path values pass through.
fn migration_error(
    error: clap::Error,
    argv: &[std::ffi::OsString],
    subcommand: Option<&str>,
) -> clap::Error {
    use clap::error::{ContextKind, ContextValue, ErrorKind};
    let Some(ContextValue::String(argument)) = error.get(ContextKind::InvalidArg) else {
        return error;
    };
    let flag = argument.split([' ', '=']).next().unwrap_or_default();
    if let Some(message) = removed_value_hint(flag, error.get(ContextKind::InvalidValue)) {
        return clap::Error::raw(ErrorKind::InvalidValue, format!("{message}\n"));
    }
    let combined = subcommand.is_none();
    let mut from_combined = false;
    let hint = match flag {
        "--only" | "--skip" => {
            crate::cli_startup_hints::legacy_selector_hint(flag, argv, subcommand)
        }
        "--fail-on-issues" | "--fail-on-warnings" => "Use `--fail-on-findings`.".to_owned(),
        "--no-fail-on-warnings" if subcommand == Some("audit") => {
            "Use `--no-fail-on-findings`.".to_owned()
        }
        "--no-fail-on-warnings" => {
            "Only `fallow audit` accepts `--no-fail-on-findings`. On other commands, use `--report-only` or `--no-findings-gate`.".to_owned()
        }
        "--health-baseline" => {
            "Use `fallow health --baseline`, `fallow audit --health-baseline` or `baselines.health`.".to_owned()
        }
        "--dupes-baseline" | "--duplication-baseline" => "Use `fallow duplication --baseline`, `fallow audit --duplication-baseline`, `fallow config baselines prune --duplication-baseline` or `baselines.duplication`.".to_owned(),
        "--only-analyses" | "--skip-analyses" if error.kind() == ErrorKind::InvalidValue => {
            if let (Some(ContextValue::String(value)), Some(ContextValue::Strings(allowed))) =
                (error.get(ContextKind::InvalidValue), error.get(ContextKind::ValidValue))
            {
                return crate::rule_selection_args::analysis_error(flag, value, allowed);
            }
            return error;
        }
        "--dupes-mode"
        | "--dupes-near"
        | "--dupes-threshold"
        | "--dupes-min-tokens"
        | "--dupes-min-lines"
        | "--dupes-min-occurrences"
        | "--dupes-skip-local"
        | "--dupes-cross-language"
        | "--dupes-ignore-imports"
        | "--dupes-no-ignore-imports"
        | "--dupes-ignore-symlinks"
        | "--dupes-no-ignore-symlinks" => {
            format!("Use `fallow duplication --{}`.", &flag["--dupes-".len()..])
        }
        _ => match RemovedOption::find(flag) {
            Some(option) => {
                from_combined = combined
                    && matches!(
                        option.change,
                        removed_options::Change::HealthInput { .. }
                    );
                option.hint(combined)
            }
            None => return error,
        },
    };
    if error.kind() != ErrorKind::UnknownArgument {
        return error;
    }
    let message = if from_combined {
        format!("`{flag}` was removed from a run without a command. {hint}\n")
    } else {
        format!("`{flag}` was removed. {hint}\n")
    };
    clap::Error::raw(ErrorKind::UnknownArgument, message)
}

/// A parsed command line.
pub struct ParsedCommandLine {
    cli: Cli,
    /// The deprecated options that the command line sets.
    deprecated: Vec<&'static crate::schema::deprecations::Deprecation>,
    /// The clap command tree and the matches with their value sources, for
    /// the global option check after the output format is resolved.
    root: clap::Command,
    matches: clap::ArgMatches,
}

/// Parse argv like `Cli::try_parse`, and also read the deprecated options of
/// the command line.
fn parse_command_line() -> Result<ParsedCommandLine, clap::Error> {
    parse_host_args(
        std::env::args_os().collect(),
        crate::ext_dispatch::EXTENSION_COMMANDS,
    )
}

/// Keep the same global options on either side of an interactive command.
/// The extension owns help, local flags and everything after `--`.
fn split_host_flags(
    root: &clap::Command,
    host: &mut Vec<std::ffi::OsString>,
    args: Vec<std::ffi::OsString>,
) -> Vec<std::ffi::OsString> {
    let globals: Vec<_> = root
        .get_arguments()
        .filter(|arg| arg.is_global_set())
        .flat_map(option_spellings)
        .collect();
    let feedback = args.first().is_some_and(|arg| arg == "feedback");
    let mut forwarded = Vec::new();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == "--" {
            forwarded.push(arg);
            forwarded.extend(args);
            break;
        }
        let flag = arg.to_string_lossy();
        // A report can quote an entire command, including a host option.
        if feedback
            && matches!(
                flag.as_ref(),
                "--task" | "--command" | "--expected" | "--actual" | "--agent"
            )
        {
            forwarded.push(arg);
            forwarded.extend(args.next());
            continue;
        }
        let name = flag.split('=').next().unwrap_or_default();
        if globals.iter().any(|global| global == name) {
            let takes_value = global_flag_consumes_next(&flag);
            host.push(arg);
            if takes_value {
                host.extend(args.next());
            }
        } else {
            forwarded.push(arg);
        }
    }
    forwarded
}

/// Locate the signed sibling operation. The wire name omits the setup group.
fn companion_operation(argv: &[std::ffi::OsString]) -> Option<usize> {
    let mut words = argv.iter().map(|arg| arg.to_string_lossy().into_owned());
    let (name, _) = command_token(&mut words)?;
    if name != "type-aware" {
        return None;
    }
    let child = argv.len() - words.len() - 1;
    let operation = first_subcommand_token(
        argv[child..]
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned()),
    );
    matches!(operation.as_deref(), Some("setup" | "cleanup")).then_some(child)
}

fn check_command_path(
    root: &clap::Command,
    argv: &[std::ffi::OsString],
    start: usize,
    name: &str,
    help: bool,
) -> Result<(), clap::Error> {
    let Some(message) = removed_command(argv, start, help) else {
        return Ok(());
    };
    if name == "config"
        && let Some(group) = root.find_subcommand(name)
    {
        let mut config = group.clone().bin_name("fallow config");
        return Err(clap::Error::raw(
            clap::error::ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand,
            format!("{}\n{message}\n", config.render_help()),
        ));
    }
    Err(clap::Error::raw(
        clap::error::ErrorKind::InvalidSubcommand,
        format!("{message}\n"),
    ))
}

pub fn parse_host_args(
    mut argv: Vec<std::ffi::OsString>,
    extensions: &[crate::ext_dispatch::ExtensionCommand],
) -> Result<ParsedCommandLine, clap::Error> {
    use clap::{CommandFactory, FromArgMatches};
    let root = Cli::command();
    let mut tokens = argv.iter().map(|arg| arg.to_string_lossy().into_owned());
    let (first, help) = command_token(&mut tokens).unzip();
    let start = argv.len() - tokens.len() - usize::from(first.is_some());
    if let Some(name) = first.as_deref() {
        check_command_path(&root, &argv, start, name, help == Some(true))?;
    }
    let (first, start) = match first.as_deref() {
        Some("setup") if !crate::ext_dispatch::LINKED => {
            if let Some(child) = companion_operation(&argv[start..]) {
                argv.remove(start);
                (Some("type-aware".to_owned()), start + child - 1)
            } else {
                (first, start)
            }
        }
        _ => (first, start),
    };
    let external = first.as_deref().is_some_and(|name| {
        (extensions.iter().any(|row| row.name == name) && root.find_subcommand(name).is_none())
            || (!crate::ext_dispatch::LINKED && name == "type-aware")
    });
    let extension = if external {
        let mut args = argv.split_off(start);
        if help == Some(true) {
            argv.pop();
            args.push("--help".into());
        }
        Some(split_host_flags(&root, &mut argv, args))
    } else {
        None
    };
    let mut matches = root
        .clone()
        .try_get_matches_from(&argv)
        .map_err(|err| handle_root_parse_error(&root, &argv, first.as_deref(), err))?;
    // A global option can appear between a family and its target. Only
    // options local to the parent select a different operation.
    if let Some((family @ ("trace" | "schema"), parent)) = matches.subcommand()
        && let Some(target) = parent.subcommand_name()
        && let Some(command) = root.find_subcommand(family)
        && let Some(arg) = command.get_arguments().find(|arg| {
            !arg.is_global_set()
                && parent.value_source(arg.get_id().as_str())
                    == Some(clap::parser::ValueSource::CommandLine)
        })
    {
        return Err(clap::Error::raw(
            clap::error::ErrorKind::ArgumentConflict,
            format!(
                "`{}` cannot be used with `fallow {family} {target}`.\n",
                arg.get_long()
                    .map_or_else(|| arg.get_id().to_string(), |long| format!("--{long}"))
            ),
        ));
    }
    let deprecated = crate::schema::deprecations::options_on_command_line(&root, &matches);
    let checked = matches.clone();
    let mut cli =
        Cli::from_arg_matches_mut(&mut matches).map_err(|err| err.format(&mut root.clone()))?;
    if let Some(Command::Audit(args)) = &cli.command
        && args.no_fail_on_findings
        && let Some(flag) = cli
            .fail_on_findings
            .then_some("--fail-on-findings")
            .or_else(|| cli.ci.then_some("--ci"))
    {
        return Err(clap::Error::raw(
            clap::error::ErrorKind::ArgumentConflict,
            format!("the argument '--no-fail-on-findings' cannot be used with '{flag}'\n"),
        ));
    }
    if let Some(args) = extension {
        cli.command = Some(Command::Extension(args));
    } else if matches!(cli.command, None | Some(Command::Extension(_)))
        && let Some(path) = &cli.path
        && let Some(name) = first
        && is_unknown_command_word(path, cli.root.as_deref())
    {
        return Err(crate::ext_dispatch::unknown(&name));
    } else if let Some(Command::Extension(args)) = &cli.command {
        // A second positional after PATH cannot select a command.
        return Err(crate::ext_dispatch::unknown(&args[0].to_string_lossy()));
    }
    Ok(ParsedCommandLine {
        cli,
        deprecated,
        root,
        matches: checked,
    })
}

fn is_unknown_command_word(path: &Path, root: Option<&Path>) -> bool {
    path.file_name() == Some(path.as_os_str())
        && path.extension().is_none()
        && !path.exists()
        && !root.is_some_and(|root| root.join(path).exists())
}

fn handle_root_parse_error(
    root: &clap::Command,
    argv: &[std::ffi::OsString],
    first: Option<&str>,
    err: clap::Error,
) -> clap::Error {
    if matches!(
        err.kind(),
        clap::error::ErrorKind::DisplayVersion | clap::error::ErrorKind::DisplayHelp
    ) && let Some(name) = first
        && root.find_subcommand(name).is_none()
        && let Some(unknown) = unknown_command_before_info_flag(root, argv, name)
    {
        return unknown;
    }
    let subcommand = first.filter(|name| root.find_subcommand(name).is_some());
    migration_error(err, argv, subcommand)
}

fn is_short_value_option(short: char) -> bool {
    global_value_options()
        .iter()
        .any(|name| name.strip_prefix('-').is_some_and(|s| s.starts_with(short)))
}

fn strip_short_info_cluster(text: &str) -> (Option<String>, bool) {
    let mut kept = String::from("-");
    let mut expect_value = false;
    let mut chars = text.chars().skip(1);
    while let Some(short) = chars.next() {
        if is_short_value_option(short) {
            kept.push(short);
            let rest: String = chars.collect();
            if rest.is_empty() {
                expect_value = true;
            } else {
                kept.push_str(&rest);
            }
            break;
        }
        if !matches!(short, 'V' | 'v' | 'h') {
            kept.push(short);
        }
    }
    ((kept.len() > 1).then_some(kept), expect_value)
}

fn strip_info_flags(argv: &[std::ffi::OsString]) -> Vec<std::ffi::OsString> {
    let mut stripped = Vec::with_capacity(argv.len());
    stripped.extend(argv.first().cloned());
    let mut after_double_dash = false;
    let mut expect_value = false;
    for arg in argv.iter().skip(1) {
        if after_double_dash || expect_value {
            stripped.push(arg.clone());
            expect_value = false;
            continue;
        }
        let Some(text) = arg.to_str() else {
            stripped.push(arg.clone());
            continue;
        };
        if text == "--" {
            after_double_dash = true;
            stripped.push(arg.clone());
            continue;
        }
        if matches!(text, "--version" | "-V" | "-v" | "--help" | "-h") {
            continue;
        }
        if text.starts_with('-') && !text.starts_with("--") && text.len() > 2 {
            let (kept, takes_next) = strip_short_info_cluster(text);
            stripped.extend(kept.map(Into::into));
            expect_value = takes_next;
            continue;
        }
        expect_value = text.starts_with('-') && global_flag_consumes_next(text);
        stripped.push(arg.clone());
    }
    stripped
}

enum RootToken {
    Value(PathBuf),
    ExpectNext,
    None,
}

fn short_cluster_root(text: &str) -> RootToken {
    let mut chars = text.chars().skip(1);
    while let Some(short) = chars.next() {
        if short == 'r' {
            let rest: String = chars.collect();
            return if rest.is_empty() {
                RootToken::ExpectNext
            } else {
                RootToken::Value(PathBuf::from(rest))
            };
        }
        if is_short_value_option(short) {
            break;
        }
    }
    RootToken::None
}

fn root_option_token(text: &str) -> RootToken {
    if text == "--root" {
        return RootToken::ExpectNext;
    }
    if let Some(value) = text.strip_prefix("--root=") {
        return RootToken::Value(PathBuf::from(value));
    }
    if text.starts_with('-') && !text.starts_with("--") {
        return short_cluster_root(text);
    }
    RootToken::None
}

fn explicit_root_from_argv(argv: &[std::ffi::OsString]) -> Option<PathBuf> {
    let mut expect_root = false;
    for arg in argv.iter().skip(1) {
        if expect_root {
            return Some(PathBuf::from(arg));
        }
        let Some(text) = arg.to_str() else {
            continue;
        };
        if text == "--" {
            break;
        }
        match root_option_token(text) {
            RootToken::Value(path) => return Some(path),
            RootToken::ExpectNext => expect_root = true,
            RootToken::None => {}
        }
    }
    None
}

/// Reject `fallow <unknown> --version` / `--help` before clap returns the root
/// version or help output (issue #7756).
fn unknown_command_before_info_flag(
    root: &clap::Command,
    argv: &[std::ffi::OsString],
    name: &str,
) -> Option<clap::Error> {
    use clap::FromArgMatches;
    let stripped = strip_info_flags(argv);
    if stripped == argv {
        return None;
    }
    let parsed = root
        .clone()
        .try_get_matches_from(&stripped)
        .and_then(|mut matches| Cli::from_arg_matches_mut(&mut matches));
    match parsed {
        Ok(cli) => {
            if (cli.command.is_none() || matches!(cli.command, Some(Command::Extension(_))))
                && let Some(path) = &cli.path
                && path.as_os_str() == name
                && is_unknown_command_word(path, cli.root.as_deref())
            {
                return Some(crate::ext_dispatch::unknown(name));
            }
            None
        }
        Err(_) => {
            let explicit_root = explicit_root_from_argv(&stripped);
            is_unknown_command_word(Path::new(name), explicit_root.as_deref())
                .then(|| crate::ext_dispatch::unknown(name))
        }
    }
}

fn warn_deprecated_options(entries: &[&crate::schema::deprecations::Deprecation], quiet: bool) {
    if quiet {
        return;
    }
    for entry in entries {
        errln!("{}", crate::schema::deprecations::option_warning(entry));
    }
}

/// Parse argv into a `Cli`, apply process-wide
/// overrides (max-file-size, workspace PR marker), and resolve the output
/// format. Returns the parse error's exit code on failure. The third value is
/// the error message for a global option that the command rejects.
pub fn parse_cli_args() -> Result<(Cli, FormatConfig, Option<String>), ExitCode> {
    let ParsedCommandLine {
        cli,
        deprecated: deprecated_options,
        root,
        matches,
    } = parse_command_line().map_err(|err| handle_cli_parse_error(&err))?;
    // `--format` overrides the variable, so its value matters only without
    // the option. The installed gate reads a byte protocol without a format
    // and hides the error of a failed probe, so the gate must still start.
    if !format_was_explicit(&matches)
        && !matches!(cli.command, Some(Command::Hooks(_)))
        && let Some(message) = unknown_env_format_error()
    {
        return Err(handle_cli_parse_error(&clap::Error::raw(
            clap::error::ErrorKind::InvalidValue,
            format!("{message}\n"),
        )));
    }
    warn_deprecated_options(&deprecated_options, cli.quiet);
    if let Some(workspaces) = cli.workspace.as_ref()
        && !workspaces.is_empty()
    {
        report::ci::pr_comment::set_workspace_marker_from_list(workspaces);
    }

    let fmt = resolve_format_with_matches(&cli, &matches);
    let rejected_option = crate::global_option_support::rejected_option(
        &root,
        &matches,
        fmt.output,
        match cli.command.as_ref() {
            Some(Command::Extension(args)) if args.first().is_some_and(|arg| arg == "coverage") => {
                Some(match args.get(1).and_then(|arg| arg.to_str()) {
                    Some("analyze") => "coverage analyze",
                    Some("setup") => "coverage setup",
                    Some("upload-inventory") => "coverage upload-inventory",
                    Some("upload-static-findings") => "coverage upload-static-findings",
                    Some("upload-test-intelligence") => "coverage upload-test-intelligence",
                    Some("review-packet") => "coverage review-packet",
                    Some("deployment-changes") => "coverage deployment-changes",
                    Some("test-cost-report") => "coverage test-cost-report",
                    _ => "coverage",
                })
            }
            other => crate::ext_dispatch::command_name(other),
        },
    );
    Ok((cli, fmt, rejected_option))
}

/// Emit the error of a global option that the command rejects. The commands
/// that run before the telemetry run starts (the schema commands, `telemetry`,
/// `doctor` and the Impact statusline) record no run, as for their other
/// errors.
pub fn reject_global_option(cli: &Cli, fmt: &FormatConfig, message: &str) -> ExitCode {
    let records_no_run = matches!(
        crate::ext_dispatch::command_name(cli.command.as_ref()),
        Some("telemetry" | "feedback")
    ) || crate::is_impact_statusline(cli)
        || matches!(cli.command, Some(Command::Schema(_) | Command::Doctor));
    if records_no_run {
        return crate::error::emit_input_error_with_style(message, fmt.output, fmt.json_style);
    }
    let telemetry_run = crate::run_facts::start_telemetry_run(cli, fmt);
    let code = emit_known_failure_with_style(
        message,
        INVALID_INPUT,
        fmt.output,
        fmt.json_style,
        telemetry::FailureReason::Validation,
    );
    record_run_epilogue(
        &telemetry_run,
        code,
        Some(telemetry::FailureReason::Validation),
        cli.parent_run.as_deref(),
        None,
    )
}

/// Run the pre-dispatch validation gates (diff filter, output-gate flags, global
/// filter, regression tolerance). On any failure, returns the epilogue-recorded
/// exit code so `main` can return it directly.
pub fn run_pre_dispatch_checks(
    cli: &Cli,
    root: &Path,
    output: fallow_config::OutputFormat,
    json_style: crate::json_style::JsonStyle,
    quiet: bool,
    telemetry_run: &TelemetryRun,
) -> Result<regression::Tolerance, ExitCode> {
    let fail = |code: ExitCode, reason: telemetry::FailureReason| {
        record_run_epilogue(
            telemetry_run,
            code,
            Some(reason),
            cli.parent_run.as_deref(),
            None,
        )
    };

    if let Some(Command::Fix(args)) = &cli.command
        && let Err(error) = crate::fix::validate_inputs(cli, args)
    {
        let code = crate::error::emit_programmatic_error(&error, output, json_style);
        return Err(fail(code, telemetry::FailureReason::Validation));
    }

    if let Err(code) = init_cli_diff_filter(cli, root, output, quiet) {
        return Err(fail(code, telemetry::FailureReason::Diff));
    }

    if let Some(message) = flag_scope_error(cli, root) {
        let code = emit_known_failure_with_style(
            &message,
            INVALID_INPUT,
            output,
            json_style,
            telemetry::FailureReason::Validation,
        );
        return Err(fail(code, telemetry::FailureReason::Validation));
    }

    if let Some(message) = global_filter_error(cli) {
        let code = emit_known_failure_with_style(
            message,
            INVALID_INPUT,
            output,
            json_style,
            telemetry::FailureReason::Validation,
        );
        return Err(fail(code, telemetry::FailureReason::Validation));
    }

    if cli.report_path_prefix.is_some()
        && !matches!(
            output,
            fallow_config::OutputFormat::GithubAnnotations
                | fallow_config::OutputFormat::GithubSummary
                | fallow_config::OutputFormat::CodeClimate
                | fallow_config::OutputFormat::PrCommentGithub
                | fallow_config::OutputFormat::PrCommentGitlab
                | fallow_config::OutputFormat::ReviewGithub
                | fallow_config::OutputFormat::ReviewGitlab
        )
    {
        let code = emit_known_failure_with_style(
            "--report-path-prefix is only valid with --format github-annotations, \
             github-summary, codeclimate, pr-comment-github, pr-comment-gitlab, \
             review-github, or review-gitlab",
            INVALID_INPUT,
            output,
            json_style,
            telemetry::FailureReason::Validation,
        );
        return Err(fail(code, telemetry::FailureReason::Validation));
    }
    report::github::set_report_path_prefix(cli.report_path_prefix.clone());
    // `init_report_prefix` shells out to `git rev-parse --show-toplevel`. Only
    // the formats that read the resolved global (`report_prefix()`) need it:
    // codeclimate applies it at the wire boundary, and review-{github,gitlab}
    // apply it in the renderer, which has no `root` to re-derive it from. The
    // github-native formats compute their rebase from `root` directly, so skip
    // the probe for every other format.
    if matches!(
        output,
        fallow_config::OutputFormat::CodeClimate
            | fallow_config::OutputFormat::PrCommentGithub
            | fallow_config::OutputFormat::PrCommentGitlab
            | fallow_config::OutputFormat::ReviewGithub
            | fallow_config::OutputFormat::ReviewGitlab
    ) {
        report::github::init_report_prefix(root);
    }

    if defers_tolerance_parse(cli.command.as_ref()) {
        return Ok(regression::Tolerance::Absolute(0));
    }
    parse_cli_tolerance(cli, output)
        .map_err(|code| fail(code, telemetry::FailureReason::Validation))
}

/// `fallow project info` reads `--tolerance` only for the `--entry-weight` gate, so
/// the list dispatcher parses the value there. A plain listing never fails on
/// a value that it does not use.
fn defers_tolerance_parse(command: Option<&Command>) -> bool {
    matches!(
        command,
        Some(Command::Project(
            crate::cli_args::ProjectCli::Info(_)
                | crate::cli_args::ProjectCli::Workspaces { .. }
                | crate::cli_args::ProjectCli::Boundaries { .. }
        ))
    )
}

/// Use the argument rejected by clap. A path after `--` is never an option.
fn removed_selection_error(flag: &str, args: &[String]) -> Option<String> {
    let flag = flag.split('=').next()?;
    let replacement = match flag {
        "--only" => Some("--only-analyses"),
        "--skip" => Some("--skip-analyses"),
        _ => None,
    };
    if let Some(replacement) = replacement {
        return Some(format!(
            "Removed `{flag}`. Use `{replacement}`. {}",
            fallow_types::MIGRATE_V4_HINT
        ));
    }
    let command = first_subcommand_token(args.iter().cloned())?;
    if !matches!(command.as_str(), "dead-code" | "architecture") {
        return None;
    }
    match flag {
        "--select" => return Some("Unknown option `--select`. Use `--only-rules`.".into()),
        "--deselect" => return Some("Unknown option `--deselect`. Use `--skip-rules`.".into()),
        _ => {}
    }
    let name = fallow_types::rules::legacy_rule_name(flag)?;
    let architecture = fallow_types::rules::RuleSurface::Architecture;
    let architecture_flag = |name| architecture.names().any(|(candidate, _)| candidate == name);
    let mut flags = vec![flag];
    let mut names = vec![name];
    for arg in args.iter().take_while(|arg| arg.as_str() != "--") {
        if let Some(next) = fallow_types::rules::legacy_rule_name(arg)
            && architecture_flag(name) == architecture_flag(next)
            && !flags.contains(&arg.as_str())
        {
            flags.push(arg);
            if !names.contains(&next) {
                names.push(next);
            }
        }
    }
    let target = if architecture_flag(name) {
        "architecture"
    } else {
        "dead-code"
    };
    let replacement = format!("--only-rules {}", names.join(","));
    let old = flags.join(" ");
    let hint = fallow_types::MIGRATE_V4_HINT;
    Some(if command == target {
        format!("Removed `{old}`. Use `{replacement}`. {hint}")
    } else {
        format!("Removed `fallow {command} {old}`. Use `fallow {target} {replacement}`. {hint}")
    })
}

fn curated_subcommand_help(command_path: &str) -> Option<String> {
    use crate::security_help::SecurityHelpTarget;
    use crate::similar_code_help::SimilarCodeHelpTarget;

    match command_path {
        "similar-code" => {
            Some(crate::render_similar_code_help(SimilarCodeHelpTarget::Discovery).to_owned())
        }
        "similar-code status" => {
            Some(crate::render_similar_code_help(SimilarCodeHelpTarget::Status).to_owned())
        }
        "similar-code setup" => {
            Some(crate::render_similar_code_help(SimilarCodeHelpTarget::Setup).to_owned())
        }
        "similar-code inspect" => {
            Some(crate::render_similar_code_help(SimilarCodeHelpTarget::Inspect).to_owned())
        }
        "similar-code review" => {
            Some(crate::render_similar_code_help(SimilarCodeHelpTarget::Review).to_owned())
        }
        "similar-code cache" => {
            Some(crate::render_similar_code_help(SimilarCodeHelpTarget::Cache).to_owned())
        }
        "similar-code cache clear" => {
            Some(crate::render_similar_code_help(SimilarCodeHelpTarget::CacheClear).to_owned())
        }
        "security survivors" => Some(crate::render_security_help(SecurityHelpTarget::Survivors)),
        "security blind-spots" => Some(crate::render_security_help(SecurityHelpTarget::BlindSpots)),
        _ => None,
    }
}

fn removed_duplication_mode_cli_error(value: &str) -> Option<String> {
    let trimmed = value.trim();
    let replacement = fallow_config::removed_v3_mode_replacement(trimmed)?;
    let cli_replacement = match trimmed.to_ascii_lowercase().as_str() {
        "strict" | "mild" => "--mode exact".to_owned(),
        "weak" => {
            "--mode exact with duplication.normalization.ignoreStringValues: true in your config"
                .to_owned()
        }
        "semantic" => {
            "--mode loose (set duplication.normalization.consistentIdentifiers: false in your config to keep v3 matches)"
                .to_owned()
        }
        _ => replacement.to_owned(),
    };
    Some(format!(
        "--mode {trimmed} was removed in v4. Use {cli_replacement}."
    ))
}

fn removed_cli_argument_error_message(err: &clap::Error) -> Option<String> {
    if err.kind() == clap::error::ErrorKind::InvalidValue
        && first_subcommand_token(std::env::args_os().map(|arg| arg.to_string_lossy().into_owned()))
            .as_deref()
            == Some("duplication")
        && let Some(clap::error::ContextValue::String(arg)) =
            err.get(clap::error::ContextKind::InvalidArg)
        && (arg == "--mode" || arg.starts_with("--mode ") || arg.starts_with("--mode="))
        && let Some(clap::error::ContextValue::String(value)) =
            err.get(clap::error::ContextKind::InvalidValue)
    {
        return removed_duplication_mode_cli_error(value);
    }
    // Clap identifies the offending argument, so a path after `--` cannot
    // trigger a migration error.
    if err.kind() == clap::error::ErrorKind::UnknownArgument
        && let Some(clap::error::ContextValue::String(flag)) =
            err.get(clap::error::ContextKind::InvalidArg)
    {
        return removed_selection_error(
            flag,
            &std::env::args_os()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
        );
    }
    None
}

fn try_emit_removed_cli_argument_error(err: &clap::Error) -> Option<ExitCode> {
    let message = removed_cli_argument_error_message(err)?;
    let output = if parse_error_uses_json_envelope(std::env::args_os(), 2) {
        fallow_config::OutputFormat::Json
    } else {
        parse_error_output_format(std::env::args_os().skip(1))
    };
    Some(crate::error::emit_programmatic_error(
        &fallow_output::ProgrammaticError::new(message, 2)
            .with_code("FALLOW_INVALID_CLI_ARGUMENTS"),
        output,
        parse_error_json_style(std::env::args_os().skip(1)),
    ))
}

fn handle_cli_parse_error(err: &clap::Error) -> ExitCode {
    if let Some(code) = try_emit_removed_cli_argument_error(err) {
        return code;
    }
    let exit_code = u8::try_from(err.exit_code()).unwrap_or(INVALID_INPUT.get());
    let mut filtered_err = None;
    if err.kind() == clap::error::ErrorKind::DisplayHelp
        && let Some(request) =
            crate::subcommand_help::subcommand_help_request(std::env::args_os().skip(1))
    {
        if let Some(curated) = curated_subcommand_help(&request.command_path) {
            if parse_error_uses_json_envelope(std::env::args_os(), 0) {
                return emit_info_with_style(
                    InfoKind::Help,
                    curated.trim(),
                    parse_error_json_style(std::env::args_os().skip(1)),
                );
            }
            report::sink::write_stdout_str(&curated);
            return ExitCode::SUCCESS;
        }
        filtered_err = crate::subcommand_help::filtered_help_error(&request);
    } else if err.kind() == clap::error::ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
        && first_subcommand_token(std::env::args_os().map(|arg| arg.to_string_lossy().into_owned()))
            .as_deref()
            != Some("config")
    {
        filtered_err =
            crate::subcommand_help::filtered_missing_subcommand_error(std::env::args_os().skip(1));
    }
    let err = filtered_err.as_ref().unwrap_or(err);
    if matches!(
        err.kind(),
        clap::error::ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
            | clap::error::ErrorKind::MissingSubcommand
    ) && matches!(
        first_subcommand_token(std::env::args_os().map(|arg| arg.to_string_lossy().into_owned()))
            .as_deref(),
        Some("config" | "project" | "setup")
    ) && !(parse_error_uses_json_envelope(std::env::args_os(), exit_code)
        && crate::subcommand_help::names_nested_command(std::env::args_os().skip(1)))
    {
        errprint!("{err}");
        return crate::exit_codes::exit_invalid_input();
    }

    if parse_error_uses_json_envelope(std::env::args_os(), exit_code) {
        if exit_code != 0 {
            return crate::error::emit_programmatic_error(
                &fallow_output::ProgrammaticError::new(err.to_string().trim(), exit_code)
                    .with_code("FALLOW_INVALID_CLI_ARGUMENTS")
                    .with_help(
                        "Run `fallow --help` or `fallow <command> --help` to check accepted arguments and required values.",
                    ),
                fallow_config::OutputFormat::Json,
                parse_error_json_style(std::env::args_os().skip(1)),
            );
        }
        let kind = if err.kind() == clap::error::ErrorKind::DisplayVersion {
            InfoKind::Version
        } else {
            InfoKind::Help
        };
        return emit_info_with_style(
            kind,
            err.to_string().trim(),
            parse_error_json_style(std::env::args_os().skip(1)),
        );
    }

    let _ = err.print();
    ExitCode::from(exit_code)
}

fn parse_error_uses_json_envelope<I, S>(args: I, exit_code: u8) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let args: Vec<String> = args
        .into_iter()
        .map(|arg| arg.as_ref().to_string_lossy().into_owned())
        .collect();
    if matches!(
        parse_error_output_format(args.iter().skip(1)),
        fallow_config::OutputFormat::Json
    ) {
        return true;
    }
    exit_code != 0 && first_subcommand_token(args).as_deref() == Some("schema")
}

fn parse_error_json_style<I, S>(args: I) -> crate::json_style::JsonStyle
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    if args
        .into_iter()
        .any(|arg| arg.as_ref() == OsStr::new("--pretty"))
    {
        crate::json_style::JsonStyle::Pretty
    } else {
        crate::json_style::JsonStyle::Compact
    }
}

fn parse_error_output_format<I, S>(args: I) -> fallow_config::OutputFormat
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let args: Vec<String> = args
        .into_iter()
        .map(|arg| arg.as_ref().to_string_lossy().into_owned())
        .collect();
    let format = match raw_format_value(&args) {
        Some(value) => parse_format_arg(value),
        None => format_from_env(),
    };
    format.unwrap_or(Format::Human).into()
}

/// The value of the first `--format`, `--output` or `-f` in raw arguments, for
/// code that has no clap matches. The value is empty when the option has none.
/// Arguments after `--` are not options.
pub fn raw_format_value<S: AsRef<str>>(args: &[S]) -> Option<&str> {
    let mut args = args
        .iter()
        .map(AsRef::as_ref)
        .take_while(|arg| *arg != "--");
    while let Some(arg) = args.next() {
        let attached = if let Some(long) = arg.strip_prefix("--") {
            let (name, value) = long.split_once('=').unwrap_or((long, ""));
            matches!(name, "format" | "output").then_some(value)
        } else {
            short_format_value(arg)
        };
        match attached {
            Some("") if !arg.ends_with('=') => return Some(args.next().unwrap_or_default()),
            Some(value) => return Some(value),
            None => {}
        }
    }
    None
}

/// The text that follows `f` in a short option or a cluster, such as `-fjson`,
/// `-f=json` or `-qfjson`. An earlier option that takes a value owns the rest
/// of the cluster, so `-rfjson` names the root `fjson`.
fn short_format_value(arg: &str) -> Option<&str> {
    let cluster = arg.strip_prefix('-')?;
    let (index, short) = cluster.char_indices().find(|(_, short)| {
        global_value_options().iter().any(|name| {
            name.strip_prefix('-')
                .is_some_and(|s| s.starts_with(*short))
        })
    })?;
    let value = &cluster[index + short.len_utf8()..];
    (short == 'f').then(|| value.strip_prefix('=').unwrap_or(value))
}

/// The first error of a flag that a bare run cannot use: `--sarif-file` or a
/// regression flag without the dead-code analysis, or a save path outside the
/// allowed directories. [`crate::global_option_support`] decides each flag
/// for each subcommand.
fn flag_scope_error(cli: &Cli, root: &Path) -> Option<String> {
    if cli
        .save_regression_baseline
        .as_ref()
        .is_some_and(|path| path.as_deref().is_none_or(str::is_empty))
    {
        return Some(format!(
            "--save-regression-baseline needs a PATH. {}",
            fallow_types::MIGRATE_V4_HINT
        ));
    }
    if matches!(
        cli.baseline_mode,
        Some(crate::cli_args::BaselineModeArg::Count)
    ) {
        return Some(removed_options::BASELINE_COUNT.error());
    }
    sarif_file_without_sarif_error(cli)
        .or_else(|| json_file_without_report_error(cli))
        .or_else(|| match cli.command.as_ref() {
            Some(Command::Audit(args)) => args.brief_option_error(),
            _ => None,
        })
        .map(str::to_owned)
        .or_else(|| regression_flag_without_baseline_error(cli))
        .or_else(|| analysis_flag_without_analysis_error(cli))
        .or_else(|| crate::write_scope::write_path_error(cli, root))
}

fn run_reads_type_aware(cli: &Cli) -> bool {
    match &cli.command {
        None => {
            let (run_check, _, run_health) =
                crate::combined::resolve_analyses(&cli.only, &cli.skip);
            fallow_config::RunCommand::Combined.reads_type_aware(run_check, run_health)
        }
        Some(
            Command::Check(_)
            | Command::Architecture(_)
            | Command::Health(_)
            | Command::Audit(_)
            | Command::Fix(_)
            | Command::Inspect(_)
            | Command::Watch { .. }
            | Command::Mutation { .. }
            | Command::Config(crate::cli_args::ConfigCli::Baselines { .. })
            | Command::Project(crate::cli_args::ProjectCli::Suppressions { .. }),
        ) => true,
        Some(Command::Config(crate::cli_args::ConfigCli::Show(args))) => args.resolved,
        _ => false,
    }
}

fn analysis_flag_without_analysis_error(cli: &Cli) -> Option<String> {
    if cli.command.is_some() {
        return None;
    }
    let (run_check, _, run_health) = crate::combined::resolve_analyses(&cli.only, &cli.skip);
    if !run_check {
        if cli.baseline.is_some() {
            return Some(
                "This run does not include the dead-code analysis, which reads `--baseline`, so the option has no effect. Include dead-code in the run, configure `baselines` in `.fallowrc.json`, or run `fallow duplication --baseline <file>` or `fallow health --baseline <file>`.".to_owned(),
            );
        }
        if cli.save_baseline.is_some() {
            return Some(
                "This run does not include the dead-code analysis, which writes `--save-baseline`, so the option has no effect. Include dead-code in the run, or run `fallow duplication --save-baseline <file>` or `fallow health --save-baseline <file>`.".to_owned(),
            );
        }
    }
    if !fallow_config::RunCommand::Combined.reads_type_aware(run_check, run_health) {
        if !cli.type_aware_project.is_empty() {
            return Some(
                "This run does not include dead code, architecture or health, which read `--type-aware-project`, so the option has no effect. Include dead-code, architecture or health in the run, or remove `--type-aware-project`.".to_owned(),
            );
        }
        if cli.type_aware_run_external_code {
            return Some(
                "This run does not include dead code, architecture or health, which read `--type-aware-run-external-code`, so the option has no effect. Include dead-code, architecture or health in the run, or remove `--type-aware-run-external-code`.".to_owned(),
            );
        }
    }
    None
}

/// Reject `--json-file` on a run that prints no JSON analysis report: a trace
/// option replaces the report, and the audit walkthrough views have none.
fn json_file_without_report_error(cli: &Cli) -> Option<&'static str> {
    cli.json_file.as_ref()?;
    match cli.command.as_ref() {
        Some(Command::Check(args)) if replaces_report_with_trace(args) => {
            Some(TRACE_JSON_FILE_MESSAGE)
        }
        Some(Command::Duplication(args)) if args.trace.is_some() => Some(TRACE_JSON_FILE_MESSAGE),
        Some(Command::Audit(args))
            if args.walkthrough_guide || args.walkthrough || args.walkthrough_file.is_some() =>
        {
            Some(
                "The walkthrough views have no JSON analysis report, so `--json-file` has no effect. Use `--json-file` with `fallow audit` or `fallow audit --brief`.",
            )
        }
        _ => None,
    }
}

const TRACE_JSON_FILE_MESSAGE: &str = "A trace option replaces the report of the command, so `--json-file` has no JSON report to write. Remove the trace option or `--json-file`.";

/// Whether a trace option of `dead-code` replaces the findings report.
const fn replaces_report_with_trace(args: &crate::cli_args::CheckArgs) -> bool {
    args.trace.is_some()
        || args.trace_file.is_some()
        || args.trace_dependency.is_some()
        || args.impact_closure.is_some()
        || args.symbol_impact.is_some()
}

/// Reject `--sarif-file` on a run that writes no SARIF file: a trace option
/// replaces the report, and only the dead-code analysis writes the SARIF file
/// of a bare run.
fn sarif_file_without_sarif_error(cli: &Cli) -> Option<&'static str> {
    cli.sarif_file.as_ref()?;
    if let Some(Command::Check(args)) = cli.command.as_ref()
        && replaces_report_with_trace(args)
    {
        return Some(
            "A trace option replaces the report of the command, so `--sarif-file` has no findings to write. Remove the trace option or `--sarif-file`.",
        );
    }
    if cli.command.is_some() {
        return None;
    }
    let (run_check, _, _) = crate::combined::resolve_analyses(&cli.only, &cli.skip);
    (!run_check).then_some(
        "This run does not include the dead-code analysis, which writes the SARIF file, so `--sarif-file` has no effect. Use `--format sarif` with `--output-file`, or include dead-code in the run.",
    )
}

/// Reject the regression flags on a bare run without the dead-code analysis,
/// which owns the regression baseline.
fn regression_flag_without_baseline_error(cli: &Cli) -> Option<String> {
    let flag = crate::dispatch::first_regression_flag(cli)?;
    if cli.command.is_some() {
        return None;
    }
    let (run_check, _, _) = crate::combined::resolve_analyses(&cli.only, &cli.skip);
    (!run_check).then(|| {
        format!(
            "This run does not include the dead-code analysis, which owns the regression baseline, so `{flag}` has no effect. Include dead-code in the run, or use `fallow dead-code`."
        )
    })
}

fn global_filter_error(cli: &Cli) -> Option<&'static str> {
    // Clap checks conflicts at each level before propagating global flags.
    if cli.production && cli.no_production {
        return Some("--production cannot be used with --no-production");
    }
    if (!cli.only.is_empty() || !cli.skip.is_empty()) && cli.command.is_some() {
        if matches!(
            cli.command,
            Some(Command::Config(crate::cli_args::ConfigCli::Baselines {
                subcommand: crate::cli_args::BaselinesCli::Prune { .. }
            }))
        ) && !cli.only.is_empty()
            && cli.skip.is_empty()
        {
            return Some(
                "Pass --only-analyses after `config baselines prune`, as in `fallow config baselines prune --only-analyses dead-code`",
            );
        }
        return Some(
            "Use --only-analyses or --skip-analyses on the bare run, after `audit` or after `config show --resolved`. For baselines, pass --only-analyses after `config baselines prune`.",
        );
    }
    if (cli.production_dead_code || cli.production_health || cli.production_duplication)
        && cli.command.is_some()
    {
        return Some(
            "--production-dead-code, --production-health, and --production-duplication can only be used without a subcommand. For audit, pass them after `audit`",
        );
    }
    if !cli.only.is_empty() && !cli.skip.is_empty() {
        return Some("--only-analyses and --skip-analyses are mutually exclusive");
    }
    None
}

fn parse_cli_tolerance(
    cli: &Cli,
    output: fallow_config::OutputFormat,
) -> Result<regression::Tolerance, ExitCode> {
    regression::Tolerance::parse(&cli.tolerance).map_err(|e| {
        emit_known_failure(
            &format!("invalid --tolerance: {e}"),
            INVALID_INPUT,
            output,
            telemetry::FailureReason::Validation,
        )
    })
}

fn init_cli_diff_filter(
    cli: &Cli,
    root: &Path,
    output: fallow_config::OutputFormat,
    quiet: bool,
) -> Result<(), ExitCode> {
    let diff_source = report::ci::diff_filter::resolve_diff_source(
        cli.diff_file.as_deref(),
        cli.diff_stdin,
        root,
    )
    .map_err(|msg| {
        emit_known_failure(&msg, INVALID_INPUT, output, telemetry::FailureReason::Diff)
    })?;
    if diff_source.is_some() && cli.changed_since.is_some() && !quiet {
        errln!(
            "fallow: --diff-file precedes --changed-since for line-level \
             filtering; --changed-since still scopes file discovery. Drop \
             one of them to disable this combination."
        );
    }
    let suppress_warnings = quiet
        && matches!(
            diff_source,
            Some(report::ci::diff_filter::DiffSource::EnvVar(_)) | None
        );
    // The candidates cost a `git rev-parse`, and only placing a diff reads
    // them, so a run without a diff source skips the call.
    let candidate_bases = diff_source
        .as_ref()
        .map(|_| fallow_engine::diff_source::diff_base_candidates(root))
        .unwrap_or_default();
    let _ = report::ci::diff_filter::init_shared_diff(
        diff_source.as_ref(),
        root,
        &candidate_bases,
        suppress_warnings,
    );
    Ok(())
}

#[cfg(test)]
#[path = "cli_startup_tests.rs"]
mod tests;
