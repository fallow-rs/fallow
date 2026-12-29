//! The same field sets drive discovery and validation.
use crate::params::*;
use fallow_engine::programmatic::AnalysisKind;
use schemars::JsonSchema;
use serde_json::{Value, json};
use std::sync::LazyLock;

#[cfg(test)]
#[path = "routes_tests.rs"]
mod tests;
#[path = "routes_validation.rs"]
mod validation;

pub use validation::unknown_tool_message;

use validation::{compact, compact_for_discovery};

pub type Arguments = serde_json::Map<String, Value>;
type Schema = fn() -> Value;

/// The optional text parameters that select what a call analyzes. No tool
/// requires one of them.
pub const OPTIONAL_SCOPES: [&str; 7] = [
    "root",
    "config",
    "workspace",
    "changed_since",
    "changed_workspaces",
    "base",
    "package",
];

/// Whether `value` is an empty text or only spaces.
pub fn is_blank(value: &Value) -> bool {
    value.as_str().is_some_and(|text| text.trim().is_empty())
}

/// Remove each optional scope with a blank text, because it counts as not
/// set. Call it after the validation, so an unknown parameter stays refused.
pub fn drop_blank_scopes(args: &mut Arguments) {
    args.retain(|name, value| !(OPTIONAL_SCOPES.contains(&name.as_str()) && is_blank(value)));
}

pub struct Group {
    pub name: &'static str,
    pub key: &'static str,
    variants: Vec<(&'static str, Value)>,
}

pub static GROUPS: LazyLock<Vec<Group>> = LazyLock::new(|| {
    vec![
        Group::new(
            "analyze",
            &[
                ("combined", schema::<CombinedParams>),
                ("dead-code", schema::<AnalyzeParams>),
                ("architecture", schema::<ArchitectureParams>),
                ("duplication", schema::<FindDuplicationParams>),
                ("health", schema::<HealthParams>),
                ("flags", schema::<FeatureFlagsParams>),
            ],
        ),
        Group::new(
            "audit",
            &[
                ("report", schema::<AuditParams>),
                ("brief", schema::<AuditParams>),
                ("decision-surface", schema::<DecisionSurfaceParams>),
            ],
        ),
        Group::new(
            "inspect",
            &[
                ("target", schema::<InspectTargetParams>),
                ("file", schema::<TraceFileParams>),
                ("export", schema::<TraceExportParams>),
                ("impact-closure", schema::<ImpactClosureParams>),
                ("query", schema::<GraphQueryParams>),
            ],
        ),
        Group::new(
            "trace",
            &[
                ("symbol", schema::<SemanticSymbolParams>),
                ("import-path", schema::<TraceImportPathParams>),
                ("dependency", schema::<TraceDependencyParams>),
                ("symbol-chain", schema::<TraceChainParams>),
                ("clone", schema::<TraceCloneParams>),
                ("error", schema::<TraceErrorParams>),
                ("symbol-impact", schema::<SemanticImpactParams>),
            ],
        ),
        Group::new("guard", &[("", schema::<GuardParams>)]),
        Group::new("fix_preview", &[("", schema::<FixParams>)]),
        Group::new("fix_apply", &[("", schema::<FixParams>)]),
        Group::new("explain", &[("", schema::<ExplainParams>)]),
        Group::new("security", &[("", schema::<SecurityCandidatesParams>)]),
        Group::new(
            "mutation",
            &[
                ("plan", schema::<MutationPlanParams>),
                ("inspect", schema::<MutationInspectParams>),
                ("tasks", schema::<MutationTasksParams>),
            ],
        ),
        Group::new(
            "similar_code",
            &[
                ("find", schema::<FindSimilarCodeParams>),
                ("inspect", schema::<InspectSimilarCodeParams>),
            ],
        ),
        Group::new(
            "coverage",
            &[
                ("summary", schema::<CheckRuntimeCoverageParams>),
                ("hot-paths", schema::<CheckRuntimeCoverageParams>),
                ("blast-radius", schema::<CheckRuntimeCoverageParams>),
                ("importance", schema::<CheckRuntimeCoverageParams>),
                ("cleanup-candidates", schema::<CheckRuntimeCoverageParams>),
                ("cloud-context", schema::<CloudRuntimeContextParams>),
                ("cloud-review-packet", schema::<CloudReviewPacketParams>),
                (
                    "cloud-deployment-changes",
                    schema::<CloudDeploymentChangesParams>,
                ),
            ],
        ),
        Group::new(
            "project",
            &[
                ("info", schema::<ProjectInfoParams>),
                ("boundaries", schema::<ListBoundariesParams>),
                ("suppressions", schema::<ListSuppressionsParams>),
            ],
        ),
        Group::new("code_execute", &[("", schema::<CodeExecuteParams>)]),
        Group::new("feedback", &[("", schema::<SubmitFeedbackParams>)]),
    ]
});
fn schema<T: JsonSchema>() -> Value {
    schemars::schema_for!(T).to_value()
}

pub const ROUTER_INJECTED_GATE_PARAMS: &[(&str, Option<bool>, &str)] = &[
    (
        "report_only",
        None,
        "Report findings and gate verdicts without failing the analysis.",
    ),
    (
        "findings_gate",
        Some(true),
        "Enforce default findings gates.",
    ),
    (
        "fail_on_findings",
        Some(false),
        "Promote warnings to errors and fail on any clone group or security candidate.",
    ),
];

impl Group {
    fn new(name: &'static str, variants: &[(&'static str, Schema)]) -> Self {
        let key = if variants.len() > 1 { "kind" } else { "" };
        let variants = variants
            .iter()
            .map(|&(variant, build)| {
                let mut value = build();
                if let Some(fields) = value["properties"].as_object_mut() {
                    match name {
                        "explain" => {
                            fields.insert("tool".into(), json!({"type":"string"}));
                        }
                        "fix_apply" => {
                            fields.insert("plan".into(), json!({"type":"object"}));
                        }
                        _ => {}
                    }
                    if matches!(name, "analyze" | "audit" | "security") {
                        for &(param, default, description) in ROUTER_INJECTED_GATE_PARAMS {
                            let mut entry = json!({"type": "boolean", "description": description});
                            if let Some(default) = default {
                                entry["default"] = json!(default);
                            }
                            fields.insert(param.into(), entry);
                        }
                    }
                }
                if name == "explain" {
                    value["required"] = json!([]);
                }
                if name == "fix_apply" {
                    value["required"] = json!(["plan"]);
                }
                compact(&mut value);
                if name == "analyze" || (name == "audit" && matches!(variant, "report" | "brief")) {
                    value["properties"]["summary"] = json!({"type":"boolean"});
                }
                if let Some(summary) = value["properties"].get_mut("summary") {
                    summary["description"] =
                        json!("Return counts without individual findings, as with CLI --summary.");
                }
                (variant, value)
            })
            .collect();
        Self {
            name,
            key,
            variants,
        }
    }

    fn needs_choice(&self) -> bool {
        matches!(self.name, "trace" | "mutation" | "similar_code")
    }

    pub fn schema(&self) -> Arguments {
        let mut result = Arguments::new();
        result.insert("type".into(), json!("object"));
        result.insert("additionalProperties".into(), json!(false));
        let mut properties = Arguments::new();
        let mut definitions = Arguments::new();
        let mut required = Vec::new();
        if self.key.is_empty() {
            if let Some(list) = self.variants[0].1["required"].as_array() {
                required.clone_from(list);
            }
        } else {
            let choices: Vec<_> = self.variants.iter().map(|(value, _)| *value).collect();
            let mut selector = json!({"type":"string","enum":choices});
            if self.needs_choice() {
                required.push(json!(self.key));
            } else {
                selector["default"] = json!(choices[0]);
            }
            properties.insert(self.key.into(), selector);
        }
        for (_, variant) in &self.variants {
            let mut variant = variant.clone();
            compact_for_discovery(&mut variant);
            if let Some(fields) = variant["properties"].as_object() {
                properties.extend(fields.clone());
            }
            if let Some(defs) = variant["$defs"].as_object() {
                definitions.extend(defs.clone());
            }
        }
        if !definitions.is_empty() {
            result.insert("$defs".into(), Value::Object(definitions));
        }
        if !required.is_empty() {
            result.insert("required".into(), Value::Array(required));
        }
        if self.name == "project"
            && let Some(production) = properties.get_mut("production")
        {
            production["description"] =
                json!("Overrides the server environment and project config for this call.");
        }
        if self.name == "code_execute"
            && let Some(code) = properties.get_mut("code")
        {
            code["description"] = json!("Non-empty JavaScript snippet, at most 20000 UTF-8 bytes.");
        }
        result.insert("properties".into(), Value::Object(properties));
        if self.name == "inspect" {
            result.insert(
                "examples".into(),
                json!([
                    {"kind":"export","file":"src/lib.ts","export_name":"parse"},
                    {"kind":"file","file":"src/lib.ts"},
                    {"kind":"target","target":{"type":"file","file":"src/lib.ts"}},
                    {"kind":"impact-closure","file":"src/lib.ts"},
                    {"kind":"query","queries":[{"op":"graph.modules"}]}
                ]),
            );
        }
        if self.name == "trace" {
            result.insert(
                "examples".into(),
                json!([
                    {"kind":"import-path","from":"src/main.ts","to":"src/lib.ts"},
                    {"kind":"dependency","package_name":"react"},
                    {"kind":"clone","file":"src/lib.ts","line":10},
                    {"kind":"error","trace":"at parse (src/lib.ts:10:2)"},
                    {"kind":"symbol","file":"src/lib.ts","export_name":"parse"},
                    {"kind":"symbol-chain","file":"lib.ts","export_name":"parse","callers":true,"depth":1},
                    {"kind":"symbol-impact","file":"src/lib.ts","export_name":"parse"}
                ]),
            );
        }
        result
    }

    fn validate_selection(
        &self,
        kind: &str,
        args: &Arguments,
    ) -> Result<(), validation::ValidationError> {
        if kind == "architecture" {
            let legacy: Vec<&str> = ["cycles", "boundaries", "policy"]
                .into_iter()
                .filter(|key| args.contains_key(*key))
                .collect();
            if !legacy.is_empty() {
                return Err(validation::ValidationError::new(
                    "Use only_rules with cycles, boundaries or policy-violation.",
                    legacy.join(", "),
                ));
            }
        }
        if kind == "combined" || matches!((self.name, kind), ("audit", "report" | "brief")) {
            let list = |key: &str| match args.get(key) {
                None | Some(Value::Null) => Ok(None),
                Some(v) => serde_json::from_value::<Vec<String>>(v.clone())
                    .map(Some)
                    .map_err(|_| {
                        validation::ValidationError::new(
                            format!("Parameter '{key}' must be an array of strings."),
                            key,
                        )
                    }),
            };
            let only = list("only_analyses")?;
            let skip = list("skip_analyses")?;
            fallow_types::mcp_manifest::analysis_selection::<AnalysisKind>(
                only.as_deref(),
                skip.as_deref(),
                self.name == "audit",
            )
            .map_err(|message| {
                let context = match (only.is_some(), skip.is_some()) {
                    (true, true) => "only_analyses, skip_analyses",
                    (true, false) => "only_analyses",
                    (false, true) => "skip_analyses",
                    (false, false) => "arguments",
                };
                validation::ValidationError::new(message, context)
            })?;
        } else if matches!(kind, "dead-code" | "architecture" | "duplication") {
            let bad: Vec<&str> = ["only_analyses", "skip_analyses"]
                .into_iter()
                .filter(|key| args.contains_key(*key))
                .collect();
            if !bad.is_empty() {
                return Err(validation::ValidationError::new(
                    "Use only_rules or skip_rules here. The only_analyses and skip_analyses parameters require kind = combined.",
                    bad.join(", "),
                ));
            }
            if args.get("only_rules").is_some_and(|v| !v.is_null())
                && args.get("skip_rules").is_some_and(|v| !v.is_null())
            {
                return Err(validation::ValidationError::new(
                    "Use only_rules or skip_rules. These parameters exclude each other.",
                    "only_rules, skip_rules",
                ));
            }
        }
        Ok(())
    }

    /// Best-effort static operation variant requested by `args`, used to tag
    /// telemetry even when validation rejects another parameter.
    #[must_use]
    pub fn requested_kind(&self, args: &Arguments) -> &'static str {
        if self.key.is_empty() {
            return "";
        }
        if let Some(value) = args.get(self.key) {
            return value
                .as_str()
                .and_then(|name| {
                    self.variants
                        .iter()
                        .map(|(variant, _)| *variant)
                        .find(|variant| *variant == name)
                })
                .unwrap_or("");
        }
        if self.needs_choice() {
            ""
        } else {
            self.variants[0].0
        }
    }

    pub fn validate(&self, args: &Arguments) -> Result<&'static str, String> {
        self.validate_route_args(args).map_err(|err| err.message)
    }

    #[cfg(test)]
    pub(crate) fn variant_schema(&self, kind: &str) -> Option<&Value> {
        self.variants
            .iter()
            .find(|(variant, _)| *variant == kind)
            .map(|(_, schema)| schema)
    }
}

pub fn group(name: &str) -> Option<&'static Group> {
    GROUPS.iter().find(|group| group.name == name)
}
