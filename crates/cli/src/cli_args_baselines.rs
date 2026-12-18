//! Arguments of `fallow baselines`.

use super::*;

/// Baseline kind selected by `fallow baselines prune --only`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, clap::ValueEnum)]
pub enum BaselineKindArg {
    /// Dead-code baseline (`baselines.deadCode`).
    DeadCode,
    /// Health baseline (`baselines.health`).
    Health,
    /// Duplication baseline (`baselines.dupes`).
    #[value(alias = "duplication")]
    Dupes,
}

impl From<BaselineKindArg> for fallow_engine::baseline::BaselineKind {
    fn from(kind: BaselineKindArg) -> Self {
        match kind {
            BaselineKindArg::DeadCode => Self::DeadCode,
            BaselineKindArg::Health => Self::Health,
            BaselineKindArg::Dupes => Self::Dupes,
        }
    }
}

#[derive(Subcommand)]
pub enum BaselinesCli {
    /// Remove baseline entries that match no current finding and tighten
    /// downgraded health severity buckets.
    ///
    /// Reads the files configured under `baselines.deadCode`,
    /// `baselines.health`, and `baselines.dupes` (falling back to
    /// `audit.deadCodeBaseline`, `audit.healthBaseline`, and
    /// `audit.dupesBaseline` if unset), runs a full-project analysis
    /// (respecting `--production` and the config file), removes entries that
    /// match no current finding, and tightens health severity slots down to the
    /// lower severities they cover. Use `--only` to select specific baseline
    /// kinds when other configured baselines use another mode. Never adds
    /// entries; use `fallow <command> --save-baseline` to record new findings.
    ///
    /// Exit codes: 0 if pruned or already clean, 1 with `--check` if stale or
    /// tightenable entries exist, and 2 if a file cannot be read or pruned.
    /// Files using an older key format or a different mode (`--production` or
    /// `--include-entry-exports`) are skipped with the command to re-run.
    Prune {
        /// Report entries that would be removed or tightened without modifying any baseline file.
        #[arg(long, help_heading = "Gates")]
        check: bool,

        /// Prune only these baseline kinds (`dead-code`, `health`, `dupes`).
        /// Repeatable or comma-separated. `--only-analyses` is the version 4 name.
        #[arg(
            long,
            visible_alias = "only-analyses",
            value_enum,
            value_delimiter = ',',
            help_heading = "Scope"
        )]
        only: Vec<BaselineKindArg>,

        /// Dead-code baseline file to prune. Overrides `baselines.deadCode`.
        #[arg(long, value_name = "PATH", help_heading = "Baselines")]
        dead_code_baseline: Option<PathBuf>,

        /// Health baseline file to prune. Overrides `baselines.health`.
        #[arg(long, value_name = "PATH", help_heading = "Baselines")]
        health_baseline: Option<PathBuf>,

        /// Duplication baseline file to prune. Overrides `baselines.dupes`.
        /// `--duplication-baseline` is the version 4 name.
        #[arg(
            long,
            visible_alias = "duplication-baseline",
            value_name = "PATH",
            help_heading = "Baselines"
        )]
        dupes_baseline: Option<PathBuf>,

        /// Coverage input for CRAP scores, matching `fallow health --coverage`.
        /// Pass the same input used when saving the health baseline.
        #[arg(long, value_name = "PATH", help_heading = "Coverage")]
        coverage: Option<PathBuf>,

        /// Absolute path prefix to strip from coverage file paths before
        /// joining with the project root.
        #[arg(long, value_name = "PATH", help_heading = "Coverage")]
        coverage_root: Option<PathBuf>,
    },
}
