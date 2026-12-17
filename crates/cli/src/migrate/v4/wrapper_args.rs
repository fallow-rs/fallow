//! Extra CLI arguments in a GitHub Action step or GitLab variables mapping.

use super::super::{invocations, unread::Target};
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
            "" | "dead-code"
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
                "--only"
                    | "--skip"
                    | "--only-analyses"
                    | "--skip-analyses"
                    | "--trace"
                    | "--trace-file"
                    | "--trace-dependency"
                    | "--symbol-impact"
                    | "--impact-closure"
                    | "--type-aware"
                    | "--no-type-aware"
                    | "--type-aware-require"
                    | "--type-aware-project"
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

/// Only literal selectors can justify removing another input. Extra arguments
/// may add more passes or select a brief, which always uses all three passes.
fn selection(lines: &[String], indices: &[usize], args: &str) -> Option<String> {
    let mut list = String::new();
    for &index in indices {
        let Some(key) = key_line(&lines[index]) else {
            continue;
        };
        let flag = match key.key {
            "only" | "only-analyses" | "FALLOW_ONLY" | "FALLOW_ONLY_ANALYSES" => "--only-analyses",
            "skip" | "skip-analyses" | "FALLOW_SKIP" | "FALLOW_SKIP_ANALYSES" => "--skip-analyses",
            k if k == args => {
                if dynamic_value(key.value)
                    || key.value.split_whitespace().any(|arg| {
                        arg.starts_with("--only")
                            || arg.starts_with("--skip")
                            || arg.starts_with("--walkthrough")
                            || arg == "--brief"
                    })
                {
                    return None;
                }
                continue;
            }
            _ => continue,
        };
        if dynamic_value(key.value) || !list.is_empty() || key.value.contains(char::is_whitespace) {
            return None;
        }
        list = format!("{flag}={}", key.value);
    }
    (!list.is_empty()).then_some(list)
}

pub(super) fn has_selector(lines: &[String], indices: &[usize]) -> bool {
    indices
        .iter()
        .filter_map(|&i| key_line(&lines[i]))
        .any(|key| match key.key {
            "only"
            | "only-analyses"
            | "skip"
            | "skip-analyses"
            | "FALLOW_ONLY"
            | "FALLOW_SKIP"
            | "FALLOW_ONLY_ANALYSES"
            | "FALLOW_SKIP_ANALYSES" => true,
            "args" | "FALLOW_ARGS" => key
                .value
                .split_whitespace()
                .take_while(|word| *word != "--")
                .any(|arg| {
                    super::super::analysis_selection::selector(
                        arg.split('=').next().unwrap_or_default(),
                    )
                    .is_some()
                }),
            _ => false,
        })
}

fn type_aware_input(key: &str) -> bool {
    matches!(key, "type-aware" | "FALLOW_TYPE_AWARE")
}

fn note_shared_selection(lines: &[String], indices: &[usize], notes: &mut Vec<Note>) {
    for &index in indices {
        if let Some(key) = key_line(&lines[index])
            && type_aware_input(key.key)
            && !key.value.is_empty()
        {
            notes.push((
                index + 1,
                format!("Check {} in each job. Remove it only where the selected analyses do not use type-aware settings", key.key),
            ));
        }
    }
}

impl CommandMode {
    pub(super) fn analysis_input(
        &mut self,
        command: Option<&str>,
        value: &str,
        index: usize,
    ) -> String {
        let mut mapped = invocations::analysis_list(value);
        if matches!(command, None | Some("" | "fallow"))
            && super::super::unread::architecture_change(&["--only-analyses", value]).is_some()
        {
            mapped.push_str(",architecture");
            self.notices.push((
                index + 1,
                super::super::unread::ARCHITECTURE_NOTICE.to_owned(),
            ));
        }
        mapped
    }

    fn remove_unused_type_aware(&mut self, lines: &mut [String], indices: &[usize]) {
        for &index in indices {
            if let Some(key) = key_line(&lines[index])
                && type_aware_input(key.key)
                && matches!(key.value, "true" | "false")
            {
                self.notices.push((
                    index + 1,
                    format!("Removed {} because no selected analysis uses it.", key.key),
                ));
                // An absent job variable would inherit the pipeline default.
                if key.key == "type-aware" {
                    lines[index].clear();
                } else {
                    let empty = if key.quote.is_empty() { "\"\"" } else { "" };
                    lines[index] = render(&lines[index], &key, key.key, empty);
                }
            }
        }
    }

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
        // The Action defaults to a combined run. A GitLab job can inherit
        // its command even when it supplies its own analysis list.
        let selected = selected
            .as_deref()
            .or_else(|| (args == "args").then_some(""));
        let list = selection(lines, indices, args);
        let unknown = shared || selected.is_none_or(dynamic_value);
        if unknown && has_selector(lines, indices) {
            note_shared_selection(lines, indices, notes);
        }
        let mut prefix = selected.unwrap_or_default().to_owned();
        let mut no_reader = false;
        if let Some(list) = list.filter(|_| !unknown && matches!(prefix.as_str(), "" | "audit")) {
            let path = if prefix.is_empty() { "fallow" } else { "audit" };
            no_reader = Target::from_command(path, |_| false).is_some_and(|target| {
                matches!(
                    target.with_selection(path, &[&list]),
                    Target::WithoutReader(_)
                )
            });
            prefix.push(' ');
            prefix.push_str(&list);
        }
        for &index in indices {
            let line = &lines[index];
            let Some(key) = key_line(line).filter(|key| key.key == args) else {
                continue;
            };
            if !can_rewrite(args, key.value, selected, unknown, index + 1, notes) {
                continue;
            }
            let (value, removed, skips_readers) =
                match invocations::wrapper_args(&prefix, key.value) {
                    Ok(result) => result,
                    Err(note) => {
                        notes.push((index + 1, note));
                        continue;
                    }
                };
            no_reader |= skips_readers;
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
        if no_reader {
            self.remove_unused_type_aware(lines, indices);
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
