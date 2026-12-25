//! Clap flags of `fallow coverage setup` and their mapping to a subcommand.

use clap::Args;
use fallow_config::OutputFormat;

use crate::coverage::{CloudSetupArgs, CoverageSubcommand, SetupArgs};

/// Flags of `fallow coverage setup`.
#[derive(Args, Debug, Clone, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "clap needs one field per command line flag"
)]
pub struct CoverageSetupCli {
    /// Accept all prompts automatically.
    #[arg(short = 'y', long, help_heading = "Run")]
    pub yes: bool,

    /// Print instructions instead of prompting.
    #[arg(long, help_heading = "Run")]
    pub non_interactive: bool,

    /// Print setup instructions as JSON. Implies `--non-interactive`.
    #[arg(long, help_heading = "Output")]
    pub json: bool,

    /// Print a Fallow Cloud setup plan with beacon snippets and CI steps to upload the inventory, upload source maps, and register the deployed commit SHA. Writes no files.
    #[arg(long, conflicts_with_all = ["yes", "non_interactive"], help_heading = "Fallow Cloud")]
    pub cloud: bool,

    /// With `--cloud`, poll Fallow Cloud until all setup steps finish, exiting 0 when ready or 1 on timeout. Reads `$FALLOW_API_KEY` unless `--api-key` is set.
    #[arg(long, requires = "cloud", help_heading = "Fallow Cloud")]
    pub wait: bool,

    /// With `--wait`, maximum time to wait in seconds.
    #[arg(
        long,
        value_name = "SECS",
        default_value_t = 600,
        requires = "wait",
        help_heading = "Fallow Cloud"
    )]
    pub wait_timeout: u64,

    /// With `--cloud`, project identifier (`owner/repo`). Defaults to `$GITHUB_REPOSITORY`, then `$CI_PROJECT_PATH`, then the git remote.
    #[arg(
        long,
        value_name = "PROJECT_ID",
        requires = "cloud",
        help_heading = "Fallow Cloud"
    )]
    pub project_id: Option<String>,

    /// With `--cloud`, deployed commit SHA that `--wait` checks. Defaults to `git rev-parse HEAD`.
    #[arg(
        long,
        value_name = "SHA",
        requires = "cloud",
        help_heading = "Fallow Cloud"
    )]
    pub git_sha: Option<String>,

    /// With `--wait`, Fallow Cloud API key. Overrides `$FALLOW_API_KEY`.
    #[arg(
        long,
        value_name = "KEY",
        requires = "wait",
        help_heading = "Fallow Cloud"
    )]
    pub api_key: Option<String>,

    /// With `--cloud`, Fallow Cloud API base URL. Overrides `$FALLOW_API_URL` and the default Fallow Cloud URL.
    #[arg(
        long,
        value_name = "URL",
        requires = "cloud",
        help_heading = "Fallow Cloud"
    )]
    pub api_endpoint: Option<String>,
}

impl CoverageSetupCli {
    /// The local setup flow, or the Fallow Cloud plan with `--cloud`.
    ///
    /// `--json` and a selected JSON `output` print the same report.
    pub fn to_subcommand(&self, explain: bool, output: OutputFormat) -> CoverageSubcommand {
        let json = self.json || matches!(output, OutputFormat::Json);
        if !self.cloud {
            return CoverageSubcommand::Setup(fallow_types::flag_set!(SetupArgs {
                YES: self.yes,
                NON_INTERACTIVE: self.non_interactive || json,
                JSON: json,
                EXPLAIN: explain,
            }));
        }
        CoverageSubcommand::SetupCloud(CloudSetupArgs {
            json,
            explain,
            wait: self.wait,
            wait_timeout_secs: self.wait_timeout,
            project_id: self.project_id.clone(),
            git_sha: self.git_sha.clone(),
            api_key: self.api_key.clone(),
            api_endpoint: self.api_endpoint.clone(),
        })
    }
}
