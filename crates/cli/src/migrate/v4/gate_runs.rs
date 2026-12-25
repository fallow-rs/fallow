//! The Fallow commands of a script, for the check of the gates. The check also
//! reads the commands that the rewrite leaves unchanged.

use super::super::health_gates::SecurityScope;
use super::{
    Change, Command as RuleCommand, Token, command_position, expands, first_word, grouped_commands,
    is_command, is_fallow, is_v3_pinned_launcher, options_part, quoted_commands, takes_value,
    unquote_names,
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
    "pack",
    "patch",
    "publish",
    "rebuild",
    "remove",
    "rm",
    "uninstall",
    "up",
    "update",
    "upgrade",
    "use",
    "view",
    "why",
];

/// Programs that start the command in their arguments.
const STARTERS: &[&str] = &[
    "caffeinate",
    "chronic",
    "corepack",
    "cross-env",
    "doas",
    "doppler",
    "dotenv",
    "dotenvx",
    "env",
    "ionice",
    "mise",
    "nice",
    "op",
    "retry",
    "stdbuf",
    "taskset",
    "time",
    "timeout",
    "xargs",
];

/// Package managers that also run a program of the project.
const MANAGERS: &[&str] = &["npm", "pnpm", "yarn", "bun"];

/// Options that print a text and do not analyze the project.
const TEXT_OPTIONS: &[&str] = &["--help", "-h", "--version", "-v", "-V"];

/// Words that come directly before a command.
const RUNNER_WORDS: &[&str] = &[
    "--", "bunx", "dlx", "exec", "npx", "nohup", "pnpx", "run", "sudo", "x", "{", "(", "!",
];

/// Words before the name of a package in a workspace.
const PACKAGE_OPTIONS: &[&str] = &[
    "--filter",
    "--package",
    "--scope",
    "--workspace",
    "-F",
    "-p",
    "-w",
    "workspace",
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
    /// `None` is a directory that the scan cannot read with certainty.
    dir: Option<String>,
    /// The path before the command, as in `fallow app audit`. It limits the
    /// findings and does not select a config.
    scope: Option<String>,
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

    pub(in super::super) fn start_in(mut self, dir: Option<&str>) -> Self {
        self.dir = dir.map(str::to_owned);
        self
    }

    pub(in super::super) fn dir(&self) -> Option<&str> {
        self.dir.as_deref()
    }

    fn from_args(args: &[Token<'_>]) -> Self {
        let mut words = Vec::new();
        let mut tokens = options_part(args).iter();
        while let Some(token) = tokens.next() {
            match redirection(token.text) {
                // The file is the next word.
                Some("") => {
                    tokens.next();
                }
                Some(_) => {}
                None => words.push(plain(token.text)),
            }
        }
        Self::from_words(&words)
    }

    fn from_words(words: &[&str]) -> Self {
        let (scope, command) = positions(words);
        let word = |at: Option<usize>| at.map(|at| words[at].to_owned());
        Self {
            scope: word(scope),
            command: word(command).unwrap_or_default(),
            options: words
                .iter()
                .enumerate()
                .filter(|(index, _)| ![scope, command].contains(&Some(*index)))
                .map(|(_, word)| (*word).to_owned())
                .collect(),
            ..Self::default()
        }
    }

    /// Whether the words after `fallow` are a command line and not prose.
    fn is_command_line(&self) -> bool {
        self.scope
            .as_ref()
            .is_none_or(|scope| scope.contains(['/', '\\']) || scope.starts_with('.'))
    }

    /// Whether the command prints a text and does not analyze the project.
    fn prints_text(&self) -> bool {
        self.scope.as_deref() == Some("help") || self.has_any(TEXT_OPTIONS)
    }

    /// The command of `spawn("fallow", ["audit"])`, from the words of the call.
    /// `started` is true when the code starts the program. Else only a runner,
    /// a path or a command shows that `fallow` is not the name of a package.
    /// `dynamic` is true when a variable has some of the words.
    pub(in super::super) fn from_call(
        before: &[&str],
        fallow: &str,
        words: &[&str],
        started: bool,
        dynamic: bool,
    ) -> Option<Self> {
        if started {
            let mut run = Self::from_words(words);
            run.unnamed = dynamic && run.command.is_empty();
            return (!run.prints_text()).then_some(run);
        }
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
        let run = Self::from_words(words);
        let starts = words[0].starts_with('-') || !run.command.is_empty();
        (starts && run.is_command_line() && !run.prints_text()).then_some(run)
    }

    /// The `fallow architecture` command for the same project and scope, for
    /// the directory of this command.
    pub(in super::super) fn architecture_command(&self) -> String {
        let mut text = "fallow".to_owned();
        if let Some(scope) = self.scope.as_deref().filter(|scope| *scope != ".") {
            text = format!("{text} {}", quoted(scope));
        }
        text.push_str(" architecture");
        for names in [ROOT, CONFIG] {
            if let Some(value) = self.value(names) {
                text = format!("{text} {} {}", names[0], quoted(value));
            }
        }
        text
    }

    /// Whether both commands read the same project and config, and this
    /// command has all findings of the scope of the other one.
    pub(in super::super) fn has_scope_of(&self, other: &Self) -> bool {
        self.dir == other.dir
            && (self.scope.is_none() || self.scope == other.scope)
            && [ROOT, CONFIG]
                .iter()
                .all(|names| self.value(names) == other.value(names))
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
            // `-rapp` is the same as `-r app`.
            if let Some(name) = names.iter().find(|name| is_attached(word, name)) {
                return Some(plain(word[name.len()..].trim_start_matches('=')));
            }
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

/// The options that select the project and the config.
pub(in super::super) const ROOT: &[&str] = &["--root", "-r"];
pub(in super::super) const CONFIG: &[&str] = &["--config", "-c"];

/// A path as one word of a shell command. The shell must still replace a
/// variable in it.
pub(in super::super) fn quoted(value: &str) -> String {
    if value.contains(['$', '`']) {
        return if value.contains(char::is_whitespace) {
            format!("\"{value}\"")
        } else {
            value.to_owned()
        };
    }
    super::super::support::shell_path_arg(value).unwrap_or_else(|| value.to_owned())
}

/// The file of a redirection such as `2>errors.txt`. The result is empty when
/// the file is the next word, and `None` for another word.
fn redirection(word: &str) -> Option<&str> {
    let rest = word.trim_start_matches(|letter: char| letter.is_ascii_digit() || letter == '&');
    let is_placeholder = rest.starts_with('<') && rest.ends_with('>') && rest.len() > 1;
    (rest.starts_with(['<', '>']) && !is_placeholder).then(|| rest.trim_start_matches(['<', '>']))
}

/// Whether the words after the command are a sentence, as in
/// `fallow audit is a command`.
fn is_prose(args: &[Token<'_>]) -> bool {
    let is_word = |token: &Token<'_>| {
        !token.text.is_empty() && token.text.bytes().all(|byte| byte.is_ascii_alphabetic())
    };
    matches!(args, [command, one, two, ..]
        if is_command(command.text) && command.text != "security" && is_word(one) && is_word(two))
}

/// Whether a word is a short option with its value.
fn is_attached(word: &str, name: &str) -> bool {
    name.len() == 2 && word.len() > 2 && word.starts_with(name)
}

/// The indexes of the path and of the command after `fallow`.
fn positions(words: &[&str]) -> (Option<usize>, Option<usize>) {
    let next = |mut index: usize| {
        while index < words.len() {
            if !words[index].starts_with('-') {
                return Some(index);
            }
            index += if takes_value(words[index]) { 2 } else { 1 };
        }
        None
    };
    let Some(first) = next(0) else {
        return (None, None);
    };
    if is_command(words[first]) {
        return (None, Some(first));
    }
    let command = next(first + 1).filter(|&index| is_command(words[index]));
    (Some(first), command)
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

/// Whether the package manager starts Fallow in a package that it selects.
fn selects_workspace(prefix: &[Token<'_>]) -> bool {
    prefix.iter().any(|token| {
        let name = token.text.split('=').next().unwrap_or_default();
        matches!(name, "--filter" | "-F" | "--workspace" | "workspace")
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
    for mut tokens in grouped_commands(text) {
        unquote_names(&mut tokens);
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
            let prefix = &tokens[..launcher.unwrap_or(0)];
            let next = manager_dir(prefix);
            run.dir = (next.is_some() || !selects_workspace(prefix))
                .then(|| next.map_or_else(|| dir.clone(), |next| joined(dir, next)));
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

pub(in super::super) fn is_launcher(word: &str) -> bool {
    let word = plain(word).trim_start_matches('(');
    // The address of the repository also ends with the name.
    if word.contains("://") || word == "fallow-rs/fallow" || word.ends_with(":fallow-rs/fallow") {
        return false;
    }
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
    if run.prints_text() || (source == Source::Text && (!run.is_command_line() || is_prose(args))) {
        return None;
    }
    if run.unnamed
        || command_position(prefix)
        || prefix.first().is_some_and(|token| token.text == "deno")
    {
        return Some(run);
    }
    if source == Source::Text {
        return None;
    }
    starts_program(prefix, args, &run).then_some(run)
}

/// Whether the program before `fallow` starts it. Another program can have the
/// word as a file, a package or a text.
fn starts_program(prefix: &[Token<'_>], args: &[Token<'_>], run: &FallowRun) -> bool {
    let names: Vec<&str> = prefix
        .iter()
        .map(|token| plain(token.text).trim_start_matches('('))
        .filter(|word| !is_assignment(word))
        .filter_map(|word| word.rsplit(['/', '\\']).next())
        .collect();
    let Some(program) = names.first() else {
        return false;
    };
    let has = |list: &[&str]| names.iter().any(|name| list.contains(name));
    if names_package(&names) {
        return false;
    }
    let runner = prefix
        .last()
        .is_some_and(|token| RUNNER_WORDS.contains(&token.text));
    let is_option = args.first().is_some_and(|word| word.text.starts_with('-'));
    let has_path = !args.is_empty() && !is_option;
    let is_package = has_path
        && names
            .last()
            .is_some_and(|word| PACKAGE_OPTIONS.contains(word));
    let starts = has(MANAGERS)
        || (STARTERS.contains(program) && !has(PACKAGE_COMMANDS) && !has(OTHER_PROGRAMS));
    runner || !run.command.is_empty() || is_option || (starts && !is_package)
}

/// Whether the words before `fallow` use it as a package, a file or a text.
pub(in super::super) fn names_package(words: &[&str]) -> bool {
    let has = |list: &[&str]| words.iter().any(|word| list.contains(word));
    words
        .first()
        .is_some_and(|program| OTHER_PROGRAMS.contains(program))
        || (has(MANAGERS) && has(PACKAGE_COMMANDS))
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=')
        .is_some_and(|(name, _)| !name.is_empty() && !name.contains(['-', '/']))
}

/// Add `--candidates` to a `fallow security` command that is a gate, because
/// v4 otherwise leaves out the findings that failed the gate in v3. A variable
/// can already hold the option, and v3 does not have it. A command that names
/// its config or project gets a step, because the edit does not read them.
pub(super) fn add_candidates(
    launcher: &str,
    args: &[Token<'_>],
    scope: SecurityScope,
    changes: &mut Vec<Change>,
) {
    let args = options_part(args);
    let words: Vec<&str> = args.iter().map(|token| token.text).collect();
    let Some(at) = positions(&words)
        .1
        .filter(|&at| args[at].text == "security")
    else {
        return;
    };
    let run = FallowRun::from_args(args);
    let tail = &args[at + 1..];
    let has_child = first_word(tail)
        .is_some_and(|index| matches!(tail[index].text, "survivors" | "blind-spots"));
    if has_child
        || is_v3_pinned_launcher(launcher)
        || run.has_any(&["--candidates", "--help", "-h"])
        || [ROOT, CONFIG]
            .iter()
            .any(|names| run.value(names).is_some())
        || !scope.needs_option()
        || !(scope == SecurityScope::ErrorRules || super::super::gates::is_security_gate(&run))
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
    takes_value(word)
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
