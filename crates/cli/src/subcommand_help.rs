//! Filter inherited global options out of subcommand `--help` output.
//!
//! clap propagates every `global = true` option to every subcommand, even when
//! [`crate::global_option_support::GLOBAL_OPTION_SUPPORT`] rejects or ignores
//! that option for the subcommand. Rendering subcommand help through a
//! filtered clap tree keeps `--help`, `-h`, `help <command>`, and missing
//! subcommand help aligned with runtime validation and the published
//! capability manifest.

use std::ffi::OsStr;

use clap::{CommandFactory, ValueEnum};

use crate::Cli;
use crate::global_option_support::{Support, option_support};

/// A resolved subcommand help invocation from raw CLI arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubcommandHelpRequest {
    /// Canonical subcommand path separated by spaces, for example `"flags"` or
    /// `"coverage analyze"`.
    pub command_path: String,
    /// Canonical subcommand names in nesting order.
    pub tokens: Vec<String>,
    /// True for `-h`, false for `--help` and `help <command>`.
    pub short: bool,
}

fn filtered_root(command_path: &str) -> clap::Command {
    <Cli as CommandFactory>::command().mut_args(|arg| {
        if !arg.is_global_set() {
            return arg;
        }
        let Some(long) = arg.get_long() else {
            return arg;
        };
        let Some(row) = option_support(&format!("--{long}")) else {
            return arg;
        };
        match row.support_for(command_path) {
            Support::Rejected { .. } | Support::Ignored { .. } => arg.hide(true),
            Support::SupportedWithFormats { formats, .. } => {
                let list = formats
                    .iter()
                    .filter_map(|format| format.to_possible_value().map(|v| v.get_name().to_owned()))
                    .collect::<Vec<_>>()
                    .join(", ");
                if row.option == "--output-file" {
                    let help = format!(
                        "Write the report to a file instead of stdout, without ANSI colors (supported formats: {list}). Progress and confirmation messages stay on stderr. The path must resolve inside the project root, its Git work tree, the CI workspace, or a temp directory."
                    );
                    arg.help(help).long_help(None)
                } else {
                    arg
                }
            }
            Support::Supported => {
                if row.option == "--ci"
                    && option_support("--fail-on-findings").is_some_and(|findings| {
                        matches!(findings.support_for(command_path), Support::Rejected { .. })
                    })
                {
                    arg.help("CI mode: equivalent to `--format sarif --quiet`.")
                        .long_help(None)
                } else {
                    arg
                }
            }
        }
    })
}

/// Resolve a subcommand help invocation (`<cmd> --help`, `<cmd> -h`,
/// `help <cmd>`, or `<parent> help <child>`). Returns `None` for root help.
#[must_use]
pub fn subcommand_help_request<I, S>(args: I) -> Option<SubcommandHelpRequest>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let args = collect_args(args);
    let root = <Cli as CommandFactory>::command();
    let walked = walk_subcommands(&root, &args);
    let short = walked.help_short?;
    if walked.tokens.is_empty() {
        return None;
    }
    Some(SubcommandHelpRequest {
        command_path: walked.tokens.join(" "),
        tokens: walked.tokens,
        short,
    })
}

/// Build the filtered clap `DisplayHelp` error for `request`.
#[must_use]
pub fn filtered_help_error(request: &SubcommandHelpRequest) -> Option<clap::Error> {
    let mut root = filtered_root(&request.command_path);
    let help_flag = if request.short { "-h" } else { "--help" };
    let argv: Vec<&str> = std::iter::once("fallow")
        .chain(request.tokens.iter().map(String::as_str))
        .chain(std::iter::once(help_flag))
        .collect();
    root.try_get_matches_from_mut(argv).err()
}

/// Render the filtered help text for `request`.
#[cfg(test)]
#[must_use]
pub fn render_subcommand_help(request: &SubcommandHelpRequest) -> String {
    filtered_help_error(request).map_or_else(String::new, |err| err.to_string())
}

/// Whether the arguments name a command below a top-level command, for example
/// `config cache`.
#[must_use]
pub fn names_nested_command<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    walk_subcommands(&<Cli as CommandFactory>::command(), &collect_args(args))
        .tokens
        .len()
        > 1
}

/// Build a filtered `DisplayHelpOnMissingArgumentOrSubcommand` error for a
/// subcommand invocation that omitted a required nested subcommand (for
/// example `fallow coverage`).
#[must_use]
pub fn filtered_missing_subcommand_error<I, S>(args: I) -> Option<clap::Error>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let args = collect_args(args);
    let root = <Cli as CommandFactory>::command();
    let walked = walk_subcommands(&root, &args);
    if walked.tokens.is_empty() || walked.help_short.is_some() {
        return None;
    }
    let command_path = walked.tokens.join(" ");
    let mut filtered = filtered_root(&command_path);
    let argv: Vec<&str> = std::iter::once("fallow")
        .chain(walked.tokens.iter().map(String::as_str))
        .collect();
    let err = filtered.try_get_matches_from_mut(argv).err()?;
    (err.kind() == clap::error::ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand).then_some(err)
}

fn collect_args<I, S>(args: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    args.into_iter()
        .map(|arg| arg.as_ref().to_string_lossy().into_owned())
        .collect()
}

struct WalkedSubcommands {
    tokens: Vec<String>,
    help_short: Option<bool>,
}

fn walk_subcommands(root: &clap::Command, args: &[String]) -> WalkedSubcommands {
    let mut current = root;
    let mut tokens = Vec::new();
    let mut help_short = None;
    let mut in_help_subcommand = false;
    let mut skip_next = false;

    for (index, arg) in args.iter().enumerate() {
        if skip_next {
            skip_next = false;
            continue;
        }
        if arg == "--" {
            break;
        }
        if in_help_subcommand {
            if arg.starts_with('-') {
                break;
            }
            let Some(sub) = find_subcommand_by_name_or_alias(current, arg) else {
                break;
            };
            tokens.push(sub.get_name().to_owned());
            current = sub;
            continue;
        }
        if let Some(short) = help_flag_kind(root, current, arg) {
            help_short = Some(short);
            break;
        }
        if arg.starts_with('-') {
            let next_arg = args.get(index + 1).map(String::as_str);
            skip_next = option_consumes_next(root, current, arg, next_arg);
            continue;
        }
        if arg == "help" && current.has_subcommands() {
            in_help_subcommand = true;
            help_short = Some(false);
            continue;
        }
        if let Some(sub) = find_subcommand_by_name_or_alias(current, arg) {
            tokens.push(sub.get_name().to_owned());
            current = sub;
        }
    }

    WalkedSubcommands { tokens, help_short }
}

fn find_subcommand_by_name_or_alias<'a>(
    cmd: &'a clap::Command,
    token: &str,
) -> Option<&'a clap::Command> {
    cmd.get_subcommands()
        .find(|sub| sub.get_name() == token || sub.get_all_aliases().any(|alias| alias == token))
}

/// Return `Some(false)` for `--help` and `Some(true)` for `-h` (including
/// combined short flag clusters such as `-qh` where `-h` precedes any
/// value-taking short option).
fn help_flag_kind(root: &clap::Command, current: &clap::Command, arg: &str) -> Option<bool> {
    if arg == "--help" {
        return Some(false);
    }
    if arg == "-h" {
        return Some(true);
    }
    let cluster = arg
        .strip_prefix('-')
        .filter(|rest| !rest.starts_with('-'))?;
    for ch in cluster.chars() {
        if ch == 'h' {
            return Some(true);
        }
        if short_option_takes_value(root, current, ch) {
            return None;
        }
    }
    None
}

fn option_consumes_next(
    root: &clap::Command,
    current: &clap::Command,
    arg: &str,
    next_arg: Option<&str>,
) -> bool {
    if arg.contains('=') {
        return false;
    }
    let def = if let Some(long) = arg.strip_prefix("--") {
        find_option_by_long(root, current, long)
    } else if let Some(cluster) = arg.strip_prefix('-') {
        trailing_value_short_option(root, current, cluster)
    } else {
        None
    };
    let Some(def) = def else {
        return false;
    };
    if !def.get_action().takes_values() || def.is_require_equals_set() {
        return false;
    }
    let next_is_flag = next_arg.is_some_and(|next| next.starts_with('-'));
    if next_is_flag && !def.is_allow_hyphen_values_set() {
        let min_values = def.get_num_args().map_or(1, |range| range.min_values());
        if min_values == 0 || matches!(next_arg, Some("--help" | "-h")) {
            return false;
        }
    }
    true
}

fn trailing_value_short_option<'a>(
    root: &'a clap::Command,
    current: &'a clap::Command,
    cluster: &str,
) -> Option<&'a clap::Arg> {
    let mut chars = cluster.chars().peekable();
    while let Some(ch) = chars.next() {
        if let Some(found) = find_option_by_short(root, current, ch)
            && found.get_action().takes_values()
        {
            return chars.peek().is_none().then_some(found);
        }
    }
    None
}

fn find_option_by_long<'a>(
    root: &'a clap::Command,
    current: &'a clap::Command,
    long: &str,
) -> Option<&'a clap::Arg> {
    let matches_long = |arg: &clap::Arg| {
        arg.get_long() == Some(long)
            || arg
                .get_all_aliases()
                .is_some_and(|aliases| aliases.contains(&long))
    };
    current
        .get_arguments()
        .find(|arg| !arg.is_positional() && matches_long(arg))
        .or_else(|| {
            root.get_arguments()
                .find(|arg| arg.is_global_set() && matches_long(arg))
        })
}

fn find_option_by_short<'a>(
    root: &'a clap::Command,
    current: &'a clap::Command,
    short: char,
) -> Option<&'a clap::Arg> {
    let matches_short = |arg: &clap::Arg| {
        arg.get_short() == Some(short)
            || arg
                .get_all_short_aliases()
                .is_some_and(|aliases| aliases.contains(&short))
    };
    current
        .get_arguments()
        .find(|arg| !arg.is_positional() && matches_short(arg))
        .or_else(|| {
            root.get_arguments()
                .find(|arg| arg.is_global_set() && matches_short(arg))
        })
}

fn short_option_takes_value(root: &clap::Command, current: &clap::Command, short: char) -> bool {
    find_option_by_short(root, current, short)
        .is_some_and(|arg| arg.get_action().takes_values() && !arg.is_require_equals_set())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::global_option_support::GLOBAL_OPTION_SUPPORT;

    fn help_lists_long_flag(help: &str, long: &str) -> bool {
        let flag = format!("--{long}");
        help.split(|c: char| c.is_whitespace() || c == ',' || c == '[' || c == ']')
            .any(|token| token == flag)
    }

    #[test]
    fn resolves_subcommand_help_forms_and_aliases() {
        assert_eq!(subcommand_help_request(["--help"]), None);
        assert_eq!(subcommand_help_request(["-h"]), None);
        assert_eq!(subcommand_help_request(["help"]), None);
        assert_eq!(subcommand_help_request(["--help", "flags"]), None);

        assert_eq!(
            subcommand_help_request(["flags", "--help"]),
            Some(SubcommandHelpRequest {
                command_path: "flags".to_owned(),
                tokens: vec!["flags".to_owned()],
                short: false,
            })
        );
        assert_eq!(
            subcommand_help_request(["flags", "-h"]),
            Some(SubcommandHelpRequest {
                command_path: "flags".to_owned(),
                tokens: vec!["flags".to_owned()],
                short: true,
            })
        );
        assert_eq!(
            subcommand_help_request(["flags", "-qh"]),
            Some(SubcommandHelpRequest {
                command_path: "flags".to_owned(),
                tokens: vec!["flags".to_owned()],
                short: true,
            })
        );
        assert_eq!(
            subcommand_help_request(["help", "flags"]),
            Some(SubcommandHelpRequest {
                command_path: "flags".to_owned(),
                tokens: vec!["flags".to_owned()],
                short: false,
            })
        );
        for removed in ["check", "review"] {
            assert_eq!(subcommand_help_request([removed, "--help"]), None);
        }
        assert_eq!(
            subcommand_help_request(["--config", "flags", "project", "info", "--help"]),
            Some(SubcommandHelpRequest {
                command_path: "project info".to_owned(),
                tokens: vec!["project".to_owned(), "info".to_owned()],
                short: false,
            })
        );
        assert_eq!(
            subcommand_help_request(["flags", "--flag-state", "coverage", "--help"]),
            Some(SubcommandHelpRequest {
                command_path: "flags".to_owned(),
                tokens: vec!["flags".to_owned()],
                short: false,
            })
        );
        assert_eq!(
            subcommand_help_request(["config", "rule-pack", "help", "list"]),
            Some(SubcommandHelpRequest {
                command_path: "config rule-pack list".to_owned(),
                tokens: vec![
                    "config".to_owned(),
                    "rule-pack".to_owned(),
                    "list".to_owned()
                ],
                short: false,
            })
        );
        assert_eq!(
            subcommand_help_request(["help", "config", "rule-pack", "list"]),
            Some(SubcommandHelpRequest {
                command_path: "config rule-pack list".to_owned(),
                tokens: vec![
                    "config".to_owned(),
                    "rule-pack".to_owned(),
                    "list".to_owned()
                ],
                short: false,
            })
        );
    }

    #[test]
    fn resolves_help_after_optional_and_value_flags() {
        assert_eq!(
            subcommand_help_request(["flags", "-o", "h", "--help"]),
            Some(SubcommandHelpRequest {
                command_path: "flags".to_owned(),
                tokens: vec!["flags".to_owned()],
                short: false,
            })
        );
        assert_eq!(subcommand_help_request(["-oh", "flags"]), None);
        assert_eq!(
            subcommand_help_request(["flags", "--save-regression-baseline", "--help"]),
            Some(SubcommandHelpRequest {
                command_path: "flags".to_owned(),
                tokens: vec!["flags".to_owned()],
                short: false,
            })
        );
        assert_eq!(
            subcommand_help_request(["flags", "--save-regression-baseline", "-h"]),
            Some(SubcommandHelpRequest {
                command_path: "flags".to_owned(),
                tokens: vec!["flags".to_owned()],
                short: true,
            })
        );
        assert_eq!(
            subcommand_help_request(["audit", "--fail-on-weakening", "--help"]),
            Some(SubcommandHelpRequest {
                command_path: "audit".to_owned(),
                tokens: vec!["audit".to_owned()],
                short: false,
            })
        );
        assert_eq!(
            subcommand_help_request([
                "flags",
                "--retirement",
                "--flag-state",
                "similar-code",
                "--help"
            ]),
            Some(SubcommandHelpRequest {
                command_path: "flags".to_owned(),
                tokens: vec!["flags".to_owned()],
                short: false,
            })
        );
        assert_eq!(
            subcommand_help_request(["similar-code", "help", "status"]),
            Some(SubcommandHelpRequest {
                command_path: "similar-code status".to_owned(),
                tokens: vec!["similar-code".to_owned(), "status".to_owned()],
                short: false,
            })
        );
        assert_eq!(
            subcommand_help_request(["similar-code", "status", "-qh"]),
            Some(SubcommandHelpRequest {
                command_path: "similar-code status".to_owned(),
                tokens: vec!["similar-code".to_owned(), "status".to_owned()],
                short: true,
            })
        );
    }

    #[test]
    fn every_subcommand_help_hides_rejected_and_ignored_global_options() {
        fn collect_paths(cmd: &clap::Command, prefix: &[String], out: &mut Vec<Vec<String>>) {
            for sub in cmd.get_subcommands() {
                let name = sub.get_name();
                if name == "help" {
                    continue;
                }
                let mut path = prefix.to_vec();
                path.push(name.to_owned());
                let joined = path.join(" ");
                // Commands with hand-written curated help surfaces have their
                // own contract tests.
                if !matches!(
                    joined.as_str(),
                    "doctor" | "similar-code" | "security survivors" | "security blind-spots"
                ) && !joined.starts_with("similar-code ")
                {
                    out.push(path.clone());
                }
                collect_paths(sub, &path, out);
            }
        }

        let root = <Cli as CommandFactory>::command();
        let mut paths = Vec::new();
        collect_paths(&root, &[], &mut paths);
        assert!(!paths.is_empty(), "expected subcommands");

        for tokens in paths {
            let command_path = tokens.join(" ");
            for short in [false, true] {
                let request = SubcommandHelpRequest {
                    command_path: command_path.clone(),
                    tokens: tokens.clone(),
                    short,
                };
                let help = render_subcommand_help(&request);
                assert!(
                    !help.is_empty(),
                    "help for `{command_path}` (short={short}) should render"
                );
                for row in GLOBAL_OPTION_SUPPORT {
                    let long = row.option.trim_start_matches("--");
                    if matches!(
                        row.support_for(&command_path),
                        Support::Rejected { .. } | Support::Ignored { .. }
                    ) {
                        assert!(
                            !help_lists_long_flag(&help, long),
                            "`fallow {command_path}` (short={short}) help must hide unsupported --{long}:\n{help}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn supported_with_formats_output_file_stays_visible_in_help() {
        let mut supported = vec![
            vec!["flags"],
            vec!["config", "rule-pack", "list"],
            vec!["setup", "agent", "status"],
            vec!["fix"],
        ];
        if Cli::command().find_subcommand("coverage").is_some() {
            supported.push(vec!["coverage", "analyze"]);
        }
        for tokens in supported {
            let owned: Vec<String> = tokens.iter().map(|s| (*s).to_owned()).collect();
            let request = SubcommandHelpRequest {
                command_path: owned.join(" "),
                tokens: owned,
                short: false,
            };
            let help = render_subcommand_help(&request);
            assert!(
                help_lists_long_flag(&help, "output-file"),
                "`fallow {} --help` must keep --output-file visible:\n{help}",
                request.command_path
            );
        }

        for rejected in [
            vec!["project", "info"],
            vec!["init"],
            vec!["viz"],
            vec!["project", "suppressions"],
        ] {
            let owned: Vec<String> = rejected.iter().map(|s| (*s).to_owned()).collect();
            let request = SubcommandHelpRequest {
                command_path: owned.join(" "),
                tokens: owned,
                short: false,
            };
            let help = render_subcommand_help(&request);
            assert!(
                !help_lists_long_flag(&help, "output-file"),
                "`fallow {} --help` must hide rejected --output-file:\n{help}",
                request.command_path
            );
        }
    }

    #[test]
    fn missing_subcommand_help_also_hides_rejected_globals() {
        if Cli::command().find_subcommand("coverage").is_none() {
            return;
        }
        let err = filtered_missing_subcommand_error(["coverage"])
            .expect("missing coverage subcommand produces filtered help");
        let text = err.to_string();
        assert!(
            !help_lists_long_flag(&text, "output-file"),
            "missing subcommand help for `coverage` must hide --output-file:\n{text}"
        );
        assert!(
            !help_lists_long_flag(&text, "ci"),
            "missing subcommand help for `coverage` must hide --ci:\n{text}"
        );
    }
}
