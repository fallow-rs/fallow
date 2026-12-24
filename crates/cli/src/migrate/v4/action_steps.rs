//! The steps of a GitHub workflow that use the Fallow Action.

use super::super::{
    action_outputs,
    health_gates::{CiHealthAction, MappingEntry, classify_action_step},
    invocations::{Command, command_notes, rule_list},
    yaml_commands::scalars,
};
use super::{
    CiLines, CommandMode, KeyLine, Note, anchored_lines, clone_gates::CloneStep, command_lines,
    dynamic_value, key_line, line_of, manual_replacements, mapping_lines, removed_inputs, render,
    selects_private_leak_in_inputs, split_names, support, threshold_notes, unused_inputs,
    wrapper_args, yaml_document,
};
use rustc_hash::FxHashSet;

/// The ids of the Fallow steps in one job.
#[derive(Default)]
struct StepIds<'a> {
    /// The migration changes the references to the outputs of these steps.
    edited: Vec<&'a str>,
    /// The user changes these references. They get notes and no edits.
    by_hand: Vec<&'a str>,
}

pub(super) fn action_inputs(
    source: &str,
    root: support::yaml::YamlNode<'_>,
    shared: &FxHashSet<usize>,
    notes: &mut Vec<Note>,
) -> (CiLines, String) {
    let mut groups = CiLines::default();
    let mut edits = Vec::new();
    let mut by_hand = Vec::new();
    for job in root
        .get("jobs")
        .and_then(|jobs| jobs.as_mapping())
        .into_iter()
        .flat_map(|jobs| jobs.values())
    {
        let mut ids = StepIds::default();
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
            action_step(source, step, shared, &mut groups, &mut ids, notes);
        }
        action_outputs::collect(source, job, &ids.edited, &mut edits);
        action_outputs::collect(source, job, &ids.by_hand, &mut by_hand);
    }
    by_hand.sort_unstable();
    by_hand.dedup();
    for at in by_hand {
        notes.push((
            line_of(source, at),
            "V4 renamed the Action output `issues`. Use `outputs.findings`".to_owned(),
        ));
    }
    edits.retain(|&at| !shared.contains(&(line_of(source, at) - 1)));
    let after = rename_outputs(source, edits, &mut groups.commands);
    (groups, after)
}

/// Collect the inputs, the clone gate and the id of a step that uses the
/// Fallow Action.
fn action_step<'a>(
    source: &'a str,
    step: support::yaml::YamlNode<'a>,
    shared: &FxHashSet<usize>,
    groups: &mut CiLines,
    ids: &mut StepIds<'a>,
    notes: &mut Vec<Note>,
) {
    let Some(uses) = step.get("uses") else {
        return;
    };
    let Some(pin) = uses
        .as_str()
        .and_then(|name| name.strip_prefix("fallow-rs/fallow@"))
    else {
        return;
    };
    let line = uses
        .byte_range()
        .map_or(1, |span| line_of(source, span.start));
    let version = action_outputs::step_version(source, uses).unwrap_or(pin);
    let is_old = action_outputs::old_pin(version);
    let clone_step = CloneStep::action(source, step.get("with"), line, version);
    let id = step.get("id").and_then(|id| id.as_str());
    let inputs = step
        .get("with")
        .map(|inputs| mapping_lines(source, inputs))
        .unwrap_or_default();
    if shared.contains(&(line - 1)) {
        if !is_old {
            groups
                .clone_steps
                .extend(clone_step.map(CloneStep::without_edit));
            ids.by_hand.extend(id);
        }
        // Keep only the anchored inputs. They get notes and no edits.
        let anchored = inputs.into_iter().filter(|line| shared.contains(line));
        groups.inputs.push(anchored.collect());
        return;
    }
    groups.requests.private_leak |= step.get("with").is_some_and(|inputs| {
        selects_private_leak_in_inputs(inputs, ["issue-types", "only-rules"])
    });
    if is_old {
        notes.push((line,format!("The Action is pinned to `{pin}`. Use `fallow-rs/fallow@v3` or version 3.59 or newer, then repeat the migration")));
    } else if action_outputs::is_commit(version) {
        groups
            .clone_steps
            .extend(clone_step.map(CloneStep::without_edit));
        groups.unknown_inputs.push(inputs);
        ids.by_hand.extend(id);
    } else {
        groups.clone_steps.extend(clone_step);
        groups.inputs.push(inputs);
        ids.edited.extend(id);
    }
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
        migrate_step(&mut lines, &step, notes, mode);
    }
    let mut by_hand = Vec::new();
    for step in groups.unknown_inputs {
        by_hand.extend(note_step_changes(&lines, &step, notes, mode));
    }
    mode.apply_clone_gates(&mut lines, groups.clone_steps);
    removed_inputs::note_remaining(removed, source, &lines, notes);
    let after = lines.concat();
    if !by_hand.is_empty() {
        for (index, line) in by_hand {
            lines[index] = line;
        }
        mode.final_workflow = Some(lines.concat());
    }
    after
}

fn migrate_step(
    lines: &mut [String],
    step: &[usize],
    notes: &mut Vec<Note>,
    mode: &mut CommandMode,
) {
    mode.note_wrapper_threshold(lines, step, ["command", "args", "threshold"]);
    mode.wrapper_args(lines, step, ["command", "args"], false, notes);
    mode.audit_args(lines, step, ["command", "args"], None, notes);
    rewrite_step(lines, step, notes, mode);
}

/// Write each change of a step as a note, and do not change the step. The
/// result has each line that keeps its number after the change.
fn note_step_changes(
    lines: &[String],
    step: &[usize],
    notes: &mut Vec<Note>,
    mode: &mut CommandMode,
) -> Vec<(usize, String)> {
    let mut by_hand = Vec::new();
    let mut changed = lines.to_vec();
    let first_notice = mode.notices.len();
    migrate_step(&mut changed, step, notes, mode);
    // The notices tell what the migration did. Here the user does it.
    for (_, notice) in &mut mode.notices[first_notice..] {
        for (done, to_do) in [("Added ", "Add "), ("Removed ", "Remove ")] {
            if let Some(rest) = notice.strip_prefix(done) {
                *notice = format!("{to_do}{rest}");
            }
        }
        *notice = notice.replace("The migrated command", "The changed command");
    }
    for &index in step {
        let (old, new) = (&lines[index], &changed[index]);
        let note = if old == new {
            let Some(key) = key_line(old).filter(|key| key.key == "args") else {
                continue;
            };
            let hints =
                manual_replacements(&threshold_notes::block_text(lines, index, key.value), false);
            if hints.is_empty() {
                continue;
            }
            format!("Check the extra arguments. {hints}")
        } else if new.is_empty() {
            // An empty line keeps the numbers of the next lines.
            by_hand.push((index, "\n".to_owned()));
            format!("Remove `{}`", old.trim())
        } else if let Some(added) = new.strip_prefix(old.as_str()) {
            format!("Add `{}` to the inputs of the step", added.trim())
        } else {
            by_hand.push((index, new.clone()));
            format!("Replace `{}` with `{}`", old.trim(), new.trim())
        };
        notes.push((index + 1, note));
    }
    by_hand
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
