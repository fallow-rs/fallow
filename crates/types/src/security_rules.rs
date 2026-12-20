//! Security vocabulary shared with the v3 config migrator.
use crate::rules::{Rule, RuleSurface, rule_group};

/// Catalogue checks, including explicit opt-ins.
pub const SECURITY_SINKS_GROUP: &str = "security-sinks";
/// Client graph checks.
pub const SERVER_LEAKS_GROUP: &str = "server-leaks";

/// A v3 category filter matched sink codes only.
pub fn is_security_sink_code(name: &str) -> bool {
    Rule::from_code(name)
        .is_some_and(|rule| rule_group(SECURITY_SINKS_GROUP).is_some_and(|set| set.contains(rule)))
}

/// Valid selectors for security candidates.
pub fn is_v4_security_rule_name(name: &str) -> bool {
    RuleSurface::Security.names().any(|(key, _)| key == name)
}
