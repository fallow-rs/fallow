//! The definitions of the setup, config, license, cloud and telemetry reports.
//!
//! These definitions follow the serialize contract of each Rust type. A field
//! that the command always prints is required, also when its value can be
//! `null`. A field that `skip_serializing_if` can omit is optional and is
//! never `null`.

use fallow_output::{
    AgentSetupOutput, AgentStatusOutput, AuditCachePruneOutput, AuditCacheRemoveOutput,
    BaselinesPruneOutput, CacheStatusOutput, CloudLoginOutput, CloudLogoutOutput,
    ConfigFilesOutput, FeedbackOutput, HooksActionOutput, HooksStatusOutput, LicenseStatusOutput,
    MigrateV4Output, PluginCheckOutput, RecommendationOutput, ResolvedRunView, RulePackInitOutput,
    RulePackListOutput, RulePackTestOutput, TelemetryInspectExampleOutput, TelemetryInspectOutput,
    TelemetrySettingOutput, TelemetryStatusOutput,
};
use fallow_types::guard::GuardReport;
use schemars::generate::SchemaSettings;
use serde_json::{Map, Value};

/// Derive each report and the types that only these reports contain. `analysis`
/// holds the definitions of the analysis envelopes.
pub fn setup_report_definitions(analysis: &Map<String, Value>) -> Map<String, Value> {
    let mut generator = SchemaSettings::draft07().for_serialize().into_generator();
    macro_rules! register {
        ($($report:ty),+ $(,)?) => {
            $(let _ = generator.subschema_for::<$report>();)+
        };
    }
    register!(
        AgentSetupOutput,
        AgentStatusOutput,
        HooksStatusOutput,
        HooksActionOutput,
        RecommendationOutput,
        CacheStatusOutput,
        AuditCacheRemoveOutput,
        AuditCachePruneOutput,
        BaselinesPruneOutput,
        PluginCheckOutput,
        RulePackInitOutput,
        RulePackListOutput,
        RulePackTestOutput<'static>,
        ConfigFilesOutput,
        ResolvedRunView,
        GuardReport,
        MigrateV4Output,
        LicenseStatusOutput,
        CloudLoginOutput,
        CloudLogoutOutput,
        TelemetryStatusOutput,
        TelemetrySettingOutput,
        TelemetryInspectOutput,
        TelemetryInspectExampleOutput<Map<String, Value>>,
        FeedbackOutput,
    );
    let mut definitions = generator.take_definitions(true);
    definitions.retain(|name, _| !analysis.contains_key(name));
    for schema in definitions.values_mut() {
        reject_null_in_optional_properties(schema);
    }
    definitions
}

/// An optional property of a serialized type is absent, not `null`.
fn reject_null_in_optional_properties(schema: &mut Value) {
    let required: Vec<String> = schema
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) else {
        return;
    };
    for (name, property) in properties {
        if !required.contains(name) {
            remove_null(property);
        }
    }
}

fn remove_null(property: &mut Value) {
    let Some(property) = property.as_object_mut() else {
        return;
    };
    if let Some(Value::Array(types)) = property.get_mut("type") {
        types.retain(|name| name != "null");
        if let [only] = types.as_slice() {
            let only = only.clone();
            property.insert("type".to_string(), only);
        }
    }
    if let Some(Value::Array(branches)) = property.get_mut("anyOf") {
        branches.retain(|branch| branch.get("type").is_none_or(|name| name != "null"));
        if let [Value::Object(only)] = branches.as_slice() {
            let only = only.clone();
            property.remove("anyOf");
            property.extend(only);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A skipped field is never `null` on the wire. The committed schema must
    /// say so for each field of these reports.
    #[test]
    fn an_optional_property_of_a_setup_report_is_never_null() {
        let committed: Value =
            serde_json::from_str(super::super::COMMITTED_SCHEMA).expect("committed schema parses");
        let mut generator = SchemaSettings::draft07().into_generator();
        super::super::register_analysis_envelopes(&mut generator);
        let reports = setup_report_definitions(generator.definitions());
        assert!(reports.contains_key("LicenseStatusOutput"));
        let mut optional = 0;
        for name in reports.keys() {
            let schema = &committed["definitions"][name];
            let required: Vec<&str> = schema["required"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            for (field, property) in schema["properties"].as_object().into_iter().flatten() {
                if required.contains(&field.as_str()) {
                    continue;
                }
                optional += 1;
                let text = property.to_string();
                assert!(
                    !text.contains("\"null\"")
                        && !text.contains(":null")
                        && !text.contains("null]"),
                    "`{name}.{field}` is optional, so it must not allow `null`: {text}"
                );
            }
        }
        assert!(optional > 0, "the reports have optional fields");
    }
}
