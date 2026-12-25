//! The shell commands of a CI YAML file: the values of command keys such as
//! `run` or `script`, their list items and their block scalars. The migration
//! rewrites only these, so a `name:` or a comment with the same text stays.

use std::ops::Range;

use super::support::yaml::YamlNode;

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
    Folded { line: usize, end: usize },
    /// A quoted value with an escape sequence.
    Escaped {
        line: usize,
        start: usize,
        end: usize,
    },
    /// A plain or quoted value on several lines, up to the line `end`. The
    /// text has `len` bytes from `start` of the first line.
    Continued {
        line: usize,
        start: usize,
        end: usize,
        len: usize,
    },
    /// A plain value in `[...]` or `{...}`, where a comma ends the value.
    Flow {
        line: usize,
        start: usize,
        end: usize,
    },
}

impl Found {
    const fn line(&self) -> usize {
        match self {
            Self::Command { line, .. }
            | Self::Folded { line, .. }
            | Self::Escaped { line, .. }
            | Self::Continued { line, .. }
            | Self::Flow { line, .. } => *line,
        }
    }

    const fn start(&self) -> usize {
        match self {
            Self::Command { start, .. }
            | Self::Escaped { start, .. }
            | Self::Continued { start, .. }
            | Self::Flow { start, .. } => *start,
            Self::Folded { .. } => 0,
        }
    }
}

/// The scalars of a command value: the value itself or the items of a list.
pub(super) fn scalars(node: YamlNode<'_>, found: &mut Vec<Range<usize>>) {
    if let Some(items) = node.as_sequence() {
        for item in items {
            scalars(item, found);
        }
    } else if node.as_str().is_some() {
        found.extend(node.byte_range());
    }
}

/// Whether a scalar is a block (`|` or `>`). Its range can start at the
/// indicator or at the text after it.
fn is_block(source: &str, range: &Range<usize>) -> bool {
    let header = source[..range.start].trim_end();
    let header = header.lines().next_back().unwrap_or_default();
    source[range.clone()].starts_with(['|', '>'])
        || header
            .rsplit([' ', '\t'])
            .find(|word| !word.is_empty())
            .is_some_and(|word| {
                word.starts_with(['|', '>'])
                    && word[1..]
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || matches!(byte, b'+' | b'-'))
            })
}

/// Whether the text after a plain scalar shows that the scalar is in `[...]`
/// or `{...}`. The next sign can be on another line, after comments.
fn ends_in_flow(rest: &str) -> bool {
    rest.lines()
        .map(str::trim_start)
        .find(|line| !line.is_empty() && !line.starts_with('#'))
        .is_some_and(|line| line.starts_with([',', '}', ']']))
}

/// Correct the commands of [`command_spans`] with the positions of the parsed
/// scalars. The scan reads one line at a time, so it does not see a value in
/// `[...]` or `{...}`, or the end of a value on several lines.
pub(super) fn use_scalars(source: &str, scalars: &[Range<usize>], found: &mut Vec<Found>) {
    let mut starts = vec![0];
    starts.extend(source.match_indices('\n').map(|(at, _)| at + 1));
    let line_at = |offset: usize| starts.partition_point(|start| *start <= offset) - 1;
    let mut flow = Vec::new();
    for range in scalars.iter().filter(|range| !is_block(source, range)) {
        let text = source[range.clone()].trim_end();
        let (line, last) = (
            line_at(range.start),
            line_at(range.start + text.len().saturating_sub(1)),
        );
        let quote = text.chars().next().filter(|ch| matches!(ch, '"' | '\''));
        let start = range.start - starts[line] + usize::from(quote.is_some());
        let end = range.start - starts[line] + text.len() - usize::from(quote.is_some());
        if last > line {
            found.retain(|item| !(line..=last).contains(&item.line()));
            flow.push(Found::Continued {
                line,
                start,
                end: last + 1,
                len: end - start,
            });
            continue;
        }
        let is_read = found
            .iter()
            .any(|item| (item.line(), item.start()) == (line, start));
        // The scan reads a plain value up to the end of the line.
        let is_plain_flow = quote.is_none() && ends_in_flow(&source[range.end..]);
        if is_read && !is_plain_flow {
            continue;
        }
        flow.push(match quote {
            None => Found::Flow { line, start, end },
            Some('"') if text.contains('\\') => Found::Escaped { line, start, end },
            Some('\'') if text[1..text.len() - 1].contains('\'') => {
                Found::Escaped { line, start, end }
            }
            Some(_) => Found::Command { line, start, end },
        });
    }
    // The scan reads the opening bracket as the start of a command.
    found.retain(|item| {
        !matches!(item, Found::Command { .. })
            || !flow.iter().any(|flow| flow.line() == item.line())
    });
    found.append(&mut flow);
    // The edits of one line go from its end to its start.
    found.sort_by_key(|item| (item.line(), std::cmp::Reverse(item.start())));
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
            _ => Found::Escaped {
                line: line_index,
                start: at + 1,
                end: body.len(),
            },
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
            found.push(Found::Folded {
                line: content[0],
                end,
            });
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
pub(super) fn command_spans(
    lines: &[String],
    keys: &[&str],
    is_command: impl Fn(usize) -> bool,
) -> Vec<Found> {
    let mut found = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let Some((key, at)) = key_value(&lines[index]) else {
            index += 1;
            continue;
        };
        if !keys.contains(&key) || !is_command(index) {
            index += 1;
            continue;
        }
        let rest = lines[index][at..].trim();
        if !(rest.is_empty() || rest.starts_with('#')) {
            index = value(lines, index, at, &mut found);
            continue;
        }
        // A list of commands. Its items may sit at the indent of the key.
        let key_indent = indent_of(&lines[index]);
        index += 1;
        while index < lines.len() {
            let line = &lines[index];
            if ignorable(line) {
                index += 1;
                continue;
            }
            let item = line.trim_start().starts_with("- ");
            if !item || indent_of(line) < key_indent {
                break;
            }
            index = value(lines, index, indent_of(line) + 2, &mut found);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(source: &str) -> Vec<String> {
        source.split_inclusive('\n').map(str::to_owned).collect()
    }

    fn texts(source: &str, keys: &[&str]) -> Vec<String> {
        let lines = lines(source);
        let mut found = command_spans(&lines, keys, |_| true);
        let document = super::super::support::yaml::parse_with_locations(source).unwrap();
        let mut ranges = Vec::new();
        let mut pending = vec![document.root()];
        while let Some(node) = pending.pop() {
            if let Some(items) = node.as_sequence() {
                pending.extend(items);
            }
            for (key, value) in node.as_mapping().into_iter().flat_map(|map| map.iter()) {
                if keys.contains(&key.as_str().unwrap()) {
                    scalars(value, &mut ranges);
                } else {
                    pending.push(value);
                }
            }
        }
        use_scalars(source, &ranges, &mut found);
        found
            .into_iter()
            .map(|found| match found {
                Found::Command { line, start, end } => lines[line][start..end].to_owned(),
                Found::Folded { line, .. } => format!("folded {line}"),
                Found::Escaped { line, .. } => format!("escaped {line}"),
                Found::Continued {
                    line,
                    start,
                    end,
                    len,
                } => {
                    let text = &lines[line..end].concat()[start..start + len];
                    format!("continued {}", text.replace('\n', "|"))
                }
                Found::Flow { line, start, end } => {
                    format!("flow {}", &lines[line][start..end])
                }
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
    fn flow_values_and_continued_values_use_the_parsed_positions() {
        let source = "\
job:
  script: [\"npx fallow dupes\", npm ci, 'fallow check']
  after_script: [\"a \\\" b\"]
steps:
  - { script: npx fallow dupes }
  - script: npx fallow dead-code
      --unused-exports
  - script: \"fallow check
      --quiet\" # note
  - script: fallow health # note
  - {
      script: fallow check --a --b
    }
  - { name: x,
      script: fallow check, # note
      if: y }
";
        assert_eq!(
            texts(source, &["script", "after_script"]),
            [
                "fallow check",
                "flow npm ci",
                "npx fallow dupes",
                "escaped 2",
                "flow npx fallow dupes",
                "continued npx fallow dead-code|      --unused-exports",
                "continued fallow check|      --quiet",
                "fallow health # note",
                "flow fallow check --a --b",
                "flow fallow check",
            ]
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
