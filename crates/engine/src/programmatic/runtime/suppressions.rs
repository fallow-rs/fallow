//! Scope semantic checks to the suppression inventory.

use crate::programmatic::{AnalysisSession, SessionDeadCode, run_dead_code};
use crate::workspace_scope::WorkspaceScope;
use fallow_config::{ResolvedConfig, Severity};
pub use fallow_output::SuppressionInventoryOutput;
use fallow_output::{
    RequestOutcomes, SuppressionInventoryOutputInput, build_suppression_inventory_output,
};
use fallow_types::results::{ActiveSuppression, AnalysisResults};
use rustc_hash::FxHashSet;
use std::path::{Path, PathBuf};

/// Filters on the active markers. An empty set selects no files.
#[derive(Default)]
pub struct SuppressionScope {
    /// Absolute paths in the requested change set.
    pub changed: Option<FxHashSet<PathBuf>>,
    /// Workspaces selected by name or by changes.
    pub workspaces: Option<WorkspaceScope>,
    /// Absolute file paths selected by the caller.
    pub files: Option<FxHashSet<PathBuf>>,
}

impl SuppressionScope {
    fn contains(&self, path: &Path) -> bool {
        self.changed
            .as_ref()
            .is_none_or(|paths| paths.contains(path))
            && self
                .workspaces
                .as_ref()
                .is_none_or(|scope| scope.contains(path))
            && self.files.as_ref().is_none_or(|paths| paths.contains(path))
    }
}

/// Project session and scope for a read-only inventory.
pub struct SuppressionsOptions<'a> {
    /// Session with the effective type-aware settings of the host.
    pub session: &'a AnalysisSession,
    /// Intersection of the requested filters.
    pub scope: SuppressionScope,
    /// Outcome of the change request, including an unresolved reference.
    pub request_outcomes: Option<RequestOutcomes>,
}

/// Failures of the inventory or the host's semantic companion.
#[derive(Debug)]
pub enum SuppressionsError<E> {
    /// Analysis of the project failed.
    Analysis(crate::EngineError),
    /// The host could not refine the selected markers.
    Refinement(E),
    /// The project requires complete verification of these kinds.
    Incomplete(Vec<String>),
}

impl<E: std::fmt::Display> std::fmt::Display for SuppressionsError<E> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Analysis(error) => write!(formatter, "Analysis error: {error}"),
            Self::Refinement(error) => error.fmt(formatter),
            Self::Incomplete(kinds) => write!(
                formatter,
                "Type-aware completeness failed: Fallow could not verify type-aware staleness for: {}. Pass --type-aware-require best-effort to report unchecked kinds instead.",
                kinds.join(", ")
            ),
        }
    }
}

impl From<SuppressionsError<fallow_output::ProgrammaticError>>
    for fallow_output::ProgrammaticError
{
    fn from(error: SuppressionsError<Self>) -> Self {
        let code = match error {
            SuppressionsError::Analysis(_) => "FALLOW_SUPPRESSIONS_FAILED",
            SuppressionsError::Incomplete(_) => "FALLOW_TYPE_AWARE_INCOMPLETE",
            SuppressionsError::Refinement(error) => return error,
        };
        Self::new(error.to_string(), 2)
            .with_code(code)
            .with_context("suppressions")
    }
}

impl<E: std::error::Error + 'static> std::error::Error for SuppressionsError<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Analysis(error) => Some(error),
            Self::Refinement(error) => Some(error),
            Self::Incomplete(_) => None,
        }
    }
}

/// Collect markers and check staleness only for the selected files.
/// The host callback receives only the candidates that need semantic checks.
///
/// # Errors
///
/// Returns an analysis or refinement failure, or the unchecked kinds when
/// the project requires complete verification.
pub fn run_suppressions<E>(
    options: SuppressionsOptions<'_>,
    refine: impl FnOnce(&mut AnalysisResults) -> Result<(), E>,
) -> Result<SuppressionInventoryOutput, SuppressionsError<E>> {
    let session = options.session;
    let config = session.config();
    let mut results = run_dead_code(SessionDeadCode::findings(session))
        .map_err(SuppressionsError::Analysis)?
        .results;
    let mut active = std::mem::take(&mut results.active_suppressions);
    active.retain(|marker| options.scope.contains(&marker.path));
    let mut stale_unchecked_kinds = Vec::new();
    if config.type_aware.enabled && !results.suppressed_semantic_groups.is_empty() {
        scope_suppressed_candidates(config, &mut results, &active);
        if !results.suppressed_semantic_groups.is_empty() {
            refine(&mut results).map_err(SuppressionsError::Refinement)?;
            stale_unchecked_kinds = unchecked_kinds(&results);
            if config.type_aware.require == fallow_config::TypeAwareRequire::Complete
                && !stale_unchecked_kinds.is_empty()
            {
                return Err(SuppressionsError::Incomplete(stale_unchecked_kinds));
            }
        }
    }
    // The stale join uses the scoped active markers as keys.
    Ok(build_suppression_inventory_output(
        SuppressionInventoryOutputInput {
            active: &active,
            stale: &results.stale_suppressions,
            root: session.root(),
            request_outcomes: options.request_outcomes,
            stale_unchecked_kinds,
        },
    ))
}

/// Retain the suppressed candidates that need a semantic check.
fn scope_suppressed_candidates(
    config: &ResolvedConfig,
    results: &mut AnalysisResults,
    active: &[ActiveSuppression],
) {
    let scoped_markers: rustc_hash::FxHashSet<(&Path, u32)> = active
        .iter()
        .filter(|s| s.kind_known && s.range_problem.is_none())
        .map(|s| (s.path.as_path(), s.comment_line))
        .collect();
    results.suppressed_semantic_groups.retain(|group| {
        scoped_markers.contains(&(group.stale_entry.path.as_path(), group.stale_entry.line))
            && config
                .resolve_rules_for_path(&group.stale_entry.path)
                .stale_suppressions
                != Severity::Off
    });
    if results.suppressed_semantic_groups.is_empty() {
        return;
    }
    // `fallow project suppressions` reports only the suppression inventory, so drop
    // unsuppressed candidates before refinement to dedicate the full query
    // budget to scoped suppressed markers.
    results.unused_class_members.clear();
    results.unused_exports.clear();
    results.unused_types.clear();
    results.test_only_exports.clear();
}

/// List the kinds of suppressed candidates that the semantic check did not verify.
#[must_use]
fn unchecked_kinds(results: &AnalysisResults) -> Vec<String> {
    let mut unchecked: Vec<String> = results
        .suppressed_semantic_groups
        .iter()
        .flat_map(|group| {
            group
                .candidates
                .iter()
                .map(|c| c.finding_kind_kebab().to_owned())
        })
        .collect();
    unchecked.sort_unstable();
    unchecked.dedup();
    unchecked
}
