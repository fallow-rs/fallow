//! Arguments of the `fallow security` subcommands.

use super::*;

#[derive(Subcommand)]
pub enum SecuritySubcommand {
    /// Filter security candidates using verifier verdicts and report the survivors.
    Survivors {
        /// Path to a JSON output file from `fallow security --format json`.
        #[arg(long, value_name = "PATH")]
        candidates: PathBuf,
        /// Path to the JSON file containing verifier verdicts.
        #[arg(long, value_name = "PATH")]
        verdicts: PathBuf,
        /// Fail if any candidate has no matching verdict.
        #[arg(long)]
        require_verdict_for_each_candidate: bool,
    },
    /// Group unresolved call sites into security blind spots.
    #[command(name = "blind-spots")]
    BlindSpots {
        /// Limit reported blind spots to the specified files.
        #[arg(long, value_name = "PATH")]
        file: Vec<PathBuf>,
    },
}
