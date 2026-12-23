//! Action inputs and GitLab variables that the version 4 command does not use.
//!
//! The version 4 wrappers exit 2 for such an input. The migration cannot tell
//! which of the two is wrong, the input or the command, so it adds a note and
//! keeps the input. The rules come from the table in the GitLab template.

use rustc_hash::{FxHashMap, FxHashSet};

use super::super::action_outputs::old_pin;
use super::gitlab_jobs::{Jobs, Setting};
use super::support::{ci_input_rules, yaml::YamlNode};
use super::{Note, dynamic_value, line_of};

/// The name of a run without a command in the table.
const COMBINED: &str = "combined";

struct Rule {
    input: &'static str,
    variable: &'static str,
    kind: &'static str,
    commands: Vec<&'static str>,
}

fn rules() -> Vec<Rule> {
    ci_input_rules()
        .filter_map(|row| {
            let mut words = row.split_whitespace();
            Some(Rule {
                input: words.next()?,
                variable: words.next()?,
                kind: words.next()?,
                commands: words.collect(),
            })
        })
        .collect()
}

impl Rule {
    /// Whether the wrappers read the value as set. An expression can give any
    /// value.
    fn is_set_by(&self, value: &str) -> bool {
        match self.kind {
            _ if value.is_empty() => false,
            _ if dynamic_value(value) => true,
            "switch" => value == "true",
            "number" => value != "0",
            _ => true,
        }
    }

    /// The name in version 4, then the name in version 3.
    fn names(&self, name: &'static str) -> [&'static str; 2] {
        let old = match name {
            "only-analyses" => "only",
            "skip-analyses" => "skip",
            "FALLOW_ONLY_ANALYSES" => "FALLOW_ONLY",
            "FALLOW_SKIP_ANALYSES" => "FALLOW_SKIP",
            _ => name,
        };
        [name, old]
    }

    /// The commands that use the input, as advice.
    fn commands(&self, key: &str, without: &str) -> String {
        let names: Vec<String> = self
            .commands
            .iter()
            .filter(|name| **name != COMBINED)
            .map(|name| format!("`{key}: {name}`"))
            .collect();
        let mut text = match names.split_last() {
            Some((last, [])) => last.clone(),
            Some((last, rest)) => format!("{} or {last}", rest.join(", ")),
            None => String::new(),
        };
        if self.commands.contains(&COMBINED) {
            text.push_str(" or ");
            text.push_str(without);
        }
        text
    }
}

/// The version 4 name of a command, or `None` when the wrappers reject it or
/// an expression selects it.
fn command_name(rules: &[Rule], value: &str) -> Option<&'static str> {
    let name = match value {
        "" => COMBINED,
        "check" => "dead-code",
        "dupes" => "duplication",
        name => name,
    };
    rules
        .iter()
        .flat_map(|rule| &rule.commands)
        .find(|command| **command == name)
        .copied()
}

fn exits(value: &str) -> &'static str {
    if dynamic_value(value) {
        "V4 exits with code 2 when this expression sets a value"
    } else {
        "V4 exits with code 2"
    }
}

/// The notes for each step that uses the Action, also in a composite action.
pub(super) fn action_notes(source: &str, root: YamlNode<'_>) -> Vec<Note> {
    let rules = rules();
    let mut notes = Vec::new();
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        if let Some(items) = node.as_sequence() {
            pending.extend(items);
            continue;
        }
        let Some(map) = node.as_mapping() else {
            continue;
        };
        pending.extend(map.values());
        let current = map
            .get("uses")
            .and_then(|uses| uses.as_str()?.strip_prefix("fallow-rs/fallow@"))
            .is_some_and(|pin| !old_pin(pin));
        if current && let Some(inputs) = node.get("with") {
            notes.extend(step_notes(&rules, source, inputs));
        }
    }
    // An anchor gives the same step more than once.
    let mut seen = FxHashSet::default();
    notes.retain(|note| seen.insert(note.clone()));
    notes.sort();
    notes
}

fn step_notes(rules: &[Rule], source: &str, inputs: YamlNode<'_>) -> Vec<Note> {
    let selected = inputs.get("command").and_then(|value| value.scalar_text());
    let Some(command) = command_name(rules, selected.unwrap_or_default()) else {
        return Vec::new();
    };
    let run = if command == COMBINED {
        "a step without a command".to_owned()
    } else {
        format!("`command: {command}`")
    };
    let mut notes = Vec::new();
    for rule in rules
        .iter()
        .filter(|rule| !rule.commands.contains(&command))
    {
        let name = rule.input;
        let entry = inputs.as_mapping().and_then(|map| {
            map.iter().find(|(key, _)| {
                key.as_str()
                    .is_some_and(|key| rule.names(name).contains(&key))
            })
        });
        let Some((key, value)) = entry else { continue };
        let value = value.scalar_text().unwrap_or_default();
        if rule.is_set_by(value) {
            notes.push((
                key.byte_range()
                    .map_or(1, |span| line_of(source, span.start)),
                format!(
                    "{}, because {run} does not accept `{name}`. Remove `{name}`, or use it with {}.",
                    exits(value),
                    rule.commands("command", "without a command")
                ),
            ));
        }
    }
    notes
}

/// The notes for each job that runs the Fallow template, by file. Jobs that
/// share a variable and a command share one note.
pub(super) fn gitlab_notes(jobs: &Jobs) -> FxHashMap<String, Vec<Note>> {
    let rules = rules();
    let parents = jobs.parents();
    let mut found: Vec<(&Setting, &Rule, &'static str, Vec<&str>)> = Vec::new();
    for name in &jobs.order {
        let job = jobs.resolve(name);
        if (name.starts_with('.') && parents.contains(name.as_str())) || !job.runs_template() {
            continue;
        }
        for run in job.runs() {
            let text = |setting: &Setting| setting.value.clone().unwrap_or_default();
            let selected = run.get("FALLOW_COMMAND").map(text).unwrap_or_default();
            let Some(command) = command_name(&rules, &selected) else {
                continue;
            };
            for rule in rules
                .iter()
                .filter(|rule| !rule.commands.contains(&command))
            {
                let Some(setting) = rule
                    .names(rule.variable)
                    .into_iter()
                    .find_map(|name| run.get(name))
                    .filter(|setting| rule.is_set_by(&text(setting)))
                else {
                    continue;
                };
                let same = found.iter_mut().find(|(other, other_rule, used, _)| {
                    (&other.path, other.line, *used) == (&setting.path, setting.line, command)
                        && other_rule.variable == rule.variable
                });
                match same {
                    Some((.., names)) if names.contains(&name.as_str()) => {}
                    Some((.., names)) => names.push(name),
                    None => found.push((setting, rule, command, vec![name])),
                }
            }
        }
    }
    let mut notes: FxHashMap<String, Vec<Note>> = FxHashMap::default();
    for (setting, rule, command, names) in found {
        let name = rule.variable;
        let run = if command == COMBINED {
            "a run without `FALLOW_COMMAND`".to_owned()
        } else {
            format!("`FALLOW_COMMAND: {command}`")
        };
        let list = names
            .iter()
            .map(|name| format!("`{name}`"))
            .collect::<Vec<_>>()
            .join(", ");
        notes.entry(setting.path.clone()).or_default().push((
            setting.line,
            format!(
                "{}, because {run} does not accept `{name}`. Set `{name}` to an empty string for {list}, or use it with {}.",
                exits(setting.value.as_deref().unwrap_or_default()),
                rule.commands("FALLOW_COMMAND", "without `FALLOW_COMMAND`")
            ),
        ));
    }
    for notes in notes.values_mut() {
        notes.sort();
    }
    notes
}

/// The notes for a pipeline file that no other file includes.
pub(super) fn pipeline_notes(source: &str, root: YamlNode<'_>) -> Vec<Note> {
    let mut jobs = Jobs::default();
    jobs.collect(source, "", root);
    gitlab_notes(&jobs).remove("").unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notes(source: &str, read: fn(&str, YamlNode<'_>) -> Vec<Note>) -> Vec<Note> {
        let document = super::super::support::yaml::parse_with_locations(source).unwrap();
        read(source, document.root())
    }

    fn lines(notes: &[Note]) -> Vec<(usize, &str)> {
        notes
            .iter()
            .map(|(line, note)| {
                let (_, rest) = note.split_once("does not accept `").unwrap();
                (*line, rest.split_once('`').unwrap().0)
            })
            .collect()
    }

    #[test]
    fn the_template_holds_the_input_rules() {
        let rules = rules();
        assert!(rules.len() > 15);
        for rule in rules {
            assert!(rule.variable.starts_with("FALLOW_"), "{}", rule.variable);
            assert!(["switch", "number", "text"].contains(&rule.kind));
            assert!(!rule.commands.is_empty(), "{}", rule.input);
        }
    }

    #[test]
    fn a_step_gets_a_note_for_each_input_that_the_command_does_not_use() {
        let source = "\
jobs:
  a:
    steps:
      - uses: fallow-rs/fallow@v3
        with:
          command: health
          only: dead-code
          gate: all
          tolerance: 0
          trend: true
          save-regression-baseline: ''
      - uses: fallow-rs/fallow@v3
        with:
          score: true
          trend: false
          coverage: coverage.json
          save-snapshot: ${{ inputs.snapshot }}
      - uses: fallow-rs/fallow@v3
        with: { command: '${{ matrix.command }}', gate: all }
      - uses: fallow-rs/fallow@v3
        with: { command: dupes, min-score: 5 }
";
        let notes = notes(source, action_notes);
        assert_eq!(
            lines(&notes),
            [
                (7, "only-analyses"),
                (8, "gate"),
                (14, "score"),
                (17, "save-snapshot"),
                (21, "min-score"),
            ]
        );
        assert_eq!(
            notes[0].1,
            "V4 exits with code 2, because `command: health` does not accept `only-analyses`. Remove `only-analyses`, or use it with `command: audit` or without a command."
        );
        assert!(notes[3].1.contains("when this expression sets a value"));
    }

    #[test]
    fn a_job_gets_a_note_for_the_variables_of_its_final_command() {
        let source = "\
variables:
  FALLOW_SCORE: 'true'
  FALLOW_ONLY: dead-code
.tags:
  tags: [linux]
.base:
  extends: [.fallow, .tags]
  variables: { FALLOW_COMMAND: health }
cleared:
  extends: .base
  variables: { FALLOW_ONLY: '' }
global:
  extends: .base
bare:
  extends: .fallow
filtered:
  extends: .fallow
  inherit: { variables: [FALLOW_ONLY] }
rules:
  extends: .fallow
  rules:
    - if: $NIGHTLY
      variables: { FALLOW_COMMAND: audit, FALLOW_SCORE: '', FALLOW_MIN_SCORE: '3' }
    - when: never
matrix:
  extends: .fallow
  variables: { FALLOW_SCORE: '' }
  parallel:
    matrix:
      - FALLOW_COMMAND: [security, audit]
direct:
  script: fallow health
  variables: { FALLOW_COMMAND: health, FALLOW_AUDIT_GATE: all }
";
        let notes = notes(source, pipeline_notes);
        assert_eq!(
            lines(&notes),
            [
                (2, "FALLOW_SCORE"),
                (3, "FALLOW_ONLY_ANALYSES"),
                (3, "FALLOW_ONLY_ANALYSES"),
                (23, "FALLOW_MIN_SCORE"),
            ]
        );
        assert!(notes[0].1.contains("for `bare`,"), "{}", notes[0].1);
        assert!(notes[1].1.contains("health` does not") && notes[1].1.contains("for `global`,"));
        assert!(notes[2].1.contains("security` does not") && notes[2].1.contains("for `matrix`,"));
    }
}
