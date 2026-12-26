//! Minimal shell command scanner for `fallow doctor` sequential-invocation checks.
//!
//! Splits a shell script into simple commands while preserving quote state across
//! newlines, joining backslash-newline continuations, skipping `#` comments,
//! consuming here-strings (`<<<`), and skipping heredoc bodies (`<<EOF` / `<<-EOF`).

/// Split `script` into simple shell commands.
pub(super) fn scan_shell_commands(script: &str) -> Vec<String> {
    let mut scanner = ShellScanner::new(script);
    scanner.run();
    scanner.commands
}

/// Join `target` onto `base` lexically (using `/` separators) to track `cd`
/// changes without touching the filesystem.
pub(super) fn join_lexical_path(base: &str, target: &str) -> String {
    let target = target.trim();
    if target.is_empty() {
        return normalize_path(base);
    }
    if target.starts_with('/') || target.starts_with('~') || target.starts_with('$') {
        return normalize_path(target);
    }
    if base.is_empty() {
        normalize_path(target)
    } else {
        normalize_path(&format!("{base}/{target}"))
    }
}

/// Normalize a slash-separated path lexically, removing `.` and resolving `..`.
pub(super) fn normalize_path(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed == "." {
        return String::new();
    }
    let is_abs = trimmed.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for segment in trimmed.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|last| *last != "..") {
                    parts.pop();
                } else if !is_abs {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    if is_abs {
        format!("/{}", parts.join("/"))
    } else {
        parts.join("/")
    }
}

struct ShellScanner<'a> {
    script: &'a str,
    bytes: &'a [u8],
    i: usize,
    quote: Option<u8>,
    escaped: bool,
    at_word_start: bool,
    current: String,
    commands: Vec<String>,
    pending_heredocs: Vec<(String, bool)>,
}

impl<'a> ShellScanner<'a> {
    fn new(script: &'a str) -> Self {
        Self {
            script,
            bytes: script.as_bytes(),
            i: 0,
            quote: None,
            escaped: false,
            at_word_start: true,
            current: String::new(),
            commands: Vec::new(),
            pending_heredocs: Vec::new(),
        }
    }

    fn run(&mut self) {
        while self.i < self.bytes.len() {
            let byte = self.bytes[self.i];
            if self.escaped {
                self.step_escaped(byte);
            } else if byte == b'\\' && self.quote != Some(b'\'') {
                self.escaped = true;
                self.i += 1;
            } else if let Some(open) = self.quote {
                self.step_quoted(byte, open);
            } else {
                self.step_unquoted(byte);
            }
        }
        if self.escaped {
            self.current.push('\\');
        }
        self.flush();
    }

    fn step_escaped(&mut self, byte: u8) {
        self.escaped = false;
        if byte == b'\n' {
            self.i += 1;
            return;
        }
        if byte == b'\r' && self.bytes.get(self.i + 1) == Some(&b'\n') {
            self.i += 2;
            return;
        }
        self.current.push('\\');
        push_char_at(self.script, &mut self.i, &mut self.current);
        self.at_word_start = false;
    }

    fn step_quoted(&mut self, byte: u8, open: u8) {
        if byte == open {
            self.quote = None;
        }
        push_char_at(self.script, &mut self.i, &mut self.current);
        self.at_word_start = false;
    }

    fn step_unquoted(&mut self, byte: u8) {
        if matches!(byte, b'\'' | b'"') {
            self.quote = Some(byte);
            self.current.push(char::from(byte));
            self.i += 1;
            self.at_word_start = false;
            return;
        }
        if byte == b'#' && self.at_word_start {
            self.skip_comment();
            return;
        }
        if byte == b'<'
            && self.bytes.get(self.i + 1) == Some(&b'<')
            && self.handle_heredoc_or_herestring()
        {
            return;
        }
        if byte == b'\n' {
            self.handle_newline();
            return;
        }
        if byte == b'&' {
            if self.i > 0 && matches!(self.bytes[self.i - 1], b'>' | b'<') {
                self.current.push('&');
                self.i += 1;
                self.at_word_start = false;
                return;
            }
            match self.bytes.get(self.i + 1) {
                Some(&b'&') => {
                    self.flush();
                    self.i += 2;
                    self.at_word_start = true;
                }
                Some(&b'>') => {
                    self.current.push_str("&>");
                    self.i += 2;
                    self.at_word_start = false;
                }
                _ => {
                    // Single `&` runs the preceding command in the background
                    // in parallel rather than sequentially.
                    self.current.clear();
                    self.i += 1;
                    self.at_word_start = true;
                }
            }
            return;
        }
        if matches!(byte, b';' | b'|' | b'(' | b')') {
            self.flush();
            self.i += 1;
            self.at_word_start = true;
            return;
        }
        self.at_word_start = byte.is_ascii_whitespace();
        push_char_at(self.script, &mut self.i, &mut self.current);
    }

    fn skip_comment(&mut self) {
        while self.i < self.bytes.len() && self.bytes[self.i] != b'\n' {
            self.i += 1;
        }
    }

    fn handle_heredoc_or_herestring(&mut self) -> bool {
        if self.bytes.get(self.i + 2) == Some(&b'<') {
            // Here-string (`<<<`): consume all three `<` bytes so the next
            // iteration does not misparse the trailing `<<` as a heredoc.
            self.current.push_str("<<<");
            self.i += 3;
            self.at_word_start = false;
            return true;
        }
        if let Some((delimiter, strip_tabs, next_i)) =
            parse_heredoc_delimiter(self.script, self.i + 2)
        {
            self.pending_heredocs.push((delimiter, strip_tabs));
            self.i = next_i;
            self.at_word_start = false;
            return true;
        }
        false
    }

    fn handle_newline(&mut self) {
        self.flush();
        self.i += 1;
        self.at_word_start = true;
        if !self.pending_heredocs.is_empty() {
            let queued = std::mem::take(&mut self.pending_heredocs);
            self.i = skip_heredoc_bodies(self.script, self.i, &queued);
        }
    }

    fn flush(&mut self) {
        let trimmed = self.current.trim();
        if !trimmed.is_empty() {
            self.commands.push(trimmed.to_owned());
        }
        self.current.clear();
    }
}

fn push_char_at(source: &str, index: &mut usize, out: &mut String) {
    if let Some(ch) = source[*index..].chars().next() {
        out.push(ch);
        *index += ch.len_utf8();
    } else {
        *index = source.len();
    }
}

/// Parse a heredoc delimiter immediately after `<<` (at byte offset `start`).
fn parse_heredoc_delimiter(script: &str, start: usize) -> Option<(String, bool, usize)> {
    let bytes = script.as_bytes();
    let mut i = start;
    let strip_tabs = bytes.get(i) == Some(&b'-');
    if strip_tabs {
        i += 1;
    }
    while matches!(bytes.get(i), Some(b' ' | b'\t')) {
        i += 1;
    }
    let (delimiter, end) = read_delimiter_word(script, i);
    (!delimiter.is_empty()).then_some((delimiter, strip_tabs, end))
}

fn read_delimiter_word(script: &str, mut i: usize) -> (String, usize) {
    let bytes = script.as_bytes();
    let mut delimiter = String::new();
    let mut quote = None::<u8>;
    let mut escaped = false;
    while i < bytes.len() {
        let byte = bytes[i];
        if escaped {
            escaped = false;
            push_char_at(script, &mut i, &mut delimiter);
        } else if let Some(open) = quote {
            if byte == open {
                quote = None;
                i += 1;
            } else {
                push_char_at(script, &mut i, &mut delimiter);
            }
        } else if byte == b'\\' {
            escaped = true;
            i += 1;
        } else if matches!(byte, b'\'' | b'"') {
            quote = Some(byte);
            i += 1;
        } else if is_delimiter_terminator(byte) {
            break;
        } else {
            push_char_at(script, &mut i, &mut delimiter);
        }
    }
    (delimiter, i)
}

const fn is_delimiter_terminator(byte: u8) -> bool {
    byte.is_ascii_whitespace() || matches!(byte, b';' | b'|' | b'&' | b'(' | b')' | b'#')
}

/// Advance `pos` past the body lines of every queued heredoc delimiter.
fn skip_heredoc_bodies(script: &str, mut pos: usize, heredocs: &[(String, bool)]) -> usize {
    let bytes = script.as_bytes();
    for (delimiter, strip_tabs) in heredocs {
        while pos < bytes.len() {
            let line_start = pos;
            while pos < bytes.len() && bytes[pos] != b'\n' {
                pos += 1;
            }
            let line = script[line_start..pos].trim_end_matches('\r');
            if pos < bytes.len() && bytes[pos] == b'\n' {
                pos += 1;
            }
            let candidate = if *strip_tabs {
                line.trim_start_matches('\t')
            } else {
                line
            };
            if candidate == delimiter {
                break;
            }
        }
    }
    pos
}
