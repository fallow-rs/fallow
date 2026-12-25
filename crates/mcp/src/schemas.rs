//! JSON schemas for the MCP resources.

use std::sync::LazyLock;

use fallow_config::{ExternalPluginDef, FallowConfig, RulePackDef};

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

/// Schema for the snapshot that the `find` and `inspect` actions of
/// `similar_code` share.
#[must_use]
pub fn similar_code_snapshot_schema() -> serde_json::Value {
    SIMILAR_CODE_SNAPSHOT_SCHEMA.clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use fallow_output::explain::{default_rule_severities, is_rule_severity_key};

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
        assert_eq!(defaults["unused-export"], "error");
        assert_eq!(defaults["sql-injection"], "warn");
        assert!(
            defaults.get("unused_exports").is_none(),
            "keys are kebab-case"
        );
        assert!(is_rule_severity_key("untested-file"));
        assert_eq!(defaults["code-duplication"], "warn");
    }
}

#[cfg(test)]
mod precision {
    use fallow_output::explain::{all_rules, bare_rule_id, rule_command};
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

    /// Default errors without a precision measurement, each with the reason.
    /// The floor stops a rule that guesses what the user wants from failing a
    /// job. A rule that reports only what the config forbids does not guess.
    const FLOOR_EXCEPTIONS: [(&str, &str); 3] = [
        ("boundary-violation", USER_DECLARES_THE_RULE),
        ("boundary-coverage", USER_DECLARES_THE_RULE),
        ("boundary-call-violation", USER_DECLARES_THE_RULE),
    ];
    const USER_DECLARES_THE_RULE: &str =
        "the user declares the rule: it reports nothing without `boundaries` in the config";

    #[test]
    fn default_errors_meet_the_precision_floor() {
        let ledger: Ledger =
            serde_json::from_str(include_str!("../../../benchmarks/rule-precision.json"))
                .expect("precision ledger");
        let defaults = fallow_output::explain::default_rule_severities();
        for (key, severity) in defaults.as_object().expect("rule defaults") {
            if severity != "error" || FLOOR_EXCEPTIONS.iter().any(|(rule, _)| rule == key) {
                continue;
            }
            let mut rules = all_rules()
                .filter(|rule| bare_rule_id(rule) == key)
                .peekable();
            assert!(rules.peek().is_some(), "No rule for rules.{key}");
            for rule in rules {
                check_precision(&ledger, rule_command(rule), bare_rule_id(rule), &[]);
            }
        }
        for (rule, reason) in FLOOR_EXCEPTIONS {
            assert_eq!(
                defaults[rule], "error",
                "{rule} needs no exception ({reason})"
            );
        }
        check_precision(
            &ledger,
            "dead-code",
            "unused-class-member",
            &["--type-aware"],
        );
    }
}
