//! Command arguments for feedback reports.

use std::path::PathBuf;

use clap::{Args, ValueEnum};
use serde::Deserialize;

const REPORT_HEADING: &str = "Input";
const SUBMIT_HEADING: &str = "Run";

/// What kind of feedback the report gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FeedbackKind {
    /// A command failed, crashed or gave wrong output.
    Bug,
    /// Fallow reported code, a dependency or a file that is in use.
    #[serde(alias = "false_positive")]
    FalsePositive,
    /// Fallow missed a problem that is in the code.
    #[serde(alias = "false_negative")]
    FalseNegative,
    /// A task took more steps than it should, or the output was unclear.
    Friction,
    /// A capability that Fallow does not have.
    Feature,
    /// The docs or the help text were wrong or missing.
    Docs,
}

#[cfg(feature = "network")]
impl FeedbackKind {
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Bug => "bug",
            Self::FalsePositive => "false positive",
            Self::FalseNegative => "false negative",
            Self::Friction => "friction",
            Self::Feature => "feature request",
            Self::Docs => "docs",
        }
    }
}

/// How much the problem cost the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FeedbackImpact {
    /// The task could not be completed.
    Blocked,
    /// The task was completed with a workaround.
    #[serde(alias = "worked_around")]
    WorkedAround,
    /// The problem cost little time.
    Minor,
}

#[cfg(feature = "network")]
impl FeedbackImpact {
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Blocked => "blocked",
            Self::WorkedAround => "worked around",
            Self::Minor => "minor",
        }
    }
}

/// Arguments of `fallow feedback`.
#[derive(Args, Debug, Default, Clone)]
pub struct FeedbackArgs {
    /// A short note. The first line becomes the issue title.
    pub message: Option<String>,

    /// What kind of feedback this is (default: friction).
    #[arg(long = "type", value_enum, help_heading = REPORT_HEADING)]
    pub kind: Option<FeedbackKind>,

    /// How much the problem cost.
    #[arg(long, value_enum, help_heading = REPORT_HEADING)]
    pub impact: Option<FeedbackImpact>,

    /// The task that you tried to do.
    #[arg(long, allow_hyphen_values = true, help_heading = REPORT_HEADING)]
    pub task: Option<String>,

    /// The Fallow command that you ran.
    #[arg(long, allow_hyphen_values = true, help_heading = REPORT_HEADING)]
    pub command: Option<String>,

    /// The result that you expected.
    #[arg(long, allow_hyphen_values = true, help_heading = REPORT_HEADING)]
    pub expected: Option<String>,

    /// The result that you got.
    #[arg(long, allow_hyphen_values = true, help_heading = REPORT_HEADING)]
    pub actual: Option<String>,

    /// The name of the coding agent that writes the report, such as `claude-code`.
    #[arg(long, allow_hyphen_values = true, help_heading = REPORT_HEADING)]
    pub agent: Option<String>,

    /// Read the report from a JSON file, or from stdin with `-`. A flag
    /// overrides the same field in the file.
    #[arg(long, value_name = "FILE", help_heading = REPORT_HEADING)]
    pub input_json: Option<PathBuf>,

    /// Create the issue with the GitHub CLI (`gh`). Without this flag the
    /// command prints a preview and a prefilled link, and sends nothing.
    #[arg(long, conflicts_with = "dry_run", help_heading = SUBMIT_HEADING)]
    pub yes: bool,

    /// Create the issue only when the report still has this digest, the
    /// `feedback.digest` of the preview. A changed report exits 2.
    #[arg(long, value_name = "DIGEST", requires = "yes", help_heading = SUBMIT_HEADING)]
    pub confirm: Option<String>,

    /// Print the preview and the prefilled link only. This is the default.
    #[arg(long, help_heading = SUBMIT_HEADING)]
    pub dry_run: bool,

    /// Leave out the Fallow version and the operating system.
    #[arg(long, help_heading = SUBMIT_HEADING)]
    pub no_diagnostics: bool,
}
