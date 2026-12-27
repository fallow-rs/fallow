//! Plan edits for the selected zero-based lines of the current document.
use super::{
    EditPlan, FileEdits, FixSelection, PlanRequest, SkipReason, SkippedFile, SourceEdit, exports,
    suggestion,
};
use fallow_types::output_dead_code::MutationEvidence;
use fallow_types::path_util::is_off_graph_consumer_path;
use std::ops::Range;
use std::path::Path;

/// The range is half-open. A cursor selects its entire line.
pub fn plan_at(request: &PlanRequest<'_>, path: &Path, range: Range<u32>) -> EditPlan {
    let mut plan = EditPlan::default();
    if range.is_empty() {
        return plan;
    }
    let results = request.scoped_results();
    let request = &PlanRequest {
        results: &results,
        ..*request
    };
    match request.selection {
        FixSelection::DeleteFile => {
            if range.contains(&0)
                && request
                    .results
                    .unused_files
                    .iter()
                    .any(|f| f.file.path == path && f.may_auto_apply_mutation())
            {
                plan.deletions.push(path.to_owned());
            }
            return plan;
        }
        FixSelection::Catalog(target) => {
            let (relative, line) = target.location();
            if !range.contains(&line) || request.root.join(relative) != path {
                return plan;
            }
        }
        _ => {}
    }
    let Ok(bytes) = request.reader.read(path) else {
        return plan;
    };
    let Ok(raw) = std::str::from_utf8(&bytes) else {
        return plan;
    };
    let (source, encoding) =
        match super::plan::checked_source(raw, request.captured_hashes.get(path)) {
            Ok(source) => source,
            Err(reason) => return skipped(path, reason),
        };
    let mut fixes = Vec::new();
    let mut edits = match request.selection {
        FixSelection::ExportKeywords | FixSelection::Project(_) => {
            if let Some(reason) = export_skip(request, path, &source) {
                return skipped(path, reason);
            }
            exports::document_edits(request, path, &source, range, &mut fixes)
        }
        FixSelection::Catalog(target) => {
            let policy = request.config.map_or(
                fallow_config::CatalogPrecedingCommentPolicy::Never,
                |config| config.fix.catalog.delete_preceding_comments,
            );
            let Some(edits) = catalog_edits(target, &source, encoding.line_ending, policy) else {
                return plan;
            };
            edits
        }
        FixSelection::Suggestion(rule) => suggestion::edit(rule, path, &source, range.start + 1)
            .into_iter()
            .collect(),
        FixSelection::DeleteFile => return plan,
    };
    if edits.is_empty() {
        return plan;
    }
    let after = apply_document_edits(raw, encoding, &mut edits);
    plan.files.push(FileEdits {
        path: path.to_owned(),
        before: bytes,
        after: after.into_bytes(),
        encoding,
        edits,
        fixes,
    });
    plan
}

fn apply_document_edits(
    raw: &str,
    encoding: super::EncodingMetadata,
    edits: &mut [SourceEdit],
) -> String {
    let bom = usize::from(encoding.had_bom) * 3;
    for edit in edits.iter_mut() {
        edit.start += bom;
        edit.end += bom;
    }
    let mut after = raw.to_owned();
    let mut ordered: Vec<_> = edits.iter().collect();
    ordered.sort_by_key(|edit| edit.start);
    for edit in ordered.into_iter().rev() {
        after.replace_range(edit.start..edit.end, &edit.replacement);
    }
    after
}

fn skipped(path: &Path, reason: SkipReason) -> EditPlan {
    EditPlan {
        skipped: vec![SkippedFile {
            path: path.to_owned(),
            reason,
            caveats: Vec::new(),
        }],
        ..EditPlan::default()
    }
}

fn export_skip(request: &PlanRequest<'_>, path: &Path, source: &str) -> Option<SkipReason> {
    let relative = path.strip_prefix(request.root).unwrap_or(path);
    if crate::source::is_generated_file(relative, source) {
        return Some(SkipReason::GeneratedSource);
    }
    if is_off_graph_consumer_path(relative) {
        return Some(SkipReason::LowConfidenceOffGraph);
    }
    if request
        .results
        .unresolved_imports
        .iter()
        .any(|f| f.import.path == path)
    {
        return Some(SkipReason::LowConfidenceUnresolvedImports);
    }
    if request
        .results
        .unused_exports
        .iter()
        .any(|f| f.export.path == path && !f.may_auto_apply_mutation())
    {
        return Some(SkipReason::LowConfidenceIncompleteAnalysis);
    }
    None
}

fn catalog_edits(
    target: super::catalog::CatalogTarget<'_>,
    source: &str,
    line_ending: &str,
    policy: fallow_config::CatalogPrecedingCommentPolicy,
) -> Option<Vec<SourceEdit>> {
    let plan = super::catalog::CatalogPlan::new(source, [target], policy);
    if plan.decisions().next()?.ok()?.key_line != target.location().1 as usize {
        return None;
    }
    let mut edits = Vec::new();
    for edit in &plan.edits()?.edits {
        let first = edit.lines.start;
        let last = if edit.replacement.is_some() {
            first
        } else {
            edit.lines.end.checked_sub(1)?
        };
        edits.push(super::line_edit(
            source,
            line_ending,
            first,
            last,
            edit.replacement.as_ref().map(std::slice::from_ref),
        ));
    }
    edits.sort_by_key(|edit| !edit.replacement.is_empty());
    Some(edits)
}
