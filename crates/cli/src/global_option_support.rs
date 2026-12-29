//! The support of each global option per command.
//!
//! clap propagates a global option to every subcommand, so `fallow init
//! --save-baseline x` parses. [`GLOBAL_OPTION_SUPPORT`] states for each global
//! option what each command does with it: the command uses the
//! option ([`Support::Supported`]), the command uses it only with some output
//! formats ([`Support::SupportedWithFormats`]), the command accepts the option
//! and does not use it ([`Support::Ignored`]), or the command line fails with
//! exit 2 ([`Support::Rejected`]).
//!
//! A row names a command by its path, for example `duplication` or
//! `project impact statusline`. A subcommand without an entry of its own has the
//! support of its parent command.
//!
//! The startup check ([`rejected_option`]), the capability manifest
//! (`fallow schema`), the CLI reference (`fallow schema --cli-reference`), and
//! the drift tests read this table.
//! A command can still reject an option for a combination with one of its own
//! options, with its own check. A supported
//! option can also need an option of the command: `list` reads the regression
//! options only with `--entry-weight`, and `flags` only with `--retirement`.
//!
//! The default of a row applies to each command that the row does not name.
//! Most rows default to [`Support::Supported`], so a row names a command as
//! ignored or rejected only where the code is known to ignore or reject the
//! option. A gate option is refused by default, because an ignored gate lets
//! a job pass.

use clap::parser::ValueSource;
use clap::{ArgMatches, ValueEnum};
use fallow_config::OutputFormat;
use serde_json::{Value, json};

use crate::cli_format::Format;

#[path = "global_option_modes.rs"]
mod modes;

/// The command name that the table uses for a run without a subcommand.
pub const BARE_RUN: &str = "fallow";

/// What one command does with one global option.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Support {
    /// The command uses the option.
    Supported,
    /// The command uses the option with the output formats in `formats`. With
    /// another format, the command line fails with exit 2.
    SupportedWithFormats {
        /// The output formats with which the command uses the option.
        formats: &'static [Format],
        /// The error message for another format. `<formats>` stands for the
        /// list of `formats`, and `<option>` and `<command>` as for
        /// [`Support::Rejected`].
        message: &'static str,
    },
    /// The command accepts the option and does not use it.
    Ignored {
        /// Why the option has no effect on this command.
        reason: &'static str,
    },
    /// The command line fails with exit 2.
    Rejected {
        /// The error message. `<option>` stands for the long option, for
        /// example `--save-baseline`, and `<command>` for the command name.
        message: &'static str,
    },
}

/// The support of one global option for one command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandSupport {
    /// The command path, such as `duplication` or `project impact statusline`, or
    /// [`BARE_RUN`].
    pub command: &'static str,
    /// What the command does with the option.
    pub support: Support,
}

/// One row of [`GLOBAL_OPTION_SUPPORT`].
#[derive(Debug, Clone, Copy)]
pub struct GlobalOptionSupport {
    /// The long option, for example `--save-baseline`.
    pub option: &'static str,
    /// The support of each command that `commands` does not name.
    pub default: Support,
    /// The commands with a support other than `default`. One command occurs
    /// at most once over all groups.
    pub commands: &'static [&'static [CommandSupport]],
}

impl GlobalOptionSupport {
    /// The support of `command`, which is a command path such as
    /// `project impact statusline`, or [`BARE_RUN`].
    #[must_use]
    pub fn support_for(&self, command: &str) -> Support {
        self.lookup(command).0
    }

    /// The support of `command`, with the command path of the entry that
    /// decides it. The longest path with an entry decides. Without an entry,
    /// the default decides for the top-level command.
    fn lookup<'a>(&self, command: &'a str) -> (Support, &'a str) {
        let mut path = command;
        loop {
            if let Some(entry) = self
                .commands
                .iter()
                .flat_map(|group| group.iter())
                .find(|entry| entry.command == path)
            {
                return (entry.support, path);
            }
            match path.rsplit_once(' ') {
                Some(("setup" | "config" | "project", _)) | None => return (self.default, path),
                Some((parent, _)) => path = parent,
            }
        }
    }

    /// The `command_support` value of `fallow schema` and
    /// `fallow schema --cli-reference`.
    #[must_use]
    pub fn to_json(self) -> Value {
        let commands: Vec<Value> = self
            .commands
            .iter()
            .flat_map(|group| group.iter())
            .map(|entry| {
                let mut value = support_json(entry.support);
                value["command"] = Value::from(entry.command);
                value
            })
            .collect();
        let mut support = json!({
            "default": support_json(self.default),
            "commands": commands,
        });
        modes::describe(self.option, &mut support);
        support
    }
}

fn support_json(support: Support) -> Value {
    match support {
        Support::Supported => json!({ "status": "supported" }),
        Support::SupportedWithFormats { formats, message } => json!({
            "status": "supported_with_formats",
            "formats": formats.iter().map(|format| format_name(*format)).collect::<Vec<_>>(),
            "message": message,
        }),
        Support::Ignored { reason } => json!({ "status": "ignored", "reason": reason }),
        Support::Rejected { message } => json!({ "status": "rejected", "message": message }),
    }
}

const fn supported(command: &'static str) -> CommandSupport {
    CommandSupport {
        command,
        support: Support::Supported,
    }
}

const fn supported_with_formats(
    command: &'static str,
    formats: &'static [Format],
    message: &'static str,
) -> CommandSupport {
    CommandSupport {
        command,
        support: Support::SupportedWithFormats { formats, message },
    }
}

const fn ignored(command: &'static str, reason: &'static str) -> CommandSupport {
    CommandSupport {
        command,
        support: Support::Ignored { reason },
    }
}

const fn rejected(command: &'static str, message: &'static str) -> CommandSupport {
    CommandSupport {
        command,
        support: Support::Rejected { message },
    }
}

const SUPPORTED: Support = Support::Supported;

// Messages. The text of each message is part of the CLI contract.

const NO_BASELINE_MESSAGE: &str = "`fallow <command>` does not load or save a baseline, so `<option>` has no effect. Use `<option>` with bare `fallow`, `fallow dead-code`, `fallow architecture`, `fallow duplication` or `fallow health`, or use `fallow audit --dead-code-baseline`, `--health-baseline` or `--duplication-baseline`.";
const NO_BASELINE_LOAD_MESSAGE: &str = "`fallow <command>` does not load a baseline, so `<option>` has no effect. Use `<option>` with bare `fallow`, `fallow dead-code`, `fallow architecture`, `fallow duplication`, `fallow health` or `fallow watch`, or use `fallow audit --dead-code-baseline`, `--health-baseline` or `--duplication-baseline`.";
const WATCH_BASELINE_MESSAGE: &str = "`fallow watch` loads a baseline but does not save or gate one, so `<option>` has no effect. Use `<option>` with `fallow dead-code`.";
const AUDIT_BASELINE_MESSAGE: &str = "audit uses per-analysis baselines. Use --dead-code-baseline, --health-baseline, or --duplication-baseline (or save them with `fallow dead-code|health|duplication --save-baseline <file>`)";
const OUTPUT_GATE_MESSAGE: &str =
    "This command does not accept --ci, --fail-on-findings, --sarif-file, or --output-file";
const FORMAT_MESSAGE: &str = "`fallow <command>` supports only <formats>.";
const WATCH_FORMAT_MESSAGE: &str =
    "`fallow watch` does not support `--format badge`. Use `--format badge` with `fallow health`.";
const JSON_ONLY_FORMAT_MESSAGE: &str =
    "`fallow <command>` outputs JSON only, so it supports only <formats>.";
const VIZ_FORMAT_MESSAGE: &str = "`fallow viz` supports only <formats> for `--format`. Use `--viz-format` to select `html`, `dot`, or `mermaid`.";
const VIZ_PRETTY_MESSAGE: &str =
    "`fallow viz` does not emit a JSON payload, so `--pretty` has no effect. Remove `--pretty`.";
const REPORT_ANALYSIS_ONLY_MESSAGE: &str = "`fallow report` renders a saved JSON report without re-running analysis, so `<option>` has no effect. Pass `<option>` to the analysis command that produces `--format json`.";
const BASELINES_MESSAGE: &str = "`fallow config baselines prune` does not accept `<option>`. Name the files with --dead-code-baseline, --health-baseline and --duplication-baseline, or with the `baselines` section of the config.";
const SECURITY_MESSAGE: &str = "<option> is not valid with `fallow security`.";
const SUBCOMMAND_MESSAGE: &str = "<option> is not valid with `fallow <command>`.";
const FORMATS_OUTPUT_FILE_MESSAGE: &str = "`fallow <command>` writes the file of `--output-file` only with <formats>. With another format it prints its output to stdout, so `--output-file` has no effect.";
const NOT_READ_MESSAGE: &str =
    "`fallow <command>` does not read `<option>`, so the option has no effect.";
const VIZ_OUTPUT_FILE_MESSAGE: &str = "`fallow viz` writes the map to the path of `--out`, so `--output-file` has no effect. Use `fallow viz --out <PATH>`.";
const COVERAGE_ANALYZE_OUTPUT_FILE_MESSAGE: &str = "`fallow coverage analyze` writes a report only with <formats>, so use one of these formats with `--output-file`.";
const FLAGS_OUTPUT_FILE_MESSAGE: &str =
    "`fallow flags` writes the file of `--output-file` only with <formats>.";
const FLAGS_GATE_MESSAGE: &str = "<option> is not valid with `fallow flags`. Use `--ci` and `--fail-on-findings` with dead-code, architecture, duplication, health, audit, security, or bare invocation.";
const STDOUT_REPORT_MESSAGE: &str = "`fallow <command>` prints its output to stdout, so `--output-file` has no effect. Redirect stdout to a file instead.";
const DOCTOR_MESSAGE: &str = "<option> is not valid with `fallow doctor`.";
const DOCTOR_OUTPUT_FILE_MESSAGE: &str = "--output-file is not valid with `fallow doctor`; doctor is read-only and writes its report to stdout";
const SIMILAR_CODE_MESSAGE: &str = "<option> is not valid with this `fallow similar-code` command.";
const FINDINGS_GATE_MESSAGE: &str = "`fallow <command>` has no findings gate, so `<option>` has no effect. Use it with dead-code, architecture, duplication, health, security, audit or the bare run.";
const STALE_BASELINE_MESSAGE: &str = "`fallow <command>` does not compare a baseline, so `<option>` has no effect. Use it with dead-code, architecture, duplication, health, audit or the bare run.";
const PARSE_ERROR_MESSAGE: &str = "--fail-on-parse-error is not valid with `fallow <command>`. Use it with dead-code, architecture, duplication, health, audit or the bare run.";
const fn summary(command: &'static str) -> CommandSupport {
    supported_with_formats(
        command,
        &[Format::Human, Format::Json],
        "Use --summary with --format human or --format json. Remove --summary for other formats.",
    )
}

const LEAN_MESSAGE: &str =
    "--lean applies to `fallow dead-code`, `fallow health` and bare `fallow`. Remove --lean.";
const NO_REGRESSION_MESSAGE: &str = "This command has no regression baseline, so `<option>` has no effect. The regression flags work with bare `fallow`, `fallow dead-code`, `fallow architecture`, `fallow flags --retirement` and `fallow project info --entry-weight`. To gate on lost mutants, use `fallow mutation --compare <file> --fail-on-regression`.";
const DUPLICATION_REGRESSION_MESSAGE: &str = "`fallow <command>` has no regression baseline, so `<option>` has no effect. To gate on new clone groups, use `fallow duplication --baseline <file>`. The regression flags work with bare `fallow`, `fallow dead-code`, `fallow architecture`, `fallow flags --retirement` and `fallow project info --entry-weight`. To gate on lost mutants, use `fallow mutation --compare <file> --fail-on-regression`.";
const HEALTH_REGRESSION_MESSAGE: &str = "`fallow <command>` has no regression baseline, so `<option>` has no effect. To gate on new health findings, use `fallow health --baseline <file>`. The regression flags work with bare `fallow`, `fallow dead-code`, `fallow architecture`, `fallow flags --retirement` and `fallow project info --entry-weight`. To gate on lost mutants, use `fallow mutation --compare <file> --fail-on-regression`.";
const AUDIT_REGRESSION_MESSAGE: &str = "`fallow <command>` has no regression baseline, so `<option>` has no effect. The regression flags work with bare `fallow`, `fallow dead-code`, `fallow architecture`, `fallow flags --retirement` and `fallow project info --entry-weight`. To gate on lost mutants, use `fallow mutation --compare <file> --fail-on-regression`.";
const MUTATION_REGRESSION_MESSAGE: &str = "`fallow <command>` compares with a saved mutation report, so `<option>` has no effect. Use `fallow mutation --compare <file> --fail-on-regression`. This gate allows no lost mutant.";
const GROUP_MESSAGE: &str = "--group is valid with `fallow health --group-by` only.";
const SARIF_COMMAND_MESSAGE: &str = "`fallow <command>` does not write a SARIF file, so `--sarif-file` has no effect. Use `--format sarif` with `--output-file`, or use `--sarif-file` with bare `fallow`, `fallow dead-code`, `fallow architecture` or `fallow security`.";
const JSON_FILE_MESSAGE: &str = "`fallow <command>` has no JSON analysis report, so `--json-file` has no effect. Use `--json-file` with bare `fallow`, `fallow dead-code`, `fallow architecture`, `fallow duplication`, `fallow health`, `fallow audit` or `fallow security`.";
const SARIF_OTHER_MESSAGE: &str = "This command does not write a SARIF file, so `--sarif-file` has no effect. Use `--format sarif` with `--output-file`, or use `--sarif-file` with bare `fallow`, `fallow dead-code`, `fallow architecture` or `fallow security`.";

// Reasons.

const NO_PROJECT_ROOT_REASON: &str = "The command reads no project. It accepts `--root` because a caller can pass it to each command.";
const AUDIT_CACHE_CONFIG_REASON: &str = "`fallow config cache` removes cache folders without the config, so a config that does not load cannot block the cleanup.";
const FULL_TABLES_REASON: &str = "`--full-tables` changes only the health tables of `--lean`.";
const DOCTOR_NO_CACHE_REASON: &str =
    "`fallow doctor` does not write or reuse analysis caches. It accepts `--no-cache` as a no-op.";
const DOCTOR_THREADS_REASON: &str =
    "`--threads` controls analysis workers. `fallow doctor` does not run an analysis.";

// Command groups.

const SECURITY: &[CommandSupport] = &[rejected("security", SECURITY_MESSAGE)];
const LIST_AND_INSPECT: &[CommandSupport] = &[
    rejected("project info", NOT_READ_MESSAGE),
    rejected("inspect", NOT_READ_MESSAGE),
];
const DOCTOR: &[CommandSupport] = &[rejected("doctor", DOCTOR_MESSAGE)];
const SIMILAR_CODE: &[CommandSupport] = &[rejected("similar-code", SIMILAR_CODE_MESSAGE)];
const REPORT_ANALYSIS_ONLY: &[CommandSupport] = &[rejected("report", REPORT_ANALYSIS_ONLY_MESSAGE)];

const HUMAN_AND_JSON_FORMATS: &[Format] = &[Format::Human, Format::Json];
const JSON_ONLY_FORMATS: &[Format] = &[Format::Json];
const WATCH_FORMATS: &[Format] = &[
    Format::Human,
    Format::Json,
    Format::Sarif,
    Format::Compact,
    Format::Markdown,
    Format::CodeClimate,
    Format::PrCommentGithub,
    Format::PrCommentGitlab,
    Format::ReviewGithub,
    Format::ReviewGitlab,
    Format::GithubAnnotations,
    Format::GithubSummary,
];

/// Commands that read `--diff-file` and `--diff-stdin`.
const DIFF_INPUT_COMMANDS: &[&[CommandSupport]] = &[
    PROJECT_ANALYSES,
    SCOPED_REPORTS,
    MUTATION_SCOPE,
    DOCTOR,
    &[
        supported("report"),
        supported("watch"),
        rejected("mutation verify-tests", NOT_READ_MESSAGE),
    ],
];

// A command must opt into each analysis option it reads. A nested
// operation inherits its parent's support unless it has its own entry.
const PROJECT_ANALYSES: &[CommandSupport] = &[
    supported(BARE_RUN),
    supported("dead-code"),
    supported("architecture"),
    supported("duplication"),
    supported("health"),
    supported("audit"),
    supported("fix"),
];
const PRODUCTION: &[CommandSupport] = &[
    supported("coverage upload-inventory"),
    supported("coverage upload-static-findings"),
    supported("flags"),
    supported("inspect"),
    supported("project info"),
    supported("project workspaces"),
    supported("project boundaries"),
    supported("project suppressions"),
    supported("config show"),
    supported("config baselines"),
    supported("watch"),
    supported("viz"),
    supported("trace"),
    supported("coverage analyze"),
    supported("config rule-pack test"),
    supported("config plugins"),
];
const SCOPED_REPORTS: &[CommandSupport] = &[
    supported("security"),
    rejected("security survivors", NOT_READ_MESSAGE),
    supported("similar-code"),
    rejected("similar-code status", NOT_READ_MESSAGE),
    rejected("similar-code setup", NOT_READ_MESSAGE),
    rejected("similar-code inspect", NOT_READ_MESSAGE),
    rejected("similar-code review", NOT_READ_MESSAGE),
    rejected("similar-code cache", NOT_READ_MESSAGE),
];
const WORKSPACE_REPORTS: &[CommandSupport] =
    &[supported("flags"), supported("project suppressions")];
const MUTATION_WORKSPACE: &[CommandSupport] = &[rejected(
    "mutation",
    "<option> does not narrow `fallow <command>`. To analyze one workspace, pass the workspace directory as a path, for example `fallow mutation packages/app`.",
)];
const MUTATION_SCOPE: &[CommandSupport] = &[
    supported("mutation"),
    rejected("mutation inspect", NOT_READ_MESSAGE),
    rejected("mutation tasks", NOT_READ_MESSAGE),
    rejected("mutation claims", NOT_READ_MESSAGE),
    rejected("mutation laws", NOT_READ_MESSAGE),
    rejected("mutation export", NOT_READ_MESSAGE),
];
/// The commands that load and save a baseline with the global options.
const BASELINE_COMMANDS: &[CommandSupport] = &[
    supported(BARE_RUN),
    supported("dead-code"),
    supported("architecture"),
    supported("duplication"),
    supported("health"),
    rejected("config baselines", BASELINES_MESSAGE),
];

/// The commands that print no report and so reject the output and gate
/// options.
const OUTPUT_GATE_REJECTED: &[CommandSupport] = &[
    rejected("init", OUTPUT_GATE_MESSAGE),
    rejected("config plugins", OUTPUT_GATE_MESSAGE),
    rejected("schema", OUTPUT_GATE_MESSAGE),
    rejected("explain", OUTPUT_GATE_MESSAGE),
    rejected("setup ci-template", OUTPUT_GATE_MESSAGE),
    rejected("config show", OUTPUT_GATE_MESSAGE),
    rejected("ci", OUTPUT_GATE_MESSAGE),
    rejected("project boundaries", OUTPUT_GATE_MESSAGE),
    rejected("project info", OUTPUT_GATE_MESSAGE),
    rejected("inspect", OUTPUT_GATE_MESSAGE),
    rejected("trace", OUTPUT_GATE_MESSAGE),
    rejected("migrate", OUTPUT_GATE_MESSAGE),
    rejected("license", OUTPUT_GATE_MESSAGE),
    rejected("cloud", OUTPUT_GATE_MESSAGE),
    rejected("coverage", OUTPUT_GATE_MESSAGE),
    rejected("setup hooks", OUTPUT_GATE_MESSAGE),
    rejected("config cache", OUTPUT_GATE_MESSAGE),
];

/// `fallow flags` writes reports to `--output-file`, but rejects `--ci` and
/// `--fail-on-findings`.
const FLAGS_GATE_REJECTED: &[CommandSupport] = &[rejected("flags", FLAGS_GATE_MESSAGE)];

/// The commands that read no project and so reject `--config`.
const NO_PROJECT_COMMANDS: &[CommandSupport] = &[
    rejected("schema", NOT_READ_MESSAGE),
    rejected("telemetry", NOT_READ_MESSAGE),
    rejected("feedback", NOT_READ_MESSAGE),
];

/// The commands that read no project. A caller can pass `--root` to each
/// command, so these commands accept it.
const NO_PROJECT_ROOT: &[CommandSupport] = &[
    ignored("schema", NO_PROJECT_ROOT_REASON),
    ignored("telemetry", NO_PROJECT_ROOT_REASON),
    ignored("feedback", NO_PROJECT_ROOT_REASON),
];

/// The commands that read a project but load no config file.
const NO_CONFIG_COMMANDS: &[CommandSupport] = &[
    rejected("setup agent", NOT_READ_MESSAGE),
    ignored("config cache", AUDIT_CACHE_CONFIG_REASON),
    rejected("ci", NOT_READ_MESSAGE),
    rejected("setup ci-template", NOT_READ_MESSAGE),
    rejected("cloud", NOT_READ_MESSAGE),
    rejected("explain", NOT_READ_MESSAGE),
    rejected("setup hooks", NOT_READ_MESSAGE),
    rejected("project impact", NOT_READ_MESSAGE),
    rejected("init", NOT_READ_MESSAGE),
    rejected("license", NOT_READ_MESSAGE),
    rejected("migrate", NOT_READ_MESSAGE),
    rejected("setup recommend", NOT_READ_MESSAGE),
    rejected("config rule-pack schema", NOT_READ_MESSAGE),
    rejected("security survivors", NOT_READ_MESSAGE),
    rejected("setup type-aware", NOT_READ_MESSAGE),
];

/// Commands that read the type-aware settings.
const TYPE_AWARE_COMMANDS: &[CommandSupport] = &[
    supported(BARE_RUN),
    supported("dead-code"),
    supported("architecture"),
    supported("health"),
    supported("audit"),
    supported("config show"),
    supported("config baselines"),
    supported("fix"),
    supported("inspect"),
    supported("project suppressions"),
    supported("watch"),
];

const SEMANTIC_COMMANDS: &[&[CommandSupport]] = &[TYPE_AWARE_COMMANDS, DOCTOR, SIMILAR_CODE];

const fn not_read_row(
    option: &'static str,
    commands: &'static [&'static [CommandSupport]],
) -> GlobalOptionSupport {
    GlobalOptionSupport {
        option,
        default: Support::Rejected {
            message: NOT_READ_MESSAGE,
        },
        commands,
    }
}

/// The commands that print their output to stdout and do not write the file
/// of `--output-file`, or write it only with some output formats. `viz`
/// writes its map to the path of its own `--out` option.
const STDOUT_REPORT_COMMANDS: &[CommandSupport] = &[
    supported_with_formats("setup agent", &[Format::Json], FORMATS_OUTPUT_FILE_MESSAGE),
    supported_with_formats("fix", &[Format::GithubSummary], FORMATS_OUTPUT_FILE_MESSAGE),
    supported_with_formats(
        "config rule-pack list",
        &[Format::Json],
        FORMATS_OUTPUT_FILE_MESSAGE,
    ),
    rejected("project impact", STDOUT_REPORT_MESSAGE),
    rejected("setup recommend", STDOUT_REPORT_MESSAGE),
    rejected("config rule-pack", STDOUT_REPORT_MESSAGE),
    rejected("project suppressions", STDOUT_REPORT_MESSAGE),
    rejected("viz", VIZ_OUTPUT_FILE_MESSAGE),
    rejected("project workspaces", STDOUT_REPORT_MESSAGE),
];

/// The Impact statusline prints one line before any report or gate runs.
const IMPACT_STATUSLINE: &[CommandSupport] =
    &[rejected("project impact statusline", OUTPUT_GATE_MESSAGE)];

/// The security subcommands read saved candidates or list blind spots, so
/// they have no gate, no SARIF file and no summary.
const SECURITY_SUBCOMMANDS: &[CommandSupport] = &[
    rejected("security survivors", SUBCOMMAND_MESSAGE),
    rejected("security blind-spots", SUBCOMMAND_MESSAGE),
];

/// The commands that write the file of `--sarif-file`.
const SARIF_COMMANDS: &[CommandSupport] = &[
    supported(BARE_RUN),
    supported("dead-code"),
    supported("architecture"),
    supported("security"),
    rejected("duplication", SARIF_COMMAND_MESSAGE),
    rejected("health", SARIF_COMMAND_MESSAGE),
    rejected("audit", SARIF_COMMAND_MESSAGE),
];

/// The commands that write the file of `--json-file`. The security
/// subcommands have their own reports.
const JSON_FILE_COMMANDS: &[CommandSupport] = &[
    supported(BARE_RUN),
    supported("dead-code"),
    supported("architecture"),
    supported("duplication"),
    supported("health"),
    supported("audit"),
    supported("security"),
    rejected("security survivors", JSON_FILE_MESSAGE),
    rejected("security blind-spots", JSON_FILE_MESSAGE),
];

/// The commands that read the regression options, and the analysis commands
/// that reject them with a hint to their own baseline.
const REGRESSION_COMMANDS: &[CommandSupport] = &[
    supported(BARE_RUN),
    supported("dead-code"),
    supported("architecture"),
    supported("flags"),
    supported("project info"),
    rejected("duplication", DUPLICATION_REGRESSION_MESSAGE),
    rejected("health", HEALTH_REGRESSION_MESSAGE),
    rejected("audit", AUDIT_REGRESSION_MESSAGE),
];

const MUTATION_REGRESSION_GATE: &[CommandSupport] = &[
    supported("mutation"),
    rejected("mutation inspect", NOT_READ_MESSAGE),
    rejected("mutation tasks", NOT_READ_MESSAGE),
    rejected("mutation claims", NOT_READ_MESSAGE),
    rejected("mutation laws", NOT_READ_MESSAGE),
    rejected("mutation export", NOT_READ_MESSAGE),
    rejected("mutation verify-tests", NOT_READ_MESSAGE),
    rejected("mutation test-run", NOT_READ_MESSAGE),
];
const MUTATION_REGRESSION_BASELINE: &[CommandSupport] =
    &[rejected("mutation", MUTATION_REGRESSION_MESSAGE)];

const PARSE_ERROR_GATE: &[CommandSupport] = &[
    supported(BARE_RUN),
    supported("dead-code"),
    supported("architecture"),
    supported("health"),
    supported("audit"),
];
const DUPLICATION_GATE: &[CommandSupport] = &[supported("duplication")];
const SECURITY_GATE: &[CommandSupport] = &[supported("security")];

const fn row(
    option: &'static str,
    commands: &'static [&'static [CommandSupport]],
) -> GlobalOptionSupport {
    GlobalOptionSupport {
        option,
        default: SUPPORTED,
        commands,
    }
}

const fn baseline_row(
    option: &'static str,
    commands: &'static [&'static [CommandSupport]],
) -> GlobalOptionSupport {
    GlobalOptionSupport {
        option,
        default: Support::Rejected {
            message: NO_BASELINE_MESSAGE,
        },
        commands,
    }
}

/// A row for an option that `fallow watch` reads too, because the option
/// selects the baseline that a command loads.
const fn baseline_load_row(
    option: &'static str,
    commands: &'static [&'static [CommandSupport]],
) -> GlobalOptionSupport {
    GlobalOptionSupport {
        option,
        default: Support::Rejected {
            message: NO_BASELINE_LOAD_MESSAGE,
        },
        commands,
    }
}

const fn regression_row(
    option: &'static str,
    commands: &'static [&'static [CommandSupport]],
) -> GlobalOptionSupport {
    GlobalOptionSupport {
        option,
        default: Support::Rejected {
            message: NO_REGRESSION_MESSAGE,
        },
        commands,
    }
}

const fn gate_row(
    option: &'static str,
    message: &'static str,
    commands: &'static [&'static [CommandSupport]],
) -> GlobalOptionSupport {
    GlobalOptionSupport {
        option,
        default: Support::Rejected { message },
        commands,
    }
}

/// The support of each global option. The startup check reads the rows in
/// this order and reports the first rejected option. The order is the clap
/// definition order, except that `--tolerance` follows the other regression
/// options, so `--fail-on-regression`, `--regression-baseline` and
/// `--save-regression-baseline` come first in an error.
pub const GLOBAL_OPTION_SUPPORT: &[GlobalOptionSupport] = &[
    row("--root", &[NO_PROJECT_ROOT]),
    row(
        "--config",
        &[
            NO_PROJECT_COMMANDS,
            NO_CONFIG_COMMANDS,
            &[supported("migrate v4")],
        ],
    ),
    row("--allow-remote-extends", &[DOCTOR]),
    row("--code-config", &[DOCTOR]),
    row(
        "--format",
        &[&[
            supported_with_formats("init", &[Format::Human], FORMAT_MESSAGE),
            supported_with_formats("setup ci-template", &[Format::Human], FORMAT_MESSAGE),
            supported_with_formats("watch", WATCH_FORMATS, WATCH_FORMAT_MESSAGE),
            supported_with_formats(
                "fix",
                &[Format::Human, Format::Json, Format::GithubSummary],
                FORMAT_MESSAGE,
            ),
            supported_with_formats("setup recommend", HUMAN_AND_JSON_FORMATS, FORMAT_MESSAGE),
            supported_with_formats("config plugins", HUMAN_AND_JSON_FORMATS, FORMAT_MESSAGE),
            supported_with_formats(
                "config rule-pack list",
                HUMAN_AND_JSON_FORMATS,
                FORMAT_MESSAGE,
            ),
            supported_with_formats("config cache", HUMAN_AND_JSON_FORMATS, FORMAT_MESSAGE),
            supported_with_formats("license", HUMAN_AND_JSON_FORMATS, FORMAT_MESSAGE),
            supported_with_formats("telemetry", HUMAN_AND_JSON_FORMATS, FORMAT_MESSAGE),
            supported_with_formats("feedback", HUMAN_AND_JSON_FORMATS, FORMAT_MESSAGE),
            supported_with_formats("cloud", HUMAN_AND_JSON_FORMATS, FORMAT_MESSAGE),
            supported_with_formats("ci", JSON_ONLY_FORMATS, JSON_ONLY_FORMAT_MESSAGE),
            supported_with_formats("coverage", &[Format::Json, Format::Human], FORMAT_MESSAGE),
            supported_with_formats(
                "coverage review-packet",
                JSON_ONLY_FORMATS,
                JSON_ONLY_FORMAT_MESSAGE,
            ),
            supported_with_formats(
                "coverage deployment-changes",
                JSON_ONLY_FORMATS,
                JSON_ONLY_FORMAT_MESSAGE,
            ),
            supported_with_formats("viz", HUMAN_AND_JSON_FORMATS, VIZ_FORMAT_MESSAGE),
            supported_with_formats("project info", HUMAN_AND_JSON_FORMATS, FORMAT_MESSAGE),
            supported_with_formats("project workspaces", HUMAN_AND_JSON_FORMATS, FORMAT_MESSAGE),
            supported_with_formats("project boundaries", HUMAN_AND_JSON_FORMATS, FORMAT_MESSAGE),
            supported_with_formats(
                "project impact enable",
                HUMAN_AND_JSON_FORMATS,
                FORMAT_MESSAGE,
            ),
            supported_with_formats(
                "project impact disable",
                HUMAN_AND_JSON_FORMATS,
                FORMAT_MESSAGE,
            ),
            supported_with_formats(
                "project impact default",
                HUMAN_AND_JSON_FORMATS,
                FORMAT_MESSAGE,
            ),
            supported_with_formats(
                "project impact reset",
                HUMAN_AND_JSON_FORMATS,
                FORMAT_MESSAGE,
            ),
        ]],
    ),
    row("--pretty", &[&[rejected("viz", VIZ_PRETTY_MESSAGE)]]),
    GlobalOptionSupport {
        option: "--lean",
        default: Support::Rejected {
            message: LEAN_MESSAGE,
        },
        commands: &[&[
            supported(BARE_RUN),
            supported("dead-code"),
            supported("health"),
        ]],
    },
    GlobalOptionSupport {
        option: "--full-tables",
        default: Support::Ignored {
            reason: FULL_TABLES_REASON,
        },
        commands: &[
            &[supported(BARE_RUN), supported("health")],
            SECURITY,
            LIST_AND_INSPECT,
        ],
    },
    row("--quiet", &[]),
    not_read_row(
        "--changed-since",
        &[
            PROJECT_ANALYSES,
            SCOPED_REPORTS,
            WORKSPACE_REPORTS,
            MUTATION_SCOPE,
            DOCTOR,
            &[
                supported("project info"),
                supported("config show"),
                supported("coverage review-packet"),
                supported("coverage deployment-changes"),
                rejected(
                    "inspect",
                    "`fallow inspect` does not read <option> (--base).",
                ),
            ],
        ],
    ),
    not_read_row(
        "--no-package-baselines",
        &[
            SECURITY,
            DOCTOR,
            SIMILAR_CODE,
            &[
                supported(BARE_RUN),
                supported("dead-code"),
                supported("architecture"),
                supported("duplication"),
                supported("fix"),
                supported("config show"),
            ],
        ],
    ),
    not_read_row("--diff-file", DIFF_INPUT_COMMANDS),
    not_read_row("--diff-stdin", DIFF_INPUT_COMMANDS),
    row("--max-file-size", &[DOCTOR]),
    baseline_load_row(
        "--baseline",
        &[
            BASELINE_COMMANDS,
            &[rejected("audit", AUDIT_BASELINE_MESSAGE)],
            SECURITY,
            DOCTOR,
            SIMILAR_CODE,
            &[supported("migrate v4"), supported("watch")],
        ],
    ),
    baseline_load_row(
        "--no-baseline",
        &[
            BASELINE_COMMANDS,
            &[supported("audit"), supported("watch")],
            SECURITY,
            DOCTOR,
            SIMILAR_CODE,
        ],
    ),
    row(
        "--baseline-mode",
        &[LIST_AND_INSPECT, SECURITY, DOCTOR, SIMILAR_CODE],
    ),
    row("--parent-run", &[DOCTOR, SIMILAR_CODE]),
    baseline_row(
        "--save-baseline",
        &[
            BASELINE_COMMANDS,
            &[rejected("watch", WATCH_BASELINE_MESSAGE)],
            &[rejected("audit", AUDIT_BASELINE_MESSAGE)],
            SECURITY,
            DOCTOR,
            SIMILAR_CODE,
        ],
    ),
    not_read_row(
        "--production",
        &[
            PROJECT_ANALYSES,
            PRODUCTION,
            MUTATION_SCOPE,
            SECURITY,
            DOCTOR,
            SIMILAR_CODE,
        ],
    ),
    not_read_row(
        "--no-production",
        &[
            PROJECT_ANALYSES,
            PRODUCTION,
            MUTATION_SCOPE,
            SECURITY,
            DOCTOR,
            SIMILAR_CODE,
        ],
    ),
    not_read_row(
        "--workspace",
        &[
            PROJECT_ANALYSES,
            SCOPED_REPORTS,
            WORKSPACE_REPORTS,
            MUTATION_WORKSPACE,
            DOCTOR,
            &[
                supported("project info"),
                supported("inspect"),
                supported("report"),
            ],
        ],
    ),
    not_read_row(
        "--changed-workspaces",
        &[
            PROJECT_ANALYSES,
            SCOPED_REPORTS,
            WORKSPACE_REPORTS,
            MUTATION_WORKSPACE,
            DOCTOR,
        ],
    ),
    row(
        "--group-by",
        &[LIST_AND_INSPECT, SECURITY, DOCTOR, SIMILAR_CODE],
    ),
    GlobalOptionSupport {
        option: "--group",
        default: Support::Rejected {
            message: GROUP_MESSAGE,
        },
        commands: &[&[supported("health")]],
    },
    not_read_row(
        "--explain",
        &[
            DOCTOR,
            SECURITY_SUBCOMMANDS,
            &[
                supported(BARE_RUN),
                supported("dead-code"),
                supported("architecture"),
                supported("duplication"),
                supported("health"),
                supported("audit"),
                supported("security"),
                supported("flags"),
                supported("watch"),
                supported("coverage setup"),
                supported("coverage analyze"),
            ],
        ],
    ),
    row(
        "--explain-skipped",
        &[LIST_AND_INSPECT, SECURITY, DOCTOR, SIMILAR_CODE],
    ),
    GlobalOptionSupport {
        option: "--summary",
        default: Support::Rejected {
            message: "Use --summary with the combined run, dead-code, architecture, duplication, health, flags, audit or security. Otherwise remove --summary.",
        },
        commands: &[
            SECURITY_SUBCOMMANDS,
            &[
                summary(BARE_RUN),
                summary("dead-code"),
                summary("architecture"),
                summary("duplication"),
                summary("health"),
                summary("flags"),
                summary("audit"),
                summary("security"),
            ],
        ],
    },
    gate_row(
        "--ci",
        FINDINGS_GATE_MESSAGE,
        &[
            PARSE_ERROR_GATE,
            DUPLICATION_GATE,
            SECURITY_GATE,
            &[supported("report")],
            OUTPUT_GATE_REJECTED,
            FLAGS_GATE_REJECTED,
            DOCTOR,
            SIMILAR_CODE,
            IMPACT_STATUSLINE,
            SECURITY_SUBCOMMANDS,
        ],
    ),
    GlobalOptionSupport {
        option: "--report-only",
        default: Support::Rejected {
            message: "`fallow <command>` does not support `--report-only`. Use it with an analysis command.",
        },
        commands: &[
            &[
                supported(BARE_RUN),
                supported("dead-code"),
                supported("architecture"),
                supported("duplication"),
                supported("health"),
                supported("security"),
                supported("audit"),
                supported("flags"),
                supported("project boundaries"),
                supported("project info"),
                supported("mutation"),
                supported("inspect"),
                supported("watch"),
                supported("config baselines"),
            ],
            SECURITY_SUBCOMMANDS,
        ],
    },
    GlobalOptionSupport {
        option: "--no-findings-gate",
        default: Support::Rejected {
            message: "Use `--no-findings-gate` with dead-code, architecture, duplication, health, security, audit or bare fallow.",
        },
        commands: &[
            &[
                supported(BARE_RUN),
                supported("dead-code"),
                supported("architecture"),
                supported("duplication"),
                supported("health"),
                supported("security"),
                supported("audit"),
            ],
            SECURITY_SUBCOMMANDS,
        ],
    },
    gate_row(
        "--fail-on-findings",
        FINDINGS_GATE_MESSAGE,
        &[
            PARSE_ERROR_GATE,
            DUPLICATION_GATE,
            SECURITY_GATE,
            OUTPUT_GATE_REJECTED,
            FLAGS_GATE_REJECTED,
            DOCTOR,
            SIMILAR_CODE,
            IMPACT_STATUSLINE,
            SECURITY_SUBCOMMANDS,
            REPORT_ANALYSIS_ONLY,
        ],
    ),
    GlobalOptionSupport {
        option: "--sarif-file",
        default: Support::Rejected {
            message: SARIF_OTHER_MESSAGE,
        },
        commands: &[
            SARIF_COMMANDS,
            OUTPUT_GATE_REJECTED,
            &[rejected("flags", SARIF_COMMAND_MESSAGE)],
            DOCTOR,
            SIMILAR_CODE,
            SECURITY_SUBCOMMANDS,
        ],
    },
    GlobalOptionSupport {
        option: "--json-file",
        default: Support::Rejected {
            message: JSON_FILE_MESSAGE,
        },
        commands: &[JSON_FILE_COMMANDS],
    },
    row(
        "--output-file",
        &[
            OUTPUT_GATE_REJECTED,
            STDOUT_REPORT_COMMANDS,
            &[
                rejected("doctor", DOCTOR_OUTPUT_FILE_MESSAGE),
                supported_with_formats(
                    "flags",
                    &[
                        Format::Human,
                        Format::Json,
                        Format::Compact,
                        Format::Sarif,
                        Format::Markdown,
                        Format::CodeClimate,
                    ],
                    FLAGS_OUTPUT_FILE_MESSAGE,
                ),
                // The `coverage` row of OUTPUT_GATE_REJECTED rejects the
                // option for the other coverage subcommands.
                supported_with_formats(
                    "coverage analyze",
                    &[Format::Json, Format::Human],
                    COVERAGE_ANALYZE_OUTPUT_FILE_MESSAGE,
                ),
                rejected("telemetry", OUTPUT_GATE_MESSAGE),
                rejected("feedback", OUTPUT_GATE_MESSAGE),
            ],
        ],
    ),
    row(
        "--report-path-prefix",
        &[LIST_AND_INSPECT, DOCTOR, SIMILAR_CODE],
    ),
    regression_row(
        "--fail-on-regression",
        &[
            REGRESSION_COMMANDS,
            MUTATION_REGRESSION_GATE,
            SECURITY,
            DOCTOR,
            SIMILAR_CODE,
        ],
    ),
    gate_row(
        "--fail-on-stale-baseline",
        STALE_BASELINE_MESSAGE,
        &[
            PARSE_ERROR_GATE,
            DUPLICATION_GATE,
            &[rejected("watch", WATCH_BASELINE_MESSAGE)],
            LIST_AND_INSPECT,
            SECURITY,
            DOCTOR,
            SIMILAR_CODE,
        ],
    ),
    baseline_row(
        "--fail-on-baseline-growth",
        &[
            BASELINE_COMMANDS,
            &[rejected("watch", WATCH_BASELINE_MESSAGE)],
            &[supported("audit")],
            SECURITY,
            DOCTOR,
            SIMILAR_CODE,
        ],
    ),
    baseline_row(
        "--baseline-base",
        &[
            BASELINE_COMMANDS,
            &[rejected("watch", WATCH_BASELINE_MESSAGE)],
            &[supported("audit")],
            SECURITY,
            DOCTOR,
            SIMILAR_CODE,
        ],
    ),
    gate_row(
        "--fail-on-parse-error",
        PARSE_ERROR_MESSAGE,
        &[
            PARSE_ERROR_GATE,
            DUPLICATION_GATE,
            LIST_AND_INSPECT,
            SECURITY,
            DOCTOR,
            SIMILAR_CODE,
        ],
    ),
    regression_row(
        "--regression-baseline",
        &[
            REGRESSION_COMMANDS,
            MUTATION_REGRESSION_BASELINE,
            SECURITY,
            DOCTOR,
            SIMILAR_CODE,
            &[supported("migrate v4")],
        ],
    ),
    regression_row(
        "--save-regression-baseline",
        &[
            REGRESSION_COMMANDS,
            MUTATION_REGRESSION_BASELINE,
            SECURITY,
            DOCTOR,
            SIMILAR_CODE,
        ],
    ),
    regression_row(
        "--tolerance",
        &[
            REGRESSION_COMMANDS,
            MUTATION_REGRESSION_BASELINE,
            SECURITY,
            DOCTOR,
            SIMILAR_CODE,
        ],
    ),
    row(
        "--include-entry-exports",
        &[LIST_AND_INSPECT, SECURITY, DOCTOR, SIMILAR_CODE],
    ),
    row(
        "--show-cascade",
        &[
            LIST_AND_INSPECT,
            SECURITY,
            DOCTOR,
            SIMILAR_CODE,
            REPORT_ANALYSIS_ONLY,
        ],
    ),
    not_read_row("--type-aware", SEMANTIC_COMMANDS),
    not_read_row("--no-type-aware", SEMANTIC_COMMANDS),
    not_read_row("--type-aware-project", SEMANTIC_COMMANDS),
    not_read_row("--type-aware-require", SEMANTIC_COMMANDS),
    not_read_row("--type-aware-run-external-code", SEMANTIC_COMMANDS),
    row(
        "--no-cache",
        &[&[ignored("doctor", DOCTOR_NO_CACHE_REASON)]],
    ),
    row("--threads", &[&[ignored("doctor", DOCTOR_THREADS_REASON)]]),
    row(
        "--performance",
        &[LIST_AND_INSPECT, SECURITY, DOCTOR, SIMILAR_CODE],
    ),
];

/// The row of `option`, a long option such as `--save-baseline`.
#[must_use]
pub fn option_support(option: &str) -> Option<&'static GlobalOptionSupport> {
    GLOBAL_OPTION_SUPPORT
        .iter()
        .find(|row| row.option == option)
}

/// The error message for the first global option on the command line that
/// the command rejects with the resolved output format `output`, or `None`
/// when the command accepts each one.
///
/// Call it with the matches of the root command, before `FromArgMatches`
/// takes the values out of them.
#[must_use]
pub fn rejected_option(
    root: &clap::Command,
    matches: &ArgMatches,
    output: OutputFormat,
    external: Option<&str>,
) -> Option<String> {
    let (path, leaf) = command_path(matches);
    let command = if path.is_empty() {
        external.unwrap_or(BARE_RUN)
    } else {
        path.as_str()
    };
    let decisions = command == "audit" && leaf.get_flag("decisions");
    let ctx = OptionCheckContext {
        root,
        leaf,
        command,
        decisions,
        output,
    };
    GLOBAL_OPTION_SUPPORT
        .iter()
        .find_map(|row| check_option_row(row, &ctx, true))
        .or_else(|| {
            GLOBAL_OPTION_SUPPORT
                .iter()
                .find_map(|row| check_option_row(row, &ctx, false))
        })
}

struct OptionCheckContext<'a> {
    root: &'a clap::Command,
    leaf: &'a ArgMatches,
    command: &'a str,
    decisions: bool,
    output: OutputFormat,
}

fn resolve_row_support<'a>(
    row: &GlobalOptionSupport,
    command: &'a str,
    decisions: bool,
) -> (Support, &'a str) {
    if decisions {
        let support = match row.option {
            "--report-only"
            | "--type-aware-project"
            | "--diff-stdin"
            | "--ci"
            | "--fail-on-findings"
            | "--fail-on-stale-baseline"
            | "--fail-on-parse-error" => Support::Supported,
            "--summary" => Support::Rejected {
                message: "Use --summary with the audit report or --brief. Remove --summary for --decisions.",
            },
            _ if modes::analysis_option(row.option) => row.support_for("audit"),
            _ => row.default,
        };
        (support, "audit --decisions")
    } else if command.starts_with("hooks gate-runtime") {
        (row.support_for("setup hooks"), "hooks gate-runtime")
    } else {
        row.lookup(command)
    }
}

fn check_option_row(
    row: &GlobalOptionSupport,
    ctx: &OptionCheckContext<'_>,
    explicit_only: bool,
) -> Option<String> {
    let (support, decided_by) = resolve_row_support(row, ctx.command, ctx.decisions);
    let id = global_arg_id(ctx.root, row.option)?;
    let on_cli = ctx.leaf.value_source(id) == Some(ValueSource::CommandLine);
    if explicit_only != on_cli {
        return None;
    }
    if row.option == "--format"
        && let Some(message) = modes::format_rejection(ctx.command, ctx.leaf, ctx.output)
    {
        return Some(message);
    }
    if !should_check_option(row.option, decided_by, on_cli) {
        return None;
    }
    if let Some(message) = mode_rejection_for_option(on_cli, ctx.command, ctx.leaf, row.option) {
        return Some(message);
    }
    let effective_output =
        effective_output_for_option(row.option, ctx.leaf, id, on_cli, ctx.output);
    let message = rejected_support_message(support, effective_output)?;
    let analysis = modes::analysis_option(row.option);
    let path = if analysis && !ctx.decisions {
        ctx.command
    } else {
        decided_by
    };
    let message = render(message, row.option, path).replace("<formats>", &formats_text(support));
    if analysis && !message.contains(path) {
        return Some(render(SUBCOMMAND_MESSAGE, row.option, path));
    }
    if matches!(ctx.command, "security" | "inspect" | "project info")
        && (!message.contains(ctx.command) || !message.contains(row.option))
    {
        return Some(format!(
            "`fallow {}` does not accept {}. {message}",
            ctx.command, row.option
        ));
    }
    Some(message)
}

fn mode_rejection_for_option(
    on_cli: bool,
    command: &str,
    leaf: &ArgMatches,
    option: &str,
) -> Option<String> {
    if on_cli {
        modes::rejection(command, leaf, option)
    } else {
        None
    }
}

fn rejected_support_message(support: Support, output: OutputFormat) -> Option<&'static str> {
    match support {
        Support::Rejected { message } => Some(message),
        Support::SupportedWithFormats { formats, message }
            if !formats.iter().any(|format| same_format(*format, output)) =>
        {
            Some(message)
        }
        _ => None,
    }
}

/// Whether `rejected_option` checks `option` on `command`.
///
/// Most options apply only when explicitly passed on the command line. For
/// `--format`, commands that honor `FALLOW_FORMAT` also validate the resolved
/// format when `--format` is omitted; `init` and `setup ci-template` stay
/// human-only unless `--format` is explicit.
fn should_check_option(option: &str, command: &str, on_cli: bool) -> bool {
    on_cli || (option == "--format" && !matches!(command, "init" | "setup ci-template"))
}

/// Check the original explicit `--format` value before command-level JSON coercion.
fn effective_output_for_option(
    option: &str,
    leaf: &ArgMatches,
    id: &str,
    on_cli: bool,
    output: OutputFormat,
) -> OutputFormat {
    if option == "--format" && on_cli {
        leaf.get_one::<Format>(id)
            .copied()
            .map_or(output, OutputFormat::from)
    } else {
        output
    }
}

/// Whether the `--format` value `format` selects the output format `output`.
fn same_format(format: Format, output: OutputFormat) -> bool {
    std::mem::discriminant(&OutputFormat::from(format)) == std::mem::discriminant(&output)
}

/// The `--format` value of `format`, for example `json`.
fn format_name(format: Format) -> String {
    format
        .to_possible_value()
        .map_or_else(String::new, |value| value.get_name().to_owned())
}

/// The formats of a [`Support::SupportedWithFormats`] as message text, for
/// example `` `--format json` ``.
fn formats_text(support: Support) -> String {
    let Support::SupportedWithFormats { formats, .. } = support else {
        return String::new();
    };
    let names: Vec<String> = formats
        .iter()
        .map(|format| format!("`--format {}`", format_name(*format)))
        .collect();
    match names.as_slice() {
        [] => String::new(),
        [only] => only.clone(),
        [first, second] => format!("{first} or {second}"),
        [head @ .., last] => format!("{} or {last}", head.join(", ")),
    }
}

/// The subcommand path of `matches`, such as `project impact statusline`, and the
/// matches of the deepest subcommand. clap copies the value of a global
/// option to the matches of each subcommand level.
fn command_path(matches: &ArgMatches) -> (String, &ArgMatches) {
    let mut path = String::new();
    let mut current = matches;
    while let Some((name, sub)) = current.subcommand() {
        if !path.is_empty() {
            path.push(' ');
        }
        path.push_str(name);
        current = sub;
    }
    (path, current)
}

fn global_arg_id<'a>(root: &'a clap::Command, option: &str) -> Option<&'a str> {
    let long = option.strip_prefix("--")?;
    root.get_arguments()
        .find(|arg| arg.is_global_set() && arg.get_long() == Some(long))
        .map(|arg| arg.get_id().as_str())
}

fn render(message: &str, option: &str, command: &str) -> String {
    message
        .replace("<option>", option)
        .replace("<command>", command)
}

#[cfg(test)]
#[path = "global_option_support_tests.rs"]
mod tests;
