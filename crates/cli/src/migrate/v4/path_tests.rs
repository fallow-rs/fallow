//! Each host checks its side of the migration against its own parser.
use super::{paths::ROWS, support::HAS_V4_COMMAND_PATHS};
use crate::cli_args::Cli;
use clap::{Command, CommandFactory as _};

#[test]
fn shared_command_paths_exist_in_the_host_parser() {
    let mut root = Cli::command();
    root.build();
    for row in ROWS {
        let path = if HAS_V4_COMMAND_PATHS {
            row.new
        } else {
            row.old
        };
        let command = walk(&root, path);
        for &(old, new) in row.children {
            let child = if HAS_V4_COMMAND_PATHS { new } else { old };
            assert!(
                command.find_subcommand(child).is_some(),
                "unknown child: {path} {child}"
            );
        }
    }
}

fn walk<'a>(mut command: &'a Command, path: &str) -> &'a Command {
    let mut words = path.split_ascii_whitespace();
    while let Some(word) = words.next() {
        if let Some(flag) = word.strip_prefix("--") {
            let option = command
                .get_arguments()
                .find(|arg| arg.get_long() == Some(flag))
                .unwrap_or_else(|| panic!("unknown option {word} in {path}"));
            if option.get_action().takes_values() {
                let value = words
                    .next()
                    .unwrap_or_else(|| panic!("missing value for {word} in {path}"));
                let values = option.get_possible_values();
                assert!(
                    values.is_empty() || values.iter().any(|v| v.get_name() == value),
                    "unknown value {value} in {path}"
                );
            }
        } else {
            command = command
                .find_subcommand(word)
                .unwrap_or_else(|| panic!("unknown command {word} in {path}"));
        }
    }
    command
}
