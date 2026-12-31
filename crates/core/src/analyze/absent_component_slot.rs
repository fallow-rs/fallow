//! Review of named Vue slots that no reachable caller fills.

use super::byte_offset_to_line_col;
use super::component_callers::{CallerInput, ContractIndex, ReviewedContract, inspect_callers};
use crate::results::{AbsentComponentSlot, AbsentComponentSlotFinding, ComponentSlotOutletSite};
use crate::suppress::Rule;
use fallow_types::extract::{ComponentFramework, ComponentSlotFacts};
use rustc_hash::FxHashSet;
use std::path::Path;

/// Packages that compile Markdown files to Vue components. Fallow does not
/// read those files, so each of them can fill a slot without a known caller.
const MARKDOWN_COMPILERS: &[&str] = &[
    "vitepress",
    "vuepress",
    "@slidev/cli",
    "@nuxt/content",
    "@nuxtjs/mdc",
    "unplugin-vue-markdown",
    "vite-plugin-vue-markdown",
    "vite-plugin-md",
];

fn find_absent_component_slots(input: &CallerInput<'_>) -> Vec<AbsentComponentSlot> {
    if MARKDOWN_COMPILERS
        .iter()
        .any(|package| input.declared_deps.contains(*package))
    {
        return Vec::new();
    }
    let nuxt = input.declared_deps.contains("nuxt");
    if nuxt && registers_global_components(input) {
        return Vec::new();
    }
    let index = ContractIndex::new(input, ReviewedContract::VueSlots);
    let review = inspect_callers(&index);
    let mut findings = Vec::new();
    for (id, inputs) in &index.declarations {
        let Some(slots) = inputs.slots.filter(|slots| !slots.forwarded) else {
            continue;
        };
        let Some((node, callers)) = review.closed_callers(&index, id) else {
            continue;
        };
        if nuxt && is_global_component_path(&node.path) {
            continue;
        }
        // The default build of `defineCustomElement` renders native slots,
        // which HTML outside the project can fill.
        let custom_element = node.path.to_string_lossy().ends_with(".ce.vue");
        if custom_element || index.framework(id.file, ComponentFramework::Vue).is_none() {
            continue;
        }
        let Some(filled) = callers
            .iter()
            .map(|caller| caller.filled_slots)
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        let filled: FxHashSet<&str> = filled.into_iter().flatten().map(String::as_str).collect();
        for name in slot_names(slots) {
            if filled.contains(name) {
                continue;
            }
            let outlets = slots
                .outlets
                .iter()
                .filter(|outlet| outlet.name == name)
                .map(|outlet| {
                    let (line, col) = byte_offset_to_line_col(
                        input.line_offsets_by_file,
                        id.file,
                        outlet.span_start,
                    );
                    ComponentSlotOutletSite {
                        line,
                        col,
                        has_fallback: outlet.has_fallback,
                    }
                })
                .collect();
            findings.push(AbsentComponentSlot::new(
                node.path.clone(),
                id.display_name(node),
                name.to_string(),
                outlets,
                index.call_sites(callers),
            ));
        }
    }
    findings
}

/// Whether a Nuxt configuration or module can register each component by name,
/// so that a dynamic `<component :is>` finds it without an import.
fn registers_global_components(input: &CallerInput<'_>) -> bool {
    input.modules.iter().any(|module| {
        module
            .component_contracts
            .as_ref()
            .is_some_and(|facts| facts.registers_global_components)
    })
}

/// Whether Nuxt registers the component by name because of its path.
fn is_global_component_path(path: &Path) -> bool {
    let in_global_directory = path.parent().is_some_and(|directory| {
        directory
            .components()
            .any(|component| component.as_os_str() == "global")
    });
    in_global_directory || path.to_string_lossy().ends_with(".global.vue")
}

/// The unique slot names in source order.
fn slot_names(slots: &ComponentSlotFacts) -> impl Iterator<Item = &str> {
    let mut seen = FxHashSet::default();
    slots
        .outlets
        .iter()
        .map(|outlet| outlet.name.as_str())
        .filter(move |name| seen.insert(*name))
}

/// Run the rule when it is on for any path, and store the findings.
pub(super) fn populate(input: &mut super::FrameworkSpecificFindingsInput<'_>) {
    if !input.config.absent_component_slots_enabled() {
        return;
    }
    let findings = find_absent_component_slots(&CallerInput {
        graph: input.graph,
        modules: input.modules,
        resolved_modules: input.resolved_modules,
        declared_deps: input.declared_deps,
        public_api_entry_points: input.public_api_entry_points,
        line_offsets_by_file: input.line_offsets_by_file,
    })
    .into_iter()
    .map(AbsentComponentSlotFinding::with_actions)
    .collect();
    input.results.absent_component_slots =
        super::retain_unsuppressed(input, findings, Rule::AbsentComponentSlot, |finding| {
            Some((finding.slot.path.as_path(), finding.slot.line))
        });
}
