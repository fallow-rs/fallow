//! Credit for exported type-only namespaces merged with a same-name value
//! export (`creditMergedNamespaces`).
//!
//! When `creditMergedNamespaces` is `true`, an exported type-only namespace
//! (`export declare namespace X`) counts as used whenever a same-name value
//! export (`X`) in the same file is used. When `X` is unused as a value and as
//! a type, both halves remain reportable. Namespaces without a same-name
//! exported value and non-namespace type exports (`export type X`,
//! `export interface X`) are unaffected.

use rustc_hash::{FxHashMap, FxHashSet};

use fallow_config::ResolvedConfig;
use fallow_types::extract::{ExportName, ModuleInfo, SemanticFact};

use crate::discover::FileId;
use crate::graph::{ExportSymbol, ModuleNode};

use super::{ReferenceView, UnusedExportModuleContext, export_has_reachable_reference};

/// Start byte offsets of exported type-only namespace declarations, keyed by
/// declaring `FileId`.
pub(super) struct MergedNamespaceExports(FxHashMap<FileId, FxHashSet<u32>>);

impl MergedNamespaceExports {
    /// Collect type-only namespace export offsets when `creditMergedNamespaces`
    /// is enabled; returns `None` when disabled so the default path does no
    /// extra work.
    pub(super) fn collect(config: &ResolvedConfig, modules: &[ModuleInfo]) -> Option<Self> {
        if !config.credit_merged_namespaces() {
            return None;
        }
        let mut by_file: FxHashMap<FileId, FxHashSet<u32>> = FxHashMap::default();
        for module in modules {
            for fact in module.semantic_facts.iter() {
                if let SemanticFact::TypeOnlyNamespaceExport(span_start) = *fact {
                    by_file
                        .entry(module.file_id)
                        .or_default()
                        .insert(span_start);
                }
            }
        }
        Some(Self(by_file))
    }

    /// True when `export` is a type-only namespace declaration merged with a
    /// same-name value export in `module` that is used under `references`.
    pub(super) fn credits(
        &self,
        module: &ModuleNode,
        export: &ExportSymbol,
        export_str: &str,
        ctx: &UnusedExportModuleContext<'_>,
        references: ReferenceView<'_>,
    ) -> bool {
        if !export.is_type_only || !matches!(export.name, ExportName::Named(_)) {
            return false;
        }
        let Some(spans) = self.0.get(&module.file_id) else {
            return false;
        };
        if !spans.contains(&export.span.start) {
            return false;
        }
        module.exports.iter().any(|candidate| {
            !candidate.is_type_only
                && candidate.name == export.name
                && value_export_is_used(module, candidate, export_str, ctx, references)
        })
    }
}

fn value_export_is_used(
    module: &ModuleNode,
    value_export: &ExportSymbol,
    export_str: &str,
    ctx: &UnusedExportModuleContext<'_>,
    references: ReferenceView<'_>,
) -> bool {
    value_export.visibility.suppresses_unused()
        || (module.is_reachable() && value_export.is_side_effect_used)
        || ctx
            .declaration_sibling_credit
            .get(&module.file_id)
            .is_some_and(|names| names.contains(export_str))
        || ctx
            .contract_credits
            .is_some_and(|credits| credits.is_export_credited(module.file_id, export_str))
        || ctx.entry_star_credit.credits(module.file_id, export_str)
        || super::export_has_kept_entry_credit(ctx, module, value_export, export_str, references)
        || export_has_reachable_reference(ctx.graph, module, value_export, references)
}
