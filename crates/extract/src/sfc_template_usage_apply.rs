//! Merge the markup usage of an SFC template into the component module.
use super::*;

pub(super) struct TemplateUsageInput<'a> {
    pub(super) kind: SfcKind,
    pub(super) source: &'a str,
    pub(super) script_binding_context: crate::template_usage::ScriptBindingContext,
    pub(super) template_visible_imports: FxHashSet<String>,
    pub(super) template_visible_bound_targets: FxHashMap<String, String>,
    pub(super) template_visible_iterable_types: &'a FxHashMap<String, String>,
    pub(super) props_return_binding: Option<&'a str>,
    pub(super) credit_load_data: bool,
    pub(super) combined: &'a mut ModuleInfo,
    pub(super) html_template_assets: &'a mut Vec<(String, crate::html::AssetRefKind)>,
}

pub(super) fn apply_template_usage(input: TemplateUsageInput<'_>) {
    let TemplateUsageInput {
        kind,
        source,
        script_binding_context,
        template_visible_imports,
        template_visible_bound_targets,
        template_visible_iterable_types,
        props_return_binding,
        credit_load_data,
        combined,
        html_template_assets,
    } = input;
    if kind == SfcKind::Svelte {
        crate::sfc_store::remap_svelte_script_store_reads(
            combined,
            &template_visible_imports,
            &template_visible_bound_targets,
        );
    }
    let credited = build_template_credited_set(
        template_visible_imports,
        props_return_binding,
        credit_load_data,
        combined,
    );
    let file_id = combined.file_id;
    let seed = crate::template_usage::TemplateUsage::with_markup_sink(
        script_binding_context,
        std::mem::replace(combined, ModuleInfo::empty(file_id)),
    );
    let mut template_visible_bound_targets = template_visible_bound_targets;
    if credit_load_data {
        template_visible_bound_targets.remove("data");
    }
    let mut template_usage = compute_template_usage(
        kind,
        source,
        &credited,
        &template_visible_bound_targets,
        template_visible_iterable_types,
        seed,
    );
    let module = template_usage.take_markup_module();
    debug_assert!(
        module.is_some(),
        "the template scan gives back the component module of its markup sink"
    );
    if let Some(markup) = module {
        *combined = markup.module;
        html_template_assets.extend(markup.html_template_assets);
    }
    // A route component that passes the whole `data` prop in markup
    // (`{data}`, `data={data}`, `{...data}`, `fn(data)`) lets a child read any
    // load key, so the unused-load-data-key detector must abstain.
    combined.update_loader_facts(|facts| {
        facts.has_load_data_whole_use |= credit_load_data && template_usage.uses_whole("data");
    });
    apply_prop_template_credit(&template_usage, props_return_binding, combined);
    merge_template_usage_into_combined(template_usage, combined);
}
