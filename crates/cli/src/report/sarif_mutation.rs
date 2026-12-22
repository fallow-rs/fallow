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

fn document<'a>(evidence: &'a MutationEvidence, root: &'a Path) -> Option<SarifDocument<'a>> {
    let input = evidence.sarif_input(root)?;
    Some(mutation_sarif_document(input, &sarif_rule))
}

/// Add the mutation run to the end of `sarif`. The analysis runs do not
/// change. Evidence without a readable report adds no run.
pub(super) fn append_mutation_run(
    sarif: &mut Value,
    evidence: Option<&MutationEvidence>,
    root: &Path,
) {
    let Some(document) = evidence.and_then(|evidence| document(evidence, root)) else {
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

/// Print the SARIF document of the JSON report of a `fallow mutation` run.
/// `root` is the root of the run.
///
/// # Errors
///
/// Returns an exit-2 error when the report is not a readable report of a run,
/// or when the document cannot be written.
pub fn print_mutation_sarif(report: Value, root: &Path) -> Result<(), ProgrammaticError> {
    let failed = |reason: String| {
        ProgrammaticError::new(
            format!("failed to render the mutation report as SARIF: {reason}"),
            crate::exit_codes::INVALID_INPUT.get(),
        )
    };
    let evidence = MutationEvidence::from_document(report, root)?;
    let document = document(&evidence, root)
        .ok_or_else(|| failed("the document has no readable run".to_owned()))?;
    super::write_pretty_report(&document).map_err(|error| failed(error.to_string()))
}
