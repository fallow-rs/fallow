//! Conservative optional-input review over cached component facts and canonical exports.

use super::byte_offset_to_line_col;
use super::component_callers::{
    CallerInput, CallerReview, ContractIndex, ReviewedContract, inspect_callers,
};
use crate::results::AbsentComponentProp;
use crate::suppress::Rule;
use fallow_types::extract::ComponentFramework;
use fallow_types::sort_rows;

const EXPLANATION: &str = "Known reachable callers do not supply this optional prop. Review defaults and API intent before changing the component; static analysis does not prove runtime unreachability.";

/// Find optional inputs with a closed, known set of reachable static callers.
fn find_absent_component_props(input: &CallerInput<'_>) -> Vec<AbsentComponentProp> {
    let index = ContractIndex::new(input, ReviewedContract::Props);
    emit_findings(&index, &inspect_callers(&index))
}

fn emit_findings(index: &ContractIndex<'_>, review: &CallerReview<'_>) -> Vec<AbsentComponentProp> {
    let mut findings = Vec::new();
    for (id, inputs) in &index.declarations {
        let Some((node, callers)) = review.closed_callers(index, id) else {
            continue;
        };
        if callers.iter().any(|caller| caller.unknown) {
            continue;
        }
        for prop in &inputs.props {
            let Some(framework) = index.framework(id.file, prop.framework) else {
                continue;
            };
            if !prop.optional
                || prop.incomplete
                || !(prop.is_used
                    || (framework == ComponentFramework::Angular && index.angular_used(id, prop)))
            {
                continue;
            }
            let supplied = callers.iter().any(|caller| {
                if framework == ComponentFramework::Lit {
                    caller.properties.contains(&prop.name)
                        || caller
                            .supplied
                            .iter()
                            .any(|name| prop.aliases.contains(name))
                } else {
                    caller
                        .supplied
                        .iter()
                        .any(|name| *name == prop.name || prop.aliases.contains(name))
                }
            });
            if supplied {
                continue;
            }
            let (line, col) =
                byte_offset_to_line_col(index.input.line_offsets_by_file, id.file, prop.span_start);
            findings.push(AbsentComponentProp {
                path: node.path.clone(),
                component_name: id.display_name(node),
                framework: framework_name(framework).to_string(),
                prop_name: prop.name.clone(),
                line,
                col,
                has_default: prop.has_default,
                inspected_call_sites: index.call_sites(callers),
                explanation: EXPLANATION.to_string(),
            });
        }
    }
    sort_rows(&mut findings, |a, b| {
        a.path
            .cmp(&b.path)
            .then(a.line.cmp(&b.line))
            .then(a.prop_name.cmp(&b.prop_name))
    });
    findings
}

fn framework_name(framework: ComponentFramework) -> &'static str {
    match framework {
        ComponentFramework::React => "react",
        ComponentFramework::Preact => "preact",
        ComponentFramework::Solid => "solid",
        ComponentFramework::Qwik => "qwik",
        ComponentFramework::Vue => "vue",
        ComponentFramework::Svelte => "svelte",
        ComponentFramework::Astro => "astro",
        ComponentFramework::Angular => "angular",
        ComponentFramework::Lit => "lit",
        ComponentFramework::Ember => "ember",
    }
}

/// Run the rule when it is on for any path, and store the findings.
pub(super) fn populate(input: &mut super::FrameworkSpecificFindingsInput<'_>) {
    if !input.config.absent_component_props_enabled() {
        return;
    }
    let findings = find_absent_component_props(&CallerInput {
        graph: input.graph,
        modules: input.modules,
        resolved_modules: input.resolved_modules,
        declared_deps: input.declared_deps,
        public_api_entry_points: input.public_api_entry_points,
        line_offsets_by_file: input.line_offsets_by_file,
        root: &input.config.root,
    })
    .into_iter()
    .map(crate::results::AbsentComponentPropFinding::with_actions)
    .collect();
    input.results.absent_component_props =
        super::retain_unsuppressed(input, findings, Rule::AbsentComponentProp, |finding| {
            Some((finding.prop.path.as_path(), finding.prop.line))
        });
}
