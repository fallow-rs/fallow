//! Issue-type flags for `fallow dead-code`.

use clap::{Arg, ArgAction, ArgMatches, Args, Command, Error, FromArgMatches};
use fallow_types::rules::{SELECTORS, SelectorDescriptor, SelectorSet, SelectorSurface};

pub const HEADING: &str = "Issue types";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RuleSelectionArgs {
    pub only: SelectorSet,
}

fn dead_code_selectors() -> impl Iterator<Item = &'static SelectorDescriptor> {
    SELECTORS.iter().filter(|row| {
        row.surface == SelectorSurface::Registered && row.selector.architecture_flag().is_none()
    })
}

impl Args for RuleSelectionArgs {
    fn augment_args(mut command: Command) -> Command {
        for row in dead_code_selectors() {
            // Clap derive strips the final period from a short doc comment.
            command = command.arg(
                Arg::new(row.id)
                    .long(row.flag)
                    .action(ArgAction::SetTrue)
                    .value_parser(clap::value_parser!(bool))
                    .help(row.help.trim_end_matches('.'))
                    .help_heading(HEADING),
            );
        }
        command
    }

    fn augment_args_for_update(command: Command) -> Command {
        Self::augment_args(command)
    }
}

impl FromArgMatches for RuleSelectionArgs {
    fn from_arg_matches(matches: &ArgMatches) -> Result<Self, Error> {
        let mut args = Self::default();
        args.update_from_arg_matches(matches)?;
        Ok(args)
    }

    fn update_from_arg_matches(&mut self, matches: &ArgMatches) -> Result<(), Error> {
        for row in dead_code_selectors() {
            self.only.insert_if(row.selector, matches.get_flag(row.id));
        }
        Ok(())
    }
}

#[test]
fn dead_code_selectors_match_the_host_matrix() {
    use clap::CommandFactory;
    use fallow_types::rules::RULES;
    use rustc_hash::FxHashSet;

    let declared: FxHashSet<_> = RULES
        .iter()
        .filter_map(|row| row.hosts.cli.binding())
        .map(str::to_owned)
        .collect();
    let command = crate::Cli::command();
    let mut flags: FxHashSet<_> = command
        .find_subcommand("dead-code")
        .unwrap()
        .get_arguments()
        .filter(|arg| arg.get_help_heading() == Some(HEADING))
        .map(|arg| format!("--{}", arg.get_long().unwrap()))
        .collect();
    // This switch adds a second analysis. It does not filter dead code.
    assert!(flags.remove("--include-dupes"));
    assert_eq!(flags, declared);
}
