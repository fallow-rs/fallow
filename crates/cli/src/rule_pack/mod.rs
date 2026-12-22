//! `fallow config rule-pack` subcommands: init, list, test, schema.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use fallow_config::OutputFormat;

mod init;
mod list;
mod templates;
mod test;

pub use test::benchmark_rule_pack_test_json;

pub struct RulePackContext<'a> {
    pub root: &'a Path,
    pub config_path: &'a Option<PathBuf>,
    pub output: OutputFormat,
    pub json_style: crate::json_style::JsonStyle,
    /// The worker threads of a benchmark hook.
    pub threads: Option<usize>,
    /// Resolves the run of the command line. `None` in a benchmark hook,
    /// which resolves the run of [`crate::cli_production::benchmark_run`].
    pub resolve: Option<crate::cli_production::ResolveRun<'a>>,
}

impl RulePackContext<'_> {
    /// The run of the command line, or the run of a benchmark hook.
    fn run(&self) -> Result<fallow_engine::resolved_run::ResolvedRun, ExitCode> {
        match self.resolve {
            Some(resolve) => resolve(),
            None => crate::cli_production::benchmark_run(
                self.root,
                fallow_config::CommandKind::RulePack,
                self.threads.unwrap_or(1),
            ),
        }
    }
}

pub struct InitArgs {
    pub name: Option<String>,
    pub template: String,
    pub dir: String,
    pub no_config: bool,
}

pub struct TestArgs {
    pub pack: Option<PathBuf>,
}

pub enum RulePackSubcommand {
    Init(InitArgs),
    List,
    Test(TestArgs),
    Schema,
}

pub fn run(subcommand: &RulePackSubcommand, ctx: &RulePackContext<'_>) -> ExitCode {
    match subcommand {
        RulePackSubcommand::Schema => crate::init::run_rule_pack_schema(ctx.json_style),
        RulePackSubcommand::Init(args) => init::run(args, ctx),
        RulePackSubcommand::List => list::run(ctx),
        RulePackSubcommand::Test(args) => test::run(args, ctx),
    }
}
