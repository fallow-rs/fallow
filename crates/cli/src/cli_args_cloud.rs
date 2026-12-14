//! Arguments of the Fallow Cloud account commands: `fallow cloud` and
//! `fallow license`.

use std::path::PathBuf;

#[derive(clap::Subcommand)]
pub enum CloudCli {
    /// Log in with the device flow and save a read-only API key, or write a
    /// key of another type to a file.
    Login {
        /// Label for this machine shown in the Fallow Cloud dashboard. Defaults
        /// to the host name.
        #[arg(long, value_name = "NAME")]
        machine_name: Option<String>,

        /// Type of the API key. `read` is stored for the CLI. `live`, `ingest`
        /// and `server_ingest` need `--key-out`.
        #[arg(long, value_name = "TYPE", default_value = "read")]
        key_type: KeyType,

        /// Name of the key in the Fallow Cloud key list, 1 to 64 characters.
        /// Fallow Cloud adds `(fallow cloud login, <type>)` to the name.
        #[arg(long, value_name = "NAME")]
        key_name: Option<String>,

        /// Write the key to this new file (mode 0600 on Unix), instead of the
        /// credential store. Refuses a path that exists. The CLI creates the
        /// file before it contacts Fallow Cloud.
        #[arg(long, value_name = "PATH")]
        key_out: Option<PathBuf>,

        /// Fallow Cloud API base URL. Defaults to `$FALLOW_API_URL`, or
        /// `https://api.fallow.cloud`.
        #[arg(long, value_name = "URL")]
        api_url: Option<String>,
    },
    /// Remove the stored API key from the keychain and credentials file.
    Logout {
        /// Fallow Cloud API base URL for the key to remove. Defaults to
        /// `$FALLOW_API_URL`, or `https://api.fallow.cloud`.
        #[arg(long, value_name = "URL")]
        api_url: Option<String>,
    },
}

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
        #[arg(long, value_name = "PATH")]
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

/// The type of the API key that `fallow cloud login` asks for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum KeyType {
    /// A read-only key for `fallow inspect --cloud` and coding agents.
    #[default]
    Read,
    /// A full-access key for uploads (inventory, source maps, deployments).
    Live,
    /// A publishable key for the browser beacon.
    Ingest,
    /// A secret key for a server beacon.
    #[value(name = "server_ingest")]
    ServerIngest,
}
