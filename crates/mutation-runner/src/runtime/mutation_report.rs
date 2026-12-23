//! Read a mutation report without starting a test runner or replaying inputs.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use fallow_engine::shell_quote::shell_quote;
use fallow_output::{MutationInspectOutput, MutationTask, MutationTasksOutput};

use crate::mutation::{last_mutation_report_path, mutation_witness_store};
use crate::mutation_authored_saved::{AuthoredDocument, SavedAuthored, authored_document};
use crate::mutation_inspect::{SavedReport, inspect, read_saved_report};
use crate::mutation_tasks::tasks;
use crate::{AnalysisOptions, ProgrammaticError};

/// Inputs shared by inspection and task listing. The host resolves explicit
/// document paths against its working directory or the requested project.
#[derive(Debug, Clone, Default)]
pub struct MutationReportOptions {
    /// Project root and config for the report and witness cache.
    pub analysis: AnalysisOptions,
    /// Explicit report or plan. Omit to use the last saved run.
    pub report: Option<PathBuf>,
    /// Original patch document for authored mutants.
    pub authored_mutants: Option<PathBuf>,
    /// Search up to the worktree root when the host inferred the root.
    pub search_ancestors: bool,
}

/// Choose whether to include recorded inputs and results in fresh tasks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WitnessValues {
    /// Keep only the reference from the report. Use for published output.
    Omit,
    /// Look up the values in the local cache.
    Include,
}

impl MutationReportOptions {
    /// Find the report path and the root for source paths in that report.
    ///
    /// # Errors
    ///
    /// Return a config error or a missing report error if cache lookup fails.
    pub fn resolve(&self) -> Result<(PathBuf, PathBuf), ProgrammaticError> {
        let root = self
            .analysis
            .root
            .as_deref()
            .unwrap_or_else(|| Path::new("."));
        if let Some(report) = &self.report {
            return Ok((report.clone(), root.to_path_buf()));
        }
        let path = last_mutation_report_path(&self.analysis)?;
        if path.is_file() {
            return Ok((path, root.to_path_buf()));
        }
        if self.search_ancestors && self.analysis.config_path.is_none() {
            for ancestor in project_ancestors(root) {
                let analysis = AnalysisOptions {
                    root: Some(ancestor.clone()),
                    ..self.analysis.clone()
                };
                if let Ok(path) = last_mutation_report_path(&analysis)
                    && path.is_file()
                {
                    return Ok((path, ancestor));
                }
            }
        }
        Err(ProgrammaticError::new(
            "no saved mutation report: no run of `fallow mutation` saved one for this project",
            2,
        )
        .with_code("FALLOW_MUTATION_NO_REPORT")
        .with_context("mutation.report")
        .with_help(
            "pass the --root and --config of the run, or pass --report <file> with a saved mutation report or `--plan --format json` document",
        ))
    }

    /// Read and validate the saved report and return its source root.
    ///
    /// # Errors
    ///
    /// Reject a missing, invalid or oversized report.
    pub fn load(&self) -> Result<(SavedReport, PathBuf), ProgrammaticError> {
        let (path, root) = self.resolve()?;
        Ok((read_saved_report(&root, &path)?, root))
    }
}

/// Inspect one saved mutant against the current source, without replay.
///
/// # Errors
///
/// Reject invalid documents, unknown IDs and paths outside the project.
pub fn inspect_mutation(
    options: &MutationReportOptions,
    mutant_id: &str,
) -> Result<MutationInspectOutput, ProgrammaticError> {
    let (saved, root) = options.load()?;
    let document = authored_document(options.authored_mutants.as_deref())?;
    inspect(&saved, mutant_id, &root, &document)
}

/// List the open tasks of a saved run without executing project code.
///
/// # Errors
///
/// Reject invalid documents, plans and paths outside the project.
pub fn list_mutation_tasks(
    options: &MutationReportOptions,
    values: WitnessValues,
) -> Result<MutationTasksOutput, ProgrammaticError> {
    let (saved, root) = options.load()?;
    let document = authored_document(options.authored_mutants.as_deref())?;
    let store = match values {
        WitnessValues::Omit => None,
        WitnessValues::Include => mutation_witness_store(&AnalysisOptions {
            root: Some(root.clone()),
            ..options.analysis.clone()
        }),
    };
    let mut output = tasks(&saved, &root, &document, &|mutant_id, input_id| {
        store.as_ref()?.values(mutant_id, input_id)
    })?;
    for task in &mut output.tasks {
        if !names_another_source(&saved, &document, task) {
            task.recheck = recheck_command(options, &root, task);
        }
    }
    Ok(output)
}

/// True when the document entry of an authored `task` has a `source_sha256`
/// that is not the digest of the report. A recheck refuses such an entry.
fn names_another_source(
    saved: &SavedReport,
    document: &AuthoredDocument,
    task: &MutationTask,
) -> bool {
    let Some(id) = task.authored.as_ref().map(|authored| &authored.id) else {
        return false;
    };
    let Some(digest) = document
        .get(id)
        .and_then(|spec| spec.source_sha256.as_deref())
    else {
        return false;
    };
    saved
        .authored
        .iter()
        .flat_map(SavedAuthored::entries)
        .any(|entry| &entry.id == id && entry.source_sha256.as_deref() != Some(digest))
}

/// The command that runs the mutant of `task` again from the project root,
/// with the inputs that gave the task. `None` for a stale task, because a
/// recheck refuses a changed file or patch, and for a path that a shell can
/// change (see [`has_one_reading`]).
fn recheck_command(
    options: &MutationReportOptions,
    root: &Path,
    task: &MutationTask,
) -> Option<String> {
    if task.stale_reason.is_some() {
        return None;
    }
    let mut command = format!(
        "fallow mutation --recheck --mutant {}",
        shell_quote(&task.mutant_id)
    );
    let authored = task
        .authored
        .as_ref()
        .and(options.authored_mutants.as_deref());
    for (flag, path) in [
        ("--report", options.report.as_deref()),
        ("--config", options.analysis.config_path.as_deref()),
        ("--mutants", authored),
    ] {
        if let Some(path) = path {
            let path = path_from_root(root, path)?;
            let path = path
                .to_str()
                .filter(|path| has_one_reading(path, cfg!(windows)))?;
            let _ = write!(command, " {flag} {}", shell_quote(path));
        }
    }
    Some(command)
}

/// True when a quoted `path` in a printed command names only that path. A
/// control character can split the printed line or change the terminal. On
/// `windows` the shell is not known: `cmd` and PowerShell have no common
/// quoting for the listed characters.
fn has_one_reading(path: &str, windows: bool) -> bool {
    let expands_on_windows = windows && path.contains(['$', '`', '%', '!', '"']);
    !path.contains(char::is_control) && !expands_on_windows
}

/// `path` as a command in `root` names it: relative to `root` when `root`
/// contains it, else absolute. A relative path that starts with `-` gets a
/// leading `./`, because the CLI reads it as a flag.
fn path_from_root(root: &Path, path: &Path) -> Option<PathBuf> {
    let path = std::path::absolute(path).ok()?;
    let root = std::path::absolute(root).ok()?;
    let Ok(relative) = path.strip_prefix(&root) else {
        return Some(path);
    };
    if relative.as_os_str().as_encoded_bytes().starts_with(b"-") {
        return Some(Path::new(".").join(relative));
    }
    Some(relative.to_path_buf())
}

/// The parent directories of `root`, nearest first, up to and including the
/// first one with a `.git` entry. A `root` outside a git worktree has none,
/// so the search never leaves the project.
fn project_ancestors(root: &Path) -> Vec<PathBuf> {
    let root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    if root.join(".git").exists() {
        return Vec::new();
    }
    let mut ancestors = Vec::new();
    for ancestor in root.ancestors().skip(1) {
        ancestors.push(ancestor.to_path_buf());
        if ancestor.join(".git").exists() {
            return ancestors;
        }
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::has_one_reading;

    #[test]
    fn a_path_that_a_shell_can_change_has_no_command() {
        for path in ["a\nb.json", "a\r\nb.json", "\u{1b}[2J.json", "a\u{85}b"] {
            assert!(!has_one_reading(path, false), "{path:?}");
            assert!(!has_one_reading(path, true), "{path:?}");
        }
        for path in ["$5 & notes.json", "%TEMP%.json", "a`b.json", "a!b.json"] {
            assert!(has_one_reading(path, false), "{path}");
            assert!(!has_one_reading(path, true), "{path}");
        }
        for path in ["it's saved/the report.json", r"C:\Program Files\a&b.json"] {
            assert!(has_one_reading(path, true), "{path}");
        }
    }
}
