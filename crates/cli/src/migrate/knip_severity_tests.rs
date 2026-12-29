use serde_json::{Map, Value};

use super::knip::migrate_knip;
use super::knip_fields::error_rules_with_warn_default;

/// The fallow rules that a knip issue type maps to and that default to `warn`.
const WARN_DEFAULT_RULES: [&str; 11] = [
    "unused-file",
    "unused-dev-dependency",
    "unused-enum-member",
    "unused-class-member",
    "unused-namespace-member",
    "unlisted-binary",
    "unresolved-import",
    "duplicate-export",
    "duplicate-export-alias",
    "unused-catalog-entry",
    "unresolved-catalog-reference",
];

fn migrated_rules(knip: &str) -> Map<String, Value> {
    let knip: Value = serde_json::from_str(knip).unwrap();
    let mut config = Map::new();
    let mut warnings = Vec::new();
    migrate_knip(&knip, &mut config, &mut warnings);
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
    config
        .get("rules")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

#[test]
fn include_dependencies_keeps_dev_dependencies_on() {
    let rules = migrated_rules(r#"{"include": ["files", "dependencies"]}"#);

    assert_eq!(rules.get("unused-dev-dependency").unwrap(), "error");
    assert!(!rules.contains_key("unused-dependency"));
    assert_eq!(rules.get("unused-export").unwrap(), "off");
}

#[test]
fn include_without_dependencies_turns_dev_dependencies_off() {
    let rules = migrated_rules(r#"{"include": ["files"]}"#);

    assert_eq!(rules.get("unused-dev-dependency").unwrap(), "off");
    assert_eq!(rules.get("unused-dependency").unwrap(), "off");
}

#[test]
fn exclude_dependencies_turns_dev_dependencies_off() {
    let rules = migrated_rules(r#"{"exclude": ["dependencies"]}"#);

    assert_eq!(rules.get("unused-dependency").unwrap(), "off");
    assert_eq!(rules.get("unused-dev-dependency").unwrap(), "off");
}

#[test]
fn config_without_rules_keeps_error_severity() {
    let rules = migrated_rules(r#"{"entry": ["index.ts"]}"#);

    assert_default_severities(&rules);
}

pub(super) fn assert_default_severities(rules: &Map<String, Value>) {
    for rule in WARN_DEFAULT_RULES {
        assert_eq!(rules.get(rule).unwrap(), "error", "{rule}");
    }
    assert_eq!(rules.len(), WARN_DEFAULT_RULES.len(), "{rules:?}");
}

#[test]
fn explicit_severity_of_the_source_config_wins() {
    let rules = migrated_rules(
        r#"{"rules": {"devDependencies": "warn", "binaries": "off", "files": "warn"}}"#,
    );

    assert_eq!(rules.get("unused-dev-dependency").unwrap(), "warn");
    assert_eq!(rules.get("unlisted-binary").unwrap(), "off");
    assert_eq!(rules.get("unused-file").unwrap(), "warn");
    assert_eq!(rules.get("unused-namespace-member").unwrap(), "error");
    assert_eq!(rules.get("duplicate-export-alias").unwrap(), "error");
}

#[test]
fn excluded_issue_types_stay_off() {
    let rules = migrated_rules(r#"{"exclude": ["devDependencies", "duplicates"]}"#);

    assert_eq!(rules.get("unused-dev-dependency").unwrap(), "off");
    assert_eq!(rules.get("duplicate-export-alias").unwrap(), "off");
    assert_eq!(rules.get("unlisted-binary").unwrap(), "error");
}

#[test]
fn non_object_config_gets_no_rules() {
    let mut config = Map::new();
    let mut warnings = Vec::new();
    migrate_knip(&Value::from(42), &mut config, &mut warnings);

    assert!(!config.contains_key("rules"));
}

#[test]
fn note_lists_the_error_rules_that_default_to_warn() {
    let config = serde_json::json!({"rules": {
        "unused-file": "error",
        "unused-dev-dependency": "error",
        "unlisted-binary": "warn",
        "duplicate-export-alias": "error",
    }});

    assert_eq!(
        error_rules_with_warn_default(&config),
        [
            "unused-file",
            "unused-dev-dependency",
            "duplicate-export-alias"
        ]
    );
    assert!(error_rules_with_warn_default(&serde_json::json!({})).is_empty());
}

#[test]
fn migrated_rules_parse_as_fallow_config() {
    let rules = migrated_rules(r#"{"entry": ["index.ts"]}"#);
    let parsed: fallow_config::RulesConfig = serde_json::from_value(Value::Object(rules)).unwrap();

    assert_eq!(
        parsed.unused_dev_dependencies,
        fallow_config::Severity::Error
    );
    assert_eq!(
        parsed.unused_optional_dependencies,
        fallow_config::Severity::Warn
    );
}

#[test]
fn include_with_only_add_on_types_keeps_the_default_rules() {
    for types in [
        r#"["nsExports"]"#,
        r#"["nsTypes"]"#,
        r#"["nsExports", "nsTypes"]"#,
        r#"["classMembers"]"#,
        r#"["classMembers", "nsExports"]"#,
    ] {
        assert_default_severities(&migrated_rules(&format!(r#"{{"include": {types}}}"#)));
    }
}

#[test]
fn include_with_a_default_type_stays_selective() {
    let rules = migrated_rules(r#"{"include": ["nsExports", "exports"]}"#);
    assert_eq!(rules["unused-file"], "off");
    assert!(!rules.contains_key("unused-export"));

    let mut config = Map::new();
    migrate_knip(
        &serde_json::json!({"include": ["cycles"]}),
        &mut config,
        &mut Vec::new(),
    );
    assert_eq!(config["rules"]["unused-file"], "off");
}

#[test]
fn an_excluded_type_stays_off_next_to_an_add_on_type() {
    let mut config = Map::new();
    let mut warnings = Vec::new();
    migrate_knip(
        &serde_json::json!({"include": ["nsExports"], "exclude": ["exports", "files"]}),
        &mut config,
        &mut warnings,
    );
    let rules = config["rules"].as_object().unwrap();
    assert_eq!(rules["unused-export"], "off");
    assert_eq!(rules["unused-file"], "off");
    assert!(!rules.contains_key("unused-dependency"));
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].field, "include.nsExports");
}
