//! Component contracts of the template of a Vue or Svelte single-file component.

use super::*;

/// Collect the component contracts of the template and merge them into the
/// contracts of the script blocks.
pub(super) fn apply_component_contracts(
    kind: SfcKind,
    source: &str,
    props_return_binding: Option<&str>,
    vue_script_declared_names: &FxHashSet<String>,
    define_model: &crate::sfc_props::DefineModelHarvest,
    combined: &mut ModuleInfo,
) {
    let framework = match kind {
        SfcKind::Vue => fallow_types::extract::ComponentFramework::Vue,
        SfcKind::Svelte => fallow_types::extract::ComponentFramework::Svelte,
    };
    let masked = mask_non_markup_regions(source);
    let callers = crate::sfc_template::component_contracts::collect(
        &masked,
        &combined.imports,
        framework,
        0,
        combined
            .component_contracts
            .as_deref()
            .map_or(&[], |facts| facts.spread_bindings.as_slice()),
        combined
            .component_contracts
            .as_deref()
            .map_or(&[], |facts| facts.aliases.as_slice()),
    );
    crate::component_contracts::merge(&mut combined.component_contracts, callers, 0, None);
    if let Some(facts) = &mut combined.component_contracts
        && facts.vue_inherit_attrs_false
    {
        for invocation in &mut facts.invocations {
            invocation.fallthrough_root = false;
        }
    }
    if let Some(slots) = combined
        .component_contracts
        .as_mut()
        .and_then(|facts| facts.slots.as_mut())
    {
        slots.forwarded |= !slots.outlets.is_empty() && crate::sfc_slots::forwards_slots(source);
        slots.renders_in_place &= !crate::sfc_slots::reads_slot_content(source);
    }
    if let Some(facts) = &mut combined.component_contracts {
        credit_template_prop_declarations(
            kind,
            source,
            &masked,
            props_return_binding,
            vue_script_declared_names,
            &mut facts.declarations,
        );
    }
    if let (Some(facts), Some(sfc)) = (&mut combined.component_contracts, &combined.sfc_facts) {
        let incomplete_sfc =
            sfc.has_props_attrs_fallthrough || sfc.has_define_expose || define_model.has_dynamic;
        for declaration in &mut facts.declarations {
            if let Some(prop) = sfc
                .component_props
                .iter()
                .find(|prop| prop.name == declaration.name)
                && !(kind == SfcKind::Vue && vue_script_declared_names.contains(&declaration.name))
            {
                declaration.is_used |= prop.used_in_template;
            }
            declaration.incomplete |=
                incomplete_sfc || define_model.overlaps_prop(&declaration.name);
        }
    }

    crate::component_contracts::attach_sfc_default_export(combined);
}

fn credit_template_prop_declarations(
    kind: SfcKind,
    source: &str,
    masked: &str,
    props_return_binding: Option<&str>,
    vue_script_declared_names: &FxHashSet<String>,
    declarations: &mut [fallow_types::extract::ComponentPropDeclaration],
) {
    let mut credited: FxHashSet<String> = declarations
        .iter()
        .flat_map(|prop| [prop.local.clone(), prop.name.clone()])
        .collect();
    if kind == SfcKind::Vue {
        credited.insert("$props".to_string());
        if let Some(binding) = props_return_binding {
            credited.insert(binding.to_string());
        }
    }
    let usage = collect_template_usage_with_bound_targets(
        kind,
        source,
        &credited,
        &FxHashMap::default(),
        &FxHashMap::default(),
    );
    let vue_whole_props_use = kind == SfcKind::Vue
        && (PROPS_ATTRS_SPREAD_RE.is_match(masked)
            || usage.uses_whole("$props")
            || props_return_binding.is_some_and(|binding| usage.uses_whole(binding)));
    for declaration in declarations {
        let is_object_binding = kind == SfcKind::Vue
            && props_return_binding.is_some_and(|binding| binding == declaration.local);
        let bare_name_shadowed =
            kind == SfcKind::Vue && vue_script_declared_names.contains(&declaration.name);
        let local_shadowed =
            kind == SfcKind::Vue && vue_script_declared_names.contains(&declaration.local);
        let bare_used = if is_object_binding {
            !bare_name_shadowed
                && declaration.name != declaration.local
                && usage.used_bindings.contains(&declaration.name)
        } else {
            (!local_shadowed && usage.used_bindings.contains(&declaration.local))
                || (kind == SfcKind::Vue
                    && !bare_name_shadowed
                    && usage.used_bindings.contains(&declaration.name))
        };
        let member_used = usage.member_accesses.iter().any(|access| {
            access.member == declaration.name
                && (access.object == declaration.local
                    || (kind == SfcKind::Vue && access.object == "$props"))
        });
        declaration.is_used |= bare_used || member_used;
        declaration.incomplete |= vue_whole_props_use;
    }
}
