//! License commands for runtime coverage.
use std::path::PathBuf;

#[derive(clap::Subcommand)]
pub enum LicenseCli {
    /// Activate a license JWT.
    ///
    /// Pass the JWT as a positional argument, read it with `--from-file`, or
    /// pipe it to `fallow license activate --stdin`. Whitespace is trimmed
    /// before signature verification.
    Activate {
        /// License JWT passed as a positional argument.
        #[arg(value_name = "JWT")]
        jwt: Option<String>,

        /// Path to a file containing the license JWT.
        #[arg(long, value_name = "PATH", conflicts_with = "jwt")]
        from_file: Option<PathBuf>,

        /// Read the license JWT from stdin.
        #[arg(long, conflicts_with_all = ["jwt", "from_file"])]
        stdin: bool,

        /// Start a 30-day email-verified trial in a single step.
        ///
        /// Limited to 5 requests per hour per IP. In CI or behind a shared NAT,
        /// start the trial from a developer machine and set `FALLOW_LICENSE`
        /// (or `FALLOW_LICENSE_PATH`) on the runner instead of running
        /// `activate --trial` in every job.
        #[arg(long, requires = "email")]
        trial: bool,

        /// Email address for the trial activation.
        #[arg(long, value_name = "ADDR")]
        email: Option<String>,
    },
    /// Show the active license tier, seats, features, and remaining days.
    Status,
    /// Fetch a fresh license JWT from `api.fallow.cloud` (requires network).
    ///
    /// Uses the stored license JWT to authenticate first. If it is missing or
    /// too old to exchange, falls back to a full-access API key.
    Refresh {
        /// Fallow Cloud API key used if the stored license JWT cannot be
        /// refreshed. Overrides `$FALLOW_API_KEY`.
        ///
        /// Generate keys at `https://fallow.cloud/settings#api-keys`. Prefer
        /// `$FALLOW_API_KEY` on shared CI runners so the key does not appear in
        /// process lists (`ps`) or shell history.
        #[arg(long, value_name = "KEY")]
        api_key: Option<String>,
    },
    /// Remove the local license file.
    Deactivate,
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::LicenseCli;

    #[derive(Parser)]
    struct TestCli {
        #[command(subcommand)]
        command: LicenseCli,
    }

    #[test]
    fn activate_rejects_positional_jwt_with_from_file() {
        let err = TestCli::try_parse_from([
            "license",
            "activate",
            "token.jwt",
            "--from-file",
            "path.jwt",
        ])
        .err()
        .expect("conflicting JWT sources must fail parsing");
        assert_eq!(err.kind(), clap::error::ErrorKind::ArgumentConflict);

        let err_reversed = TestCli::try_parse_from([
            "license",
            "activate",
            "--from-file",
            "path.jwt",
            "token.jwt",
        ])
        .err()
        .expect("conflicting JWT sources must fail parsing in either order");
        assert_eq!(
            err_reversed.kind(),
            clap::error::ErrorKind::ArgumentConflict
        );
    }
}
