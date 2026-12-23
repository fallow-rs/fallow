//! The Fallow commands of a script, for the check of the gates. The check also
//! reads the commands that the rewrite leaves unchanged.

use super::{
    Change, Token, command_position, commands, expands, first_subcommand, first_word, is_fallow,
    is_v3_pinned_launcher, options_part, quoted_commands,
};

/// Programs that name Fallow in their arguments and do not start it.
const OTHER_PROGRAMS: &[&str] = &[
    "[", "cat", "cd", "chmod", "command", "cp", "echo", "gh", "git", "grep", "ln", "ls", "mkdir",
    "mv", "printf", "rg", "rm", "sed", "test", "touch", "type", "which",
];

/// Commands of a package manager that take a package name.
const PACKAGE_COMMANDS: &[&str] = &[
    "add",
    "ci",
    "i",
    "info",
    "install",
    "link",
    "ls",
    "outdated",
    "remove",
    "rm",
    "uninstall",
    "up",
    "update",
    "upgrade",
    "view",
    "why",
];

/// Words that come directly before a command.
const RUNNER_WORDS: &[&str] = &[
    "--", "bunx", "dlx", "exec", "npx", "nohup", "pnpx", "run", "sudo", "x", "{", "(", "!",
];

/// A quoted command can have quoted commands of its own.
const MAX_DEPTH: usize = 4;

/// Where a text comes from.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum Source {
    /// The text is a shell command. Each program can start Fallow, as in
    /// `timeout 300 fallow audit`.
    Shell,
    /// The text can be prose. Only a known package runner starts Fallow.
    Text,
}

/// One Fallow command. The words have no quotes around them.
#[derive(Debug, Default)]
pub(in super::super) struct FallowRun {
    command: String,
    options: Vec<String>,
}

impl FallowRun {
    /// The Fallow commands of a script, also in the quotes of a runner and in
    /// a command substitution.
    pub(in super::super) fn parse(script: &str, source: Source) -> Vec<Self> {
        let script = script.replace("\\\r\n", "").replace("\\\n", "");
        let mut found = Vec::new();
        collect(&script, source, 0, &mut found);
        found
    }

    fn from_args(args: &[Token<'_>]) -> Self {
        let args: Vec<Token<'_>> = options_part(args)
            .iter()
            .map(|token| Token {
                text: plain(token.text),
                ..*token
            })
            .collect();
        let at = first_subcommand(&args);
        Self {
            command: at.map_or_else(String::new, |at| args[at].text.to_owned()),
            options: args
                .iter()
                .enumerate()
                .filter(|(index, _)| Some(*index) != at)
                .map(|(_, token)| token.text.to_owned())
                .collect(),
        }
    }

    /// The command of `spawn("fallow", ["audit"])`, from the words of the call.
    pub(in super::super) fn from_words(words: &[&str]) -> Option<Self> {
        let (first, rest) = words.split_first()?;
        if first.starts_with('-') {
            return Some(Self {
                command: String::new(),
                options: words.iter().map(|word| (*word).to_owned()).collect(),
            });
        }
        super::is_command(first).then(|| Self {
            command: (*first).to_owned(),
            options: rest.iter().map(|word| (*word).to_owned()).collect(),
        })
    }

    /// The name of the command, or an empty name for a run without a command.
    pub(in super::super) fn command(&self) -> &str {
        &self.command
    }

    pub(in super::super) fn options(&self) -> impl Iterator<Item = &str> {
        self.options.iter().map(String::as_str)
    }

    pub(in super::super) fn has_any(&self, names: &[&str]) -> bool {
        self.options()
            .any(|word| names.contains(&word.split('=').next().unwrap_or(word)))
    }

    fn values<'a>(&'a self, names: &'a [&str]) -> impl Iterator<Item = &'a str> {
        self.options.iter().enumerate().filter_map(|(index, word)| {
            let (name, value) = word
                .split_once('=')
                .map_or((word.as_str(), None), |(name, value)| (name, Some(value)));
            names
                .contains(&name)
                .then(|| value.or_else(|| self.options.get(index + 1).map(String::as_str)))
                .flatten()
                .map(plain)
        })
    }

    pub(in super::super) fn value<'a>(&'a self, names: &'a [&str]) -> Option<&'a str> {
        self.values(names).next()
    }

    /// Whether the command has a selection with or without the analysis. A
    /// variable can hold each name.
    pub(in super::super) fn selection(&self, analysis: &str) -> Option<bool> {
        const ONLY: &[&str] = &["--only", "--only-analyses"];
        const SKIP: &[&str] = &["--skip", "--skip-analyses"];
        let names = |list: &str| {
            list.contains('$')
                || list.split(',').any(|name| match name.trim() {
                    "dupes" => analysis == "duplication",
                    "check" => analysis == "dead-code",
                    name => name == analysis,
                })
        };
        if self.has_any(ONLY) {
            return Some(self.values(ONLY).any(names));
        }
        self.values(SKIP)
            .any(|list| !list.contains('$') && names(list))
            .then_some(false)
    }

    /// The rules that the command selects, or `None` without a selection.
    pub(in super::super) fn rules(&self) -> Option<Vec<&str>> {
        let names = &["--only-rules"];
        self.has_any(names).then(|| {
            self.values(names)
                .flat_map(|list| list.split(','))
                .map(str::trim)
                .collect()
        })
    }

    pub(in super::super) fn is_human(&self) -> bool {
        self.value(&["--format", "--output", "-f"])
            .is_none_or(|format| format == "human" || format.contains('$'))
    }
}

/// A word without its quotes and without the end of a substitution.
fn plain(word: &str) -> &str {
    let word = if word.contains('(') {
        word
    } else {
        word.trim_end_matches(['"', '\'']).trim_end_matches(')')
    };
    word.trim_matches(['"', '\''])
}

fn collect(text: &str, source: Source, depth: usize, found: &mut Vec<FallowRun>) {
    if depth > MAX_DEPTH {
        return;
    }
    for tokens in commands(text) {
        if let Some(run) = fallow_run(&tokens, source) {
            found.push(run);
            continue;
        }
        for inner in quoted_commands::nested_commands(text, &tokens) {
            collect(&inner, Source::Shell, depth + 1, found);
        }
    }
    for inner in quoted_commands::substitution_texts(text) {
        collect(inner, source, depth + 1, found);
    }
}

fn fallow_run(tokens: &[Token<'_>], source: Source) -> Option<FallowRun> {
    let launcher = tokens
        .iter()
        .position(|token| is_fallow(plain(token.text).trim_start_matches('(')))?;
    let prefix = &tokens[..launcher];
    let mut args = &tokens[launcher + 1..];
    // `npm exec fallow -- audit` has the arguments of Fallow after `--`.
    if !prefix.is_empty() && args.first().is_some_and(|token| token.text == "--") {
        args = &args[1..];
    }
    let run = FallowRun::from_args(args);
    if command_position(prefix) {
        return Some(run);
    }
    if source == Source::Text {
        return None;
    }
    let word = |token: &Token<'_>| plain(token.text).trim_start_matches('(').to_owned();
    let program = prefix.iter().map(word).find(|word| !is_assignment(word))?;
    let program = program.rsplit(['/', '\\']).next().unwrap_or_default();
    let manages_packages = matches!(program, "npm" | "pnpm" | "yarn" | "bun")
        && prefix
            .iter()
            .any(|token| PACKAGE_COMMANDS.contains(&token.text));
    let runs = !run.command.is_empty()
        || args
            .first()
            .is_some_and(|token| token.text.starts_with('-'))
        || prefix
            .last()
            .is_some_and(|token| RUNNER_WORDS.contains(&token.text));
    (runs && !manages_packages && !OTHER_PROGRAMS.contains(&program)).then_some(run)
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=')
        .is_some_and(|(name, _)| !name.is_empty() && !name.contains(['-', '/']))
}

/// Add `--candidates` to a `fallow security` command that is a gate, because
/// v4 otherwise leaves out the findings that failed the gate in v3. A variable
/// can already hold the option, and v3 does not have it.
pub(super) fn add_candidates(
    launcher: &str,
    args: &[Token<'_>],
    always: bool,
    changes: &mut Vec<Change>,
) {
    let args = options_part(args);
    let Some(at) = first_subcommand(args).filter(|&at| args[at].text == "security") else {
        return;
    };
    let run = FallowRun::from_args(args);
    let tail = &args[at + 1..];
    let has_child = first_word(tail)
        .is_some_and(|index| matches!(tail[index].text, "survivors" | "blind-spots"));
    if has_child
        || is_v3_pinned_launcher(launcher)
        || run.has_any(&["--candidates", "--help", "-h"])
        || !(always || super::super::gates::is_security_gate(&run))
        || has_variable_option(args)
    {
        return;
    }
    let end = args[at].end;
    changes.push((end, end, " --candidates".to_owned()));
}

/// Whether a word that is not the value of an option comes from a variable.
fn has_variable_option(args: &[Token<'_>]) -> bool {
    args.iter().enumerate().any(|(index, token)| {
        let value = token.text.starts_with('-') && token.text.contains('=')
            || index
                .checked_sub(1)
                .is_some_and(|before| takes_security_value(args[before].text));
        !value && expands(token.text)
    })
}

/// Whether an option of `fallow security` takes the next word.
fn takes_security_value(word: &str) -> bool {
    use clap::CommandFactory as _;
    static OPTIONS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    super::takes_value(word)
        || OPTIONS
            .get_or_init(|| {
                crate::cli_args::Cli::command()
                    .find_subcommand("security")
                    .into_iter()
                    .flat_map(clap::Command::get_arguments)
                    .filter(|arg| arg.get_action().takes_values())
                    .filter_map(|arg| Some(format!("--{}", arg.get_long()?)))
                    .collect()
            })
            .iter()
            .any(|known| known == word)
}
