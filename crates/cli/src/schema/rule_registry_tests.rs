//! Tests that the finding registry rows agree with what the commands do.

use clap::CommandFactory;
use fallow_types::rules::RULES;
use rustc_hash::FxHashSet;

use super::build_cli_schema;
use crate::Cli;

fn schema() -> serde_json::Value {
    build_cli_schema(&Cli::command())
}

/// Collect every `--long` flag of a subcommand from live clap state.
fn subcommand_flags(name: &str) -> FxHashSet<String> {
    let cmd = Cli::command();
    let sub = cmd
        .find_subcommand(name)
        .unwrap_or_else(|| panic!("no subcommand named {name}"));
    sub.get_arguments()
        .filter_map(|a| a.get_long().map(|l| format!("--{l}")))
        .collect()
}

fn finding_row(id: &str) -> serde_json::Value {
    let schema = build_cli_schema(&Cli::command());
    schema["rules"]
        .as_array()
        .expect("rules array")
        .iter()
        .find(|row| row["id"] == id)
        .unwrap_or_else(|| panic!("no rules row for {id}"))
        .clone()
}

/// The catalog detector reads a `#` comment above a `pnpm-workspace.yaml`
/// entry, so the row is suppressible with that YAML comment.
#[test]
fn unused_catalog_entry_row_gives_the_yaml_suppression_comment() {
    let row = finding_row("unused-catalog-entry");
    assert_eq!(row["suppressible"], true, "{row}");
    assert_eq!(
        row["suppress_comment"], "# fallow-ignore-next-line unused-catalog-entry",
        "{row}"
    );
}

#[test]
fn manifest_names_select_exactly_one_rule() {
    use fallow_types::rules::{RuleSet, resolve_rule_names};
    let schema = schema();
    assert!(schema.get("issue_types").is_none());
    let rows = schema["rules"].as_array().unwrap();
    let dead_code = subcommand_flags("dead-code");
    let architecture = subcommand_flags("architecture");
    for flags in [&dead_code, &architecture] {
        assert!(flags.contains("--only-rules") && flags.contains("--skip-rules"));
    }
    for row in rows {
        for removed in ["aliases", "config_key", "filter_flag", "select"] {
            assert!(row.get(removed).is_none(), "{removed} in {row}");
        }
    }
    for rule in &RULES {
        let Some(surface) = rule.surface() else {
            continue;
        };
        let row = rows
            .iter()
            .find(|row| row["id"] == rule.code)
            .expect(rule.code);
        assert_eq!(row["only_rules"], rule.code);
        assert_eq!(
            resolve_rule_names([rule.code], surface).unwrap(),
            RuleSet::empty().with(rule.rule)
        );
    }
}

#[test]
fn migration_v4_defaults_match_the_rule_registry() {
    let snapshot: serde_json::Value =
        serde_json::from_str(include_str!("../migrate/v4/v4-defaults.json")).unwrap();
    let defaults: serde_json::Value = super::rules_schema()
        .into_iter()
        .filter(|row| row["default_severity"].is_string())
        .map(|row| {
            (
                row["id"].as_str().unwrap().to_owned(),
                row["default_severity"].clone(),
            )
        })
        .collect();
    assert_eq!(snapshot, defaults);
}
