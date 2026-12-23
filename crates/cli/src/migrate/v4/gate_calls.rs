//! The Fallow commands that a line of code starts, as in
//! `spawnSync("fallow", ["app", "audit"])`.

use super::super::invocations::gate_runs::{FallowRun, is_launcher, names_package};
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

/// A call can have its arguments on the next lines.
const MAX_LINES: usize = 16;
/// The name of the function can be on a line before the program.
const LINES_BEFORE: usize = 4;

/// The use of a quoted text in the code.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Use {
    /// A call starts the text as a command.
    Started,
    /// A person reads the text.
    Shown,
    Unknown,
}

/// A line of a file, with the lines around it.
#[derive(Clone, Copy)]
pub(super) struct Place<'a> {
    lines: &'a [&'a str],
    index: usize,
}

impl<'a> Place<'a> {
    pub(super) const fn new(lines: &'a [&'a str], index: usize) -> Self {
        Self { lines, index }
    }

    /// The quoted texts of the line, with their use.
    pub(super) fn literals(self) -> Vec<(&'a str, Use)> {
        let line = self.lines[self.index];
        literal_spans(line)
            .into_iter()
            .map(|span| (&line[span.clone()], self.use_of(&line[..span.start - 1])))
            .collect()
    }

    /// The text from some lines before this line to `head`.
    fn before(self, head: &str) -> String {
        let first = self.index.saturating_sub(LINES_BEFORE);
        let mut text = self.lines[first..self.index].join("\n");
        text.push('\n');
        text.push_str(head);
        text
    }

    fn use_of(self, head: &str) -> Use {
        let before = self.before(head);
        let calls = open_calls(&before);
        let is_call = |names: &[&str]| {
            calls
                .iter()
                .any(|call| names.contains(&call_name(&before[..*call])))
        };
        if before.ends_with('$') || is_call(PROCESS_CALLS) {
            Use::Started
        } else if is_call(PRINT_CALLS) || has_display_name(head) {
            Use::Shown
        } else {
            Use::Unknown
        }
    }

    /// The Fallow command that has the program and its arguments in separate
    /// texts.
    pub(super) fn call(self) -> Option<FallowRun> {
        let line = self.lines[self.index];
        let program = literal_spans(line)
            .into_iter()
            .find(|span| is_launcher(&line[span.clone()]))?;
        let head = &line[..program.start - 1];
        let usage = self.use_of(head);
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
        let mut rest = line[program.end + 1..].to_owned();
        for next in &self.lines[self.index + 1..end] {
            rest.push('\n');
            rest.push_str(next);
        }
        let arguments = Arguments::parse(&rest, is_in_list(&before));
        FallowRun::from_call(
            &words_before,
            &line[program],
            &arguments.words,
            usage == Use::Started,
            arguments.dynamic,
        )
    }
}

/// The arguments after the program.
struct Arguments<'a> {
    words: Vec<&'a str>,
    /// A variable has some of the arguments.
    dynamic: bool,
}

impl<'a> Arguments<'a> {
    /// `in_list` is true for a program in the same list as its arguments.
    fn parse(rest: &'a str, in_list: bool) -> Self {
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
            words.push(&list[span]);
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
            let Some(length) = line[open + 1..].find(quote) else {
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
