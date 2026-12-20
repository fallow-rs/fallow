//! The manual step for a duplication threshold outside the config. The config
//! upgrade cannot see these calls, so it does not keep the v3 test patterns.

use super::super::{config::script_threshold_note, health_gates::HealthGateOptions};
use super::{CommandMode, arms_threshold, dynamic_value, gates_duplication, key_line};

pub(super) fn script_threshold(command: &str, gates: HealthGateOptions) -> Option<String> {
    (!gates.skips_test_files && gates_duplication(command)).then(script_threshold_note)
}

impl CommandMode {
    pub(super) fn note_threshold(&mut self, command: &str, line: usize) {
        let note = script_threshold(command, self.health_gates);
        self.notices.extend(note.map(|note| (line, note)));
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
        let gate = keys().find(|(_, key)| {
            (key.key == threshold && arms_threshold(key.value))
                || (key.key == args
                    && (gates_duplication(&format!("fallow dupes {}", key.value))
                        || (combined && gates_duplication(&format!("fallow {}", key.value)))))
        });
        if let Some((line, _)) = gate.filter(|_| !self.health_gates.skips_test_files) {
            self.notices.push((line, script_threshold_note()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Note, script_files::old_selection_lines, tests::gitlab, workflow};
    use super::*;

    #[test]
    fn a_threshold_outside_the_config_gets_a_manual_step() {
        let notes = |config: serde_json::Value| {
            let gates = HealthGateOptions::from_config(false, &config);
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
          args: --threshold 5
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
            let step = script_threshold_note();
            let lines = |notes: &[Note]| {
                let mut lines: Vec<usize> = notes
                    .iter()
                    .filter(|(_, note)| note.contains(&step))
                    .map(|(line, _)| *line)
                    .collect();
                lines.sort_unstable();
                lines
            };
            [lines(&mode.notices), lines(&job.notices), lines(&script)]
        };
        let expected = [vec![4, 6, 8, 12, 16], vec![4], vec![1]];
        assert_eq!(notes(serde_json::json!({})), expected);
        for section in [
            serde_json::json!({"ignoreDefaults": false}),
            serde_json::json!({"tests": {"ignore": true}}),
            serde_json::json!({"ignore": ["**/*.test.*", "**/*.spec.*", "**/__tests__/**", "**/__mocks__/**"]}),
        ] {
            assert_eq!(
                notes(serde_json::json!({"duplication": section})),
                [const { Vec::<usize>::new() }; 3]
            );
        }
    }
}
