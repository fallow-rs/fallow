use clap::ValueEnum;
use fallow_config::OutputFormat;

use super::{Cli, Command, ImpactCli, RulePackCli};
use crate::cli_hooks::HooksCli;
use crate::json_style::{JsonStyle, LeanStyle};
use crate::mutation_cli::{MutationExportFormat, MutationSubcommand};

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Format {
    Human,
    Json,
    Sarif,
    Compact,
    #[value(alias = "md")]
    Markdown,
    #[value(
        name = "codeclimate",
        alias = "gitlab-codequality",
        alias = "gitlab-code-quality"
    )]
    CodeClimate,
    #[value(name = "pr-comment-github")]
    PrCommentGithub,
    #[value(name = "pr-comment-gitlab")]
    PrCommentGitlab,
    #[value(name = "review-github")]
    ReviewGithub,
    #[value(name = "review-gitlab")]
    ReviewGitlab,
    Badge,
    // Naming rationale (do not "fix" later): `github-annotations` PREFIXES the
    // provider, unlike `review-github`, because workflow-command annotations
    // are a GitHub-only concept with no GitLab twin (the `codeclimate` format
    // covers GitLab Code Quality).
    /// GitHub workflow-command annotations (`::warning`). Works on fork PRs without a write token, unlike PR comment and review formats.
    #[value(name = "github-annotations")]
    GithubAnnotations,
    /// GitHub Actions job-summary Markdown for `fallow ... >> "$GITHUB_STEP_SUMMARY"`. Works on fork PRs without a write token.
    #[value(name = "github-summary")]
    GithubSummary,
}

impl From<Format> for OutputFormat {
    fn from(format: Format) -> Self {
        match format {
            Format::Human => Self::Human,
            Format::Json => Self::Json,
            Format::Sarif => Self::Sarif,
            Format::Compact => Self::Compact,
            Format::Markdown => Self::Markdown,
            Format::CodeClimate => Self::CodeClimate,
            Format::PrCommentGithub => Self::PrCommentGithub,
            Format::PrCommentGitlab => Self::PrCommentGitlab,
            Format::ReviewGithub => Self::ReviewGithub,
            Format::ReviewGitlab => Self::ReviewGitlab,
            Format::Badge => Self::Badge,
            Format::GithubAnnotations => Self::GithubAnnotations,
            Format::GithubSummary => Self::GithubSummary,
        }
    }
}

pub struct FormatConfig {
    pub output: OutputFormat,
    pub payload_is_json: bool,
    pub quiet: bool,
    pub fail_on_findings: bool,
    pub json_style: JsonStyle,
}

/// Read `FALLOW_FORMAT` env var and parse it into a Format value.
pub fn format_from_env() -> Option<Format> {
    let val = std::env::var("FALLOW_FORMAT").ok()?;
    parse_format_arg(&val)
}

/// The error text for a `FALLOW_FORMAT` value that names no format. An empty
/// value counts as unset.
pub fn unknown_env_format_error() -> Option<String> {
    let value = std::env::var_os("FALLOW_FORMAT").filter(|value| !value.is_empty())?;
    let value = value.to_string_lossy();
    if parse_format_arg(&value).is_some() {
        return None;
    }
    let names: Vec<String> = Format::value_variants()
        .iter()
        .filter_map(Format::to_possible_value)
        .map(|format| format.get_name().to_owned())
        .collect();
    Some(format!(
        "invalid value '{value}' for 'FALLOW_FORMAT'\n  [possible values: {}]\n",
        names.join(", ")
    ))
}

pub fn parse_format_arg(value: &str) -> Option<Format> {
    Format::from_str(value, true).ok()
}

/// Read `FALLOW_QUIET` env var: "1" or "true" means quiet.
fn quiet_from_env() -> bool {
    std::env::var("FALLOW_QUIET").is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

#[cfg(test)]
pub fn resolve_format(cli: &Cli) -> FormatConfig {
    resolve_format_inner(cli, cli_format_explicit_from_env_args())
}

/// Resolve the output format using clap's parsed `matches` so grouped short
/// flags such as `-qfjson` take precedence over `FALLOW_FORMAT`.
pub fn resolve_format_with_matches(cli: &Cli, matches: &clap::ArgMatches) -> FormatConfig {
    resolve_format_inner(cli, format_was_explicit(matches))
}

/// Whether `--format` or `-f` (including grouped short flags such as `-qfjson`)
/// came from the command line in clap's parsed `matches`.
#[must_use]
pub fn format_was_explicit(matches: &clap::ArgMatches) -> bool {
    let mut current = matches;
    while let Some((_, sub)) = current.subcommand() {
        current = sub;
    }
    current.value_source("format") == Some(clap::parser::ValueSource::CommandLine)
}

fn resolve_format_inner(cli: &Cli, cli_format_was_explicit: bool) -> FormatConfig {
    let (output, quiet, fail_on_findings) =
        selected_format_with_explicit(cli, cli_format_was_explicit);
    let output = resolve_command_output(cli, output);
    let payload_is_json = command_payload_is_json(cli, output);

    FormatConfig {
        output,
        payload_is_json,
        quiet,
        fail_on_findings,
        json_style: resolve_json_style(cli),
    }
}

/// The output format that the user selected, before a command that always
/// prints JSON replaces it. `fallow config show` prints JSON on stdout for each
/// format, and prints its notes on stderr only for the human format.
pub fn selected_output(cli: &Cli) -> OutputFormat {
    selected_format_with_explicit(cli, cli_format_explicit_from_env_args()).0
}

fn cli_format_explicit_from_env_args() -> bool {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    crate::cli_startup::raw_format_value(&args).is_some()
}

/// The output format, the quiet mode and the fail-on-findings mode that the
/// flags, `FALLOW_FORMAT`, `FALLOW_QUIET` and `--ci` select.
fn selected_format_with_explicit(
    cli: &Cli,
    cli_format_was_explicit: bool,
) -> (OutputFormat, bool, bool) {
    let format: Format = if cli_format_was_explicit {
        cli.format
    } else {
        format_from_env().unwrap_or(cli.format)
    };

    let quiet = cli.quiet || quiet_from_env();
    apply_ci_defaults(cli, format.into(), quiet, cli_format_was_explicit)
}

fn resolve_json_style(cli: &Cli) -> JsonStyle {
    if cli.summary {
        return JsonStyle::Summary {
            pretty: cli.json.pretty,
        };
    }
    if cli.json.lean {
        return JsonStyle::Lean(LeanStyle {
            pretty: cli.json.pretty,
            table_cap: lean_table_cap(cli),
        });
    }
    if cli.json.pretty {
        JsonStyle::Pretty
    } else {
        JsonStyle::Compact
    }
}

/// Why `--pretty` cannot apply to a run whose payload is not JSON.
fn pretty_error(cli: &Cli) -> &'static str {
    if matches!(
        cli.command.as_ref(),
        Some(Command::Setup(crate::cli_args::SetupCli::CiTemplate { .. }))
    ) {
        "`fallow setup ci-template` outputs a YAML template, not JSON. Remove --pretty."
    } else if exports_mutation_html(cli) {
        "`fallow mutation export --export-format html` outputs HTML, not JSON. Remove --pretty."
    } else {
        "--pretty requires JSON output. Use --format json --pretty or --json-file, or remove --pretty."
    }
}

/// `--full-tables` keeps every row. A `--top` on `fallow health` replaces the
/// default cap, so the lean tables follow the row count that the user chose.
fn lean_table_cap(cli: &Cli) -> Option<usize> {
    if cli.json.full_tables {
        return None;
    }
    let top = match cli.command.as_ref() {
        Some(Command::Health(args)) => args.top,
        _ => None,
    };
    Some(top.unwrap_or(fallow_output::LEAN_TABLE_CAP))
}

/// Error text when `--pretty` or `--lean` cannot apply to this run.
pub fn json_presentation_error(cli: &Cli, fmt: &FormatConfig) -> Option<&'static str> {
    if cli.summary {
        if cli.json.lean {
            return Some(
                "Choose --summary for counts or --lean for a compact report with findings.",
            );
        }
        let details = match cli.command.as_ref() {
            Some(Command::Check(args)) => {
                args.trace.is_some()
                    || args.trace_file.is_some()
                    || args.trace_dependency.is_some()
                    || args.impact_closure.is_some()
                    || args.symbol_impact.is_some()
            }
            Some(Command::Duplication(args)) => args.trace.is_some(),
            Some(Command::Audit(args)) => {
                args.walkthrough_guide || args.walkthrough_file.is_some() || args.walkthrough
            }
            _ => false,
        };
        if details {
            return Some("Remove --summary to get a trace or walkthrough.");
        }
    }
    if cli.json.pretty && !fmt.payload_is_json && cli.json_file.is_none() {
        return Some(pretty_error(cli));
    }
    if cli.json.lean && !fmt.payload_is_json {
        return Some(if cli.json_file.is_some() {
            "--lean requires JSON output on stdout. Use --format json --lean, or remove --lean. The file of --json-file is always the full report."
        } else {
            "--lean requires JSON output. Use --format json --lean, or remove --lean."
        });
    }
    unsupported_lean_use(cli)
}

/// `--full-tables` keeps every row of the health tables, so it conflicts with
/// the `--top` cut of `fallow health`. [`crate::global_option_support`]
/// decides `--lean` for each command.
fn unsupported_lean_use(cli: &Cli) -> Option<&'static str> {
    match cli.command.as_ref() {
        Some(Command::Health(args)) => (cli.json.lean
            && cli.json.full_tables
            && args.top.is_some())
        .then_some(
            "--full-tables keeps every table row, but --top cuts the tables. Remove one of them.",
        ),
        _ => None,
    }
}

/// Resolve commands that always use JSON, including for structured errors.
fn resolve_command_output(cli: &Cli, selected: OutputFormat) -> OutputFormat {
    if crate::ext_dispatch::command_name(cli.command.as_ref()) == Some("ci") {
        return OutputFormat::Json;
    }
    match cli.command.as_ref() {
        Some(
            Command::Schema(_)
            | Command::Config(
                crate::cli_args::ConfigCli::RulePack {
                    subcommand: RulePackCli::Schema,
                }
                | crate::cli_args::ConfigCli::Show(crate::cli_args::ConfigArgs {
                    path: false, ..
                }),
            ),
        ) => OutputFormat::Json,
        Some(Command::Runtime(command)) if command.force_json() => OutputFormat::Json,
        _ => selected,
    }
}

fn exports_mutation_html(cli: &Cli) -> bool {
    matches!(
        cli.command.as_ref(),
        Some(Command::Mutation {
            subcommand: Some(MutationSubcommand::Export {
                export_format: MutationExportFormat::Html,
                ..
            }),
            ..
        })
    )
}

/// Whether the selected command's successful payload is JSON. Human-only
/// commands may still use `--format json` for structured errors.
pub fn command_payload_is_json(cli: &Cli, selected: OutputFormat) -> bool {
    if crate::ext_dispatch::command_name(cli.command.as_ref()) == Some("ci") {
        return true;
    }
    match cli.command.as_ref() {
        Some(
            Command::Schema(_)
            | Command::Config(crate::cli_args::ConfigCli::RulePack {
                subcommand: RulePackCli::Schema,
            }),
        ) => true,
        Some(Command::Config(crate::cli_args::ConfigCli::Show(args))) => !args.path,
        Some(Command::Migrate(args)) if args.upgrade.is_none() => false,
        Some(Command::Mutation { .. }) if exports_mutation_html(cli) => false,
        Some(Command::Runtime(command)) => command
            .payload_json()
            .unwrap_or(matches!(selected, OutputFormat::Json)),
        Some(
            Command::Project(crate::cli_args::ProjectCli::Impact {
                subcommand: Some(ImpactCli::Statusline),
                ..
            })
            | Command::Init(_)
            | Command::Viz(_)
            | Command::Setup(
                crate::cli_args::SetupCli::CiTemplate { .. }
                | crate::cli_args::SetupCli::Hooks {
                    subcommand: HooksCli::Install { .. } | HooksCli::Uninstall { .. },
                },
            ),
        ) => false,
        _ => matches!(selected, OutputFormat::Json),
    }
}

/// Apply CI defaults: if `--ci` is set, override format to SARIF unless the
/// output was explicit, enable fail-on-findings, and set quiet.
fn apply_ci_defaults(
    cli: &Cli,
    output: OutputFormat,
    quiet: bool,
    cli_format_was_explicit: bool,
) -> (OutputFormat, bool, bool) {
    if cli.ci {
        let ci_output = if !cli_format_was_explicit && format_from_env().is_none() {
            OutputFormat::Sarif
        } else {
            output
        };
        (ci_output, true, true)
    } else {
        (output, quiet, cli.fail_on_findings)
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

    #[test]
    fn full_tables_conflicts_with_the_health_top_cut() {
        let parse = |command: &[&str]| {
            let mut argv = vec!["fallow"];
            argv.extend_from_slice(command);
            argv.extend(["--format", "json", "--lean"]);
            Cli::try_parse_from(argv).expect("--lean parses before validation")
        };
        for accepted in [
            &[][..],
            &["dead-code"],
            &["check"],
            &["health"],
            &["health", "--top", "3"],
        ] {
            assert_eq!(unsupported_lean_use(&parse(accepted)), None, "{accepted:?}");
        }
        assert!(
            unsupported_lean_use(&parse(&["health", "--top", "3", "--full-tables"])).is_some(),
            "--full-tables cannot restore rows that --top cut"
        );
    }

    #[test]
    fn format_was_explicit_detects_grouped_short_flags() {
        use clap::CommandFactory;

        let check = |args: &[&str]| {
            let matches = Cli::command()
                .try_get_matches_from(std::iter::once("fallow").chain(args.iter().copied()))
                .expect("valid CLI arguments");
            format_was_explicit(&matches)
        };

        assert!(!check(&["init"]));
        assert!(!check(&["project", "info"]));
        assert!(check(&["init", "--format", "json"]));
        assert!(check(&["init", "-fjson"]));
        assert!(check(&["init", "-qfjson"]));
        assert!(check(&["project", "boundaries", "-qfsarif"]));
        assert!(check(&["project", "info", "-qfjson"]));
    }
}
