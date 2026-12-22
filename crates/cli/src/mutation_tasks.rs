//! Render the open tasks of a saved mutation report.

use crate::mutation_authored_saved::printable;
use crate::mutation_human::{equivalence_hint_text, export_test_files_note};
pub use fallow_mutation_runner::mutation_tasks::test_file_of;
use fallow_output::{
    MutantStatus, MutationTask, MutationTaskCoveringFile, MutationTaskWitness, MutationTasksOutput,
    MutationTasksSummary,
};
use std::fmt::Write as _;

/// The number of test files that the note of a static survivor names. The
/// JSON task has the full list.
const MAX_EXPORT_TEST_FILES: usize = 10;

/// The number of covering test files that an item shows. The JSON task has
/// the full list.
const MAX_COVERING_FILES: usize = 3;

const HEADER: &str = "Each item is a small change to the code that made no test fail. Write tests that pass on the current code and fail on the changed code. One test can cover several items. Skip an item when no input can detect the change; a verdict document (`--verdicts`) can mark it as equivalent.";

/// The plain-text batch: a short header, then one numbered item per task.
/// An agent can paste it into its context as it is.
pub fn render_text(output: &MutationTasksOutput) -> String {
    let mut text = String::new();
    if output.tasks.is_empty() {
        text.push_str("No open mutation tasks: no mutant survived and each mutant has coverage.\n");
        push_partial_note(&mut text, output);
        return text;
    }
    let _ = writeln!(text, "Mutation tasks: {}\n", counts_line(&output.summary));
    let _ = writeln!(text, "{HEADER}");
    push_partial_note(&mut text, output);
    for (index, task) in output.tasks.iter().enumerate() {
        let _ = writeln!(text, "\n{}. {}", index + 1, item_title(task, false));
        let body = item_body(task);
        for line in body.code.iter().chain(&body.notes) {
            let _ = writeln!(text, "   {line}");
        }
        if let Some(recheck) = &task.recheck {
            let _ = writeln!(text, "   recheck: {recheck}");
        }
    }
    text
}

/// The Markdown batch: the same items, with the source lines and the recheck
/// command in fenced blocks.
pub fn render_markdown(output: &MutationTasksOutput) -> String {
    let mut text = String::from("## Mutation tasks\n\n");
    if output.tasks.is_empty() {
        text.push_str("No open mutation tasks: no mutant survived and each mutant has coverage.\n");
        push_partial_note(&mut text, output);
        return text;
    }
    let _ = writeln!(text, "{}\n", counts_line(&output.summary));
    let _ = writeln!(text, "{HEADER}");
    push_partial_note(&mut text, output);
    for (index, task) in output.tasks.iter().enumerate() {
        let _ = writeln!(text, "\n{}. {}", index + 1, item_title(task, true));
        let body = item_body(task);
        if !body.code.is_empty() {
            push_fenced(&mut text, "text", &body.code);
        }
        if !body.notes.is_empty() {
            text.push('\n');
            for line in &body.notes {
                let _ = writeln!(text, "   {line}");
            }
        }
        if let Some(recheck) = &task.recheck {
            text.push_str("\n   recheck:\n");
            push_fenced(&mut text, "sh", std::slice::from_ref(recheck));
        }
    }
    text
}

/// Appends `lines` as a fenced code block of a Markdown item.
fn push_fenced(text: &mut String, language: &str, lines: &[String]) {
    let fence = fence_for(lines);
    let _ = writeln!(text, "\n   {fence}{language}");
    for line in lines {
        let _ = writeln!(text, "   {line}");
    }
    let _ = writeln!(text, "   {fence}");
}

fn counts_line(summary: &MutationTasksSummary) -> String {
    let mut parts = Vec::new();
    if summary.survived > 0 {
        parts.push(format!("{} survived", summary.survived));
    }
    if summary.no_coverage > 0 {
        parts.push(format!("{} without coverage", summary.no_coverage));
    }
    let mut line = format!("{} open ({})", summary.tasks, parts.join(", "));
    if summary.stale > 0 {
        let _ = write!(line, "; {} stale, without code", summary.stale);
    }
    line
}

fn push_partial_note(text: &mut String, output: &MutationTasksOutput) {
    if output.report_completion == Some(fallow_output::MutationCompletionStatus::Partial) {
        text.push_str(
            "\nThe report is partial, so this list can miss a mutant that did not run.\n",
        );
    }
    if output.retry_scope.is_some() && output.summary.survived > 0 {
        text.push_str(
            "\nRetry scope: covering. Each survivor ran again with its first-run tests only, so a test that reads a value that an earlier test cached can still detect it. Run fallow mutation --recheck --retry-scope file before you write a test.\n",
        );
    }
}

fn item_title(task: &MutationTask, markdown: bool) -> String {
    let location = format!("{}:{}", task.file, task.line);
    let mut title = if markdown {
        format!("`{location}`")
    } else {
        location
    };
    if let Some(function) = &task.function {
        if markdown {
            let _ = write!(title, ", function `{function}`");
        } else {
            let _ = write!(title, ", function {function}");
        }
    }
    let status = match task.status {
        MutantStatus::NoCoverage => "no test reaches it",
        _ => "survived",
    };
    let _ = write!(title, " ({status})");
    if markdown {
        let _ = write!(title, " `{}`", task.mutant_id);
    } else {
        let _ = write!(title, " [{}]", task.mutant_id);
    }
    title
}

/// The lines below the title of one item.
struct ItemBody {
    /// The current and the changed code. Empty for a stale task.
    code: Vec<String>,
    /// The stale note and the test files.
    notes: Vec<String>,
}

fn item_body(task: &MutationTask) -> ItemBody {
    let mut body = ItemBody {
        code: Vec::new(),
        notes: Vec::new(),
    };
    match (&task.original_lines, &task.mutated_lines) {
        (Some(original), Some(mutated)) => {
            let (original, mutated) = dedent_pair(original, mutated);
            push_labeled(&mut body.code, "current: ", &original);
            push_labeled(&mut body.code, "changed: ", &mutated);
        }
        _ => body.notes.push(stale_note(task)),
    }
    if let Some(authored) = &task.authored {
        let mode = match authored.mode {
            Some(fallow_output::AuthoredMutantMode::Overlay) => " (whole file)",
            None => "",
        };
        body.notes.push(format!(
            "authored `{}` by {}{mode}: {}",
            printable(&authored.id),
            printable(&authored.author),
            printable(&authored.intent)
        ));
    }
    if task.status == MutantStatus::Survived
        && let Some(note) = task
            .test_reach
            .as_ref()
            .and_then(|reach| export_test_files_note(reach, MAX_EXPORT_TEST_FILES))
    {
        body.notes.push(note);
    }
    if !task.covering_tests.is_empty() {
        body.notes.push(covering_tests_note(&task.covering_tests));
    }
    if let Some(hint) = task.equivalence_hint {
        body.notes.push(equivalence_hint_text(hint).to_owned());
    }
    if let Some(witness) = &task.witness {
        body.notes.push(witness_note(witness));
    }
    body
}

/// The first covering test files with their test counts, and the number of
/// the other files.
fn covering_tests_note(files: &[MutationTaskCoveringFile]) -> String {
    let mut parts: Vec<String> = files
        .iter()
        .take(MAX_COVERING_FILES)
        .map(|entry| {
            let noun = if entry.tests == 1 { "test" } else { "tests" };
            format!("{} ({} {noun})", entry.file, entry.tests)
        })
        .collect();
    let more = files.len().saturating_sub(MAX_COVERING_FILES);
    if more > 0 {
        let noun = if more == 1 { "file" } else { "files" };
        parts.push(format!("and {more} more {noun}"));
    }
    format!("tests: {}", parts.join(", "))
}

/// The note of a witness. With the cached values, the note gives the
/// input and the result of each side; the markdown output has no values.
fn witness_note(witness: &MutationTaskWitness) -> String {
    let command = &witness.replay_command;
    match (
        witness.verdict,
        &witness.args,
        &witness.original,
        &witness.mutant,
    ) {
        (
            fallow_output::MutationReplayVerdict::Witness,
            Some(args),
            Some(original),
            Some(mutant),
        ) => {
            let args: Vec<String> = args.iter().map(ToString::to_string).collect();
            format!(
                "witness: input [{}] gives {} on the current code and {} on the changed code ({command})",
                args.join(", "),
                original.text,
                mutant.text
            )
        }
        (fallow_output::MutationReplayVerdict::Witness, ..) => {
            format!("witness: a recorded input shows a difference ({command})")
        }
        _ => format!(
            "replay: {} ({command})",
            witness.reason.as_deref().unwrap_or("no witness")
        ),
    }
}

/// The note of a task without code.
fn stale_note(task: &MutationTask) -> String {
    use fallow_output::MutationStaleReason;
    match task.stale_reason {
        Some(MutationStaleReason::IdEpochMismatch) => {
            "The report uses a different mutant ID epoch. Run `fallow mutation` again to see the code.".to_owned()
        }
        Some(MutationStaleReason::PatchMissing) => {
            "patch: the report holds no text of an authored edit, so the code is not shown. Pass the authored mutants document of the run with `--mutants <file>`.".to_owned()
        }
        Some(MutationStaleReason::PatchChanged) => {
            "patch: the entry of the authored mutants document is not the patch of the report, so the code is not shown. Pass the document of the run, or run `fallow mutation --mutants <file>` again.".to_owned()
        }
        _ => format!(
            "stale: {} changed after the run, so the code is not shown. Run `fallow mutation` again.",
            task.file
        ),
    }
}

fn push_labeled(lines: &mut Vec<String>, label: &str, text: &str) {
    for (index, line) in text.lines().enumerate() {
        if index == 0 {
            lines.push(format!("{label}{line}"));
        } else {
            lines.push(format!("{}{line}", " ".repeat(label.len())));
        }
    }
}

/// Removes the indentation that each line of both texts shares.
fn dedent_pair(original: &str, mutated: &str) -> (String, String) {
    let indent = original
        .lines()
        .chain(mutated.lines())
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.len() - line.trim_start().len())
        .min()
        .unwrap_or(0);
    let dedent = |text: &str| {
        text.lines()
            .map(|line| line.get(indent..).unwrap_or_else(|| line.trim_start()))
            .collect::<Vec<_>>()
            .join("\n")
    };
    (dedent(original), dedent(mutated))
}

/// A code fence longer than each backtick run in `lines`.
fn fence_for(lines: &[String]) -> String {
    let longest = lines
        .iter()
        .flat_map(|line| line.split(|ch| ch != '`'))
        .map(str::len)
        .max()
        .unwrap_or(0);
    "`".repeat(longest.max(2) + 1)
}

#[cfg(test)]
#[path = "mutation_tasks_tests.rs"]
mod tests;
