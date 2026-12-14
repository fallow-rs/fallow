//! Asset links of the markup and of the script-block templates of an SFC.
use super::*;

/// Turn static relative asset references in markup (`<img src="./logo.png">`)
/// into `SideEffect` imports so a genuinely-missing asset surfaces as
/// `unresolved-import` (existing assets resolve to `ExternalFile`, no finding).
///
/// Then compute `ModuleInfo::runtime_stylesheet_urls` from the
/// `` html`...` `` template links of all script blocks, against all imports
/// of the SFC. An import of the same URL in any block keeps the report.
pub(super) fn append_template_asset_imports(
    source: &str,
    html_template_assets: &[(String, crate::html::AssetRefKind)],
    combined: &mut ModuleInfo,
) {
    for (specifier, span) in collect_template_asset_refs(source) {
        combined.imports.push(ImportInfo {
            source: specifier,
            imported_name: ImportedName::SideEffect,
            local_name: String::new(),
            is_type_only: false,
            is_type_only_star: false,
            from_style: false,
            span,
            source_span: span,
            statement_span: oxc_span::Span::default(),
        });
    }
    let urls =
        crate::html::runtime_stylesheet_urls_of_links(html_template_assets, &combined.imports);
    combined.update_resolver_facts(|facts| facts.runtime_stylesheet_urls = urls);
}
