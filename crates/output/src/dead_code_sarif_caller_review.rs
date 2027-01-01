//! SARIF results for findings that list the inspected callers.

use super::*;
use fallow_types::identity::IdentifiedFinding;

/// The inspected call sites of a finding as SARIF `relatedLocations`, with
/// ids from 1. A column that the source does not confirm is absent.
fn inspected_call_sites<'a, 'm>(
    sites: impl Iterator<Item = (&'a Path, u32, u32)>,
    message: &'m str,
    root: &Path,
    snippets: &mut SourceSnippetCache,
) -> Vec<SarifRelatedLocation<'m>> {
    sites
        .enumerate()
        .map(|(index, (path, line, byte_col))| SarifRelatedLocation {
            id: index + 1,
            message: message.into(),
            uri: relative_uri(path, root),
            start_line: line,
            start_column: snippets
                .line_text(path, line)
                .and_then(|source| sarif_utf16_column(line, source, byte_col)),
        })
        .collect()
}

/// Push the caller review results that follow the component contracts.
pub(super) fn push_caller_review_sarif_results(
    sarif_results: &mut SarifResultSink<'_>,
    ctx: &SarifCtx<'_>,
    snippets: &mut SourceSnippetCache,
) {
    push_constant_parameter_sarif_results(sarif_results, ctx, snippets);
    push_unused_return_key_sarif_results(sarif_results, ctx, snippets);
    push_unused_argument_key_sarif_results(sarif_results, ctx, snippets);
    push_absent_component_slot_sarif_results(sarif_results, ctx, snippets);
    push_absent_component_listener_sarif_results(sarif_results, ctx, snippets);
}

pub(super) fn push_absent_component_prop_sarif_results(
    sarif_results: &mut SarifResultSink<'_>,
    ctx: &SarifCtx<'_>,
    snippets: &mut SourceSnippetCache,
) {
    for finding in &ctx.results.absent_component_props {
        let prop = &finding.prop;
        let related = inspected_call_sites(
            prop.inspected_call_sites
                .iter()
                .map(|site| (site.path.as_path(), site.line, site.col)),
            "Inspected caller does not supply this optional prop",
            ctx.root,
            snippets,
        );
        sarif_results.push(SarifFindingInput {
            omit_unconfirmed_column: true,
            properties: Some(
                serde_json::json!({"framework":prop.framework,"hasDefault":prop.has_default}),
            ),
            finding_id: finding.finding_id(),
            related_locations: Some(related),
            ..SarifFindingInput::new(
                "fallow/absent-component-prop",
                finding_level(finding, ctx.rules.absent_component_props),
                &format!(
                    "Optional prop '{}.{}' is absent from inspected callers. {}",
                    prop.component_name, prop.prop_name, prop.explanation
                ),
                &relative_uri(&prop.path, ctx.root),
                Some((prop.line, prop.col + 1)),
                snippets.line_text(&prop.path, prop.line),
            )
        });
    }
}

fn push_constant_parameter_sarif_results(
    sarif_results: &mut SarifResultSink<'_>,
    ctx: &SarifCtx<'_>,
    snippets: &mut SourceSnippetCache,
) {
    for finding in &ctx.results.constant_parameters {
        let parameter = &finding.parameter;
        let related = inspected_call_sites(
            parameter
                .inspected_call_sites
                .iter()
                .map(|site| (site.path.as_path(), site.line, site.col)),
            "Inspected call of the function",
            ctx.root,
            snippets,
        );
        let mut properties = serde_json::json!({
            "reason": parameter.reason.as_str(),
            "value": parameter.value.as_ref().map(|value| &value.text),
            "callSiteCount": parameter.call_site_count,
            "conditionReads": parameter.condition_reads,
        });
        if let Some(evidence) = parameter.evidence {
            properties["evidence"] = serde_json::json!(evidence.as_str());
        }
        sarif_results.push(SarifFindingInput {
            omit_unconfirmed_column: true,
            properties: Some(properties),
            finding_id: finding.finding_id(),
            related_locations: Some(related),
            ..SarifFindingInput::new(
                "fallow/constant-parameter",
                finding_level(finding, ctx.rules.constant_parameters),
                &format!(
                    "Parameter '{}' of '{}': {}. {}",
                    parameter.label(),
                    parameter.function_name,
                    parameter.summary(),
                    parameter.explanation
                ),
                &relative_uri(&parameter.path, ctx.root),
                Some((parameter.line, parameter.col + 1)),
                snippets.line_text(&parameter.path, parameter.line),
            )
        });
    }
}

fn push_unused_return_key_sarif_results(
    sarif_results: &mut SarifResultSink<'_>,
    ctx: &SarifCtx<'_>,
    snippets: &mut SourceSnippetCache,
) {
    for finding in &ctx.results.unused_return_keys {
        let key = &finding.key;
        sarif_results.push(SarifFindingInput {
            omit_unconfirmed_column: true,
            finding_id: finding.finding_id(),
            ..SarifFindingInput::new(
                "fallow/unused-return-key",
                finding_level(finding, ctx.rules.unused_return_keys),
                &key.message(),
                &relative_uri(&key.path, ctx.root),
                Some((key.line, key.col + 1)),
                snippets.line_text(&key.path, key.line),
            )
        });
    }
}

fn push_unused_argument_key_sarif_results(
    sarif_results: &mut SarifResultSink<'_>,
    ctx: &SarifCtx<'_>,
    snippets: &mut SourceSnippetCache,
) {
    for finding in &ctx.results.unused_argument_keys {
        let key = &finding.key;
        let related = inspected_call_sites(
            key.argument_fields
                .iter()
                .map(|field| (field.path.as_path(), field.line, field.col)),
            "Argument field that passes the key",
            ctx.root,
            snippets,
        );
        sarif_results.push(SarifFindingInput {
            omit_unconfirmed_column: true,
            related_locations: Some(related),
            finding_id: finding.finding_id(),
            ..SarifFindingInput::new(
                "fallow/unused-argument-key",
                finding_level(finding, ctx.rules.unused_argument_keys),
                &key.message(),
                &relative_uri(&key.path, ctx.root),
                Some((key.line, key.col + 1)),
                snippets.line_text(&key.path, key.line),
            )
        });
    }
}

fn push_absent_component_slot_sarif_results(
    sarif_results: &mut SarifResultSink<'_>,
    ctx: &SarifCtx<'_>,
    snippets: &mut SourceSnippetCache,
) {
    for finding in &ctx.results.absent_component_slots {
        let slot = &finding.slot;
        let related = inspected_call_sites(
            slot.inspected_call_sites
                .iter()
                .map(|site| (site.path.as_path(), site.line, site.col)),
            "Inspected caller does not fill this slot",
            ctx.root,
            snippets,
        );
        sarif_results.push(SarifFindingInput {
            omit_unconfirmed_column: true,
            properties: Some(serde_json::json!({
                "framework": "vue",
                "hasFallback": slot.has_fallback(),
            })),
            related_locations: Some(related),
            finding_id: finding.finding_id(),
            ..SarifFindingInput::new(
                "fallow/absent-component-slot",
                finding_level(finding, ctx.rules.absent_component_slots),
                &slot.message(),
                &relative_uri(&slot.path, ctx.root),
                Some((slot.line, slot.col + 1)),
                snippets.line_text(&slot.path, slot.line),
            )
        });
    }
}

fn push_absent_component_listener_sarif_results(
    sarif_results: &mut SarifResultSink<'_>,
    ctx: &SarifCtx<'_>,
    snippets: &mut SourceSnippetCache,
) {
    for finding in &ctx.results.absent_component_listeners {
        let listener = &finding.listener;
        let related = inspected_call_sites(
            listener
                .inspected_call_sites
                .iter()
                .map(|site| (site.path.as_path(), site.line, site.col)),
            "Inspected caller does not listen to this event",
            ctx.root,
            snippets,
        );
        sarif_results.push(SarifFindingInput {
            omit_unconfirmed_column: true,
            properties: Some(serde_json::json!({
                "framework": "vue",
            })),
            related_locations: Some(related),
            finding_id: finding.finding_id(),
            ..SarifFindingInput::new(
                "fallow/absent-component-listener",
                finding_level(finding, ctx.rules.absent_component_listeners),
                &listener.message(),
                &relative_uri(&listener.path, ctx.root),
                Some((listener.line, listener.col + 1)),
                snippets.line_text(&listener.path, listener.line),
            )
        });
    }
}
