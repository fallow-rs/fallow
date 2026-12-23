//! Drift gate for the Rust → `docs/output-schema.json` chain.
//!
//! The drift gate compares normalized derived schemas to the committed file.

use super::*;
use fallow_engine::duplication::EngineCloneMetadata;

const BACKWARDS_COMPATIBILITY_DOC: &str =
    include_str!("../../../../../docs/backwards-compatibility.md");

/// The MCP server serves the committed snapshot schema without the
/// `schema` feature, so the committed copy must equal the derive. The
/// serialized forms are compared, because `Value` equality ignores key order.
#[test]
fn committed_similar_code_snapshot_schema_matches_the_derive() {
    assert_eq!(
        serde_json::from_str::<Value>(include_str!(
            "../../../../mcp/similar-code-snapshot-schema.json"
        ))
        .expect("MCP snapshot schema")
        .to_string(),
        fallow_output::SimilarCodeCandidateSnapshot::json_schema().to_string(),
        "crates/mcp/similar-code-snapshot-schema.json is stale. Regenerate it with \
             `npm run generate:contracts`."
    );
}

/// Recursively normalize a JSON value for drift comparison.
fn canonicalize(mut value: Value) -> Value {
    normalize_one(&mut value);
    value
}

fn normalize_one(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.remove("description");
            map.remove("format");
            map.remove("minimum");
            map.remove("maximum");
            map.remove("exclusiveMinimum");
            map.remove("exclusiveMaximum");
            if let Some(Value::Array(arr)) = map.get_mut("type") {
                arr.retain(|v| v.as_str() != Some("null"));
                if arr.len() == 1 {
                    let only = arr.remove(0);
                    map.insert("type".to_string(), only);
                }
            }
            if let Some(Value::Array(all_of)) = map.get("allOf")
                && all_of.len() == 1
                && let Some(Value::Object(only)) = all_of.first()
                && only.len() == 1
                && only.contains_key("$ref")
            {
                let reference = only.get("$ref").cloned().unwrap_or(Value::Null);
                map.remove("allOf");
                map.insert("$ref".to_string(), reference);
            }
            if let Some(any_of) = map.remove("anyOf") {
                map.insert("oneOf".to_string(), any_of);
            }
            if let Some(Value::Array(items)) = map.get_mut("required") {
                items.sort_by(|a, b| {
                    a.as_str()
                        .unwrap_or_default()
                        .cmp(b.as_str().unwrap_or_default())
                });
            }
            if let Some(Value::Array(items)) = map.get_mut("enum") {
                items.sort_by(|a, b| {
                    a.as_str()
                        .unwrap_or_default()
                        .cmp(b.as_str().unwrap_or_default())
                });
            }
            for (key, child) in map.iter_mut() {
                if matches!(
                    key.as_str(),
                    "properties" | "definitions" | "$defs" | "patternProperties"
                ) && let Value::Object(inner) = child
                {
                    for inner_value in inner.values_mut() {
                        normalize_one(inner_value);
                    }
                    continue;
                }
                normalize_one(child);
            }
        }
        Value::Array(items) => {
            for item in items {
                normalize_one(item);
            }
        }
        _ => {}
    }
}

fn committed_definitions() -> Map<String, Value> {
    let document: Value = serde_json::from_str(COMMITTED_SCHEMA)
        .expect("committed docs/output-schema.json must parse");
    document
        .get("definitions")
        .and_then(Value::as_object)
        .cloned()
        .expect("committed docs/output-schema.json must carry `definitions`")
}

/// Build the normalized derived schema map used by the drift checks.
fn derived_definitions_for_drift() -> Map<String, Value> {
    let raw = derived_definitions();
    let mut out = Map::new();
    let finding_names: rustc_hash::FxHashSet<&'static str> =
        finding_definition_names().iter().copied().collect();
    let in_scope: rustc_hash::FxHashSet<&'static str> =
        derived_definition_names().iter().copied().collect();
    for (name, raw_value) in &raw {
        let mut value = raw_value.clone();
        normalize_schema(&mut value);
        if in_scope.contains(name.as_str()) && finding_names.contains(name.as_str()) {
            augment_finding_definition(&mut value, finding_augmentation(name))
                .expect("augment_finding_definition must not fail");
        }
        out.insert(name.clone(), value);
    }
    augment_audit_wire_definitions(&mut out)
        .expect("audit wire augmentation must succeed in drift checks");
    rewrite_fallow_output_definition(&mut out)
        .expect("FallowOutput postprocess must succeed in drift checks");
    wire::project(&mut out).expect("wire projection");
    out
}

/// Ensure every registered name resolves to a derived schema.
#[test]
fn every_registered_name_resolves_to_a_derived_schema() {
    let derived = derived_definitions();
    for name in derived_definition_names() {
        assert!(
            derived.contains_key(*name),
            "no derived schema for `{name}`: either the type lacks `#[cfg_attr(feature = \"schema\", derive(schemars::JsonSchema))]`, or the call to `generator.subschema_for::<{name}>()` is missing in `derived_definitions()`."
        );
    }
}

#[test]
fn envelope_schema_versions_are_exact_and_independent() {
    let derived = derived_definitions_for_drift();
    let expected = [
        ("AuditSchemaVersion", fallow_output::AUDIT_SCHEMA_VERSION),
        ("CheckSchemaVersion", fallow_output::CHECK_SCHEMA_VERSION),
        (
            "ArchitectureSchemaVersion",
            fallow_output::ARCHITECTURE_SCHEMA_VERSION,
        ),
        (
            "CombinedSchemaVersion",
            fallow_output::COMBINED_SCHEMA_VERSION,
        ),
        (
            "FeatureFlagsSchemaVersion",
            fallow_output::FEATURE_FLAGS_SCHEMA_VERSION,
        ),
        ("HealthSchemaVersion", fallow_output::HEALTH_SCHEMA_VERSION),
        (
            "DuplicationSectionSchemaVersion",
            fallow_output::DUPLICATION_SCHEMA_VERSION,
        ),
        ("DoctorSchemaVersion", fallow_output::DOCTOR_SCHEMA_VERSION),
        (
            "ReviewBriefSchemaVersion",
            fallow_output::REVIEW_BRIEF_SCHEMA_VERSION,
        ),
        (
            "TypeAwareStatusSchemaVersion",
            fallow_output::TYPE_AWARE_STATUS_SCHEMA_VERSION,
        ),
    ];

    for (name, version) in expected {
        assert_eq!(
            derived.get(name).and_then(|schema| schema.get("const")),
            Some(&Value::from(version)),
            "{name} must pin its owning envelope version"
        );
    }
    assert_eq!(
        derived["DuplicationSchemaVersion"]["const"],
        fallow_output::DUPLICATION_SCHEMA_VERSION
    );
    for name in [
        "CoverageAnalyzeSchemaVersion",
        "CrossRepoImpactSchemaVersion",
        "ImpactMutationSchemaVersion",
        "ImpactReportSchemaVersion",
        "SecuritySchemaVersion",
    ] {
        assert_eq!(derived[name]["const"], 1);
    }
    for &(envelope, version_type) in super::version_refs::ENVELOPE_VERSION_REFS {
        let expected_ref = format!("#/definitions/{version_type}");
        assert_eq!(
            derived
                .get(envelope)
                .and_then(|schema| schema.pointer("/properties/schema_version/$ref"))
                .and_then(Value::as_str),
            Some(expected_ref.as_str()),
            "{envelope} must reference its owning version type"
        );
    }
    assert!(
        derived
            .get("SchemaVersion")
            .and_then(|schema| schema.get("const"))
            .is_none(),
        "the shared SchemaVersion type spans independently versioned envelopes"
    );
}

/// Each `FallowOutput` variant and the type that it wraps.
const REGISTERED_VARIANTS: &[(&str, &str)] = &[
    ("Fix", "FixJsonOutput"),
    ("Audit", "AuditOutput"),
    ("Explain", "ExplainOutput"),
    ("Inspect", "InspectOutput"),
    ("Trace", "TraceOutput"),
    ("TraceError", "ErrorTrace"),
    ("ReviewEnvelope", "ReviewEnvelopeOutput"),
    ("ReviewReconcile", "ReviewReconcileOutput"),
    ("CoverageSetup", "CoverageSetupOutput"),
    ("CoverageAnalyze", "CoverageAnalyzeOutput"),
    ("ProjectInfo", "ProjectInfoOutput"),
    ("ListBoundaries", "ListBoundariesOutput"),
    ("Workspaces", "WorkspacesOutput"),
    ("Health", "HealthOutput"),
    ("Duplication", "DuplicationOutput"),
    ("CheckGrouped", "CheckGroupedOutput"),
    ("ArchitectureGrouped", "ArchitectureGroupedOutput"),
    ("Impact", "ImpactOutput"),
    ("ImpactCrossRepo", "CrossRepoImpactReport"),
    ("Security", "SecurityOutput"),
    ("SecuritySummary", "SecuritySummaryOutput"),
    ("SecuritySurvivors", "SecuritySurvivorsOutput"),
    ("SecurityBlindSpots", "SecurityBlindSpotsOutput"),
    ("Check", "CheckOutput"),
    ("Architecture", "ArchitectureOutput"),
    ("Combined", "CombinedOutput"),
    ("FeatureFlags", "FeatureFlagsOutput"),
    ("AuditBrief", "ReviewBriefWireOutput"),
    ("DecisionSurface", "DecisionSurfaceOutput"),
    ("WalkthroughGuide", "WalkthroughGuide"),
    ("WalkthroughValidation", "WalkthroughValidation"),
    ("SuppressionInventory", "SuppressionInventoryOutput"),
    ("Doctor", "DoctorOutput"),
    ("TypeAwareStatus", "TypeAwareStatusOutput"),
    ("SimilarCode", "SimilarCodeOutput"),
    ("SimilarCodeInspect", "SimilarCodeInspectOutput"),
    ("SimilarCodeReview", "SimilarCodeReviewOutput"),
    ("SimilarCodeStatus", "SimilarCodeStatusOutput"),
    ("SimilarCodeCacheClear", "SimilarCodeCacheClearOutput"),
    ("Mutation", "MutationReport"),
    ("MutationPlan", "MutationPlanOutput"),
    ("MutationInspect", "MutationInspectOutput"),
    ("MutationTasks", "MutationTasksOutput"),
    ("MutationClaims", "MutationClaimsOutput"),
    ("MutationLaws", "MutationLawsOutput"),
    ("MutationVerifyTests", "MutationVerifyTestsOutput"),
    ("AgentInstall", "AgentSetupOutput"),
    ("AgentUninstall", "AgentSetupOutput"),
    ("AgentStatus", "AgentStatusOutput"),
    ("HooksStatus", "HooksStatusOutput"),
    ("HooksInstall", "HooksActionOutput"),
    ("HooksUninstall", "HooksActionOutput"),
    ("Recommendation", "RecommendationOutput"),
    ("CacheStatus", "CacheStatusOutput"),
    ("AuditCacheRemove", "AuditCacheRemoveOutput"),
    ("AuditCachePrune", "AuditCachePruneOutput"),
    ("BaselinesPrune", "BaselinesPruneOutput"),
    ("PluginCheck", "PluginCheckOutput"),
    ("RulePackInit", "RulePackInitOutput"),
    ("RulePackList", "RulePackListOutput"),
    ("RulePackTest", "RulePackTestOutput"),
    ("ConfigFiles", "ConfigFilesOutput"),
    ("ResolvedRun", "ResolvedRunView"),
    ("Guard", "GuardReport"),
    ("MigrateV4", "MigrateV4Output"),
    ("LicenseStatus", "LicenseStatusOutput"),
    ("LicenseActivate", "LicenseStatusOutput"),
    ("LicenseRefresh", "LicenseStatusOutput"),
    ("LicenseDeactivate", "LicenseStatusOutput"),
    ("CloudLogin", "CloudLoginOutput"),
    ("CloudLogout", "CloudLogoutOutput"),
    ("TelemetryStatus", "TelemetryStatusOutput"),
    ("TelemetryEnable", "TelemetrySettingOutput"),
    ("TelemetryDisable", "TelemetrySettingOutput"),
    ("TelemetryInspect", "TelemetryInspectOutput"),
    ("TelemetryInspectExample", "TelemetryInspectExampleOutput"),
    ("Feedback", "FeedbackOutput"),
];

#[expect(
    dead_code,
    reason = "compile-time exhaustiveness guard for the REGISTERED_VARIANTS list; never called at runtime"
)]
fn variant_count_is_locked(value: &FallowOutput<EngineCloneMetadata>) -> &'static str {
    match value {
        FallowOutput::Fix(_) => "Fix",
        FallowOutput::Audit(_) => "Audit",
        FallowOutput::Explain(_) => "Explain",
        FallowOutput::Inspect(_) => "Inspect",
        FallowOutput::Trace(_) => "Trace",
        FallowOutput::TraceError(_) => "TraceError",
        FallowOutput::ReviewEnvelope(_) => "ReviewEnvelope",
        FallowOutput::ReviewReconcile(_) => "ReviewReconcile",
        FallowOutput::CoverageSetup(_) => "CoverageSetup",
        FallowOutput::CoverageAnalyze(_) => "CoverageAnalyze",
        FallowOutput::ProjectInfo(_) => "ProjectInfo",
        FallowOutput::ListBoundaries(_) => "ListBoundaries",
        FallowOutput::Workspaces(_) => "Workspaces",
        FallowOutput::Health(_) => "Health",
        FallowOutput::Duplication(_) => "Duplication",
        FallowOutput::CheckGrouped(_) => "CheckGrouped",
        FallowOutput::ArchitectureGrouped(_) => "ArchitectureGrouped",
        FallowOutput::Impact(_) => "Impact",
        FallowOutput::ImpactCrossRepo(_) => "ImpactCrossRepo",
        FallowOutput::SecuritySummary(_) => "SecuritySummary",
        FallowOutput::Security(_) => "Security",
        FallowOutput::SecuritySurvivors(_) => "SecuritySurvivors",
        FallowOutput::SecurityBlindSpots(_) => "SecurityBlindSpots",
        FallowOutput::Check(_) => "Check",
        FallowOutput::Architecture(_) => "Architecture",
        FallowOutput::Combined(_) => "Combined",
        FallowOutput::FeatureFlags(_) => "FeatureFlags",
        FallowOutput::AuditBrief(_) => "AuditBrief",
        FallowOutput::DecisionSurface(_) => "DecisionSurface",
        FallowOutput::WalkthroughGuide(_) => "WalkthroughGuide",
        FallowOutput::WalkthroughValidation(_) => "WalkthroughValidation",
        FallowOutput::SuppressionInventory(_) => "SuppressionInventory",
        FallowOutput::Doctor(_) => "Doctor",
        FallowOutput::TypeAwareStatus(_) => "TypeAwareStatus",
        FallowOutput::SimilarCode(_) => "SimilarCode",
        FallowOutput::SimilarCodeInspect(_) => "SimilarCodeInspect",
        FallowOutput::SimilarCodeReview(_) => "SimilarCodeReview",
        FallowOutput::SimilarCodeStatus(_) => "SimilarCodeStatus",
        FallowOutput::SimilarCodeCacheClear(_) => "SimilarCodeCacheClear",
        FallowOutput::Mutation(_) => "Mutation",
        FallowOutput::MutationPlan(_) => "MutationPlan",
        FallowOutput::MutationInspect(_) => "MutationInspect",
        FallowOutput::MutationTasks(_) => "MutationTasks",
        FallowOutput::MutationClaims(_) => "MutationClaims",
        FallowOutput::MutationLaws(_) => "MutationLaws",
        FallowOutput::MutationVerifyTests(_) => "MutationVerifyTests",
        FallowOutput::AgentInstall(_) => "AgentInstall",
        FallowOutput::AgentUninstall(_) => "AgentUninstall",
        FallowOutput::AgentStatus(_) => "AgentStatus",
        FallowOutput::HooksStatus(_) => "HooksStatus",
        FallowOutput::HooksInstall(_) => "HooksInstall",
        FallowOutput::HooksUninstall(_) => "HooksUninstall",
        FallowOutput::Recommendation(_) => "Recommendation",
        FallowOutput::CacheStatus(_) => "CacheStatus",
        FallowOutput::AuditCacheRemove(_) => "AuditCacheRemove",
        FallowOutput::AuditCachePrune(_) => "AuditCachePrune",
        FallowOutput::BaselinesPrune(_) => "BaselinesPrune",
        FallowOutput::PluginCheck(_) => "PluginCheck",
        FallowOutput::RulePackInit(_) => "RulePackInit",
        FallowOutput::RulePackList(_) => "RulePackList",
        FallowOutput::RulePackTest(_) => "RulePackTest",
        FallowOutput::ConfigFiles(_) => "ConfigFiles",
        FallowOutput::ResolvedRun(_) => "ResolvedRun",
        FallowOutput::Guard(_) => "Guard",
        FallowOutput::MigrateV4(_) => "MigrateV4",
        FallowOutput::LicenseStatus(_) => "LicenseStatus",
        FallowOutput::LicenseActivate(_) => "LicenseActivate",
        FallowOutput::LicenseRefresh(_) => "LicenseRefresh",
        FallowOutput::LicenseDeactivate(_) => "LicenseDeactivate",
        FallowOutput::CloudLogin(_) => "CloudLogin",
        FallowOutput::CloudLogout(_) => "CloudLogout",
        FallowOutput::TelemetryStatus(_) => "TelemetryStatus",
        FallowOutput::TelemetryEnable(_) => "TelemetryEnable",
        FallowOutput::TelemetryDisable(_) => "TelemetryDisable",
        FallowOutput::TelemetryInspect(_) => "TelemetryInspect",
        FallowOutput::TelemetryInspectExample(_) => "TelemetryInspectExample",
        FallowOutput::Feedback(_) => "Feedback",
    }
}

/// Ensure every `FallowOutput` variant stays registered.
#[test]
fn every_fallow_output_variant_is_registered_in_derived_definitions() {
    let derived = derived_definitions();
    let mut missing: Vec<String> = Vec::new();
    for (variant, inner) in REGISTERED_VARIANTS {
        if !derived.contains_key(*inner) {
            missing.push(format!(
                    "variant `FallowOutput::{variant}({inner})` produces an inline schema in the root `oneOf` because `{inner}` is not registered in `derived_definitions()`. Add `let _ = generator.subschema_for::<{inner}>();` (or include it via `register_per_command_envelope_definitions` / `register_list_boundaries_definitions`)."
                ));
        }
    }
    assert!(
        missing.is_empty(),
        "{} `FallowOutput` variant(s) missing registration:\n\n{}",
        missing.len(),
        missing.join("\n\n"),
    );
}

/// Ensure every finding type is registered before augmentation runs.
#[test]
fn finding_names_are_subset_of_registered_names() {
    let registered: rustc_hash::FxHashSet<&'static str> =
        derived_definition_names().iter().copied().collect();
    for name in finding_definition_names() {
        assert!(
            registered.contains(name),
            "finding type `{name}` is augmented with `actions`/`introduced` but never registered as a derived definition. Add it to `derived_definition_names()` (and the corresponding `subschema_for::<{name}>()` call) before listing it as a finding."
        );
    }
}

/// Collect every `kind` constant that the derived `FallowOutput` enum
/// schema declares, before the `oneOf` rewrite replaces it with the
/// `FALLOW_OUTPUT_VARIANTS` table.
fn derived_fallow_output_kinds() -> std::collections::BTreeSet<String> {
    fn collect(value: &Value, out: &mut std::collections::BTreeSet<String>) {
        match value {
            Value::Object(map) => {
                if let Some(kind) = map
                    .get("properties")
                    .and_then(|properties| properties.get("kind"))
                {
                    if let Some(name) = kind.get("const").and_then(Value::as_str) {
                        out.insert(name.to_string());
                    }
                    for name in kind
                        .get("enum")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                    {
                        out.insert(name.to_string());
                    }
                }
                for child in map.values() {
                    collect(child, out);
                }
            }
            Value::Array(items) => {
                for item in items {
                    collect(item, out);
                }
            }
            _ => {}
        }
    }
    let derived = derived_definitions();
    let output = derived
        .get("FallowOutput")
        .expect("derived FallowOutput schema");
    let mut kinds = std::collections::BTreeSet::new();
    collect(output, &mut kinds);
    kinds
}

/// The typed root enum and the schema kind table must name the same set of
/// kinds. A variant without a table row emits a kind that the published
/// schema rejects; a table row without a variant documents a kind that no
/// typed root can produce.
#[test]
fn fallow_output_tags_match_the_kind_table() {
    let enum_kinds = derived_fallow_output_kinds();
    let table_kinds: std::collections::BTreeSet<String> = FALLOW_OUTPUT_VARIANTS
        .iter()
        .map(|(kind, _, _)| (*kind).to_string())
        .collect();
    assert!(
        !enum_kinds.is_empty(),
        "the derived FallowOutput schema declares no kind constants"
    );
    let only_enum: Vec<_> = enum_kinds.difference(&table_kinds).collect();
    let only_table: Vec<_> = table_kinds.difference(&enum_kinds).collect();
    assert!(
        only_enum.is_empty() && only_table.is_empty(),
        "FallowOutput variants and FALLOW_OUTPUT_VARIANTS disagree.\n  \
             only in the enum: {only_enum:?}\n  only in the table: {only_table:?}"
    );
}

/// Every analysis command kind, flat and grouped, is a branch of the
/// published root schema.
#[test]
fn every_command_envelope_kind_is_a_schema_kind() {
    let table: std::collections::BTreeSet<&str> = FALLOW_OUTPUT_VARIANTS
        .iter()
        .map(|(kind, _, _)| *kind)
        .collect();
    for row in fallow_types::command_surfaces::COMMAND_ENVELOPES {
        for kind in std::iter::once(row.kind).chain(row.grouped_kind) {
            assert!(
                table.contains(kind),
                "`fallow {}` writes kind `{kind}`, which FALLOW_OUTPUT_VARIANTS lacks",
                row.command
            );
        }
    }
}

/// `fallow architecture` serializes the dead-code structs, so its schema
/// definitions must keep the dead-code body: the same properties, the same
/// required list, and the same property schemas except `schema_version` and
/// the `summary` of `ArchitectureOutput`.
#[test]
fn architecture_envelopes_share_the_dead_code_body() {
    let derived = derived_definitions_for_drift();
    for (architecture, dead_code, _, _) in ARCHITECTURE_ENVELOPE_DEFINITIONS {
        let architecture_schema = derived
            .get(*architecture)
            .unwrap_or_else(|| panic!("missing derived {architecture}"));
        let description = architecture_schema
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert!(
            description.contains("`fallow architecture") && !description.contains("dead-code --"),
            "{architecture} must describe the architecture command, not dead-code: {description}"
        );
        let dead_code_schema = derived
            .get(*dead_code)
            .unwrap_or_else(|| panic!("missing derived {dead_code}"));
        assert_eq!(
            architecture_schema.get("required"),
            dead_code_schema.get("required"),
            "{architecture} and {dead_code} must require the same fields"
        );
        let architecture_properties = architecture_schema
            .get("properties")
            .and_then(Value::as_object)
            .expect("architecture properties");
        let dead_code_properties = dead_code_schema
            .get("properties")
            .and_then(Value::as_object)
            .expect("dead-code properties");
        let architecture_keys: Vec<&String> = architecture_properties.keys().collect();
        let dead_code_keys: Vec<&String> = dead_code_properties.keys().collect();
        assert_eq!(
            architecture_keys, dead_code_keys,
            "{architecture} and {dead_code} must have the same properties"
        );
        for (name, schema) in dead_code_properties
            .iter()
            .filter(|(name, _)| *name != "kind")
        {
            if name == "schema_version" {
                assert_eq!(
                    architecture_properties[name]
                        .get("$ref")
                        .and_then(Value::as_str),
                    Some("#/definitions/ArchitectureSchemaVersion"),
                    "{architecture}.schema_version must reference its own version"
                );
                continue;
            }
            if name == "summary" && *architecture == "ArchitectureOutput" {
                assert_eq!(
                    architecture_properties[name]
                        .get("$ref")
                        .and_then(Value::as_str),
                    Some("#/definitions/ArchitectureSummary"),
                    "{architecture}.summary must have the counts of the architecture rules"
                );
                continue;
            }
            if name == "kind" {
                assert!(
                    architecture_properties[name]
                        .get("const")
                        .and_then(Value::as_str)
                        .is_some_and(|kind| kind.starts_with("architecture")),
                    "{architecture}.kind must name an architecture kind"
                );
                continue;
            }
            assert_eq!(
                &architecture_properties[name], schema,
                "{architecture}.{name} must equal {dead_code}.{name}"
            );
        }
    }
}

#[test]
fn backwards_compatibility_kind_list_matches_output_schema() {
    let document: Value = serde_json::from_str(COMMITTED_SCHEMA)
        .expect("committed docs/output-schema.json must parse");
    let schema_kinds = fallow_output_kind_values_from_schema(&document);
    let docs_kinds = documented_fallow_output_kind_values(BACKWARDS_COMPATIBILITY_DOC);
    assert_eq!(
        docs_kinds, schema_kinds,
        "docs/backwards-compatibility.md factual `kind` list must match docs/output-schema.json. Update the marked list from the schema manifest instead of editing protocol prose by hand."
    );
}

/// Verify augmentation adds the expected `actions` / `introduced` fields.
#[test]
fn augmentation_attaches_actions_and_introduced_to_each_finding() {
    let derived = derived_definitions_for_drift();
    for name in finding_definition_names() {
        let entry = derived
            .get(*name)
            .unwrap_or_else(|| panic!("finding `{name}` missing from derived"));
        let properties = entry
            .get("properties")
            .and_then(Value::as_object)
            .unwrap_or_else(|| panic!("finding `{name}` missing properties"));
        assert!(
            properties.contains_key("actions"),
            "finding `{name}` was not augmented with `actions`",
        );
        let aug = finding_augmentation(name);
        if aug.include_introduced {
            assert!(
                properties.contains_key("introduced"),
                "finding `{name}` was not augmented with `introduced` (audit-aware finding)",
            );
        } else {
            assert!(
                !properties.contains_key("introduced"),
                "finding `{name}` carries `introduced` but `finding_augmentation` opted out",
            );
        }
    }
}

/// Verify derived and committed property/required sets stay in sync.
#[test]
fn committed_definitions_match_derived_property_keys() {
    let committed = committed_definitions();
    let derived = derived_definitions_for_drift();
    const AUGMENTATION_KEYS: &[&str] = &["actions", "introduced"];

    let mut failures: Vec<String> = Vec::new();
    for name in derived.keys() {
        let Some(committed_entry) = committed.get(name) else {
            failures.push(format!(
                    "definition `{name}` is missing from `docs/output-schema.json`. Add a stub entry to `definitions` (the drift test only compares; it does not insert)."
                ));
            continue;
        };
        let derived_entry = derived
            .get(name)
            .expect("iterating derived's own keys; entry must exist");

        let committed_props = committed_entry.get("properties").and_then(Value::as_object);
        let derived_props = derived_entry.get("properties").and_then(Value::as_object);

        if let (Some(committed_props), Some(derived_props)) = (committed_props, derived_props) {
            for key in derived_props.keys() {
                if !committed_props.contains_key(key) {
                    failures.push(format!(
                            "drift on `{name}`: property `{key}` is in the Rust struct (derived schema) but missing from `docs/output-schema.json`"
                        ));
                }
            }
            for key in committed_props.keys() {
                if !derived_props.contains_key(key) && !AUGMENTATION_KEYS.contains(&key.as_str()) {
                    failures.push(format!(
                            "drift on `{name}`: property `{key}` is in `docs/output-schema.json` but missing from the Rust struct (derived schema)"
                        ));
                }
            }
        }

        let committed_required: rustc_hash::FxHashSet<String> = committed_entry
            .get("required")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let derived_required: rustc_hash::FxHashSet<String> = derived_entry
            .get("required")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        for key in &derived_required {
            if !committed_required.contains(key) {
                failures.push(format!(
                        "drift on `{name}`: property `{key}` is required by the Rust struct but optional in `docs/output-schema.json`"
                    ));
            }
        }
        for key in &committed_required {
            if !derived_required.contains(key) && !AUGMENTATION_KEYS.contains(&key.as_str()) {
                failures.push(format!(
                        "drift on `{name}`: property `{key}` is required by `docs/output-schema.json` but optional in the Rust struct"
                    ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "schema drift detected ({} finding{}):\n\n  - {}\n\nRegenerate the in-scope `definitions` blocks with:\n    cargo run -p fallow-cli --features schema-emit --bin fallow-schema-emit > /tmp/emitted-schema.json\nthen reconcile the relevant entries in `docs/output-schema.json` against the derived shape, or update the Rust source if the schema change was the intended source of truth.",
        failures.len(),
        if failures.len() == 1 { "" } else { "s" },
        failures.join("\n  - "),
    );
}

/// Verify property-level `$ref` targets stay aligned.
#[test]
fn committed_property_refs_match_derived_property_refs() {
    let committed = committed_definitions();
    let derived = derived_definitions_for_drift();
    let mut failures: Vec<String> = Vec::new();

    for name in derived.keys() {
        let Some(committed_entry) = committed.get(name) else {
            continue;
        };
        let Some(derived_entry) = derived.get(name) else {
            continue;
        };

        let committed_props = committed_entry.get("properties").and_then(Value::as_object);
        let derived_props = derived_entry.get("properties").and_then(Value::as_object);

        if let (Some(committed_props), Some(derived_props)) = (committed_props, derived_props) {
            for (key, derived_value) in derived_props {
                let Some(committed_value) = committed_props.get(key) else {
                    continue;
                };
                let derived_ref = canonical_ref(derived_value);
                let committed_ref = canonical_ref(committed_value);
                if let (Some(dref), Some(cref)) = (&derived_ref, &committed_ref)
                    && dref != cref
                {
                    failures.push(format!(
                            "drift on `{name}.{key}`: derived schema points at `{dref}` but committed schema points at `{cref}`"
                        ));
                }
            }
        }
    }

    assert!(
        failures.is_empty(),
        "schema `$ref` drift detected ({} finding{}):\n\n  - {}\n\nThe wire format produced by the Rust source disagrees with the type the committed schema documents. Either update `docs/output-schema.json` to point at the type the wire actually emits, or change the runtime to produce the documented shape.",
        failures.len(),
        if failures.len() == 1 { "" } else { "s" },
        failures.join("\n  - "),
    );
}

/// Extract the canonical `$ref` target from a property value.
fn canonical_ref(value: &Value) -> Option<String> {
    let mut canonical = value.clone();
    normalize_one(&mut canonical);
    if let Some(Value::String(s)) = canonical.get("$ref") {
        return Some(s.clone());
    }
    if let Some(Value::Array(arr)) = canonical.get("oneOf") {
        for variant in arr {
            if let Some(Value::String(s)) = variant.get("$ref") {
                return Some(s.clone());
            }
        }
    }
    None
}

/// Verify every emitted `$ref` resolves in the merged schema.
#[test]
fn emitted_schema_has_no_dangling_refs() {
    let derived = derived_definitions();
    let source = committed_schema_source().expect("committed schema source");
    let document = merge_with_committed(&source, &derived).expect("merge must succeed");

    let mut defined: rustc_hash::FxHashSet<String> = rustc_hash::FxHashSet::default();
    if let Some(map) = document.get("definitions").and_then(Value::as_object) {
        for key in map.keys() {
            defined.insert(key.clone());
        }
    }

    let mut refs: rustc_hash::FxHashSet<String> = rustc_hash::FxHashSet::default();
    fn collect_refs(node: &Value, out: &mut rustc_hash::FxHashSet<String>) {
        match node {
            Value::Object(map) => {
                if let Some(Value::String(reference)) = map.get("$ref")
                    && let Some(name) = reference.strip_prefix("#/definitions/")
                {
                    out.insert(name.to_string());
                }
                for child in map.values() {
                    collect_refs(child, out);
                }
            }
            Value::Array(items) => {
                for child in items {
                    collect_refs(child, out);
                }
            }
            _ => {}
        }
    }
    collect_refs(&document, &mut refs);

    let mut missing: Vec<String> = refs.difference(&defined).cloned().collect();
    missing.sort();
    assert!(
        missing.is_empty(),
        "emitted schema has {} dangling `$ref` target{}: {}\n\n\
             A regenerated `docs/output-schema.json` with dangling refs is invalid; \
             every referenced name must appear under `definitions`. If schemars \
             produced a transitive helper definition, ensure `merge_with_committed` \
             inserts every entry from the derived map (not just names in \
             `derived_definition_names()`).",
        missing.len(),
        if missing.len() == 1 { "" } else { "s" },
        missing.join(", "),
    );
}

/// Verify the canonicalized committed schema matches the derived schema.
#[test]
fn committed_definitions_match_derived_structurally() {
    let committed = committed_definitions();
    let derived = derived_definitions_for_drift();
    let mut failures: Vec<String> = Vec::new();
    for (name, derived_value) in &derived {
        let Some(committed_value) = committed.get(name) else {
            failures.push(format!(
                "definition `{name}` is missing from `docs/output-schema.json`."
            ));
            continue;
        };
        let derived_entry = canonicalize(derived_value.clone());
        let committed_entry = canonicalize(committed_value.clone());
        if committed_entry != derived_entry {
            let committed_pretty = serde_json::to_string_pretty(&committed_entry)
                .unwrap_or_else(|_| "<unprintable>".to_string());
            let derived_pretty = serde_json::to_string_pretty(&derived_entry)
                .unwrap_or_else(|_| "<unprintable>".to_string());
            failures.push(format!(
                    "drift on `{name}`:\n--- committed (canonicalized) ---\n{committed_pretty}\n--- derived (canonicalized) ---\n{derived_pretty}"
                ));
        }
    }
    for name in committed.keys() {
        if !derived.contains_key(name) && !prune::is_hand_maintained(name) {
            failures.push(format!(
                    "orphan in `docs/output-schema.json`: definition `{name}` is not produced by `derived_definitions()`. Run `npm run generate:contracts` to prune the stale entry, or register the type via `subschema_for::<{name}>()` in `derived_definitions`. (If the entry is hand-maintained pending another #384 item, add it to `HAND_MAINTAINED_ALLOW_LIST` in `schema_emit_parts/prune.rs` with a reason linking the finding.)"
                ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} structural drift finding{}:\n\n{}",
        failures.len(),
        if failures.len() == 1 { "" } else { "s" },
        failures.join("\n\n"),
    );
}

/// Regression for issue #394: property names like `format` must survive normalization.
#[test]
fn normalize_schema_preserves_property_named_format() {
    let mut value = serde_json::json!({
        "type": "object",
        "properties": {
            "format": { "$ref": "#/definitions/SomeEnum" },
            "minimum": { "type": "integer" },
            "default": { "type": "string" },
            "regular": { "type": "string", "format": "uri" }
        },
        "required": ["format", "minimum", "default", "regular"]
    });
    super::normalize_schema(&mut value);
    let properties = value
        .get("properties")
        .and_then(Value::as_object)
        .expect("properties stays an object");
    assert!(
        properties.contains_key("format"),
        "property `format` must survive normalize_schema (issue #394)"
    );
    assert!(
        properties.contains_key("minimum"),
        "property `minimum` must survive normalize_schema"
    );
    assert!(
        properties.contains_key("default"),
        "property `default` must survive normalize_schema"
    );
    let regular = properties
        .get("regular")
        .and_then(Value::as_object)
        .expect("`regular` stays an object");
    assert!(
        !regular.contains_key("format"),
        "schemars `format` keyword inside a property's schema is still stripped"
    );
}

/// Mirror the `format`-property regression on the drift-test side.
#[test]
fn normalize_one_preserves_property_named_format() {
    let mut value = serde_json::json!({
        "type": "object",
        "properties": {
            "format": { "$ref": "#/definitions/SomeEnum" },
            "minimum": { "type": "integer" },
            "regular": { "type": "string", "format": "uri" }
        },
        "required": ["format", "minimum", "regular"]
    });
    normalize_one(&mut value);
    let properties = value
        .get("properties")
        .and_then(Value::as_object)
        .expect("properties stays an object");
    assert!(
        properties.contains_key("format"),
        "property `format` must survive normalize_one"
    );
    assert!(
        properties.contains_key("minimum"),
        "property `minimum` must survive normalize_one"
    );
    let regular = properties
        .get("regular")
        .and_then(Value::as_object)
        .expect("`regular` stays an object");
    assert!(
        !regular.contains_key("format"),
        "schemars `format` keyword inside a property's schema is still stripped"
    );
}

/// Ensure hand-maintained root envelopes remain referenced from the root union.
#[test]
fn hand_maintained_root_envelopes_appear_in_root_one_of() {
    let document: Value = serde_json::from_str(COMMITTED_SCHEMA)
        .expect("committed docs/output-schema.json must parse");
    let one_of = document
        .get("oneOf")
        .and_then(Value::as_array)
        .expect("committed schema must carry a root-level `oneOf`");

    let mut refs: rustc_hash::FxHashSet<String> = rustc_hash::FxHashSet::default();
    for entry in one_of {
        if let Some(reference) = entry.get("$ref").and_then(Value::as_str)
            && let Some(name) = reference.strip_prefix("#/definitions/")
        {
            refs.insert(name.to_string());
        }
    }

    for name in HAND_MAINTAINED_ROOT_ENVELOPES {
        assert!(
            refs.contains(*name),
            "hand-maintained root envelope `{name}` is registered in \
                 `HAND_MAINTAINED_ROOT_ENVELOPES` but is not referenced from \
                 the document-root `oneOf`. Either (a) re-add the entry to \
                 the rewritten `oneOf` in `rewrite_document_root_one_of`, \
                 or (b) remove it from `HAND_MAINTAINED_ROOT_ENVELOPES` \
                 because the migration to a typed `FallowOutput` variant \
                 has landed. Root `oneOf` refs today: {:?}",
            refs.iter().collect::<Vec<_>>(),
        );
    }
}

/// Ensure the root union keeps `FallowOutput` and `CodeClimateOutput`.
#[test]
fn root_one_of_carries_fallow_output_and_codeclimate() {
    let document: Value = serde_json::from_str(COMMITTED_SCHEMA)
        .expect("committed docs/output-schema.json must parse");
    let one_of = document
        .get("oneOf")
        .and_then(Value::as_array)
        .expect("committed schema must carry a root-level `oneOf`");

    let mut refs: rustc_hash::FxHashSet<String> = rustc_hash::FxHashSet::default();
    for entry in one_of {
        if let Some(reference) = entry.get("$ref").and_then(Value::as_str)
            && let Some(name) = reference.strip_prefix("#/definitions/")
        {
            refs.insert(name.to_string());
        }
    }

    assert!(
        refs.contains("FallowOutput"),
        "document-root `oneOf` must reference `#/definitions/FallowOutput`; \
             found refs: {:?}",
        refs.iter().collect::<Vec<_>>(),
    );
    assert!(
        refs.contains("CodeClimateOutput"),
        "document-root `oneOf` must reference `#/definitions/CodeClimateOutput` \
             as a sibling root branch (the bare-array spec form); found refs: {:?}",
        refs.iter().collect::<Vec<_>>(),
    );
}

fn fallow_output_kind_values_from_schema(document: &Value) -> Vec<String> {
    document
        .pointer("/definitions/FallowOutput/oneOf")
        .and_then(Value::as_array)
        .expect("FallowOutput must expose oneOf variants")
        .iter()
        .map(|variant| {
            variant
                .pointer("/allOf/1/properties/kind/const")
                .and_then(Value::as_str)
                .expect("FallowOutput variant must carry a kind const")
                .to_string()
        })
        .collect()
}

fn documented_fallow_output_kind_values(doc: &str) -> Vec<String> {
    let start = "<!-- fallow-output-kind-list:start -->";
    let end = "<!-- fallow-output-kind-list:end -->";
    let section = doc
        .split_once(start)
        .and_then(|(_, rest)| rest.split_once(end).map(|(section, _)| section))
        .expect("backwards compatibility doc must contain fallow output kind markers");
    section
        .split('`')
        .enumerate()
        .filter_map(|(index, value)| {
            if index % 2 == 1 {
                Some(value.to_string())
            } else {
                None
            }
        })
        .collect()
}

#[test]
fn fallow_output_kind_variants_use_draft07_all_of_refs() {
    let document: Value = serde_json::from_str(COMMITTED_SCHEMA)
        .expect("committed docs/output-schema.json must parse");
    let variants = document
        .pointer("/definitions/FallowOutput/oneOf")
        .and_then(Value::as_array)
        .expect("FallowOutput must expose oneOf variants");

    for variant in variants {
        assert!(
            variant.get("$ref").is_none(),
            "FallowOutput variant must not use `$ref` siblings; draft-07 validators ignore sibling constraints: {variant}"
        );

        let all_of = variant
                .get("allOf")
                .and_then(Value::as_array)
                .expect("FallowOutput variant must use allOf to combine the payload ref with the root kind discriminator");
        assert_eq!(
            all_of.len(),
            2,
            "FallowOutput variant allOf should contain exactly payload ref + kind discriminator"
        );
        let payload_branch = &all_of[0];
        let has_payload_ref = payload_branch.get("$ref").is_some()
            || payload_branch
                .get("oneOf")
                .and_then(Value::as_array)
                .is_some_and(|branches| {
                    !branches.is_empty()
                        && branches.iter().all(|branch| branch.get("$ref").is_some())
                });
        assert!(
            has_payload_ref,
            "first allOf branch should be a payload ref or a oneOf of payload refs: {variant}"
        );
        assert!(
            all_of[1]
                .pointer("/properties/kind/const")
                .and_then(Value::as_str)
                .is_some(),
            "second allOf branch should require a literal kind discriminator: {variant}"
        );
    }
}

#[test]
fn security_kind_accepts_full_and_summary_payloads() {
    let document: Value = serde_json::from_str(COMMITTED_SCHEMA)
        .expect("committed docs/output-schema.json must parse");
    let variants = document
        .pointer("/definitions/FallowOutput/oneOf")
        .and_then(Value::as_array)
        .expect("FallowOutput must expose oneOf variants");
    let security_variant = variants
        .iter()
        .find(|variant| {
            variant
                .pointer("/allOf/1/properties/kind/const")
                .and_then(Value::as_str)
                == Some("security")
        })
        .expect("FallowOutput must include the security kind variant");
    let payload_refs: Vec<&str> = security_variant
        .pointer("/allOf/0/oneOf")
        .and_then(Value::as_array)
        .expect("security kind payload must be a oneOf")
        .iter()
        .map(|branch| {
            branch
                .get("$ref")
                .and_then(Value::as_str)
                .expect("security payload branch must be a ref")
        })
        .collect();

    assert!(
        payload_refs.contains(&"#/definitions/SecurityOutput"),
        "security kind must accept full security output"
    );
    assert!(
        payload_refs.contains(&"#/definitions/SecuritySummaryOutput"),
        "security kind must accept summary security output"
    );
}
