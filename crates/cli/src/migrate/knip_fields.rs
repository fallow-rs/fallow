use serde_json::{Map, Value};

use super::knip_regex::{NameKind, knip_regex_source, regex_to_exact_glob};
use super::knip_scoped::{KnipScope, PRODUCTION_MARKER, append_unique, plugin_section_warning};
use super::knip_tables::{
    KNIP_ADD_ON_ISSUE_TYPES, KNIP_MIGRATED_FIELDS, KNIP_NAMESPACE_ISSUE_TYPES, KNIP_PLUGIN_KEYS,
    KNIP_RULE_MAP, KNIP_UNMAPPABLE_FIELDS, KNIP_UNMAPPABLE_ISSUE_TYPES,
    KNIP_UNSUPPORTED_PLUGIN_KEYS,
};
use super::{MigrationWarning, string_or_array};

type JsonMap = Map<String, Value>;

/// Docs URL surfaced as a suggestion when a knip rule key is completely
/// unknown to fallow (typo, future knip rule, or an issue type the migrator
/// has not yet catalogued). Users follow it to either fix the typo or report
/// the missing mapping.
const MIGRATION_DOCS_URL: &str = "https://fallow.tools/docs/migration/from-knip/";

/// Emit a `MigrationWarning` for one rule-key-equivalent input that the
/// migrator did not translate. Used by `migrate_rules`, `migrate_exclude`, and
/// `migrate_include` so all three share the same documented-unmappable vs
/// completely-unknown ladder. The diagnostic vocabulary mirrors the table
/// name `KNIP_UNMAPPABLE_ISSUE_TYPES`: knip refers to these as issue types,
/// not rule keys, so we use the same word in both branches.
pub(super) fn warn_unmapped_rule_key(
    context: &str,
    key: &str,
    warnings: &mut Vec<MigrationWarning>,
) {
    if KNIP_UNMAPPABLE_ISSUE_TYPES.contains(&key) {
        warnings.push(MigrationWarning {
            source: "knip",
            field: format!("{context}.{key}"),
            message: format!("issue type `{key}` has no fallow equivalent"),
            suggestion: None,
        });
    } else {
        warnings.push(MigrationWarning {
            source: "knip",
            field: format!("{context}.{key}"),
            message: format!("unknown knip issue type `{key}`; not migrated"),
            suggestion: Some(format!(
                "check for a typo or report the missing mapping at {MIGRATION_DOCS_URL}"
            )),
        });
    }
}

/// The severity of a knip issue type that `rules` does not set.
const DEFAULT_SEVERITY: fallow_config::Severity = fallow_config::Severity::Error;

/// Read a rule severity in any spelling that fallow accepts.
fn parse_severity(value: &Value) -> Option<fallow_config::Severity> {
    value.as_str()?.parse().ok()
}

/// Migrate a knip namespace issue type (`nsExports`, `nsTypes`). Returns
/// `false` when `key` is not one.
///
/// `has_peer(base)` tells whether the same setting gives the base issue type
/// (`exports` for `nsExports`) the same effect. Fallow reports the namespace
/// findings under the base type, so the entry then needs no migration. An
/// entry without that peer gets a warning, because fallow cannot apply it to
/// the namespace findings alone.
pub(super) fn migrate_namespace_issue_type(
    context: &str,
    key: &str,
    has_peer: impl Fn(&str) -> bool,
    warnings: &mut Vec<MigrationWarning>,
) -> bool {
    let Some((_, base)) = KNIP_NAMESPACE_ISSUE_TYPES
        .iter()
        .find(|(name, _)| *name == key)
    else {
        return false;
    };
    if !has_peer(base) {
        let fallow_rule = KNIP_RULE_MAP
            .iter()
            .find(|(name, _)| name == base)
            .map_or(*base, |(_, rule)| *rule);
        warnings.push(MigrationWarning {
            source: "knip",
            field: format!("{context}.{key}"),
            message: format!(
                "fallow reports issue type `{key}` as `{fallow_rule}`, together with `{base}`; not migrated on its own"
            ),
            suggestion: Some(format!(
                "set `{base}` the same way to apply the setting to both"
            )),
        });
    }
    true
}

/// Migrate Knip's report-only `ignore` patterns to `ignoreFindings` without
/// silently dropping malformed array entries. A negated pattern keeps its `!`
/// in front of the rebased path.
pub(super) fn migrate_ignore(
    value: &Value,
    scope: &KnipScope,
    config: &mut JsonMap,
    warnings: &mut Vec<MigrationWarning>,
) {
    let field = scope.field("ignore");
    let patterns: Vec<String> = match value {
        Value::String(pattern) => vec![pattern.clone()],
        Value::Array(values) => values
            .iter()
            .enumerate()
            .filter_map(|(index, value)| {
                if let Some(pattern) = value.as_str() {
                    Some(pattern.to_string())
                } else {
                    warnings.push(MigrationWarning {
                        source: "knip",
                        field: format!("{field}[{index}]"),
                        message: "expected a string; value not migrated".to_string(),
                        suggestion: None,
                    });
                    None
                }
            })
            .collect(),
        _ => {
            warnings.push(MigrationWarning {
                source: "knip",
                field,
                message: "expected a string or array of strings; not migrated".to_string(),
                suggestion: None,
            });
            return;
        }
    };

    let mut migrated = Vec::new();
    for pattern in patterns {
        let (negation, body) = match pattern.strip_prefix('!') {
            Some(body) => ("!", body),
            None => ("", pattern.as_str()),
        };
        match scope.rebase(body) {
            Some(rebased) => migrated.push(format!("{negation}{rebased}")),
            None => warnings.push(MigrationWarning {
                source: "knip",
                field: field.clone(),
                message: format!("pattern `{pattern}` leaves the workspace; not migrated"),
                suggestion: Some("add a project-root-relative pattern by hand".to_string()),
            }),
        }
    }
    append_unique(config, "ignoreFindings", migrated);
}

/// Migrate knip `ignoreWorkspaces` to fallow `ignoreWorkspaces`, returning the
/// compiled matcher for filtering excluded `workspaces` sections during migration.
///
/// Keeps leading `!` re-inclusion overrides, strips knip's trailing `!`
/// production-only suffix with a warning, and validates every entry through the
/// shared Fallow validator instead of emitting invalid globs.
pub(super) fn migrate_ignore_workspaces(
    value: &Value,
    config: &mut JsonMap,
    warnings: &mut Vec<MigrationWarning>,
) -> fallow_config::IgnoreWorkspacesMatcher {
    let entries = collect_string_entries(value, "ignoreWorkspaces", warnings);
    let mut migrated = Vec::new();
    for raw in entries {
        if let Some(entry) = normalize_knip_ignore_workspace(&raw, warnings) {
            migrated.push(entry);
        }
    }
    let matcher = fallow_config::IgnoreWorkspacesMatcher::compile(&migrated);
    append_unique(config, "ignoreWorkspaces", migrated);
    matcher
}

/// Whether a knip `workspaces` section key is fully excluded by the migrated
/// `ignoreWorkspaces` entries.
///
/// Literal workspace keys are excluded whenever `ignored` excludes them.
/// Wildcard workspace keys (such as `packages/*`) are preserved when only some
/// members are ignored or when a `!` exception re-includes members, and dropped
/// only on an exact un-negated match.
pub(super) fn is_excluded_workspace_section(
    key: &str,
    ignored: &fallow_config::IgnoreWorkspacesMatcher,
) -> bool {
    if ignored.is_empty() {
        return false;
    }
    let normalized = fallow_config::glob_validation::normalize_ignore_workspace_body(key);
    if normalized.is_empty() || normalized == "." {
        return false;
    }
    if normalized.contains(['*', '?', '[', '{']) {
        let has_exceptions = ignored.patterns().iter().any(|p| p.trim().starts_with('!'));
        !has_exceptions
            && ignored.patterns().iter().any(|p| {
                let trimmed = p.trim();
                !trimmed.starts_with('!')
                    && fallow_config::glob_validation::normalize_ignore_workspace_body(trimmed)
                        == normalized
            })
    } else {
        ignored.matches_path_only(&normalized)
    }
}

fn collect_string_entries(
    value: &Value,
    field: &str,
    warnings: &mut Vec<MigrationWarning>,
) -> Vec<String> {
    match value {
        Value::String(s) => vec![s.clone()],
        Value::Array(values) => values
            .iter()
            .enumerate()
            .filter_map(|(index, item)| {
                if let Some(s) = item.as_str() {
                    Some(s.to_string())
                } else {
                    warnings.push(MigrationWarning {
                        source: "knip",
                        field: format!("{field}[{index}]"),
                        message: "expected a string; value not migrated".to_string(),
                        suggestion: None,
                    });
                    None
                }
            })
            .collect(),
        _ => {
            warnings.push(MigrationWarning {
                source: "knip",
                field: field.to_string(),
                message: "expected a string or array of strings; not migrated".to_string(),
                suggestion: None,
            });
            Vec::new()
        }
    }
}

fn normalize_knip_ignore_workspace(
    raw: &str,
    warnings: &mut Vec<MigrationWarning>,
) -> Option<String> {
    let trimmed = raw.trim();
    let (negation, rest) = match trimmed.strip_prefix('!') {
        Some(rest) => ("!", rest.trim()),
        None => ("", trimmed),
    };
    let (body, production_only) = match rest.strip_suffix(PRODUCTION_MARKER) {
        Some(stripped) if !stripped.is_empty() => (stripped.trim(), true),
        _ => (rest, false),
    };
    let candidate = format!("{negation}{body}");
    let normalized_body = fallow_config::glob_validation::normalize_ignore_workspace_body(body);
    if normalized_body == "." {
        warnings.push(MigrationWarning {
            source: "knip",
            field: "ignoreWorkspaces".to_string(),
            message:
                "ignoring the root workspace `.` is not supported in ignoreWorkspaces; not migrated"
                    .to_string(),
            suggestion: Some("use ignorePatterns to exclude root files".to_string()),
        });
        return None;
    }

    let entry =
        match fallow_config::validate_ignore_workspace_pattern(&candidate, "ignoreWorkspaces") {
            Ok(valid) => valid,
            Err(error) => {
                let suggestion =
                    matches!(
                error,
                fallow_config::glob_validation::GlobValidationError::AbsolutePath { .. }
                    | fallow_config::glob_validation::GlobValidationError::TraversalSegment { .. }
            )
                    .then(|| "use a project-root-relative workspace path or name".to_string());
                warnings.push(MigrationWarning {
                    source: "knip",
                    field: "ignoreWorkspaces".to_string(),
                    message: format!(
                        "invalid ignoreWorkspaces entry `{raw}` ({error}); not migrated"
                    ),
                    suggestion,
                });
                return None;
            }
        };

    if production_only {
        warnings.push(MigrationWarning {
            source: "knip",
            field: "ignoreWorkspaces".to_string(),
            message: format!(
                "`{raw}` applies only in production mode; fallow has no production-only \
                 ignoreWorkspaces, so `{entry}` is now ignored in every mode"
            ),
            suggestion: Some(format!(
                "remove `{entry}` if the default mode must analyze it"
            )),
        });
    }
    Some(entry)
}

/// Migrate knip `rules` to fallow `rules`, warning about unmappable rule names.
pub(super) fn migrate_rules(
    rules_val: &Value,
    config: &mut JsonMap,
    warnings: &mut Vec<MigrationWarning>,
) {
    let Some(rules_obj) = rules_val.as_object() else {
        return;
    };

    let mut fallow_rules = Map::new();
    let mut invalid_rules: Vec<&str> = Vec::new();
    for (knip_name, fallow_name) in KNIP_RULE_MAP {
        let Some(severity_val) = rules_obj.get(*knip_name) else {
            continue;
        };
        match parse_severity(severity_val) {
            Some(severity) => {
                fallow_rules.insert(
                    (*fallow_name).to_string(),
                    Value::String(severity.to_string()),
                );
            }
            None if !invalid_rules.contains(knip_name) => {
                invalid_rules.push(knip_name);
                warnings.push(MigrationWarning {
                    source: "knip",
                    field: format!("rules.{knip_name}"),
                    message: format!(
                        "severity {severity_val} is not \"error\", \"warn\" or \"off\", so the rule was not migrated"
                    ),
                    suggestion: None,
                });
            }
            None => {}
        }
    }

    for (key, severity) in rules_obj {
        if KNIP_RULE_MAP.iter().any(|(k, _)| k == key) {
            continue;
        }
        let own = parse_severity(severity);
        let has_peer = |base: &str| match rules_obj.get(base) {
            Some(peer) => peer == severity || (own.is_some() && parse_severity(peer) == own),
            None => own == Some(DEFAULT_SEVERITY),
        };
        if !migrate_namespace_issue_type("rules", key, has_peer, warnings) {
            warn_unmapped_rule_key("rules", key, warnings);
        }
    }

    if !fallow_rules.is_empty() {
        if let Some(Value::Object(rules)) = config.get_mut("rules") {
            rules.extend(fallow_rules);
        } else {
            config.insert("rules".to_string(), Value::Object(fallow_rules));
        }
    }
}

/// The fallow rule for the knip issue type `devDependencies`.
const DEV_DEPENDENCIES_RULE: &str = "unused-dev-dependency";

/// Whether an `include` or `exclude` list covers the issue type
/// `devDependencies`. In knip, `dependencies` in these lists also stands for
/// `devDependencies` and `optionalPeerDependencies`.
fn covers_dev_dependencies(issue_types: &[String]) -> bool {
    issue_types.iter().any(|name| name == "dependencies")
}

/// Keep the knip default severity for the issue types that the config leaves
/// on. Knip reports each issue type as an error unless `rules` says otherwise,
/// and some of the matching fallow rules default to `warn`. Without an
/// explicit `error`, a finding that failed the knip run passes the fallow run.
///
/// Call this after `rules`, `exclude` and `include`: a rule that is absent
/// from the migrated `rules` is then one that knip reports as an error.
pub(super) fn keep_error_severity(config: &mut JsonMap) {
    let defaults = default_rules();
    let rules = config
        .entry("rules".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    let Some(rules_obj) = rules.as_object_mut() else {
        return;
    };
    for (_, fallow_name) in KNIP_RULE_MAP {
        if defaults_to_warn(&defaults, fallow_name) {
            rules_obj
                .entry((*fallow_name).to_string())
                .or_insert_with(|| Value::String(DEFAULT_SEVERITY.to_string()));
        }
    }
}

/// Whether the fallow rule `rule` has the default severity `warn`.
fn defaults_to_warn(defaults: &Value, rule: &str) -> bool {
    defaults.get(rule).and_then(Value::as_str) == Some("warn")
}

/// The fallow default severities, as the `rules` object of a config file.
fn default_rules() -> Value {
    serde_json::to_value(fallow_config::RulesConfig::default()).unwrap_or_default()
}

/// The rules that `config` sets to `error`, that a knip issue type maps to,
/// and that default to `warn` in fallow. The migration note names them.
pub(super) fn error_rules_with_warn_default(config: &Value) -> Vec<&'static str> {
    let defaults = default_rules();
    let rules = config.get("rules");
    KNIP_RULE_MAP
        .iter()
        .map(|(_, fallow_name)| *fallow_name)
        .filter(|name| defaults_to_warn(&defaults, name))
        .filter(|name| {
            rules
                .and_then(|rules| rules.get(*name))
                .and_then(parse_severity)
                == Some(DEFAULT_SEVERITY)
        })
        .collect()
}

/// Migrate knip `exclude` — set excluded issue types to `"off"` in fallow rules.
pub(super) fn migrate_exclude(
    excluded: &[String],
    config: &mut JsonMap,
    warnings: &mut Vec<MigrationWarning>,
) {
    let rules = config
        .entry("rules".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    let Some(rules_obj) = rules.as_object_mut() else {
        return;
    };

    if covers_dev_dependencies(excluded) {
        rules_obj.insert(
            DEV_DEPENDENCIES_RULE.to_string(),
            Value::String("off".to_string()),
        );
    }

    for knip_name in excluded {
        let mut mapped = false;
        for (_, fallow_name) in KNIP_RULE_MAP.iter().filter(|(k, _)| k == knip_name) {
            rules_obj.insert((*fallow_name).to_string(), Value::String("off".to_string()));
            mapped = true;
        }
        if !mapped
            && !migrate_namespace_issue_type(
                "exclude",
                knip_name,
                |base| excluded.iter().any(|name| name == base),
                warnings,
            )
        {
            warn_unmapped_rule_key("exclude", knip_name, warnings);
        }
    }
}

/// Turn off omitted issue types unless the list only adds to the defaults.
pub(super) fn migrate_include(
    included: &[String],
    config: &mut JsonMap,
    warnings: &mut Vec<MigrationWarning>,
) {
    let rules = config
        .entry("rules".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    let Some(rules_obj) = rules.as_object_mut() else {
        return;
    };

    let adds_to_defaults = included
        .iter()
        .all(|name| KNIP_ADD_ON_ISSUE_TYPES.contains(&name.as_str()));
    let dev_dependencies_included = covers_dev_dependencies(included);
    for (knip_name, fallow_name) in KNIP_RULE_MAP {
        let is_included = adds_to_defaults
            || included.iter().any(|i| i == knip_name)
            || (dev_dependencies_included && *fallow_name == DEV_DEPENDENCIES_RULE);
        if !is_included {
            rules_obj
                .entry((*fallow_name).to_string())
                .or_insert_with(|| Value::String("off".to_string()));
        }
    }

    let has_peer = |base: &str| {
        KNIP_RULE_MAP
            .iter()
            .filter(|(name, _)| *name == base)
            .all(|(_, rule)| rules_obj.get(*rule).and_then(Value::as_str) != Some("off"))
    };
    for name in included {
        if KNIP_RULE_MAP.iter().any(|(k, _)| k == name) {
            continue;
        }
        if !migrate_namespace_issue_type("include", name, has_peer, warnings) {
            warn_unmapped_rule_key("include", name, warnings);
        }
    }
}

/// Migrate knip `ignoreDependencies`. A regex entry becomes a glob when a glob
/// matches exactly the same package names; every other regex is skipped with
/// a warning. The entries are appended to the global list. Returns whether
/// at least one entry was migrated.
pub(super) fn migrate_ignore_deps(
    ignore_deps_val: &Value,
    field: &str,
    config: &mut JsonMap,
    warnings: &mut Vec<MigrationWarning>,
) -> bool {
    migrate_ignore_names(
        ignore_deps_val,
        field,
        "ignoreDependencies",
        config,
        warnings,
    )
}

/// Migrate the source `ignoreBinaries` list to fallow `ignoreBinaries`, with the same
/// regex handling as [`migrate_ignore_deps`]. Returns whether at least one
/// entry was migrated.
pub(super) fn migrate_ignore_binaries(
    value: &Value,
    field: &str,
    config: &mut JsonMap,
    warnings: &mut Vec<MigrationWarning>,
) -> bool {
    migrate_ignore_names(value, field, "ignoreBinaries", config, warnings)
}

/// Both lists match the import specifier as the source file writes it.
pub(super) fn migrate_ignore_unresolved(
    value: &Value,
    field: &str,
    config: &mut JsonMap,
    warnings: &mut Vec<MigrationWarning>,
) -> bool {
    migrate_ignore_names(value, field, "ignoreUnresolvedImports", config, warnings)
}

fn migrate_ignore_names(
    ignore_deps_val: &Value,
    field: &str,
    target_key: &str,
    config: &mut JsonMap,
    warnings: &mut Vec<MigrationWarning>,
) -> bool {
    let (kind, deps) = if target_key == "ignoreUnresolvedImports" {
        (
            NameKind::Specifier,
            collect_string_entries(ignore_deps_val, field, warnings),
        )
    } else {
        (NameKind::Package, string_or_array(ignore_deps_val))
    };
    let mut migrated = Vec::new();
    for dep in deps {
        // Knip applies an entry with the production marker only in production
        // mode. As a literal name with the marker it would match nothing.
        let (body, production_only) = match dep.strip_suffix(PRODUCTION_MARKER) {
            Some(body) if kind == NameKind::Package && !body.is_empty() => (body, true),
            _ => (dep.as_str(), false),
        };
        let name = match knip_regex_source(body, kind) {
            None => globset::escape(body),
            Some(source) => {
                let Some(glob) = regex_to_exact_glob(source, kind) else {
                    warnings.push(MigrationWarning {
                        source: "knip",
                        field: field.to_string(),
                        message: format!(
                            "regex pattern `{dep}` skipped (no glob matches the same names)"
                        ),
                        suggestion: Some(
                            "rewrite it as a glob such as `@scope/*`, or add each name".to_string(),
                        ),
                    });
                    continue;
                };
                glob
            }
        };
        if production_only {
            warnings.push(MigrationWarning {
                source: "knip",
                field: field.to_string(),
                message: format!(
                    "`{dep}` applies only in production mode; fallow has no production-only \
                     {target_key}, so `{name}` is now ignored in every mode"
                ),
                suggestion: Some(format!(
                    "remove `{name}` if the default mode must report it"
                )),
            });
        }
        // Fallow strips a leading `./` from patterns. Keep the dot literal
        // so a relative import pattern cannot also match a bare name.
        if kind == NameKind::Specifier
            && let Some(suffix) = name.strip_prefix("./")
        {
            migrated.push(format!("[.]/{suffix}"));
        } else {
            migrated.push(name);
        }
    }
    let any = !migrated.is_empty();
    append_unique(config, target_key, migrated);
    any
}

const VALUE_EXPORT_KINDS: [&str; 4] = ["class", "enum", "function", "variable"];

/// Migrate knip `ignoreExportsUsedInFile` to fallow.
pub(super) fn migrate_ignore_exports_used_in_file(
    value: &Value,
    config: &mut JsonMap,
    warnings: &mut Vec<MigrationWarning>,
) {
    if let Some(enabled) = value.as_bool() {
        config.insert("ignoreExportsUsedInFile".to_string(), Value::Bool(enabled));
        return;
    }

    let Some(obj) = value.as_object() else {
        warnings.push(MigrationWarning {
            source: "knip",
            field: "ignoreExportsUsedInFile".to_string(),
            message: "expected a boolean or object".to_string(),
            suggestion: Some("use true or {\"type\": true, \"interface\": true}".to_string()),
        });
        return;
    };

    let mut migrated = Map::new();
    for key in ["type", "interface"] {
        if let Some(enabled) = obj.get(key).and_then(Value::as_bool) {
            migrated.insert(key.to_string(), Value::Bool(enabled));
        }
    }

    let enabled = |kind: &str| obj.get(kind).and_then(Value::as_bool) == Some(true);
    let kinds: Vec<_> = VALUE_EXPORT_KINDS
        .into_iter()
        .filter(|kind| enabled(kind))
        .collect();
    if kinds.len() == VALUE_EXPORT_KINDS.len() {
        migrated.insert("unusedExports".to_owned(), Value::Bool(true));
    } else if !kinds.is_empty() {
        warnings.push(MigrationWarning {
            source: "knip",
            field: "ignoreExportsUsedInFile".to_owned(),
            message: format!(
                "Fallow cannot ignore only these value exports ({}). It can report them even when their own file uses them.",
                kinds.join(", ")
            ),
            suggestion: Some("Set ignoreExportsUsedInFile.unusedExports to true to ignore all value exports that their own file uses.".to_owned()),
        });
    }
    if enabled("member") {
        warnings.push(MigrationWarning {
            source: "knip",
            field: "ignoreExportsUsedInFile".to_owned(),
            message: "Fallow has no `member` setting. It can report a class or enum member that only its own file uses.".to_owned(),
            suggestion: None,
        });
    }

    if !migrated.is_empty() {
        config.insert(
            "ignoreExportsUsedInFile".to_string(),
            Value::Object(migrated),
        );
    }
}

/// Warn about knip fields that have no fallow equivalent.
pub(super) fn warn_unmappable_fields(obj: &JsonMap, warnings: &mut Vec<MigrationWarning>) {
    for (field, message, suggestion) in KNIP_UNMAPPABLE_FIELDS {
        if obj.contains_key(*field) {
            warnings.push(MigrationWarning {
                source: "knip",
                field: (*field).to_string(),
                message: (*message).to_string(),
                suggestion: suggestion.map(std::string::ToString::to_string),
            });
        }
    }
}

/// Warn about every root key the migration did not translate.
///
/// A key that a built-in fallow plugin covers is reported as auto-detected,
/// unless its `config` names files that the plugin does not read. A
/// key that no fallow plugin covers is reported as unsupported. A key in
/// neither plugin table and in neither the migrated nor the unmappable table
/// is reported as unknown, so a migration never loses a section without saying
/// so. `warn_unmappable_fields` already reports the documented-unmappable
/// keys, so they are skipped here rather than reported twice.
pub(super) fn warn_unhandled_root_keys(obj: &JsonMap, warnings: &mut Vec<MigrationWarning>) {
    for (key, value) in obj {
        if KNIP_PLUGIN_KEYS.contains(&key.as_str()) {
            warnings.push(plugin_section_warning(
                key,
                value,
                &KnipScope::root(),
                "remove this section; fallow detects framework config automatically",
            ));
        } else if KNIP_UNSUPPORTED_PLUGIN_KEYS.contains(&key.as_str()) {
            warnings.push(MigrationWarning {
                source: "knip",
                field: key.clone(),
                message: format!("plugin config `{key}` has no fallow plugin equivalent"),
                suggestion: Some(
                    "remove this section; fallow may report this tool's config files or \
                     dependencies as unused"
                        .to_string(),
                ),
            });
        } else if !KNIP_MIGRATED_FIELDS.contains(&key.as_str())
            && !KNIP_UNMAPPABLE_FIELDS
                .iter()
                .any(|(field, _, _)| *field == key.as_str())
        {
            warnings.push(MigrationWarning {
                source: "knip",
                field: key.clone(),
                message: format!("unknown knip config key `{key}`; not migrated"),
                suggestion: Some(format!(
                    "check for a typo or report the missing mapping at {MIGRATION_DOCS_URL}"
                )),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn empty_config() -> JsonMap {
        Map::new()
    }

    #[test]
    fn ignore_preserves_patterns_exactly() {
        let value = json!(["src/**", "!src/keep.ts"]);
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_ignore(&value, &KnipScope::root(), &mut config, &mut warnings);

        assert_eq!(
            config.get("ignoreFindings").unwrap(),
            &json!(["src/**", "!src/keep.ts"])
        );
        assert!(warnings.is_empty());
    }

    #[test]
    fn ignore_warns_at_invalid_array_indexes() {
        let value = json!(["src/**", false, null, "!src/keep.ts"]);
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_ignore(&value, &KnipScope::root(), &mut config, &mut warnings);

        assert_eq!(
            config.get("ignoreFindings").unwrap(),
            &json!(["src/**", "!src/keep.ts"])
        );
        let fields: Vec<&str> = warnings
            .iter()
            .map(|warning| warning.field.as_str())
            .collect();
        assert_eq!(fields, ["ignore[1]", "ignore[2]"]);
    }

    #[test]
    fn ignore_invalid_root_warns_without_output() {
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_ignore(&json!(42), &KnipScope::root(), &mut config, &mut warnings);

        assert!(!config.contains_key("ignoreFindings"));
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].field, "ignore");
    }

    #[test]
    fn rules_known_mapping() {
        let rules_val = json!({"files": "error", "exports": "warn"});
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_rules(&rules_val, &mut config, &mut warnings);

        let rules = config.get("rules").unwrap().as_object().unwrap();
        assert_eq!(rules.get("unused-file").unwrap(), "error");
        assert_eq!(rules.get("unused-export").unwrap(), "warn");
        assert!(warnings.is_empty());
    }

    #[test]
    fn rules_unknown_unmappable_generates_warning() {
        let rules_val = json!({"subpaths": "warn"});
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_rules(&rules_val, &mut config, &mut warnings);

        assert!(!config.contains_key("rules"));
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].field, "rules.subpaths");
        assert!(warnings[0].message.contains("no fallow equivalent"));
    }

    #[test]
    fn rules_unknown_key_warns_with_docs_suggestion() {
        let rules_val = json!({"totallyUnknown": "error"});
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_rules(&rules_val, &mut config, &mut warnings);

        assert!(!config.contains_key("rules"));
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].field, "rules.totallyUnknown");
        assert!(warnings[0].message.contains("unknown knip issue type"));
        let suggestion = warnings[0].suggestion.as_deref().unwrap_or("");
        assert!(
            suggestion.contains("fallow.tools/docs/migration/from-knip/"),
            "expected docs URL in suggestion, got: {suggestion}"
        );
    }

    #[test]
    fn rules_non_object_is_noop() {
        let rules_val = json!("not-an-object");
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_rules(&rules_val, &mut config, &mut warnings);

        assert!(!config.contains_key("rules"));
        assert!(warnings.is_empty());
    }

    #[test]
    fn exclude_multiple_types() {
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_exclude(
            &[
                "files".to_string(),
                "types".to_string(),
                "duplicates".to_string(),
            ],
            &mut config,
            &mut warnings,
        );

        let rules = config.get("rules").unwrap().as_object().unwrap();
        assert_eq!(rules.get("unused-file").unwrap(), "off");
        assert_eq!(rules.get("unused-type").unwrap(), "off");
        assert_eq!(rules.get("duplicate-export").unwrap(), "off");
        assert!(warnings.is_empty());
    }

    #[test]
    fn exclude_unmappable_type_warns() {
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_exclude(
            &["optionalPeerDependencies".to_string()],
            &mut config,
            &mut warnings,
        );

        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].field.contains("optionalPeerDependencies"));
    }

    #[test]
    fn include_known_types_sets_others_to_off() {
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_include(
            &["files".to_string(), "exports".to_string()],
            &mut config,
            &mut warnings,
        );

        let rules = config.get("rules").unwrap().as_object().unwrap();
        assert!(!rules.contains_key("unused-file"));
        assert!(!rules.contains_key("unused-export"));
        assert_eq!(rules.get("unused-dependency").unwrap(), "off");
        assert_eq!(rules.get("unused-type").unwrap(), "off");
        assert!(warnings.is_empty());
    }

    #[test]
    fn include_unmappable_type_warns() {
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_include(
            &["files".to_string(), "subpaths".to_string()],
            &mut config,
            &mut warnings,
        );

        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].field, "include.subpaths");
    }

    #[test]
    fn include_respects_existing_rules() {
        let mut config = empty_config();
        let mut rules = Map::new();
        rules.insert(
            "unused-dependency".to_string(),
            Value::String("warn".to_string()),
        );
        config.insert("rules".to_string(), Value::Object(rules));

        let mut warnings = Vec::new();
        migrate_include(&["files".to_string()], &mut config, &mut warnings);

        let rules = config.get("rules").unwrap().as_object().unwrap();
        assert_eq!(rules.get("unused-dependency").unwrap(), "warn");
    }

    #[test]
    fn ignore_deps_plain_strings() {
        let val = json!(["lodash", "react"]);
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_ignore_deps(&val, "ignoreDependencies", &mut config, &mut warnings);

        assert_eq!(
            config.get("ignoreDependencies").unwrap(),
            &json!(["lodash", "react"])
        );
        assert!(warnings.is_empty());
    }

    #[test]
    fn ignore_deps_exact_regex_converted_to_glob() {
        let val = json!(["/^@scope/", "@acme/.+", "lodash"]);
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_ignore_deps(&val, "ignoreDependencies", &mut config, &mut warnings);

        assert_eq!(
            config.get("ignoreDependencies").unwrap(),
            &json!(["@scope*", "@acme/*", "lodash"])
        );
        assert!(warnings.is_empty());
    }

    #[test]
    fn ignore_deps_inexact_regex_filtered_with_warning() {
        let val = json!(["^(react|vue)$", "lodash"]);
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_ignore_deps(&val, "ignoreDependencies", &mut config, &mut warnings);

        assert_eq!(
            config.get("ignoreDependencies").unwrap(),
            &json!(["lodash"])
        );
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].message.contains("regex pattern"));
    }

    #[test]
    fn ignore_deps_all_regex_no_config_key() {
        let val = json!(["^@a/[0-9]+$", "/^@b/i"]);
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_ignore_deps(&val, "ignoreDependencies", &mut config, &mut warnings);

        assert!(!config.contains_key("ignoreDependencies"));
        assert_eq!(warnings.len(), 2);
    }

    #[test]
    fn ignore_deps_single_string() {
        let val = json!("lodash");
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_ignore_deps(&val, "ignoreDependencies", &mut config, &mut warnings);

        assert_eq!(
            config.get("ignoreDependencies").unwrap(),
            &json!(["lodash"])
        );
    }

    #[test]
    fn ignore_deps_non_string_value_skipped() {
        let val = json!(42);
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_ignore_deps(&val, "ignoreDependencies", &mut config, &mut warnings);

        assert!(!config.contains_key("ignoreDependencies"));
        assert!(warnings.is_empty());
    }

    #[test]
    fn warn_unmappable_fields_detects_known_fields() {
        let obj: JsonMap = serde_json::from_str(r#"{"paths": {}, "compilers": {}}"#).unwrap();
        let mut warnings = Vec::new();
        warn_unmappable_fields(&obj, &mut warnings);

        assert_eq!(warnings.len(), 2);
        let fields: Vec<&str> = warnings.iter().map(|w| w.field.as_str()).collect();
        assert!(fields.contains(&"paths"));
        assert!(fields.contains(&"compilers"));
    }

    #[test]
    fn warn_unmappable_fields_unrelated_keys_no_warnings() {
        let obj: JsonMap = serde_json::from_str(r#"{"entry": ["x"], "rules": {}}"#).unwrap();
        let mut warnings = Vec::new();
        warn_unmappable_fields(&obj, &mut warnings);

        assert!(warnings.is_empty());
    }

    #[test]
    fn warn_unmappable_fields_suggestion_presence() {
        let obj: JsonMap =
            serde_json::from_str(r#"{"ignoreFiles": ["x.ts"], "paths": {}}"#).unwrap();
        let mut warnings = Vec::new();
        warn_unmappable_fields(&obj, &mut warnings);

        let ignore_files_warning = warnings.iter().find(|w| w.field == "ignoreFiles").unwrap();
        let suggestion = ignore_files_warning.suggestion.as_deref().unwrap();
        assert!(suggestion.contains("overrides[].files"));
        assert!(suggestion.contains("rules.unused-file"));
        assert!(suggestion.contains("analysis graph"));
        assert!(!suggestion.contains("ignorePatterns"));
        assert!(!suggestion.contains("ignoreFindings"));

        let paths_warning = warnings.iter().find(|w| w.field == "paths").unwrap();
        assert!(paths_warning.suggestion.is_none());
    }

    fn concrete_suppression_kind(suggestion: &str) -> Option<&str> {
        ["fallow-ignore-next-line ", "fallow-ignore-file "]
            .into_iter()
            .find_map(|directive| suggestion.split_once(directive).map(|(_, tail)| tail))
            .and_then(|tail| tail.split_whitespace().next())
            .filter(|kind| !kind.starts_with('['))
    }

    #[test]
    fn suppression_suggestion_guard_understands_file_directives() {
        assert_eq!(
            concrete_suppression_kind("Use // fallow-ignore-file unused-export"),
            Some("unused-export")
        );
        assert_eq!(
            concrete_suppression_kind("Use // fallow-ignore-file [issue-type]"),
            None
        );
    }

    #[test]
    fn suppression_suggestions_use_recognized_finding_kinds() {
        use fallow_types::suppress::parse_suppression_target;

        for (_, _, suggestion) in KNIP_UNMAPPABLE_FIELDS {
            let Some(suggestion) = suggestion else {
                continue;
            };
            let Some(finding_kind) = concrete_suppression_kind(suggestion) else {
                continue;
            };

            assert!(
                parse_suppression_target(finding_kind).is_some(),
                "suppression suggestion uses unrecognized issue kind {finding_kind:?}: {suggestion}"
            );
        }
    }

    #[test]
    fn warn_unhandled_root_keys_detects_plugins() {
        let obj: JsonMap =
            serde_json::from_str(r#"{"eslint": {"entry": ["a.js"]}, "jest": true}"#).unwrap();
        let mut warnings = Vec::new();
        warn_unhandled_root_keys(&obj, &mut warnings);

        assert_eq!(warnings.len(), 2);
        let fields: Vec<&str> = warnings.iter().map(|w| w.field.as_str()).collect();
        assert!(fields.contains(&"eslint"));
        assert!(fields.contains(&"jest"));
        for w in &warnings {
            assert!(w.suggestion.is_some());
        }
    }

    #[test]
    fn warn_unhandled_root_keys_non_plugin_keys_no_warnings() {
        let obj: JsonMap =
            serde_json::from_str(r#"{"entry": ["x"], "ignore": ["y"], "rules": {}}"#).unwrap();
        let mut warnings = Vec::new();
        warn_unhandled_root_keys(&obj, &mut warnings);

        assert!(warnings.is_empty());
    }

    #[test]
    fn warn_unhandled_root_keys_reports_unsupported_plugin() {
        let obj: JsonMap = serde_json::from_str(r#"{"marko": {"entry": ["src/**/*.marko"]}}"#)
            .expect("valid json");
        let mut warnings = Vec::new();
        warn_unhandled_root_keys(&obj, &mut warnings);

        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].field, "marko");
        assert!(
            warnings[0].message.contains("no fallow plugin equivalent"),
            "{}",
            warnings[0].message
        );
        assert!(warnings[0].suggestion.is_some());
    }

    #[test]
    fn warn_unhandled_root_keys_separates_covered_from_unsupported() {
        let obj: JsonMap =
            serde_json::from_str(r#"{"sveltekit": true, "vue": true}"#).expect("valid json");
        let mut warnings = Vec::new();
        warn_unhandled_root_keys(&obj, &mut warnings);

        let sveltekit = warnings
            .iter()
            .find(|w| w.field == "sveltekit")
            .expect("sveltekit warning");
        assert!(sveltekit.message.contains("auto-detected"));

        let vue = warnings
            .iter()
            .find(|w| w.field == "vue")
            .expect("vue warning");
        assert!(vue.message.contains("no fallow plugin equivalent"));
    }

    #[test]
    fn warn_unhandled_root_keys_reports_a_key_in_neither_table() {
        let obj: JsonMap = serde_json::from_str(r#"{"entries": true}"#).expect("valid json");
        let mut warnings = Vec::new();
        warn_unhandled_root_keys(&obj, &mut warnings);

        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].field, "entries");
        assert!(
            warnings[0].message.contains("unknown knip config key"),
            "{}",
            warnings[0].message
        );
        assert!(
            warnings[0]
                .suggestion
                .as_ref()
                .is_some_and(|s| s.contains(MIGRATION_DOCS_URL))
        );
    }

    #[test]
    fn warn_unhandled_root_keys_stays_quiet_about_documented_unmappable_keys() {
        let obj: JsonMap =
            serde_json::from_str(r#"{"treatTagHintsAsErrors": true, "$schema": "x"}"#)
                .expect("valid json");
        let mut warnings = Vec::new();
        warn_unhandled_root_keys(&obj, &mut warnings);

        assert!(warnings.is_empty(), "{warnings:?}");
    }

    /// `warn_unmappable_fields` owns the documented-unmappable keys, so a
    /// full migration reports `treatTagHintsAsErrors` exactly once while an
    /// sibling in neither table still gets its own warning.
    #[test]
    fn documented_and_unknown_keys_each_warn_once() {
        let obj: JsonMap =
            serde_json::from_str(r#"{"treatTagHintsAsErrors": true, "entries": true}"#)
                .expect("valid json");
        let mut warnings = Vec::new();
        warn_unmappable_fields(&obj, &mut warnings);
        warn_unhandled_root_keys(&obj, &mut warnings);

        let fields: Vec<&str> = warnings.iter().map(|w| w.field.as_str()).collect();
        assert_eq!(
            fields
                .iter()
                .filter(|f| **f == "treatTagHintsAsErrors")
                .count(),
            1,
            "{fields:?}"
        );
        assert_eq!(
            fields.iter().filter(|f| **f == "entries").count(),
            1,
            "{fields:?}"
        );
    }
}
