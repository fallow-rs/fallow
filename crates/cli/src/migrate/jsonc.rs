use std::fmt::Write as _;

use super::{MigrationResult, source_label};

pub(super) fn generate_jsonc(result: &MigrationResult, has_local_schema: bool) -> String {
    generate_json_document(result, has_local_schema, true)
}

pub(super) fn generate_json(result: &MigrationResult, has_local_schema: bool) -> String {
    generate_json_document(result, has_local_schema, false)
}

#[expect(
    clippy::expect_used,
    reason = "migrated config is always stored as a JSON object"
)]
fn generate_json_document(
    result: &MigrationResult,
    has_local_schema: bool,
    include_comments: bool,
) -> String {
    let schema_url = if has_local_schema {
        crate::onboarding::LOCAL_SCHEMA_PATH
    } else {
        crate::onboarding::REMOTE_SCHEMA_URL
    };
    let obj = result
        .config
        .as_object()
        .expect("config is always an Object");
    let mut entries: Vec<(&String, &serde_json::Value)> = obj.iter().collect();
    let key_order = [
        "entry",
        "ignorePatterns",
        "ignoreWorkspaces",
        "ignoreFindings",
        "ignoreDependencies",
        "ignoreExportsUsedInFile",
        "audit",
        "rules",
        "duplication",
    ];
    entries.sort_by_key(|(k, _)| {
        key_order
            .iter()
            .position(|o| *o == k.as_str())
            .unwrap_or(usize::MAX)
    });

    let mut output = String::new();
    output.push_str("{\n");
    let schema_comma = if entries.is_empty() { "" } else { "," };
    let _ = writeln!(output, "  \"$schema\": \"{schema_url}\"{schema_comma}");

    if include_comments {
        let source_comment = result
            .sources
            .iter()
            .map(|s| source_label(s))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(output, "  // Migrated from {source_comment}");
    }

    let total = entries.len();
    for (i, (key, value)) in entries.iter().enumerate() {
        let is_last = i == total - 1;
        let serialized = serde_json::to_string_pretty(value).unwrap_or_default();
        let indented = indent_json_value(&serialized, 2);
        let key = serde_json::Value::String((*key).clone());
        let comma = if is_last { "" } else { "," };
        let _ = writeln!(output, "  {key}: {indented}{comma}");
    }

    output.push_str("}\n");
    output
}

/// Indent a pretty-printed JSON value's continuation lines.
pub(super) fn indent_json_value(json: &str, spaces: usize) -> String {
    let indent = " ".repeat(spaces);
    let mut lines: Vec<&str> = json.lines().collect();
    if lines.len() <= 1 {
        return json.to_string();
    }
    let first = lines.remove(0);
    let rest: Vec<String> = lines.iter().map(|l| format!("{indent}{l}")).collect();
    let mut result = first.to_string();
    for line in rest {
        result.push('\n');
        result.push_str(&line);
    }
    result
}
