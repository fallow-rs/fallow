//! The Fallow commands of a script, for the check of the gates. The check also
//! reads the commands that the rewrite leaves unchanged.

use super::{
    Change, Command as RuleCommand, Token, command_position, commands, expands, first_subcommand,
    first_word, is_fallow, is_v3_pinned_launcher, options_part, quoted_commands,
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
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(in super::super) struct FallowRun {
    /// The text has the program in a variable, and the command elsewhere.
    unnamed: bool,
    /// The directory where the command starts, relative to the project root.
    dir: String,
    command: String,
    options: Vec<String>,
}

impl FallowRun {
    /// The Fallow commands of a script, also in the quotes of a runner and in
    /// a command substitution.
    /// The run starts in `dir`, and a `cd` in the script changes it.
    pub(in super::super) fn parse(script: &str, source: Source, dir: &mut String) -> Vec<Self> {
        let script = script.replace("\\\r\n", "").replace("\\\n", "");
        let mut found = Vec::new();
        collect(&script, source, 0, dir, &mut found);
        found
    }

    pub(in super::super) fn start_in(mut self, dir: &str) -> Self {
        dir.clone_into(&mut self.dir);
        self
    }

    pub(in super::super) fn dir(&self) -> &str {
        &self.dir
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
            ..Self::default()
        }
    }

    /// The command of `spawn("fallow", ["audit"])`, from the words of the call.
    /// Without a word after the program, only a runner or a path shows that the
    /// word `fallow` is not the name of a package.
    pub(in super::super) fn from_call(
        before: &[&str],
        fallow: &str,
        words: &[&str],
    ) -> Option<Self> {
        if words.is_empty() {
            let runs = fallow.contains(['/', '\\'])
                || before
                    .iter()
                    .any(|word| matches!(*word, "npx" | "bunx" | "pnpx" | "exec" | "dlx"));
            return runs.then(|| Self {
                unnamed: true,
                ..Self::default()
            });
        }
        let (first, rest) = words.split_first()?;
        if first.starts_with('-') {
            return Some(Self {
                command: String::new(),
                options: words.iter().map(|word| (*word).to_owned()).collect(),
                ..Self::default()
            });
        }
        super::is_command(first).then(|| Self {
            command: (*first).to_owned(),
            options: rest.iter().map(|word| (*word).to_owned()).collect(),
            ..Self::default()
        })
    }

    /// Whether the command can have any name, because a variable holds only the
    /// program.
    pub(in super::super) const fn is_unnamed(&self) -> bool {
        self.unnamed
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

    /// The rules that the command selects with `--only-rules` or with the rule
    /// flags of v3, or `None` without a selection.
    pub(in super::super) fn rules(&self) -> Option<Vec<&str>> {
        let names = &["--only-rules"];
        let flags = RuleCommand::parse(&self.command).map_or(&[][..], RuleCommand::flags);
        let mut rules: Vec<&str> = self
            .values(names)
            .flat_map(|list| list.split(','))
            .map(str::trim)
            .collect();
        for word in self.options().filter_map(|word| word.strip_prefix("--")) {
            if let Some(rule) = flags.iter().find(|rule| rule.flag == word) {
                rules.extend(rule.names);
            }
        }
        (self.has_any(names) || !rules.is_empty()).then_some(rules)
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

/// The directory of `cd dir`, when no variable is a part of it.
fn changed_dir<'a>(tokens: &[Token<'a>]) -> Option<&'a str> {
    let [command, .., target] = tokens else {
        return None;
    };
    let is_cd = matches!(
        plain(command.text).trim_start_matches('('),
        "cd" | "pushd" | "Set-Location"
    );
    let target = plain(target.text);
    (is_cd && !target.starts_with('-') && !expands(target)).then_some(target)
}

/// The directory from an option of the package manager before Fallow.
fn manager_dir<'a>(prefix: &[Token<'a>]) -> Option<&'a str> {
    let options = ["-C", "--dir", "--cwd", "--prefix"];
    prefix.iter().enumerate().find_map(|(index, token)| {
        let (name, value) = token
            .text
            .split_once('=')
            .map_or((token.text, None), |(name, value)| (name, Some(value)));
        let value = value.or_else(|| prefix.get(index + 1).map(|next| next.text));
        value.filter(|value| options.contains(&name) && !expands(value))
    })
}

fn joined(dir: &str, next: &str) -> String {
    let path = std::path::Path::new(dir).join(plain(next));
    path.to_string_lossy().replace('\\', "/")
}

fn collect(text: &str, source: Source, depth: usize, dir: &mut String, found: &mut Vec<FallowRun>) {
    if depth > MAX_DEPTH {
        return;
    }
    let start = dir.clone();
    // `(cd app && fallow audit)` does not change the directory after `)`.
    let mut outside = None;
    for tokens in commands(text) {
        if tokens
            .first()
            .is_some_and(|token| token.text.starts_with('('))
        {
            outside = Some((dir.clone(), false));
        }
        if let Some((before, true)) = &outside {
            dir.clone_from(before);
            outside = None;
        }
        if let Some((_, closed)) = &mut outside {
            *closed = tokens.last().is_some_and(|token| token.text.ends_with(')'));
        }
        if let Some(next) = changed_dir(&tokens) {
            *dir = joined(dir, next);
            continue;
        }
        if let Some(mut run) = fallow_run(&tokens, source) {
            let launcher = tokens.iter().position(|token| is_launcher(token.text));
            run.dir = manager_dir(&tokens[..launcher.unwrap_or(0)])
                .map_or_else(|| dir.clone(), |next| joined(dir, next));
            found.push(run);
            continue;
        }
        for inner in quoted_commands::nested_commands(text, &tokens) {
            collect(&inner, Source::Shell, depth + 1, &mut dir.clone(), found);
        }
    }
    for inner in quoted_commands::substitution_texts(text) {
        collect(inner, source, depth + 1, &mut start.clone(), found);
    }
    if source == Source::Shell {
        for inner in quoted_commands::code_spans(text) {
            collect(inner, source, depth + 1, &mut start.clone(), found);
        }
    }
}

fn is_launcher(word: &str) -> bool {
    let word = plain(word).trim_start_matches('(');
    // Deno names a package of npm with a prefix.
    is_fallow(word.strip_prefix("npm:").unwrap_or(word))
}

fn fallow_run(tokens: &[Token<'_>], source: Source) -> Option<FallowRun> {
    let launcher = tokens.iter().position(|token| is_launcher(token.text))?;
    let prefix = &tokens[..launcher];
    // `command -v fallow` looks for the program and does not start it.
    if let [.., command, option] = prefix
        && command.text == "command"
        && option.text.eq_ignore_ascii_case("-v")
    {
        return None;
    }
    let mut args = &tokens[launcher + 1..];
    // `npm exec fallow -- audit` has the arguments of Fallow after `--`.
    if !prefix.is_empty() && args.first().is_some_and(|token| token.text == "--") {
        args = &args[1..];
    }
    let mut run = FallowRun::from_args(args);
    // `BIN=node_modules/.bin/fallow` and `FALLOW := npx fallow`.
    run.unnamed = args.is_empty()
        && (is_assignment(tokens[launcher].text)
            || prefix.iter().any(|token| token.text.ends_with('=')));
    if run.unnamed
        || command_position(prefix)
        || prefix.first().is_some_and(|token| token.text == "deno")
    {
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
