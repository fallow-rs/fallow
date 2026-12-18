//! Extra CLI arguments in a GitHub Action step or GitLab variables mapping.

use super::super::{analysis_selection::selector, invocations};
use super::{
    CommandMode, KeyLine, Note, dynamic_value, key_line, mapping_lines, render,
    support::yaml::YamlNode,
};
use rustc_hash::FxHashSet;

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
                    | "--no-findings-gate"
                    | "--no-package-baselines"
                    | "--explain"
                    | "--fail-on-weakening"
                    | "--no-fail-on-weakening"
                    | "--mutation-report"
                    | "--dupes-baseline"
                    | "--duplication-baseline"
                    | "--health-baseline"
            )
        )
    });
    if affected || (dynamic && (unknown || targeted)) {
        let mut note = format!(
            "Check {args} by hand. Check which analysis options the selected command reads."
        );
        if dynamic && selected != Some("audit") {
            note.push_str(" On a bare run include architecture wherever the list names dead-code.");
        }
        notes.push((line, note));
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
    let extra = indices
        .iter()
        .filter_map(|&i| key_line(&lines[i]))
        .find(|key| matches!(key.key, "args" | "FALLOW_ARGS"))
        .map_or("", |key| key.value);
    invocations::expand_wrapper_selection(&list, extra)
}

fn selector_source(key: &str, value: &str) -> Option<&'static str> {
    if value.trim().is_empty() {
        return None;
    }
    if matches!(key, "args" | "FALLOW_ARGS") {
        let mut words = value.split_whitespace().take_while(|word| *word != "--");
        return (dynamic_value(value)
            || words.any(|arg| {
                super::super::unread::audit_view(arg)
                    || selector(arg.split('=').next().unwrap_or_default()).is_some()
            }))
        .then_some("args");
    }
    selector_flag(key)
}

fn has_selector(lines: &[String], indices: &[usize]) -> bool {
    indices
        .iter()
        .filter_map(|&i| key_line(&lines[i]))
        .any(|key| selector_source(key.key, key.value).is_some())
}

/// The published template supplies the runner. A local definition or an
/// additional parent can supply variables that change the analysis.
fn custom_parent(custom_template: bool, job: YamlNode<'_>) -> bool {
    let Some(parent) = job.get("extends") else {
        return false;
    };
    if custom_template {
        return true;
    }
    if let Some(mut items) = parent.as_sequence() {
        return items.next().and_then(|item| item.as_str()) != Some(".fallow")
            || items.next().is_some();
    }
    parent.as_str() != Some(".fallow")
}

/// A rule or a matrix entry can replace the command or its arguments when the
/// job starts. The job variables then serve more than one command.
fn conditional_settings(job: YamlNode<'_>) -> bool {
    let sets = |vars: YamlNode<'_>| {
        vars.get("FALLOW_COMMAND").is_some()
            || vars.get("FALLOW_ARGS").is_some()
            || [
                "FALLOW_ONLY",
                "FALLOW_SKIP",
                "FALLOW_ONLY_ANALYSES",
                "FALLOW_SKIP_ANALYSES",
            ]
            .iter()
            .any(|key| vars.get(key).is_some())
    };
    let mut rules = job.get("rules").and_then(|rules| rules.as_sequence());
    let mut matrix = job
        .get("parallel")
        .and_then(|parallel| parallel.get("matrix"))
        .and_then(|matrix| matrix.as_sequence());
    rules
        .as_mut()
        .is_some_and(|rules| rules.any(|rule| rule.get("variables").is_some_and(sets)))
        || matrix.as_mut().is_some_and(|entries| entries.any(sets))
}

/// A parent can supply an audit view or an additional selector. Leave
/// settings shared through templates and their children for manual review.
fn template_lines(source: &str, root: YamlNode<'_>, custom_template: bool) -> FxHashSet<usize> {
    let mut shared = FxHashSet::default();
    let Some(jobs) = root.as_mapping() else {
        return shared;
    };
    let mut parents = FxHashSet::default();
    for parent in jobs.values().filter_map(|job| job.get("extends")) {
        if let Some(items) = parent.as_sequence() {
            parents.extend(items.filter_map(|item| item.as_str()));
        } else if let Some(name) = parent.as_str() {
            parents.insert(name);
        }
    }
    for (key, job) in jobs.iter() {
        let name = key.as_str().unwrap_or_default();
        if (name.starts_with('.')
            || parents.contains(name)
            || custom_parent(custom_template, job)
            || conditional_settings(job)
            || job.get("<<").is_some())
            && let Some(vars) = job.get("variables")
        {
            shared.extend(mapping_lines(source, vars));
        }
    }
    shared
}

/// GitLab merges the root file with its local includes. A job can override
/// one selector without overriding an inherited view in FALLOW_ARGS.
#[derive(Clone, Default)]
pub(super) struct Pipeline {
    custom_template: bool,
    defaults: FxHashSet<&'static str>,
}

impl Pipeline {
    pub(super) fn collect(&mut self, root: YamlNode<'_>) {
        self.custom_template |= root.get(".fallow").is_some_and(|job| {
            ["variables", "extends", "<<"]
                .iter()
                .any(|key| job.get(key).is_some())
        });
        if let Some(vars) = root.get("variables").and_then(YamlNode::as_mapping) {
            for (key, value) in vars.iter() {
                let key = key.as_str().unwrap_or_default();
                let value = value.get("value").unwrap_or(value);
                if key == "<<" {
                    self.defaults.insert("<<");
                } else if let Some(source) =
                    selector_source(key, value.as_str().unwrap_or_default())
                {
                    self.defaults.insert(source);
                }
            }
        }
    }

    fn inherits_selector(&self, lines: &[String], group: &[usize]) -> bool {
        self.defaults.iter().any(|&source| {
            !group
                .iter()
                .filter_map(|&i| key_line(&lines[i]))
                .any(|input| {
                    (source == "args" && input.key == "FALLOW_ARGS")
                        || selector_flag(input.key) == Some(source)
                })
        })
    }

    /// Compute inheritance before renaming any keys or clearing job overrides.
    pub(super) fn shared_selection(
        &self,
        source: &str,
        root: YamlNode<'_>,
        lines: &[String],
        groups: &[Vec<usize>],
        anchored: &FxHashSet<usize>,
    ) -> Vec<bool> {
        let templates = template_lines(
            source,
            root,
            self.custom_template || root.get(".fallow").is_some(),
        );
        let defaults = root
            .get("variables")
            .map(|vars| mapping_lines(source, vars))
            .unwrap_or_default();
        let any_selector =
            !self.defaults.is_empty() || groups.iter().any(|group| has_selector(lines, group));
        groups
            .iter()
            .map(|group| {
                if defaults.first().is_some_and(|index| group.contains(index)) {
                    return any_selector || root.get("workflow").is_some_and(conditional_settings);
                }
                group.iter().any(|&line| {
                    anchored.contains(&line)
                        || templates.contains(&line)
                        || key_line(&lines[line]).is_some_and(|key| key.key == "<<")
                }) || self.inherits_selector(lines, group)
            })
            .collect()
    }
}

const BRIEF_SELECTOR_NOTE: &str = "The review brief and the walkthrough views run every analysis, and version 4 rejects an analysis selector on them. Remove it from a job that uses one of these views";

fn type_aware_input(key: &str) -> bool {
    matches!(key, "type-aware" | "FALLOW_TYPE_AWARE")
}

fn note_shared_selection(lines: &[String], indices: &[usize], brief: bool, notes: &mut Vec<Note>) {
    for &index in indices {
        let Some(key) = key_line(&lines[index]) else {
            continue;
        };
        if type_aware_input(key.key) && !key.value.is_empty() {
            notes.push((
                index + 1,
                format!("Check {} in each job. Remove it only where the selected analyses do not use type-aware settings", key.key),
            ));
        } else if brief && selector_flag(key.key).is_some() && !key.value.is_empty() {
            notes.push((
                index + 1,
                format!("Check {}. {BRIEF_SELECTOR_NOTE}", key.key),
            ));
        }
    }
}

/// The review brief or a walkthrough view in the extra arguments.
fn requests_brief(value: &str) -> bool {
    value
        .split_whitespace()
        .take_while(|word| *word != "--")
        .any(|word| super::super::unread::audit_view(word) && word != "--decisions")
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

    fn remove_unused_type_aware(
        &mut self,
        lines: &mut [String],
        indices: &[usize],
        notes: &mut Vec<Note>,
    ) {
        for &index in indices {
            if let Some(key) = key_line(&lines[index])
                && type_aware_input(key.key)
            {
                if dynamic_value(key.value) {
                    notes.push((index + 1, format!("Check {}. Remove it if it evaluates to true or false. No selected analysis uses it", key.key)));
                    continue;
                }
                if !matches!(key.value, "true" | "false") {
                    continue;
                }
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

    /// The caller leaves an expression for manual review, so each selector is
    /// a literal here.
    fn remove_unused_brief_selectors(&mut self, lines: &mut [String], indices: &[usize]) {
        for &index in indices {
            let Some(key) = key_line(&lines[index]).filter(|key| !key.value.is_empty()) else {
                continue;
            };
            let Some(flag) = selector_flag(key.key) else {
                continue;
            };
            self.notices.push((
                index + 1,
                format!(
                    "Removed {} because the review brief runs every sub-analysis and version 4 rejects it.",
                    key.key
                ),
            ));
            // An absent job variable would inherit the pipeline default.
            if key.key.starts_with("FALLOW_") {
                let name = if flag == "--only-analyses" {
                    "FALLOW_ONLY_ANALYSES"
                } else {
                    "FALLOW_SKIP_ANALYSES"
                };
                let empty = if key.quote.is_empty() { "\"\"" } else { "" };
                lines[index] = render(&lines[index], &key, name, empty);
            } else {
                lines[index].clear();
            }
        }
    }

    /// A job that requests the brief inherits each pipeline selector that it
    /// does not override.
    fn note_inherited_brief_selectors(
        &self,
        lines: &[String],
        indices: &[usize],
        args_line: usize,
        notes: &mut Vec<Note>,
    ) {
        for (flag, name) in [
            ("--only-analyses", "FALLOW_ONLY_ANALYSES"),
            ("--skip-analyses", "FALLOW_SKIP_ANALYSES"),
        ] {
            let overridden = indices
                .iter()
                .filter_map(|&i| key_line(&lines[i]))
                .any(|key| selector_flag(key.key) == Some(flag));
            if self.pipeline.defaults.contains(flag) && !overridden {
                notes.push((
                    args_line,
                    format!("Set {name} to an empty string in this job. The review brief runs every analysis, and version 4 rejects the inherited selector"),
                ));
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
        let extra = indices.iter().find_map(|&i| {
            key_line(&lines[i])
                .filter(|key| key.key == args)
                .map(|key| (i, key))
        });
        let unknown = shared
            || selected.is_none_or(dynamic_value)
            || list.is_none()
            || extra
                .as_ref()
                .is_some_and(|(_, key)| dynamic_value(key.value));
        let gitlab = args == "FALLOW_ARGS";
        let brief = selected.is_none_or(|name| name == "audit" || dynamic_value(name))
            && extra.as_ref().map_or_else(
                || gitlab && self.pipeline.defaults.contains("args"),
                |(_, key)| requests_brief(key.value),
            );
        if shared || (unknown && has_selector(lines, indices)) {
            note_shared_selection(lines, indices, brief, notes);
        }
        if let Some((index, _)) = extra.as_ref().filter(|_| gitlab && brief) {
            self.note_inherited_brief_selectors(lines, indices, index + 1, notes);
        }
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
        let result = match invocations::wrapper_args(command, list, value) {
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
                .extend(result.notices.into_iter().map(|note| (index + 1, note)));
            if result.value != key.value {
                lines[index] = render_args(&lines[index], &key, args, &result.value);
            }
        }
        if result.skips_readers {
            self.remove_unused_type_aware(lines, indices, notes);
        }
        if result.audit_brief {
            self.remove_unused_brief_selectors(lines, indices);
        }
    }
}

/// An empty value needs quotes, because YAML reads no value as null.
fn render_args(line: &str, key: &KeyLine<'_>, name: &str, value: &str) -> String {
    let value = if value.is_empty() && key.quote.is_empty() {
        "\"\""
    } else {
        value
    };
    render(line, key, name, value)
}

#[cfg(test)]
mod tests {
    use super::CommandMode;

    #[test]
    fn expressions_on_a_selection_without_a_reader_need_a_note() {
        for (command, args, only, input) in [
            ("command", "args", "only", "type-aware: ${{ inputs.ta }}"),
            (
                "FALLOW_COMMAND",
                "FALLOW_ARGS",
                "FALLOW_ONLY",
                "FALLOW_TYPE_AWARE: $ENABLE_TA",
            ),
        ] {
            let mut lines = [
                format!("{command}: audit"),
                format!("{only}: health"),
                input.to_owned(),
            ];
            let mut notes = Vec::new();
            CommandMode::default().wrapper_args(
                &mut lines,
                &[0, 1, 2],
                [command, args],
                false,
                &mut notes,
            );
            assert_eq!(lines[2], input);
            assert!(
                matches!(notes.as_slice(), [(3, note)] if note.contains(input.split_once(':').unwrap().0)),
                "{notes:?}"
            );
        }
    }

    #[test]
    fn a_brief_from_an_include_or_merge_keeps_the_local_type_aware_setting() {
        let job = "job:\n  extends: .fallow\n  variables:\n    FALLOW_COMMAND: audit\n    FALLOW_ONLY_ANALYSES: health\n    FALLOW_TYPE_AWARE: 'true'\n";
        for (include, source) in [
            ("variables:\n  FALLOW_ARGS: --brief\n", job.to_owned()),
            (
                ".fallow:\n  variables:\n    FALLOW_ARGS: --brief\n",
                job.to_owned(),
            ),
            (
                "{}",
                format!(".defaults: &defaults\n  FALLOW_ARGS: --brief\n{job}    <<: *defaults\n"),
            ),
        ] {
            let mut notes = Vec::new();
            let mut mode = CommandMode::default();
            let parent = super::super::yaml_document(include, &mut notes).unwrap();
            let doc = super::super::yaml_document(&source, &mut notes).unwrap();
            mode.pipeline.collect(parent.root());
            mode.pipeline.collect(doc.root());
            assert_eq!(
                super::super::gitlab_document(&source, doc.root(), None, &mut notes, &mut mode),
                source
            );
            assert!(
                notes
                    .iter()
                    .any(|(_, note)| note.contains("Check FALLOW_TYPE_AWARE")),
                "{notes:?}"
            );
        }
    }

    #[test]
    fn gitlab_template_jobs_migrate_local_arguments_unless_the_parent_is_custom() {
        for parent in [".fallow", "[.fallow]"] {
            let job = format!(
                "job:\n  extends: {parent}\n  variables:\n    FALLOW_COMMAND: dupes\n    FALLOW_ARGS: '--summary'\n"
            );
            let defaults = "variables:\n  FALLOW_ONLY: ''\n  FALLOW_SKIP: ''\n";
            let active = "code:\n  extends: .fallow\n  variables:\n    FALLOW_COMMAND: dead-code\n    FALLOW_TYPE_AWARE: 'true'\n";
            let source = format!("{defaults}{job}{active}");
            let mut notes = Vec::new();
            let doc = super::super::yaml_document(&source, &mut notes).unwrap();
            let after = super::super::gitlab_document(
                &source,
                doc.root(),
                None,
                &mut notes,
                &mut CommandMode::default(),
            );
            assert!(after.contains("FALLOW_ARGS: ''"), "{after}");
            assert!(after.contains(active), "{after}");
            assert!(
                notes
                    .iter()
                    .all(|(_, note)| !note.contains("FALLOW_TYPE_AWARE")),
                "{notes:?}"
            );
        }
    }

    #[test]
    fn gitlab_inherited_type_aware_settings_need_a_review_in_either_direction() {
        for (global, local, line) in [
            (
                "FALLOW_ARGS: '--decisions'",
                "FALLOW_TYPE_AWARE: 'true'\n    FALLOW_COMMAND: audit\n    FALLOW_ONLY_ANALYSES: health",
                6,
            ),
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
            let mut mode = CommandMode::default();
            mode.pipeline.collect(doc.root());
            assert_eq!(
                super::super::gitlab_document(&source, doc.root(), None, &mut notes, &mut mode),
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
                (
                    "audit",
                    "--decisions --no-findings-gate --type-aware",
                    false,
                    Some("--decisions --type-aware"),
                ),
                ("health", "--no-package-baselines", false, Some("")),
                ("fix", "--explain --dry-run", false, Some("--dry-run")),
                ("$COMMAND", "--no-package-baselines", false, None),
                ("$COMMAND", "--type-aware", false, None),
                ("security", "--type-aware-require $LEVEL", false, None),
                ("security", "--no-type-aware", true, None),
                (
                    "audit",
                    "--brief --only dupes --fail-on-weakening --dupes-baseline dup.json",
                    false,
                    Some("--brief --duplication-baseline dup.json"),
                ),
                (
                    "audit",
                    "--mutation-report report.json --dupes-baseline=dup.json",
                    false,
                    Some("--duplication-baseline=dup.json"),
                ),
                (
                    "audit",
                    "--brief --mutation-report report.json",
                    false,
                    Some("--brief --mutation-report report.json"),
                ),
                ("", "--dupes-baseline dup.json", false, None),
                ("", "--health-baseline health.json", false, None),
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
                let unchanged_valid = expected == Some(value);
                let baseline_only = value.contains("--dupes-baseline")
                    && !value.contains("--only")
                    && !value.contains("--mutation-report");
                assert_eq!(
                    mode.notices.is_empty(),
                    expected.is_none() || unchanged_valid || baseline_only,
                    "{selected} {value}"
                );
            }
        }
    }

    #[test]
    fn audit_brief_wrapper_removes_structured_analysis_selectors() {
        let mut mode = CommandMode::default();
        let mut notes = Vec::new();
        let mut lines = [
            "command: audit\n".to_owned(),
            "only: dupes\n".to_owned(),
            "args: '--brief'\n".to_owned(),
        ];
        mode.wrapper_args(
            &mut lines,
            &[0, 1, 2],
            ["command", "args"],
            false,
            &mut notes,
        );
        assert!(lines[1].is_empty(), "{lines:?}");
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(mode.notices.len(), 1);

        let mut gl_mode = CommandMode::default();
        let mut gl_notes = Vec::new();
        let mut gl_lines = [
            "FALLOW_COMMAND: audit\n".to_owned(),
            "FALLOW_SKIP: health\n".to_owned(),
            "FALLOW_ARGS: '--walkthrough'\n".to_owned(),
        ];
        gl_mode.wrapper_args(
            &mut gl_lines,
            &[0, 1, 2],
            ["FALLOW_COMMAND", "FALLOW_ARGS"],
            false,
            &mut gl_notes,
        );
        assert_eq!(gl_lines[1], "FALLOW_SKIP_ANALYSES: \"\"\n");
        assert!(gl_notes.is_empty(), "{gl_notes:?}");
        assert_eq!(gl_mode.notices.len(), 1);
    }

    /// The migration cannot see which jobs share a setting, so it keeps the
    /// selector. Version 4 stops such a job, so each one needs a note.
    #[test]
    fn a_shared_brief_with_a_selector_needs_a_note() {
        for (defaults, job, line, text) in [
            (
                "FALLOW_ONLY: dupes",
                "FALLOW_COMMAND: audit\n    FALLOW_ARGS: '--brief'",
                7,
                "Set FALLOW_ONLY_ANALYSES to an empty string",
            ),
            (
                "FALLOW_ARGS: '--walkthrough'",
                "FALLOW_COMMAND: audit\n    FALLOW_SKIP: health",
                7,
                "Check FALLOW_SKIP",
            ),
            (
                "FALLOW_OTHER: x",
                "FALLOW_SKIP: health\n    FALLOW_ARGS: '--brief'",
                6,
                "Check FALLOW_SKIP",
            ),
        ] {
            let source = format!(
                "variables:\n  {defaults}\njob:\n  extends: .fallow\n  variables:\n    {job}\n"
            );
            let mut notes = Vec::new();
            let mut mode = CommandMode::default();
            let doc = super::super::yaml_document(&source, &mut notes).unwrap();
            mode.pipeline.collect(doc.root());
            super::super::gitlab_document(&source, doc.root(), None, &mut notes, &mut mode);
            assert!(
                notes
                    .iter()
                    .any(|(at, note)| *at == line && note.contains(text)),
                "{source}: {notes:?}"
            );
        }
        let mut notes = Vec::new();
        let mut lines = [
            "command: audit\n".to_owned(),
            "args: '--decisions'\n".to_owned(),
            "only: ${{ inputs.only }}\n".to_owned(),
        ];
        CommandMode::default().wrapper_args(
            &mut lines,
            &[0, 1, 2],
            ["command", "args"],
            false,
            &mut notes,
        );
        assert!(
            notes.iter().all(|(_, note)| !note.contains("review brief")),
            "{notes:?}"
        );
    }

    /// `rules:variables`, `workflow:rules:variables` and `parallel:matrix` can
    /// replace the command or the arguments of the job.
    #[test]
    fn settings_that_a_rule_can_replace_need_a_manual_check() {
        let job = |settings: &str, conditional: &str| {
            format!(
                "job:\n  extends: .fallow\n  variables:\n    FALLOW_COMMAND: audit\n{settings}{conditional}"
            )
        };
        let report = "    FALLOW_ARGS: --mutation-report saved.json\n";
        let brief = "    FALLOW_ARGS: --brief\n    FALLOW_ONLY_ANALYSES: health\n";
        for (source, line) in [
            (
                job(report, "  rules:\n    - if: $X\n      variables:\n        FALLOW_COMMAND: health\n"),
                5,
            ),
            (
                job(brief, "  rules:\n    - if: $X\n      variables:\n        FALLOW_ARGS: --base main\n"),
                6,
            ),
            (
                job(report, "  parallel:\n    matrix:\n      - FALLOW_COMMAND: [audit, health]\n"),
                5,
            ),
            (
                "workflow:\n  rules:\n    - if: $X\n      variables:\n        FALLOW_COMMAND: health\nvariables:\n  FALLOW_COMMAND: audit\n  FALLOW_ARGS: --mutation-report saved.json\n".to_owned(),
                8,
            ),
        ] {
            let mut notes = Vec::new();
            let mut mode = CommandMode::default();
            let doc = super::super::yaml_document(&source, &mut notes).unwrap();
            mode.pipeline.collect(doc.root());
            let after =
                super::super::gitlab_document(&source, doc.root(), None, &mut notes, &mut mode);
            assert_eq!(after, source);
            assert!(notes.iter().any(|(at, _)| *at == line), "{source}: {notes:?}");
        }
    }
}
