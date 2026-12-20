//! Rule lists on standalone analysis commands.

use clap::{Arg, ArgAction, ArgMatches, Args, Command, Error, FromArgMatches};
use fallow_types::finding_filter_set::Selection;
use fallow_types::rules::{RuleSet, RuleSurface, resolve_rule_names};

const HEADING: &str = "Rules";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RuleSelectionArgs<const SURFACE: u8 = 0>(pub Selection<RuleSet>);

impl<const ARCH: u8> RuleSelectionArgs<ARCH> {
    const SURFACE: RuleSurface = match ARCH {
        1 => RuleSurface::Architecture,
        2 => RuleSurface::Health,
        3 => RuleSurface::Security,
        4 => RuleSurface::Duplication,
        _ => RuleSurface::DeadCode,
    };
}

impl<const ARCH: u8> Args for RuleSelectionArgs<ARCH> {
    fn augment_args(mut command: Command) -> Command {
        for (flag, help) in [
            (
                "only-rules",
                "Report only these rules or groups (comma-separated, repeatable). An empty list reports nothing.",
            ),
            (
                "skip-rules",
                "Exclude these rules or groups (comma-separated, repeatable).",
            ),
        ] {
            let other = if flag == "only-rules" {
                "skip-rules"
            } else {
                "only-rules"
            };
            command = command.arg(
                Arg::new(flag)
                    .long(flag)
                    .value_name("LIST")
                    .action(ArgAction::Append)
                    .value_delimiter(',')
                    .conflicts_with(other)
                    .help(help)
                    .long_help(format!(
                        "{help} Use a report rule code or a group. Valid names: {}.{}",
                        Self::SURFACE
                            .names()
                            .map(|(name, _)| name)
                            .collect::<Vec<_>>()
                            .join(", "),
                        if Self::SURFACE==RuleSurface::Security {" Set rules.hardcoded-secret or rules.secret-to-network to warn or error to enable those opt-in rules. security.candidates controls evidence only."}else{""}
                    ))
                    .help_heading(HEADING),
            );
        }
        command
    }

    fn augment_args_for_update(command: Command) -> Command {
        Self::augment_args(command)
    }
}

impl<const ARCH: u8> FromArgMatches for RuleSelectionArgs<ARCH> {
    fn from_arg_matches(matches: &ArgMatches) -> Result<Self, Error> {
        let mut args = Self::default();
        args.update_from_arg_matches(matches)?;
        Ok(args)
    }

    fn update_from_arg_matches(&mut self, matches: &ArgMatches) -> Result<(), Error> {
        for flag in ["only-rules", "skip-rules"] {
            if let Some(values) = matches.get_many::<String>(flag) {
                let rules = if values.len() == 1
                    && matches
                        .get_one::<String>(flag)
                        .is_some_and(String::is_empty)
                {
                    RuleSet::empty()
                } else {
                    resolve_rule_names(values.map(String::as_str), Self::SURFACE).map_err(
                        |message| {
                            Error::raw(
                                clap::error::ErrorKind::InvalidValue,
                                format!("--{flag}: {message}"),
                            )
                        },
                    )?
                };
                self.0 = if flag == "only-rules" {
                    Selection::Only(rules)
                } else {
                    Selection::AllExcept(rules)
                };
                return Ok(());
            }
        }
        Ok(())
    }
}

pub fn analysis_error(flag: &str, value: &str, allowed: &[String]) -> Error {
    let rule_flag = if flag == "--only-analyses" {
        "--only-rules"
    } else {
        "--skip-rules"
    };
    let message = if let Some(command) = [
        ("dead-code", RuleSurface::DeadCode),
        ("architecture", RuleSurface::Architecture),
        ("health", RuleSurface::Health),
        ("security", RuleSurface::Security),
        ("duplication", RuleSurface::Duplication),
    ]
    .into_iter()
    .find_map(|(command, surface)| {
        surface
            .names()
            .any(|(name, _)| name == value)
            .then_some(command)
    }) {
        format!("'{value}' is a rule or group. Use fallow {command} {rule_flag} {value}.")
    } else {
        let nearest = allowed
            .iter()
            .min_by_key(|name| fallow_types::levenshtein::levenshtein(value, name));
        format!(
            "Unknown analysis '{value}' for {flag}. Did you mean '{}'?",
            nearest.map_or("dead-code", String::as_str)
        )
    };
    Error::raw(clap::error::ErrorKind::InvalidValue, message)
}

#[test]
fn rule_options_only_accept_lists() {
    use crate::Cli;
    use clap::{CommandFactory, Parser};

    let cli = Cli::command();
    for (command, surface) in [
        ("dead-code", RuleSurface::DeadCode),
        ("architecture", RuleSurface::Architecture),
        ("health", RuleSurface::Health),
        ("security", RuleSurface::Security),
        ("duplication", RuleSurface::Duplication),
    ] {
        let options = cli
            .find_subcommand(command)
            .unwrap()
            .get_arguments()
            .filter(|arg| arg.get_help_heading() == Some(HEADING))
            .filter_map(Arg::get_long)
            .collect::<Vec<_>>();
        assert_eq!(options, ["only-rules", "skip-rules"]);
        let names = surface
            .names()
            .map(|(name, _)| name)
            .collect::<Vec<_>>()
            .join(",");
        for flag in ["--only-rules", "--skip-rules"] {
            Cli::try_parse_from(["fallow", command, flag, &names]).unwrap();
        }
    }
}
