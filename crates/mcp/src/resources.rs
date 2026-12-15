//! MCP resources: the read-only, cacheable reference channel of the server.
//!
//! Every resource is compile-time reference material rendered in-process
//! (no subprocess, no project root): the tool manifest, the rule
//! registry, the explain index and per-rule explain documents, the
//! agent task matrix, and the three JSON Schemas. The catalogue is the shared
//! `fallow_types::mcp_manifest::MCP_RESOURCES` manifest, so `fallow schema`,
//! the generated skill reference, and the live server agree on URIs, names,
//! and MIME types; drift tests in `server/tests` pin that.
//!
//! The logic lives in free functions because rmcp's `RequestContext` cannot
//! be constructed outside a running service; the `ServerHandler` methods in
//! `server/mod.rs` are one-line delegators.

use std::sync::LazyLock;

use fallow_output::explain::{
    RuleDef, all_rules, bare_rule_id, explain_rule, rule_command, rule_config_key, rule_docs_url,
    rule_severity_key, serialize_explain_programmatic_json,
};
use fallow_types::finding_meta::finding_is_fixable;
use fallow_types::mcp_manifest::{
    MCP_EXPLAIN_RESOURCE_TEMPLATE, MCP_RESOURCES, MCP_TOOLS, MCP_TOOLS_KEY_PARAMS_NOTE,
    McpResourceInfo,
};
use fallow_types::task_matrix::{MUTATING_COMMANDS, TASK_MATRIX};
use rmcp::ErrorData as McpError;
use rmcp::model::{
    Annotations, ReadResourceResult, Resource, ResourceContents, ResourceTemplate, Role,
};
use serde_json::{Map, Value};

use crate::nearest::nearest_names;
use crate::tool_guides::{TOOL_GUIDE_NOTE, TOOL_GUIDES, ToolGuide, tool_guide};

const FALLOW_VERSION: &str = env!("CARGO_PKG_VERSION");
const EXPLAIN_URI_PREFIX: &str = "fallow://explain/";
const EXPLAIN_INDEX_URI: &str = "fallow://explain";
const TOOL_GUIDE_URI_PREFIX: &str = "fallow://tools/";
const MAX_NEAREST_MATCHES: usize = 5;

/// Priority hints for `annotations.priority`: the tool manifest and the task
/// matrix are the entries an agent should read first, the schemas last.
const PRIORITY_PRIMARY: f32 = 0.9;
const PRIORITY_REGISTRY: f32 = 0.7;
const PRIORITY_EXPLAIN: f32 = 0.6;
const PRIORITY_SCHEMA: f32 = 0.4;

struct StaticResource {
    info: &'static McpResourceInfo,
    text: String,
}

/// Rendered static payloads, computed once per process. Every input is
/// compile-time data, so the render is deterministic and the `size` reported
/// by `resources/list` is exact.
static STATIC_RESOURCES: LazyLock<Vec<StaticResource>> = LazyLock::new(|| {
    MCP_RESOURCES
        .iter()
        .filter(|info| !info.template)
        .map(|info| StaticResource {
            info,
            text: render_static_payload(info.uri).to_string(),
        })
        .collect()
});

fn render_static_payload(uri: &str) -> Value {
    match uri {
        "fallow://tools" => tools_payload(),
        "fallow://rules" => rules_payload(),
        EXPLAIN_INDEX_URI => explain_index_payload(),
        "fallow://task-matrix" => task_matrix_payload(),
        "fallow://schema/config" => crate::schemas::config_schema(),
        "fallow://schema/plugin" => crate::schemas::plugin_schema(),
        "fallow://schema/rule-pack" => crate::schemas::rule_pack_schema(),
        "fallow://schema/similar-code-snapshot" => crate::schemas::similar_code_snapshot_schema(),
        other => unreachable!(
            "MCP_RESOURCES lists {other} but crates/mcp/src/resources.rs has no renderer for it"
        ),
    }
}

/// `_meta` attached to every content item: the server version, so a cached
/// copy is self-describing without the payload itself carrying extra keys
/// (the schema documents must stay valid strict JSON Schema).
fn version_meta() -> rmcp::model::MetaObject {
    let mut meta = Map::new();
    meta.insert(
        "fallow_version".to_string(),
        Value::String(FALLOW_VERSION.to_string()),
    );
    rmcp::model::MetaObject(meta)
}

fn tools_payload() -> Value {
    serde_json::json!({
        "server": "fallow-mcp",
        "note": MCP_TOOLS_KEY_PARAMS_NOTE,
        "tools": MCP_TOOLS.iter().map(fallow_types::mcp_manifest::McpToolInfo::to_json).collect::<Vec<_>>(),
    })
}

fn explain_uri(rule: &RuleDef) -> String {
    format!("{EXPLAIN_URI_PREFIX}{}", bare_rule_id(rule))
}

fn rules_payload() -> Value {
    let defaults = fallow_output::explain::default_rule_severities();
    let rows: Vec<Value> = all_rules()
        .map(|rule| {
            let bare = bare_rule_id(rule);
            let default_severity = rule_severity_key(rule)
                .and_then(|key| defaults.get(key))
                .and_then(Value::as_str);
            let (name, summary) = explain_rule(rule.id).map_or_else(
                |_| (rule.name.to_string(), rule.short.to_string()),
                |output| (output.name, output.summary),
            );
            serde_json::json!({
                "id": bare,
                "rule_id": rule.id,
                "command": rule_command(rule),
                "category": rule.category,
                "name": name,
                "summary": summary,
                "config_key": rule_config_key(rule),
                "default_severity": default_severity,
                "opt_in": default_severity.map(|severity| severity == "off"),
                "fixable": finding_is_fixable(bare),
                "docs_url": rule_docs_url(rule),
                "explain_uri": explain_uri(rule),
            })
        })
        .collect();
    serde_json::json!({
        "note": "default_severity is the zero-config rules.* severity of the rule that gates the finding (null when no rules.* key gates it); opt_in is true when that default is off. fallow schema rules carries the full projection (filter flags, suppression comments, result keys, frameworks)",
        "rules": rows,
    })
}

fn explain_index_payload() -> Value {
    let rows: Vec<Value> = all_rules()
        .map(|rule| {
            let (name, summary) = explain_rule(rule.id).map_or_else(
                |_| (rule.name.to_string(), rule.short.to_string()),
                |output| (output.name, output.summary),
            );
            serde_json::json!({
                "id": bare_rule_id(rule),
                "rule_id": rule.id,
                "name": name,
                "summary": summary,
                "uri": explain_uri(rule),
            })
        })
        .collect();
    serde_json::json!({
        "template": MCP_EXPLAIN_RESOURCE_TEMPLATE,
        "note": "Read uri for the full explain document (rationale, example, how to fix, docs URL); rule accepts the bare id, the namespaced rule id, and the CLI filter spelling",
        "rules": rows,
    })
}

fn task_matrix_payload() -> Value {
    serde_json::json!({
        "note": "Read-only evidence commands to run before the listed task; command may contain <placeholder> tokens. The matrix never names a mutating command",
        "excluded_commands": MUTATING_COMMANDS,
        "rows": TASK_MATRIX.iter().map(fallow_types::task_matrix::TaskRow::to_json).collect::<Vec<_>>(),
    })
}

fn priority_for(uri: &str) -> f32 {
    match uri {
        "fallow://tools" | "fallow://task-matrix" => PRIORITY_PRIMARY,
        "fallow://rules" => PRIORITY_REGISTRY,
        uri if uri.starts_with("fallow://schema/") => PRIORITY_SCHEMA,
        _ => PRIORITY_EXPLAIN,
    }
}

fn annotations_for(uri: &str) -> Annotations {
    Annotations::default()
        .with_audience(vec![Role::Assistant])
        .with_priority(priority_for(uri))
}

/// The concrete resource catalogue, in manifest order.
#[must_use]
pub fn list_resources() -> Vec<Resource> {
    STATIC_RESOURCES
        .iter()
        .map(|resource| {
            Resource::new(resource.info.uri, resource.info.name)
                .with_title(resource.info.title)
                .with_description(resource.info.description)
                .with_mime_type(resource.info.mime_type)
                .with_size(resource.text.len() as u64)
                .with_annotations(annotations_for(resource.info.uri))
        })
        .collect()
}

/// The resource templates, in manifest order.
#[must_use]
pub fn list_resource_templates() -> Vec<ResourceTemplate> {
    MCP_RESOURCES
        .iter()
        .filter(|info| info.template)
        .map(|info| {
            ResourceTemplate::new(info.uri, info.name)
                .with_title(info.title)
                .with_description(info.description)
                .with_mime_type(info.mime_type)
                .with_annotations(annotations_for(info.uri))
        })
        .collect()
}

/// Read one resource by URI: a static catalogue entry or an expansion of the
/// `fallow://explain/{rule}` template.
///
/// # Errors
///
/// Returns a structured `resource_not_found` error carrying the known URIs for
/// an unknown URI, or the nearest rules for an unknown template
/// expansion.
pub fn read_resource(uri: &str) -> Result<ReadResourceResult, McpError> {
    if uri == "fallow://issue-types" {
        return Err(McpError::invalid_params(
            "Use fallow://rules instead of fallow://issue-types",
            None,
        ));
    }
    if let Some(resource) = STATIC_RESOURCES.iter().find(|r| r.info.uri == uri) {
        return Ok(json_result(
            uri,
            resource.text.clone(),
            resource.info.mime_type,
        ));
    }
    if let Some(raw_rule) = uri.strip_prefix(EXPLAIN_URI_PREFIX)
        && !raw_rule.is_empty()
    {
        let rule = percent_decode(raw_rule);
        return read_explain(uri, &rule);
    }
    if let Some(raw_tool) = uri.strip_prefix(TOOL_GUIDE_URI_PREFIX)
        && !raw_tool.is_empty()
    {
        let tool = percent_decode(raw_tool);
        return read_tool_guide(uri, &tool);
    }
    if let Some(result) = crate::skills::read_skill_file(uri) {
        return result;
    }
    Err(unknown_uri_error(uri))
}

fn read_tool_guide(uri: &str, tool: &str) -> Result<ReadResourceResult, McpError> {
    let Some(guide) = tool_guide(tool) else {
        return Err(missing_tool_guide_error(uri, tool));
    };
    Ok(json_result(
        uri,
        tool_guide_payload(guide).to_string(),
        "application/json",
    ))
}

/// Refusal for a `fallow://tools/{name}` URI that resolves to no guide.
///
/// The two reasons are different problems with different fixes, so they get
/// different codes: `unknown_tool` means the name is not a fallow MCP tool at
/// all (a typo, or a tool an agent invented), and the caller should correct the
/// name; `no_tool_guide` means the tool is real and its `tools/list`
/// description is the whole contract, so the caller should stop looking. A
/// single shared body made a typo and a documented-nowhere tool byte-identical.
fn missing_tool_guide_error(uri: &str, tool: &str) -> McpError {
    let registered = MCP_TOOLS.iter().any(|info| info.name == tool);
    let (code, message) = if registered {
        (
            "no_tool_guide",
            format!(
                "tool '{tool}' has no long-form guide; its tools/list description is the whole contract"
            ),
        )
    } else {
        (
            "unknown_tool",
            format!("'{tool}' is not a fallow MCP tool, so it has no guide"),
        )
    };
    McpError::resource_not_found(
        message,
        Some(serde_json::json!({
            "uri": uri,
            "tool": tool,
            "code": code,
            "registered_tool": registered,
            "nearest_matches": nearest_tool_guide_uris(tool),
            "documented_tools": TOOL_GUIDES.iter().map(|guide| guide.tool).collect::<Vec<_>>(),
            "index": "fallow://tools",
        })),
    )
}

fn tool_guide_payload(guide: &ToolGuide) -> Value {
    serde_json::json!({
        "tool": guide.tool,
        "note": TOOL_GUIDE_NOTE,
        "sections": guide.sections.iter().map(|section| serde_json::json!({
            "topic": section.topic,
            "summary": section.summary,
            "detail": section.detail,
        })).collect::<Vec<_>>(),
    })
}

/// Tool-guide URIs closest to an unknown tool name, so a near miss (a typo, or
/// a sibling tool) answers with the guide the caller meant.
fn nearest_tool_guide_uris(token: &str) -> Vec<String> {
    nearest_names(
        token,
        TOOL_GUIDES.iter().map(|guide| guide.tool),
        MAX_NEAREST_MATCHES,
    )
    .into_iter()
    .map(|tool| format!("{TOOL_GUIDE_URI_PREFIX}{tool}"))
    .collect()
}

fn read_explain(uri: &str, rule: &str) -> Result<ReadResourceResult, McpError> {
    match serialize_explain_programmatic_json(rule, None) {
        Ok(value) => Ok(json_result(uri, value.to_string(), "application/json")),
        Err(error) => Err(McpError::resource_not_found(
            error.message,
            Some(serde_json::json!({
                "uri": uri,
                "rule": rule,
                "code": error.code,
                "nearest_matches": nearest_explain_uris(rule),
                "index": EXPLAIN_INDEX_URI,
            })),
        )),
    }
}

fn json_result(uri: &str, text: String, mime_type: &str) -> ReadResourceResult {
    ReadResourceResult::new(vec![
        ResourceContents::text(text, uri)
            .with_mime_type(mime_type)
            .with_meta(version_meta()),
    ])
}

fn unknown_uri_error(uri: &str) -> McpError {
    let known: Vec<&str> = MCP_RESOURCES
        .iter()
        .filter(|info| !info.template)
        .map(|info| info.uri)
        .collect();
    let templates: Vec<&str> = MCP_RESOURCES
        .iter()
        .filter(|info| info.template)
        .map(|info| info.uri)
        .collect();
    let suggestion = fallow_config::levenshtein::closest_match(uri, known.iter().copied())
        .map_or_else(String::new, |nearest| {
            format!("; did you mean '{nearest}'?")
        });
    McpError::resource_not_found(
        format!("unknown fallow resource '{uri}'{suggestion}"),
        Some(serde_json::json!({
            "uri": uri,
            "known_uris": known,
            "templates": templates,
        })),
    )
}

/// Decode `%XX` escapes so a client that applied RFC 6570 simple expansion to
/// `security/sql-injection` (`security%2Fsql-injection`) still resolves.
fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let Some(decoded) = hex_pair(bytes[index + 1], bytes[index + 2])
        {
            out.push(decoded);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| raw.to_string())
}

fn hex_pair(high: u8, low: u8) -> Option<u8> {
    let digit = |byte: u8| char::from(byte).to_digit(16);
    u8::try_from(digit(high)? * 16 + digit(low)?).ok()
}

/// Explain URIs for the rules closest to an unknown token.
///
/// Rule ids are kebab-case word lists, so the shared word-aligned scorer in
/// [`crate::nearest`] ranks them, exactly as it ranks the snake_case tool
/// names above. All this adds is the namespace a caller may have typed
/// (`fallow/unused-exports`, `security/sql-injection`) and a leading `--`
/// copied off a CLI flag: `/` is not a word separator the scorer splits on,
/// so a namespaced token would otherwise align its first word against
/// `fallow/unused` and match nothing.
fn nearest_explain_uris(token: &str) -> Vec<String> {
    let normalized = token.trim().to_ascii_lowercase();
    let bare_token = normalized
        .strip_prefix("fallow/")
        .or_else(|| normalized.strip_prefix("security/"))
        .unwrap_or(&normalized)
        .trim_start_matches("--");
    let candidates: Vec<&'static str> = all_rules().map(bare_rule_id).collect();
    nearest_names(bare_token, candidates, MAX_NEAREST_MATCHES)
        .into_iter()
        .map(|bare| format!("{EXPLAIN_URI_PREFIX}{bare}"))
        .collect()
}
