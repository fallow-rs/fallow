//! The steps of a GitHub workflow that use the Fallow Action.

use super::super::{
    action_outputs,
    health_gates::{CiHealthAction, MappingEntry, classify_action_step},
    invocations::{Command, command_notes, rule_list},
    yaml_commands::scalars,
};
use super::{
    CiLines, CommandMode, KeyLine, Note, anchored_lines, clone_gates::CloneStep, command_lines,
    dynamic_value, key_line, line_of, mapping_lines, removed_inputs, render,
    selects_private_leak_in_inputs, split_names, support, unused_inputs, wrapper_args,
    yaml_document,
};
use rustc_hash::FxHashSet;

pub(super) fn action_inputs(
    source: &str,
    root: support::yaml::YamlNode<'_>,
    shared: &FxHashSet<usize>,
    notes: &mut Vec<Note>,
) -> (CiLines, String) {
    let mut groups = CiLines::default();
    let mut edits = Vec::new();
    for job in root
        .get("jobs")
        .and_then(|jobs| jobs.as_mapping())
        .into_iter()
        .flat_map(|jobs| jobs.values())
    {
        let mut ids = Vec::new();
        for step in job
            .get("steps")
            .and_then(|steps| steps.as_sequence())
            .into_iter()
            .flatten()
        {
            groups.headers.extend(mapping_lines(source, step));
            groups.requests.scripts(step, &["run"]);
            if let Some(run) = step.get("run") {
                scalars(run, &mut groups.commands);
            }
            let Some(uses) = step.get("uses") else {
                continue;
            };
            let Some(pin) = uses
                .as_str()
                .and_then(|name| name.strip_prefix("fallow-rs/fallow@"))
            else {
                continue;
            };
            let line = uses
                .byte_range()
                .map_or(1, |span| line_of(source, span.start));
            if shared.contains(&(line - 1)) {
                // Keep only the anchored inputs. They get notes and no edits.
                let mut inputs = step
                    .get("with")
                    .map_or_else(Vec::new, |inputs| mapping_lines(source, inputs));
                inputs.retain(|line| shared.contains(line));
                groups.inputs.push(inputs);
                continue;
            }
            groups.requests.private_leak |= step.get("with").is_some_and(|inputs| {
                selects_private_leak_in_inputs(inputs, ["issue-types", "only-rules"])
            });
            if action_outputs::old_pin(pin) {
                notes.push((line,format!("The Action is pinned to `{pin}`. Use `fallow-rs/fallow@v3` or version 3.59 or newer, then repeat the migration")));
                continue;
            }
            groups
                .clone_steps
                .extend(CloneStep::action(source, step.get("with"), line, pin));
            if let Some(inputs) = step.get("with") {
                groups.inputs.push(mapping_lines(source, inputs));
            }
            if let Some(id) = step.get("id").and_then(|id| id.as_str()) {
                ids.push(id);
            }
        }
        action_outputs::collect(source, job, &ids, &mut edits);
    }
    edits.retain(|&at| !shared.contains(&(line_of(source, at) - 1)));
    let after = rename_outputs(source, edits, &mut groups.commands);
    (groups, after)
}

/// Rename the `issues` output at each position, and move the commands after it.
fn rename_outputs(
    source: &str,
    mut positions: Vec<usize>,
    commands: &mut [std::ops::Range<usize>],
) -> String {
    let added = "findings".len() - "issues".len();
    let mut after = source.to_owned();
    positions.sort_unstable();
    positions.dedup();
    for at in positions.into_iter().rev() {
        after.replace_range(at..at + "issues".len(), "findings");
        for span in commands.iter_mut() {
            span.start += if at < span.start { added } else { 0 };
            span.end += if at < span.end { added } else { 0 };
        }
    }
    after
}

pub(super) fn workflow(source: &str, notes: &mut Vec<Note>, mode: &mut CommandMode) -> String {
    let Some(document) = yaml_document(source, notes) else {
        return source.to_owned();
    };
    mode.notices
        .extend(command_notes::workflow_notes(source, document.root()));
    mode.notices
        .extend(unused_inputs::action_notes(source, document.root()));
    mode.notices
        .extend(action_outputs::version_notes(source, document.root()));
    let removed = removed_inputs::find(source, document.root(), removed_inputs::Wrapper::Action);
    let mut lines: Vec<String> = source.split_inclusive('\n').map(str::to_owned).collect();
    let shared = anchored_lines(&lines, notes);
    let (mut groups, after) = action_inputs(source, document.root(), &shared, notes);
    if after != source {
        lines = after.split_inclusive('\n').map(str::to_owned).collect();
    }
    groups.exclude_anchors(&shared, &lines, notes);
    command_lines(&mut lines, &["run"], &groups, notes, mode);
    for step in groups.inputs {
        mode.note_wrapper_threshold(&lines, &step, ["command", "args", "threshold"]);
        mode.wrapper_args(&mut lines, &step, ["command", "args"], false, notes);
        mode.audit_args(&mut lines, &step, ["command", "args"], None, notes);
        rewrite_step(&mut lines, &step, notes, mode);
    }
    mode.apply_clone_gates(&mut lines, groups.clone_steps);
    removed_inputs::note_remaining(removed, source, &lines, notes);
    lines.concat()
}

/// Append a new YAML mapping entry after `after_index` without shifting line
/// indices of subsequent mapping blocks.
pub(super) fn append_mapping_line(lines: &mut [String], after_index: usize, line_body: &str) {
    let indent = key_line(&lines[after_index])
        .map(|key| key.indent.to_owned())
        .unwrap_or_default();
    let crlf = lines.iter().any(|line| line.ends_with("\r\n"));
    let target = &mut lines[after_index];
    if target.ends_with("\r\n") {
        target.push_str(&indent);
        target.push_str(line_body);
        target.push_str("\r\n");
    } else if target.ends_with('\n') {
        target.push_str(&indent);
        target.push_str(line_body);
        target.push('\n');
    } else {
        target.push_str(if crlf { "\r\n" } else { "\n" });
        target.push_str(&indent);
        target.push_str(line_body);
    }
}

/// Rewrite the inputs of one Fallow Action step.
fn rewrite_step(
    lines: &mut [String],
    step: &[usize],
    notes: &mut Vec<Note>,
    mode: &mut CommandMode,
) {
    let command_line = step
        .iter()
        .copied()
        .find(|index| key_line(&lines[*index]).is_some_and(|key| key.key == "command"));
    let selected = command_line.and_then(|i| key_line(&lines[i]).map(|key| key.value.to_owned()));
    let command = command_line
        .and_then(|index| key_line(&lines[index]).and_then(|key| Command::parse(key.value)));
    let expand = wrapper_args::expand_structured(selected.as_deref(), lines, step);
    let mut new_command = None;
    for &index in step {
        let line = lines[index].clone();
        let Some(key) = key_line(&line) else { continue };
        let new_key = match key.key {
            "issue-types" => "only-rules",
            "only" | "only-analyses" => "only-analyses",
            "skip" | "skip-analyses" => "skip-analyses",
            "fail-on-issues" => "findings-gate",
            "command" => "command",
            _ => continue,
        };
        if key.key != new_key && wrapper_args::conflicting_input(lines, step, new_key) {
            notes.push((
                index + 1,
                format!(
                    "Combine `{}` and the existing selection under `{new_key}`",
                    key.key
                ),
            ));
            continue;
        }
        if matches!(new_key, "only-analyses" | "skip-analyses")
            && (dynamic_value(key.value) || selected.as_deref().is_some_and(dynamic_value))
            && !matches!(selected.as_deref(), Some("audit"))
        {
            notes.push((index+1,format!("Check the expression in `{}` and use `{new_key}`. On a bare run include architecture wherever the list names dead-code",key.key)));
            continue;
        }
        if dynamic_value(key.value) {
            notes.push((
                index + 1,
                format!("Check the expression in `{}` and use `{new_key}`", key.key),
            ));
            continue;
        }
        let replacement = if key.key == "issue-types" {
            issue_types_input(&line, &key, command).map_err(|note| notes.push((index + 1, note)))
        } else {
            Ok(renamed_input(&line, &key, expand, index, mode).map(|text| (text, None)))
        };
        if let Ok(Some((text, moved))) = replacement {
            lines[index] = text;
            new_command = moved.or(new_command);
        }
    }
    if let (Some(command), Some(index)) = (new_command, command_line) {
        let line = lines[index].clone();
        if let Some(key) = key_line(&line) {
            lines[index] = render(&line, &key, "command", command.name());
        }
    }
    let entries: Vec<MappingEntry<'_>> = step
        .iter()
        .filter_map(|&index| {
            key_line(&lines[index]).map(|key| MappingEntry {
                index,
                key: key.key,
                value: key.value,
            })
        })
        .collect();
    match classify_action_step(&entries, mode.health_gates) {
        Some(CiHealthAction::InsertLine {
            after_index,
            line_body,
        }) => append_mapping_line(lines, after_index, line_body),
        Some(CiHealthAction::Note(line, note)) => notes.push((line, note.to_owned())),
        None => {}
    }
}

/// The v4 form of an Action input that keeps its value or maps an analysis
/// list.
fn renamed_input(
    line: &str,
    key: &KeyLine<'_>,
    expand: bool,
    index: usize,
    mode: &mut CommandMode,
) -> Option<String> {
    match key.key {
        "command" if key.value == "dupes" => Some(render(line, key, "command", "duplication")),
        "command" if key.value == "check" => Some(render(line, key, "command", "dead-code")),
        "fail-on-issues" => Some(render(line, key, "findings-gate", key.value)),
        "only" | "only-analyses" | "skip" | "skip-analyses" => {
            let new_key = if key.key.starts_with("only") {
                "only-analyses"
            } else {
                "skip-analyses"
            };
            let value = mode.analysis_input(expand, key.value, index);
            Some(render(line, key, new_key, &value))
        }
        _ => None,
    }
}

/// The `only-rules` form of an `issue-types` input, and the new command when
/// the list moves to `architecture`.
fn issue_types_input(
    line: &str,
    key: &KeyLine<'_>,
    command: Option<Command>,
) -> Result<Option<(String, Option<Command>)>, String> {
    let Some(command) = command else {
        return Err(
            "Choose command dead-code or architecture and replace issue-types with only-rules"
                .into(),
        );
    };
    let list = rule_list(command, &split_names(key.value)).map_err(|reason| {
        format!(
            "Use only-rules for issue-types `{}`. Check the list because {reason}",
            key.value
        )
    })?;
    let moved = (list.command != command).then_some(list.command);
    Ok(Some((render(line, key, "only-rules", &list.names), moved)))
}
