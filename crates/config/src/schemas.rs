//! The contract generator enables `schema` to derive the documents from Rust.
//! Default builds read the documents that ship with this crate.

use crate::{ExternalPluginDef, FallowConfig, RulePackDef};
use serde_json::Value;

impl FallowConfig {
    /// Return the JSON Schema for the configuration file.
    #[must_use]
    pub fn json_schema() -> Value {
        #[cfg(feature = "schema")]
        let schema = serde_json::to_value(schemars::schema_for!(Self));
        #[cfg(not(feature = "schema"))]
        let schema = serde_json::from_str(include_str!("../schemas/schema.json"));
        schema.unwrap_or_default()
    }
}

impl ExternalPluginDef {
    /// Return the JSON Schema for an external plugin.
    #[must_use]
    pub fn json_schema() -> Value {
        #[cfg(feature = "schema")]
        let schema = serde_json::to_value(schemars::schema_for!(Self));
        #[cfg(not(feature = "schema"))]
        let schema = serde_json::from_str(include_str!("../schemas/plugin-schema.json"));
        schema.unwrap_or_default()
    }
}

impl RulePackDef {
    /// Return the JSON Schema for a rule pack.
    #[must_use]
    pub fn json_schema() -> Value {
        #[cfg(feature = "schema")]
        let schema = serde_json::to_value(schemars::schema_for!(Self));
        #[cfg(not(feature = "schema"))]
        let schema = serde_json::from_str(include_str!("../schemas/rule-pack-schema.json"));
        schema.unwrap_or_default()
    }
}

#[cfg(all(test, feature = "schema"))]
#[test]
fn packaged_schemas_match_the_rust_types() {
    for (name, embedded, derived) in [
        (
            "config",
            include_str!("../schemas/schema.json"),
            FallowConfig::json_schema(),
        ),
        (
            "plugin",
            include_str!("../schemas/plugin-schema.json"),
            ExternalPluginDef::json_schema(),
        ),
        (
            "rule pack",
            include_str!("../schemas/rule-pack-schema.json"),
            RulePackDef::json_schema(),
        ),
    ] {
        let packaged: Value = serde_json::from_str(embedded).unwrap();
        assert_eq!(
            packaged.to_string(),
            derived.to_string(),
            "Run `npm run generate:contracts` to update the {name} schema."
        );
    }
}
