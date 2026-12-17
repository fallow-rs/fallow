//! Extra CLI arguments in a GitHub Action step or GitLab variables mapping.

use super::super::{analysis_selection::selector, invocations};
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

fn selector_flag(key: &str) -> Option<&'static str> {
    match key {
        "only" | "only-analyses" | "FALLOW_ONLY" | "FALLOW_ONLY_ANALYSES" => {
            Some("--only-analyses")
        }
        "skip" | "skip-analyses" | "FALLOW_SKIP" | "FALLOW_SKIP_ANALYSES" => {
            Some("--skip-analyses")
        }
        _ => None,
    }
}

/// A structured selector and repeated flags in the extra arguments form
/// one selection. An expression or conflicting input needs a manual check.
fn selection(lines: &[String], indices: &[usize]) -> Option<String> {
    let mut list = String::new();
    for key in indices.iter().filter_map(|&i| key_line(&lines[i])) {
        let Some(flag) = selector_flag(key.key) else {
            continue;
        };
        if key.value.is_empty() {
            continue;
        }
        if dynamic_value(key.value) || !list.is_empty() || key.value.contains(char::is_whitespace) {
            return None;
        }
        list = format!("{flag}={}", key.value);
    }
    Some(list)
}

pub(super) fn expand_structured(
    command: Option<&str>,
    lines: &[String],
    indices: &[usize],
) -> bool {
    if !matches!(command, None | Some("" | "fallow")) {
        return false;
    }
    let Some(list) = selection(lines, indices) else {
        return false;
    };
    let mut words = vec![list.as_str()];
    for key in indices.iter().filter_map(|&i| key_line(&lines[i])) {
        if matches!(key.key, "args" | "FALLOW_ARGS") {
            words.extend(key.value.split_whitespace());
        }
    }
    super::super::unread::architecture_change(&words).is_some()
}

fn selector_source(key: &super::KeyLine<'_>) -> Option<&'static str> {
    if matches!(key.key, "args" | "FALLOW_ARGS") {
        let mut words = key
            .value
            .split_whitespace()
            .take_while(|word| *word != "--");
        return (dynamic_value(key.value)
            || words.any(|arg| {
                super::super::unread::audit_view(arg)
                    || selector(arg.split('=').next().unwrap_or_default()).is_some()
            }))
        .then_some("args");
    }
    selector_flag(key.key)
}

fn has_selector(lines: &[String], indices: &[usize]) -> bool {
    indices
        .iter()
        .filter_map(|&i| key_line(&lines[i]))
        .any(|key| selector_source(&key).is_some())
}

/// Pipeline settings can be used by jobs with different commands. A job
/// overrides a default selector only in the same variable, not in extra args.
pub(super) fn shared_selection(
    lines: &[String],
    defaults: &[usize],
    groups: &[Vec<usize>],
) -> Vec<bool> {
    let any_selector = groups.iter().any(|group| has_selector(lines, group));
    groups
        .iter()
        .map(|group| {
            if defaults.first().is_some_and(|index| group.contains(index)) {
                return any_selector;
            }
            defaults
                .iter()
                .filter_map(|&i| key_line(&lines[i]))
                .any(|key| {
                    selector_source(&key).is_some_and(|source| {
                        !group
                            .iter()
                            .filter_map(|&i| key_line(&lines[i]))
                            .any(|local| {
                                key.key == local.key || selector_flag(local.key) == Some(source)
                            })
                    })
                })
        })
        .collect()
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
    pub(super) fn analysis_input(&mut self, expand: bool, value: &str, index: usize) -> String {
        let mut mapped = invocations::analysis_list(value);
        if expand && mapped.split(',').any(|name| name == "dead-code") {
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
        let list = selection(lines, indices);
        let unknown = shared || selected.is_none_or(dynamic_value) || list.is_none();
        if shared || (unknown && has_selector(lines, indices)) {
            note_shared_selection(lines, indices, notes);
        }
        let extra = indices.iter().find_map(|&i| {
            key_line(&lines[i])
                .filter(|key| key.key == args)
                .map(|key| (i, key))
        });
        if let Some((index, key)) = &extra {
            if !can_rewrite(args, key.value, selected, unknown, index + 1, notes) {
                return;
            }
        } else if unknown || list.as_deref() == Some("") {
            return;
        }
        let command = selected.unwrap_or_default();
        let list = list.as_deref().unwrap_or_default();
        let value = extra.as_ref().map_or("", |(_, key)| key.value);
        let (value, removed, no_reader) = match invocations::wrapper_args(command, list, value) {
            Ok(result) => result,
            Err(note) => {
                if let Some((index, _)) = extra {
                    notes.push((index + 1, note));
                }
                return;
            }
        };
        if let Some((index, key)) = extra {
            self.notices
                .extend(removed.into_iter().map(|note| (index + 1, note)));
            if value != key.value {
                let value = if value.is_empty() && key.quote.is_empty() {
                    "\"\""
                } else {
                    &value
                };
                lines[index] = render(&lines[index], &key, args, value);
            }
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
    fn gitlab_inherited_type_aware_settings_need_a_review_in_either_direction() {
        for (global, local, line) in [
            (
                "FALLOW_ARGS: '--brief'",
                "FALLOW_TYPE_AWARE: 'true'\n    FALLOW_COMMAND: audit\n    FALLOW_ONLY_ANALYSES: health",
                6,
            ),
            (
                "FALLOW_TYPE_AWARE: 'true'",
                "FALLOW_ONLY_ANALYSES: health",
                3,
            ),
            (
                "FALLOW_SKIP_ANALYSES: dead-code",
                "FALLOW_TYPE_AWARE: 'false'",
                6,
            ),
        ] {
            let source = format!(
                "variables:\n  FALLOW_COMMAND: audit\n  {global}\njob:\n  variables:\n    {local}\n"
            );
            let mut notes = Vec::new();
            let doc = super::super::yaml_document(&source, &mut notes).unwrap();
            assert_eq!(
                super::super::gitlab_document(
                    &source,
                    doc.root(),
                    None,
                    &mut notes,
                    &mut CommandMode::default()
                ),
                source
            );
            assert!(
                notes
                    .iter()
                    .any(|(at, note)| *at == line && note.contains("FALLOW_TYPE_AWARE")),
                "{notes:?}"
            );
        }
    }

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
