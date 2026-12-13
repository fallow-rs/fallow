//! The `fallow type-aware` subcommands.

use std::path::PathBuf;

use clap::Subcommand;

#[derive(Clone, Subcommand)]
pub enum TypeAwareCli {
    /// Check whether type-aware analysis is installed and matches this Fallow version, without running analysis.
    Status,
    /// Install the signed type-aware analysis package for this Fallow version into your user directory.
    ///
    /// Use this with non-npm installs (Homebrew, `cargo install`, or a release
    /// archive). Fallow checks the Node.js platform, downloads the bundle from
    /// the GitHub release, verifies its signatures against the release keys, and
    /// unpacks it. Respects `HTTPS_PROXY`, `HTTP_PROXY`, `NO_PROXY`, and
    /// `FALLOW_CA_BUNDLE`. Requires Node.js 20 or later on `PATH`.
    Setup {
        /// Skip the confirmation prompt. Required if stdin is not a terminal.
        #[arg(long)]
        yes: bool,
        /// Install from a local bundle file instead of downloading it. Matching
        /// `<file>.sig` and `<file>.mldsa65.sig` signature files must be in the
        /// same directory.
        #[arg(long, value_name = "FILE")]
        from: Option<PathBuf>,
    },
    /// Remove type-aware analysis packages for other Fallow versions from the setup directory.
    ///
    /// Keeps the package matching the current Fallow binary.
    Cleanup {
        /// Skip the confirmation prompt. Required if stdin is not a terminal.
        #[arg(long)]
        yes: bool,
    },
}

/// CLI mirror of [`fallow_config::TypeAwareRequire`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum TypeAwareRequireArg {
    /// Keep conservative findings and report type-aware gaps.
    BestEffort,
    /// Fail the gate if a requested type-aware query is incomplete.
    Complete,
}
