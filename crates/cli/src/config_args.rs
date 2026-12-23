//! Arguments of the `fallow config show` subcommand.

use clap::{Args, ValueEnum};

use crate::AnalysisKind;

/// The flags of `fallow config show`.
#[derive(Args)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "clap needs one field per command line flag"
)]
pub struct ConfigArgs {
    /// Print only the config file path (one line, no JSON)
    #[arg(long, help_heading = "Output")]
    pub path: bool,

    /// Print the config file and each `extends` target that Fallow loads as
    /// JSON. A local file has its path, each symbolic link of that path and the
    /// file behind the links. The output also has each path where Fallow
    /// looked first and found no file. The command does not start an analysis.
    #[arg(long, conflicts_with_all = ["path", "resolved"], help_heading = "Output")]
    pub files: bool,

    /// Print each decision of a run and its source as JSON, including the
    /// selected analyses, production modes, `settings.type_aware_require`
    /// and `settings.type_aware_projects`. Environment variables show by name only.
    /// Invalid type-aware settings that the run reads cause exit code 2.
    #[arg(long, conflicts_with = "path", help_heading = "Output")]
    pub resolved: bool,

    /// The command whose rules `--resolved` applies. Without it, the rules of
    /// the bare `fallow` run apply.
    #[arg(
        long = "for",
        value_enum,
        value_name = "COMMAND",
        requires = "resolved",
        help_heading = "Run"
    )]
    pub for_command: Option<ForCommand>,

    /// With `--resolved`: run only these analyses, as `--only-analyses` of the bare
    /// run or of `fallow audit` does.
    #[arg(
        long = "only-analyses",
        value_delimiter = ',',
        requires = "resolved",
        help_heading = "Run"
    )]
    pub only: Vec<AnalysisKind>,

    /// With `--resolved`: skip these analyses, as `--skip-analyses` of the bare run or
    /// of `fallow audit` does.
    #[arg(
        long = "skip-analyses",
        value_delimiter = ',',
        requires = "resolved",
        conflicts_with = "only",
        help_heading = "Run"
    )]
    pub skip: Vec<AnalysisKind>,

    /// With `--resolved`: run dead-code analysis in production mode.
    #[arg(
        long = "production-dead-code",
        requires = "resolved",
        help_heading = "Run"
    )]
    pub production_dead_code: bool,

    /// With `--resolved`: run health analysis in production mode.
    #[arg(
        long = "production-health",
        requires = "resolved",
        help_heading = "Run"
    )]
    pub production_health: bool,

    /// With `--resolved`: run duplication analysis in production mode.
    #[arg(
        long = "production-duplication",
        requires = "resolved",
        help_heading = "Run"
    )]
    pub production_duplication: bool,
}

/// The command whose rules `fallow config show --resolved` applies.
#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ForCommand {
    /// The bare `fallow` run.
    Combined,
    /// `fallow audit`.
    Audit,
    /// `fallow dead-code`.
    DeadCode,
    /// `fallow duplication`.
    Duplication,
    /// `fallow health`.
    Health,
}
