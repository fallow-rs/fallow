//! Extra CLI arguments in a GitHub Action step or GitLab variables mapping.

use super::super::{analysis_selection::selector, invocations};
use super::{
    CommandMode, KeyLine, Note, dynamic_value, key_line, line_of, mapping_lines, render,
    support::yaml::YamlNode,
};
use rustc_hash::FxHashSet;

/// `known` is the command when its text is in the file and applies here.
fn can_rewrite(
    key: &KeyLine<'_>,
    selected: Option<&str>,
    known: Option<&str>,
    unknown: bool,
    line: usize,
    notes: &mut Vec<Note>,
) -> bool {
    let (args, value) = (key.key, key.value);
    let mut words = value.split_whitespace().take_while(|word| *word != "--");
    let summary = words.clone().any(|word| word == "--summary");
    let targeted = matches!(
        selected,
        Some(
            "" | "dead-code"
                | "check"
                | "architecture"
                | "security"
                | "dupes"
                | "duplication"
                | "health"
                | "audit"
                | "fix"
        )
    );
    let dynamic = dynamic_value(value);
    let hints = invocations::wrapper_hints(known, value).join(" ");
    if !unknown && !dynamic {
        return summary || targeted || !hints.is_empty();
    }
    if summary {
        notes.push((line, invocations::SUMMARY_NOTE.to_owned()));
    }
    let has_include_dupes = words.clone().any(|word| word == "--include-dupes");
    let affected = has_include_dupes
        || !hints.is_empty()
        || words.any(|word| {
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
                        | "--type-aware-run-external-code"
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
        if has_include_dupes {
            note.push_str(
                " Replace `--include-dupes` with `--include-duplication` on `dead-code` runs.",
            );
        }
        if dynamic && selected != Some("audit") {
            note.push_str(" On a bare run include architecture wherever the list names dead-code.");
        }
        if !hints.is_empty() {
            note = format!("{note} {hints}");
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

/// Another input of the mapping already holds the version 4 selection.
pub(super) fn conflicting_input(lines: &[String], indices: &[usize], name: &str) -> bool {
    indices.iter().any(|&index| {
        key_line(&lines[index]).is_some_and(|key| {
            key.key == name
                || matches!(
                    (name, key.key),
                    ("only-rules", "skip-rules") | ("FALLOW_ONLY_RULES", "FALLOW_SKIP_RULES")
                )
        })
    })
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

/// The variables that a rule or a matrix entry sets when the job starts.
fn conditional_variables(job: YamlNode<'_>) -> Vec<YamlNode<'_>> {
    let rules = job.get("rules").and_then(|rules| rules.as_sequence());
    let matrix = job
        .get("parallel")
        .and_then(|parallel| parallel.get("matrix"))
        .and_then(|matrix| matrix.as_sequence());
    rules
        .into_iter()
        .flatten()
        .filter_map(|rule| rule.get("variables"))
        .chain(matrix.into_iter().flatten())
        .collect()
}

/// A rule or a matrix entry can replace the command or its arguments when the
/// job starts. The job variables then serve more than one command.
fn conditional_settings(job: YamlNode<'_>) -> bool {
    conditional_variables(job).into_iter().any(|vars| {
        [
            "FALLOW_COMMAND",
            "FALLOW_ARGS",
            "FALLOW_ONLY",
            "FALLOW_SKIP",
            "FALLOW_ONLY_ANALYSES",
            "FALLOW_SKIP_ANALYSES",
        ]
        .iter()
        .any(|key| vars.get(key).is_some())
    })
}

/// Test a variable. A matrix entry can hold a list of values.
fn any_value(vars: YamlNode<'_>, name: &str, test: fn(YamlNode<'_>) -> bool) -> bool {
    vars.get(name).is_some_and(|value| {
        let value = value.get("value").unwrap_or(value);
        value
            .as_sequence()
            .map_or_else(|| test(value), |mut items| items.any(test))
    })
}

fn sets_type_aware(value: YamlNode<'_>) -> bool {
    value.as_bool().is_some()
        || value
            .as_str()
            .is_some_and(|text| forwards_type_aware(text.trim()))
}

fn sets_rejecting_mode(value: YamlNode<'_>) -> bool {
    value
        .as_str()
        .is_some_and(|text| invocations::wrapper_rejects_type_aware("dead-code", text))
}

fn parent_names(job: YamlNode<'_>) -> Vec<&str> {
    job.get("extends").map_or_else(Vec::new, |parent| {
        parent.as_sequence().map_or_else(
            || parent.as_str().into_iter().collect(),
            |items| items.filter_map(|item| item.as_str()).collect(),
        )
    })
}

/// A parent can supply an audit view or an additional selector. Leave
/// settings shared through templates and their children for manual review.
fn template_lines(source: &str, root: YamlNode<'_>, custom_template: bool) -> FxHashSet<usize> {
    let mut shared = FxHashSet::default();
    let Some(jobs) = root.as_mapping() else {
        return shared;
    };
    let parents: FxHashSet<_> = jobs.values().flat_map(parent_names).collect();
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

/// A pipeline variable. The root file overrides its includes, even with an
/// empty value.
#[derive(Clone, Copy, Default)]
struct DefaultSetting {
    active: bool,
    set_by_root: bool,
}

impl DefaultSetting {
    fn record(&mut self, active: bool, in_root: bool) {
        if !self.set_by_root {
            self.active |= active;
            self.set_by_root = in_root;
        }
    }
}

/// How the report mode of one mapping applies to its type-aware setting.
#[derive(Clone, Copy)]
struct ModeUse {
    /// The report mode ignores the setting, and version 4 rejects it.
    rejects: bool,
    /// The mapping holds the pipeline variables, which serve many jobs.
    defaults: bool,
    definition: Definition,
}

/// Where the settings of one mapping come from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Definition {
    /// No other definition changes the mapping.
    Single,
    /// Another definition can replace a part of the mapping.
    Split,
    /// The mapping is split, and some job selects a rejecting mode.
    SplitRejectingMode,
}

impl ModeUse {
    fn rejects_locally(self) -> bool {
        self.rejects && !self.defaults
    }

    /// Arguments that the migration cannot read stop the removal of the
    /// setting. A split mapping already has its note.
    fn needs_error_note(self) -> bool {
        self.rejects_locally() && self.definition != Definition::SplitRejectingMode
    }

    fn needs_note(self, unresolved: bool) -> bool {
        self.definition == Definition::SplitRejectingMode
            || (self.rejects && (self.defaults || unresolved))
    }
}

/// The settings that the selected command does not read.
#[derive(Clone, Copy)]
struct UnusedSettings {
    readers: bool,
    brief: bool,
}

/// GitLab merges the root file with its local includes. A job can override
/// one selector without overriding an inherited view in FALLOW_ARGS.
#[derive(Clone, Default)]
pub(super) struct Pipeline {
    custom_template: bool,
    defaults: FxHashSet<&'static str>,
    /// The pipeline arguments select a report without type-aware analysis.
    default_mode_rejects_type_aware: DefaultSetting,
    default_type_aware: DefaultSetting,
    /// At least one job or default selects such a report.
    any_mode_rejects_type_aware: bool,
    root_collected: bool,
    jobs: FxHashSet<String>,
    /// Jobs with more than one definition, and the parents of other jobs.
    /// Another file can replace a part of their variables.
    split_jobs: FxHashSet<String>,
    /// The variables of the split jobs in the current document.
    split_lines: FxHashSet<usize>,
    /// The first line of the pipeline variables in the current document.
    default_line: Option<usize>,
}

impl Pipeline {
    /// Collect the root file before its includes.
    pub(super) fn collect(&mut self, root: YamlNode<'_>) {
        let in_root = !std::mem::replace(&mut self.root_collected, true);
        self.custom_template |= root.get(".fallow").is_some_and(|job| {
            ["variables", "extends", "<<"]
                .iter()
                .any(|key| job.get(key).is_some())
        });
        if let Some(vars) = root.get("variables").and_then(YamlNode::as_mapping) {
            for (key, value) in vars.iter() {
                let key = key.as_str().unwrap_or_default();
                let value = value.get("value").unwrap_or(value);
                let text = value.as_str().unwrap_or_default();
                if key == "<<" {
                    self.defaults.insert("<<");
                } else if let Some(source) = selector_source(key, text) {
                    self.defaults.insert(source);
                }
                if key == "FALLOW_ARGS" {
                    self.default_mode_rejects_type_aware
                        .record(sets_rejecting_mode(value), in_root);
                } else if key == TYPE_AWARE_VARIABLE {
                    self.default_type_aware
                        .record(sets_type_aware(value), in_root);
                }
            }
        }
        // A workflow rule replaces the pipeline arguments of either file.
        self.default_mode_rejects_type_aware.active |= root
            .get("workflow")
            .into_iter()
            .flat_map(conditional_variables)
            .any(|vars| any_value(vars, "FALLOW_ARGS", sets_rejecting_mode));
        self.any_mode_rejects_type_aware |= self.default_mode_rejects_type_aware.active;
        self.collect_jobs(root);
    }

    fn collect_jobs(&mut self, root: YamlNode<'_>) {
        for (key, job) in root.as_mapping().into_iter().flat_map(|jobs| jobs.iter()) {
            let name = key.as_str().unwrap_or_default();
            if !self.jobs.insert(name.to_owned()) {
                self.split_jobs.insert(name.to_owned());
            }
            self.split_jobs
                .extend(parent_names(job).into_iter().map(str::to_owned));
            self.any_mode_rejects_type_aware |= job
                .get("variables")
                .into_iter()
                .chain(conditional_variables(job))
                .any(|vars| any_value(vars, "FALLOW_ARGS", sets_rejecting_mode));
        }
    }

    /// Another definition or a parent can supply the arguments of a job. The
    /// variables of a workflow rule apply to each job.
    fn can_select_rejecting_mode(&self, name: Option<&str>, job: YamlNode<'_>) -> bool {
        if name.is_none_or(|name| name == "workflow" || self.split_jobs.contains(name))
            || custom_parent(self.custom_template, job)
        {
            return true;
        }
        let local = job.get("variables");
        let inherits = local.is_none_or(|vars| vars.get("FALLOW_ARGS").is_none());
        (inherits && self.default_mode_rejects_type_aware.active)
            || local
                .into_iter()
                .chain(conditional_variables(job))
                .any(|vars| any_value(vars, "FALLOW_ARGS", sets_rejecting_mode))
    }

    /// A rule or a matrix entry can add the type-aware setting or the report
    /// mode after the job variables apply.
    pub(super) fn note_conditional_type_aware(
        &self,
        source: &str,
        root: YamlNode<'_>,
        notes: &mut Vec<Note>,
    ) {
        if !self.any_mode_rejects_type_aware {
            return;
        }
        let jobs = root.as_mapping().into_iter().flat_map(|jobs| jobs.iter());
        let conditional = jobs
            .filter(|(name, job)| self.can_select_rejecting_mode(name.as_str(), *job))
            .flat_map(|(_, job)| conditional_variables(job));
        for vars in conditional {
            let (name, note) = if any_value(vars, TYPE_AWARE_VARIABLE, sets_type_aware) {
                (
                    TYPE_AWARE_VARIABLE,
                    type_aware_mode_note(TYPE_AWARE_VARIABLE),
                )
            } else if self.default_type_aware.active
                && vars.get(TYPE_AWARE_VARIABLE).is_none()
                && any_value(vars, "FALLOW_ARGS", sets_rejecting_mode)
            {
                ("FALLOW_ARGS", INHERITED_TYPE_AWARE_NOTE.to_owned())
            } else {
                continue;
            };
            let line = vars
                .get(name)
                .and_then(|value| value.byte_range())
                .map_or(1, |span| line_of(source, span.start));
            notes.push((line, note));
        }
    }

    fn selects_brief(
        &self,
        selected: Option<&str>,
        local_args: Option<&str>,
        gitlab: bool,
    ) -> bool {
        selected.is_none_or(|name| name == "audit" || dynamic_value(name))
            && local_args.map_or_else(|| gitlab && self.defaults.contains("args"), requests_brief)
    }

    fn mode_use(
        &self,
        indices: &[usize],
        selected: Option<&str>,
        local_args: Option<&str>,
        gitlab: bool,
    ) -> ModeUse {
        let defaults = gitlab
            && self
                .default_line
                .is_some_and(|line| indices.contains(&line));
        let command = selected
            .filter(|name| !defaults && !dynamic_value(name))
            .unwrap_or("dead-code");
        let split = gitlab && indices.iter().any(|line| self.split_lines.contains(line));
        ModeUse {
            rejects: local_args.map_or_else(
                || {
                    gitlab
                        && matches!(command, "dead-code" | "check")
                        && self.default_mode_rejects_type_aware.active
                },
                |args| {
                    (!defaults || self.default_mode_rejects_type_aware.active)
                        && invocations::wrapper_rejects_type_aware(command, args)
                },
            ),
            defaults,
            definition: match (split, self.any_mode_rejects_type_aware) {
                (false, _) => Definition::Single,
                (true, false) => Definition::Split,
                (true, true) => Definition::SplitRejectingMode,
            },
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
        &mut self,
        source: &str,
        root: YamlNode<'_>,
        lines: &[String],
        groups: &[Vec<usize>],
        anchored: &FxHashSet<usize>,
    ) -> Vec<bool> {
        self.split_lines = root
            .as_mapping()
            .into_iter()
            .flat_map(|jobs| jobs.iter())
            .filter(|(key, _)| {
                key.as_str()
                    .is_some_and(|name| self.split_jobs.contains(name))
            })
            .filter_map(|(_, job)| job.get("variables"))
            .flat_map(|vars| mapping_lines(source, vars))
            .collect();
        let templates = template_lines(
            source,
            root,
            self.custom_template || root.get(".fallow").is_some(),
        );
        let defaults = root
            .get("variables")
            .map(|vars| mapping_lines(source, vars))
            .unwrap_or_default();
        self.default_line = defaults.first().copied();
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

/// The GitLab variable for the type-aware setting.
const TYPE_AWARE_VARIABLE: &str = "FALLOW_TYPE_AWARE";

fn type_aware_input(key: &str) -> bool {
    key == "type-aware" || key == TYPE_AWARE_VARIABLE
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

/// The wrappers add a CLI flag only for `true` and `false`.
fn forwards_type_aware(value: &str) -> bool {
    matches!(value, "true" | "false") || dynamic_value(value)
}

fn type_aware_line<'a>(lines: &'a [String], indices: &[usize]) -> Option<(usize, KeyLine<'a>)> {
    indices
        .iter()
        .filter_map(|&i| Some((i, key_line(&lines[i])?)))
        .find(|(_, key)| type_aware_input(key.key))
}

fn type_aware_mode_note(key: &str) -> String {
    format!(
        "Check {key}. Version 4 rejects it on a dead-code run with --trace-file, --trace-dependency or --impact-closure. Remove it only from these runs"
    )
}

const INHERITED_TYPE_AWARE_NOTE: &str = "Set FALLOW_TYPE_AWARE to an empty string where these arguments apply. The report mode does not use it, and version 4 rejects the inherited setting";

/// The text after the anchor name of a scalar, for example `&cmd dead-code`.
fn without_anchor(value: &str) -> &str {
    value
        .strip_prefix('&')
        .and_then(|anchor| anchor.split_once(' '))
        .map_or(value, |(_, value)| value.trim().trim_matches(['"', '\'']))
}

/// The migration does not edit a YAML anchor. Check the settings of each
/// mapping that uses one before its lines leave the group.
pub(super) fn note_anchored_mode(
    lines: &[String],
    groups: &[Vec<usize>],
    anchored: &FxHashSet<usize>,
    notes: &mut Vec<Note>,
) {
    let mut noted = FxHashSet::default();
    for group in groups {
        let find = |names: [&str; 2]| {
            group
                .iter()
                .filter_map(|&i| Some((i, key_line(&lines[i])?)))
                .find(|(_, key)| names.contains(&key.key))
        };
        let Some((index, _)) = type_aware_line(lines, group) else {
            continue;
        };
        let Some((args_index, args)) = find(["args", "FALLOW_ARGS"]) else {
            continue;
        };
        let command = find(["command", "FALLOW_COMMAND"]);
        // A GitLab job with an anchored line is shared. The shared check
        // covers a setting outside the anchor.
        let action = args.key == "args";
        let in_anchor = |line: usize| anchored.contains(&line);
        if !in_anchor(index)
            && !(action
                && (in_anchor(args_index) || command.as_ref().is_some_and(|(i, _)| in_anchor(*i))))
        {
            continue;
        }
        let command = command
            .as_ref()
            .map(|(_, key)| without_anchor(key.value))
            .filter(|value| !dynamic_value(value))
            .unwrap_or(if action { "" } else { "dead-code" });
        let value = without_anchor(args.value);
        if invocations::wrapper_rejects_type_aware(command, value) && noted.insert(index) {
            note_type_aware_mode(lines, group, notes);
        }
    }
}

/// Several jobs can use this setting, or the command is not known. The
/// migration cannot prove that each run selects a report that ignores it.
fn note_type_aware_mode(lines: &[String], indices: &[usize], notes: &mut Vec<Note>) {
    if let Some((index, key)) =
        type_aware_line(lines, indices).filter(|(_, key)| forwards_type_aware(key.value))
    {
        notes.push((index + 1, type_aware_mode_note(key.key)));
    }
}

/// Why the migration removes a structured type-aware setting.
fn unused_type_aware_reason(args: &str, rejecting_mode: bool) -> String {
    if rejecting_mode {
        format!("the report mode in {args} does not use it")
    } else {
        "no selected analysis uses it".to_owned()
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
        reason: &str,
        notes: &mut Vec<Note>,
    ) {
        for &index in indices {
            if let Some(key) = key_line(&lines[index])
                && type_aware_input(key.key)
            {
                if dynamic_value(key.value) {
                    notes.push((index + 1, format!("Check {}. Remove it if it evaluates to true or false, because {reason}", key.key)));
                    continue;
                }
                if !matches!(key.value, "true" | "false") {
                    continue;
                }
                self.notices
                    .push((index + 1, format!("Removed {} because {reason}.", key.key)));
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

    /// The job cannot run on version 4 with the type-aware setting that it
    /// inherits. Only an empty value in the job cancels a pipeline variable.
    fn note_inherited_type_aware(
        &self,
        lines: &[String],
        indices: &[usize],
        args_line: usize,
        notes: &mut Vec<Note>,
    ) {
        if self.pipeline.default_type_aware.active && type_aware_line(lines, indices).is_none() {
            notes.push((args_line, INHERITED_TYPE_AWARE_NOTE.to_owned()));
        }
    }

    fn note_inherited(
        &self,
        lines: &[String],
        indices: &[usize],
        (mode, brief): (ModeUse, bool),
        args_line: usize,
        notes: &mut Vec<Note>,
    ) {
        if mode.rejects {
            self.note_inherited_type_aware(lines, indices, args_line, notes);
        }
        if brief {
            self.note_inherited_brief_selectors(lines, indices, args_line, notes);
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
        let local_args = extra.as_ref().map(|(_, key)| key.value);
        let brief = self.pipeline.selects_brief(selected, local_args, gitlab);
        let mode = self
            .pipeline
            .mode_use(indices, selected, local_args, gitlab);
        if shared || (unknown && has_selector(lines, indices)) {
            note_shared_selection(lines, indices, brief, notes);
        } else if mode.needs_note(unknown || extra.is_none()) {
            note_type_aware_mode(lines, indices, notes);
        }
        if let Some((index, _)) = extra.as_ref().filter(|_| gitlab) {
            self.note_inherited(lines, indices, (mode, brief), index + 1, notes);
        }
        if let Some((index, key)) = &extra {
            let known = selected.filter(|command| !shared && !dynamic_value(command));
            if !can_rewrite(key, selected, known, unknown, index + 1, notes) {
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
                if mode.needs_error_note() {
                    note_type_aware_mode(lines, indices, notes);
                }
                return;
            }
        };
        let unused = UnusedSettings {
            readers: result.skips_readers,
            brief: result.audit_brief,
        };
        if let Some((index, key)) = extra {
            self.notices
                .extend(result.notices.into_iter().map(|note| (index + 1, note)));
            if result.value != key.value {
                lines[index] = render_args(&lines[index], &key, args, &result.value);
            }
        }
        self.clear_unused(lines, indices, args, (mode, unused), notes);
    }

    /// Remove the structured settings that the selected command ignores.
    fn clear_unused(
        &mut self,
        lines: &mut [String],
        indices: &[usize],
        args: &str,
        (mode, unused): (ModeUse, UnusedSettings),
        notes: &mut Vec<Note>,
    ) {
        if mode.definition != Definition::Single {
            // The other definition can select a command that reads the setting.
            if unused.readers || unused.brief {
                note_shared_selection(lines, indices, unused.brief, notes);
            }
            return;
        }
        if unused.readers || mode.rejects_locally() {
            let reason = unused_type_aware_reason(args, mode.rejects_locally());
            self.remove_unused_type_aware(lines, indices, &reason, notes);
        }
        if unused.brief {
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
    fn removed_options_get_an_edit_or_a_note() {
        let run = |command: &str| {
            let mut lines = [
                command.to_owned(),
                "FALLOW_ARGS: --baseline-mode count --quiet".to_owned(),
            ];
            let mut notes = Vec::new();
            CommandMode::default().wrapper_args(
                &mut lines,
                &[0, 1],
                ["FALLOW_COMMAND", "FALLOW_ARGS"],
                false,
                &mut notes,
            );
            (lines[1].clone(), notes)
        };
        let (line, notes) = run("FALLOW_COMMAND: architecture");
        assert_eq!((line.as_str(), notes.len()), ("FALLOW_ARGS: --quiet", 0));
        // Another file can set the command.
        let (_, notes) = run("OTHER: x");
        assert!(
            notes[0].1.contains("Remove `--baseline-mode count`"),
            "{notes:?}"
        );
        let run = |command: &str, args: &str| {
            let mut lines = [format!("command: {command}"), format!("args: {args}")];
            let mut notes = Vec::new();
            CommandMode::default().wrapper_args(
                &mut lines,
                &[0, 1],
                ["command", "args"],
                false,
                &mut notes,
            );
            (lines[1].clone(), notes)
        };
        // A variable in the arguments does not hide the command.
        let (_, notes) = run("fix", "--root $DIR --yes");
        assert!(
            notes[0].1.contains("--plan fallow-fix-plan.json"),
            "{notes:?}"
        );
        let (line, _) = run("flags", "--output json --quiet");
        assert_eq!(line, "args: --quiet");
    }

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

    /// Migrate `source` after the pipeline collects `documents`, root first.
    fn migrate_gitlab(documents: &[&str], source: &str) -> (String, Vec<super::Note>) {
        let mut notes = Vec::new();
        let mut mode = CommandMode::default();
        for document in documents {
            let document = super::super::yaml_document(document, &mut notes).unwrap();
            mode.pipeline.collect(document.root());
        }
        let doc = super::super::yaml_document(source, &mut notes).unwrap();
        let after = super::super::gitlab_document(source, doc.root(), None, &mut notes, &mut mode);
        (after, notes)
    }

    #[test]
    fn a_job_that_another_file_changes_keeps_its_type_aware_switch() {
        let include = "scan:\n  extends: .fallow\n  variables:\n    FALLOW_COMMAND: dead-code\n    FALLOW_ARGS: '--trace-file a.ts'\n    FALLOW_TYPE_AWARE: 'false'\n";
        for root in [
            "scan:\n  variables:\n    FALLOW_ARGS: '--trace a.ts:x'\n",
            "child:\n  extends: scan\n  variables:\n    FALLOW_ARGS: '--trace a.ts:x'\n",
        ] {
            let (after, notes) = migrate_gitlab(&[root, include], include);
            assert_eq!(after, include);
            assert!(
                notes
                    .iter()
                    .any(|(line, note)| *line == 6 && note.contains("--trace-file")),
                "{notes:?}"
            );
        }
        let include = "scan:\n  extends: .fallow\n  variables:\n    FALLOW_COMMAND: audit\n    FALLOW_ONLY_ANALYSES: health\n    FALLOW_TYPE_AWARE: 'false'\n";
        let root = "scan:\n  variables:\n    FALLOW_ONLY_ANALYSES: dead-code\n";
        let (after, notes) = migrate_gitlab(&[root, include], include);
        assert_eq!(after, include);
        assert!(notes.iter().any(|(line, _)| *line == 6), "{notes:?}");
    }

    #[test]
    fn a_conditional_or_anchored_type_aware_switch_needs_a_note() {
        let job = "scan:\n  extends: .fallow\n  variables:\n    FALLOW_COMMAND: dead-code\n    FALLOW_ARGS: '--trace-file a.ts'\n";
        for (source, line) in [
            (
                format!("{job}  rules:\n    - variables:\n        FALLOW_TYPE_AWARE: 'true'\n"),
                8,
            ),
            (
                format!("{job}  parallel:\n    matrix:\n      - FALLOW_TYPE_AWARE: ['true', 'false']\n"),
                8,
            ),
            (
                format!("{job}workflow:\n  rules:\n    - variables:\n        FALLOW_TYPE_AWARE: 'true'\n"),
                9,
            ),
            (
                format!("{}    FALLOW_TYPE_AWARE: 'false'\n", job.replace("variables:", "variables: &vars")),
                6,
            ),
            (
                "variables:\n  FALLOW_TYPE_AWARE: 'true'\nscan:\n  rules:\n    - variables:\n        FALLOW_ARGS: '--trace-file a.ts'\n".to_owned(),
                6,
            ),
        ] {
            let (after, notes) = migrate_gitlab(&[&source], &source);
            assert_eq!(after, source);
            let found: Vec<_> = notes
                .iter()
                .filter(|(_, note)| note.contains("FALLOW_TYPE_AWARE"))
                .map(|(at, _)| *at)
                .collect();
            assert_eq!(found, [line], "{source}{notes:?}");
        }

        let source = "jobs:\n  a:\n    steps:\n      - uses: fallow-rs/fallow@v3\n        with: &config\n          command: dead-code\n          type-aware: false\n          args: --trace-file a.ts\n      - uses: fallow-rs/fallow@v3\n        with: *config\n";
        let mut notes = Vec::new();
        let after = super::super::workflow(source, &mut notes, &mut CommandMode::default());
        assert_eq!(after, source);
        assert!(
            matches!(notes.as_slice(), [(7, note)] if note.contains("Check type-aware")),
            "{notes:?}"
        );
    }

    #[test]
    fn a_workflow_rule_can_select_the_report_mode_of_a_job() {
        let source = "workflow:\n  rules:\n    - variables:\n        FALLOW_ARGS: '--trace-file a.ts'\nscan:\n  extends: .fallow\n  variables:\n    FALLOW_COMMAND: dead-code\n    FALLOW_TYPE_AWARE: 'true'\n";
        let (after, notes) = migrate_gitlab(&[source], source);
        assert_eq!(after, source);
        assert!(matches!(notes.as_slice(), [(9, _)]), "{notes:?}");
    }

    #[test]
    fn an_anchored_action_command_or_step_needs_a_type_aware_note() {
        for (source, line) in [
            (
                "jobs:\n  a:\n    steps:\n      - uses: fallow-rs/fallow@v3\n        with:\n          command: &cmd dead-code\n          type-aware: true\n          args: --trace-file a.ts\n",
                7,
            ),
            (
                "jobs:\n  a:\n    steps:\n      - &scan\n        uses: fallow-rs/fallow@v3\n        with:\n          command: dead-code\n          type-aware: true\n          args: --trace-file a.ts\n      - *scan\n",
                8,
            ),
        ] {
            let mut notes = Vec::new();
            let after = super::super::workflow(source, &mut notes, &mut CommandMode::default());
            assert_eq!(after, source);
            assert!(
                matches!(notes.as_slice(), [(at, _)] if *at == line),
                "{notes:?}"
            );
        }
    }

    #[test]
    fn a_rule_on_a_job_with_another_report_mode_needs_no_note() {
        let source = "scan:\n  extends: .fallow\n  variables:\n    FALLOW_COMMAND: dead-code\n    FALLOW_ARGS: '--trace-file a.ts'\nother:\n  extends: .fallow\n  variables:\n    FALLOW_COMMAND: dead-code\n    FALLOW_ARGS: '--trace a.ts:x'\n  rules:\n    - variables:\n        FALLOW_TYPE_AWARE: 'true'\n";
        let (_, notes) = migrate_gitlab(&[source], source);
        assert!(notes.is_empty(), "{notes:?}");
    }

    #[test]
    fn root_arguments_cancel_the_report_mode_of_an_include() {
        let root = "variables:\n  FALLOW_ARGS: ''\n  FALLOW_TYPE_AWARE: 'true'\n";
        let include = "variables:\n  FALLOW_ARGS: '--trace-file a.ts'\n";
        let (_, notes) = migrate_gitlab(&[root, include], include);
        assert!(
            notes
                .iter()
                .all(|(_, note)| !note.contains("FALLOW_TYPE_AWARE")),
            "{notes:?}"
        );
    }

    #[test]
    fn an_empty_default_in_the_root_file_cancels_an_included_type_aware_switch() {
        let root = "variables:\n  FALLOW_TYPE_AWARE: ''\nscan:\n  extends: .fallow\n  variables:\n    FALLOW_COMMAND: dead-code\n    FALLOW_ARGS: '--trace-file a.ts'\n";
        let include = "variables:\n  FALLOW_TYPE_AWARE: 'true'\n";
        let (after, notes) = migrate_gitlab(&[root, include], root);
        assert_eq!(after, root);
        assert!(notes.is_empty(), "{notes:?}");
    }

    #[test]
    fn quoted_input_names_migrate() {
        let source = "jobs:\n  a:\n    steps:\n      - uses: fallow-rs/fallow@v3\n        with:\n          'command': dead-code\n          \"type-aware\": false\n          'args' : --trace-file a.ts\n";
        let after = super::super::workflow(source, &mut Vec::new(), &mut CommandMode::default());
        assert!(!after.contains("type-aware"), "{after}");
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

    /// Version 3 ignored the switch on these reports and version 4 stops, so a
    /// job that keeps it fails after the upgrade.
    #[test]
    fn report_modes_without_type_aware_analysis_drop_the_structured_switch() {
        let removed = Some("does not use it.");
        for (mode, value, notice) in [
            ("--trace-file a.ts", "true", removed),
            ("--trace-file=a.ts", "false", removed),
            ("--trace-dependency react", "false", removed),
            ("--impact-closure a.ts", "true", removed),
            ("--trace a.ts:b", "true", None),
            ("--trace a.ts:b", "false", None),
            ("--symbol-impact a.ts:b", "true", None),
            ("--explain", "true", None),
            ("--trace-file a.ts", "auto", None),
        ] {
            for ([command, args, input], empty) in [
                (["command", "args", "type-aware"], ""),
                (
                    ["FALLOW_COMMAND", "FALLOW_ARGS", "FALLOW_TYPE_AWARE"],
                    "FALLOW_TYPE_AWARE: ''\n",
                ),
            ] {
                let mut lines = [
                    format!("{command}: dead-code\n"),
                    format!("{args}: '{mode}'\n"),
                    format!("{input}: '{value}'\n"),
                ];
                let kept = lines[2].clone();
                let mut notes = Vec::new();
                let mut first = CommandMode::default();
                first.wrapper_args(&mut lines, &[0, 1, 2], [command, args], false, &mut notes);
                let expected = if notice.is_some() { empty } else { &kept };
                assert_eq!(lines[2], expected, "{mode} {value}");
                let found: Vec<_> = first.notices.iter().map(|(_, text)| text).collect();
                assert_eq!(found.len(), usize::from(notice.is_some()), "{found:?}");
                assert!(
                    notice.is_none_or(|text| found[0].ends_with(text)),
                    "{found:?}"
                );

                let migrated = lines.clone();
                let mut second = CommandMode::default();
                second.wrapper_args(&mut lines, &[0, 1, 2], [command, args], false, &mut notes);
                assert_eq!(lines, migrated);
                assert!(second.notices.is_empty(), "{:?}", second.notices);
                assert!(notes.is_empty(), "{notes:?}");
            }
        }
    }

    #[test]
    fn a_report_mode_with_an_unresolved_type_aware_switch_needs_a_note() {
        for (command, mode, value) in [
            ("dead-code", "--trace-file a.ts", "${{ inputs.ta }}"),
            ("${{ inputs.command }}", "--trace-file a.ts", "true"),
            (
                "dead-code",
                "--impact-closure a.ts --baseline b.json --fail-on-baseline-growth",
                "true",
            ),
        ] {
            let mut lines = [
                format!("command: {command}\n"),
                format!("args: '{mode}'\n"),
                format!("type-aware: {value}\n"),
            ];
            let before = lines.clone();
            let mut notes = Vec::new();
            CommandMode::default().wrapper_args(
                &mut lines,
                &[0, 1, 2],
                ["command", "args"],
                false,
                &mut notes,
            );
            assert_eq!(lines, before);
            let found = notes
                .iter()
                .filter(|(at, note)| *at == 3 && note.starts_with("Check type-aware."));
            assert_eq!(found.count(), 1, "{command} {mode}: {notes:?}");
        }
    }

    #[test]
    fn an_inherited_report_mode_or_type_aware_switch_needs_a_note() {
        const CHECK: &str = "Check FALLOW_TYPE_AWARE.";
        const EMPTY: &str = "Set FALLOW_TYPE_AWARE to an empty string";
        let defaults = "FALLOW_COMMAND: dead-code\n";
        for (global, local, expected) in [
            (
                "FALLOW_ARGS: --trace-file a.ts",
                "FALLOW_TYPE_AWARE: 'true'",
                Some((7, CHECK)),
            ),
            (
                "FALLOW_TYPE_AWARE: 'false'",
                "FALLOW_ARGS: --trace-dependency react",
                Some((7, EMPTY)),
            ),
            (
                "FALLOW_TYPE_AWARE: 'true'\n  FALLOW_ARGS: --impact-closure a.ts",
                "FALLOW_COMMAND: dead-code",
                Some((3, CHECK)),
            ),
            (
                "FALLOW_TYPE_AWARE: 'true'",
                "FALLOW_ARGS: --trace a.ts:b",
                None,
            ),
            (
                "FALLOW_ARGS: --trace-file a.ts",
                "FALLOW_ARGS: --explain\n    FALLOW_TYPE_AWARE: 'true'",
                None,
            ),
        ] {
            let source = format!(
                "variables:\n  {defaults}  {global}\njob:\n  extends: .fallow\n  variables:\n    {local}\n"
            );
            let mut notes = Vec::new();
            let doc = super::super::yaml_document(&source, &mut notes).unwrap();
            let mut mode = CommandMode::default();
            mode.pipeline.collect(doc.root());
            let after =
                super::super::gitlab_document(&source, doc.root(), None, &mut notes, &mut mode);
            assert_eq!(after, source);
            let found: Vec<_> = notes
                .iter()
                .filter(|(_, note)| note.contains("FALLOW_TYPE_AWARE"))
                .collect();
            assert_eq!(
                found.len(),
                usize::from(expected.is_some()),
                "{source}: {notes:?}"
            );
            if let Some((line, text)) = expected {
                assert_eq!(found[0].0, line, "{source}: {notes:?}");
                assert!(found[0].1.starts_with(text), "{source}: {notes:?}");
            }
        }
    }
}
