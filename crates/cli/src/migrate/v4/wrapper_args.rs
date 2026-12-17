//! Extra CLI arguments in a GitHub Action step or GitLab variables mapping.

use super::super::invocations;
use super::{CommandMode, Note, dynamic_value, key_line, render};

fn can_rewrite(
    args: &str,
    value: &str,
    selected: Option<&str>,
    unknown: bool,
    line: usize,
    notes: &mut Vec<Note>,
) -> bool {
    let mut words = value.split_whitespace().take_while(|word| *word != "--");
    let summary = words.clone().any(|word| word == "--summary");
    let targeted = matches!(
        selected,
        Some(
            "dead-code"
                | "check"
                | "security"
                | "dupes"
                | "duplication"
                | "health"
                | "audit"
                | "fix"
        )
    );
    let dynamic = dynamic_value(value);
    if !unknown && !dynamic {
        return summary || targeted;
    }
    if summary {
        notes.push((line, invocations::SUMMARY_NOTE.to_owned()));
    }
    let affected = words.any(|word| {
        matches!(
            word.split('=').next(),
            Some(
                "--trace"
                    | "--trace-file"
                    | "--trace-dependency"
                    | "--symbol-impact"
                    | "--impact-closure"
                    | "--type-aware"
                    | "--no-type-aware"
                    | "--type-aware-require"
                    | "--no-package-baselines"
                    | "--explain"
            )
        )
    });
    if affected || (dynamic && (unknown || targeted)) {
        notes.push((
            line,
            format!(
                "Check {args} by hand. Check which analysis options the selected command reads."
            ),
        ));
    }
    false
}

impl CommandMode {
    /// The CI wrappers request JSON before appending the extra arguments.
    pub(super) fn wrapper_args(
        &mut self,
        lines: &mut [String],
        indices: &[usize],
        [command, args]: [&str; 2],
        shared: bool,
        notes: &mut Vec<Note>,
    ) {
        let selected = indices.iter().find_map(|&i| {
            let key = key_line(&lines[i])?;
            (key.key == command).then(|| key.value.to_owned())
        });
        let selected = selected.as_deref();
        let unknown = shared
            || selected.is_some_and(dynamic_value)
            || (selected.is_none() && args == "FALLOW_ARGS");
        for &index in indices {
            let line = &lines[index];
            let Some(key) = key_line(line).filter(|key| key.key == args) else {
                continue;
            };
            if !can_rewrite(args, key.value, selected, unknown, index + 1, notes) {
                continue;
            }
            let (value, removed) =
                match invocations::wrapper_args(selected.unwrap_or_default(), key.value) {
                    Ok(result) => result,
                    Err(note) => {
                        notes.push((index + 1, note));
                        continue;
                    }
                };
            self.notices
                .extend(removed.into_iter().map(|note| (index + 1, note)));
            if value == key.value {
                continue;
            }
            let value = if value.is_empty() && key.quote.is_empty() {
                "\"\""
            } else {
                &value
            };
            lines[index] = render(line, &key, args, value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::CommandMode;

    #[test]
    fn remove_literal_options_only_for_a_known_command() {
        for (command, args) in [("command", "args"), ("FALLOW_COMMAND", "FALLOW_ARGS")] {
            for (selected, value, shared, expected) in [
                (
                    "security",
                    "--type-aware --type-aware-require complete --explain",
                    false,
                    Some("--explain"),
                ),
                ("duplication", "--no-type-aware", false, Some("")),
                (
                    "dead-code",
                    "--trace-dependency react --workspace a",
                    false,
                    Some("--trace-dependency react"),
                ),
                (
                    "duplication",
                    "--trace a.ts:1 --explain",
                    false,
                    Some("--trace a.ts:1"),
                ),
                (
                    "audit",
                    "--walkthrough --explain",
                    false,
                    Some("--walkthrough"),
                ),
                ("dead-code", "--trace-file a.ts --workspace a", true, None),
                (
                    "audit",
                    "--no-package-baselines --type-aware",
                    false,
                    Some("--type-aware"),
                ),
                ("health", "--no-package-baselines", false, Some("")),
                ("fix", "--explain --dry-run", false, Some("--dry-run")),
                ("$COMMAND", "--no-package-baselines", false, None),
                ("$COMMAND", "--type-aware", false, None),
                ("security", "--type-aware-require $LEVEL", false, None),
                ("security", "--no-type-aware", true, None),
            ] {
                let mut mode = CommandMode::default();
                let mut notes = Vec::new();
                let mut lines = [
                    format!("{command}: {selected}\n"),
                    format!("{args}: '{value}'\n"),
                ];
                mode.wrapper_args(&mut lines, &[0, 1], [command, args], shared, &mut notes);
                assert_eq!(
                    lines[1],
                    format!("{args}: '{}'\n", expected.unwrap_or(value))
                );
                assert_eq!(notes.is_empty(), expected.is_some());
                assert_eq!(mode.notices.is_empty(), expected.is_none());
            }
        }
    }
}
