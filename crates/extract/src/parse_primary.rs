//! The primary walk of a parsed program and its semantic pass.

use super::*;
use crate::visitor::VisitorFlags;

/// Build the primary extractor: run the AST walk (JSX-gated), fold in Glimmer
/// template usage, and compute import-binding semantic usage.
pub(super) fn build_primary_extractor(
    program: &Program<'_>,
    path: &Path,
    source: &str,
    source_type: SourceType,
    gates: crate::module_parse::ExtractionGates,
) -> (ModuleInfoExtractor, SemanticUsage) {
    let semantic = build_semantic(program);
    let source_reads = gates
        .security
        .then(|| crate::visitor::source_reads(program, semantic.scoping()));
    let mut cjs_shadowed_root_spans = rustc_hash::FxHashSet::default();
    loop {
        let mut extractor = ModuleInfoExtractor::new();
        extractor.set_route_load_harvest_mode(route_load_harvest_mode_for_path(path));
        // Gate the React/JSX structural walk on a JSX-capable parse so it is a
        // no-op on non-JSX files (perf: the `audit` hot path on non-React repos
        // must not regress).
        extractor.flags = extractor
            .flags
            .with_value(VisitorFlags::JSX_CAPABLE, source_type.is_jsx());
        extractor.flags = extractor
            .flags
            .with_value(VisitorFlags::SKIP_SECURITY, !gates.security);
        extractor.cjs_shadowed_root_spans = std::mem::take(&mut cjs_shadowed_root_spans);
        if let Some(reads) = &source_reads {
            extractor.set_source_reads(reads.clone());
        }
        extractor.visit_program(program);
        extractor.resolve_pending_local_export_specifiers();

        let template_used_imports =
            collect_glimmer_template_into_extractor(&mut extractor, path, source);
        let mut semantic_usage = semantic_attachment::semantic_usage_for_extractor(
            &semantic,
            &mut extractor,
            &template_used_imports,
            gates,
        );
        // A local `exports` or `module` binding shadows the CommonJS object.
        // The walk cannot resolve scopes, so walk again without those
        // references. Only a file with such a binding pays for it.
        if !semantic_usage.cjs_shadowed_root_spans.is_empty() {
            cjs_shadowed_root_spans = std::mem::take(&mut semantic_usage.cjs_shadowed_root_spans);
            continue;
        }
        extractor.resolve_vitest_mock_operations(&semantic_usage.mock_api_reference_spans);
        return (extractor, semantic_usage);
    }
}
