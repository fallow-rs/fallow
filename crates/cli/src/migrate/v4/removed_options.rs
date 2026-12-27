//! The edits and the steps for the options that v4 rejects. An option that v4
//! accepts on the same command stays, for example `fallow health --score`.

use super::super::{paths, support};
use super::{Change, Token, first_subcommand, first_word, options_part, takes_value};
use support::removed_options::{Change as New, RemovedOption, VALUES};

const SAVE_REGRESSION: &str = "--save-regression-baseline";
const SAVE_REGRESSION_NOTICE: &str = "V4 has no default file for `--save-regression-baseline`. The migrated command saves the counts in `fallow-regression.json`. Use `--regression-baseline fallow-regression.json` in each command with `--fail-on-regression`.";

/// V3 read the counts from the config, and the migration moves them to a file.
const FAIL_ON_REGRESSION: &str = "--fail-on-regression";
const REGRESSION_FILE: &str = "--regression-baseline fallow-regression.json";
const REGRESSION_NOTICE: &str = "V4 does not read regression counts from the config. The migrated command reads `fallow-regression.json` in the directory where it starts. If the file is in another directory, change the path.";

const WRAPPER_REGRESSION_NOTICE: &str = "V4 does not read regression counts from the config. If no other input of this step or job names the regression file, add `--regression-baseline fallow-regression.json` to these arguments.";

/// An option with the value that belongs to it.
struct Found<'a, 'b> {
    option: &'static RemovedOption,
    token: &'a Token<'b>,
    value: Option<&'a Token<'b>>,
}

/// The v4 command that runs for these words. `None` is a command that this
/// table of commands does not have.
fn v4_command<'c>(root: &'c clap::Command, tokens: &[Token<'_>]) -> Option<&'c clap::Command> {
    let Some(index) = first_subcommand(tokens) else {
        return Some(root);
    };
    let name = tokens[index].text;
    let path = paths::lookup(name).map_or(name, |row| row.new);
    let mut command = root;
    for word in path.split(' ').take_while(|word| !word.starts_with('-')) {
        command = command.find_subcommand(word)?;
    }
    let mut rest = &tokens[index + 1..];
    while let Some(at) = first_word(rest) {
        let Some(child) = command.find_subcommand(rest[at].text) else {
            break;
        };
        command = child;
        rest = &rest[at + 1..];
    }
    Some(command)
}

/// The removed options that v4 rejects on this command.
fn found<'a, 'b>(tokens: &'a [Token<'b>]) -> Vec<Found<'a, 'b>> {
    use clap::CommandFactory as _;
    static ROOT: std::sync::OnceLock<clap::Command> = std::sync::OnceLock::new();
    // The construction of the command tree is slow.
    if !tokens
        .iter()
        .any(|token| RemovedOption::find(name(token)).is_some())
    {
        return Vec::new();
    }
    let root = ROOT.get_or_init(crate::cli_args::Cli::command);
    let Some(command) = v4_command(root, tokens) else {
        return Vec::new();
    };
    let combined = first_subcommand(tokens).is_none();
    let accepts = |option: &str| {
        root.get_arguments()
            .filter(|arg| arg.is_global_set())
            .chain(command.get_arguments())
            .any(|arg| {
                arg.get_long().map(|long| format!("--{long}")).as_deref() == Some(option)
                    || arg
                        .get_all_aliases()
                        .unwrap_or_default()
                        .iter()
                        .any(|alias| format!("--{alias}") == option)
            })
    };
    let mut found = Vec::new();
    let mut index = 0;
    while index < tokens.len() {
        let token = &tokens[index];
        let value = tokens.get(index + 1).filter(|next| is_value(next));
        let takes = value.is_some() && takes_value(token.text);
        if let Some(option) = RemovedOption::find(name(token))
            // Another edit renames this option.
            && option.name != "--include-dupes"
            // V3 rejected these options on each other command.
            && (combined || !option.change.is_health())
            && !accepts(option.name)
        {
            let value = value.filter(|_| {
                !token.text.contains('=') && (takes || option.name == "--save-snapshot")
            });
            found.push(Found {
                option,
                token,
                value,
            });
        }
        index += if takes { 2 } else { 1 };
    }
    found
}

fn name<'b>(token: &Token<'b>) -> &'b str {
    token.text.split('=').next().unwrap_or(token.text)
}

/// Whether a word can be the value of the option before it.
fn is_value(token: &Token<'_>) -> bool {
    let redirects = token.text.contains('>') && token.unquoted().is_none();
    !token.text.starts_with(['-', '<']) && !redirects
}

fn is_empty(value: &str) -> bool {
    value.trim_matches(['"', '\'']).is_empty()
}

/// Whether `tokens` save the regression counts without a path.
fn saves_without_path(tokens: &[Token<'_>], index: usize) -> bool {
    let next = tokens.get(index + 1).filter(|next| is_value(next));
    name(&tokens[index]) == SAVE_REGRESSION
        && match tokens[index].text.split_once('=') {
            Some((_, value)) => is_empty(value),
            None => next.is_none_or(|next| is_empty(next.text)),
        }
}

/// The gate option of a command that names no file with counts. A command that
/// also saves the counts compares with that save.
fn gate_without_file<'a, 'b>(tokens: &'a [Token<'b>]) -> Option<&'a Token<'b>> {
    let command = first_subcommand(tokens).map_or("", |index| tokens[index].text);
    if !matches!(command, "" | "check" | "dead-code" | "architecture")
        || tokens
            .iter()
            .any(|token| matches!(name(token), "--regression-baseline" | SAVE_REGRESSION))
    {
        return None;
    }
    tokens.iter().find(|token| token.text == FAIL_ON_REGRESSION)
}

/// The edits for the words after `fallow`. The error is the step for a command
/// that needs a decision.
pub(super) fn changes(line: &str, tokens: &[Token<'_>]) -> Result<Vec<Change>, String> {
    let tokens = options_part(tokens);
    if let Some(step) = health_step(tokens).or_else(|| fix_step(tokens)) {
        return Err(step);
    }
    let mut changes = Vec::new();
    let remove = |token: &Token<'_>, value: Option<&Token<'_>>| {
        let (start, _, _) = token.remove(line);
        (start, value.unwrap_or(token).end, String::new())
    };
    for Found {
        option,
        token,
        value,
    } in found(tokens)
    {
        changes.push(match option.change {
            New::Rename(new) => token.replace(token.text.replacen(option.name, new, 1)),
            New::Remove(_) | New::Health | New::HealthInput { .. } => remove(token, value),
        });
    }
    changes.extend(
        gate_without_file(tokens)
            .map(|token| token.replace(format!("{FAIL_ON_REGRESSION} {REGRESSION_FILE}"))),
    );
    // `--yes` approves a plan, and a preview has no plan.
    let previews = first_subcommand(tokens).is_some_and(|index| tokens[index].text == "fix")
        && tokens.iter().any(|token| token.text == "--dry-run");
    for (index, token) in tokens.iter().enumerate() {
        if saves_without_path(tokens, index) {
            // `--save-regression-baseline ""` has an empty path.
            let empty = tokens
                .get(index + 1)
                .filter(|next| !token.text.contains('=') && is_value(next));
            changes.push((
                token.start,
                empty.unwrap_or(token).end,
                format!("{SAVE_REGRESSION} fallow-regression.json"),
            ));
        }
        if previews && approves(token) {
            changes.push(remove(token, None));
        }
        changes.extend(value_change(line, token, tokens.get(index + 1)));
    }
    Ok(changes)
}

/// The edit for an option with a value that v4 does not have.
fn value_change(line: &str, token: &Token<'_>, next: Option<&Token<'_>>) -> Option<Change> {
    VALUES.iter().find_map(|removed| {
        let rest = token.text.strip_prefix(removed.option)?;
        let (holder, value) = match rest.strip_prefix('=') {
            Some(value) => (token, value),
            None if rest.is_empty() => next.map(|next| (next, next.text))?,
            None => return None,
        };
        (value.trim_matches(['"', '\'']) == removed.value).then(|| match removed.change {
            New::Rename(new) => holder.replace(holder.text.replacen(removed.value, new, 1)),
            New::Remove(_) | New::Health | New::HealthInput { .. } => {
                let (start, _, text) = token.remove(line);
                (start, holder.end, text)
            }
        })
    })
}

/// The edits for the extra arguments of a CI wrapper. Another input can name the
/// regression file, so the gate gets a notice and no edit. The wrapper sets the
/// format, so `--output` has no replacement.
pub(super) fn wrapper_changes(line: &str, tokens: &[Token<'_>]) -> Result<Vec<Change>, String> {
    let mut changes = changes(line, tokens)?;
    if let Some(gate) = gate_without_file(options_part(tokens)) {
        changes.retain(|change| change.0 != gate.start);
    }
    for found in found(options_part(tokens)) {
        if found.option.name == "--output" {
            changes.retain(|change| change.0 != found.token.start);
            let (start, _, text) = found.token.remove(line);
            changes.push((start, found.value.unwrap_or(found.token).end, text));
        }
    }
    Ok(changes)
}

pub(super) fn wrapper_notices(tokens: &[Token<'_>]) -> Vec<String> {
    let mut notices = notices(tokens);
    for notice in &mut notices {
        if notice == REGRESSION_NOTICE {
            WRAPPER_REGRESSION_NOTICE.clone_into(notice);
        }
    }
    notices
}

pub(super) fn notices(tokens: &[Token<'_>]) -> Vec<String> {
    (0..tokens.len())
        .any(|index| saves_without_path(tokens, index))
        .then_some(SAVE_REGRESSION_NOTICE)
        .into_iter()
        .chain(gate_without_file(tokens).map(|_| REGRESSION_NOTICE))
        .map(str::to_owned)
        .collect()
}

const HEALTH_STEP: &str = "In v4, a run without a command does not accept ";
const FIX_STEP: &str = "In v4, `fallow fix --yes` applies only a reviewed plan.";

/// Whether the text is the step for a removed option that needs a decision.
pub(in super::super) fn is_step(text: &str) -> bool {
    text.starts_with(HEALTH_STEP) || text.starts_with(FIX_STEP)
}

fn format_found(found: &Found<'_, '_>) -> String {
    match found.value {
        Some(value) => format!("{} {}", found.token.text, value.text),
        None => found.token.text.to_owned(),
    }
}

fn format_env_assignment(env: &str, found: &Found<'_, '_>) -> String {
    let value = found
        .token
        .text
        .split_once('=')
        .map(|(_, value)| value)
        .or_else(|| found.value.map(|value| value.text));
    match value {
        Some(value) => format!("`{env}={value}`"),
        None => format!("`{env}`"),
    }
}

fn health_step(tokens: &[Token<'_>]) -> Option<String> {
    let health: Vec<Found<'_, '_>> = found(tokens)
        .into_iter()
        .filter(|found| found.option.change.is_health())
        .collect();
    if health.is_empty() {
        return None;
    }
    let options: Vec<String> = health.iter().map(format_found).collect();
    let joined = options.join(" ");
    let mut env_assignments = Vec::new();
    let mut config_keys = Vec::new();
    let mut has_other_health = false;
    for item in &health {
        match item.option.change {
            New::HealthInput { config, env } => {
                env_assignments.push(format_env_assignment(env, item));
                config_keys.push(format!("`{config}`"));
            }
            New::Health => has_other_health = true,
            New::Rename(_) | New::Remove(_) => {}
        }
    }
    if env_assignments.is_empty() {
        return Some(format!(
            "{HEALTH_STEP}`{joined}`. Remove these options and add the command `fallow health {joined}`"
        ));
    }
    let env_list = env_assignments.join(" and ");
    let config_list = config_keys.join(" and ");
    let config_verb = if config_keys.len() == 1 {
        "also works"
    } else {
        "also work"
    };
    let config_sentence = format!(
        "{config_list} in the config {config_verb}, but `fallow health` and `fallow audit` then read the file too."
    );
    if has_other_health {
        Some(format!(
            "{HEALTH_STEP}`{joined}`. Remove these options and add the command `fallow health {joined}`. To keep the coverage data in the run without a command, set {env_list} for this command. {config_sentence}"
        ))
    } else {
        let remove = if health.len() == 1 {
            "Remove the option."
        } else {
            "Remove these options."
        };
        Some(format!(
            "{HEALTH_STEP}`{joined}`. {remove} To keep one run, set {env_list} for this command. {config_sentence} To use two runs, add the command `fallow health {joined}`"
        ))
    }
}

fn approves(token: &Token<'_>) -> bool {
    matches!(token.text, "--yes" | "--force")
}

fn fix_step(tokens: &[Token<'_>]) -> Option<String> {
    let index = first_subcommand(tokens)?;
    let has = |option: &str| tokens.iter().any(|token| name(token) == option);
    (tokens[index].text == "fix"
        && tokens.iter().any(approves)
        && !has("--plan")
        && !has("--dry-run"))
    .then(|| {
        format!("{FIX_STEP} Run `fallow fix --dry-run --format json --quiet > fallow-fix-plan.json` with the other options of this command, and review the file. Then run `fallow fix --yes --plan fallow-fix-plan.json`")
    })
}

/// The advice for the extra arguments of a CI wrapper that get no edit. The
/// command is `None` when another file can set it.
pub(in super::super) fn wrapper_hints(command: Option<&str>, args: &str) -> Vec<String> {
    let line = format!("{} {args}", command.unwrap_or_default());
    let commands = super::commands(&line);
    let Some(tokens) = commands.first() else {
        return Vec::new();
    };
    let mut hints = hints(tokens, command.is_none());
    for hint in &mut hints {
        if hint.ends_with("for `--output`.") {
            "Remove `--output`. The wrapper sets the format.".clone_into(hint);
        } else if *hint == format!("Add `{REGRESSION_FILE}`.") {
            *hint =
                format!("If no other input names the regression file, add `{REGRESSION_FILE}`.");
        }
    }
    hints
}

/// The advice for a command that has no automatic edit. `has_step` leaves out
/// the options that need a decision.
pub(super) fn hints(tokens: &[Token<'_>], has_step: bool) -> Vec<String> {
    let combined = first_subcommand(tokens).is_none();
    let tokens = options_part(tokens);
    let mut hints: Vec<String> = found(tokens)
        .into_iter()
        .filter(|found| !has_step || !found.option.change.is_health())
        .map(|found| match found.option.change {
            New::Rename(new) => format!("Use `{new}` for `{}`.", found.option.name),
            New::Remove(_) | New::Health | New::HealthInput { .. } => found.option.hint(combined),
        })
        .collect();
    hints.extend(
        fix_step(tokens)
            .filter(|_| !has_step)
            .map(|step| format!("{step}.")),
    );
    if gate_without_file(tokens).is_some() {
        hints.push(format!("Add `{REGRESSION_FILE}`."));
    }
    if (0..tokens.len()).any(|index| saves_without_path(tokens, index)) {
        hints.push(format!(
            "Use `{SAVE_REGRESSION} fallow-regression.json` for `{SAVE_REGRESSION}`."
        ));
    }
    for removed in &VALUES {
        let written = format!("{} {}", removed.option, removed.value);
        let is_set = tokens.iter().enumerate().any(|(index, token)| {
            let value = match token.text.split_once('=') {
                Some((_, value)) => Some(value),
                None => tokens.get(index + 1).map(|next| next.text),
            };
            name(token) == removed.option
                && value.is_some_and(|value| value.trim_matches(['"', '\'']) == removed.value)
        });
        if is_set {
            hints.push(match removed.change {
                New::Rename(new) => format!("Use `{} {new}` for `{written}`.", removed.option),
                New::Remove(_) | New::Health | New::HealthInput { .. } => {
                    format!("Remove `{written}`.")
                }
            });
        }
    }
    hints
}

/// Whether the edit adds an option that Fallow 3 does not accept.
pub(super) fn needs_v4(tokens: &[Token<'_>]) -> bool {
    found(tokens)
        .iter()
        .any(|found| found.option.name == "--production-dupes")
}

#[cfg(test)]
mod tests {
    use super::super::{rewrite_command, wrapper_args};
    use super::support::parse_host_args;

    fn parses(command: &str) -> bool {
        parse_host_args(command.split(' ').map(Into::into).collect(), &[]).is_ok()
    }

    #[test]
    fn a_removed_option_gets_an_edit_that_v4_accepts() {
        for (old, new) in [
            ("fallow --output json", "fallow --format json"),
            (
                "fallow health --output=json --score",
                "fallow health --format=json --score",
            ),
            (
                "fallow audit --production-dupes",
                "fallow audit --production-duplication",
            ),
            (
                "fallow setup hooks install --target git --branch main",
                "fallow setup hooks install --target git",
            ),
            (
                "fallow health --baseline b.json --baseline-mode count --score",
                "fallow health --baseline b.json --score",
            ),
            (
                "fallow health --hotspots --ownership-emails=hash",
                "fallow health --hotspots --ownership-emails=anonymized",
            ),
            (
                "fallow dead-code --save-regression-baseline --quiet",
                "fallow dead-code --save-regression-baseline fallow-regression.json --quiet",
            ),
            (
                "fallow dead-code --save-regression-baseline \"\" 2>&1",
                "fallow dead-code --save-regression-baseline fallow-regression.json 2>&1",
            ),
            (
                "fallow audit --ci --no-fail-on-warnings --output json",
                "fallow audit --quiet --no-fail-on-findings --format json",
            ),
            ("fallow fix --dry-run --yes", "fallow fix --dry-run"),
            (
                "fallow dead-code --fail-on-regression --tolerance 1",
                "fallow dead-code --fail-on-regression --regression-baseline fallow-regression.json --tolerance 1",
            ),
        ] {
            assert_eq!(rewrite_command(old).text.as_deref(), Some(new), "{old}");
            assert!(parses(new.trim_end_matches(" 2>&1")), "{new}");
            assert_eq!(rewrite_command(new).text, None, "{new}");
        }
        // The wrapper sets the format.
        let args = "--output json --baseline-mode count --score";
        assert_eq!(wrapper_args("health", "", args).unwrap().value, "--score");
    }

    #[test]
    fn a_wrapper_hint_names_each_quoted_value() {
        let args = "--ownership-emails \"hash\" --fail-on-regression";
        assert_eq!(
            super::wrapper_hints(Some("dead-code"), args),
            [
                "If no other input names the regression file, add `--regression-baseline fallow-regression.json`.",
                "Use `--ownership-emails anonymized` for `--ownership-emails hash`.",
            ]
        );
    }

    #[test]
    fn a_removed_option_without_an_edit_gets_a_step() {
        for (command, step) in [
            (
                "fallow --score --coverage c.json",
                "fallow health --score --coverage c.json",
            ),
            ("fallow --coverage c.json --ci", "FALLOW_COVERAGE=c.json"),
            ("fallow fix --yes", "--plan fallow-fix-plan.json"),
        ] {
            let rewrite = rewrite_command(command);
            assert_eq!(rewrite.text, None, "{command}");
            assert!(rewrite.skipped[0].contains(step), "{:?}", rewrite.skipped);
        }
        for command in [
            "fallow health --score --trend --save-snapshot s.json",
            "fallow audit --coverage c.json",
            "fallow fix --yes --plan plan.json",
            "fallow dead-code -- --score --output",
        ] {
            let rewrite = rewrite_command(command);
            assert_eq!(
                (rewrite.text, rewrite.skipped.len()),
                (None, 0),
                "{command}"
            );
        }
    }
}
