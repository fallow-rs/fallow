//! The Fallow commands that a line of code starts, as in
//! `spawnSync("fallow", ["app", "audit"])`.

use super::super::invocations::gate_runs::{FallowRun, is_launcher, names_package};
use jsonc_parser::ast::Value;
use jsonc_parser::common::Ranged;
use std::ops::Range;

/// Functions that start a program or a shell command.
const PROCESS_CALLS: &[&str] = &[
    "Command",
    "Popen",
    "call",
    "check_call",
    "check_output",
    "exec",
    "execFile",
    "execFileSync",
    "execSync",
    "execa",
    "execaCommand",
    "execaCommandSync",
    "execaSync",
    "fork",
    "new",
    "popen",
    "run",
    "spawn",
    "spawnSync",
    "system",
];

/// Functions that print a text.
const PRINT_CALLS: &[&str] = &["debug", "error", "info", "log", "print", "println!", "warn"];

/// The ends of the names that hold a text for a person.
const DISPLAY_NAMES: &[&str] = &[
    "description",
    "heading",
    "help",
    "hint",
    "label",
    "message",
    "placeholder",
    "summary",
    "text",
    "title",
    "usage",
];

/// The JSON keys that hold paths, packages or words and never a command. The
/// value of an unknown key can be a command.
const DATA_KEYS: &[&str] = &[
    "cwd",
    "dependsOn",
    "exclude",
    "extends",
    "ignore",
    "ignorePaths",
    "ignorePatterns",
    "include",
    "inputs",
    "outputs",
    "packages",
    "path",
    "words",
];

/// The JSON keys with an object that gives a name to a path.
const DATA_MAPS: &[&str] = &["aliases", "paths"];

/// The JSON keys with an object that gives a name to each command. A name can
/// be equal to a data key, as in `"scripts": {"include": "fallow"}`.
const COMMAND_MAPS: &[&str] = &["commands", "hooks", "scripts", "targets", "tasks"];

/// The prefixes of editor settings that can hold a text with Fallow, as in
/// `fallow.path`. Another key with a dot can be a file name with a command.
const SETTING_PREFIXES: &[&str] = &["cSpell", "fallow"];

/// The use of a JSON value, by the key that holds it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Holds {
    Unknown,
    /// The keys of an object are names of commands.
    NamedCommands,
    /// The value of a named command. The name can be equal to a display name,
    /// as in `"tasks": {"help": "fallow audit"}`.
    Command,
    /// A text or a list of texts is data. An object can still hold a command,
    /// as in `"inputs": [{"runtime": "fallow audit"}]` of Nx.
    Data,
    /// The keys of an object are names of data.
    NamedData,
}

impl Holds {
    /// The use of the value of `key` in an object with this use.
    fn below(self, key: &str, value: &Value) -> Self {
        let name = match key.split_once('.') {
            Some((prefix, name)) if SETTING_PREFIXES.contains(&prefix) => name,
            _ => key,
        };
        match self {
            Self::NamedCommands => Self::Command,
            Self::NamedData => Self::Data,
            _ if DATA_MAPS.contains(&name) => Self::NamedData,
            _ if DATA_KEYS.contains(&name) => Self::Data,
            // Lefthook runs the text of `files` as a command.
            _ if name == "files" && matches!(value, Value::Array(_)) => Self::Data,
            // `postCreateCommand` of a dev container can name its commands.
            _ if COMMAND_MAPS.contains(&key) || key.ends_with("Command") => Self::NamedCommands,
            _ => Self::Unknown,
        }
    }
}

/// A call can have its arguments on the next lines.
const MAX_LINES: usize = 16;
/// The name of the function can be on a line before the program.
const LINES_BEFORE: usize = 4;
/// The part of a long line to read on each side of a program. Without this
/// limit, the time for one line grows with the square of its length.
const MAX_BYTES: usize = 4096;

/// The use of a quoted text in the code.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Use {
    /// A call starts the text as a command.
    Started,
    /// A person reads the text.
    Shown,
    Unknown,
}

/// The parts of a JSON file with a known use.
pub(super) struct DataValues {
    /// The byte ranges of the data, in the order of the file: each key, and a
    /// value such as `"extends": ["github>acme/fallow"]`. They start no program.
    values: Vec<Range<usize>>,
    /// The byte ranges of the named commands, in the order of the file.
    commands: Vec<Range<usize>>,
    /// The byte offset of each line.
    lines: Vec<usize>,
}

impl DataValues {
    /// `None` for a text that is not JSON. Comments and the other extensions of
    /// JSON5 are accepted.
    pub(super) fn parse(source: &str) -> Option<Self> {
        let parsed = jsonc_parser::parse_to_ast(
            source,
            &jsonc_parser::CollectOptions::default(),
            &jsonc_parser::ParseOptions::default(),
        );
        let mut values = Vec::new();
        let mut commands = Vec::new();
        let mut pending = vec![(parsed.ok()?.value?, Holds::Unknown)];
        while let Some((value, holds)) = pending.pop() {
            match value {
                Value::Object(object) => {
                    for property in object.properties {
                        let name = property.name.range();
                        values.push(name.start..name.end);
                        let below = holds.below(property.name.as_str(), &property.value);
                        pending.push((property.value, below));
                    }
                }
                Value::Array(array) => {
                    let holds = match holds {
                        Holds::Data | Holds::NamedData => Holds::Data,
                        Holds::NamedCommands | Holds::Command | Holds::Unknown => Holds::Unknown,
                    };
                    pending.extend(array.elements.into_iter().map(|item| (item, holds)));
                }
                value if matches!(holds, Holds::Data | Holds::NamedData) => {
                    let range = value.range();
                    values.push(range.start..range.end);
                }
                value if holds == Holds::Command => {
                    let range = value.range();
                    commands.push(range.start..range.end);
                }
                _ => {}
            }
        }
        values.sort_unstable_by_key(|range| range.start);
        commands.sort_unstable_by_key(|range| range.start);
        let mut end = 0;
        let lines = source.split_inclusive('\n').map(|line| {
            let start = end;
            end += line.len();
            start
        });
        let lines = lines.collect();
        Some(Self {
            values,
            commands,
            lines,
        })
    }

    fn contains(&self, line: usize, column: usize) -> bool {
        in_ranges(&self.values, self.lines[line] + column)
    }

    /// Whether the text at a position is the value of a named command.
    pub(super) fn is_command(&self, line: usize, column: usize) -> bool {
        in_ranges(&self.commands, self.lines[line] + column)
    }
}

/// `ranges` is in the order of the file.
fn in_ranges(ranges: &[Range<usize>], at: usize) -> bool {
    let next = ranges.partition_point(|range| range.start <= at);
    next > 0 && ranges[next - 1].contains(&at)
}

/// A line of a file, with the lines around it.
#[derive(Clone, Copy)]
pub(super) struct Place<'a> {
    lines: &'a [&'a str],
    index: usize,
    /// The parts of a JSON file with a known use.
    data: Option<&'a DataValues>,
}

impl<'a> Place<'a> {
    pub(super) const fn new(lines: &'a [&'a str], index: usize) -> Self {
        Self {
            lines,
            index,
            data: None,
        }
    }

    pub(super) const fn without(self, data: Option<&'a DataValues>) -> Self {
        Self { data, ..self }
    }

    pub(super) fn has_quoted_text(self) -> bool {
        !literal_spans(self.lines[self.index]).is_empty()
    }

    fn is_data(self, span: &Range<usize>) -> bool {
        self.data
            .is_some_and(|data| data.contains(self.index, span.start))
    }

    /// The quoted texts of the line that name Fallow, with their use.
    pub(super) fn literals(self) -> Vec<(String, Use)> {
        let line = self.lines[self.index];
        let spans = literal_spans(line);
        spans
            .iter()
            .filter(|span| line[(*span).clone()].contains("fallow") && !self.is_data(span))
            .map(|span| {
                (
                    unescaped(&line[span.clone()]),
                    self.use_of(head_of(line, &spans, span), span),
                )
            })
            .collect()
    }

    /// The text from some lines before this line to `head`.
    fn before(self, head: &str) -> String {
        let first = self.index.saturating_sub(LINES_BEFORE);
        let mut text = String::new();
        for line in &self.lines[first..self.index] {
            let from = line.len().saturating_sub(MAX_BYTES);
            text.push_str(&line[line.floor_char_boundary(from)..]);
            text.push('\n');
        }
        if first == self.index {
            text.push('\n');
        }
        text.push_str(head);
        text
    }

    fn use_of(self, head: &str, span: &Range<usize>) -> Use {
        let before = self.before(head);
        let calls = open_calls(&before);
        let is_call = |names: &[&str]| {
            calls
                .iter()
                .any(|call| names.contains(&call_name(&before[..*call])))
        };
        if before.ends_with('$') || is_call(PROCESS_CALLS) {
            Use::Started
        } else if self
            .data
            .is_some_and(|data| data.is_command(self.index, span.start))
        {
            Use::Unknown
        } else if is_call(PRINT_CALLS) || has_display_name(head) {
            Use::Shown
        } else {
            Use::Unknown
        }
    }

    /// The Fallow commands that have the program and its arguments in separate
    /// texts. `started` is true when only the program of a process call counts.
    pub(super) fn calls(self, started: bool) -> Vec<FallowRun> {
        let line = self.lines[self.index];
        let spans = literal_spans(line);
        spans
            .iter()
            .filter(|span| is_launcher(&line[(*span).clone()]) && !self.is_data(span))
            .filter_map(|span| self.call(line, head_of(line, &spans, span), span, started))
            .collect()
    }

    fn call(
        self,
        line: &str,
        head: &str,
        program: &Range<usize>,
        started: bool,
    ) -> Option<FallowRun> {
        let usage = self.use_of(head, program);
        if started && usage != Use::Started {
            return None;
        }
        let before = self.before(head);
        let opened = open_calls(&before).last().copied().unwrap_or(0);
        let words_before: Vec<&str> = literal_spans(&before[opened..])
            .into_iter()
            .map(|span| &before[opened..][span])
            .collect();
        if usage == Use::Shown || names_package(&words_before) {
            return None;
        }
        let end = self.lines.len().min(self.index + MAX_LINES);
        let mut rest = start_of(&line[program.end + 1..]).to_owned();
        for next in &self.lines[self.index + 1..end] {
            rest.push('\n');
            rest.push_str(start_of(next));
        }
        let arguments = Arguments::parse(&rest, is_in_list(&before));
        let words: Vec<&str> = arguments.words.iter().map(String::as_str).collect();
        FallowRun::from_call(
            &words_before,
            &line[program.clone()],
            &words,
            usage == Use::Started,
            arguments.dynamic,
        )
    }
}

/// The text of a line before the quoted text at `span`. In a long line it
/// starts after another quoted text, so that each quote keeps its meaning.
fn head_of<'l>(line: &'l str, spans: &[Range<usize>], span: &Range<usize>) -> &'l str {
    let end = span.start - 1;
    let from = line.floor_char_boundary(end.saturating_sub(MAX_BYTES));
    let next = spans.partition_point(|other| other.start <= from);
    let from = spans[..next]
        .last()
        .map_or(from, |other| from.max(other.end + 1));
    &line[from..end]
}

/// The first part of a long line.
fn start_of(line: &str) -> &str {
    &line[..line.floor_char_boundary(MAX_BYTES)]
}

/// The arguments after the program.
struct Arguments {
    words: Vec<String>,
    /// A variable has some of the arguments.
    dynamic: bool,
}

impl Arguments {
    /// `in_list` is true for a program in the same list as its arguments.
    fn parse(rest: &str, in_list: bool) -> Self {
        let list = if in_list {
            Some(rest)
        } else {
            rest.find(['[', ')', ';', '}'])
                .filter(|&at| rest[at..].starts_with('['))
                .map(|at| &rest[at + 1..])
        };
        let Some(list) = list else {
            let next = rest.trim_start();
            let is_variable = next
                .strip_prefix(',')
                .is_some_and(|next| !next.trim_start().starts_with(['{', ')']));
            let is_builder = next
                .strip_prefix(')')
                .is_some_and(|next| next.trim_start().starts_with(".arg"));
            return Self {
                words: Vec::new(),
                dynamic: is_variable || is_builder,
            };
        };
        let spans = literal_spans(list);
        let end = list
            .match_indices(']')
            .map(|(at, _)| at)
            .find(|at| !spans.iter().any(|span| span.contains(at)))
            .unwrap_or(list.len());
        let mut words = Vec::new();
        let mut code = String::new();
        let mut from = 0;
        for span in spans.into_iter().filter(|span| span.end < end) {
            code.push_str(&list[from..span.start - 1]);
            from = span.end + 1;
            words.push(unescaped(&list[span]));
        }
        code.push_str(&list[from..end]);
        Self {
            words,
            dynamic: code.contains(|letter: char| letter.is_alphanumeric()),
        }
    }
}

/// The positions of the `(` characters that have no `)` before the end.
fn open_calls(text: &str) -> Vec<usize> {
    let mut open = Vec::new();
    for (at, letter) in text.char_indices() {
        match letter {
            '(' => open.push(at),
            ')' => {
                open.pop();
            }
            _ => {}
        }
    }
    open
}

/// The last name of `child_process.spawn`.
fn call_name(before: &str) -> &str {
    let before = before.trim_end();
    let start = before
        .rfind(|letter: char| !(letter.is_alphanumeric() || matches!(letter, '_' | '!')))
        .map_or(0, |at| at + 1);
    before.get(start..).unwrap_or_default()
}

/// Whether the end of the text is in a list.
fn is_in_list(before: &str) -> bool {
    let mut depth = 0_usize;
    for letter in before.chars().rev() {
        match letter {
            ']' => depth += 1,
            '[' if depth == 0 => return true,
            '[' => depth -= 1,
            '(' | ')' | ';' => return false,
            _ => {}
        }
    }
    false
}

/// Whether the text is the value of a name such as `title`.
fn has_display_name(head: &str) -> bool {
    let Some(name) = head.trim_end().strip_suffix(['=', ':']) else {
        return false;
    };
    let name = call_name(name.trim_end().trim_end_matches(['"', '\''])).to_ascii_lowercase();
    DISPLAY_NAMES.iter().any(|known| name.ends_with(known))
}

/// Whether the code can change the directory of the programs that it starts.
pub(super) fn changes_directory(source: &str) -> bool {
    ["cwd", "chdir", "current_dir", ".Dir"]
        .iter()
        .any(|word| source.contains(word))
}

/// Whether a source file can start a command or give it to another file.
/// Without such code, a command in a quoted text is only a text.
pub(super) fn can_start_commands(file: &str, extension: &str, source: &str) -> bool {
    let is_code = matches!(
        extension,
        "js" | "mjs" | "cjs" | "jsx" | "ts" | "mts" | "cts" | "tsx"
    );
    let name = file.rsplit('/').next().unwrap_or(file);
    !is_code
        || name.starts_with('.')
        || name.contains("config")
        || [
            "child_process",
            "exec",
            "spawn",
            "shell",
            "zx",
            "$`",
            "Bun.",
            "Deno.",
            "export",
            "import(",
        ]
        .iter()
        .any(|word| source.contains(word))
}

/// The positions of the quoted texts, without their quotes. A text ends on its
/// line.
fn literal_spans(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        let mut at = 0;
        while let Some(open) = line[at..].find(['"', '\'', '`']).map(|open| at + open) {
            let quote = &line[open..=open];
            let Some(length) = closing_quote(&line[open + 1..], quote) else {
                break;
            };
            let close = open + 1 + length;
            found.push(start + open + 1..start + close);
            at = close + 1;
        }
        start += line.len();
    }
    found
}

/// The position of the next quote that has no backslash before it.
fn closing_quote(text: &str, quote: &str) -> Option<usize> {
    let mut escaped = false;
    for (at, letter) in text.char_indices() {
        if escaped {
            escaped = false;
        } else if letter == '\\' {
            escaped = true;
        } else if text[at..].starts_with(quote) {
            return Some(at);
        }
    }
    None
}

/// The text without the backslashes before a quote or a backslash. An escaped
/// tab or line break becomes a space.
fn unescaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut letters = text.chars().peekable();
    while let Some(letter) = letters.next() {
        match letters.peek() {
            Some(&next @ ('"' | '\'' | '`' | '\\')) if letter == '\\' => {
                out.push(next);
                letters.next();
            }
            Some('n' | 'r' | 't') if letter == '\\' => {
                out.push(' ');
                letters.next();
            }
            _ => out.push(letter),
        }
    }
    out
}
