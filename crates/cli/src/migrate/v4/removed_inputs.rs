//! Action inputs and GitLab variables that version 4 rejects.
//!
//! The version 4 wrappers exit 2 for each name in
//! `action/scripts/removed-inputs.sh` and `ci/gitlab-ci.yml`. Each name that
//! the migration does not rewrite gets a note with its replacement.

use rustc_hash::FxHashSet;

use super::super::action_outputs::old_pin;
use super::{Note, dynamic_value, key_line, line_of, support::yaml::YamlNode};

#[derive(Clone, Copy)]
enum Replacement {
    /// A key of the Fallow config.
    Config(&'static str),
    /// An option in the extra arguments.
    Option(&'static str),
    /// Another input or variable, by its Action name.
    Input(&'static str),
}

use Replacement::{Config, Input, Option as Flag};

/// The names use the Action spelling. A GitLab variable has the same name
/// with a `FALLOW_` prefix, in upper case and with underscores.
const REMOVED: &[(&str, Replacement)] = &[
    ("issue-types", Input("only-rules")),
    ("only", Input("only-analyses")),
    ("skip", Input("skip-analyses")),
    ("fail-on-issues", Input("findings-gate")),
    ("dupes-mode", Config("duplication.mode")),
    ("min-tokens", Config("duplication.minTokens")),
    ("min-lines", Config("duplication.minLines")),
    ("threshold", Config("duplication.threshold")),
    ("skip-local", Config("duplication.skipLocal")),
    ("cross-language", Config("duplication.crossLanguage")),
    ("ignore-imports", Config("duplication.ignoreImports")),
    ("max-cyclomatic", Config("health.maxCyclomatic")),
    ("max-cognitive", Config("health.maxCognitive")),
    ("max-crap", Config("health.maxCrap")),
    ("max-file-lines", Config("health.maxFileLines")),
    ("top", Flag("--top")),
    ("sort", Flag("--sort")),
    ("file-scores", Flag("--file-scores")),
    ("hotspots", Flag("--hotspots")),
    ("targets", Flag("--targets")),
    ("complexity", Flag("--complexity")),
    ("since", Flag("--since")),
    ("min-commits", Flag("--min-commits")),
    ("min-invocations-hot", Flag("--min-invocations-hot")),
    ("min-observation-volume", Flag("--min-observation-volume")),
    ("low-traffic-threshold", Flag("--low-traffic-threshold")),
    ("production-dead-code", Config("production.deadCode")),
    ("production-health", Config("production.health")),
    ("production-dupes", Config("production.duplication")),
    ("dead-code-baseline", Input("baseline")),
    ("health-baseline", Input("baseline")),
    ("dupes-baseline", Input("baseline")),
    ("audit-dead-code-baseline", Input("baseline")),
    ("audit-health-baseline", Input("baseline")),
    ("audit-dupes-baseline", Input("baseline")),
    ("include-entry-exports", Config("includeEntryExports")),
    ("type-aware-projects", Config("typeAware.projects")),
    ("type-aware-require", Config("typeAware.require")),
];

/// The spelling of a CI wrapper.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Wrapper {
    Action,
    GitLab,
}

impl Wrapper {
    fn name(self, action: &str) -> String {
        match self {
            Self::Action => action.to_owned(),
            Self::GitLab => format!("FALLOW_{}", action.replace('-', "_").to_uppercase()),
        }
    }

    fn replacement(self, name: &str) -> Option<Replacement> {
        REMOVED
            .iter()
            .find(|(action, _)| self.name(action) == name)
            .map(|(_, replacement)| *replacement)
    }

    /// The note for a removed name, or for a removed command name.
    fn note(self, name: &str, value: Option<&str>) -> Option<String> {
        // An empty value is the same as no value for both wrappers.
        if value.is_some_and(str::is_empty) {
            return None;
        }
        let shown = value.filter(|value| !dynamic_value(value) && !value.contains('\n'));
        if name == self.name("command") {
            let new = match shown? {
                "check" => "dead-code",
                "dupes" => "duplication",
                _ => return None,
            };
            return Some(format!(
                "V4 removed `{name}: {}`. Use `{name}: {new}`",
                shown?
            ));
        }
        let advice = match self.replacement(name)? {
            Config("duplication.mode") => match shown.map(str::to_ascii_lowercase).as_deref() {
                Some("strict" | "mild") => {
                    "Set `duplication.mode` to `exact` in the Fallow config".to_owned()
                }
                Some("weak") => {
                    "Set `duplication.mode` to `exact` and `duplication.normalization.ignoreStringValues` to `true` in the Fallow config".to_owned()
                }
                Some("semantic") => {
                    "Set `duplication.mode` to `loose` in the Fallow config (set `duplication.normalization.consistentIdentifiers` to `false` to keep v3 matches)".to_owned()
                }
                _ => {
                    "Set `duplication.mode` to `exact`, `structural` or `loose` in the Fallow config. V4 rejects `strict`, `mild`, `weak` and `semantic` (`strict` and `mild` map to `exact`, `weak` maps to `exact` with `duplication.normalization.ignoreStringValues: true`, and `semantic` maps to `loose` with `duplication.normalization.consistentIdentifiers: false` to keep v3 matches)".to_owned()
                }
            },
            Config(key) => match shown {
                Some(value) if !value.contains([',', ' ']) => {
                    format!("Set `{key}` to `{value}` in the Fallow config")
                }
                _ => format!("Set `{key}` in the Fallow config"),
            },
            Flag(option) => {
                let args = self.name("args");
                match shown {
                    Some("false") => return Some(format!("V4 removed `{name}`. Remove this line")),
                    Some("true") | None => format!("Add `{option}` to `{args}`"),
                    Some(value) => format!("Add `{option} {value}` to `{args}`"),
                }
            }
            Input("baseline") => format!(
                "Use `{}`. One v4 baseline file holds the entries of all analyses",
                self.name("baseline")
            ),
            Input(new) => format!("Use `{}`", self.name(new)),
        };
        Some(format!("V4 removed `{name}`. {advice}"))
    }

    /// The advice for the extra arguments in a flow mapping, which gets no
    /// edit.
    fn args_note(self, name: &str, args: &str, inputs: YamlNode<'_>) -> Option<String> {
        if name != self.name("args") {
            return None;
        }
        let command = inputs.get(&self.name("command"));
        let command = command.and_then(|node| node.as_str());
        // A GitLab job can inherit its command.
        let command = command.or_else(|| matches!(self, Self::Action).then_some(""));
        let hints = super::super::invocations::wrapper_hints(command, args).join(" ");
        (!hints.is_empty()).then(|| {
            let hints = hints.trim_end_matches('.');
            format!("Check `{name}` by hand. {hints}")
        })
    }
}

/// The advice for a GitLab variable on a line that has no automatic edit. The
/// names have a prefix, so they are safe to find in any text.
pub(super) fn variable_hint(word: &str) -> Option<String> {
    Some(match Wrapper::GitLab.replacement(word)? {
        Config(key) => format!("Set `{key}` in the Fallow config for `{word}`."),
        Flag(option) => format!("Use `{option}` in `FALLOW_ARGS` for `{word}`."),
        Input(new) => format!("Use `{}` for `{word}`.", Wrapper::GitLab.name(new)),
    })
}

/// A removed name in the source, before any edit.
pub(super) struct Found {
    line: usize,
    name: String,
    note: String,
}

impl Found {
    pub(super) fn into_note(self) -> Note {
        (self.line, format!("{}.", self.note))
    }
}

/// Find each removed name in a document. The search follows the parsed
/// mappings, so it includes flow mappings, anchors and composite actions.
pub(super) fn find(source: &str, root: YamlNode<'_>, wrapper: Wrapper) -> Vec<Found> {
    let mut found = Vec::new();
    let mut seen = FxHashSet::default();
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        if let Some(items) = node.as_sequence() {
            pending.extend(items);
            continue;
        }
        let Some(map) = node.as_mapping() else {
            continue;
        };
        pending.extend(map.iter().map(|(_, value)| value));
        let inputs = match wrapper {
            Wrapper::GitLab => Some(node),
            Wrapper::Action => map
                .get("uses")
                .and_then(|uses| uses.as_str()?.strip_prefix("fallow-rs/fallow@"))
                .filter(|pin| !old_pin(pin))
                .and_then(|_| node.get("with")),
        };
        let entries = inputs.and_then(|inputs| inputs.as_mapping());
        for (key, value) in entries.into_iter().flat_map(|map| map.iter()) {
            let (Some(name), Some(span)) = (key.as_str(), key.byte_range()) else {
                continue;
            };
            let raw = value
                .byte_range()
                .map(|span| source[span].trim().trim_matches(['"', '\'']));
            let text = value.as_str().or(raw);
            let is_flow = inputs
                .and_then(|inputs| inputs.byte_range())
                .is_some_and(|span| source[span].starts_with('{'));
            let note = wrapper
                .note(name, text)
                .or_else(|| wrapper.args_note(name, text.filter(|_| is_flow)?, inputs?));
            let Some(note) = note else {
                continue;
            };
            if seen.insert(span.start) {
                found.push(Found {
                    line: line_of(source, span.start),
                    name: name.to_owned(),
                    note,
                });
            }
        }
    }
    found.sort_by_key(|entry| entry.line);
    found
}

fn names(text: &str, word: &str) -> bool {
    text.split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '-' && ch != '_')
        .any(|part| part == word)
}

/// Add a note for each removed name that no edit replaced and no other note
/// names. `source` has the lines before the edits.
pub(super) fn note_remaining(
    found: Vec<Found>,
    source: &str,
    lines: &[String],
    notes: &mut Vec<Note>,
) {
    let before: Vec<&str> = source.lines().collect();
    for entry in found {
        let at = entry.line - 1;
        let old = before.get(at).and_then(|line| key_line(line));
        let new = lines.get(at).and_then(|line| key_line(line));
        // In a flow mapping the first key of the line is the parent.
        let edited = old
            .filter(|key| key.key == entry.name)
            .is_some_and(|old| new.is_none_or(|new| old.key != new.key || old.value != new.value));
        let noted = notes
            .iter()
            .any(|(line, note)| *line == entry.line && names(note, &entry.name));
        if !edited && !noted {
            notes.push((entry.line, entry.note));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{CommandMode, tests::gitlab, workflow};
    use super::*;

    /// The rows of the `REMOVED` heredoc that a CI wrapper reads.
    fn runtime_names(path: &str) -> Vec<String> {
        let path = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
            .join("../..")
            .join(path);
        let text = std::fs::read_to_string(&path).unwrap();
        let (_, rest) = text.split_once("<<'REMOVED'\n").unwrap();
        rest.lines()
            .take_while(|line| line.trim() != "REMOVED")
            .map(|line| line.split_whitespace().next().unwrap().to_owned())
            .collect()
    }

    type Migrate = fn(&str, &mut Vec<Note>, &mut CommandMode) -> String;

    fn assert_reported(name: &str, value: &str, source: &str, migrate: Migrate) {
        let mut mode = CommandMode::default();
        let mut notes = Vec::new();
        let after = migrate(source, &mut notes, &mut mode);
        let line = source.lines().position(|text| text.contains(name)).unwrap() + 1;
        let rewritten = !after
            .lines()
            .any(|text| text.contains(&format!("{name}: {value}")));
        let noted = notes
            .iter()
            .any(|(at, note)| *at == line && names(note, name));
        assert!(rewritten || noted, "{name} is silent: {notes:?}\n{after}");
    }

    #[test]
    fn each_name_that_a_v4_wrapper_rejects_gets_an_edit_or_a_note() {
        let inputs = runtime_names("action/scripts/removed-inputs.sh");
        let variables = runtime_names("ci/gitlab-ci.yml");
        assert!(inputs.len() > 30 && variables.len() > 30);
        for (name, value) in inputs
            .iter()
            .map(|name| (name.as_str(), "unused-files"))
            .chain([("command", "check"), ("command", "dupes")])
        {
            for step in [
                format!("        with:\n          {name}: {value}\n"),
                format!("        with: {{ {name}: {value} }}\n"),
                format!("        with: &shared\n          {name}: {value}\n"),
            ] {
                let source =
                    format!("jobs:\n  a:\n    steps:\n      - uses: fallow-rs/fallow@v3\n{step}");
                assert_reported(name, value, &source, workflow);
            }
        }
        for (name, value) in variables
            .iter()
            .map(|name| (name.as_str(), "unused-files"))
            .chain([("FALLOW_COMMAND", "check"), ("FALLOW_COMMAND", "dupes")])
        {
            for source in [
                format!("variables:\n  {name}: {value}\n"),
                format!("a:\n  variables: {{ {name}: {value} }}\n"),
                format!(".shared: &shared\n  {name}: {value}\na:\n  variables:\n    <<: *shared\n"),
                format!("a:\n  rules:\n    - variables:\n        {name}: {value}\n"),
            ] {
                assert_reported(name, value, &source, gitlab);
            }
        }
    }

    #[test]
    fn the_note_names_the_replacement_and_the_value() {
        let source = "\
jobs:
  a:
    steps:
      - uses: fallow-rs/fallow@v3
        with:
          command: dupes
          threshold: 5
          top: 20
          hotspots: 'true'
          targets: false
          sort: ''
          max-crap: ${{ inputs.crap }}
          health-baseline: b.json
";
        let mut notes = Vec::new();
        workflow(source, &mut notes, &mut CommandMode::default());
        let expected = [
            (
                7,
                "V4 removed `threshold`. Set `duplication.threshold` to `5` in the Fallow config",
            ),
            (8, "V4 removed `top`. Add `--top 20` to `args`"),
            (9, "V4 removed `hotspots`. Add `--hotspots` to `args`"),
            (10, "V4 removed `targets`. Remove this line"),
            (
                12,
                "V4 removed `max-crap`. Set `health.maxCrap` in the Fallow config",
            ),
            (
                13,
                "V4 removed `health-baseline`. Use `baseline`. One v4 baseline file holds the entries of all analyses",
            ),
        ];
        assert_eq!(
            notes,
            expected
                .map(|(line, note)| (line, note.to_owned()))
                .to_vec()
        );
    }

    #[test]
    fn extra_arguments_in_a_flow_mapping_get_a_note() {
        let action = "jobs:\n  a:\n    steps:\n      - uses: fallow-rs/fallow@v4\n        with: { command: dead-code, args: \"--output json\" }\n";
        let variables =
            "a:\n  variables: { FALLOW_COMMAND: dead-code, FALLOW_ARGS: \"--output json\" }\n";
        for (source, name, line, migrate) in [
            (action, "args", 5, workflow as Migrate),
            (variables, "FALLOW_ARGS", 2, gitlab),
        ] {
            let mut notes = Vec::new();
            let after = migrate(source, &mut notes, &mut CommandMode::default());
            assert_eq!(after, source);
            let start = format!("Check `{name}` by hand. ");
            assert!(
                notes.iter().any(|(at, note)| *at == line
                    && note.starts_with(&start)
                    && note.contains("--output")),
                "{notes:?}"
            );
        }
    }
}
