//! The SARIF run of the survived mutants, for `fallow report
//! --mutation-report` and for `fallow mutation --format sarif`.
//!
//! Both commands start from the JSON report, so the linked runner and the
//! signed extension give the same document.

use std::path::Path;

use fallow_output::{ProgrammaticError, SarifDocument, mutation_sarif_document};
use serde_json::Value;

use super::mutation_evidence::MutationEvidence;
use super::sarif::sarif_rule;
use crate::exit_codes::INVALID_INPUT;

fn document<'a>(evidence: &'a MutationEvidence, root: &'a Path) -> Option<SarifDocument<'a>> {
    let input = evidence.sarif_input(root)?;
    Some(mutation_sarif_document(input, &sarif_rule))
}

/// Add the mutation run to the end of `sarif`. The analysis runs do not
/// change. Evidence without a readable report adds no run. The report of a
/// failed run adds no run either, because its list of survivors is not
/// reliable and code scanning closes each alert that a run does not list.
pub(super) fn append_mutation_run(
    sarif: &mut Value,
    evidence: Option<&MutationEvidence>,
    root: &Path,
) {
    let Some(evidence) = evidence else {
        return;
    };
    if let Some(reason) = evidence.failed_run() {
        eprintln!("warning: {reason}; the SARIF document has no mutation run");
        return;
    }
    let Some(document) = document(evidence, root) else {
        return;
    };
    let mut document = document.to_value();
    if let (Some(runs), Some(added)) = (
        sarif.get_mut("runs").and_then(Value::as_array_mut),
        document["runs"].as_array_mut(),
    ) {
        runs.append(added);
    }
}

/// The evidence for the SARIF document of a `fallow mutation` run. `report` is
/// the JSON report of the run, `root` is the root of the run and `exit_code`
/// is the exit code of the run.
///
/// Call this before the output file opens, so a failed run leaves an earlier
/// SARIF file unchanged.
///
/// # Errors
///
/// Returns an exit-2 error when the run failed, or when the document is not a
/// readable report of a run.
pub fn mutation_run_evidence(
    report: &Value,
    root: &Path,
    exit_code: u8,
) -> Result<MutationEvidence, ProgrammaticError> {
    let evidence = MutationEvidence::from_document(report, root)?;
    if exit_code >= INVALID_INPUT.get() {
        let reason = evidence
            .failed_run()
            .unwrap_or("the mutation run failed")
            .to_owned();
        return Err(
            ProgrammaticError::new(format!("{reason}; no SARIF is written"), exit_code)
                .with_help("run the command with `--format json` to read the full report"),
        );
    }
    Ok(evidence)
}

/// Print the SARIF document of `evidence`. `root` is the root of the run.
///
/// # Errors
///
/// Returns an exit-2 error when the evidence has no readable report, or when
/// the document cannot be written.
pub fn print_mutation_sarif(
    evidence: &MutationEvidence,
    root: &Path,
) -> Result<(), ProgrammaticError> {
    let failed = |reason: String| {
        ProgrammaticError::new(
            format!("failed to render the mutation report as SARIF: {reason}"),
            INVALID_INPUT.get(),
        )
    };
    let document = document(evidence, root)
        .ok_or_else(|| failed("the document has no readable run".to_owned()))?;
    super::write_pretty_report(&document).map_err(|error| failed(error.to_string()))
}
