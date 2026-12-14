//! JSON Schema documents and zero-config rule defaults, re-exported from
//! `fallow-config` for embedders that must not depend on the config crate
//! directly (the MCP server's `fallow://schema/*` and `fallow://issue-types`
//! resources). Each function returns the exact document the matching CLI
//! command prints (`fallow schema config`, `fallow schema plugin`,
//! `fallow schema rule-pack`), so a cached resource and a CLI dump agree.

use std::sync::LazyLock;

use fallow_config::{ExternalPluginDef, FallowConfig, RulePackDef, RulesConfig};

/// `RulesConfig::default()` serialized once; the struct is compile-time
/// constant, so the map never changes within a process.
static DEFAULT_RULE_SEVERITIES: LazyLock<serde_json::Value> = LazyLock::new(|| {
    serde_json::to_value(RulesConfig::default())
        .unwrap_or_else(|_| serde_json::Value::Object(serde_json::Map::new()))
});

/// JSON Schema of the fallow config file (`fallow schema config`).
#[must_use]
pub fn config_schema() -> serde_json::Value {
    FallowConfig::json_schema()
}

/// JSON Schema of a user-authored external plugin (`fallow schema plugin`).
#[must_use]
pub fn plugin_schema() -> serde_json::Value {
    ExternalPluginDef::json_schema()
}

/// JSON Schema of a declarative rule pack (`fallow schema rule-pack`).
#[must_use]
pub fn rule_pack_schema() -> serde_json::Value {
    RulePackDef::json_schema()
}

/// Committed copy of the derived snapshot schema. The copy keeps the `schema`
/// feature (and its `JsonSchema` derives) out of embedders such as the MCP
/// server. `fallow-schema-emit --similar-code-snapshot` regenerates it, and
/// the schema-emit drift test compares it with the derive.
const SIMILAR_CODE_SNAPSHOT_SCHEMA_JSON: &str =
    include_str!("../similar-code-snapshot-schema.json");

static SIMILAR_CODE_SNAPSHOT_SCHEMA: LazyLock<serde_json::Value> = LazyLock::new(|| {
    serde_json::from_str(SIMILAR_CODE_SNAPSHOT_SCHEMA_JSON)
        .unwrap_or_else(|_| serde_json::Value::Object(serde_json::Map::new()))
});

/// JSON Schema of the `inspect_similar_code` candidate snapshot handoff, the
/// object `find_similar_code` hands back and `inspect` reads from stdin.
#[must_use]
pub fn similar_code_snapshot_schema() -> serde_json::Value {
    SIMILAR_CODE_SNAPSHOT_SCHEMA.clone()
}

/// The zero-config `rules.*` severities as a flat JSON object keyed by config
/// key (`unused-exports`, `security-sink`, ...), serialized once from
/// `RulesConfig::default()`. This is the single source of default severities
/// for `fallow schema` and the MCP issue-type resource. Infallible in
/// practice (a flat struct of `Severity` enums); the empty-object fallback
/// keeps callers panic-free and simply yields no default severity if
/// serialization ever changed shape.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schemas_are_json_objects_with_properties() {
        for (label, schema) in [
            ("config", config_schema()),
            ("plugin", plugin_schema()),
            ("rule-pack", rule_pack_schema()),
        ] {
            assert!(
                schema
                    .get("properties")
                    .is_some_and(serde_json::Value::is_object),
                "{label} schema must be an object schema with properties"
            );
        }
    }

    #[test]
    fn default_severities_are_keyed_by_config_key() {
        let defaults = default_rule_severities();
        assert_eq!(defaults["unused-exports"], "error");
        assert_eq!(defaults["security-sink"], "off");
        assert!(
            defaults.get("unused_exports").is_none(),
            "keys are kebab-case"
        );
        assert!(is_rule_severity_key("coverage-gaps"));
        assert!(!is_rule_severity_key("code-duplication"));
    }
}

#[cfg(test)]
mod precision {
    use crate::explain::{all_rules, bare_rule_id, rule_command, rule_severity_key};
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Ledger {
        rows: Vec<Measurement>,
    }

    #[derive(Deserialize)]
    struct Measurement {
        rule: String,
        command: String,
        args: Vec<String>,
        projects: Vec<Project>,
    }

    #[derive(Deserialize)]
    struct Project {
        findings: u32,
        real: u32,
        noise: u32,
    }

    fn check_precision(ledger: &Ledger, command: &str, rule: &str, args: &[&str]) {
        let measurement = |source: &str| {
            ledger
                .rows
                .iter()
                .find(|row| row.command == source && row.rule == rule && row.args == args)
        };
        // The v3 ledger records architecture rules under the command that measured them.
        let row = measurement(command)
            .or_else(|| {
                if command == "architecture" {
                    measurement("dead-code")
                } else {
                    None
                }
            })
            .unwrap_or_else(|| panic!("No measurement for {command} {args:?} {rule}"));
        let mut judged = 0;
        let mut findings = 0;
        let mut estimated_real = 0.0;
        for project in row.projects.iter().filter(|p| p.findings > 0) {
            let count = project.real + project.noise;
            assert!(count > 0, "{rule} has a project with no verdict");
            judged += count;
            findings += project.findings;
            estimated_real +=
                f64::from(project.findings) * f64::from(project.real) / f64::from(count);
        }
        let precision = estimated_real / f64::from(findings);
        assert!(
            judged >= 30 && precision >= 0.80,
            "{rule} {args:?} needs 30 judged samples and 80% weighted precision, got {judged} and {precision:.4}"
        );
    }

    #[test]
    fn default_errors_meet_the_precision_floor() {
        let ledger: Ledger =
            serde_json::from_str(include_str!("../../../benchmarks/rule-precision.json"))
                .expect("precision ledger");
        let defaults = super::default_rule_severities();
        for (key, severity) in defaults.as_object().expect("rule defaults") {
            if severity != "error" {
                continue;
            }
            let mut rules = all_rules()
                .filter(|rule| rule_severity_key(rule) == Some(key))
                .peekable();
            assert!(rules.peek().is_some(), "No rule for rules.{key}");
            for rule in rules {
                check_precision(&ledger, rule_command(rule), bare_rule_id(rule), &[]);
            }
        }
        check_precision(
            &ledger,
            "dead-code",
            "unused-class-member",
            &["--type-aware"],
        );
    }
}
