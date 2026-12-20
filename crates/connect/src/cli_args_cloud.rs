//! Fallow Cloud account commands.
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
