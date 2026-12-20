//! The `fallow setup type-aware` subcommands.

use clap::Subcommand;

#[derive(Clone, Subcommand)]
pub enum TypeAwareCli {
    /// Check whether type-aware analysis is installed and matches this Fallow version, without running analysis.
    Status,
    #[command(flatten)]
    Install(crate::ext_dispatch::InstallCommand),
}

/// CLI mirror of [`fallow_config::TypeAwareRequire`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum TypeAwareRequireArg {
    /// Keep conservative findings and report type-aware gaps.
    BestEffort,
    /// Fail the gate if a requested type-aware query is incomplete.
    Complete,
}
