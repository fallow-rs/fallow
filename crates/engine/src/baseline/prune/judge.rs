//! The findings that judge a saved dead-code baseline.

use fallow_types::results::AnalysisResults;
use fallow_types::semantic::{SemanticAnalysisIdentity, SemanticAnalysisMode};

use super::super::BaselineData;

/// The findings of a whole-project dead-code run for a prune.
pub struct DeadCodePruneRun<'a> {
    /// The findings of the run.
    pub results: &'a AnalysisResults,
    /// The analysis identity of the run.
    pub identity: &'a SemanticAnalysisIdentity,
    /// The findings of the same run before the type-aware pass. `None` when
    /// type-aware analysis was off.
    pub syntactic_results: Option<&'a AnalysisResults>,
}

/// The findings and the identity that judge one saved dead-code file.
#[derive(Debug)]
pub struct DeadCodePruneJudge<'a> {
    /// The findings to compare the entries of the file with.
    pub results: &'a AnalysisResults,
    /// The identity that the file must have.
    pub identity: SemanticAnalysisIdentity,
}

/// The analysis identity that a dead-code baseline file records. `None` when
/// the content is not a dead-code baseline.
#[must_use]
pub fn saved_dead_code_identity(content: &str) -> Option<SemanticAnalysisIdentity> {
    serde_json::from_str::<BaselineData>(content)
        .ok()
        .map(|baseline| baseline.analysis_identity().clone())
}

/// Pick the findings that judge one saved dead-code file.
///
/// A file in the mode of the run uses the findings of the run. Two other files
/// need no second analysis:
///
/// - A syntactic file uses the findings from before the type-aware pass. A run
///   with type-aware analysis off gives the same findings.
/// - A type-aware file with fewer capabilities uses the findings of the run.
///   The save asked for fewer capabilities because an issue-type filter or a
///   rule removed the categories that those capabilities change. The file
///   therefore has no entries in those categories.
///
/// Each other file gets the run, and the prune refuses it for its identity.
#[must_use]
pub fn dead_code_prune_judge<'a>(
    content: &str,
    run: &DeadCodePruneRun<'a>,
) -> DeadCodePruneJudge<'a> {
    let own = DeadCodePruneJudge {
        results: run.results,
        identity: run.identity.clone(),
    };
    let Some(saved) = saved_dead_code_identity(content) else {
        return own;
    };
    if saved.incompatible_fields(run.identity).is_empty() {
        return own;
    }
    match (saved.mode, run.identity.mode, run.syntactic_results) {
        (SemanticAnalysisMode::Syntactic, SemanticAnalysisMode::TypeAware, Some(syntactic)) => {
            DeadCodePruneJudge {
                results: syntactic,
                identity: SemanticAnalysisIdentity::syntactic(),
            }
        }
        (SemanticAnalysisMode::TypeAware, SemanticAnalysisMode::TypeAware, _)
            if saved
                .capabilities
                .iter()
                .all(|capability| run.identity.capabilities.contains(capability)) =>
        {
            DeadCodePruneJudge {
                results: run.results,
                identity: SemanticAnalysisIdentity {
                    capabilities: saved.capabilities,
                    ..run.identity.clone()
                },
            }
        }
        _ => own,
    }
}
