use serde_json::Value;

use super::knip_cycles::migrate_cycles;
use super::knip_fields::{
    keep_error_severity, migrate_exclude, migrate_ignore, migrate_ignore_binaries,
    migrate_ignore_deps, migrate_ignore_exports_used_in_file, migrate_ignore_unresolved,
    migrate_ignore_workspaces, migrate_include, migrate_rules, warn_unhandled_root_keys,
    warn_unmappable_fields,
};
use super::knip_scoped::{
    KnipScope, WorkspaceMigration, config_marks_production_entry, migrate_entry,
    migrate_ignore_issues, migrate_project, migrate_workspaces,
};
#[cfg(test)]
use super::knip_tables::KNIP_RULE_MAP;
use super::{MigrationWarning, string_or_array};

type JsonMap = serde_json::Map<String, Value>;

pub(super) fn migrate_knip(
    knip: &Value,
    config: &mut JsonMap,
    warnings: &mut Vec<MigrationWarning>,
) {
    let Some(obj) = knip.as_object() else {
        warnings.push(MigrationWarning {
            source: "knip",
            field: "(root)".to_string(),
            message: "expected an object, got something else".to_string(),
            suggestion: None,
        });
        return;
    };

    let root = KnipScope::root();
    let ignored_workspaces = obj
        .get("ignoreWorkspaces")
        .map_or_else(fallow_config::IgnoreWorkspacesMatcher::empty, |value| {
            migrate_ignore_workspaces(value, config, warnings)
        });
    let production_split = config_marks_production_entry(obj, &ignored_workspaces);
    if let Some(value) = obj.get("entry") {
        migrate_entry(value, &root, production_split, config, warnings);
    }

    if let Some(value) = obj.get("ignore") {
        migrate_ignore(value, &root, config, warnings);
    }

    if let Some(value) = obj.get("project") {
        migrate_project(value, &root, config, warnings);
    }

    if let Some(ignore_deps_val) = obj.get("ignoreDependencies") {
        migrate_ignore_deps(ignore_deps_val, "ignoreDependencies", config, warnings);
    }

    if let Some(value) = obj.get("ignoreBinaries") {
        migrate_ignore_binaries(value, "ignoreBinaries", config, warnings);
    }

    if let Some(value) = obj.get("ignoreUnresolved") {
        migrate_ignore_unresolved(value, "ignoreUnresolved", config, warnings);
    }

    if let Some(value) = obj.get("ignoreExportsUsedInFile") {
        migrate_ignore_exports_used_in_file(value, config, warnings);
    }

    let included = obj.get("include").map_or_default(string_or_array);
    if let Some(value) = obj.get("cycles") {
        migrate_cycles(value, config, warnings);
    } else if included.iter().any(|name| name == "cycles") {
        migrate_cycles(&Value::Object(JsonMap::new()), config, warnings);
    }

    if let Some(rules_val) = obj.get("rules") {
        migrate_rules(rules_val, config, warnings);
    }

    if let Some(exclude_val) = obj.get("exclude") {
        let excluded = string_or_array(exclude_val);
        if !excluded.is_empty() {
            migrate_exclude(&excluded, config, warnings);
        }
    }

    if !included.is_empty() {
        migrate_include(&included, config, warnings);
    }

    keep_error_severity(config);

    // `ignoreIssues` reads the migrated `rules`, so it runs after them.
    if let Some(value) = obj.get("ignoreIssues") {
        migrate_ignore_issues(value, &root, config, warnings);
    }

    let include_entry_exports = migrate_include_entry_exports(obj, config, warnings);

    warn_unmappable_fields(obj, warnings);

    warn_unhandled_root_keys(obj, warnings);

    if let Some(workspaces) = obj.get("workspaces") {
        let migration = WorkspaceMigration {
            root_include_entry_exports: include_entry_exports,
            production_split,
            ignored_workspaces: &ignored_workspaces,
        };
        migrate_workspaces(workspaces, &migration, config, warnings);
    }
}

/// Migrate the root `includeEntryExports` flag and return its effective value.
fn migrate_include_entry_exports(
    obj: &JsonMap,
    config: &mut JsonMap,
    warnings: &mut Vec<MigrationWarning>,
) -> bool {
    let Some(value) = obj.get("includeEntryExports") else {
        return false;
    };
    match value.as_bool() {
        Some(true) => {
            config.insert("includeEntryExports".to_string(), Value::Bool(true));
            true
        }
        Some(false) => false,
        None => {
            warnings.push(MigrationWarning {
                source: "knip",
                field: "includeEntryExports".to_string(),
                message: "expected a boolean; not migrated".to_string(),
                suggestion: None,
            });
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_config() -> serde_json::Map<String, serde_json::Value> {
        serde_json::Map::new()
    }

    /// Assert that `config` holds only the `rules` that keep the knip default
    /// severity, so the migration wrote nothing from the fields of the config.
    fn assert_only_default_severity(config: &serde_json::Map<String, serde_json::Value>) {
        assert_eq!(config.keys().collect::<Vec<_>>(), ["rules"], "{config:?}");
        super::super::knip_severity_tests::assert_default_severities(
            config["rules"].as_object().unwrap(),
        );
    }

    #[test]
    fn migrate_minimal_knip_json() {
        let knip: serde_json::Value =
            serde_json::from_str(r#"{"entry": ["src/index.ts"]}"#).unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(
            config.get("entry").unwrap(),
            &serde_json::json!(["src/index.ts"])
        );
        assert!(warnings.is_empty());
    }

    #[test]
    fn migrate_knip_ignore_exports_used_in_file_bool() {
        let knip: serde_json::Value =
            serde_json::from_str(r#"{"ignoreExportsUsedInFile": true}"#).unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(
            config.get("ignoreExportsUsedInFile").unwrap(),
            &serde_json::json!(true)
        );
        assert!(warnings.is_empty());
    }

    #[test]
    fn migrate_knip_ignore_exports_used_in_file_kind_form() {
        let knip: serde_json::Value = serde_json::from_str(
            r#"{"ignoreExportsUsedInFile": {"type": true, "interface": true}}"#,
        )
        .unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(
            config.get("ignoreExportsUsedInFile").unwrap(),
            &serde_json::json!({"type": true, "interface": true})
        );
        assert!(warnings.is_empty());
    }

    #[test]
    fn migrate_knip_value_export_kinds() {
        for (kinds, expected, warning) in [
            (
                serde_json::json!({"class": true, "enum": true, "function": true, "variable": true, "type": true}),
                serde_json::json!({"type": true, "unusedExports": true}),
                None,
            ),
            (
                serde_json::json!({"function": true, "class": true}),
                Value::Null,
                Some("class, function"),
            ),
            (
                serde_json::json!({"member": true, "type": true}),
                serde_json::json!({"type": true}),
                Some("member"),
            ),
            (
                serde_json::json!({"function": false, "member": false}),
                Value::Null,
                None,
            ),
        ] {
            let mut config = empty_config();
            let mut warnings = Vec::new();
            migrate_knip(
                &serde_json::json!({"ignoreExportsUsedInFile": kinds}),
                &mut config,
                &mut warnings,
            );
            assert_eq!(
                config.get("ignoreExportsUsedInFile"),
                (!expected.is_null()).then_some(&expected),
                "{kinds}"
            );
            if let Some(text) = warning {
                assert_eq!(warning_fields(&warnings), ["ignoreExportsUsedInFile"]);
                assert!(warnings[0].message.contains(text), "{warnings:?}");
            } else {
                assert!(warnings.is_empty(), "{warnings:?}");
            }
        }
    }

    #[test]
    fn migrate_knip_included_cycles_ignore_lazy_imports() {
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(
            &serde_json::json!({"include":["cycles"]}),
            &mut config,
            &mut warnings,
        );
        assert_eq!(
            config["circularDependencies"],
            serde_json::json!({"ignoreLazyImports":true})
        );
        assert_eq!(warning_fields(&warnings), ["cycles.dynamicImports"]);

        let mut config = empty_config();
        migrate_knip(
            &serde_json::json!({"entry":["a.ts"]}),
            &mut config,
            &mut Vec::new(),
        );
        assert!(!config.contains_key("circularDependencies"));
    }

    #[test]
    fn migrate_knip_cycles_allow_becomes_circular_dependencies_allow() {
        let knip: serde_json::Value = serde_json::from_str(
            r#"{"cycles": {"allow": [["src/a.ts", "src/b.ts"]]}, "rules": {"cycles": "warn"}}"#,
        )
        .unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(warning_fields(&warnings), ["cycles.dynamicImports"]);
        assert_eq!(
            config["circularDependencies"],
            serde_json::json!({"allow": [["src/a.ts", "src/b.ts"]], "ignoreLazyImports": true})
        );
        assert_eq!(config["rules"]["circular-dependency"], "warn");
    }

    #[test]
    fn migrate_knip_entry_string() {
        let knip: serde_json::Value = serde_json::from_str(r#"{"entry": "src/index.ts"}"#).unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(
            config.get("entry").unwrap(),
            &serde_json::json!(["src/index.ts"])
        );
    }

    /// Knip reports unused pnpm catalog entries (`catalog`) and unresolved
    /// `catalog:` references (`catalogReferences`). Fallow has a rule for
    /// each, so the severities carry over.
    #[test]
    fn migrate_knip_rules_map_catalog_issue_types() {
        let knip: serde_json::Value =
            serde_json::from_str(r#"{"rules": {"catalog": "warn", "catalogReferences": "off"}}"#)
                .unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        let rules = config.get("rules").unwrap().as_object().unwrap();
        assert_eq!(rules.get("unused-catalog-entry").unwrap(), "warn");
        assert_eq!(rules.get("unresolved-catalog-reference").unwrap(), "off");
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    /// `unused-catalog-entry` is a project-level rule: fallow ignores a
    /// per-file override of it. A file-scoped `catalog` in `ignoreIssues`
    /// therefore gets a warning, not an override that does nothing.
    /// `unresolved-catalog-reference` is reported per `package.json` file,
    /// so a file override of it stays.
    #[test]
    fn migrate_knip_ignore_issues_catalog_warns_instead_of_override() {
        let knip: serde_json::Value = serde_json::from_str(
            r#"{"ignoreIssues": {"pnpm-workspace.yaml": ["catalog"], "apps/*/package.json": ["catalogReferences"]}}"#,
        )
        .unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        let overrides = config
            .get("overrides")
            .and_then(serde_json::Value::as_array)
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            overrides,
            [serde_json::json!({
                "files": ["apps/*/package.json"],
                "rules": {"unresolved-catalog-reference": "off"}
            })],
            "{overrides:?}"
        );
        let catalog = warnings
            .iter()
            .find(|w| w.field.ends_with(".catalog"))
            .unwrap_or_else(|| panic!("no warning for `catalog`: {warnings:?}"));
        assert!(
            catalog.message.contains("reported per project"),
            "{catalog:?}"
        );
        assert!(
            catalog
                .suggestion
                .as_deref()
                .is_some_and(|s| s.contains("unused-catalog-entry")),
            "{catalog:?}"
        );
    }

    /// Every plugin key and root field of the current knip schema is in a
    /// migration table, so none of them gets the "unknown knip config key"
    /// warning. `tsrs` resolves to the built-in `typescript` plugin.
    #[test]
    fn migrate_knip_recognizes_current_knip_keys() {
        let knip: serde_json::Value = serde_json::from_str(
            r#"{"tsrs": true, "electron-forge": true, "mastra": true, "includeSubpathExports": true}"#,
        )
        .unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        let message = |field: &str| {
            warnings.iter().find(|w| w.field == field).map_or_else(
                || panic!("no warning for `{field}`: {warnings:?}"),
                |w| w.message.clone(),
            )
        };
        assert!(message("tsrs").contains("auto-detected"), "{warnings:?}");
        assert!(
            message("electron-forge").contains("auto-detected"),
            "{warnings:?}"
        );
        assert!(
            message("mastra").contains("no fallow plugin equivalent"),
            "{warnings:?}"
        );
        assert!(
            !message("includeSubpathExports").contains("unknown knip config key"),
            "{warnings:?}"
        );
    }

    #[test]
    fn migrate_knip_non_object_root_warns() {
        let knip: serde_json::Value = serde_json::json!("not an object");
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].field, "(root)");
        assert!(warnings[0].message.contains("expected an object"));
        assert!(config.is_empty());
    }

    fn warning_fields(warnings: &[MigrationWarning]) -> Vec<&str> {
        warnings
            .iter()
            .map(|warning| warning.field.as_str())
            .collect()
    }

    #[test]
    fn migrate_knip_workspace_entry_is_rebased_on_the_workspace_path() {
        let knip = serde_json::json!({
            "entry": ["src/root.ts"],
            "workspaces": {
                ".": {"entry": [".github/scripts/report.cjs"]},
                "apps/server": {"entry": ["src/bin.ts", "./scripts/*.ts"]},
                "packages/*": {"entry": "test/fixtures/*.ts"},
                "./infra/cache/": {"entry": ["alchemy.run.ts"]}
            }
        });
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(
            config.get("entry").unwrap(),
            &serde_json::json!([
                "src/root.ts",
                ".github/scripts/report.cjs",
                "apps/server/src/bin.ts",
                "apps/server/scripts/*.ts",
                "packages/*/test/fixtures/*.ts",
                "infra/cache/alchemy.run.ts"
            ])
        );
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn migrate_knip_entry_drops_the_production_marker() {
        let knip = serde_json::json!({"entry": ["src/main.ts!", "src/cli.ts!"]});
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(
            config.get("entry").unwrap(),
            &serde_json::json!(["src/main.ts", "src/cli.ts"])
        );
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn migrate_knip_negated_entry_warns_instead_of_writing_a_dead_glob() {
        let knip = serde_json::json!({
            "entry": ["src/**/*.ts", "!src/**/*.test.ts"],
            "workspaces": {"apps/web": {"entry": ["!src/legacy.ts"]}}
        });
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(
            config.get("entry").unwrap(),
            &serde_json::json!(["src/**/*.ts"])
        );
        assert_eq!(
            warning_fields(&warnings),
            ["entry", "workspaces.apps/web.entry"]
        );
        assert!(warnings[0].message.contains("!src/**/*.test.ts"));
    }

    #[test]
    fn migrate_knip_workspace_ignore_becomes_rebased_ignore_findings() {
        let knip = serde_json::json!({
            "ignore": ["dist/**"],
            "workspaces": {
                "scripts": {"ignore": ["npm-launcher/**", "!npm-launcher/keep.ts"]},
                "packages/*": {"ignore": "src/generated/**"}
            }
        });
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(
            config.get("ignoreFindings").unwrap(),
            &serde_json::json!([
                "dist/**",
                "scripts/npm-launcher/**",
                "!scripts/npm-launcher/keep.ts",
                "packages/*/src/generated/**"
            ])
        );
        assert!(!config.contains_key("ignorePatterns"));
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn migrate_knip_workspace_ignore_dependencies_keep_their_workspace_scope() {
        let knip = serde_json::json!({
            "ignoreDependencies": ["lodash"],
            "workspaces": {
                ".": {"ignoreDependencies": ["root-only"]},
                "apps/server": {"ignoreDependencies": ["ffi-rs", "lodash", "/^@org/"]},
                "apps/web": {"ignoreDependencies": ["^(a|b)$"]}
            }
        });
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(
            config.get("ignoreDependencies").unwrap(),
            &serde_json::json!(["lodash", "root-only"]),
            "the root workspace uses the global list"
        );
        assert_eq!(
            config.get("workspaces").unwrap(),
            &serde_json::json!({"settings": {
                "apps/server": {"ignoreDependencies": ["ffi-rs", "lodash", "@org*"]}
            }})
        );
        assert_eq!(
            warning_fields(&warnings),
            ["workspaces.apps/web.ignoreDependencies"]
        );
        assert!(warnings[0].message.contains("^(a|b)$"));
    }

    #[test]
    fn migrate_knip_overlapping_workspace_keys_keep_the_most_specific_value() {
        let knip = serde_json::json!({
            "workspaces": {
                "packages/*": {"includeEntryExports": true, "ignoreDependencies": ["a"]},
                "packages/core": {"entry": ["src/main.ts"]},
                "packages/util": {"includeEntryExports": true}
            }
        });
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(
            config.get("workspaces").unwrap(),
            &serde_json::json!({"settings": {
                "packages/*": {"ignoreDependencies": ["a"], "includeEntryExports": true},
                "packages/core": {"includeEntryExports": false},
                "packages/util": {"includeEntryExports": true}
            }}),
            "a more specific section without the key keeps the root value"
        );
        assert_eq!(
            warning_fields(&warnings),
            [
                "workspaces.packages/*.ignoreDependencies",
                "workspaces.packages/*.ignoreDependencies"
            ],
            "fallow merges the lists of overlapping keys"
        );
        assert!(warnings[0].message.contains("packages/core"));
    }

    #[test]
    fn migrate_knip_ignore_issues_map_to_overrides_and_ignore_exports() {
        let knip = serde_json::json!({
            "rules": {"types": "off"},
            "workspaces": {
                "apps/server": {
                    "ignoreIssues": {"**/*.graphql.ts": ["exports", "types", "namespaceMembers"]}
                },
                "apps/web": {
                    "ignoreIssues": {"src/components/ui/*.tsx": ["exports", "duplicates"]}
                },
                "packages/*": {
                    "ignoreIssues": {"src/_generated/**": ["files", "classMembers", "dependencies"]}
                }
            }
        });
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(
            config.get("overrides").unwrap(),
            &serde_json::json!([
                {
                    "files": ["apps/server/**/*.graphql.ts"],
                    "rules": {
                        "unused-export": "off",
                        "unused-type": "off",
                        "unused-namespace-member": "off"
                    }
                },
                {
                    "files": ["packages/*/src/_generated/**"],
                    "rules": {"unused-file": "off", "unused-class-member": "off"}
                }
            ])
        );
        assert_eq!(
            config.get("ignoreExports").unwrap(),
            &serde_json::json!([
                {"file": "apps/web/src/components/ui/*.tsx", "exports": ["*"]}
            ])
        );
        assert_eq!(
            warning_fields(&warnings),
            ["workspaces.packages/*.ignoreIssues.src/_generated/**.dependencies"]
        );
    }

    #[test]
    fn migrate_knip_namespace_issue_types_follow_their_base_type() {
        let knip = serde_json::json!({
            "rules": {"types": "off", "nsTypes": "off", "nsExports": "off", "namespaceMembers": "off"},
            "exclude": ["nsExports"],
            "ignoreIssues": {
                "src/ui/*.tsx": ["exports", "nsExports", "namespaceMembers"],
                "src/api/*.ts": ["nsExports"]
            }
        });
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(
            config.get("overrides").unwrap(),
            &serde_json::json!([
                {
                    "files": ["src/ui/*.tsx"],
                    "rules": {"unused-export": "off", "unused-namespace-member": "off"}
                }
            ])
        );
        assert_eq!(
            config
                .get("rules")
                .and_then(|rules| rules.get("unused-namespace-member")),
            Some(&serde_json::json!("off"))
        );
        assert_eq!(
            warning_fields(&warnings),
            [
                "rules.nsExports",
                "exclude.nsExports",
                "ignoreIssues.src/api/*.ts.nsExports"
            ]
        );
        assert!(
            warnings[0].message.contains("`unused-export`"),
            "{:?}",
            warnings[0]
        );
        assert!(
            warnings[2].message.contains("`unused-export`"),
            "{:?}",
            warnings[2]
        );
    }

    #[test]
    fn migrate_knip_namespace_issue_types_accept_defaults_and_global_off() {
        let knip = serde_json::json!({
            "rules": {"nsExports": "error", "types": "off"},
            "ignoreIssues": {"src/api/*.ts": ["nsTypes"]}
        });
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn migrate_knip_namespace_members_map_to_unused_namespace_members() {
        let knip = serde_json::json!({
            "rules": {"namespaceMembers": "warn"},
            "include": ["exports", "namespaceMembers"],
            "exclude": ["namespaceMembers"]
        });
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            config
                .get("rules")
                .and_then(|rules| rules.get("unused-namespace-member")),
            Some(&serde_json::json!("off"))
        );
    }

    #[test]
    fn migrate_ignore_issues_duplicates_without_exports_turns_alias_rule_off() {
        let knip = serde_json::json!({
            "ignoreIssues": {"src/ui/*.tsx": ["duplicates"]}
        });
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert!(!config.contains_key("ignoreExports"));
        assert_eq!(
            config.get("overrides").unwrap(),
            &serde_json::json!([
                {
                    "files": ["src/ui/*.tsx"],
                    "rules": {"duplicate-export-alias": "off"}
                }
            ])
        );
        assert!(warnings.is_empty());
    }

    #[test]
    fn migrate_knip_include_entry_exports_keeps_its_workspace_scope() {
        let knip = serde_json::json!({
            "workspaces": {
                "packages/*": {"includeEntryExports": true},
                "apps/web": {"includeEntryExports": false}
            }
        });
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert!(!config.contains_key("includeEntryExports"));
        assert_eq!(
            config.get("workspaces").unwrap(),
            &serde_json::json!({"settings": {"packages/*": {"includeEntryExports": true}}}),
            "a value equal to the root value adds nothing"
        );
        assert!(warnings.is_empty(), "{warnings:?}");

        let knip = serde_json::json!({
            "includeEntryExports": true,
            "workspaces": {".": {"includeEntryExports": false}}
        });
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);
        assert_eq!(
            config.get("includeEntryExports").unwrap(),
            &serde_json::json!(true)
        );
        assert_eq!(
            warning_fields(&warnings),
            [r#"workspaces["."].includeEntryExports"#]
        );
    }

    #[test]
    fn migrate_knip_unmarked_entries_become_support_entries_when_the_config_marks_one() {
        let knip = serde_json::json!({
            "entry": ["scripts/build.ts"],
            "workspaces": {
                "apps/server": {"entry": ["src/bin.ts!", "scripts/cli.ts"]},
                "apps/web": {"entry": "test/fixtures/**/*.mjs"}
            }
        });
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(
            config.get("entry").unwrap(),
            &serde_json::json!(["apps/server/src/bin.ts"])
        );
        assert_eq!(
            config.get("supportEntry").unwrap(),
            &serde_json::json!([
                "scripts/build.ts",
                "apps/server/scripts/cli.ts",
                "apps/web/test/fixtures/**/*.mjs"
            ])
        );
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn migrate_knip_entries_stay_entries_when_no_entry_is_marked() {
        let knip = serde_json::json!({
            "entry": ["src/main.ts"],
            "workspaces": {"apps/web": {"entry": ["scripts/a.ts"]}}
        });
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(
            config.get("entry").unwrap(),
            &serde_json::json!(["src/main.ts", "apps/web/scripts/a.ts"])
        );
        assert!(!config.contains_key("supportEntry"));
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn migrate_knip_ignore_unresolved_becomes_ignore_unresolved_imports() {
        let knip = serde_json::json!({
            "ignoreUnresolved": ["./local-settings", "./app/[id]", "./icon.svg?raw", "^#/.*", "^virtual:", "^virtual:.+"]
        });
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);
        assert_eq!(
            config["ignoreUnresolvedImports"],
            serde_json::json!([
                "[.]/local-settings",
                "[.]/app/[[]id[]]",
                "[.]/icon.svg[?]raw",
                "#/*",
                "virtual:*"
            ])
        );
        assert_eq!(warning_fields(&warnings), ["ignoreUnresolved"]);
        assert!(warnings[0].message.contains("^virtual:.+"));
    }

    #[test]
    fn import_specifiers_keep_literal_suffixes_and_directory_names() {
        let knip = serde_json::json!({
            "ignoreUnresolved": ["/icons/", "./loader!", "^dir/.+", "@scope/.*"]
        });
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);
        assert_eq!(
            config["ignoreUnresolvedImports"],
            serde_json::json!(["/icons/", "[.]/loader!", "*@scope/*"])
        );
        assert_eq!(warning_fields(&warnings), ["ignoreUnresolved"]);
        assert!(warnings[0].message.contains("^dir/.+"));
    }

    #[test]
    fn migrate_knip_workspace_unmapped_fields_warn_at_the_exact_field() {
        let knip = serde_json::json!({
            "workspaces": {
                ".": {
                    "project": ["*.ts"],
                    "vitest": {"entry": [".github/**/*.test.cjs"]},
                    "ignoreUnresolved": ["virtual:x"],
                    "unknownKey": true
                }
            }
        });
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(
            config["ignoreUnresolvedImports"],
            serde_json::json!(["virtual:x"])
        );
        assert!(warnings[2].message.contains("merged"));
        assert_eq!(
            warning_fields(&warnings),
            [
                "workspaces[\".\"].project",
                "workspaces[\".\"].vitest",
                "workspaces[\".\"].ignoreUnresolved",
                "workspaces[\".\"].unknownKey"
            ]
        );
        assert!(warnings[1].message.contains("auto-detected"));
    }

    #[test]
    fn migrate_knip_mixed_production_entries_split_without_a_warning() {
        let knip = serde_json::json!({
            "entry": ["src/prod.ts!", "src/dev.ts"],
            "workspaces": {
                "apps/server": {"entry": ["src/bin.ts!", "scripts/*.ts"]},
                "apps/docs": {"entry": ["scripts/build.ts"]}
            }
        });
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(
            config.get("entry").unwrap(),
            &serde_json::json!(["src/prod.ts", "apps/server/src/bin.ts"])
        );
        assert_eq!(
            config.get("supportEntry").unwrap(),
            &serde_json::json!([
                "src/dev.ts",
                "apps/server/scripts/*.ts",
                "apps/docs/scripts/build.ts"
            ])
        );
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn migrate_knip_workspace_keys_and_patterns_are_normalized() {
        let knip = serde_json::json!({
            "workspaces": {
                "apps\\win": {"entry": ["src\\main.ts", "/src/abs.ts"]},
                "/apps/rooted": {"entry": ["index.ts"]},
                "!apps/neg": {"entry": ["n.ts"]},
                "packages/**": {"entry": ["**/*.ts"], "ignore": ["!**/keep.ts"]}
            }
        });
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(
            config.get("entry").unwrap(),
            &serde_json::json!([
                "apps/win/src/main.ts",
                "apps/win/src/abs.ts",
                "apps/rooted/index.ts",
                "packages/**/*.ts"
            ])
        );
        assert_eq!(
            config.get("ignoreFindings").unwrap(),
            &serde_json::json!(["!packages/**/keep.ts"])
        );
        assert_eq!(warning_fields(&warnings), ["workspaces.!apps/neg"]);
    }

    #[test]
    fn migrate_knip_workspace_traversal_patterns_are_not_written() {
        let knip = serde_json::json!({
            "workspaces": {
                "apps/web": {"entry": ["../shared/index.ts", "src/main.ts"]},
                "../outside": {"entry": ["index.ts"]}
            }
        });
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(
            config.get("entry").unwrap(),
            &serde_json::json!(["apps/web/src/main.ts"])
        );
        assert_eq!(
            warning_fields(&warnings),
            ["workspaces.apps/web.entry", "workspaces.../outside"]
        );
    }

    #[test]
    fn migrate_knip_workspaces_non_object_warns() {
        let knip: serde_json::Value =
            serde_json::from_str(r#"{"workspaces": ["packages/*"]}"#).unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].field, "workspaces");
        assert!(warnings[0].message.contains("expected an object"));
    }

    #[test]
    fn migrate_knip_workspace_member_non_object_warns_at_member() {
        let knip = serde_json::json!({"workspaces": {"packages/*": true}});
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].field, "workspaces.packages/*");
        assert!(warnings[0].message.contains("expected an object"));
    }

    #[test]
    fn migrate_knip_rules_non_string_severity_ignored() {
        let knip: serde_json::Value =
            serde_json::from_str(r#"{"rules": {"files": 123, "exports": "warn"}}"#).unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        let rules = config.get("rules").unwrap().as_object().unwrap();
        assert_eq!(rules.get("unused-file").unwrap(), "error");
        assert_eq!(rules.get("unused-export").unwrap(), "warn");
        assert!(warnings.iter().any(|w| w.field == "rules.files"));
    }

    #[test]
    fn migrate_knip_multiple_unmappable_fields_with_suggestions() {
        let knip: serde_json::Value = serde_json::from_str(
            r#"{"ignoreFiles": ["x.ts"], "ignoreMembers": ["id"], "ignoreUnresolved": ["y"]}"#,
        )
        .unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(config["ignoreUnresolvedImports"], serde_json::json!(["y"]));
        assert_eq!(warning_fields(&warnings), ["ignoreFiles", "ignoreMembers"]);
        for w in &warnings {
            assert!(
                w.suggestion.is_some(),
                "warning for `{}` should have a suggestion",
                w.field
            );
        }
    }

    #[test]
    fn migrate_knip_multiple_plugin_keys_warn() {
        let knip: serde_json::Value = serde_json::from_str(
            r#"{"eslint": {"entry": ["a.js"]}, "jest": {"entry": ["b.js"]}, "vitest": true}"#,
        )
        .unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(
            warnings
                .iter()
                .filter(|w| w.message.contains("auto-detected"))
                .count(),
            3
        );
    }

    #[test]
    fn migrate_knip_all_rule_mappings() {
        let knip: serde_json::Value = serde_json::from_str(
            r#"{"rules": {
                "files": "error",
                "dependencies": "warn",
                "devDependencies": "off",
                "exports": "error",
                "types": "warn",
                "enumMembers": "error",
                "classMembers": "warn",
                "unlisted": "error",
                "unresolved": "warn",
                "duplicates": "off"
            }}"#,
        )
        .unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        let rules = config.get("rules").unwrap().as_object().unwrap();
        assert_eq!(rules.get("unused-file").unwrap(), "error");
        assert_eq!(rules.get("unused-dependency").unwrap(), "warn");
        assert_eq!(rules.get("unused-dev-dependency").unwrap(), "off");
        assert_eq!(rules.get("unused-export").unwrap(), "error");
        assert_eq!(rules.get("unused-type").unwrap(), "warn");
        assert_eq!(rules.get("unused-enum-member").unwrap(), "error");
        assert_eq!(rules.get("unused-class-member").unwrap(), "warn");
        assert_eq!(rules.get("unlisted-dependency").unwrap(), "error");
        assert_eq!(rules.get("unresolved-import").unwrap(), "warn");
        assert_eq!(rules.get("duplicate-export").unwrap(), "off");
        assert_eq!(rules.get("duplicate-export-alias").unwrap(), "off");
        assert!(warnings.is_empty());
    }

    #[test]
    fn migrate_knip_exclude_all_mappable_types() {
        let knip: serde_json::Value = serde_json::from_str(
            r#"{"exclude": ["files", "dependencies", "devDependencies", "exports",
                "types", "enumMembers", "classMembers", "namespaceMembers", "unlisted", "binaries",
                "unresolved", "duplicates", "cycles", "catalog", "catalogReferences"]}"#,
        )
        .unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        let rules = config.get("rules").unwrap().as_object().unwrap();
        for (_, fallow_name) in KNIP_RULE_MAP {
            assert_eq!(
                rules.get(*fallow_name).unwrap(),
                "off",
                "{fallow_name} should be off"
            );
        }
        assert!(warnings.is_empty());
    }

    #[test]
    fn migrate_knip_empty_entry_array() {
        let knip: serde_json::Value = serde_json::from_str(r#"{"entry": []}"#).unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert!(!config.contains_key("entry"));
    }

    #[test]
    fn migrate_knip_unmappable_without_suggestion() {
        let knip: serde_json::Value =
            serde_json::from_str(r#"{"tags": ["-lintignore"], "treatConfigHintsAsErrors": true}"#)
                .unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(warnings.len(), 2);
        assert_eq!(
            warnings.iter().filter(|w| w.suggestion.is_none()).count(),
            2
        );
    }

    #[test]
    fn migrate_knip_exclude_unknown_key_warns() {
        let knip: serde_json::Value =
            serde_json::from_str(r#"{"exclude": ["totallyMadeUp"]}"#).unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].field, "exclude.totallyMadeUp");
        assert!(warnings[0].message.contains("unknown knip issue type"));
        assert!(warnings[0].suggestion.is_some());
    }

    #[test]
    fn migrate_knip_include_unknown_key_warns() {
        let knip: serde_json::Value =
            serde_json::from_str(r#"{"include": ["files", "madeUp"]}"#).unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        let unknown_warnings: Vec<_> = warnings
            .iter()
            .filter(|w| w.message.contains("unknown knip issue type"))
            .collect();
        assert_eq!(unknown_warnings.len(), 1);
        assert_eq!(unknown_warnings[0].field, "include.madeUp");
    }

    #[test]
    fn migrate_ignore_binaries_and_binaries_rule() {
        let knip = serde_json::json!({
            "ignoreBinaries": ["eas", "/^xcrun/"],
            "rules": {"binaries": "off"},
            "workspaces": {"apps/mobile": {"ignoreBinaries": ["plutil", "eas"]}}
        });
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(
            config.get("ignoreBinaries").unwrap(),
            &serde_json::json!(["eas", "xcrun*", "plutil"])
        );
        let rules = config.get("rules").unwrap().as_object().unwrap();
        assert_eq!(rules.get("unlisted-binary").unwrap(), "off");
        assert_eq!(
            warning_fields(&warnings),
            ["workspaces.apps/mobile.ignoreBinaries"]
        );
        assert!(warnings[0].message.contains("global ignoreBinaries list"));
    }

    #[test]
    fn migrate_knip_documented_unmappable_keeps_existing_message() {
        let knip: serde_json::Value =
            serde_json::from_str(r#"{"rules": {"optionalPeerDependencies": "warn"}}"#).unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].field, "rules.optionalPeerDependencies");
        assert!(warnings[0].message.contains("no fallow equivalent"));
        assert!(warnings[0].suggestion.is_none());
    }

    #[test]
    fn migrate_knip_complex_full_config() {
        let knip: serde_json::Value = serde_json::from_str(
            r#"{
                "entry": ["src/index.ts", "src/worker.ts"],
                "ignore": ["**/*.generated.*"],
                "ignoreDependencies": ["/^@internal/", "^(a|b)$", "lodash", "react"],
                "rules": {"files": "warn", "exports": "error"},
                "exclude": ["types"],
                "project": ["src/**"],
                "eslint": {"entry": ["eslint.config.js"]},
                "workspaces": {"packages/*": {"entry": ["index.ts"]}}
            }"#,
        )
        .unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(
            config.get("entry").unwrap(),
            &serde_json::json!(["src/index.ts", "src/worker.ts", "packages/*/index.ts"])
        );
        assert_eq!(
            config.get("ignoreFindings").unwrap(),
            &serde_json::json!(["**/*.generated.*"])
        );
        assert_eq!(
            config.get("ignoreDependencies").unwrap(),
            &serde_json::json!(["@internal*", "lodash", "react"])
        );

        let rules = config.get("rules").unwrap().as_object().unwrap();
        assert_eq!(rules.get("unused-file").unwrap(), "warn");
        assert_eq!(rules.get("unused-export").unwrap(), "error");
        assert_eq!(rules.get("unused-type").unwrap(), "off");

        let warning_fields: Vec<&str> = warnings.iter().map(|w| w.field.as_str()).collect();
        assert!(warning_fields.contains(&"ignoreDependencies"));
        assert!(warning_fields.contains(&"project"));
        assert!(warning_fields.contains(&"eslint"));
        assert!(
            !warning_fields
                .iter()
                .any(|field| field.starts_with("workspaces"))
        );
    }

    #[test]
    fn migrate_knip_empty_object_keeps_default_severity() {
        let knip: serde_json::Value = serde_json::from_str(r"{}").unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_only_default_severity(&config);
        assert!(warnings.is_empty());
    }

    #[test]
    fn migrate_knip_exclude_overrides_rules_for_same_type() {
        let knip: serde_json::Value =
            serde_json::from_str(r#"{"rules": {"files": "error"}, "exclude": ["files"]}"#).unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        let rules = config.get("rules").unwrap().as_object().unwrap();
        assert_eq!(rules.get("unused-file").unwrap(), "off");
    }

    #[test]
    fn migrate_knip_ignore_single_string() {
        let knip: serde_json::Value = serde_json::from_str(r#"{"ignore": "dist/**"}"#).unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(
            config.get("ignoreFindings").unwrap(),
            &serde_json::json!(["dist/**"])
        );
    }

    #[test]
    fn migrate_knip_empty_include_array() {
        let knip: serde_json::Value = serde_json::from_str(r#"{"include": []}"#).unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_only_default_severity(&config);
    }

    #[test]
    fn migrate_knip_empty_exclude_array() {
        let knip: serde_json::Value = serde_json::from_str(r#"{"exclude": []}"#).unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_only_default_severity(&config);
    }

    #[test]
    fn migrate_knip_exclude_single_string() {
        let knip: serde_json::Value = serde_json::from_str(r#"{"exclude": "files"}"#).unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        let rules = config.get("rules").unwrap().as_object().unwrap();
        assert_eq!(rules.get("unused-file").unwrap(), "off");
    }

    fn warning_for<'a>(warnings: &'a [MigrationWarning], field: &str) -> &'a MigrationWarning {
        let matching: Vec<&MigrationWarning> =
            warnings.iter().filter(|w| w.field == field).collect();
        assert_eq!(matching.len(), 1, "one warning for {field}: {warnings:?}");
        matching[0]
    }

    #[test]
    fn migrate_knip_production_ignore_entries_lose_the_marker_with_a_warning() {
        let knip = serde_json::json!({
            "ignoreDependencies": ["left-pad!", "lodash", "/^@org/!"],
            "ignoreBinaries": ["tsx!"],
            "workspaces": {"apps/web": {"ignoreDependencies": ["react!"]}}
        });
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(
            config.get("ignoreDependencies").unwrap(),
            &serde_json::json!(["left-pad", "lodash", "@org*"])
        );
        assert_eq!(
            config.get("ignoreBinaries").unwrap(),
            &serde_json::json!(["tsx"])
        );
        assert_eq!(
            config["workspaces"]["settings"]["apps/web"]["ignoreDependencies"],
            serde_json::json!(["react"])
        );
        let messages: Vec<(&str, &str)> = warnings
            .iter()
            .map(|w| (w.field.as_str(), w.message.as_str()))
            .collect();
        assert_eq!(
            messages,
            [
                (
                    "ignoreDependencies",
                    "`left-pad!` applies only in production mode; fallow has no production-only ignoreDependencies, so `left-pad` is now ignored in every mode"
                ),
                (
                    "ignoreDependencies",
                    "`/^@org/!` applies only in production mode; fallow has no production-only ignoreDependencies, so `@org*` is now ignored in every mode"
                ),
                (
                    "ignoreBinaries",
                    "`tsx!` applies only in production mode; fallow has no production-only ignoreBinaries, so `tsx` is now ignored in every mode"
                ),
                (
                    "workspaces.apps/web.ignoreDependencies",
                    "`react!` applies only in production mode; fallow has no production-only ignoreDependencies, so `react` is now ignored in every mode"
                ),
            ]
        );
        assert_eq!(
            warnings[0].suggestion.as_deref(),
            Some("remove `left-pad` if the default mode must report it")
        );
    }

    #[test]
    fn migrate_knip_production_exclusions_convert_a_boolean_production() {
        let mut config = empty_config();
        config.insert("production".to_string(), serde_json::json!(true));
        let mut warnings = Vec::new();
        migrate_knip(
            &serde_json::json!({"project": ["src/**", "!scripts/**!"]}),
            &mut config,
            &mut warnings,
        );
        assert_eq!(
            config.get("production"),
            Some(&serde_json::json!({
                "deadCode": true,
                "health": true,
                "duplication": true,
                "ignore": ["scripts/**"]
            })),
            "the boolean form becomes the object form with the same modes"
        );
        assert!(
            warning_for(&warnings, "project")
                .message
                .contains("migrated to production.ignore")
        );
    }

    #[test]
    fn migrate_knip_project_production_exclusions_map_to_production_ignore() {
        let knip = serde_json::json!({
            "project": ["**/*.js!", "!scripts/**!", "!tests/**!", "!legacy/**", "!../x/**!"],
            "workspaces": {"apps/web": {"project": ["src/**", "!e2e/**!"]}}
        });
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(
            config.get("production"),
            Some(&serde_json::json!({
                "ignore": ["scripts/**", "tests/**", "apps/web/e2e/**"]
            })),
            "each production exclusion becomes a production.ignore glob, and the default run keeps the paths"
        );
        let project_warnings: Vec<&MigrationWarning> =
            warnings.iter().filter(|w| w.field == "project").collect();
        assert_eq!(
            project_warnings
                .iter()
                .map(|w| w.message.as_str())
                .collect::<Vec<_>>(),
            vec![
                "pattern `!../x/**!` leaves the workspace; not migrated",
                "Fallow auto-discovers project files; production exclusions `!scripts/**!`, `!tests/**!` migrated to production.ignore",
            ]
        );
        assert_eq!(
            warning_for(&warnings, "workspaces.apps/web.project").message,
            "Fallow auto-discovers project files; production exclusions `!e2e/**!` migrated to production.ignore"
        );

        // A `project` without a production exclusion keeps the general warning.
        let mut plain_config = empty_config();
        let mut plain_warnings = Vec::new();
        migrate_knip(
            &serde_json::json!({"project": ["src/**", "!legacy/**"]}),
            &mut plain_config,
            &mut plain_warnings,
        );
        assert_eq!(
            warning_for(&plain_warnings, "project").message,
            "Fallow auto-discovers project files"
        );
        assert!(plain_config.get("production").is_none());
    }

    #[test]
    fn migrate_knip_plugin_configs_with_names_fallow_skips_are_named() {
        let knip = serde_json::json!({
            "playwright": {"config": ["playwright.e2e.config.ts", "e2e/pw.ts", "./suites/smoke.ts"]},
            "vitest": {"config": ["vitest.config.ts"]},
            "jest": {"config": ["jest.config.{js,ts}", "package.json"]},
            "next": {"config": "config/next.custom.mjs"},
            "cloudflare": {"config": ["cloudflare.config.ts", "config/worker.ts"]},
            "workspaces": {
                "apps/web": {"playwright": {"config": "playwright.config.{js,ts,mjs}"}},
                "apps/api": {"playwright": {"config": "custom.ts"}}
            }
        });
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        let playwright = warning_for(&warnings, "playwright");
        assert_eq!(
            playwright.message,
            "plugin config `playwright` names config files that fallow does not find by file name: `e2e/pw.ts`, `./suites/smoke.ts`"
        );
        assert_eq!(
            playwright.suggestion.as_deref(),
            Some(
                "pass each of these configs to `playwright` with `--config` in a package.json script, or add entry patterns for the test files, setup files and reporters that each config names"
            )
        );
        assert!(
            warning_for(&warnings, "vitest")
                .message
                .contains("auto-detected")
        );
        // Fallow reads the inline config in package.json without a config file.
        assert!(
            warning_for(&warnings, "jest")
                .message
                .contains("auto-detected")
        );
        // `next` is the knip key of the fallow `nextjs` plugin.
        assert_eq!(
            warning_for(&warnings, "next").message,
            "plugin config `next` names config files that fallow does not find by file name: `config/next.custom.mjs`"
        );
        // `cloudflare` is the knip key of the fallow `cloudflare-cli` plugin.
        assert_eq!(
            warning_for(&warnings, "cloudflare").message,
            "plugin config `cloudflare` names config files that fallow does not find by file name: `config/worker.ts`"
        );
        assert!(
            warning_for(&warnings, "workspaces.apps/web.playwright")
                .message
                .contains("auto-detected")
        );
        assert_eq!(
            warning_for(&warnings, "workspaces.apps/api.playwright").message,
            "plugin config `playwright` names config files that fallow does not find by file name: `custom.ts`"
        );
    }

    #[test]
    fn migrate_knip_include_single_string() {
        let knip: serde_json::Value = serde_json::from_str(r#"{"include": "files"}"#).unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        let rules = config.get("rules").unwrap().as_object().unwrap();
        assert_eq!(rules.get("unused-file").unwrap(), "error");
        assert_eq!(rules.get("unused-export").unwrap(), "off");
        assert_eq!(rules.get("unused-dependency").unwrap(), "off");
    }

    #[test]
    fn migrate_knip_ignore_workspaces_maps_globs_negations_and_warns_on_edge_cases() {
        let knip = serde_json::json!({
            "ignoreWorkspaces": [
                "services/*",
                "!services/gateway",
                "./infra/cdk/",
                "packages/docs!",
                ".",
                "../outside",
                42
            ]
        });
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(
            config.get("ignoreWorkspaces").unwrap(),
            &serde_json::json!([
                "services/*",
                "!services/gateway",
                "infra/cdk",
                "packages/docs"
            ])
        );
        assert!(
            warnings
                .iter()
                .any(|w| w.field == "ignoreWorkspaces" && w.message.contains("production mode")),
            "expected production-mode warning for trailing `!`: {warnings:?}"
        );
        assert!(
            warnings
                .iter()
                .any(|w| w.field == "ignoreWorkspaces" && w.message.contains("root workspace")),
            "expected root-workspace warning for `.`: {warnings:?}"
        );
        assert!(
            warnings.iter().any(|w| w.field == "ignoreWorkspaces"
                && w.message
                    .contains("invalid ignoreWorkspaces entry `../outside`")),
            "expected traversal warning for `../outside`: {warnings:?}"
        );
        assert!(
            warnings.iter().any(|w| w.field == "ignoreWorkspaces[6]"),
            "expected type warning for non-string item: {warnings:?}"
        );
    }

    #[test]
    fn migrate_knip_ignore_workspaces_clean_has_no_warnings() {
        let knip = serde_json::json!({
            "ignoreWorkspaces": ["services/*", "infra/cdk", "!services/gateway"]
        });
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(
            config.get("ignoreWorkspaces").unwrap(),
            &serde_json::json!(["services/*", "infra/cdk", "!services/gateway"])
        );
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
    }

    #[test]
    fn migrate_knip_ignore_workspaces_filters_excluded_sections_and_invalid_globs() {
        let knip = serde_json::json!({
            "entry": ["src/main.ts"],
            "ignoreWorkspaces": ["packages/old", "[unclosed", "{..,ok}/x", "!./", "   "],
            "workspaces": {
                "packages/old": {
                    "entry": ["index.ts!"],
                    "ignoreBinaries": ["foo"]
                },
                "packages/*": {
                    "entry": ["src/app.ts"]
                }
            }
        });
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_knip(&knip, &mut config, &mut warnings);

        assert_eq!(
            config.get("ignoreWorkspaces").unwrap(),
            &serde_json::json!(["packages/old"])
        );
        // Excluded section must not trigger production split or leak global ignoreBinaries.
        assert_eq!(
            config.get("entry").unwrap(),
            &serde_json::json!(["src/main.ts", "packages/*/src/app.ts"])
        );
        assert!(config.get("supportEntry").is_none());
        assert!(config.get("ignoreBinaries").is_none());
        for bad in ["[unclosed", "{..,ok}/x", "!./"] {
            assert!(
                warnings
                    .iter()
                    .any(|w| w.field == "ignoreWorkspaces" && w.message.contains(bad)),
                "expected invalid-glob warning for `{bad}`: {warnings:?}"
            );
        }
    }
}
