use std::sync::LazyLock;

use fallow_config::RulesConfig;

static DEFAULT_RULE_SEVERITIES: LazyLock<serde_json::Value> = LazyLock::new(|| {
    serde_json::to_value(RulesConfig::default())
        .unwrap_or_else(|_| serde_json::Value::Object(serde_json::Map::new()))
});

/// Default rule severities for `fallow schema` and the MCP finding resource.
/// Each config key maps to its severity. If serialization fails, the
/// result is an empty object.
#[must_use]
pub fn default_rule_severities() -> serde_json::Value {
    DEFAULT_RULE_SEVERITIES.clone()
}

/// Whether `key` names a `rules.*` config field (a kebab-case key of
/// [`default_rule_severities`]).
#[must_use]
pub fn is_rule_severity_key(key: &str) -> bool {
    DEFAULT_RULE_SEVERITIES
        .get(key)
        .is_some_and(serde_json::Value::is_string)
}
