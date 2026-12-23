//! Rewrite of Fallow invocations to the version 4 selection names.
//!
//! The rewritten text works on v3.59 and on v4. The module reads no files:
//! it maps one command line, one Action input or one GitLab variable to its
//! new form. `invocation_files.rs` applies it to project files.

use super::paths;

/// A v3 rule flag (without `--`) and the v4 rule names that select the same
/// findings. A dead-code flag of an architecture rule has `architecture` set:
/// v4 `dead-code` takes no architecture rule.
struct RuleFlag {
    flag: &'static str,
    names: &'static [&'static str],
    architecture: bool,
}

const fn dead_code(flag: &'static str, names: &'static [&'static str]) -> RuleFlag {
    RuleFlag {
        flag,
        names,
        architecture: false,
    }
}

const fn architecture(flag: &'static str, names: &'static [&'static str]) -> RuleFlag {
    RuleFlag {
        flag,
        names,
        architecture: true,
    }
}

/// The boolean rule flags of `fallow dead-code`.
const DEAD_CODE_FLAGS: &[RuleFlag] = &[
    dead_code("unused-files", &["unused-file"]),
    dead_code("unused-exports", &["unused-export"]),
    dead_code("unused-deps", &["unused-deps", "misplaced-deps"]),
    dead_code("unused-types", &["unused-type"]),
    dead_code("private-type-leaks", &["private-type-leak"]),
    dead_code("deprecated-exports-in-use", &["deprecated-export-in-use"]),
    dead_code("unused-enum-members", &["unused-enum-member"]),
    dead_code("unused-class-members", &["unused-class-member"]),
    dead_code("unused-namespace-members", &["unused-namespace-member"]),
    dead_code(
        "unused-protected-class-members",
        &["unused-protected-class-member"],
    ),
    dead_code("namespace-escapes", &["namespace-escape"]),
    dead_code("test-only-exports", &["test-only-export"]),
    dead_code("low-signal-tests", &["low-signal-test"]),
    dead_code("unused-store-members", &["unused-store-member"]),
    dead_code("unprovided-injects", &["unprovided-inject"]),
    dead_code("unrendered-components", &["unrendered-component"]),
    dead_code("unused-component-props", &["unused-component-prop"]),
    dead_code("absent-component-props", &["absent-component-prop"]),
    dead_code("constant-parameters", &["constant-parameter"]),
    dead_code("unused-component-emits", &["unused-component-emit"]),
    dead_code("unused-component-inputs", &["unused-component-input"]),
    dead_code("unused-component-outputs", &["unused-component-output"]),
    dead_code("unused-svelte-events", &["unused-svelte-event"]),
    dead_code("unused-effect-layers", &["unused-effect-layer"]),
    dead_code("unused-tagged-errors", &["unused-tagged-error"]),
    dead_code("unproduced-catch-tags", &["unproduced-catch-tag"]),
    dead_code("unused-server-actions", &["unused-server-action"]),
    dead_code("unused-load-data-keys", &["unused-load-data-key"]),
    dead_code("unresolved-imports", &["unresolved-import"]),
    dead_code("unlisted-deps", &["unlisted-dependency"]),
    dead_code("unlisted-binaries", &["unlisted-binary"]),
    dead_code("duplicate-exports", &["duplicate-export"]),
    dead_code("duplicate-export-aliases", &["duplicate-export-alias"]),
    dead_code("stale-suppressions", &["suppressions"]),
    dead_code("unused-catalog-entries", &["unused-catalog-entry"]),
    dead_code("empty-catalog-groups", &["empty-catalog-group"]),
    dead_code(
        "unresolved-catalog-references",
        &["unresolved-catalog-reference"],
    ),
    dead_code(
        "unused-dependency-overrides",
        &["unused-dependency-override"],
    ),
    dead_code(
        "misconfigured-dependency-overrides",
        &["misconfigured-dependency-override"],
    ),
    architecture("circular-deps", &["circular-dependency"]),
    architecture("re-export-cycles", &["re-export-cycle"]),
    architecture("package-cycles", &["package-cycle"]),
    architecture("boundary-violations", &["boundaries"]),
    architecture("policy-violations", &["policy-violation"]),
];

/// The boolean rule flags of `fallow architecture`.
const ARCHITECTURE_FLAGS: &[RuleFlag] = &[
    architecture("cycles", &["cycles"]),
    architecture("boundaries", &["boundaries"]),
    architecture("policy", &["policy-violation"]),
];

/// The command that a selection belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    DeadCode,
    Architecture,
}

impl Command {
    /// The command of a Fallow subcommand name. `check` is the v3 alias of
    /// `dead-code`.
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "dead-code" | "check" => Some(Self::DeadCode),
            "architecture" => Some(Self::Architecture),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::DeadCode => "dead-code",
            Self::Architecture => "architecture",
        }
    }

    fn flags(self) -> &'static [RuleFlag] {
        match self {
            Self::DeadCode => DEAD_CODE_FLAGS,
            Self::Architecture => ARCHITECTURE_FLAGS,
        }
    }
}

/// The v4 form of a list of v3 rule flags, written without `--`.
#[derive(Debug, PartialEq, Eq)]
pub struct RuleList {
    /// The command that takes the names. A dead-code list of architecture
    /// flags moves to `architecture`.
    pub command: Command,
    /// The v4 rule names, comma-separated.
    pub names: String,
}

/// Map v3 rule flags of `command` to the v4 rule names. An error names the
/// reason when no single v4 command can take the list.
pub fn rule_list(command: Command, flags: &[&str]) -> Result<RuleList, String> {
    let mut names: Vec<&str> = Vec::new();
    let mut architecture_flags = 0;
    for flag in flags {
        let Some(rule) = command.flags().iter().find(|rule| rule.flag == *flag) else {
            return Err(format!("`{flag}` is not a {} rule flag", command.name()));
        };
        if rule.architecture {
            architecture_flags += 1;
        }
        for name in rule.names {
            if !names.contains(name) {
                names.push(name);
            }
        }
    }
    let command = match command {
        Command::DeadCode if architecture_flags == flags.len() && !flags.is_empty() => {
            Command::Architecture
        }
        Command::DeadCode if architecture_flags > 0 => {
            return Err(
                "the list mixes dead-code and architecture rules. Version 4 runs them in two commands"
                    .to_owned(),
            );
        }
        command => command,
    };
    Ok(RuleList {
        command,
        names: names.join(","),
    })
}

/// Map a v3 analysis list to the v4 names: `dupes` becomes `duplication`
/// and `check` becomes `dead-code`.
pub fn analysis_list(list: &str) -> String {
    list.split(',')
        .map(|name| match name.trim() {
            "dupes" => "duplication",
            "check" => "dead-code",
            other => other,
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// The result of a command-line rewrite.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Rewrite {
    /// The new text, or `None` when nothing changed.
    pub text: Option<String>,
    /// Changes to the verdict of a migrated command.
    pub notices: Vec<String>,
    /// The Fallow invocations that the rewrite had to leave unchanged.
    pub skipped: Vec<String>,
}

#[derive(Clone, Copy)]
struct Token<'a> {
    /// The range of the word with its quotes.
    start: usize,
    end: usize,
    /// The word, without the quotes that [`unquote_names`] removed.
    text: &'a str,
    /// The length of one removed quote: 0 or 1.
    quote: usize,
}

impl Token<'_> {
    /// Replace the word and keep its quotes. A replacement of several words
    /// takes the place of the quotes too.
    fn replace(&self, new: String) -> Change {
        let words = new.contains(' ') && !self.text.contains(' ');
        let quote = if words { 0 } else { self.quote };
        (self.start + quote, self.end - quote, new)
    }

    /// Remove the word and the space before it.
    fn remove(&self, line: &str) -> Change {
        (line[..self.start].trim_end().len(), self.end, String::new())
    }

    /// The word without one enclosing pair of quotes.
    fn unquoted(&self) -> Option<&str> {
        let quote = self
            .text
            .chars()
            .next()
            .filter(|ch| matches!(ch, '\'' | '"'))?;
        let inner = self.text.strip_prefix(quote)?.strip_suffix(quote)?;
        (!inner.contains(quote)).then_some(inner)
    }
}

/// The open quote and the escape of a scan through a command line.
#[derive(Default)]
struct Quoting {
    quote: Option<u8>,
    escaped: bool,
}

impl Quoting {
    /// Whether the byte has no shell meaning of its own: a quote, a backslash,
    /// or text that one of them covers.
    fn covers(&mut self, byte: u8) -> bool {
        // A backslash at the end of a line does not join the next command.
        if std::mem::take(&mut self.escaped) && !matches!(byte, b'\n' | b'\r') {
            return true;
        }
        if byte == b'\\' && self.quote != Some(b'\'') {
            self.escaped = true;
            return true;
        }
        if let Some(open) = self.quote {
            self.quote = (byte != open).then_some(open);
            return true;
        }
        self.quote = matches!(byte, b'\'' | b'"').then_some(byte);
        self.quote.is_some()
    }
}

/// Split a command line into commands at `&&`, `||`, `;` and `|`, and each
/// command into words. A quoted part stays inside its word, so a flag name in
/// a longer quoted argument is not a flag. A redirection starts a new word. A
/// `#` at the start of a word ends the line: the rest is a comment.
fn commands(line: &str) -> Vec<Vec<Token<'_>>> {
    let mut out = vec![Vec::new()];
    let mut start = None::<usize>;
    let mut quoting = Quoting::default();
    for (index, &byte) in line.as_bytes().iter().enumerate() {
        if quoting.covers(byte) {
            start.get_or_insert(index);
            continue;
        }
        if byte == b'#' && start.is_none() {
            break;
        }
        // A line break ends a command, as in a script with several lines.
        let separator = matches!(byte, b';' | b'|' | b'&' | b'\n' | b'\r');
        if byte.is_ascii_whitespace() || separator {
            if let Some(from) = start.take() {
                push_token(&mut out, line, from, index);
            }
            if separator {
                out.push(Vec::new());
            }
            continue;
        }
        // `health>out.json` is a value and a redirection. `2>` is one word.
        if matches!(byte, b'<' | b'>')
            && let Some(from) = start.filter(|&from| is_value(&line[from..index]))
        {
            push_token(&mut out, line, from, index);
            start = None;
        }
        start.get_or_insert(index);
    }
    if let Some(from) = start {
        push_token(&mut out, line, from, line.len());
    }
    out.retain(|command| !command.is_empty());
    for command in &mut out {
        unquote_names(command);
    }
    out
}

/// Whether the text before a `<` or `>` is a word of its own, and not a file
/// descriptor, the first half of `>>` or a part of a `<dir>` placeholder.
fn is_value(text: &str) -> bool {
    !text.contains('<')
        && !text.ends_with('=')
        && !text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'>')
}

/// The shell removes the quotes of `"--only"` and `"fallow"`. Remove them
/// from options, the launcher and the command path. A quoted value keeps its
/// quotes, so an edit of the value keeps them too. A quoted path to Fallow is
/// also a value in the arguments of another program and in a list of paths.
fn unquote_names(tokens: &mut [Token<'_>]) {
    for token in tokens.iter_mut() {
        if token.unquoted().is_some_and(|text| text.starts_with('-')) {
            unquote(token);
        }
    }
    let Some(launcher) = tokens
        .iter()
        .position(|token| is_fallow(token.unquoted().unwrap_or(token.text)))
    else {
        return;
    };
    let alone = tokens[launcher + 1..]
        .iter()
        .all(|token| token.text == "\\");
    if alone || !command_position(&tokens[..launcher]) {
        return;
    }
    unquote(&mut tokens[launcher]);
    let mut from = launcher + 1;
    // `config baselines prune` is the longest command path.
    for _ in 0..3 {
        let Some(index) = first_word(&tokens[from..]) else {
            return;
        };
        unquote(&mut tokens[from + index]);
        from += index + 1;
    }
}

fn unquote(token: &mut Token<'_>) {
    let text = token.text;
    if token.unquoted().is_some() {
        token.text = &text[1..text.len() - 1];
        token.quote = 1;
    }
}

/// Text that the shell or the workflow changes before Fallow starts: a
/// variable, a command substitution, a `%NAME%` variable of Windows, or an
/// escaped space, which is a path separator in a Windows command.
fn expands(text: &str) -> bool {
    text.contains(['$', '`']) || escaped_space(text) || windows_variable(text)
}

fn escaped_space(text: &str) -> bool {
    text.as_bytes()
        .windows(2)
        .any(|pair| pair[0] == b'\\' && pair[1].is_ascii_whitespace())
}

fn windows_variable(text: &str) -> bool {
    let mut parts = text.split('%').skip(1).peekable();
    while let Some(name) = parts.next() {
        if parts.peek().is_some()
            && name.starts_with(|ch: char| ch.is_ascii_alphabetic() || ch == '_')
            && name
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        {
            return true;
        }
    }
    false
}

fn push_token<'a>(out: &mut [Vec<Token<'a>>], line: &'a str, start: usize, end: usize) {
    if let Some(command) = out.last_mut() {
        command.push(Token {
            start,
            end,
            text: &line[start..end],
            quote: 0,
        });
    }
}

/// Whether the words before `fallow` start it as a command: nothing, a
/// variable assignment, a shell word such as `exec` or `if`, or a package
/// runner such as `npx`, `pnpm exec`, `yarn dlx` or `bunx`, with its options.
fn command_position(prefix: &[Token<'_>]) -> bool {
    let words: Vec<&str> = prefix
        .iter()
        .map(|token| token.text)
        .skip_while(|word| {
            matches!(
                *word,
                "exec" | "command" | "time" | "if" | "then" | "else" | "do" | "!"
            ) || word.split_once('=').is_some_and(|(name, _)| {
                !name.is_empty()
                    && name
                        .chars()
                        .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
            })
        })
        .filter(|word| !word.starts_with('-'))
        .collect();
    matches!(
        words.as_slice(),
        [] | ["npx" | "bunx" | "pnpx" | "pnpm" | "yarn"]
            | ["pnpm" | "yarn", "exec" | "dlx"]
            | ["npm" | "bun", "exec" | "x"]
    )
}

/// Whether `fallow architecture` takes an option, by its name before `=`.
fn architecture_accepts(option: &str) -> bool {
    use clap::CommandFactory as _;
    static OPTIONS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    let options = OPTIONS.get_or_init(|| {
        let cli = crate::cli_args::Cli::command();
        let architecture = cli.find_subcommand("architecture").cloned();
        cli.get_arguments()
            .filter(|arg| arg.is_global_set())
            .chain(architecture.iter().flat_map(clap::Command::get_arguments))
            .flat_map(|arg| {
                let long = arg.get_long().map(|long| format!("--{long}"));
                let short = arg.get_short().map(|short| format!("-{short}"));
                let aliases = arg
                    .get_all_aliases()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|alias| format!("--{alias}"));
                long.into_iter()
                    .chain(short)
                    .chain(aliases)
                    .collect::<Vec<_>>()
            })
            .collect()
    });
    let name = option.split('=').next().unwrap_or(option);
    options.iter().any(|known| known == name)
}

/// Whether a launcher pins a fallow v3 package spec (such as `fallow@3`,
/// `fallow@3.59.1`, `fallow@^3`, or `@fallow-rs/fallow@3.59.1`).
fn is_v3_pinned_launcher(token: &str) -> bool {
    let name = token.rsplit(['/', '\\']).next().unwrap_or(token);
    let Some(spec) = name.strip_prefix("fallow@") else {
        return false;
    };
    let trimmed = spec.trim_start_matches(['^', '~', '=', 'v', 'V']);
    trimmed
        .strip_prefix('3')
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(['.', '-']))
}

/// Whether a token starts Fallow: `fallow`, a path that ends in `/fallow`,
/// or a package spec such as `fallow@3` or `@fallow-rs/fallow@3`. On Windows
/// the path can have backslashes and the name an extension.
fn is_fallow(token: &str) -> bool {
    let name = token.rsplit(['/', '\\']).next().unwrap_or(token);
    let stem = name.rsplit_once('.').map_or(name, |(stem, extension)| {
        let known = ["exe", "cmd", "ps1"]
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known));
        if known { stem } else { name }
    });
    stem == "fallow" || name.starts_with("fallow@")
}

const SUBCOMMANDS: &[&str] = &[
    "duplication",
    "dead-code",
    "check",
    "architecture",
    "dupes",
    "health",
    "audit",
    "fix",
    "security",
    "inspect",
    "flags",
    "explain",
    "setup",
    "config",
    "project",
    "help",
    "watch",
    "init",
    "migrate",
    "ci",
    "cloud",
    "coverage",
    "doctor",
    "feedback",
    "guard",
    "license",
    "mutation",
    "report",
    "schema",
    "similar-code",
    "telemetry",
    "trace",
    "viz",
];

/// One text change: replace `start..end` with `text`.
type Change = (usize, usize, String);

/// The text from the first to the last word.
fn invocation_text<'a>(line: &'a str, tokens: &[Token<'_>]) -> &'a str {
    let start = tokens.first().map_or(0, |token| token.start);
    let end = tokens.last().map_or(0, |token| token.end);
    &line[start..end]
}

/// Whether the words after `fallow` can select rules or analyses: a bare
/// run, `dead-code`, `check` or `architecture`.
fn selects(tokens: &[Token<'_>]) -> bool {
    tokens
        .iter()
        .find(|token| is_command(token.text))
        .is_none_or(|token| {
            Command::parse(token.text).is_some() || ANALYSIS_COMMANDS.contains(&token.text)
        })
}

/// Subcommands whose `--only` and `--skip` select analyses or baseline kinds.
/// `baselines` stands for `baselines prune`, which has no `--skip`.
const ANALYSIS_COMMANDS: &[&str] = &["audit", "review", "config", "baselines"];

/// The words before a bare `--`. The words after it are paths.
fn options_part<'a, 'b>(tokens: &'a [Token<'b>]) -> &'a [Token<'b>] {
    let end = tokens
        .iter()
        .position(|token| token.text == "--")
        .unwrap_or(tokens.len());
    &tokens[..end]
}

/// The literal root and optional config of each Fallow command.
pub(super) fn project_paths(script: &str) -> Vec<(String, Option<String>)> {
    let script = script.replace("\\\r\n", "").replace("\\\n", "");
    let mut paths = Vec::new();
    for tokens in script.lines().flat_map(commands) {
        let Some(start) = tokens.iter().position(|token| is_fallow(token.text)) else {
            continue;
        };
        if !command_position(&tokens[..start]) {
            continue;
        }
        let mut words = options_part(&tokens[start + 1..]).iter().map(|t| t.text);
        let mut root = None;
        let mut config = None;
        while let Some(word) = words.next() {
            let (flag, value) = word.split_once('=').map_or_else(
                || {
                    (
                        word,
                        if takes_value(word) {
                            words.next()
                        } else {
                            None
                        },
                    )
                },
                |(key, value)| (key, Some(value)),
            );
            let value = value.map(|s| s.trim_matches(['\'', '"']).to_owned());
            match flag {
                "--root" => root = value,
                "--config" | "-c" => config = value,
                _ => {}
            }
        }
        paths.push((root.unwrap_or_else(|| ".".into()), config));
    }
    paths
}

fn requests(script: &str, selected: impl Fn(&[Token<'_>]) -> bool) -> bool {
    find_request(script, |args| selected(args).then_some(())).is_some()
}

fn find_request<T>(script: &str, find: impl Fn(&[Token<'_>]) -> Option<T>) -> Option<T> {
    let script = script.replace("\\\r\n", "").replace("\\\n", "");
    script.lines().find_map(|line| {
        commands(line).into_iter().find_map(|tokens| {
            let start = tokens.iter().position(|token| is_fallow(token.text))?;
            command_position(&tokens[..start])
                .then(|| find(options_part(&tokens[start + 1..])))
                .flatten()
        })
    })
}

/// The duplication threshold option of a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Threshold {
    /// The run uses the project config.
    Set,
    /// The run selects its own config file.
    OtherConfig,
    /// `--threshold 0` turned the gate off in v3.
    Zero,
    /// `--dupes-threshold` of a bare run. V4 has no such option.
    Removed,
}

pub(super) fn duplication_threshold(script: &str) -> Option<Threshold> {
    if !script.contains("threshold") {
        return None;
    }
    find_request(script, |args| {
        let option = |names: &[&str]| {
            args.iter().enumerate().find_map(|(index, token)| {
                let (name, value) = token.text.split_once('=').unzip();
                names
                    .contains(&name.unwrap_or(token.text))
                    .then(|| value.or_else(|| args.get(index + 1).map(|next| next.text)))
                    .flatten()
            })
        };
        match first_subcommand(args).map(|at| args[at].text) {
            None => option(&["--dupes-threshold"]).map(|_| Threshold::Removed),
            Some("dupes" | "duplication") => option(&["--threshold"]).map(|value| {
                if !arms_threshold(value) {
                    Threshold::Zero
                } else if option(&["--config", "-c"]).is_some() {
                    Threshold::OtherConfig
                } else {
                    Threshold::Set
                }
            }),
            Some(_) => None,
        }
    })
}

/// Valid v3 bare duplication override flags removed in v4 and their config keys.
const BARE_DUPLICATION_OVERRIDES: &[(&str, &str)] = &[
    ("--dupes-mode", "duplication.mode"),
    ("--dupes-near", "duplication.near: true"),
    ("--dupes-min-tokens", "duplication.minTokens"),
    ("--dupes-min-lines", "duplication.minLines"),
    ("--dupes-min-occurrences", "duplication.minOccurrences"),
    ("--dupes-skip-local", "duplication.skipLocal: true"),
    ("--dupes-cross-language", "duplication.crossLanguage: true"),
    ("--dupes-ignore-imports", "duplication.ignoreImports: true"),
    (
        "--dupes-no-ignore-imports",
        "duplication.ignoreImports: false",
    ),
    (
        "--dupes-ignore-symlinks",
        "duplication.ignoreSymlinks: true",
    ),
    (
        "--dupes-no-ignore-symlinks",
        "duplication.ignoreSymlinks: false",
    ),
];

/// Return actionable config migration notes for removed v3 bare duplication
/// override flags (`--dupes-mode`, `--dupes-min-tokens`, `--dupes-min-lines`,
/// `--dupes-no-ignore-symlinks`, `--dupes-ignore-imports`).
pub(super) fn bare_duplication_override_notes(script: &str) -> Vec<String> {
    if !script.contains("--dupes-") {
        return Vec::new();
    }
    let script = script.replace("\\\r\n", "").replace("\\\n", "");
    let mut seen: Vec<(&str, &str)> = Vec::new();
    for line in script.lines() {
        for tokens in commands(line) {
            let Some(start) = tokens.iter().position(|token| is_fallow(token.text)) else {
                continue;
            };
            if !command_position(&tokens[..start]) {
                continue;
            }
            let args = options_part(&tokens[start + 1..]);
            if first_subcommand(args).is_some() {
                continue;
            }
            for token in args {
                let flag = token.text.split('=').next().unwrap_or(token.text);
                if let Some(&entry) = BARE_DUPLICATION_OVERRIDES
                    .iter()
                    .find(|(name, _)| *name == flag)
                    && !seen.contains(&entry)
                {
                    seen.push(entry);
                }
            }
        }
    }
    seen.into_iter()
        .map(|(flag, setting)| {
            format!(
                "V4 has no `{flag}` option on combined runs. Set `{setting}` in the config and remove `{flag}` from this command."
            )
        })
        .collect()
}

/// Whether a threshold value gates the run. A variable can hold a number.
pub(super) fn arms_threshold(value: &str) -> bool {
    value.trim_matches(['"', '\'']).parse() != Ok(0.0)
}

pub(super) fn selects_coverage(script: &str) -> bool {
    script.contains("--coverage-gaps")
        && requests(script, |args| {
            args.iter().any(|token| token.text == "--coverage-gaps")
        })
}

/// Recognize a literal selection, including a script already using v4 flags.
pub(super) fn selects_private_leak(script: &str) -> bool {
    script.contains("private-type-leak")
        && requests(script, |args| {
            args.iter().enumerate().any(|(i, token)| {
                let item = token.text;
                if item == "--private-type-leaks" {
                    return true;
                }
                let value = if item == "--only-rules" {
                    args.get(i + 1).map(|next| next.text)
                } else {
                    item.strip_prefix("--only-rules=")
                };
                value.is_some_and(private_leak_list)
            })
        })
}

pub(super) fn private_leak_list(value: &str) -> bool {
    value
        .trim_matches(['\'', '"'])
        .split(',')
        .any(|name| matches!(name.trim(), "private-type-leak" | "private-type-leaks"))
}

/// The changes for one Fallow invocation in `tokens` after the launcher.
fn invocation_changes(
    line: &str,
    tokens: &[Token<'_>],
    preserve: bool,
) -> Result<Vec<Change>, String> {
    let tokens = options_part(tokens);
    let mut changes = renamed_names(line, tokens, preserve)?;
    for change in selection_changes(line, tokens)? {
        // A selected architecture rule can change the target of `check`.
        changes.retain(|edit| edit.0 != change.0);
        changes.push(change);
    }
    Ok(changes)
}

fn migrate_agent_harness(tokens: &[Token<'_>], changes: &mut Vec<Change>) -> Result<(), String> {
    let Some(mut index) = first_subcommand(tokens) else {
        return Ok(());
    };
    if tokens[index].text == "setup" {
        let Some(child) = first_word(&tokens[index + 1..]) else {
            return Ok(());
        };
        index += child + 1;
    }
    if tokens[index].text != "agent" {
        return Ok(());
    }
    let tail = &tokens[index + 1..];
    let Some(action) = first_word(tail) else {
        return Ok(());
    };
    if !matches!(tail[action].text, "install" | "uninstall") {
        return Ok(());
    }
    let mut args = tail[action + 1..].iter();
    while let Some(token) = args.next() {
        let (end, value) = if token.text == "--harness" {
            let Some(next) = args.next() else { break };
            (next.end - next.quote, next.text)
        } else if let Some(value) = token.text.strip_prefix("--harness=") {
            (token.end - token.quote, value)
        } else {
            continue;
        };
        if value.contains(['$', '%', '`', '{', '*', '?']) {
            return Err(
                "uses a variable or dynamic `--harness` value. Replace `cursor` with `grok`"
                    .to_owned(),
            );
        }
        let mut start = end - value.len();
        for part in value.split(',') {
            let name = part.trim_matches(['\'', '"']);
            if name == "cursor" {
                let offset = start + part.find(name).unwrap_or_default();
                changes.push((offset, offset + name.len(), "grok".to_owned()));
            }
            start += part.len() + 1;
        }
    }
    Ok(())
}

fn is_command(word: &str) -> bool {
    SUBCOMMANDS.contains(&word) || paths::lookup(word).is_some()
}

fn unsupported_decision_option<'a>(tokens: &[Token<'a>]) -> Option<&'a str> {
    let mut args = tokens.iter();
    while let Some(arg) = args.next() {
        let flag = arg.text.split('=').next().unwrap_or_default();
        if !matches!(flag, "--summary" | "--no-findings-gate") && !paths::decision_option(flag) {
            return Some(arg.text);
        }
        if takes_value(arg.text) || arg.text == "--max-decisions" {
            args.next();
        }
    }
    None
}

fn is_audit(tokens: &[Token<'_>]) -> bool {
    first_subcommand(tokens).is_some_and(|index| tokens[index].text == "audit")
}

fn is_dead_code(tokens: &[Token<'_>]) -> bool {
    first_subcommand(tokens)
        .is_some_and(|index| matches!(tokens[index].text, "dead-code" | "check"))
}

fn explicit_audit_policy(tokens: &[Token<'_>]) -> Option<bool> {
    tokens.iter().find_map(|token| match token.text {
        "--fail-on-warnings" | "--fail-on-findings" => Some(true),
        "--no-fail-on-warnings" | "--no-fail-on-findings" => Some(false),
        _ => None,
    })
}

/// An explicit format takes precedence over the SARIF default of `--ci`.
fn ci_output_flags(tokens: &[Token<'_>]) -> &'static str {
    let format = tokens.iter().any(|token| {
        token.text == "--format"
            || token.text.starts_with("--format=")
            || token.text.starts_with("-f")
    });
    let quiet = tokens
        .iter()
        .any(|token| matches!(token.text, "-q" | "--quiet"));
    match (format, quiet) {
        (false, false) => "--format sarif --quiet",
        (false, true) => "--format sarif",
        (true, false) => "--quiet",
        (true, true) => "",
    }
}

pub(super) const SUMMARY_NOTE: &str = "Check the output format. With `--summary`, v4 exits 2 for formats other than human and JSON, including SARIF, CodeClimate, GitHub annotations, GitHub summary and review formats. Keep the flag for security in human or JSON output and for other human analyses except flags and audit";

/// An explicit format overrides the SARIF default of `--ci`.
fn summary_format<'a>(tokens: &[Token<'a>]) -> &'a str {
    output_format(tokens.iter().map(|token| token.text))
}

fn output_format<'a>(words: impl Iterator<Item = &'a str>) -> &'a str {
    let mut words = words.peekable();
    let mut format = None;
    let mut ci = false;
    while let Some(word) = words.next() {
        ci |= word == "--ci";
        let short = word.strip_prefix('-').map(|s| s.trim_start_matches('q'));
        if matches!(word, "--format" | "--output") || short == Some("f") {
            format = words.peek().copied();
        } else if let Some(value) = word
            .strip_prefix("--format=")
            .or_else(|| word.strip_prefix("--output="))
            .or_else(|| short.and_then(|s| s.strip_prefix('f')))
        {
            format = Some(value.trim_start_matches('='));
        }
    }
    if let Some(value) = format {
        value.trim_matches(['\'', '"'])
    } else if ci {
        "sarif"
    } else {
        "human"
    }
}

enum SummaryAction {
    Keep,
    Remove,
    Mixed,
}

/// Keep the option only where 3.59 returned counts.
fn summary_action(tokens: &[Token<'_>]) -> SummaryAction {
    if !tokens.iter().any(|token| token.text == "--summary") {
        return SummaryAction::Keep;
    }
    let command = first_subcommand(tokens).map(|i| tokens[i].text);
    let grouped = tokens
        .iter()
        .any(|token| token.text == "--group-by" || token.text.starts_with("--group-by="));
    match (command, summary_format(tokens)) {
        (Some("security"), "human" | "json") | (Some("health"), "human") => SummaryAction::Keep,
        (None, "human") if grouped => SummaryAction::Mixed,
        (
            None | Some("dead-code" | "check" | "architecture" | "dupes" | "duplication"),
            "human",
        ) if !grouped => SummaryAction::Keep,
        _ => SummaryAction::Remove,
    }
}

fn summary_changes(line: &str, tokens: &[Token<'_>]) -> Vec<Change> {
    // The option migration owns the edit and the notice for these reports.
    if !matches!(summary_action(tokens), SummaryAction::Remove)
        || unread_args::target(tokens)
            .is_some_and(|target| target.classify("--summary", false).is_some())
    {
        return Vec::new();
    }
    tokens
        .iter()
        .filter(|token| token.text == "--summary")
        .map(|token| {
            (
                line[..token.start].trim_end().len(),
                token.end,
                String::new(),
            )
        })
        .collect()
}

/// Parse quoted selector values exactly as in the argument rewrite. An
/// unresolved extra list cannot cancel a literal dead-code selection.
pub(super) fn expand_wrapper_selection(list: &str, extra: &str) -> bool {
    use super::analysis_selection::Selection;
    let parts = commands(extra);
    let mut words = vec![list];
    if let [tokens] = parts.as_slice() {
        words.extend(options_part(tokens).iter().map(|token| token.text));
    }
    Selection::parse(&words)
        .or_else(|| Selection::parse(&[list]))
        .is_some_and(|selection| selection.architecture_change().is_some())
}

pub(super) struct WrapperArgsResult {
    pub value: String,
    pub notices: Vec<String>,
    pub skips_readers: bool,
    pub audit_brief: bool,
}

/// Whether the report mode in the extra arguments ignored the type-aware switch
/// of the wrapper in version 3 and makes it invalid in version 4. The wrappers
/// never forward the switch to `security` and `duplication`.
pub(super) fn wrapper_rejects_type_aware(command: &str, args: &str) -> bool {
    use super::unread::{Migration, Target};
    let line = format!("{command} {args}");
    let parts = commands(&line);
    let [words] = parts.as_slice() else {
        return false;
    };
    unread_args::target(options_part(words)).is_some_and(|target| {
        !matches!(
            target,
            Target::Security | Target::Duplication | Target::WithoutReader(_)
        ) && ["--type-aware", "--no-type-aware"]
            .iter()
            .all(|flag| target.classify(flag, false) == Some(Migration::Remove))
    })
}

/// The CI wrappers select JSON and own the command name. Only edit arguments.
pub(super) fn wrapper_args(
    command: &str,
    selection: &str,
    args: &str,
) -> Result<WrapperArgsResult, String> {
    let prefix = format!("{command} {selection} --format json");
    let line = format!("{prefix} {args}");
    let parts = commands(&line);
    let [words] = parts.as_slice() else {
        return Err("Check the wrapper arguments by hand.".to_owned());
    };
    let tokens = options_part(words);
    let mut changes = summary_changes(&line, tokens);
    let expand_notice = if command.is_empty() || command == "audit" {
        let (inputs, extra) =
            tokens.split_at(tokens.partition_point(|token| token.start < prefix.len()));
        let expand =
            command.is_empty() && expands_architecture(tokens) && !expands_architecture(inputs);
        changes.extend(analysis_option_changes(extra, expand));
        if command == "audit" {
            changes.extend(dupes_baseline_changes(extra));
        }
        expand
    } else {
        if matches!(command, "dead-code" | "check") {
            let extra = &tokens[tokens.partition_point(|token| token.start < prefix.len())..];
            changes.extend(include_dupes_changes(extra));
        }
        false
    };
    let mut notices = unread_args::check_from(&line, tokens, prefix.len(), &mut changes)?;
    if matches!(command, "dupes" | "duplication") {
        let extra = &tokens[tokens.partition_point(|token| token.start < prefix.len())..];
        let (mode_edits, mode_notices) = duplication_mode_changes(extra);
        changes.extend(mode_edits);
        notices.extend(mode_notices);
    }
    if expand_notice {
        notices.push(super::unread::ARCHITECTURE_NOTICE.to_owned());
    }
    let target = unread_args::target(tokens);
    let skips_readers = matches!(target, Some(super::unread::Target::WithoutReader(_)));
    let audit_brief = target.is_some_and(super::unread::Target::is_audit_brief);
    let text = apply_command_changes(&line, changes).unwrap_or(line);
    Ok(WrapperArgsResult {
        value: text[prefix.len()..].trim_start().to_owned(),
        notices,
        skips_readers,
        audit_brief,
    })
}

const WEAK_MODE_NOTICE: &str = "`--mode weak` was removed in v4. Replace it with `--mode exact` and set `duplication.normalization.ignoreStringValues: true` in the Fallow config.";
const SEMANTIC_MODE_NOTICE: &str = "`--mode semantic` rewrote to `--mode loose`, which defaults `consistentIdentifiers` to `true` in v4. Set `duplication.normalization.consistentIdentifiers: false` in the Fallow config to keep v3 matches.";

fn is_duplication(tokens: &[Token<'_>]) -> bool {
    matches!(
        first_subcommand(tokens).map(|index| tokens[index].text),
        Some("dupes" | "duplication")
    )
}

fn duplication_mode_changes(tokens: &[Token<'_>]) -> (Vec<Change>, Vec<String>) {
    let mut changes = Vec::new();
    let mut saw_weak = false;
    let mut saw_semantic = false;
    let mut index = 0;
    while index < tokens.len() {
        let token = &tokens[index];
        if let Some(value) = token.text.strip_prefix("--mode=") {
            match value.to_ascii_lowercase().as_str() {
                "strict" | "mild" => changes.push(token.replace("--mode=exact".to_owned())),
                "semantic" => {
                    changes.push(token.replace("--mode=loose".to_owned()));
                    saw_semantic = true;
                }
                "weak" => saw_weak = true,
                _ => {}
            }
        } else if token.text == "--mode"
            && let Some(next) = tokens.get(index + 1)
        {
            match next.text.to_ascii_lowercase().as_str() {
                "strict" | "mild" => changes.push(next.replace("exact".to_owned())),
                "semantic" => {
                    changes.push(next.replace("loose".to_owned()));
                    saw_semantic = true;
                }
                "weak" => saw_weak = true,
                _ => {}
            }
            index += 1;
        }
        index += 1;
    }
    let mut notices = Vec::new();
    if saw_weak {
        notices.push(WEAK_MODE_NOTICE.to_owned());
    }
    if saw_semantic {
        notices.push(SEMANTIC_MODE_NOTICE.to_owned());
    }
    (changes, notices)
}

fn include_dupes_args<'a, 'b>(tokens: &'a [Token<'b>]) -> &'a [Token<'b>] {
    if is_dead_code(tokens) { tokens } else { &[] }
}

fn include_dupes_changes(tokens: &[Token<'_>]) -> Vec<Change> {
    tokens
        .iter()
        .filter(|token| token.text == "--include-dupes")
        .map(|token| token.replace("--include-duplication".to_owned()))
        .collect()
}

fn dupes_baseline_changes(tokens: &[Token<'_>]) -> Vec<Change> {
    tokens
        .iter()
        .filter_map(|token| {
            let (flag, rest) = token
                .text
                .split_at(token.text.find('=').unwrap_or(token.text.len()));
            (flag == "--dupes-baseline")
                .then(|| token.replace(format!("--duplication-baseline{rest}")))
        })
        .collect()
}

/// The words in which `--dupes-baseline` belongs to `audit`, `review`,
/// `baselines prune` or `config baselines prune`.
fn dupes_baseline_args<'a, 'b>(tokens: &'a [Token<'b>]) -> &'a [Token<'b>] {
    dupes_baseline_subcommand_end(tokens).map_or(&[], |index| &tokens[index + 1..])
}

fn dupes_baseline_subcommand_end(tokens: &[Token<'_>]) -> Option<usize> {
    let index = first_subcommand(tokens)?;
    let tail = &tokens[index + 1..];
    match tokens[index].text {
        "audit" | "review" => Some(index),
        "baselines" => first_word(tail)
            .filter(|&pos| tail[pos].text == "prune")
            .map(|pos| index + 1 + pos),
        "config" => {
            let baselines = first_word(tail).filter(|&pos| tail[pos].text == "baselines")?;
            let after_baselines = &tail[baselines + 1..];
            first_word(after_baselines)
                .filter(|&pos| after_baselines[pos].text == "prune")
                .map(|pos| index + 1 + baselines + 1 + pos)
        }
        _ => None,
    }
}

fn renamed_flags(line: &str, tokens: &[Token<'_>], preserve: bool) -> Vec<Change> {
    let audit = is_audit(tokens);
    let policy = explicit_audit_policy(tokens);
    // Version 3.59 keeps the v3 verdict for `--ci`. Pin the warning policy
    // once, even if the command also contains `--fail-on-issues`.
    let drop_issues =
        audit && (preserve || policy.is_some() || tokens.iter().any(|token| token.text == "--ci"));
    let mut changes = summary_changes(line, tokens);
    changes.extend(dupes_baseline_changes(dupes_baseline_args(tokens)));
    changes.extend(include_dupes_changes(include_dupes_args(tokens)));
    if is_duplication(tokens) {
        changes.extend(duplication_mode_changes(tokens).0);
    }
    for token in tokens {
        let (flag, rest) = token
            .text
            .split_at(token.text.find('=').unwrap_or(token.text.len()));
        let replacement = match flag {
            "--fail-on-issues" if drop_issues => "",
            "--ci" if audit && (preserve || policy == Some(false)) => ci_output_flags(tokens),
            "--ci" if audit && policy.is_none() => "--ci --fail-on-findings",
            "--fail-on-issues" => "--fail-on-findings",
            "--fail-on-warnings" if audit => "--fail-on-findings",
            "--no-fail-on-warnings" if audit => "--no-fail-on-findings",
            _ => continue,
        };
        changes.push(if replacement.is_empty() {
            token.remove(line)
        } else {
            token.replace(format!("{replacement}{rest}"))
        });
    }
    changes
}

/// Locate the first command before looking for section flags. A file named
/// like a command after a different command must stay a file.
fn renamed_names(line: &str, tokens: &[Token<'_>], preserve: bool) -> Result<Vec<Change>, String> {
    let mut changes = renamed_flags(line, tokens, preserve);
    let Some(mut index) = first_subcommand(tokens) else {
        return Ok(changes);
    };
    let help = tokens[index].text == "help";
    index += usize::from(help);
    let Some(token) = tokens.get(index) else {
        return Ok(changes);
    };
    let Some(row) = paths::lookup(token.text) else {
        return Ok(changes);
    };
    let tail = &tokens[index + 1..];
    if row.kind == paths::Kind::PathToFlag {
        let prefix = &tokens[..index - usize::from(help)];
        if let Some(arg) =
            unsupported_decision_option(prefix).or_else(|| unsupported_decision_option(tail))
        {
            return Err(format!(
                "Replace `fallow {}` by hand. Check `{arg}` before you use `fallow {}`.",
                invocation_text(line, tokens),
                row.new
            ));
        }
    }
    let child = first_word(tail).map(|pos| tail[pos].text);
    if paths::preserved(row, child) || (help && token.text == "config") {
        return Ok(changes);
    }
    let args: Vec<_> = tail.iter().map(|arg| arg.text).collect();
    let views = paths::views(row, &args);
    if !row.rewrite || views.len() > 1 {
        let prefix = tokens[..index].iter().map(|t| t.text);
        let commands = views
            .iter()
            .map(|view| {
                let suffix = args
                    .iter()
                    .copied()
                    .filter(|arg| paths::keep_argument(view, arg));
                let words = prefix
                    .clone()
                    .chain([view.new])
                    .chain(suffix)
                    .collect::<Vec<_>>()
                    .join(" ");
                format!("`fallow {words}`")
            })
            .collect::<Vec<_>>()
            .join(" and ");
        return Err(format!(
            "Replace `fallow {}` by hand. {}",
            invocation_text(line, tokens),
            row.advice(&commands)
        ));
    }
    if let Some(pos) = first_word(tail)
        && let Some(new) = row.child(tail[pos].text)
        && new != tail[pos].text
    {
        changes.push(tail[pos].replace(new.to_owned()));
    }
    let view = views[0];
    if view.kind == paths::Kind::FlagToPath {
        for arg in tail.iter().filter(|arg| paths::section(arg.text).is_some()) {
            changes.push((line[..arg.start].trim_end().len(), arg.end, String::new()));
        }
    }
    let target = if help {
        view.new.split(" --").next().unwrap_or(view.new)
    } else {
        view.new
    };
    // The old command can already have an option that the new path contains.
    let target = target
        .split(' ')
        .filter(|word| !word.starts_with('-') || !tokens.iter().any(|token| token.text == *word))
        .collect::<Vec<_>>()
        .join(" ");
    changes.push(token.replace(target));
    Ok(changes)
}

/// The index of the subcommand. A subcommand name right after `--only` or
/// `--skip` is an analysis.
fn first_subcommand(tokens: &[Token<'_>]) -> Option<usize> {
    first_word(tokens).filter(|index| is_command(tokens[*index].text))
}

fn first_word(tokens: &[Token<'_>]) -> Option<usize> {
    let mut index = 0;
    while index < tokens.len() {
        let text = tokens[index].text;
        if !text.starts_with('-') {
            return Some(index);
        }
        // The word after an option that takes a value is that value, as in
        // `fallow --root dupes`.
        index += if takes_value(text) { 2 } else { 1 };
    }
    None
}

/// Whether a global option takes its value from the next word.
fn takes_value(word: &str) -> bool {
    use clap::CommandFactory as _;
    static OPTIONS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    // These options take a value on one or both CLI versions even when not top-level.
    if matches!(
        word,
        "--only"
            | "--skip"
            | "--for"
            | "--mutation-report"
            | "--dupes-baseline"
            | "--dupes-mode"
            | "--dupes-min-tokens"
            | "--dupes-min-lines"
            | "--dupes-min-occurrences"
            | "--dupes-threshold"
            | "--duplication-baseline"
            | "--health-baseline"
            | "--dead-code-baseline"
    ) {
        return true;
    }
    if !word.starts_with('-') || word.contains('=') {
        return false;
    }
    let options = OPTIONS.get_or_init(|| {
        crate::cli_args::Cli::command()
            .get_arguments()
            .filter(|arg| arg.get_action().takes_values())
            .flat_map(|arg| {
                let long = arg.get_long().map(|long| format!("--{long}"));
                let short = arg.get_short().map(|short| format!("-{short}"));
                let aliases = arg
                    .get_all_aliases()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|alias| format!("--{alias}"));
                long.into_iter()
                    .chain(short)
                    .chain(aliases)
                    .collect::<Vec<_>>()
            })
            .collect()
    });
    if word.starts_with("--") {
        return options.iter().any(|known| known == word);
    }
    let mut shorts = word.chars().skip(1);
    while let Some(short) = shorts.next() {
        if options.iter().any(|option| {
            option
                .strip_prefix('-')
                .is_some_and(|s| s.starts_with(short))
        }) {
            return shorts.next().is_none();
        }
    }
    false
}

/// Keep the same path advice for invocations that contain shell variables.
pub(super) fn path_hints(line: &str) -> Vec<String> {
    let mut hints = Vec::new();
    for tokens in commands(line) {
        let Some(launcher) = tokens.iter().position(|token| is_fallow(token.text)) else {
            continue;
        };
        let args = options_part(&tokens[launcher + 1..]);
        let Some(index) = first_subcommand(args) else {
            continue;
        };
        let Some(row) = paths::lookup(args[index].text) else {
            continue;
        };
        let tail = &args[index + 1..];
        let child = first_word(tail).map(|pos| tail[pos].text);
        if paths::preserved(row, child) {
            continue;
        }
        let words: Vec<_> = tail.iter().map(|arg| arg.text).collect();
        for view in paths::views(row, &words) {
            let suffix = child
                .and_then(|name| view.child(name))
                .map(|name| format!(" {name}"))
                .unwrap_or_default();
            hints.push(view.advice(&format!("`fallow {}{suffix}`", view.new)));
        }
    }
    hints
}

/// The rule and analysis selection changes of one invocation.
fn selection_changes(line: &str, tokens: &[Token<'_>]) -> Result<Vec<Change>, String> {
    let Some(index) = first_subcommand(tokens) else {
        return Ok(analysis_option_changes(tokens, true));
    };
    let name = tokens[index];
    if ANALYSIS_COMMANDS.contains(&name.text) {
        return Ok(analysis_option_changes(&tokens[index + 1..], false));
    }
    let Some(command) = Command::parse(name.text) else {
        return Ok(Vec::new());
    };
    let rest = &tokens[index + 1..];
    if rest.iter().any(|token| {
        token.text.starts_with("--only-rules") || token.text.starts_with("--skip-rules")
    }) {
        return Ok(Vec::new());
    }
    let flags: Vec<Token<'_>> = rest
        .iter()
        .copied()
        .filter(|token| {
            token
                .text
                .strip_prefix("--")
                .is_some_and(|flag| command.flags().iter().any(|rule| rule.flag == flag))
        })
        .collect();
    let mut changes = Vec::new();
    let flag_names: Vec<&str> = flags.iter().map(|token| &token.text[2..]).collect();
    let target = if flags.is_empty() {
        command
    } else {
        let list = rule_list(command, &flag_names)
            .map_err(|reason| format!("`{}`: {reason}", invocation_text(line, tokens)))?;
        let first = flags[0];
        changes.push(first.replace(format!("--only-rules {}", list.names)));
        for token in &flags[1..] {
            let start = line[..token.start].trim_end().len();
            changes.push((start, token.end, String::new()));
        }
        if list.command != command {
            let removed: Vec<usize> = flags.iter().map(|token| token.start).collect();
            if let Some(option) = rest.iter().find(|token| {
                token.text.starts_with('-')
                    && !removed.contains(&token.start)
                    && !architecture_accepts(token.text)
            }) {
                return Err(format!(
                    "`{}`: the rules move to `fallow architecture`, which has no `{}` option",
                    invocation_text(line, tokens),
                    option.text
                ));
            }
        }
        list.command
    };
    if target.name() != name.text {
        changes.push(name.replace(target.name().to_owned()));
    }
    Ok(changes)
}

fn expands_architecture(tokens: &[Token<'_>]) -> bool {
    let words = tokens.iter().map(|t| t.text).collect::<Vec<_>>();
    super::unread::architecture_change(&words).is_some()
}

/// Preserve the version 3 graph selection once across repeated lists.
fn analysis_option_changes(tokens: &[Token<'_>], bare: bool) -> Vec<Change> {
    use super::analysis_selection::selector;
    let mut expand = bare && expands_architecture(tokens);
    let mut changes = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        let (flag, inline) = token
            .text
            .split_once('=')
            .map_or((token.text, None), |(f, v)| (f, Some(v)));
        let Some(new) = selector(flag) else { continue };
        let (target, value) = if let Some(value) = inline {
            (token, value)
        } else {
            if new != flag {
                changes.push(token.replace(new.to_owned()));
            }
            let Some(value) = tokens.get(index + 1) else {
                continue;
            };
            (value, value.text)
        };
        let raw = value.trim_matches(['\'', '"']);
        let mut mapped = analysis_list(raw);
        if expand && mapped.split(',').any(|name| name == "dead-code") {
            mapped.push_str(",architecture");
            expand = false;
        }
        let value = value.replacen(raw, &mapped, 1);
        let replacement = if inline.is_some() {
            format!("{new}={value}")
        } else {
            value
        };
        if replacement != target.text {
            changes.push(target.replace(replacement));
        }
    }
    changes
}

/// Whether the command starts from a variable, as in `$FALLOW dead-code`,
/// and the arguments need a manual check for the v4 migration.
fn variable_launcher_with_old_flags(line: &str, tokens: &[Token<'_>], preserve: bool) -> bool {
    let Some(launcher) = tokens.iter().position(|token| token.text.starts_with('$')) else {
        return false;
    };
    let args = options_part(&tokens[launcher + 1..]);
    command_position(&tokens[..launcher])
        && invocation_changes(line, args, preserve).is_ok_and(|mut changes| {
            unread_args::check(line, args, &mut changes).is_err() || !changes.is_empty()
        })
}

/// Whether a package-manager call passes old Fallow flags after `--`, as in
/// `npm run lint -- --unused-exports`.
fn forwards_old_flags(tokens: &[Token<'_>]) -> bool {
    let Some(first) = tokens.first() else {
        return false;
    };
    if !matches!(first.text, "npm" | "pnpm" | "yarn" | "bun") {
        return false;
    }
    let Some(separator) = tokens.iter().position(|token| token.text == "--") else {
        return false;
    };
    tokens[separator + 1..].iter().any(|token| {
        let flag = token.text.split('=').next().unwrap_or(token.text);
        matches!(flag, "--only" | "--skip")
            || flag.strip_prefix("--").is_some_and(|name| {
                DEAD_CODE_FLAGS
                    .iter()
                    .chain(ARCHITECTURE_FLAGS)
                    .any(|rule| rule.flag == name)
            })
    })
}

fn audit_notices(options: &[Token<'_>], preserve: bool, notices: &mut Vec<String>) {
    if preserve || !is_audit(options) || explicit_audit_policy(options).is_some() {
        return;
    }
    for arg in options {
        if matches!(arg.text, "--ci" | "--fail-on-issues") {
            notices.push(format!(
                "The v3 audit ignored warning promotion from `{}`. The migrated command fails on counted warnings. Use --preserve-v3-defaults to keep the v3 verdict.",
                arg.text
            ));
        }
    }
}

/// Preview the default rewrite for one command.
pub fn rewrite_command(line: &str) -> Rewrite {
    rewrite_command_inner(line, quoted_commands::Mode::default())
}

/// Rewrite each Fallow invocation for `fallow migrate v4`, including v4 health
/// gate notes and `--preserve-v3-defaults` `--no-findings-gate` rewrites.
pub(super) fn rewrite_command_for_migration(line: &str, preserve: bool) -> Rewrite {
    rewrite_command_inner(line, quoted_commands::Mode::gates(preserve))
}

fn check_invocation(
    line: &str,
    invocation: &str,
    args: &[Token<'_>],
    edits: &mut Result<Vec<Change>, String>,
    variable: bool,
    expanded: bool,
) -> Result<Vec<String>, String> {
    let mut removals = Vec::new();
    if let Ok(changes) = edits {
        let options = options_part(args);
        removals = unread_args::check(line, options, changes)
            .map_err(|reason| format!("`{invocation}`: {reason}"))?;
        migrate_agent_harness(options, changes)
            .map_err(|reason| format!("`{invocation}` {reason}"))?;
    }
    let renames = edits.as_ref().map_or(true, |found| !found.is_empty());
    let edited = edits.as_ref().is_ok_and(|found| !found.is_empty());
    if (variable && (selects(args) || renames || unread_args::dynamic_mode(args)))
        || (expanded && edited)
    {
        return Err(variable_notice(invocation, args));
    }
    Ok(removals)
}

#[path = "unread_args.rs"]
pub mod unread_args;

#[path = "command_notes.rs"]
pub(super) mod command_notes;

#[path = "quoted_commands.rs"]
pub(super) mod quoted_commands;
pub use quoted_commands::removed_command_lines;

fn invocation_launcher(
    line: &str,
    tokens: &[Token<'_>],
    invocation: &str,
    continued: bool,
    preserve: bool,
) -> Result<Option<usize>, String> {
    if forwards_old_flags(tokens) {
        return Err(format!(
            "`{invocation}` passes Fallow flags to a script after `--`. Rewrite the script and the flags by hand"
        ));
    }
    let Some(launcher) = tokens.iter().position(|token| is_fallow(token.text)) else {
        if variable_launcher_with_old_flags(line, tokens, preserve) {
            return Err(format!(
                "`{invocation}` starts the command from a variable. Check the flags by hand"
            ));
        }
        return Ok(None);
    };
    if continued {
        return Err(format!(
            "`{invocation}` continues on the next line. Check its flags by hand"
        ));
    }
    Ok(Some(launcher))
}

fn manual_skip_reason(invocation: &str, launcher: &str, args: &[Token<'_>]) -> Option<String> {
    let options = options_part(args);
    if matches!(summary_action(options), SummaryAction::Mixed) {
        return Some(format!(
            "`{invocation}` mixes grouped findings for dead code with counts for health in 3.59. No single v4 command keeps both. Run the analyses separately or remove `--summary` to show all findings"
        ));
    }
    if is_v3_pinned_launcher(launcher)
        && !include_dupes_changes(include_dupes_args(options)).is_empty()
    {
        return Some(format!(
            "`{invocation}` pins fallow v3, which does not accept `--include-duplication`. Upgrade the pinned package to v4, then replace `--include-dupes` with `--include-duplication`"
        ));
    }
    None
}

fn rewrite_command_inner(line: &str, mode: quoted_commands::Mode) -> Rewrite {
    let mut changes: Vec<Change> = Vec::new();
    let mut out = Rewrite::default();
    let commands = commands(line);
    for tokens in &commands {
        quoted_commands::check(line, tokens, mode, &mut changes, &mut out);
    }
    rewrite_invocations(line, commands, mode, &mut changes, &mut out);
    if changes.is_empty() && out.skipped.is_empty() {
        out.skipped = quoted_commands::substitutions(line, mode);
    }
    out.text = apply_command_changes(line, changes);
    out
}

/// Rewrite the commands of a line that name Fallow outside quotes.
fn rewrite_invocations(
    line: &str,
    commands: Vec<Vec<Token<'_>>>,
    mode: quoted_commands::Mode,
    changes: &mut Vec<Change>,
    Rewrite {
        notices, skipped, ..
    }: &mut Rewrite,
) {
    let preserve = mode.preserve;
    let continued = line.trim_end().ends_with('\\');
    for tokens in commands {
        let invocation = invocation_text(line, &tokens);
        let launcher = match invocation_launcher(line, &tokens, invocation, continued, preserve) {
            Ok(Some(index)) => index,
            Ok(None) => continue,
            Err(reason) => {
                skipped.push(reason);
                continue;
            }
        };
        let args = &tokens[launcher + 1..];
        let variable = tokens.iter().any(|token| token.text.contains('$'));
        let starts_command = command_position(&tokens[..launcher]);
        // Prose and comments that name Fallow have backticks too.
        let expanded = starts_command && tokens.iter().any(|token| expands(token.text));
        if starts_command {
            let options = options_part(args);
            audit_notices(options, preserve, notices);
            if is_duplication(options) {
                notices.extend(duplication_mode_changes(options).1);
            }
            if let Some(reason) = manual_skip_reason(invocation, tokens[launcher].text, args) {
                skipped.push(reason);
                continue;
            }
        }
        let mut edits = invocation_changes(line, args, preserve);
        let removals =
            match check_invocation(line, invocation, args, &mut edits, variable, expanded) {
                Ok(notes) => notes,
                Err(note) => {
                    skipped.push(note);
                    continue;
                }
            };
        match edits {
            Ok(found) if found.is_empty() && !starts_command => {}
            Ok(_) if !starts_command => skipped.push(format!(
                "`{invocation}` names fallow but does not start it. Check it by hand"
            )),
            Ok(found) => {
                if first_subcommand(options_part(args)).is_none()
                    && !found.is_empty()
                    && expands_architecture(options_part(args))
                {
                    notices.push(super::unread::ARCHITECTURE_NOTICE.to_owned());
                }
                changes.extend(found);
                notices.extend(removals);
            }
            Err(reason) => skipped.push(reason),
        }
        if mode.health_gates && starts_command {
            apply_health_gate_migration(args, expanded, preserve, changes, skipped);
        }
    }
}

fn apply_command_changes(line: &str, mut changes: Vec<Change>) -> Option<String> {
    if changes.is_empty() {
        return None;
    }
    changes.sort_by_key(|change| std::cmp::Reverse(change.0));
    let mut text = line.to_owned();
    for (start, end, new) in changes {
        text.replace_range(start..end, &new);
    }
    Some(text)
}

fn variable_notice(invocation: &str, args: &[Token<'_>]) -> String {
    if matches!(summary_action(options_part(args)), SummaryAction::Remove) {
        format!("`{invocation}` uses a variable. {SUMMARY_NOTE}")
    } else if invocation.contains('$') {
        format!("`{invocation}` uses a shell or workflow variable. Check its flags by hand")
    } else {
        format!(
            "`{invocation}` uses a command substitution, a `%NAME%` variable or an escaped space. Check its flags by hand"
        )
    }
}

fn apply_health_gate_migration(
    args: &[Token<'_>],
    variable: bool,
    preserve: bool,
    changes: &mut Vec<Change>,
    skipped: &mut Vec<String>,
) {
    let opt_tokens = options_part(args);
    let Some(sub_index) = first_subcommand(opt_tokens) else {
        return;
    };
    let words: Vec<(&str, usize)> = opt_tokens
        .iter()
        .map(|token| (token.text, token.end))
        .collect();
    match super::health_gates::classify_cli_words(&words, sub_index, variable, preserve) {
        super::health_gates::CliHealthAction::None => {}
        super::health_gates::CliHealthAction::AddNoFindingsGate { insert_at } => {
            changes.push((insert_at, insert_at, " --no-findings-gate".to_owned()));
        }
        super::health_gates::CliHealthAction::Note(note) => skipped.push(note),
    }
}

#[cfg(test)]
#[path = "invocation_registry_tests.rs"]
mod registry_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn rewrite(line: &str) -> String {
        rewrite_command(line)
            .text
            .unwrap_or_else(|| line.to_owned())
    }

    #[test]
    fn rule_flags_become_one_rule_list() {
        assert_eq!(
            rewrite("fallow dead-code --unused-exports --format json --unused-deps"),
            "fallow dead-code --only-rules unused-export,unused-deps,misplaced-deps --format json"
        );
        assert_eq!(
            rewrite("npx fallow check --unused-files"),
            "npx fallow dead-code --only-rules unused-file"
        );
        assert_eq!(
            rewrite("pnpm exec fallow architecture --cycles --policy"),
            "pnpm exec fallow architecture --only-rules cycles,policy-violation"
        );
    }

    #[test]
    fn dead_code_architecture_flags_move_to_the_architecture_command() {
        assert_eq!(
            rewrite("fallow dead-code --circular-deps --boundary-violations"),
            "fallow architecture --only-rules circular-dependency,boundaries"
        );
        let mixed = rewrite_command("fallow dead-code --circular-deps --unused-files");
        assert_eq!(mixed.text, None);
        assert_eq!(mixed.skipped.len(), 1);
    }

    #[test]
    fn analysis_options_take_the_v4_names() {
        assert_eq!(
            rewrite("fallow --only dupes,health && fallow --skip=check"),
            "fallow --only-analyses duplication,health && fallow --skip-analyses=dead-code,architecture"
        );
    }

    #[test]
    fn dead_code_include_dupes_rewrites_to_include_duplication() {
        assert_eq!(
            rewrite("fallow check --include-dupes"),
            "fallow dead-code --include-duplication"
        );
        assert_eq!(
            rewrite("fallow dead-code --include-dupes"),
            "fallow dead-code --include-duplication"
        );
        assert_eq!(
            rewrite_command("fallow dead-code --include-duplication").text,
            None
        );
        let wrapper = wrapper_args("dead-code", "", "--include-dupes").unwrap();
        assert_eq!(wrapper.value, "--include-duplication");

        let pinned = rewrite_command("npx fallow@3.59.1 check --include-dupes");
        assert_eq!(pinned.text, None);
        assert_eq!(pinned.skipped.len(), 1);
        assert!(
            pinned.skipped[0].contains("--include-duplication"),
            "{:?}",
            pinned.skipped
        );
    }

    #[test]
    fn other_tools_and_other_commands_stay_unchanged() {
        for line in [
            "eslint --unused-exports && tsc",
            "fallow health --only x",
            "fallow dead-code --only-rules unused-export",
            "fallow health --include-dupes",
            "echo 'fallow dead-code --unused-files'",
        ] {
            assert_eq!(rewrite_command(line).text, None, "{line}");
        }
    }

    #[test]
    fn variables_continuations_and_forwarded_flags_are_listed() {
        for line in [
            "$FALLOW audit --ci",
            "fallow dead-code --unused-files $EXTRA",
            "fallow dead-code --unused-files \"$@\"",
            "npx fallow dead-code --unused-files --root ${{ inputs.root }}",
            "fallow dead-code \\",
            "npm run lint -- --unused-exports",
        ] {
            let rewrite = rewrite_command(line);
            assert_eq!(rewrite.text, None, "{line}");
            assert_eq!(rewrite.skipped.len(), 1, "{line}");
        }
        assert_eq!(rewrite_command("fallow health $ARGS"), Rewrite::default());
    }

    #[test]
    fn paths_variables_and_other_analysis_commands() {
        assert_eq!(
            rewrite("fallow dead-code -- --unused-files"),
            "fallow dead-code -- --unused-files"
        );
        assert_eq!(
            rewrite("fallow dead-code --unused-files -- --unused-exports"),
            "fallow dead-code --only-rules unused-file -- --unused-exports"
        );
        assert_eq!(
            rewrite("npx fallow audit --only dupes,health --base main"),
            "npx fallow audit --only-analyses duplication,health --base main"
        );
        assert_eq!(
            rewrite("fallow config --resolved --skip=dupes"),
            "fallow config show --resolved --skip-analyses=duplication"
        );
        assert_eq!(
            rewrite("fallow baselines prune --only dupes"),
            "fallow config baselines prune --only-analyses duplication"
        );
        for line in [
            "$FALLOW dead-code --unused-files",
            "BIN=$X fallow dead-code --unused-files",
        ] {
            let rewrite = rewrite_command(line);
            assert_eq!(rewrite.text, None, "{line}");
            assert_eq!(rewrite.skipped.len(), 1, "{line}");
        }
    }

    #[test]
    fn audit_ci_pins_the_verdict_once_on_both_versions() {
        for (old, new) in [
            ("fallow audit --ci", "fallow audit --ci --fail-on-findings"),
            (
                "fallow --ci audit --format json",
                "fallow --ci --fail-on-findings audit --format json",
            ),
            (
                "fallow audit --fail-on-issues --ci",
                "fallow audit --ci --fail-on-findings",
            ),
            (
                "fallow audit --ci --fail-on-warnings",
                "fallow audit --ci --fail-on-findings",
            ),
            (
                "fallow audit --ci --no-fail-on-warnings",
                "fallow audit --format sarif --quiet --no-fail-on-findings",
            ),
        ] {
            let first = super::rewrite_command_for_migration(old, false);
            assert_eq!(first.text.as_deref(), Some(new));
            assert_eq!(
                super::rewrite_command_for_migration(new, false),
                Rewrite::default()
            );
        }
    }

    #[test]
    fn audit_preserves_explicit_format_quiet_and_warning_policy() {
        for (old, new) in [
            (
                "fallow audit --ci --format json",
                "fallow audit --quiet --format json",
            ),
            ("fallow audit --ci -q", "fallow audit --format sarif -q"),
            (
                "fallow --ci audit -fjson --quiet",
                "fallow audit -fjson --quiet",
            ),
            (
                "fallow audit --fail-on-issues --fail-on-warnings",
                "fallow audit --fail-on-findings",
            ),
        ] {
            assert_eq!(
                super::rewrite_command_for_migration(old, true)
                    .text
                    .as_deref(),
                Some(new)
            );
        }
    }

    #[test]
    fn dupes_and_fail_on_issues_take_the_v4_names() {
        assert_eq!(
            rewrite("npx fallow dupes --mode mild"),
            "npx fallow duplication --mode exact"
        );
        assert_eq!(
            rewrite("fallow dupes --mode strict"),
            "fallow duplication --mode exact"
        );
        assert_eq!(
            rewrite("fallow duplication --mode=mild"),
            "fallow duplication --mode=exact"
        );
        for (cmd, expected_rewrite) in [
            (
                "fallow dupes --mode semantic",
                "fallow duplication --mode loose",
            ),
            (
                "fallow duplication --mode=semantic",
                "fallow duplication --mode=loose",
            ),
        ] {
            let result = rewrite_command(cmd);
            assert_eq!(result.text.as_deref(), Some(expected_rewrite), "{cmd}");
            assert!(
                result
                    .notices
                    .iter()
                    .any(|n| n.contains("duplication.normalization.consistentIdentifiers: false")),
                "{cmd}: {:?}",
                result.notices
            );
        }
        for cmd in ["fallow dupes --mode weak", "fallow duplication --mode=weak"] {
            let result = rewrite_command(cmd);
            assert!(
                result
                    .notices
                    .iter()
                    .any(|n| n.contains("duplication.normalization.ignoreStringValues: true")),
                "{cmd}: {:?}",
                result.notices
            );
        }
        let wrapped = wrapper_args("duplication", "", "--mode=mild").unwrap();
        assert_eq!(wrapped.value, "--mode=exact");
        let wrapped_weak = wrapper_args("duplication", "", "--mode weak").unwrap();
        assert!(
            wrapped_weak
                .notices
                .iter()
                .any(|n| n.contains("duplication.normalization.ignoreStringValues: true")),
            "{:?}",
            wrapped_weak.notices
        );
        assert_eq!(
            rewrite("fallow health --fail-on-issues --format json"),
            "fallow health --fail-on-findings --format json"
        );
        assert_eq!(
            rewrite("fallow --fail-on-issues --only dupes"),
            "fallow --fail-on-findings --only-analyses duplication"
        );
        assert_eq!(
            rewrite("fallow dead-code --unused-files --fail-on-issues"),
            "fallow dead-code --only-rules unused-file --fail-on-findings"
        );
        assert_eq!(
            rewrite("fallow dupes -- dupes"),
            "fallow duplication -- dupes"
        );
        assert_eq!(rewrite_command("fallow --root dupes").text, None);
        assert_eq!(
            rewrite("fallow -r dupes dupes"),
            "fallow -r dupes duplication"
        );
        assert_eq!(
            rewrite("fallow dupes --root dupes"),
            "fallow duplication --root dupes"
        );
        assert_eq!(
            rewrite_command("fallow duplication --root dupes").text,
            None
        );
        assert_eq!(
            rewrite_command("fallow health\nother --fail-on-issues").text,
            None
        );
        assert_eq!(
            rewrite_command("fallow health --fail-on-issuesx").text,
            None
        );
        let rewrite = rewrite_command("fallow dupes $ARGS");
        assert_eq!((rewrite.text, rewrite.skipped.len()), (None, 1));
    }

    #[test]
    fn quotes_comments_and_other_commands_stay_as_written() {
        assert_eq!(
            rewrite("fallow dead-code --unused-files # --unused-exports"),
            "fallow dead-code --only-rules unused-file # --unused-exports"
        );
        assert_eq!(
            rewrite("fallow dead-code --unused-files --config \"a --unused-exports b.json\""),
            "fallow dead-code --only-rules unused-file --config \"a --unused-exports b.json\""
        );
        for line in [
            "echo fallow dead-code --unused-files",
            "npm run fallow -- --only dupes",
            "fallow dead-code $RULES",
            "fallow dead-code --circular-deps --top 1",
        ] {
            let rewrite = rewrite_command(line);
            assert_eq!(rewrite.text, None, "{line}");
            assert_eq!(rewrite.skipped.len(), 1, "{line}");
        }
        assert_eq!(
            rewrite("CI=1 npx -y fallow dead-code --circular-deps --format json"),
            "CI=1 npx -y fallow architecture --only-rules circular-dependency --format json"
        );
    }

    #[test]
    fn each_segment_of_a_chain_is_rewritten() {
        assert_eq!(
            rewrite("fallow dead-code --unused-files; fallow architecture --cycles|tee out"),
            "fallow dead-code --only-rules unused-file; fallow architecture --only-rules cycles|tee out"
        );
    }

    #[test]
    fn rule_list_reports_unknown_flags() {
        assert!(rule_list(Command::Architecture, &["unused-files"]).is_err());
        assert_eq!(
            rule_list(Command::DeadCode, &["stale-suppressions"]).unwrap(),
            RuleList {
                command: Command::DeadCode,
                names: "suppressions".to_owned()
            }
        );
    }
}
