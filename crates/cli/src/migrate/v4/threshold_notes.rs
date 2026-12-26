//! The manual step for a duplication threshold outside the config. The config
//! upgrade cannot see these calls, so it does not keep the v3 test patterns.

use super::super::health_gates::HealthGateOptions;
use super::super::invocations::{
    Threshold, arms_threshold, bare_duplication_override_notes, duplication_threshold,
};
use super::{CommandMode, dynamic_value, key_line};

pub(super) fn script_threshold(command: &str, gates: HealthGateOptions) -> Option<String> {
    let files = gates.duplication;
    match duplication_threshold(command)? {
        Threshold::Set if files.settled => None,
        Threshold::Set | Threshold::OtherConfig => Some(files.advice()),
        Threshold::Zero => Some(
            "V3 ignored a duplication threshold of 0. V4 fails the run on any duplication above 0%. Remove `--threshold 0` to keep the v3 result.".to_owned(),
        ),
        Threshold::Removed => Some(
            "V4 has no `--dupes-threshold` option. Set `duplication.threshold` in the config and repeat the migration, which then keeps the v3 file set.".to_owned(),
        ),
    }
}

impl CommandMode {
    pub(super) fn note_threshold(&mut self, command: &str, line: usize) {
        let note = script_threshold(command, self.health_gates);
        self.notices.extend(note.map(|note| (line, note)));
        self.notices.extend(
            bare_duplication_override_notes(command)
                .into_iter()
                .map(|note| (line, note)),
        );
    }

    /// The CI wrappers pass the threshold input or the extra arguments to a
    /// duplication run or a combined run.
    pub(super) fn note_wrapper_threshold(
        &mut self,
        lines: &[String],
        indices: &[usize],
        [command, args, threshold]: [&str; 3],
    ) {
        let keys = || {
            indices
                .iter()
                .filter_map(|&at| Some((at + 1, key_line(&lines[at])?)))
        };
        let name = keys()
            .find(|(_, key)| key.key == command)
            .map_or("", |(_, key)| key.value);
        let combined = name.is_empty() || dynamic_value(name);
        if !combined && !matches!(name, "dupes" | "duplication") {
            return;
        }
        let notes: Vec<_> = keys()
            .flat_map(|(line, key)| {
                let mut found = Vec::new();
                if key.key == threshold {
                    if let Some(note) = (arms_threshold(key.value) && !key.value.is_empty())
                        .then(|| script_threshold("fallow dupes --threshold 1", self.health_gates))
                        .flatten()
                    {
                        found.push((line, note));
                    }
                } else if key.key == args {
                    let value = block_text(lines, line - 1, key.value);
                    let run = if name.is_empty() {
                        "fallow"
                    } else {
                        "fallow dupes"
                    };
                    let synthetic = format!("{run} {value}");
                    if let Some(note) = script_threshold(&synthetic, self.health_gates) {
                        found.push((line, note));
                    }
                    if name.is_empty() {
                        found.extend(
                            bare_duplication_override_notes(&synthetic)
                                .into_iter()
                                .map(|note| (line, note)),
                        );
                    }
                }
                found
            })
            .collect();
        self.notices.extend(notes);
    }
}

/// The value of a key, or the lines of its block scalar.
pub(super) fn block_text(lines: &[String], at: usize, value: &str) -> String {
    if !value.starts_with(['>', '|']) {
        return value.to_owned();
    }
    let indent = |line: &str| line.len() - line.trim_start().len();
    let parent = indent(&lines[at]);
    let block: Vec<&str> = lines[at + 1..]
        .iter()
        .take_while(|line| line.trim().is_empty() || indent(line) > parent)
        .map(|line| line.trim())
        .collect();
    block.join(" ")
}

#[cfg(test)]
mod tests {
    use super::super::{Note, script_files::old_selection_lines, tests::gitlab, workflow};
    use super::*;

    #[test]
    fn the_advice_follows_the_config_of_the_run() {
        let all = crate::migrate::v4::config::V3TestPatterns::all();
        let advice = |command: &str, config: serde_json::Value| {
            script_threshold(command, HealthGateOptions::from_config(false, &config, all))
        };
        let run = "fallow dupes --threshold 5";
        let links = "ignoreSymlinks";
        assert!(advice(run, serde_json::json!({})).unwrap().contains(links));
        let config = serde_json::json!({"duplication": {"ignoreSymlinks": true}});
        assert!(!advice(run, config).unwrap().contains(links));
        let config = serde_json::json!({"duplication": {"ignoreDefaults": false, "tests": {"ignore": false}}});
        assert!(advice(run, config.clone()).is_none());
        assert!(advice("fallow dupes -c local.json --threshold 5", config).is_some());
        let patterns_only = serde_json::json!({"duplication": {
            "ignoreSymlinks": false,
            "ignore": ["**/*.test.*", "**/*.spec.*", "**/__tests__/**", "**/__mocks__/**"]
        }});
        let note = advice(run, patterns_only).unwrap();
        assert!(note.contains("duplication.tests.ignore"), "{note}");
        assert!(!note.contains("duplication.ignore"), "{note}");
        assert!(!note.contains("ignoreSymlinks"), "{note}");
        // Removing unmatched v3 patterns leaves the live subset settled.
        let spec_only = crate::migrate::v4::config::V3TestPatterns::from_slice(&["**/*.spec.*"]);
        let settled_subset = serde_json::json!({"duplication": {
            "ignoreSymlinks": false,
            "tests": {"ignore": false},
            "ignore": ["**/*.spec.*"]
        }});
        assert!(
            script_threshold(
                run,
                HealthGateOptions::from_config(false, &settled_subset, spec_only)
            )
            .is_none()
        );
    }

    #[test]
    fn a_threshold_outside_the_config_gets_a_manual_step() {
        let notes = |config: serde_json::Value| {
            let gates = HealthGateOptions::from_config(
                false,
                &config,
                crate::migrate::v4::config::V3TestPatterns::all(),
            );
            let mut mode = CommandMode {
                health_gates: gates,
                ..Default::default()
            };
            let source = "\
jobs:
  a:
    steps:
      - run: npx fallow dupes --threshold 5
      - run: |
          fallow duplication \\
            --threshold=5
      - run: fallow --dupes-threshold \"$LIMIT\"
      - uses: fallow-rs/fallow@v3
        with:
          command: dupes
          threshold: 5
      - uses: fallow-rs/fallow@v3
        with:
          command: dupes
          args: >-
            --threshold 5
      - run: fallow dupes --threshold 0
      - run: fallow dupes
      - run: fallow health --threshold 5
      - uses: fallow-rs/fallow@v3
        with:
          command: health
          threshold: 5
";
            workflow(source, &mut Vec::new(), &mut mode);
            let mut job = CommandMode {
                health_gates: gates,
                ..Default::default()
            };
            gitlab(
                "a:\n  variables:\n    FALLOW_COMMAND: dupes\n    FALLOW_THRESHOLD: \"5\"\n",
                &mut Vec::new(),
                &mut job,
            );
            let script = old_selection_lines("fallow dupes \\\n  --threshold 5\n", gates);
            let lines = |notes: &[Note]| {
                let mut lines: Vec<usize> = notes
                    .iter()
                    .filter(|(_, note)| note.contains("threshold"))
                    .map(|(line, _)| *line)
                    .collect();
                lines.sort_unstable();
                lines
            };
            [lines(&mode.notices), lines(&job.notices), lines(&script)]
        };
        let expected = [vec![4, 6, 8, 12, 16, 18], vec![4], vec![1]];
        assert_eq!(notes(serde_json::json!({})), expected);
        for section in [
            serde_json::json!({"ignoreDefaults": false, "tests": {"ignore": false}}),
            serde_json::json!({"tests": {"ignore": true}}),
            serde_json::json!({
                "tests": {"ignore": false},
                "ignore": ["**/*.test.*", "**/*.spec.*", "**/__tests__/**", "**/__mocks__/**"]
            }),
        ] {
            assert_eq!(
                notes(serde_json::json!({"duplication": section})),
                [vec![8, 18], vec![], vec![]]
            );
        }
        // Without tests.ignore: false, four patterns or ignoreDefaults: false alone do not settle tests/.
        for section in [
            serde_json::json!({"ignoreDefaults": false}),
            serde_json::json!({"ignore": ["**/*.test.*", "**/*.spec.*", "**/__tests__/**", "**/__mocks__/**"]}),
        ] {
            assert_eq!(notes(serde_json::json!({"duplication": section})), expected);
        }
    }
}
