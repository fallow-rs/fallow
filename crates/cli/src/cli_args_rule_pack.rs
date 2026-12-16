//! Arguments of `fallow config rule-pack`.

use super::*;

#[derive(Subcommand)]
pub enum RulePackCli {
    /// Create a new rule pack file and add it to the config file.
    Init {
        /// Rule pack name. Defaults to the template name, or "team-policy".
        name: Option<String>,

        /// Starter template: starter, ai-safe-repo, side-effect-free-domain, clean-architecture, or next-app-router.
        #[arg(long, default_value = "starter")]
        template: String,

        /// Directory for the rule pack file, relative to the project root.
        #[arg(long, default_value = "rule-packs")]
        dir: String,

        /// Write the rule pack file without modifying the config file.
        #[arg(long)]
        no_config: bool,
    },

    /// List configured rule packs and their rules.
    List,

    /// Run a rule pack (or all configured packs) against this project and print matches.
    Test {
        /// Path to a single rule pack file to test. Defaults to all configured packs.
        pack: Option<PathBuf>,
    },

    /// Print the JSON Schema for rule pack files.
    Schema,
}
