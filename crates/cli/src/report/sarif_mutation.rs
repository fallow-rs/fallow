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
/// Returns an exit-2 error when the run failed, when its list of survivors is
/// not reliable, or when the document is not a readable report of a run. A run
/// that exits 0 or 1 can have an unreliable list, and a caller that uploads the
/// SARIF file must not see a success without one.
pub fn mutation_run_evidence(
    report: &Value,
    root: &Path,
    exit_code: u8,
) -> Result<MutationEvidence, ProgrammaticError> {
    let evidence = MutationEvidence::from_document(report, root)?;
    let failed_exit = exit_code >= INVALID_INPUT.get();
    if failed_exit || evidence.failed_run().is_some() {
        let reason = evidence
            .failed_run()
            .unwrap_or("the mutation run failed")
            .to_owned();
        let exit_code = exit_code.max(INVALID_INPUT.get());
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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// A run without a minimum exits 0 also when its tests became unreliable.
    /// The command must exit 2 then, because it writes no SARIF.
    #[test]
    fn an_unreliable_run_with_exit_code_0_gives_an_exit_2_error() {
        let run = |code: &str| {
            let report = json!({
                "kind": "mutation", "schema_version": "2",
                "completion": { "status": "partial", "reasons": ["baseline-failure"] },
                "scope": { "kind": "all" },
                "summary": { "counts": {
                    "total": 0, "killed": 0, "timeout": 0, "survived": 0, "no_coverage": 0,
                    "runtime_error": 0, "flaky": 0, "pruned": 0, "pending": 0, "equivalent": 0,
                    "compile_error": 0
                }, "score": null },
                "errors": [{ "code": code, "message": "a finding" }],
                "mutants": [], "files": []
            });
            mutation_run_evidence(&report, Path::new("."), 0)
        };
        let error = run("unreliable-baseline").expect_err("no SARIF");
        assert_eq!(error.exit_code, 2);
        assert!(
            error.message.ends_with("no SARIF is written"),
            "{}",
            error.message
        );
        assert!(run("skipped-tests").is_ok());
    }
}
