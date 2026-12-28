//! Project the typed render model onto the public report schema.

use fallow_types::finding_meta::result_finding_metas;
use fallow_types::rules::RULES;
use serde_json::{Map, Value, json};

type Definitions = Map<String, Value>;

fn require(schema: &mut Value, name: &str, property: Value) {
    schema["properties"][name] = property;
    if schema.get("required").is_none() {
        schema["required"] = json!([]);
    }
    if let Some(keys) = schema["required"].as_array_mut()
        && !keys.iter().any(|key| key == name)
    {
        keys.push(json!(name));
    }
}

fn remove(schema: &mut Value, name: &str) -> Option<Value> {
    if let Some(required) = schema.get_mut("required").and_then(Value::as_array_mut) {
        required.retain(|key| key != name);
    }
    schema
        .get_mut("properties")?
        .as_object_mut()?
        .shift_remove(name)
}

fn rename(schema: &mut Value, old: &str, new: &str) {
    if let Some(property) = remove(schema, old) {
        schema["properties"][new] = property;
    }
}

fn reference(name: &str) -> Value {
    json!({"$ref":format!("#/definitions/{name}")})
}

fn variant(
    defs: &mut Definitions,
    rule: &Value,
    item: &Value,
    severity: &Value,
) -> Result<Value, String> {
    let source = item["$ref"]
        .as_str()
        .and_then(|r| r.strip_prefix("#/definitions/"))
        .ok_or_else(|| format!("missing details reference for {rule}"))?;
    let mut details = defs
        .get(source)
        .ok_or_else(|| format!("missing {source}"))?
        .clone();
    let actions =
        remove(&mut details, "actions").unwrap_or_else(|| json!({"type":"array","maxItems":0}));
    remove(&mut details, "finding_id");
    let name = format!("{source}Details");
    defs.insert(name.clone(), details);
    Ok(json!({
        "type":"object",
        "properties":{
            "rule":rule,
            "finding_id":{"type":"string","minLength":1},
            "location":reference("FindingLocation"),
            "severity":severity,
            "actions":actions,
            "attribution":{"type":"object"},
            "details":reference(&name)
        },
        "required":["rule","finding_id","severity","location","actions","details"]
    }))
}

fn findings(
    defs: &mut Definitions,
    name: &str,
    targets: &[&str],
    keys: &[(&str, &str)],
) -> Result<(), String> {
    let severity = if name == "CheckFinding" {
        reference("EffectiveSeverity")
    } else {
        json!({"type":"string","minLength":1})
    };
    let mut variants = Vec::new();
    for &(key, rule) in keys {
        let item = defs[targets[0]]["properties"][key]["items"].clone();
        let tag = match rule {
            "security" => {
                json!({"enum": RULES.iter().filter(|m|m.surface()==Some(fallow_types::rules::RuleSurface::Security)).map(|m|m.code).collect::<Vec<_>>()})
            }
            "styling" => {
                json!({"enum": RULES.iter().filter(|m|m.code.starts_with("css-")).map(|m|m.code).collect::<Vec<_>>()})
            }
            "complexity" => {
                json!({"enum":["high-cyclomatic-complexity","high-cognitive-complexity","high-crap-score","long-file"]})
            }
            "stale-suppression" => {
                json!({"enum":["stale-suppression","missing-suppression-reason"]})
            }
            _ => json!({"const":rule}),
        };
        variants.push(variant(defs, &tag, &item, &severity)?);
    }
    if name == "HealthReportFinding" {
        for (key, rule) in [("files", "untested-file"), ("exports", "untested-export")] {
            let array = remove(&mut defs["CoverageGaps"], key)
                .ok_or_else(|| format!("missing coverage {key}"))?;
            variants.push(variant(
                defs,
                &json!({"const":rule}),
                &array["items"],
                &severity,
            )?);
        }
    }
    defs.insert(name.into(), json!({"oneOf":variants}));
    for target in targets {
        let schema = defs
            .get_mut(*target)
            .ok_or_else(|| format!("missing {target}"))?;
        for &(key, _) in keys {
            remove(schema, key);
        }
        remove(schema, "unused_load_data_keys_global_abstain");
        require(
            schema,
            "findings",
            json!({"type":"array","items":reference(name)}),
        );
    }
    Ok(())
}

fn finding_schemas(defs: &mut Definitions) -> Result<(), String> {
    defs.insert(
        "FindingLocation".into(),
        json!({"type":"object","properties":{
        "path":{"type":"string","minLength":1},"line":{"type":"integer"},"col":{"type":"integer"}
    },"required":["path"]}),
    );
    let checks = result_finding_metas()
        .map(|m| (m.result_key, m.code))
        .collect::<Vec<_>>();
    findings(
        defs,
        "CheckFinding",
        &["CheckOutput", "ArchitectureOutput", "CheckGroupedEntry"],
        &checks,
    )?;
    findings(
        defs,
        "HealthReportFinding",
        &[
            "HealthOutput",
            "HealthReportSection",
            "HealthReport",
            "HealthGroup",
        ],
        &[
            ("findings", "complexity"),
            ("threshold_findings", "invalid-threshold-override"),
            ("styling_findings", "styling"),
            ("prop_drilling_chains", "prop-drilling"),
        ],
    )?;
    findings(
        defs,
        "DuplicationFinding",
        &[
            "DuplicationOutput",
            "CombinedDuplicationSection",
            "DuplicationReportPayload",
            "DuplicationReport",
        ],
        &[
            ("clone_groups", "code-duplication"),
            ("range_marker_problems", "invalid-suppression-marker"),
            ("stale_suppressions", "stale-suppression"),
        ],
    )?;
    findings(
        defs,
        "GroupedDuplicationFinding",
        &["DuplicationGroup"],
        &[("clone_groups", "code-duplication")],
    )?;
    findings(
        defs,
        "SecurityReportFinding",
        &["SecurityOutput"],
        &[("security_findings", "security")],
    )?;
    Ok(())
}

pub fn project(defs: &mut Definitions) -> Result<(), String> {
    finding_schemas(defs)?;
    let counts = json!({"type":"object","additionalProperties":{"type":"integer","minimum":0}});
    defs.insert(
        "RuleSummary".into(),
        json!({"type":"object","properties":{"by_rule":counts},"required":["by_rule"]}),
    );
    for key in ["RuleSummary", "HealthSummary", "AuditSummary"] {
        require(
            &mut defs[key],
            "total_findings",
            json!({"type":"integer","minimum":0}),
        );
    }
    for key in ["CheckSummary", "HealthSummary", "AuditSummary"] {
        require(&mut defs[key], "by_rule", counts.clone());
    }
    for key in [
        "CombinedOutput",
        "CheckGroupedOutput",
        "ArchitectureGroupedOutput",
        "DuplicationOutput",
        "CombinedDuplicationSection",
        "DuplicationReportPayload",
        "SecurityOutput",
        "FixJsonOutput",
    ] {
        require(&mut defs[key], "summary", reference("RuleSummary"));
        remove(&mut defs[key], "unused_load_data_keys_global_abstain");
    }
    defs["SecuritySummaryOutput"]["not"] = json!({"required":["findings"]});
    defs["Meta"]["properties"]["unused_load_data_keys_global_abstain"] = json!({"type":"boolean"});
    for key in ["CombinedOutput", "CombinedMeta"] {
        rename(&mut defs[key], "check", "dead_code");
    }
    for key in ["AuditOutput", "ReviewBriefWireOutput"] {
        rename(&mut defs[key], "complexity", "health");
    }
    remove(&mut defs["HealthSummary"], "baseline_staleness");
    defs["HealthOutput"]["properties"]["baseline_staleness"] = reference("BaselineStaleness");
    for key in ["CombinedOutput", "AuditOutput", "ReviewBriefWireOutput"] {
        defs[key]["properties"]["baseline_staleness"] =
            json!({"type":"object","additionalProperties":reference("BaselineStaleness")});
    }
    split_check_summary(defs)?;
    defs["ArchitectureOutput"]["properties"]["summary"] = reference("ArchitectureSummary");
    let mut section = defs["CheckOutput"].clone();
    remove(&mut section, "analysis_coverage");
    defs.insert("DeadCodeSection".into(), section);
    defs["CombinedMeta"]["properties"]["architecture"] = reference("Meta");
    for name in ["AuditOutput", "CombinedOutput", "ReviewBriefWireOutput"] {
        defs[name]["properties"]["dead_code"]["anyOf"][0] = reference("DeadCodeSection");
        defs[name]["properties"]["architecture"] = json!({
            "type":"object","properties":{
                "schema_version":{"const":1},
                "total_findings":{"type":"integer","minimum":0},
                "findings":{"type":"array","items":reference("CheckFinding")},
                "summary":reference("ArchitectureSummary")
            },"required":["schema_version","total_findings","findings","summary"]
        });
    }
    shared_architecture_section(defs)?;
    for name in [
        "ImpactReport",
        "SemanticSymbolTrace",
        "SemanticSymbolImpact",
    ] {
        defs.insert(format!("{name}Payload"), defs[name].clone());
    }
    defs["CrossRepoProjectEntry"]["properties"]["report"]["$ref"] =
        json!("#/definitions/ImpactReportPayload");
    for name in ["ExportTrace", "ClassMemberTrace"] {
        defs[name]["properties"]["semantic"]["anyOf"][0] = reference("SemanticSymbolTracePayload");
    }
    defs["TypeAwareMeta"]["properties"]["symbol_traces"]["items"] =
        reference("SemanticSymbolTracePayload");
    defs["TypeAwareMeta"]["properties"]["symbol_impacts"]["items"] =
        reference("SemanticSymbolImpactPayload");
    for name in ["ExportTrace", "ClassMemberTrace", "SemanticSymbolImpact"] {
        defs[name]["properties"]["gate_outcomes"] = reference("GateOutcomes");
    }
    project_reports(defs)?;
    headers(defs);
    project_summaries(defs)
}

/// The `architecture` section of a report without the `dead_code` section also
/// holds the data of the shared analysis. Each of these fields is optional.
fn shared_architecture_section(defs: &mut Definitions) -> Result<(), String> {
    let shared = defs["DeadCodeSection"]["properties"]
        .as_object()
        .ok_or("missing dead-code section properties")?
        .clone();
    // The writer moves these fields to the report root.
    let root = [
        "kind",
        "baseline_staleness",
        "workspace_diagnostics",
        "next_steps",
    ];
    for (envelope, scope, shared_fields) in [
        (
            "CombinedOutput",
            "the combined run",
            "`baseline` and `regression`",
        ),
        ("AuditOutput", "the audit", "`production`"),
    ] {
        let section = &mut defs[envelope]["properties"]["architecture"];
        section["description"] = json!(format!(
            "Architecture section of {scope}. Absent when `skipped` names `architecture`. When `skipped` names `dead-code`, this section also holds the data of the shared analysis, for example {shared_fields}."
        ));
        let properties = section["properties"]
            .as_object_mut()
            .ok_or("missing architecture section properties")?;
        for (key, schema) in &shared {
            if !root.contains(&key.as_str()) {
                properties
                    .entry(key.clone())
                    .or_insert_with(|| schema.clone());
            }
        }
        defs[envelope]["not"] = contradictory_sections();
    }
    Ok(())
}

/// Matches a report whose sections disagree with its `skipped` list: a section
/// that the list names, or one report of the shared analysis without the other
/// one while the list does not name the absent one.
fn contradictory_sections() -> Value {
    let names = |analysis: &str| {
        json!({
            "properties":{"skipped":{"contains":{
                "properties":{"analysis":{"const":analysis}}, "required":["analysis"]
            }}},
            "required":["skipped"]
        })
    };
    let has = |section: &str| json!({"required":[section]});
    let mut cases: Vec<Value> = [
        ("dead_code", "dead-code"),
        ("architecture", "architecture"),
        ("duplication", "duplication"),
        ("health", "health"),
    ]
    .into_iter()
    .map(|(section, analysis)| json!({"allOf":[has(section), names(analysis)]}))
    .collect();
    for (present, absent, analysis) in [
        ("architecture", "dead_code", "dead-code"),
        ("dead_code", "architecture", "architecture"),
    ] {
        cases.push(json!({
            "allOf":[has(present), {"not":{"anyOf":[has(absent), names(analysis)]}}]
        }));
    }
    json!({"anyOf":cases})
}

/// The dead-code and architecture reports each write the counts of their own
/// rules. Move the architecture counts out of `CheckSummary`.
fn split_check_summary(defs: &mut Definitions) -> Result<(), String> {
    let mut architecture = defs["CheckSummary"].clone();
    let keys = fallow_output::ARCHITECTURE_RESULT_KEYS;
    let shared = ["total_findings", "by_rule"];
    architecture["properties"]
        .as_object_mut()
        .ok_or("missing check summary properties")?
        .retain(|key, _| shared.contains(&key.as_str()) || keys.contains(&key.as_str()));
    // The report always writes each architecture count.
    architecture["required"] = json!([&shared[..], keys].concat());
    architecture["description"] = json!(
        "Counts of the architecture rules. The dead-code rules have their counts in `CheckSummary`."
    );
    for key in keys {
        remove(&mut defs["CheckSummary"], key);
    }
    defs.insert("ArchitectureSummary".into(), architecture);
    Ok(())
}

/// A selection containing boundaries keeps the boundary discriminator and
/// can include the other project sections alongside the required listing.
fn project_reports(defs: &mut Definitions) -> Result<(), String> {
    remove(&mut defs["ProjectInfoOutput"], "boundaries");
    let sections = defs["ProjectInfoOutput"]["properties"]
        .as_object()
        .ok_or("missing project sections")?
        .clone();
    for (name, section) in sections {
        if name != "kind" {
            defs["ListBoundariesOutput"]["properties"][name] = section;
        }
    }
    let reports: Vec<_> = super::FALLOW_OUTPUT_VARIANTS
        .iter()
        .filter(|(kind, _, _)| matches!(*kind, "project-info" | "list-boundaries"))
        .map(|(kind, names, description)| {
            super::root_variants::fallow_output_variant_schema(kind, names, description)
        })
        .collect();
    defs.insert("ProjectReport".into(), json!({"oneOf": reports}));
    Ok(())
}

fn counts_schema(mut schema: Value) -> Result<Value, String> {
    let properties = schema["properties"]
        .as_object_mut()
        .ok_or_else(|| "missing report properties".to_owned())?;
    properties.retain(|key, _| fallow_output::wire::SUMMARY_FIELDS.contains(&key.as_str()));
    for (key, name) in [
        ("vital_signs", "VitalSignCounts"),
        ("health", "HealthReportSectionSummary"),
        ("duplication", "CombinedDuplicationSectionSummary"),
        ("dead_code", "DeadCodeCounts"),
        ("coverage_gaps", "CoverageGapCounts"),
        ("runtime_coverage", "RuntimeCoverageCounts"),
        ("retirement", "FlagRetirementCounts"),
        ("diff_risk", "DiffRiskCounts"),
    ] {
        if let Some(block) = properties.get_mut(key) {
            *block = reference(name);
        }
    }
    if let Some(groups) = properties.get_mut("groups") {
        let item = groups["items"]["$ref"]
            .as_str()
            .ok_or("missing group schema")?;
        groups["items"] = json!({"$ref":format!("{item}Summary")});
    }
    if let Some(architecture) = properties.get_mut("architecture") {
        remove(architecture, "findings");
        architecture["properties"]
            .as_object_mut()
            .ok_or("missing architecture section properties")?
            .retain(|key, _| fallow_output::wire::SUMMARY_FIELDS.contains(&key.as_str()));
    }
    if let Some(keys) = schema["required"].as_array_mut() {
        keys.retain(|key| {
            key.as_str()
                .is_some_and(|key| fallow_output::wire::SUMMARY_FIELDS.contains(&key))
        });
    }
    schema["description"] = json!("Counts without individual findings for `--summary`.");
    Ok(schema)
}

fn project_summaries(defs: &mut Definitions) -> Result<(), String> {
    let mut vital_signs = defs["VitalSigns"].clone();
    vital_signs["properties"]
        .as_object_mut()
        .ok_or("missing vital signs")?
        .retain(|key, _| fallow_output::wire::SUMMARY_VITAL_SIGNS.contains(&key.as_str()));
    defs.insert("VitalSignCounts".into(), vital_signs);
    for (name, source) in [
        ("CheckGroupedEntrySummary", "CheckGroupedEntry"),
        ("DuplicationGroupSummary", "DuplicationGroup"),
        ("HealthGroupSummary", "HealthGroup"),
        ("HealthReportSectionSummary", "HealthReportSection"),
        (
            "CombinedDuplicationSectionSummary",
            "CombinedDuplicationSection",
        ),
        ("DeadCodeCounts", "DeadCodeSection"),
    ] {
        let mut section = counts_schema(defs[source].clone())?;
        section["not"] = json!({"required":["findings"]});
        defs.insert(name.to_owned(), section);
    }
    for (name, summary) in [
        ("CoverageGapCounts", "CoverageGapSummary"),
        ("RuntimeCoverageCounts", "RuntimeCoverageSummary"),
        ("FlagRetirementCounts", "RetirementSummary"),
    ] {
        defs.insert(
            name.to_owned(),
            json!({
                "type":"object", "properties":{"summary":reference(summary)}, "required":["summary"]
            }),
        );
    }
    defs.insert("DiffRiskCounts".into(), json!({
        "type":"object", "properties":{"total_findings":{"type":"integer","minimum":0}}, "required":["total_findings"], "not":{"required":["findings"]}
    }));
    for &(name, detail) in super::root_variants::SUMMARY_VARIANTS {
        let mut summary = counts_schema(defs[name].clone())?;
        if detail == "groups" {
            // An empty group list matches the full schema. Only a group without
            // findings distinguishes a summary from a full report.
            summary["properties"]["groups"]["contains"] = json!({"not":{"required":["findings"]}});
        } else if detail.is_empty() {
            // With no sections the full schema already matches. Keep oneOf disjoint.
            let sections = [
                "dead_code",
                "architecture",
                "health",
                "duplication",
                "diff_risk",
            ];
            summary["anyOf"] = Value::Array(
                sections
                    .into_iter()
                    .filter(|key| summary["properties"].get(key).is_some())
                    .map(|key| json!({"required":[key]}))
                    .collect(),
            );
            summary["properties"]["architecture"]["not"] = json!({"required":["findings"]});
        } else {
            summary["not"] = json!({"required":[detail]});
        }
        defs.insert(format!("{name}Summary"), summary);
    }
    Ok(())
}

/// `fallow setup hooks status` prints its document without the report header.
const HEADERLESS_ENVELOPE: &str = "HooksStatusOutput";

fn headers(defs: &mut Definitions) {
    let version = json!({"type":"integer","const":1});
    let protocol = json!({"type":"integer","const":fallow_output::wire::REPORT_PROTOCOL_VERSION});
    let semantic = json!({"type":"object","properties":{"enabled":{"type":"boolean"},"version":{"type":["string","null"]}},"required":["enabled","version"]});
    for name in super::FALLOW_OUTPUT_VARIANTS
        .iter()
        .flat_map(|(_, names, _)| names.iter().copied())
        .filter(|name| *name != HEADERLESS_ENVELOPE)
        .chain(["ErrorOutput", "InfoOutput", "LeanOutput"])
    {
        let Some(schema) = defs.get_mut(name) else {
            continue;
        };
        let version_name = schema
            .pointer("/properties/schema_version/$ref")
            .and_then(Value::as_str)
            .and_then(|s| s.strip_prefix("#/definitions/"))
            .filter(|s| *s != "SchemaVersion")
            .map(str::to_owned);
        require(
            schema,
            "schema_version",
            version_name
                .as_deref()
                .map_or_else(|| version.clone(), reference),
        );
        require(schema, "protocol_version", protocol.clone());
        require(schema, "type_aware", semantic.clone());
        require(
            schema,
            "exit_code",
            json!({"type":"integer","minimum":0,"maximum":255}),
        );
        if let Some(key) = version_name {
            let declared = defs.get(&key).and_then(|schema| schema["const"].as_u64());
            defs.insert(key, json!({"type":"integer","const":declared.unwrap_or(1)}));
        }
    }
    if let Some(info) = defs.get_mut("InfoOutput") {
        require(info, "exit_code", json!({"type":"integer","const":0}));
    }
}
