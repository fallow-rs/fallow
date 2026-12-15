//! The shell commands of a CI YAML file: the values of command keys such as
//! `run` or `script`, their list items and their block scalars. The migration
//! rewrites only these, so a `name:` or a comment with the same text stays.

/// A command text, or a place that the migration cannot rewrite safely.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Found {
    /// A command on a line, as a byte range of that line.
    Command {
        line: usize,
        start: usize,
        end: usize,
    },
    /// A folded block (`>`) that joins several lines into one command.
    Folded { line: usize },
    /// A quoted value with an escape sequence.
    Escaped { line: usize },
    /// A YAML anchor or alias as the value of a command key. A rewrite there
    /// changes every place that shares it.
    Shared { line: usize },
}

/// Keys whose nested lines are inputs, not commands.
const INPUT_KEYS: &[&str] = &["with", "env", "variables", "inputs"];

/// The first line after the nested lines of the key on line `index`.
fn after_children(lines: &[String], index: usize) -> usize {
    let indent = indent_of(&lines[index]);
    let mut end = index + 1;
    while end < lines.len() && (ignorable(&lines[end]) || indent_of(&lines[end]) > indent) {
        end += 1;
    }
    end
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

fn ignorable(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.is_empty() || trimmed.starts_with('#')
}

/// The key and the byte offset of its value, for `key: value` or
/// `- key: value`.
fn key_value(line: &str) -> Option<(&str, usize)> {
    let body = line.trim_end_matches(['\n', '\r']);
    let start = indent_of(body);
    let content_start = if body[start..].starts_with("- ") {
        start + 2
    } else {
        start
    };
    let content = &body[content_start..];
    let colon = content.find(':')?;
    let key = &content[..colon];
    let after = &content[colon + 1..];
    if key.is_empty()
        || key.contains(char::is_whitespace)
        || !(after.is_empty() || after.starts_with(' '))
    {
        return None;
    }
    let value_start = content_start + colon + 1 + (after.len() - after.trim_start().len());
    Some((key, value_start))
}

/// The command range of a value that starts at `at`: the text inside quotes,
/// or the plain text.
fn value_command(line_index: usize, line: &str, at: usize) -> Found {
    let body = line.trim_end_matches(['\n', '\r']);
    let value = &body[at..];
    let quoted = |quote: char, escape: &str| {
        let inner = &value[1..];
        match inner.find(quote) {
            Some(close)
                if !inner[..close].contains(escape) && !inner[close + 1..].starts_with(quote) =>
            {
                Found::Command {
                    line: line_index,
                    start: at + 1,
                    end: at + 1 + close,
                }
            }
            _ => Found::Escaped { line: line_index },
        }
    };
    match value.chars().next() {
        Some('\'') => quoted('\'', "''"),
        Some('"') => quoted('"', "\\"),
        _ => Found::Command {
            line: line_index,
            start: at,
            end: body.len(),
        },
    }
}

/// The commands of the block scalar that starts after `header`. Returns the
/// index of the first line after the block.
fn block(
    lines: &[String],
    header: usize,
    parent_indent: usize,
    folded: bool,
    found: &mut Vec<Found>,
) -> usize {
    let mut end = header + 1;
    while end < lines.len()
        && (lines[end].trim().is_empty() || indent_of(&lines[end]) > parent_indent)
    {
        end += 1;
    }
    let content: Vec<usize> = (header + 1..end)
        .filter(|index| !lines[*index].trim().is_empty())
        .collect();
    if folded && content.len() > 1 {
        if content.iter().any(|index| lines[*index].contains("fallow")) {
            found.push(Found::Folded { line: content[0] });
        }
        return end;
    }
    for index in content {
        let body = lines[index].trim_end_matches(['\n', '\r']);
        found.push(Found::Command {
            line: index,
            start: indent_of(body),
            end: body.len(),
        });
    }
    end
}

/// Handle a value that starts at `at` on line `index`: a block scalar, or an
/// inline command. Returns the next line to read.
fn value(lines: &[String], index: usize, at: usize, found: &mut Vec<Found>) -> usize {
    let line = &lines[index];
    match line[at..].trim_end().chars().next() {
        Some(indicator @ ('|' | '>')) => {
            block(lines, index, indent_of(line), indicator == '>', found)
        }
        _ => {
            found.push(value_command(index, line, at));
            index + 1
        }
    }
}

/// Each command under one of `keys`.
pub(super) fn command_spans(lines: &[String], keys: &[&str]) -> Vec<Found> {
    let mut found = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        index = match key_value(&lines[index]) {
            Some((key, at)) if keys.contains(&key) => command_key(lines, index, at, &mut found),
            Some((key, at)) => other_key(lines, index, key, at),
            None => index + 1,
        };
    }
    found
}

/// Skip text that is not a command: a block scalar such as `name: |`, and
/// the inputs of a step or a job. Returns the next line to read.
fn other_key(lines: &[String], index: usize, key: &str, at: usize) -> usize {
    let rest = lines[index][at..].trim();
    let block = rest.starts_with('|') || rest.starts_with('>');
    if block || INPUT_KEYS.contains(&key) {
        after_children(lines, index)
    } else {
        index + 1
    }
}

/// Read the commands of a command key. Returns the next line to read.
fn command_key(lines: &[String], index: usize, at: usize, found: &mut Vec<Found>) -> usize {
    let rest = lines[index][at..].trim();
    if rest.starts_with('&') || rest.starts_with('*') {
        // Report the anchor that holds a Fallow command once, where it is
        // defined. An alias only points at it.
        let end = after_children(lines, index);
        if rest.starts_with('&') && lines[index..end].iter().any(|line| line.contains("fallow")) {
            found.push(Found::Shared { line: index });
        }
        return end;
    }
    if !(rest.is_empty() || rest.starts_with('#')) {
        return value(lines, index, at, found);
    }
    // A list of commands. Its items may sit at the indent of the key.
    let key_indent = indent_of(&lines[index]);
    let mut index = index + 1;
    while index < lines.len() {
        let line = &lines[index];
        if ignorable(line) {
            index += 1;
            continue;
        }
        if !line.trim_start().starts_with("- ") || indent_of(line) < key_indent {
            break;
        }
        index = value(lines, index, indent_of(line) + 2, found);
    }
    index
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(source: &str) -> Vec<String> {
        source.split_inclusive('\n').map(str::to_owned).collect()
    }

    fn texts(source: &str, keys: &[&str]) -> Vec<String> {
        let lines = lines(source);
        command_spans(&lines, keys)
            .into_iter()
            .map(|found| match found {
                Found::Command { line, start, end } => lines[line][start..end].to_owned(),
                Found::Folded { line } => format!("folded {line}"),
                Found::Escaped { line } => format!("escaped {line}"),
                Found::Shared { line } => format!("shared {line}"),
            })
            .collect()
    }

    #[test]
    fn workflow_run_values_and_blocks_are_commands() {
        let source = "\
steps:
  - name: fallow dead-code --unused-files
    run: fallow dead-code --unused-files
  - run: 'fallow check'
  - run: |
      npm ci
      fallow dead-code
  - run: >
      fallow dead-code --unused-files
      --unused-exports
  - run: \"a \\\" b\"
";
        assert_eq!(
            texts(source, &["run"]),
            [
                "fallow dead-code --unused-files",
                "fallow check",
                "npm ci",
                "fallow dead-code",
                "folded 8",
                "escaped 10",
            ]
        );
    }

    #[test]
    fn text_inputs_and_anchors_are_not_rewritten() {
        let source = "\
steps:
  - name: |
      run: fallow dead-code --unused-files
  - uses: other/action@v1
    with:
      run: fallow dead-code --unused-files
  - run: fallow health
job:
  script: &lint
    - fallow dead-code --unused-files
other:
  script: *lint
";
        assert_eq!(
            texts(source, &["run", "script"]),
            ["fallow health", "shared 8"]
        );
    }

    #[test]
    fn gitlab_script_lists_are_commands() {
        let source = "\
job:
  variables:
    FALLOW_ISSUE_TYPES: unused-files
  script:
    - fallow dead-code --unused-files
    - |
      fallow architecture --cycles
  after_script: fallow health
lint:
  script:
  - fallow dead-code
";
        assert_eq!(
            texts(source, &["script", "after_script"]),
            [
                "fallow dead-code --unused-files",
                "fallow architecture --cycles",
                "fallow health",
                "fallow dead-code",
            ]
        );
    }
}
