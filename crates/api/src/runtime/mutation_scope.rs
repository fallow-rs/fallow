//! The mutation scope of a run: the engine scope with its git base ref, and
//! the base text of each changed file for the `reverted-change` operator.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use fallow_engine::mutation::{DiffIndex, MutationPlanRequest, MutationScope};

use super::mutation::{ProgrammaticResult, mutation_error};
use crate::analysis_context::ProgrammaticAnalysisContext;
use crate::mutation::{MutationRunOptions, MutationRunScope};

/// The engine scope, and the base ref of a changed scope.
pub(super) fn engine_scope(
    options: &MutationRunOptions,
    resolved: &ProgrammaticAnalysisContext,
) -> ProgrammaticResult<(MutationScope, Option<String>)> {
    let root = resolved.root();
    match &options.scope {
        MutationRunScope::All => Ok((MutationScope::All, None)),
        MutationRunScope::Paths(paths) => Ok((MutationScope::Paths(paths.clone()), None)),
        MutationRunScope::Changed { base } => {
            if options.analysis.diff_file.is_some()
                && let Some(request) = &resolved.diff_request
                && request.status == fallow_output::RequestStatus::NotApplied
            {
                return Err(mutation_error(
                    "FALLOW_MUTATION_DIFF_NOT_APPLIED",
                    format!(
                        "cannot use {} for mutation scope ({}); regenerate the patch from the project or repository root",
                        request.requested,
                        request.reason.as_deref().unwrap_or("not-applied"),
                    ),
                )
                .with_context("analysis.diffFile"));
            }
            if let Some(diff) = &resolved.diff {
                return Ok((MutationScope::ChangedSinceBase(diff.clone()), None));
            }
            let resolved_base = crate::audit_run::resolve_audit_base(root, base.as_deref())
                .map_err(|error| {
                    let message = match error {
                        crate::audit_run::AuditBaseError::InvalidRef { value, reason, .. } => {
                            format!("invalid base ref `{value}`: {reason}")
                        }
                        crate::audit_run::AuditBaseError::NotDetected => {
                            "no base branch to compare against; pass a base ref or mutate all files"
                                .to_owned()
                        }
                    };
                    mutation_error("FALLOW_MUTATION_BASE_NOT_FOUND", message)
                        .with_context("mutation.base")
                })?;
            let text =
                fallow_engine::changed_files::try_get_mutation_diff(root, &resolved_base.git_ref)
                    .map_err(|error| {
                    mutation_error(
                        "FALLOW_CHANGED_FILES_FAILED",
                        format!(
                            "cannot diff against `{}`: {}",
                            resolved_base.git_ref,
                            error.describe()
                        ),
                    )
                })?;
            let label = format!("git diff {}", resolved_base.git_ref);
            let index = fallow_engine::diff_source::place_diff(
                DiffIndex::from_unified_diff(&text),
                root,
                &fallow_engine::diff_source::diff_base_candidates(root),
                &label,
            )
            .map_err(|stand_down| {
                let (_, message) = stand_down.into_parts();
                mutation_error("FALLOW_CHANGED_FILES_FAILED", message)
            })?;
            Ok((
                MutationScope::ChangedSinceBase(index),
                Some(resolved_base.git_ref),
            ))
        }
    }
}

/// The base text of each changed source file of a changed scope, when the
/// run selects `reverted-change`. The base is the merge base of the diff, so
/// a renamed file reads its old path. A scope from a diff file has no git
/// base and gives no base text.
pub(super) fn base_sources(
    root: &Path,
    request: &MutationPlanRequest,
    base_ref: Option<&str>,
) -> ProgrammaticResult<BTreeMap<String, Arc<str>>> {
    let selected = request.operators.as_ref().is_some_and(|operators| {
        operators.contains(&fallow_engine::mutation::Operator::RevertedChange)
    });
    let (true, MutationScope::ChangedSinceBase(diff), Some(base_ref)) =
        (selected, &request.scope, base_ref)
    else {
        return Ok(BTreeMap::new());
    };
    let mut pairs: Vec<(String, String)> = diff
        .changed_paths()
        .filter_map(|key| diff.root_relative_from_key(key))
        .filter(|rel| fallow_engine::mutation::SourceKind::from_path(rel).is_some())
        .map(|rel| {
            let base = diff
                .old_path_for_root_relative(&rel)
                .map_or_else(|| rel.to_string(), |old| old.into_owned());
            (rel.into_owned(), base)
        })
        .collect();
    pairs.sort();
    pairs.dedup();
    let base_paths: Vec<String> = pairs.iter().map(|(_, base)| base.clone()).collect();
    let texts =
        fallow_engine::changed_files::try_read_merge_base_files(root, base_ref, &base_paths)
            .map_err(|error| {
                mutation_error(
                    "FALLOW_CHANGED_FILES_FAILED",
                    format!(
                        "cannot read the base files of `{base_ref}`: {}",
                        error.describe()
                    ),
                )
            })?;
    Ok(pairs
        .into_iter()
        .filter_map(|(rel, base)| {
            let text = texts.get(&base)?;
            let text = text.strip_prefix('\u{feff}').unwrap_or(text);
            Some((rel, Arc::from(text)))
        })
        .collect())
}
