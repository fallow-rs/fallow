//! The `run:` value of a CI step: a plain scalar that can fold over
//! lines, a block scalar (`run: |`), or a quoted scalar.

use super::{CiCommand, CiFormat, is_yaml_mapping, strip_yaml_key};

/// Decode a YAML single-quoted or double-quoted scalar: `'a ''b'''` is
/// `a 'b'`, and `"a \"b\""` is `a "b"`. Only a comment can follow the
/// closing quote. `None` when `text` is not one complete quoted scalar.
pub(super) fn quoted_scalar_value(text: &str) -> Option<String> {
    let mut chars = text.char_indices();
    let (_, quote) = chars.next().filter(|(_, ch)| matches!(ch, '\'' | '"'))?;
    let mut value = String::with_capacity(text.len());
    while let Some((index, ch)) = chars.next() {
        match ch {
            '\'' if quote == '\'' => {
                if text[index + 1..].starts_with('\'') {
                    chars.next();
                    value.push('\'');
                    continue;
                }
                return closes_scalar(&text[index + 1..]).then_some(value);
            }
            '"' if quote == '"' => return closes_scalar(&text[index + 1..]).then_some(value),
            '\\' if quote == '"' => {
                let (_, escaped) = chars.next()?;
                value.push(match escaped {
                    'n' => '\n',
                    't' => '\t',
                    other => other,
                });
            }
            other => value.push(other),
        }
    }
    None
}

/// Whether `rest`, the text after a closing quote, holds only a comment.
fn closes_scalar(rest: &str) -> bool {
    let rest = rest.trim_start();
    rest.is_empty() || rest.starts_with('#')
}

/// How the lines after a command key or a list marker form commands.
#[derive(Clone, Copy)]
pub(super) enum ScalarStyle {
    /// A literal block (`|`): each line is a command.
    Literal,
    /// A folded block (`>`): consecutive lines at the indentation of the first
    /// line form one command. A blank line and a line with more indentation
    /// end that command.
    Folded {
        base_indent: Option<usize>,
        joins_next: bool,
    },
    /// A plain or quoted scalar that starts on the line of the key. Each line
    /// continues the command that is already pushed.
    Flow,
}

impl ScalarStyle {
    /// The style of a block scalar with the header `marker`.
    pub(super) fn of_block(marker: &str) -> Self {
        if marker.starts_with('>') {
            Self::Folded {
                base_indent: None,
                joins_next: false,
            }
        } else {
            Self::Literal
        }
    }

    /// Whether a line with `indent` continues the previous command.
    fn continues_command(&mut self, indent: usize) -> bool {
        match self {
            Self::Literal => false,
            Self::Flow => true,
            Self::Folded {
                base_indent,
                joins_next,
            } => {
                let at_base = indent == *base_indent.get_or_insert(indent);
                std::mem::replace(joins_next, at_base) && at_base
            }
        }
    }
}

/// The scalar that the scanner is in, with the column that ends it.
#[derive(Default)]
pub(super) struct MultilineRunState {
    open: Option<(usize, ScalarStyle)>,
    /// The column of a command key whose value starts on a later line.
    key_without_value: Option<usize>,
    /// The indexes of the commands that start with a quote. A quoted scalar
    /// can fold over lines, so it is decoded after its last line is read.
    quoted_commands: Vec<usize>,
}

impl MultilineRunState {
    /// Anchor at the column of the key, or of the `-` of a list item. A
    /// sibling key (`env:`, `with:`) at that column ends the scalar.
    pub(super) fn start(&mut self, column: usize, style: ScalarStyle) {
        self.open = Some((column, style));
    }

    /// The value on this line when the previous command key had none, with the
    /// column of that key. A list or a mapping below the key is not a value.
    pub(super) fn take_value_below_key<'a>(
        &mut self,
        indent: usize,
        trimmed: &'a str,
    ) -> Option<(usize, &'a str)> {
        let column = self.key_without_value.take()?;
        (indent > column && !trimmed.starts_with("- ") && !is_yaml_mapping(trimmed))
            .then_some((column, trimmed))
    }

    /// Read `value`, the first line of the value of the command key at
    /// `column`. A flow sequence, a flow mapping and an alias give no command.
    pub(super) fn start_value(
        &mut self,
        column: usize,
        value: &str,
        line_index: usize,
        commands: &mut Vec<CiCommand>,
        working_directory: Option<String>,
    ) {
        if is_multiline_run_marker(value) {
            self.start(column, ScalarStyle::of_block(value));
        } else if value.is_empty() {
            self.key_without_value = Some(column);
        } else if !value.starts_with(['[', '{', '*']) {
            if value.starts_with(['\'', '"']) {
                self.quoted_commands.push(commands.len());
            }
            commands.push(CiCommand {
                text: value.to_string(),
                working_directory,
                line: line_index,
            });
            self.start(column, ScalarStyle::Flow);
        }
    }

    /// Replace each quoted command with its decoded value.
    pub(super) fn decode_quoted_commands(self, commands: &mut [CiCommand]) {
        for index in self.quoted_commands {
            if let Some(command) = commands.get_mut(index)
                && let Some(value) = quoted_scalar_value(&command.text)
            {
                command.text = value;
            }
        }
    }

    /// A blank line ends the current command of a folded block.
    pub(super) fn observe_blank_line(&mut self) {
        if let Some((_, ScalarStyle::Folded { joins_next, .. })) = &mut self.open {
            *joins_next = false;
        }
    }
}

/// Column of the `run` key itself, past any leading `- ` list indicator.
pub(super) fn run_key_column(line: &str, trimmed: &str) -> usize {
    let base = line.len() - line.trim_start().len();
    match trimmed.strip_prefix("- ") {
        Some(rest) => base + 2 + (rest.len() - rest.trim_start().len()),
        None => base,
    }
}

pub(super) fn push_multiline_run_command(
    line: &str,
    line_index: usize,
    state: &mut MultilineRunState,
    commands: &mut Vec<CiCommand>,
    working_directory: Option<String>,
) -> bool {
    let Some((column, style)) = &mut state.open else {
        return false;
    };

    let trimmed = line.trim();
    let indent = line.len() - line.trim_start().len();
    if indent <= *column || trimmed.is_empty() {
        state.open = None;
        return false;
    }
    if style.continues_command(indent)
        && let Some(last) = commands.last_mut()
    {
        last.text.push(' ');
        last.text.push_str(trimmed);
    } else {
        commands.push(CiCommand {
            text: trimmed.to_string(),
            working_directory,
            line: line_index,
        });
    }
    true
}

/// The value of a line whose key is one of `keys`, without its YAML anchor
/// and tag. The value is empty when it starts on a later line.
fn yaml_command_value<'a>(entry: &'a str, keys: &[&str]) -> Option<&'a str> {
    let value = keys.iter().find_map(|key| strip_yaml_key(entry, key))?;
    let value = strip_node_properties(value);
    Some(if value.starts_with('#') { "" } else { value })
}

/// Finds the keys of a CI file whose scalar value is a shell command.
pub(super) struct CommandKeys {
    format: CiFormat,
    /// The column of the job keys below the current top-level GitLab key.
    job_column: Option<usize>,
    /// Whether the current top-level GitLab key is `variables`.
    in_variables: bool,
}

impl CommandKeys {
    pub(super) fn new(format: CiFormat) -> Self {
        Self {
            format,
            job_column: None,
            in_variables: false,
        }
    }

    /// The column and the value of the command key on `line`. The caller
    /// passes each line that is not part of a scalar.
    ///
    /// A GitLab script key is at the top level or directly in a job. The same
    /// name in a deeper mapping, such as the `variables` of a job, is data.
    pub(super) fn value<'a>(&mut self, line: &str, trimmed: &'a str) -> Option<(usize, &'a str)> {
        let column = run_key_column(line, trimmed);
        let value = match self.format {
            CiFormat::GitHub => {
                let entry = trimmed.strip_prefix("- ").map_or(trimmed, str::trim);
                yaml_command_value(entry, &["run"])
            }
            CiFormat::GitLab => {
                if column == 0 {
                    self.in_variables = trimmed.starts_with("variables:");
                    self.job_column = None;
                } else if *self.job_column.get_or_insert(column) != column || self.in_variables {
                    return None;
                }
                yaml_command_value(trimmed, &["script", "before_script", "after_script"])
            }
        };
        value.map(|value| (column, value))
    }
}

/// `value` without its leading YAML anchor (`&name`) and tag (`!name`). A
/// plain scalar cannot start with either character.
pub(super) fn strip_node_properties(value: &str) -> &str {
    let mut value = value.trim();
    while value.starts_with(['&', '!']) {
        value = value
            .split_once(char::is_whitespace)
            .map_or("", |(_, rest)| rest.trim_start());
    }
    value
}

/// Recognize a YAML block scalar header on a `run:` value.
///
/// Accepts the literal (`|`) and folded (`>`) styles with any combination of a
/// chomping indicator (`-`, `+`) and an explicit indentation indicator (`1`-`9`),
/// in either order, matching the YAML block header grammar. A header carrying a
/// trailing comment is still not recognized.
pub(super) fn is_multiline_run_marker(value: &str) -> bool {
    let mut chars = value.chars();
    if !matches!(chars.next(), Some('|' | '>')) {
        return false;
    }

    let mut chomping = false;
    let mut indentation = false;
    for ch in chars {
        match ch {
            '-' | '+' if !chomping => chomping = true,
            '1'..='9' if !indentation => indentation = true,
            _ => return false,
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::super::{CiFormat, extract_ci_commands, extract_ci_steps};

    #[test]
    fn github_actions_quoted_run_values() {
        let content = r#"
jobs:
  build:
    steps:
      - name: single
        run: 'node scripts/single.js artifacts >> "$GITHUB_STEP_SUMMARY"'
      - name: double
        run: "node scripts/double.js"
      - run: 'echo ''quoted'' && node scripts/escaped.js' # trailing comment
      - run: "node scripts/escaped-double.js \"$ARG\""
"#;
        let commands = extract_ci_commands(content);
        assert_eq!(
            commands,
            [
                r#"node scripts/single.js artifacts >> "$GITHUB_STEP_SUMMARY""#,
                "node scripts/double.js",
                "echo 'quoted' && node scripts/escaped.js",
                r#"node scripts/escaped-double.js "$ARG""#,
            ]
        );
    }

    #[test]
    fn github_actions_quoted_run_value_over_lines() {
        let content = r"
jobs:
  build:
    steps:
      - run: 'node scripts/long.js
          --flag value'
      - run: npm test
";
        let commands = extract_ci_commands(content);
        assert_eq!(commands, ["node scripts/long.js --flag value", "npm test"]);
    }

    #[test]
    fn gitlab_ci_quoted_script_items() {
        let content = r#"
build:
  script:
    - 'node scripts/single.js'
    - "node scripts/double.js"
"#;
        let commands = extract_ci_commands(content);
        assert_eq!(
            commands,
            ["node scripts/single.js", "node scripts/double.js"]
        );
    }

    #[test]
    fn gitlab_ci_scalar_script_forms() {
        let content = r#"
build:
  before_script: node scripts/inline.js
  script:
    - |
      node scripts/block.js
      npx tool
    - npm test
  after_script: |-
    node scripts/after.js
  variables:
    script: node scripts/variable.js
folded:
  script:
    - >
      node
      scripts/folded.js

      npm run lint
lint:
  script: ["node scripts/flow.js"]
anchored:
  before_script: # the setup
    - node scripts/commented.js
  script: &shared
    - node scripts/anchored.js
    - &block |
      node scripts/anchored-block.js
  after_script: !reference [.shared, script]
"#;
        let commands: Vec<String> = extract_ci_steps(content, CiFormat::GitLab)
            .into_iter()
            .map(|command| command.text)
            .collect();
        assert_eq!(
            commands,
            [
                "node scripts/inline.js",
                "node scripts/block.js",
                "npx tool",
                "npm test",
                "node scripts/after.js",
                "node scripts/folded.js",
                "npm run lint",
                "node scripts/commented.js",
                "node scripts/anchored.js",
                "node scripts/anchored-block.js",
            ]
        );
    }

    #[test]
    fn github_actions_value_after_the_key_line() {
        let content = r"
defaults:
  run:
    shell: bash
jobs:
  build:
    strategy:
      matrix:
        description:
          - |-
            npx not-a-command
    steps:
      - run: # comment
          node scripts/a.js
          --flag
      - run: &shared
          node scripts/b.js
      - run: >-
          node
          scripts/c.js
        env:
          A: b
      - run: *shared
";
        assert_eq!(
            extract_ci_commands(content),
            [
                "node scripts/a.js --flag",
                "node scripts/b.js",
                "node scripts/c.js"
            ]
        );
    }

    /// The `script` input of `actions/github-script` is JavaScript.
    #[test]
    fn workflow_script_input_is_not_a_command() {
        let content = r"
jobs:
  comment:
    steps:
      - uses: actions/github-script@v7
        with:
          script: node scripts/not-a-command.js
      - run: npm test
";
        assert_eq!(extract_ci_commands(content), ["npm test"]);
    }
}
