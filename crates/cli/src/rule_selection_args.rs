//! Rule lists on the two standalone analysis commands.

use clap::{Arg, ArgAction, ArgMatches, Args, Command, Error, FromArgMatches};
use fallow_types::finding_filter_set::Selection;
use fallow_types::rules::{
    LEGACY_SELECTORS, RuleSet, RuleSurface, SelectorSurface, resolve_rule_names,
};

const HEADING: &str = "Rules";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RuleSelectionArgs<const ARCHITECTURE: bool = false>(pub Selection<RuleSet>);

fn legacy_flags(surface: RuleSurface) -> impl Iterator<Item = (&'static str, &'static str)> {
    let mut seen = Vec::new();
    LEGACY_SELECTORS.iter().filter_map(move |row| {
        if row.surface != SelectorSurface::Registered {
            return None;
        }
        let name = match (surface, row.selector.architecture_flag()) {
            (RuleSurface::DeadCode, None) => row.flag,
            (RuleSurface::Architecture, Some(flag)) => flag.trim_start_matches("--"),
            _ => return None,
        };
        if seen.contains(&name) {
            return None;
        }
        seen.push(name);
        Some((name, row.help))
    })
}

impl<const ARCH: bool> RuleSelectionArgs<ARCH> {
    const SURFACE: RuleSurface = if ARCH {
        RuleSurface::Architecture
    } else {
        RuleSurface::DeadCode
    };
}

impl<const ARCH: bool> Args for RuleSelectionArgs<ARCH> {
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
                        "{help} Use a report rule code or a group. Valid names: {}.",
                        Self::SURFACE
                            .names()
                            .map(|(name, _)| name)
                            .collect::<Vec<_>>()
                            .join(", ")
                    ))
                    .help_heading(HEADING),
            );
        }
        for (name, help) in legacy_flags(Self::SURFACE) {
            command = command.arg(
                Arg::new(name)
                    .long(name)
                    .action(ArgAction::SetTrue)
                    .conflicts_with_all(["only-rules", "skip-rules"])
                    .help(help.trim_end_matches('.'))
                    .help_heading(HEADING),
            );
        }
        command
    }

    fn augment_args_for_update(command: Command) -> Command {
        Self::augment_args(command)
    }
}

impl<const ARCH: bool> FromArgMatches for RuleSelectionArgs<ARCH> {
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
        let names = legacy_flags(Self::SURFACE)
            .filter(|(name, _)| matches.get_flag(name))
            .filter_map(|(name, _)| fallow_types::rules::legacy_rule_name(&format!("--{name}")));
        let rules = resolve_rule_names(names, Self::SURFACE)
            .map_err(|message| Error::raw(clap::error::ErrorKind::InvalidValue, message))?;
        if !rules.is_empty() {
            self.0 = Selection::Only(rules);
        }
        Ok(())
    }
}

pub fn analysis_error(flag: &str, value: &str, allowed: &[String]) -> Error {
    let rule_flag = if matches!(flag, "--only-analyses" | "--only") {
        "--only-rules"
    } else {
        "--skip-rules"
    };
    let message = if let Some(command) = [
        ("dead-code", RuleSurface::DeadCode),
        ("architecture", RuleSurface::Architecture),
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
