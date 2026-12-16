//! The same field sets drive discovery and validation.
use crate::params::*;
use fallow_engine::programmatic::AnalysisKind;
use schemars::JsonSchema;
use serde_json::{Value, json};
use std::sync::LazyLock;

pub type Arguments = serde_json::Map<String, Value>;
type Schema = fn() -> Value;

pub struct Group {
    pub name: &'static str,
    pub key: &'static str,
    variants: Vec<(&'static str, Value)>,
}

pub static GROUPS: LazyLock<Vec<Group>> = LazyLock::new(|| {
    vec![
        Group::new(
            "analyze",
            "kind",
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
            "view",
            &[
                ("report", schema::<AuditParams>),
                ("brief", schema::<AuditParams>),
                ("decision-surface", schema::<DecisionSurfaceParams>),
            ],
        ),
        Group::new(
            "inspect",
            "kind",
            &[
                ("target", schema::<InspectTargetParams>),
                ("file", schema::<TraceFileParams>),
                ("export", schema::<TraceExportParams>),
                ("impact-closure", schema::<ImpactClosureParams>),
            ],
        ),
        Group::new(
            "trace",
            "kind",
            &[
                ("symbol", schema::<SemanticSymbolParams>),
                ("import-path", schema::<TraceImportPathParams>),
                ("dependency", schema::<TraceDependencyParams>),
                ("clone", schema::<TraceCloneParams>),
                ("error", schema::<TraceErrorParams>),
                ("symbol-impact", schema::<SemanticImpactParams>),
            ],
        ),
        Group::new("guard", "", &[("", schema::<GuardParams>)]),
        Group::new("fix_preview", "", &[("", schema::<FixParams>)]),
        Group::new("fix_apply", "", &[("", schema::<FixParams>)]),
        Group::new("explain", "", &[("", schema::<ExplainParams>)]),
        Group::new("security", "", &[("", schema::<SecurityCandidatesParams>)]),
        Group::new(
            "mutation",
            "action",
            &[
                ("plan", schema::<MutationPlanParams>),
                ("inspect", schema::<MutationInspectParams>),
                ("tasks", schema::<MutationTasksParams>),
            ],
        ),
        Group::new(
            "similar_code",
            "action",
            &[
                ("find", schema::<FindSimilarCodeParams>),
                ("inspect", schema::<InspectSimilarCodeParams>),
            ],
        ),
        Group::new(
            "coverage",
            "view",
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
            "view",
            &[
                ("info", schema::<ProjectInfoParams>),
                ("boundaries", schema::<ListBoundariesParams>),
                ("suppressions", schema::<ListSuppressionsParams>),
            ],
        ),
        Group::new("code_execute", "", &[("", schema::<CodeExecuteParams>)]),
        Group::new("feedback", "", &[("", schema::<SubmitFeedbackParams>)]),
    ]
});
fn schema<T: JsonSchema>() -> Value {
    schemars::schema_for!(T).to_value()
}

impl Group {
    fn new(name: &'static str, key: &'static str, variants: &[(&'static str, Schema)]) -> Self {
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
                        fields.insert("report_only".into(), json!({"type":"boolean"}));
                    }
                }
                if name == "explain" {
                    value["required"] = json!([]);
                }
                if name == "fix_apply" {
                    value["required"] = json!(["plan"]);
                }
                compact(&mut value);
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
        result.insert("properties".into(), Value::Object(properties));
        if self.name == "trace" {
            result.insert(
                "examples".into(),
                json!([
                    {"kind":"symbol","file":"src/lib.ts","export_name":"parse"},
                    {"kind":"import-path","from":"src/main.ts","to":"src/lib.ts"},
                    {"kind":"dependency","package_name":"react"},
                    {"kind":"clone","file":"src/lib.ts","line":10},
                    {"kind":"error","trace":"at parse (src/lib.ts:10:2)"},
                    {"kind":"symbol-impact","file":"src/lib.ts","export_name":"parse"}
                ]),
            );
        }
        result
    }

    fn validate_selection(&self, kind: &str, args: &Arguments) -> Result<(), String> {
        if kind == "architecture"
            && ["cycles", "boundaries", "policy"]
                .iter()
                .any(|key| args.contains_key(*key))
        {
            return Err("Use only_rules with cycles, boundaries or policy-violation.".into());
        }
        if kind == "combined" || matches!((self.name, kind), ("audit", "report" | "brief")) {
            let list = |key: &str| {
                args.get(key)
                    .map(|v| serde_json::from_value::<Vec<String>>(v.clone()))
                    .transpose()
                    .map_err(|e| e.to_string())
            };
            fallow_types::mcp_manifest::analysis_selection::<AnalysisKind>(
                list("only_analyses")?.as_deref(),
                list("skip_analyses")?.as_deref(),
                self.name == "audit",
            )?;
        } else if matches!(kind, "dead-code" | "architecture")
            && (args.contains_key("only_analyses") || args.contains_key("skip_analyses"))
        {
            return Err("Use only_rules or skip_rules here. The only_analyses and skip_analyses parameters require kind = combined.".into());
        }
        if matches!(kind, "dead-code" | "architecture")
            && args.contains_key("only_rules")
            && args.contains_key("skip_rules")
        {
            return Err(
                "Use only_rules or skip_rules. These parameters exclude each other.".into(),
            );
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
        let requested = if self.key.is_empty() {
            Some("")
        } else if let Some(value) = args.get(self.key) {
            value.as_str()
        } else if self.needs_choice() {
            None
        } else {
            Some(self.variants[0].0)
        };
        let Some((kind, schema)) = self
            .variants
            .iter()
            .find(|(value, _)| Some(*value) == requested)
        else {
            let choices = self
                .variants
                .iter()
                .map(|(value, _)| *value)
                .collect::<Vec<_>>()
                .join(", ");
            return Err(format!(
                "{} requires {}. Choose one of {choices}.",
                self.name, self.key
            ));
        };
        check_legacy_fields(args)?;
        self.validate_selection(kind, args)?;
        for field in args.keys() {
            if field == self.key && !self.key.is_empty()
                || schema["properties"].get(field).is_some()
            {
                continue;
            }
            let kinds = self
                .variants
                .iter()
                .filter_map(|(name, s)| s["properties"].get(field).map(|_| *name))
                .collect::<Vec<_>>();
            if kinds.is_empty() {
                return Err(format!("Unknown parameter '{field}' for {}.", self.name));
            }
            return Err(format!(
                "Parameter '{field}' requires {} = {}.",
                self.key,
                kinds.join(" or ")
            ));
        }
        if let Some(value) = args.get("report_only")
            && !value.is_boolean()
        {
            return Err("report_only must be a boolean".into());
        }
        if self.name == "fix_apply" && !args.get("plan").is_some_and(Value::is_object) {
            return Err("Pass the complete fix_preview report as plan.".into());
        }
        Ok(kind)
    }
}

fn check_legacy_fields(args: &Arguments) -> Result<(), String> {
    for (old, replacement) in [
        ("only", "only_analyses"),
        ("skip", "skip_analyses"),
        ("select", "only_rules"),
        ("deselect", "skip_rules"),
    ] {
        if args.contains_key(old) {
            return Err(format!("Unknown parameter '{old}'. Use '{replacement}'."));
        }
    }
    if args.contains_key("boundary_violations") {
        return Err(
            "Unknown parameter boundary_violations. Use only_rules with kind = architecture."
                .into(),
        );
    }
    if let Some(hint) = crate::params::removed_parameter(args) {
        return Err(hint.into());
    }
    Ok(())
}

/// Keep constraints and references. The guide carries the long descriptions.
fn compact(value: &mut Value) {
    match value {
        Value::Object(object) => {
            for key in ["description", "title", "$schema"] {
                object.remove(key);
            }
            for child in object.values_mut() {
                compact(child);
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

pub fn group(name: &str) -> Option<&'static Group> {
    GROUPS.iter().find(|group| group.name == name)
}
