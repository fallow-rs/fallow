//! The Vitest commands of a script that enable type tests with a flag.

use crate::scripts::{parse_script, split_shell_operators, split_unquoted_tokens};

/// A Vitest command of a script that enables the type tests with a flag.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct TypecheckCommand {
    /// The `--config` argument. Empty when the command uses the config that
    /// Vitest finds in the directory that it runs in.
    pub config_args: Vec<String>,
    /// The `--typecheck.include` globs, which replace the include of the
    /// config. Empty when the command sets none.
    pub include: Vec<String>,
}

/// Each Vitest command in `script` that enables the type tests with a flag.
#[must_use]
pub(super) fn vitest_typecheck_commands(script: &str) -> Vec<TypecheckCommand> {
    let mut commands = Vec::new();
    for segment in split_shell_operators(script) {
        let Some(include) = typecheck_include(&split_unquoted_tokens(segment)) else {
            continue;
        };
        commands.extend(
            parse_script(segment)
                .into_iter()
                .filter(|command| command.file_args_command == "vitest")
                .map(|command| TypecheckCommand {
                    config_args: command.config_args,
                    include: include.clone(),
                }),
        );
    }
    commands
}

/// The `--typecheck.include` globs of one command when its arguments enable
/// the type tests of Vitest, else `None`.
///
/// `--typecheck` and `--typecheck.enabled` take an optional `true` or
/// `false` value, and the last value wins. Vitest also enables the type
/// tests for each boolean `--typecheck.only`, also for `false`, unless an
/// `enabled` option disables them. A `--` after the Vitest binary ends the
/// options.
fn typecheck_include(tokens: &[&str]) -> Option<Vec<String>> {
    let start = tokens
        .iter()
        .position(|token| matches!(unquote(token).rsplit('/').next(), Some("vitest" | "vp")))
        .unwrap_or(0);
    let mut enabled = None;
    let mut only = false;
    let mut include = Vec::new();
    let mut arguments = tokens[start..]
        .iter()
        .map(|token| unquote(token))
        .peekable();
    while let Some(argument) = arguments.next() {
        if argument == "--" {
            break;
        }
        let Some(rest) = argument.strip_prefix("--typecheck") else {
            continue;
        };
        if rest == ".include" {
            include.extend(
                arguments
                    .next_if(|next| !next.starts_with('-'))
                    .map(str::to_string),
            );
            continue;
        }
        if let Some(glob) = rest.strip_prefix(".include=") {
            include.push(glob.to_string());
            continue;
        }
        let (key, value) = match rest.split_once('=') {
            Some((key, value)) => (key, Some(value)),
            None => (
                rest,
                arguments.next_if(|next| matches!(*next, "true" | "false")),
            ),
        };
        match key {
            "" | ".enabled" => enabled = Some(value != Some("false")),
            ".only" => only = true,
            _ => {}
        }
    }
    enabled.unwrap_or(only).then_some(include)
}

/// A shell word without the quotes around it.
fn unquote(token: &str) -> &str {
    ['"', '\'']
        .iter()
        .find_map(|quote| {
            token
                .strip_prefix(*quote)
                .and_then(|inner| inner.strip_suffix(*quote))
        })
        .unwrap_or(token)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flag_forms_select_the_vitest_command() {
        for script in [
            "vitest --typecheck",
            "vitest run --typecheck=true",
            "vitest --typecheck.enabled",
            "vitest --typecheck.only=false",
            "tsc -b && vitest run --typecheck",
            "vp test --typecheck",
            "vitest run \"--typecheck\"",
            "vitest --typecheck true",
            "vitest --typecheck=false --typecheck",
            "pnpm exec -- vitest --typecheck",
        ] {
            assert_eq!(
                vitest_typecheck_commands(script),
                vec![TypecheckCommand {
                    config_args: Vec::new(),
                    include: Vec::new(),
                }],
                "{script}"
            );
        }
    }

    #[test]
    fn other_commands_and_disabled_flags_select_nothing() {
        for script in [
            "vitest run",
            "vitest --typecheck=false",
            "vitest --typecheck.enabled=false",
            "vitest --typecheck.checker=vue-tsc",
            "tsc --noEmit --typecheck && vitest run",
            "vitest run --typecheck false",
            "vitest --typecheck.enabled=false --typecheck.only=false",
            "vitest run -- --typecheck",
        ] {
            assert!(vitest_typecheck_commands(script).is_empty(), "{script}");
        }
    }

    #[test]
    fn config_argument_names_the_config() {
        assert_eq!(
            vitest_typecheck_commands(
                "vitest --typecheck --config vitest.types.ts --typecheck.include=a/** --typecheck.include b/**"
            ),
            vec![TypecheckCommand {
                config_args: vec!["vitest.types.ts".to_string()],
                include: vec!["a/**".to_string(), "b/**".to_string()],
            }]
        );
    }
}
