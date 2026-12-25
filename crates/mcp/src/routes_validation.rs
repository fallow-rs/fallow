//! Parameter validation, error hints, and schema compaction for MCP tool groups.

use fallow_types::unused_option;
use serde_json::Value;

use crate::nearest::nearest_names;

use super::{Arguments, GROUPS, Group};

/// A structured validation refusal carrying the human-readable message and the
/// offending parameter or selector context for the error envelope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationError {
    pub message: String,
    pub context: String,
}

impl ValidationError {
    pub(super) fn new(message: impl Into<String>, context: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            context: context.into(),
        }
    }
}

/// Build an actionable unknown-tool message with nearest v4 tool suggestions.
#[must_use]
pub fn unknown_tool_message(tool: &str) -> String {
    if let Some(removed) = crate::nearest::removed_tool(tool) {
        return format!("Unknown tool '{tool}'. {removed}");
    }
    let suggestions = nearest_names(tool, GROUPS.iter().map(|group| group.name), 3);
    if !suggestions.is_empty() {
        let joined = suggestions
            .iter()
            .map(|name| format!("'{name}'"))
            .collect::<Vec<_>>()
            .join(", ");
        return format!("Unknown tool '{tool}'. Did you mean {joined}?");
    }
    let available = GROUPS
        .iter()
        .map(|group| group.name)
        .collect::<Vec<_>>()
        .join(", ");
    format!("Unknown tool '{tool}'. Available tools: {available}.")
}

struct ParamSuggestion {
    name: &'static str,
    required_variants: Vec<&'static str>,
}

impl Group {
    /// Validate `args` against this tool group for full tool execution,
    /// including required-field checks, and return either the resolved variant
    /// name or a structured [`ValidationError`] with actionable hints.
    pub fn validate_detailed(&self, args: &Arguments) -> Result<&'static str, ValidationError> {
        self.validate_with_mode(args, true)
    }

    /// Validate selector, legacy fields, unknown parameters, and primitive
    /// types without requiring every execution-only required field.
    pub(super) fn validate_route_args(
        &self,
        args: &Arguments,
    ) -> Result<&'static str, ValidationError> {
        self.validate_with_mode(args, false)
    }

    fn validate_with_mode(
        &self,
        args: &Arguments,
        check_required: bool,
    ) -> Result<&'static str, ValidationError> {
        let (kind, schema) = self.resolve_variant(args)?;
        check_legacy_fields(self, kind, schema, args)?;
        if self.name == "audit" && kind == "decision-surface" && args.contains_key("summary") {
            return Err(ValidationError::new(
                "Use 'summary' with audit kind report or brief, any analyze kind, or security.",
                "summary",
            ));
        }
        self.validate_selection(kind, args)?;
        self.check_unknown_parameters(kind, schema, args)?;
        self.check_required_and_types(kind, schema, args, check_required)?;
        if self.name == "code_execute" {
            check_code_execute_args(args)?;
        }
        Ok(kind)
    }

    fn resolve_variant<'a>(
        &'a self,
        args: &Arguments,
    ) -> Result<(&'static str, &'a Value), ValidationError> {
        if self.key.is_empty() {
            return Ok((self.variants[0].0, &self.variants[0].1));
        }
        for old in ["view", "action"] {
            if args.contains_key(old) {
                return Err(ValidationError::new(
                    format!("Unknown parameter '{old}'. Use 'kind'."),
                    old,
                ));
            }
        }
        let choices = self.choices_list();
        match args.get(self.key) {
            Some(value) => {
                let Some(raw) = value.as_str() else {
                    return Err(ValidationError::new(
                        format!(
                            "Parameter '{}' must be a string, got {}. Choose one of {choices}.",
                            self.key,
                            json_type_label(value)
                        ),
                        self.key,
                    ));
                };
                if let Some((variant, schema)) =
                    self.variants.iter().find(|(variant, _)| *variant == raw)
                {
                    return Ok((*variant, schema));
                }
                let suggestion = self.suggest_variant(raw);
                let message = match suggestion {
                    Some(best) => format!(
                        "Unknown {} '{raw}'. Use '{best}'. Choose one of {choices}.",
                        self.key
                    ),
                    None => format!("Unknown {} '{raw}'. Choose one of {choices}.", self.key),
                };
                Err(ValidationError::new(message, self.key))
            }
            None => {
                if self.needs_choice() {
                    return Err(ValidationError::new(
                        format!(
                            "{} requires {}. Choose one of {choices}.",
                            self.name, self.key
                        ),
                        self.key,
                    ));
                }
                Ok((self.variants[0].0, &self.variants[0].1))
            }
        }
    }

    fn choices_list(&self) -> String {
        self.variants
            .iter()
            .map(|(value, _)| *value)
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn suggest_variant(&self, raw: &str) -> Option<&'static str> {
        let normalized = normalize_selector_value(raw);
        if let Some((variant, _)) = self
            .variants
            .iter()
            .find(|(variant, _)| *variant == normalized)
        {
            return Some(*variant);
        }
        let candidates = self.variants.iter().map(|(variant, _)| *variant);
        nearest_names(&normalized, candidates, 1).into_iter().next()
    }

    fn check_unknown_parameters(
        &self,
        _kind: &str,
        schema: &Value,
        args: &Arguments,
    ) -> Result<(), ValidationError> {
        let mut wrong_variant: Vec<(&str, Vec<&'static str>)> = Vec::new();
        let mut unknown: Vec<(&str, Option<ParamSuggestion>)> = Vec::new();

        for field in args.keys() {
            if (field == self.key && !self.key.is_empty())
                || schema["properties"].get(field).is_some()
            {
                continue;
            }
            let kinds = self.variants_with_property(field);
            if kinds.is_empty() {
                unknown.push((field.as_str(), self.suggest_parameter(field, schema)));
            } else {
                wrong_variant.push((field.as_str(), kinds));
            }
        }

        if wrong_variant.is_empty() && unknown.is_empty() {
            return Ok(());
        }
        Err(self.format_unknown_parameters_error(&unknown, &wrong_variant))
    }

    fn format_unknown_parameters_error(
        &self,
        unknown: &[(&str, Option<ParamSuggestion>)],
        wrong_variant: &[(&str, Vec<&'static str>)],
    ) -> ValidationError {
        let context = unknown
            .iter()
            .map(|(field, _)| *field)
            .chain(wrong_variant.iter().map(|(field, _)| *field))
            .collect::<Vec<_>>()
            .join(", ");

        if let [(field, suggestion)] = unknown
            && wrong_variant.is_empty()
        {
            return ValidationError::new(
                self.format_single_unknown_parameter(field, suggestion.as_ref()),
                context,
            );
        }
        if let [(field, kinds)] = wrong_variant
            && unknown.is_empty()
        {
            return ValidationError::new(
                format!(
                    "Parameter '{field}' requires {} = {}.",
                    self.key,
                    kinds.join(" or ")
                ),
                context,
            );
        }

        let mut parts: Vec<String> = Vec::new();
        if !unknown.is_empty() {
            let items = unknown
                .iter()
                .map(|(field, suggestion)| {
                    self.format_unknown_parameter_item(field, suggestion.as_ref())
                })
                .collect::<Vec<_>>()
                .join(", ");
            parts.push(format!("Unknown parameters for {}: {items}.", self.name));
        }
        for (field, kinds) in wrong_variant {
            parts.push(format!(
                "Parameter '{field}' requires {} = {}.",
                self.key,
                kinds.join(" or ")
            ));
        }
        ValidationError::new(parts.join(" "), context)
    }

    fn format_single_unknown_parameter(
        &self,
        field: &str,
        suggestion: Option<&ParamSuggestion>,
    ) -> String {
        match suggestion {
            Some(s) if s.required_variants.is_empty() => format!(
                "Unknown parameter '{field}' for {}. Did you mean '{}'?",
                self.name, s.name
            ),
            Some(s) => format!(
                "Unknown parameter '{field}' for {}. Did you mean '{}' (requires {} = {})?",
                self.name,
                s.name,
                self.key,
                s.required_variants.join(" or ")
            ),
            None => format!("Unknown parameter '{field}' for {}.", self.name),
        }
    }

    fn format_unknown_parameter_item(
        &self,
        field: &str,
        suggestion: Option<&ParamSuggestion>,
    ) -> String {
        match suggestion {
            Some(s) if s.required_variants.is_empty() => {
                format!("'{field}' (did you mean '{}'?)", s.name)
            }
            Some(s) => format!(
                "'{field}' (did you mean '{}', requires {} = {}?)",
                s.name,
                self.key,
                s.required_variants.join(" or ")
            ),
            None => format!("'{field}'"),
        }
    }

    fn variants_with_property(&self, field: &str) -> Vec<&'static str> {
        self.variants
            .iter()
            .filter_map(|(name, s)| s["properties"].get(field).map(|_| *name))
            .collect()
    }

    /// Suggest the nearest valid parameter for `field`, searching the active
    /// variant first and falling back to all parameters of the group.
    /// Returns `(suggested_name, required_variants_if_not_on_active)`.
    fn suggest_parameter(&self, field: &str, active_schema: &Value) -> Option<ParamSuggestion> {
        let normalized = camel_to_snake(field);
        let active_props: Vec<&str> = active_schema["properties"]
            .as_object()
            .map(|obj| obj.keys().map(String::as_str).collect())
            .unwrap_or_default();

        if let Some(exact) = active_props.iter().find(|prop| **prop == normalized) {
            return Some(ParamSuggestion {
                name: self.intern_property_name(exact)?,
                required_variants: Vec::new(),
            });
        }
        if let Some(best) = nearest_names(&normalized, active_props.iter().copied(), 1)
            .into_iter()
            .next()
        {
            return Some(ParamSuggestion {
                name: self.intern_property_name(best)?,
                required_variants: Vec::new(),
            });
        }

        let mut all_props: Vec<&str> = Vec::new();
        for (_, variant_schema) in &self.variants {
            if let Some(obj) = variant_schema["properties"].as_object() {
                for key in obj.keys() {
                    if !all_props.contains(&key.as_str()) {
                        all_props.push(key.as_str());
                    }
                }
            }
        }
        let matched = all_props
            .iter()
            .copied()
            .find(|prop| *prop == normalized)
            .or_else(|| {
                nearest_names(&normalized, all_props.iter().copied(), 1)
                    .into_iter()
                    .next()
            })?;
        let interned = self.intern_property_name(matched)?;
        let required_variants = self.variants_with_property(interned);
        Some(ParamSuggestion {
            name: interned,
            required_variants,
        })
    }

    fn intern_property_name(&self, name: &str) -> Option<&'static str> {
        GROUPS.iter().find(|g| g.name == self.name).and_then(|g| {
            g.variants.iter().find_map(|(_, s)| {
                s["properties"]
                    .as_object()?
                    .keys()
                    .find(|k| k.as_str() == name)
                    .map(String::as_str)
            })
        })
    }

    fn check_required_and_types(
        &self,
        kind: &str,
        schema: &Value,
        args: &Arguments,
        check_required: bool,
    ) -> Result<(), ValidationError> {
        for name in ["report_only", "findings_gate", "fail_on_findings"] {
            if let Some(value) = args.get(name)
                && !value.is_boolean()
            {
                return Err(ValidationError::new(
                    format!(
                        "Parameter '{name}' must be a boolean, got {}.",
                        json_type_label(value)
                    ),
                    name,
                ));
            }
        }
        if args.get("findings_gate") == Some(&Value::Bool(false))
            && args.get("fail_on_findings") == Some(&Value::Bool(true))
        {
            return Err(ValidationError::new(
                "Do not combine findings_gate=false with fail_on_findings=true.",
                "findings_gate",
            ));
        }
        check_unused_options(self.name, kind, args)?;
        if self.name == "fix_apply" && !args.get("plan").is_some_and(Value::is_object) {
            return Err(ValidationError::new(
                "Pass the complete fix_preview report as plan.",
                "plan",
            ));
        }
        if check_required {
            self.check_missing_required(kind, schema, args)?;
        }
        self.check_parameter_types(schema, args)
    }

    fn check_missing_required(
        &self,
        kind: &str,
        schema: &Value,
        args: &Arguments,
    ) -> Result<(), ValidationError> {
        let Some(required) = schema["required"].as_array() else {
            return Ok(());
        };
        let missing: Vec<&str> = required
            .iter()
            .filter_map(Value::as_str)
            .filter(|field| !args.contains_key(*field))
            .collect();
        if missing.is_empty() {
            return Ok(());
        }
        let context = missing.join(", ");
        let scope = if self.key.is_empty() {
            self.name.to_string()
        } else {
            format!("{} ({} = {kind})", self.name, self.key)
        };
        let message = if missing.len() == 1 {
            format!("Missing required parameter '{}' for {scope}.", missing[0])
        } else {
            format!("Missing required parameters for {scope}: {context}.")
        };
        Err(ValidationError::new(message, context))
    }

    fn check_parameter_types(
        &self,
        schema: &Value,
        args: &Arguments,
    ) -> Result<(), ValidationError> {
        let Some(properties) = schema["properties"].as_object() else {
            return Ok(());
        };
        for (field, value) in args {
            if field == self.key && !self.key.is_empty() {
                continue;
            }
            if let Some(prop_schema) = properties.get(field)
                && let Some(message) = check_value_against_schema(field, value, prop_schema, schema)
            {
                return Err(ValidationError::new(message, field.as_str()));
            }
        }
        Ok(())
    }
}

fn check_legacy_fields(
    group: &Group,
    kind: &str,
    schema: &Value,
    args: &Arguments,
) -> Result<(), ValidationError> {
    if group.name == "trace" && args.contains_key("workspace") {
        return Err(ValidationError::new(
            "No trace kind accepts 'workspace'. Remove 'workspace' to trace across the project.",
            "workspace",
        ));
    }
    if group.name == "audit" && args.contains_key("fail_on_warnings") {
        return Err(ValidationError::new(
            "Unknown parameter 'fail_on_warnings'. Use 'fail_on_findings'.",
            "fail_on_warnings",
        ));
    }
    let has_rules = schema["properties"].get("only_rules").is_some();
    let has_analyses = schema["properties"].get("only_analyses").is_some();

    for (old, rule_name, analysis_name, is_rule_alias) in [
        ("only", "only_rules", "only_analyses", false),
        ("skip", "skip_rules", "skip_analyses", false),
        ("select", "only_rules", "only_analyses", true),
        ("deselect", "skip_rules", "skip_analyses", true),
    ] {
        let Some(value) = args.get(old) else {
            continue;
        };
        if group.name == "audit" {
            let message = if has_analyses {
                format!("Unknown parameter '{old}'. Use '{analysis_name}'.")
            } else {
                format!(
                    "Unknown parameter '{old}' for audit (kind = {kind}). Use '{analysis_name}' with kind = report or brief."
                )
            };
            return Err(ValidationError::new(message, old));
        }
        let rule_shaped = is_rule_alias || looks_like_rule_list(value);
        if has_rules {
            return Err(ValidationError::new(
                format!("Unknown parameter '{old}'. Use '{rule_name}'."),
                old,
            ));
        }
        if group.name == "analyze" && rule_shaped {
            return Err(ValidationError::new(
                format!(
                    "Unknown parameter '{old}' for analyze (kind = {kind}). Use '{rule_name}' with kind = dead-code, architecture, duplication, or health."
                ),
                old,
            ));
        }
        if has_analyses {
            return Err(ValidationError::new(
                format!("Unknown parameter '{old}'. Use '{analysis_name}'."),
                old,
            ));
        }
        if group.name == "analyze" {
            return Err(ValidationError::new(
                format!(
                    "Unknown parameter '{old}' for analyze (kind = {kind}). Use '{rule_name}' with kind = dead-code, architecture, duplication, or health, or '{analysis_name}' with kind = combined."
                ),
                old,
            ));
        }
    }
    check_file_arguments(group, kind, args)?;
    if args.contains_key("boundary_violations") {
        return Err(ValidationError::new(
            "Unknown parameter boundary_violations. Use only_rules with kind = architecture.",
            "boundary_violations",
        ));
    }
    if let Some((key, hint)) = crate::params::removed_parameter_entry(args) {
        return Err(ValidationError::new(hint, key));
    }
    Ok(())
}

/// Refuse an option that the selected report does not use. An option with its
/// default value asks for nothing, so it passes.
fn check_unused_options(tool: &str, kind: &str, args: &Arguments) -> Result<(), ValidationError> {
    let flags = (tool, kind) == ("analyze", "flags");
    if flags && args.get("fail_on_findings") == Some(&Value::Bool(true)) {
        return Err(ValidationError::new(
            unused_option::flags_findings_promotion("fail_on_findings", "`fail_on_findings`"),
            "fail_on_findings",
        ));
    }
    if (flags || (tool, kind) == ("audit", "decision-surface"))
        && args.get("findings_gate") == Some(&Value::Bool(false))
    {
        return Err(ValidationError::new(
            unused_option::findings_gate_off("findings_gate: false"),
            "findings_gate",
        ));
    }
    if (tool, kind) == ("audit", "brief")
        && let Some(option) = ["only_analyses", "skip_analyses"]
            .into_iter()
            .find(|name| args.get(*name).is_some_and(|value| !value.is_null()))
    {
        return Err(ValidationError::new(
            unused_option::not_read("audit --brief", option),
            option,
        ));
    }
    let filled = |name: &str| {
        args.get(name)
            .and_then(Value::as_str)
            .is_some_and(|value| !value.trim().is_empty())
    };
    if (tool, kind) == ("analyze", "health") && filled("group") && !filled("group_by") {
        return Err(ValidationError::new(
            unused_option::group_without_grouping("group_by"),
            "group",
        ));
    }
    Ok(())
}

fn check_file_arguments(
    group: &Group,
    kind: &str,
    args: &Arguments,
) -> Result<(), ValidationError> {
    let renamed = match (group.name, kind) {
        ("inspect", "impact-closure") => Some(("path", "file")),
        ("analyze", "dead-code" | "architecture") | ("project", "suppressions") => {
            Some(("file", "files"))
        }
        ("security", "") | ("similar_code", "find") => Some(("paths", "files")),
        ("project", "info") => ["entry_points", "files", "plugins", "boundaries"]
            .into_iter()
            .find(|key| args.contains_key(*key))
            .map(|key| (key, "sections")),
        _ => None,
    };
    if let Some((old, new)) = renamed
        && args.contains_key(old)
    {
        return Err(ValidationError::new(
            format!("Unknown parameter '{old}'. Use '{new}'."),
            old,
        ));
    }
    Ok(())
}

fn looks_like_rule_list(value: &Value) -> bool {
    let Some(items) = value.as_array() else {
        return false;
    };
    items.iter().filter_map(Value::as_str).any(|item| {
        fallow_types::rules::RuleSurface::Duplication
            .names()
            .any(|(name, _)| item == name)
            || item.starts_with("unused-")
            || matches!(
                item,
                "cycles"
                    | "circular-dependencies"
                    | "boundaries"
                    | "boundary-violations"
                    | "policy-violation"
                    | "unresolved-imports"
                    | "unlisted-dependencies"
                    | "duplicate-exports"
                    | "type-only-dependencies"
                    | "complexity"
                    | "high-complexity"
            )
    })
}

fn normalize_selector_value(raw: &str) -> String {
    raw.trim().to_ascii_lowercase().replace('_', "-")
}

pub(super) fn camel_to_snake(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    let mut prev_was_lower_or_digit = false;
    for ch in name.chars() {
        if ch == '-' {
            out.push('_');
            prev_was_lower_or_digit = false;
        } else if ch.is_ascii_uppercase() {
            if prev_was_lower_or_digit {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
            prev_was_lower_or_digit = false;
        } else {
            out.push(ch);
            prev_was_lower_or_digit = ch.is_ascii_lowercase() || ch.is_ascii_digit();
        }
    }
    out
}

fn json_type_label(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_i64() || n.is_u64() => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// Validate a parameter value against primitive type, minimum integer bound,
/// and array item primitive types from `prop_schema`.
fn check_value_against_schema(
    field: &str,
    value: &Value,
    prop_schema: &Value,
    root: &Value,
) -> Option<String> {
    if let Some(expected) = check_primitive_type(value, prop_schema, root) {
        return Some(format!(
            "Parameter '{field}' must be {expected}, got {}.",
            json_type_label(value)
        ));
    }
    if let Some(n) = value.as_i64()
        && let Some(min) = schema_minimum_i64(prop_schema, root)
        && min >= 0
        && n < 0
    {
        return Some(format!(
            "Parameter '{field}' must be an integer >= {min}, got {n}."
        ));
    }
    if let Some(items) = value.as_array() {
        if let Some(min_items) = schema_min_items(prop_schema, root)
            && items.len() < min_items
        {
            return Some(format!(
                "Parameter '{field}' must contain at least {min_items} item{}, got {}.",
                if min_items == 1 { "" } else { "s" },
                items.len()
            ));
        }
        if let Some(item_schema) = schema_items(prop_schema, root) {
            for item in items {
                if let Some(expected) = check_primitive_type(item, item_schema, root) {
                    return Some(format!(
                        "Parameter '{field}' items must be {expected}, got {}.",
                        json_type_label(item)
                    ));
                }
            }
        }
    }
    None
}

fn check_code_execute_args(args: &Arguments) -> Result<(), ValidationError> {
    const MAX_CODE_BYTES: usize = 20_000;
    const MIN_TIMEOUT_MS: u64 = 1;
    const MAX_TIMEOUT_MS: u64 = 30_000;
    const MIN_OUTPUT_BYTES: u64 = 1_024;
    const MAX_OUTPUT_BYTES: u64 = 4_000_000;

    if let Some(code) = args.get("code").and_then(Value::as_str) {
        if code.trim().is_empty() {
            return Err(ValidationError::new(
                "Parameter 'code' must not be empty.",
                "code",
            ));
        }
        if code.len() > MAX_CODE_BYTES {
            return Err(ValidationError::new(
                format!(
                    "Parameter 'code' must be at most {MAX_CODE_BYTES} UTF-8 bytes, got {}.",
                    code.len()
                ),
                "code",
            ));
        }
    }
    if let Some(value) = args.get("timeout_ms").filter(|v| !v.is_null())
        && let Some(n) = value.as_u64()
        && !(MIN_TIMEOUT_MS..=MAX_TIMEOUT_MS).contains(&n)
    {
        return Err(ValidationError::new(
            format!(
                "Parameter 'timeout_ms' must be an integer between {MIN_TIMEOUT_MS} and {MAX_TIMEOUT_MS}, got {n}."
            ),
            "timeout_ms",
        ));
    }
    if let Some(value) = args.get("max_output_bytes").filter(|v| !v.is_null())
        && let Some(n) = value.as_u64()
        && !(MIN_OUTPUT_BYTES..=MAX_OUTPUT_BYTES).contains(&n)
    {
        return Err(ValidationError::new(
            format!(
                "Parameter 'max_output_bytes' must be an integer between {MIN_OUTPUT_BYTES} and {MAX_OUTPUT_BYTES}, got {n}."
            ),
            "max_output_bytes",
        ));
    }
    Ok(())
}

fn schema_min_items(node: &Value, root: &Value) -> Option<usize> {
    let obj = node.as_object()?;
    if let Some(min) = obj.get("minItems").and_then(Value::as_u64) {
        return usize::try_from(min).ok();
    }
    if let Some(ref_path) = obj.get("$ref").and_then(Value::as_str) {
        return schema_min_items(resolve_local_ref(ref_path, root)?, root);
    }
    None
}

fn schema_minimum_i64(node: &Value, root: &Value) -> Option<i64> {
    let obj = node.as_object()?;
    if let Some(min) = obj.get("minimum").and_then(Value::as_i64) {
        return Some(min);
    }
    if let Some(ref_path) = obj.get("$ref").and_then(Value::as_str) {
        return schema_minimum_i64(resolve_local_ref(ref_path, root)?, root);
    }
    None
}

fn schema_items<'a>(node: &'a Value, root: &'a Value) -> Option<&'a Value> {
    let obj = node.as_object()?;
    if let Some(items) = obj.get("items") {
        return Some(items);
    }
    if let Some(ref_path) = obj.get("$ref").and_then(Value::as_str) {
        return schema_items(resolve_local_ref(ref_path, root)?, root);
    }
    if let Some(branches) = obj
        .get("anyOf")
        .or_else(|| obj.get("oneOf"))
        .and_then(Value::as_array)
    {
        let mut found = None;
        for branch in branches {
            if branch.get("type").and_then(Value::as_str) == Some("null") {
                continue;
            }
            if found.is_some() {
                return None;
            }
            found = schema_items(branch, root);
        }
        return found;
    }
    None
}

/// Check `value` against the JSON Schema primitive types allowed by
/// `prop_schema`. Returns `Some(expected_label)` when every schema branch
/// declares a concrete primitive type and `value` matches none of them.
fn check_primitive_type(value: &Value, prop_schema: &Value, root: &Value) -> Option<String> {
    let mut allowed: Vec<&'static str> = Vec::new();
    if !collect_allowed_types(prop_schema, root, &mut allowed, 0) {
        return None;
    }
    if allowed.is_empty() {
        return None;
    }
    if allowed.iter().any(|ty| value_matches_json_type(value, ty)) {
        return None;
    }
    let display: Vec<&str> = allowed
        .into_iter()
        .filter(|ty| *ty != "null" || value.is_null())
        .collect();
    if display.is_empty() {
        return None;
    }
    Some(format_expected_types(&display))
}

/// Collect concrete JSON Schema primitive types for `node`. Returns `false` if
/// any branch is unconstrained (e.g. arbitrary `serde_json::Value`) so we never
/// falsely reject a valid payload.
fn collect_allowed_types(
    node: &Value,
    root: &Value,
    out: &mut Vec<&'static str>,
    depth: usize,
) -> bool {
    if depth > 8 {
        return false;
    }
    let Some(obj) = node.as_object() else {
        return false;
    };
    if let Some(ref_path) = obj.get("$ref").and_then(Value::as_str) {
        let Some(target) = resolve_local_ref(ref_path, root) else {
            return false;
        };
        return collect_allowed_types(target, root, out, depth + 1);
    }
    if let Some(branches) = obj
        .get("anyOf")
        .or_else(|| obj.get("oneOf"))
        .and_then(Value::as_array)
    {
        if branches.is_empty() {
            return false;
        }
        for branch in branches {
            if !collect_allowed_types(branch, root, out, depth + 1) {
                return false;
            }
        }
        return true;
    }
    match obj.get("type") {
        Some(Value::String(ty)) => push_known_type(ty, out),
        Some(Value::Array(types)) => {
            if types.is_empty() {
                return false;
            }
            for item in types {
                let Some(ty) = item.as_str() else {
                    return false;
                };
                if !push_known_type(ty, out) {
                    return false;
                }
            }
            true
        }
        _ => false,
    }
}

fn resolve_local_ref<'a>(ref_path: &str, root: &'a Value) -> Option<&'a Value> {
    let name = ref_path.strip_prefix("#/$defs/")?;
    root.get("$defs")?.get(name)
}

fn push_known_type(ty: &str, out: &mut Vec<&'static str>) -> bool {
    let known = match ty {
        "string" => "string",
        "boolean" => "boolean",
        "integer" => "integer",
        "number" => "number",
        "array" => "array",
        "object" => "object",
        "null" => "null",
        _ => return false,
    };
    if !out.contains(&known) {
        out.push(known);
    }
    true
}

fn value_matches_json_type(value: &Value, ty: &str) -> bool {
    match ty {
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "integer" => value.is_i64() || value.is_u64(),
        "number" => value.is_number(),
        "array" => value.is_array(),
        "object" => value.is_object(),
        "null" => value.is_null(),
        _ => true,
    }
}

fn format_expected_types(types: &[&str]) -> String {
    let article = |ty: &str| match ty {
        "integer" | "array" | "object" => format!("an {ty}"),
        _ => format!("a {ty}"),
    };
    match types {
        [single] => article(single),
        _ => types.join(" or "),
    }
}

/// Keep constraints and references. The guide carries the long descriptions.
/// Preserves parameter names inside `"properties"` maps even if a parameter is
/// literally named `"description"`, `"title"`, or `"$schema"`.
pub(super) fn compact(value: &mut Value) {
    match value {
        Value::Object(object) => {
            for key in ["description", "title", "$schema"] {
                object.remove(key);
            }
            for (key, child) in object.iter_mut() {
                if key == "properties"
                    && let Value::Object(props) = child
                {
                    for prop_schema in props.values_mut() {
                        compact(prop_schema);
                    }
                } else {
                    compact(child);
                }
            }
        }
        Value::Array(values) => {
            for child in values {
                compact(child);
            }
        }
        _ => {}
    }
}

/// Shorten the schema that `tools/list` publishes for one operation while
/// keeping every JSON Schema constraint and explicit-null acceptance intact.
///
/// Drops schemars numeric width formats (`uint32`, `int64`, ...), drops
/// redundant `"default": null`, and inlines nullable string-enum `$ref`
/// wrappers (`anyOf: [{$ref}, {type: "null"}]`) into `{"type": ["string",
/// "null"], "enum": [..., null]}` before pruning unreferenced `$defs`.
pub(super) fn compact_for_discovery(schema: &mut Value) {
    let defs = schema
        .get("$defs")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    compact_discovery_node(schema, &defs);
    prune_unreferenced_defs(schema);
}

fn compact_discovery_node(node: &mut Value, defs: &Arguments) {
    let Some(object) = node.as_object_mut() else {
        return;
    };
    if object
        .get("format")
        .and_then(Value::as_str)
        .is_some_and(is_numeric_format)
    {
        object.remove("format");
    }
    if let Some(Value::Object(properties)) = object.get_mut("properties") {
        for property in properties.values_mut() {
            compact_optional_property(property, defs);
            compact_discovery_node(property, defs);
        }
    }
    if let Some(Value::Object(definitions)) = object.get_mut("$defs") {
        for definition in definitions.values_mut() {
            compact_discovery_node(definition, defs);
        }
    }
    if let Some(items) = object.get_mut("items") {
        compact_discovery_node(items, defs);
    }
    for key in ["anyOf", "oneOf"] {
        if let Some(Value::Array(branches)) = object.get_mut(key) {
            for branch in branches.iter_mut() {
                compact_discovery_node(branch, defs);
            }
        }
    }
}

/// Numeric width names that schemars adds to `integer` and `number` types.
fn is_numeric_format(format: &str) -> bool {
    matches!(
        format,
        "uint"
            | "uint8"
            | "uint16"
            | "uint32"
            | "uint64"
            | "int"
            | "int8"
            | "int16"
            | "int32"
            | "int64"
            | "float"
            | "double"
    )
}

/// Drop `"default": null` and inline nullable string-enum `$ref` wrappers into
/// a single nullable enum property so strict JSON Schema validators keep
/// accepting explicit `null` without `$ref` + `anyOf` overhead.
fn compact_optional_property(property: &mut Value, defs: &Arguments) {
    let Some(object) = property.as_object_mut() else {
        return;
    };
    if object.get("default").is_some_and(Value::is_null) {
        object.remove("default");
    }
    if let Some(Value::Array(branches)) = object.get("anyOf")
        && let Some(Value::Object(only)) =
            single_non_null(branches, |branch| branch["type"] == "null")
        && only.len() == 1
        && let Some(ref_path) = only.get("$ref").and_then(Value::as_str)
        && let Some(def_name) = ref_path.strip_prefix("#/$defs/")
        && let Some(target) = defs.get(def_name)
        && let Some(mut values) = string_enum_values(target)
    {
        values.push(Value::Null);
        object.remove("anyOf");
        object.insert("type".into(), serde_json::json!(["string", "null"]));
        object.insert("enum".into(), Value::Array(values));
    }
}

/// Extract the string values of a pure string enum definition (either
/// `{"type": "string", "enum": [...]}` or `{"oneOf": [{"type": "string",
/// "const": ...}, ...]}`).
fn string_enum_values(definition: &Value) -> Option<Vec<Value>> {
    let object = definition.as_object()?;
    if object.get("type").and_then(Value::as_str) == Some("string")
        && let Some(values) = object.get("enum").and_then(Value::as_array)
        && values.iter().all(Value::is_string)
    {
        return Some(values.clone());
    }
    if let Some(branches) = object.get("oneOf").and_then(Value::as_array)
        && !branches.is_empty()
    {
        let mut values = Vec::with_capacity(branches.len());
        for branch in branches {
            let obj = branch.as_object()?;
            if obj.get("type").and_then(Value::as_str) != Some("string") {
                return None;
            }
            let value = obj.get("const").filter(|v| v.is_string())?;
            values.push(value.clone());
        }
        return Some(values);
    }
    None
}

/// Remove `$defs` entries that are no longer referenced anywhere in `schema`.
fn prune_unreferenced_defs(schema: &mut Value) {
    let Some(object) = schema.as_object_mut() else {
        return;
    };
    let Some(defs) = object.remove("$defs") else {
        return;
    };
    let Value::Object(mut defs_map) = defs else {
        object.insert("$defs".into(), defs);
        return;
    };
    let serialized = Value::Object(object.clone()).to_string();
    defs_map.retain(|name, _| serialized.contains(&format!("#/$defs/{name}")));
    if !defs_map.is_empty() {
        object.insert("$defs".into(), Value::Object(defs_map));
    }
}

/// The other entry of a two-entry list with one null entry.
fn single_non_null(entries: &[Value], is_null: impl Fn(&Value) -> bool) -> Option<Value> {
    match entries {
        [null, other] | [other, null] if is_null(null) && !is_null(other) => Some(other.clone()),
        _ => None,
    }
}
