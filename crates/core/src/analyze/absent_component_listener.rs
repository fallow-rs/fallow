//! Review of emitted Vue events that no reachable caller listens to.

use super::byte_offset_to_line_col;
use super::component_callers::{
    CallerInput, Consumer, ContractIndex, ReviewedContract, inspect_callers, vue_globally_blocked,
};
use crate::graph::ModuleNode;
use crate::results::{AbsentComponentListener, AbsentComponentListenerFinding};
use crate::suppress::Rule;
use fallow_types::extract::{ComponentFramework, ModuleInfo, normalized_event_name};
use rustc_hash::FxHashSet;

fn find_absent_component_listeners(input: &CallerInput<'_>) -> Vec<AbsentComponentListener> {
    if vue_globally_blocked(input) {
        return Vec::new();
    }
    let Some(instance_listeners) = instance_listeners(input) else {
        return Vec::new();
    };
    let index = ContractIndex::new(input, ReviewedContract::VueComponent);
    let review = inspect_callers(&index);
    let mut findings = Vec::new();
    for id in index.declarations.keys() {
        let Some(module) = index.module(id).filter(|module| can_review(module)) else {
            continue;
        };
        let Some((node, callers)) = review.closed_callers(&index, id) else {
            continue;
        };
        if index.framework(id.file, ComponentFramework::Vue).is_none() {
            continue;
        }
        let Some(listened) = listened_events(module, callers) else {
            continue;
        };
        for emit in module.component_emits() {
            let event = normalized_event_name(&emit.name);
            if !emit.used
                || listened.contains(&event)
                || instance_listeners.contains(event.as_str())
            {
                continue;
            }
            let (line, col) =
                byte_offset_to_line_col(input.line_offsets_by_file, id.file, emit.span_start);
            findings.push(AbsentComponentListener::new(
                node.path.clone(),
                id.display_name(node),
                emit.name.clone(),
                (line, col),
                index.call_sites(callers),
            ));
        }
    }
    findings
}

/// The events of Vue 2 `$on` calls in reachable code. A call can listen to an
/// instance of any component. `None` when the name of one event is not known.
fn instance_listeners<'a>(input: &CallerInput<'a>) -> Option<FxHashSet<&'a str>> {
    let mut events = FxHashSet::default();
    for module in input.modules {
        if !input
            .graph
            .module(module.file_id)
            .is_some_and(ModuleNode::is_runtime_reachable)
        {
            continue;
        }
        let Some(facts) = module.component_contracts.as_deref() else {
            continue;
        };
        if facts.vue_2_events.dynamic_instance_listener {
            return None;
        }
        events.extend(
            facts
                .vue_2_events
                .instance_listeners
                .iter()
                .map(String::as_str),
        );
    }
    Some(events)
}

/// Whether the component emits only events with a known name. `defineModel`
/// does not prevent the review, because it only emits `update:` events.
fn can_review(module: &ModuleInfo) -> bool {
    !module.component_emits().is_empty() && !module.has_dynamic_emit()
}

/// The normalized names of the events that the callers listen to. `None` when
/// a caller can listen to an event without a known name.
fn listened_events(module: &ModuleInfo, callers: &[Consumer<'_>]) -> Option<FxHashSet<String>> {
    let mut listened = FxHashSet::default();
    for caller in callers {
        if caller.unknown {
            return None;
        }
        listened.extend(caller.listened_events?.iter().cloned());
        for prop in caller.supplied {
            let Some(event) = prop.strip_prefix("on") else {
                continue;
            };
            if event.as_bytes().first().is_none_or(u8::is_ascii_lowercase) {
                continue;
            }
            listened.insert(normalized_event_name(event));
            if let Some(base) = event.strip_suffix("Once")
                && !base.is_empty()
            {
                listened.insert(normalized_event_name(base));
            }
        }
    }
    // A component without the Vue 3 model event can use the Vue 2 `model`
    // option or a mixin to select the event of a plain `v-model`.
    let vue_3_model = module.has_define_model()
        || module
            .component_emits()
            .iter()
            .any(|emit| normalized_event_name(&emit.name) == MODEL_EVENT);
    let model_option = module
        .component_contracts
        .as_ref()
        .is_some_and(|facts| facts.vue_2_events.model_option);
    if listened.contains(MODEL_EVENT) && (model_option || !vue_3_model) {
        return None;
    }
    Some(listened)
}

/// The normalized name of the event that a plain `v-model` listens to.
const MODEL_EVENT: &str = "update:modelvalue";

/// Run the rule when it is on for any path, and store the findings.
pub(super) fn populate(input: &mut super::FrameworkSpecificFindingsInput<'_>) {
    if !input.config.absent_component_listeners_enabled() {
        return;
    }
    let findings = find_absent_component_listeners(&CallerInput {
        graph: input.graph,
        modules: input.modules,
        resolved_modules: input.resolved_modules,
        declared_deps: input.declared_deps,
        public_api_entry_points: input.public_api_entry_points,
        line_offsets_by_file: input.line_offsets_by_file,
        root: &input.config.root,
    })
    .into_iter()
    .map(AbsentComponentListenerFinding::with_actions)
    .collect();
    input.results.absent_component_listeners =
        super::retain_unsuppressed(input, findings, Rule::AbsentComponentListener, |finding| {
            Some((finding.listener.path.as_path(), finding.listener.line))
        });
}
