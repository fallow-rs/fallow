//! Dispatch of `fallow rule-pack`: maps the subcommand flags to the rule-pack
//! runner.

use super::*;

pub(super) fn dispatch_rule_pack_command(
    dispatch: &DispatchContext<'_>,
    subcommand: RulePackCli,
) -> ExitCode {
    let testing = matches!(subcommand, RulePackCli::Test { .. });
    let ctx = rule_pack::RulePackContext {
        root: dispatch.root,
        config_path: &dispatch.cli.config,
        output: dispatch.output,
        json_style: dispatch.json_style,
        threads: Some(dispatch.threads),
        resolve: Some(&|| {
            let run = dispatch.resolve_run()?;
            if testing {
                crate::cli_startup::warn_production_env(
                    dispatch.run_inputs,
                    &run,
                    dispatch.quiet,
                    "rule-pack test",
                );
            }
            Ok(run)
        }),
    };
    rule_pack::run(&map_rule_pack_subcommand(subcommand), &ctx)
}

fn map_rule_pack_subcommand(subcommand: RulePackCli) -> rule_pack::RulePackSubcommand {
    match subcommand {
        RulePackCli::Init {
            name,
            template,
            dir,
            no_config,
        } => rule_pack::RulePackSubcommand::Init(rule_pack::InitArgs {
            name,
            template,
            dir,
            no_config,
        }),
        RulePackCli::List => rule_pack::RulePackSubcommand::List,
        RulePackCli::Test { pack } => {
            rule_pack::RulePackSubcommand::Test(rule_pack::TestArgs { pack })
        }
        RulePackCli::Schema => rule_pack::RulePackSubcommand::Schema,
    }
}
