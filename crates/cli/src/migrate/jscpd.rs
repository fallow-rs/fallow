use super::{MigrationWarning, string_or_array};

/// Docs URL surfaced as a suggestion when a jscpd config key is unknown to the
/// migrator (typo, or an option jscpd added after this table was written).
const MIGRATION_DOCS_URL: &str = "https://fallow.tools/docs/migration/from-jscpd/";

/// jscpd fields that cannot be mapped and generate warnings.
///
/// Together with the fields `duplicate_options_from_jscpd` migrates, this covers
/// every key of jscpd's `IOptions` plus `colors`, so a migration never drops a
/// configured option without reporting it. `colors` is not declared in
/// `IOptions`; jscpd reads it off the config object for its `--colors` flag.
const JSCPD_UNMAPPABLE_FIELDS: &[(&str, &str, Option<&str>)] = &[
    ("maxLines", "No maximum line count limit in fallow", None),
    ("maxSize", "No maximum file size limit in fallow", None),
    (
        "ignorePattern",
        "Content-based ignore patterns are not supported",
        Some(
            "use inline suppression: wrap the block in // fallow-ignore-start code-duplication and // fallow-ignore-end code-duplication",
        ),
    ),
    (
        "reporters",
        "Reporters are not configurable in fallow",
        Some("use --format flag instead (human/json/sarif/compact)"),
    ),
    (
        "output",
        "fallow writes to stdout",
        Some("redirect output with shell: fallow duplication > report.json"),
    ),
    (
        "blame",
        "Git blame integration is not supported in fallow",
        None,
    ),
    ("absolute", "fallow always shows relative paths", None),
    (
        "noSymlinks",
        "Symlink handling is not configurable in fallow",
        None,
    ),
    (
        "ignoreCase",
        "Case-insensitive matching is not supported in fallow",
        None,
    ),
    ("format", "fallow auto-detects JS/TS files", None),
    (
        "formatsExts",
        "Custom file extensions are not configurable in fallow",
        None,
    ),
    ("store", "Store backend is not configurable in fallow", None),
    (
        "tokensToSkip",
        "Token skipping is not configurable in fallow",
        None,
    ),
    (
        "exitCode",
        "Exit codes are not configurable in fallow",
        Some("use the rules system to control which findings cause CI failure"),
    ),
    (
        "pattern",
        "Pattern filtering is not supported in fallow",
        None,
    ),
    (
        "path",
        "Source path configuration is not supported",
        Some("run fallow from the project root directory"),
    ),
    (
        "config",
        "fallow discovers its own config file",
        Some("use --config to point at a specific fallow config"),
    ),
    (
        "cache",
        "Caching is not configured in the config file",
        Some("caching is on by default; pass --no-cache to disable it"),
    ),
    ("gitignore", "fallow always respects .gitignore", None),
    (
        "silent",
        "Output verbosity is not configurable in fallow",
        Some("use --quiet to suppress progress output"),
    ),
    (
        "verbose",
        "Output verbosity is not configurable in fallow",
        None,
    ),
    ("debug", "No debug output mode in fallow", None),
    ("noTips", "fallow does not print tips", None),
    (
        "colors",
        "Color output is not configurable in the config file",
        Some("fallow follows NO_COLOR and TTY detection"),
    ),
    (
        "list",
        "Listing detected formats is not supported in fallow",
        None,
    ),
    (
        "formatsNames",
        "Custom file name mappings are not configurable in fallow",
        None,
    ),
    (
        "storePath",
        "Store backend is not configurable in fallow",
        None,
    ),
    (
        "reportersOptions",
        "Reporters are not configurable in fallow",
        Some("use --format flag instead (human/json/sarif/compact)"),
    ),
    (
        "listeners",
        "Custom listeners are not supported in fallow",
        None,
    ),
    (
        "hashFunction",
        "The duplication hash function is not configurable in fallow",
        None,
    ),
    (
        "executionId",
        "Execution identifiers are not supported in fallow",
        None,
    ),
];

/// jscpd options that migrate into the fallow `duplication` block, plus the
/// `$schema` key a JSON config may carry. A key here is either translated or
/// structural, so the unknown-key ladder in `push_unhandled_jscpd_warnings`
/// must stay quiet about it.
const JSCPD_MIGRATED_FIELDS: &[&str] = &[
    "$schema",
    "ignore",
    "ignoreIdentifiers",
    "ignoreLiterals",
    "minLines",
    "minTokens",
    "mode",
    "skipLocal",
    "threshold",
];

#[cfg(test)]
pub(super) fn migrate_jscpd(
    jscpd: &serde_json::Value,
    config: &mut serde_json::Map<String, serde_json::Value>,
    warnings: &mut Vec<MigrationWarning>,
) {
    migrate_jscpd_with_patterns(
        jscpd,
        config,
        warnings,
        super::v4::config::V3TestPatterns::all(),
    );
}

pub(super) fn migrate_jscpd_with_patterns(
    jscpd: &serde_json::Value,
    config: &mut serde_json::Map<String, serde_json::Value>,
    warnings: &mut Vec<MigrationWarning>,
    live: super::v4::config::V3TestPatterns,
) {
    let Some(obj) = jscpd.as_object() else {
        warnings.push(MigrationWarning {
            source: "jscpd",
            field: "(root)".to_string(),
            message: "expected an object, got something else".to_string(),
            suggestion: None,
        });
        return;
    };

    let duplication = duplicate_options_from_jscpd(obj, warnings, live);
    if !duplication.is_empty() {
        config.insert(
            "duplication".to_string(),
            serde_json::Value::Object(duplication),
        );
    }

    push_unhandled_jscpd_warnings(obj, warnings);
}

fn duplicate_options_from_jscpd(
    obj: &serde_json::Map<String, serde_json::Value>,
    warnings: &mut Vec<MigrationWarning>,
    live: super::v4::config::V3TestPatterns,
) -> serde_json::Map<String, serde_json::Value> {
    let mut duplication = serde_json::Map::new();
    insert_jscpd_numeric_options(obj, &mut duplication);
    insert_jscpd_threshold(obj, &mut duplication, warnings, live);
    insert_jscpd_mode(obj, &mut duplication, warnings);
    insert_jscpd_skip_local(obj, &mut duplication);
    insert_jscpd_ignore(obj, &mut duplication);
    insert_jscpd_normalization(obj, &mut duplication, warnings);
    duplication
}

/// Map jscpd's `ignoreIdentifiers` and `ignoreLiterals` to fallow's
/// `normalization` block.
///
/// jscpd's `ignoreIdentifiers: true` and `"consistent"` require each name to
/// stand for one name on the other side, which is fallow's
/// `consistentIdentifiers`. `"blind"` lets any name match any name, which
/// needs an explicit `false` because `consistentIdentifiers` is on by default.
/// `ignoreLiterals` blinds both string and numeric literals. Without it,
/// `mode: "weak"` keeps string values, as the source tool does.
fn insert_jscpd_normalization(
    obj: &serde_json::Map<String, serde_json::Value>,
    duplication: &mut serde_json::Map<String, serde_json::Value>,
    warnings: &mut Vec<MigrationWarning>,
) {
    let mut normalization = serde_json::Map::new();
    match obj.get("ignoreIdentifiers") {
        Some(serde_json::Value::Bool(true)) => insert_identifiers(&mut normalization, true),
        Some(serde_json::Value::String(value)) if value == "consistent" => {
            insert_identifiers(&mut normalization, true);
        }
        Some(serde_json::Value::String(value)) if value == "blind" => {
            insert_identifiers(&mut normalization, false);
        }
        Some(serde_json::Value::Bool(false)) | None => {}
        Some(other) => warnings.push(MigrationWarning {
            source: "jscpd",
            field: "ignoreIdentifiers".to_string(),
            message: format!("unknown ignoreIdentifiers value `{other}`; not migrated"),
            suggestion: Some("use true, \"consistent\" or \"blind\"".to_string()),
        }),
    }
    if obj
        .get("ignoreLiterals")
        .and_then(serde_json::Value::as_bool)
        == Some(true)
    {
        normalization.insert("ignoreStringValues".to_string(), true.into());
        normalization.insert("ignoreNumericValues".to_string(), true.into());
    } else if obj.get("mode").and_then(serde_json::Value::as_str) == Some("weak") {
        // The source tool's weak mode only skips comments and still compares
        // strings.
        normalization.insert("ignoreStringValues".to_string(), false.into());
    }
    if !normalization.is_empty() {
        duplication.insert(
            "normalization".to_string(),
            serde_json::Value::Object(normalization),
        );
    }
}

fn insert_identifiers(
    normalization: &mut serde_json::Map<String, serde_json::Value>,
    consistent: bool,
) {
    normalization.insert("ignoreIdentifiers".to_string(), true.into());
    normalization.insert("consistentIdentifiers".to_string(), consistent.into());
}

fn insert_jscpd_numeric_options(
    obj: &serde_json::Map<String, serde_json::Value>,
    duplication: &mut serde_json::Map<String, serde_json::Value>,
) {
    if let Some(min_tokens) = obj.get("minTokens").and_then(serde_json::Value::as_u64) {
        duplication.insert(
            "minTokens".to_string(),
            serde_json::Value::Number(min_tokens.into()),
        );
    }

    if let Some(min_lines) = obj.get("minLines").and_then(serde_json::Value::as_u64) {
        duplication.insert(
            "minLines".to_string(),
            serde_json::Value::Number(min_lines.into()),
        );
    }
}

/// jscpd counts test files, and fallow leaves them out by default. The gate
/// must count the same files, or it can pass without a warning.
fn insert_jscpd_threshold(
    obj: &serde_json::Map<String, serde_json::Value>,
    duplication: &mut serde_json::Map<String, serde_json::Value>,
    warnings: &mut Vec<MigrationWarning>,
    live: super::v4::config::V3TestPatterns,
) {
    // `null` is the jscpd default: no gate.
    let Some(value) = obj.get("threshold").filter(|value| !value.is_null()) else {
        return;
    };
    let mut warn = |message: String, suggestion: Option<String>| {
        warnings.push(MigrationWarning {
            source: "jscpd",
            field: "threshold".to_string(),
            message,
            suggestion,
        });
    };
    let Some(threshold) = value
        .as_f64()
        .filter(|threshold| (0.0..=100.0).contains(threshold))
    else {
        warn(
            format!("expected a number from 0 to 100, got `{value}`; not migrated"),
            Some("set duplication.threshold to keep a duplication gate".to_string()),
        );
        return;
    };
    duplication.insert("threshold".to_string(), threshold.into());
    duplication.insert("tests".to_string(), serde_json::json!({"ignore": false}));
    let ignored = obj.get("ignore").map(string_or_array).unwrap_or_default();
    let missing: Vec<String> = live
        .iter()
        .filter(|pattern| !ignored.iter().any(|known| known == *pattern))
        .map(|pattern| format!("\"{pattern}\""))
        .collect();
    let counts = "The migrated gate counts test files, as jscpd does.";
    if missing.is_empty() {
        warn(counts.to_string(), None);
    } else {
        warn(
            format!(
                "{counts} The percentage can be higher than in Fallow 3, which skipped some test files."
            ),
            Some(format!(
                "to skip the same test files as Fallow 3, add {} to duplication.ignore",
                missing.join(", ")
            )),
        );
    }
}

fn insert_jscpd_mode(
    obj: &serde_json::Map<String, serde_json::Value>,
    duplication: &mut serde_json::Map<String, serde_json::Value>,
    warnings: &mut Vec<MigrationWarning>,
) {
    if let Some(mode_str) = obj.get("mode").and_then(|v| v.as_str()) {
        let fallow_mode = match mode_str {
            "strict" | "mild" => Some("exact"),
            "weak" => {
                warnings.push(MigrationWarning {
                    source: "jscpd",
                    field: "mode".to_string(),
                    message: "Fallow has no \"weak\" mode. The Fallow modes are exact, structural and loose. \
                              jscpd compares lexer tokens, and Fallow compares AST tokens."
                        .to_string(),
                    suggestion: Some(
                        "Fallow uses exact mode. Check the matches, or set duplication.mode to structural or loose"
                            .to_string(),
                    ),
                });
                Some("exact")
            }
            other => {
                warnings.push(MigrationWarning {
                    source: "jscpd",
                    field: "mode".to_string(),
                    message: format!("unknown mode `{other}`, defaulting to \"exact\""),
                    suggestion: None,
                });
                None
            }
        };
        if let Some(mode) = fallow_mode {
            duplication.insert(
                "mode".to_string(),
                serde_json::Value::String(mode.to_string()),
            );
        }
    }
}

fn insert_jscpd_skip_local(
    obj: &serde_json::Map<String, serde_json::Value>,
    duplication: &mut serde_json::Map<String, serde_json::Value>,
) {
    if let Some(skip_local) = obj.get("skipLocal").and_then(serde_json::Value::as_bool) {
        duplication.insert("skipLocal".to_string(), serde_json::Value::Bool(skip_local));
    }
}

fn insert_jscpd_ignore(
    obj: &serde_json::Map<String, serde_json::Value>,
    duplication: &mut serde_json::Map<String, serde_json::Value>,
) {
    if let Some(ignore_val) = obj.get("ignore") {
        let ignores = string_or_array(ignore_val);
        if !ignores.is_empty() {
            duplication.insert(
                "ignore".to_string(),
                serde_json::Value::Array(
                    ignores.into_iter().map(serde_json::Value::String).collect(),
                ),
            );
        }
    }
}

/// Warn about every configured jscpd option the migration did not translate.
///
/// A documented-unmappable option is reported with its own explanation, in
/// table order. An option in neither the migrated nor the unmappable table is
/// reported as unknown, so a key outside both tables is never spread into
/// nothing.
fn push_unhandled_jscpd_warnings(
    obj: &serde_json::Map<String, serde_json::Value>,
    warnings: &mut Vec<MigrationWarning>,
) {
    for (field, message, suggestion) in JSCPD_UNMAPPABLE_FIELDS {
        if obj.contains_key(*field) {
            warnings.push(MigrationWarning {
                source: "jscpd",
                field: (*field).to_string(),
                message: (*message).to_string(),
                suggestion: suggestion.map(std::string::ToString::to_string),
            });
        }
    }

    for key in obj.keys() {
        if JSCPD_MIGRATED_FIELDS.contains(&key.as_str())
            || JSCPD_UNMAPPABLE_FIELDS
                .iter()
                .any(|(field, _, _)| *field == key.as_str())
        {
            continue;
        }
        warnings.push(MigrationWarning {
            source: "jscpd",
            field: key.clone(),
            message: format!("unknown jscpd option `{key}`; not migrated"),
            suggestion: Some(format!(
                "check for a typo or report the missing mapping at {MIGRATION_DOCS_URL}"
            )),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::v4::config::V3_TEST_PATTERNS;
    use super::*;

    fn empty_config() -> serde_json::Map<String, serde_json::Value> {
        serde_json::Map::new()
    }

    #[test]
    fn migrate_jscpd_basic() {
        let jscpd: serde_json::Value =
            serde_json::from_str(r#"{"minTokens": 100, "minLines": 10, "threshold": 5.0}"#)
                .unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_jscpd(&jscpd, &mut config, &mut warnings);

        let duplication = config.get("duplication").unwrap().as_object().unwrap();
        assert_eq!(duplication.get("minTokens").unwrap(), 100);
        assert_eq!(duplication.get("minLines").unwrap(), 10);
        assert_eq!(duplication.get("threshold").unwrap(), 5.0);
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].field, "threshold");
    }

    #[test]
    fn migrate_jscpd_mode_weak_warns() {
        let jscpd: serde_json::Value = serde_json::from_str(r#"{"mode": "weak"}"#).unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_jscpd(&jscpd, &mut config, &mut warnings);

        let duplication = config.get("duplication").unwrap().as_object().unwrap();
        assert_eq!(duplication.get("mode").unwrap(), "exact");
        assert_eq!(warnings.len(), 1);
        assert!(
            warnings[0].message.contains("exact, structural and loose"),
            "{}",
            warnings[0].message
        );
    }

    #[test]
    fn migrate_jscpd_consistent_identifiers_and_literals() {
        for value in ["true", r#""consistent""#] {
            let jscpd: serde_json::Value = serde_json::from_str(&format!(
                r#"{{"ignoreIdentifiers": {value}, "ignoreLiterals": false}}"#
            ))
            .unwrap();
            let mut config = empty_config();
            let mut warnings = vec![];
            migrate_jscpd(&jscpd, &mut config, &mut warnings);
            assert!(warnings.is_empty(), "{warnings:?}");
            let normalization = &config["duplication"]["normalization"];
            assert_eq!(normalization["ignoreIdentifiers"], true);
            assert_eq!(normalization["consistentIdentifiers"], true);
            assert!(normalization.get("ignoreStringValues").is_none());
        }
    }

    #[test]
    fn migrate_jscpd_blind_identifiers_and_ignored_literals() {
        let jscpd: serde_json::Value =
            serde_json::from_str(r#"{"ignoreIdentifiers": "blind", "ignoreLiterals": true}"#)
                .unwrap();
        let mut config = empty_config();
        let mut warnings = vec![];
        migrate_jscpd(&jscpd, &mut config, &mut warnings);
        assert!(warnings.is_empty(), "{warnings:?}");
        let normalization = &config["duplication"]["normalization"];
        assert_eq!(normalization["ignoreIdentifiers"], true);
        assert_eq!(normalization["consistentIdentifiers"], false);
        assert_eq!(normalization["ignoreStringValues"], true);
        assert_eq!(normalization["ignoreNumericValues"], true);
    }

    #[test]
    fn migrate_jscpd_weak_mode_keeps_string_values() {
        for literals in ["", r#", "ignoreLiterals": false"#] {
            let jscpd: serde_json::Value =
                serde_json::from_str(&format!(r#"{{"mode": "weak"{literals}}}"#)).unwrap();
            let mut config = empty_config();
            let mut warnings = vec![];
            migrate_jscpd(&jscpd, &mut config, &mut warnings);
            let normalization = &config["duplication"]["normalization"];
            assert_eq!(normalization["ignoreStringValues"], false, "{literals}");
        }
    }

    #[test]
    fn migrate_jscpd_weak_mode_with_ignored_literals_blinds_strings() {
        let jscpd: serde_json::Value =
            serde_json::from_str(r#"{"mode": "weak", "ignoreLiterals": true}"#).unwrap();
        let mut config = empty_config();
        let mut warnings = vec![];
        migrate_jscpd(&jscpd, &mut config, &mut warnings);
        assert_eq!(
            config["duplication"]["normalization"]["ignoreStringValues"],
            true
        );
    }

    #[test]
    fn migrate_jscpd_unknown_identifiers_value_warns() {
        let jscpd: serde_json::Value =
            serde_json::from_str(r#"{"ignoreIdentifiers": "loose"}"#).unwrap();
        let mut config = empty_config();
        let mut warnings = vec![];
        migrate_jscpd(&jscpd, &mut config, &mut warnings);
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].field, "ignoreIdentifiers");
        assert!(config.get("duplication").is_none());
    }

    #[test]
    fn migrate_jscpd_skip_local() {
        let jscpd: serde_json::Value = serde_json::from_str(r#"{"skipLocal": true}"#).unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_jscpd(&jscpd, &mut config, &mut warnings);

        let duplication = config.get("duplication").unwrap().as_object().unwrap();
        assert_eq!(duplication.get("skipLocal").unwrap(), true);
    }

    #[test]
    fn migrate_jscpd_ignore_patterns() {
        let jscpd: serde_json::Value =
            serde_json::from_str(r#"{"ignore": ["**/*.test.ts", "dist/**"]}"#).unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_jscpd(&jscpd, &mut config, &mut warnings);

        let duplication = config.get("duplication").unwrap().as_object().unwrap();
        assert_eq!(
            duplication.get("ignore").unwrap(),
            &serde_json::json!(["**/*.test.ts", "dist/**"])
        );
    }

    #[test]
    fn migrate_jscpd_non_object_root_warns() {
        let jscpd = serde_json::json!("not an object");
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_jscpd(&jscpd, &mut config, &mut warnings);

        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].field, "(root)");
        assert!(warnings[0].message.contains("expected an object"));
        assert!(config.is_empty());
    }

    #[test]
    fn migrate_jscpd_mode_strict() {
        let jscpd: serde_json::Value = serde_json::from_str(r#"{"mode": "strict"}"#).unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_jscpd(&jscpd, &mut config, &mut warnings);

        let duplication = config.get("duplication").unwrap().as_object().unwrap();
        assert_eq!(duplication.get("mode").unwrap(), "exact");
        assert!(warnings.is_empty());
    }

    #[test]
    fn migrate_jscpd_mode_unknown() {
        let jscpd: serde_json::Value = serde_json::from_str(r#"{"mode": "experimental"}"#).unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_jscpd(&jscpd, &mut config, &mut warnings);

        let duplication = config.get("duplication");
        if let Some(duplication) = duplication {
            assert!(duplication.get("mode").is_none());
        }
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].message.contains("unknown mode"));
        assert!(warnings[0].message.contains("experimental"));
    }

    #[test]
    fn migrate_jscpd_ignore_single_string() {
        let jscpd: serde_json::Value = serde_json::from_str(r#"{"ignore": "dist/**"}"#).unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_jscpd(&jscpd, &mut config, &mut warnings);

        let duplication = config.get("duplication").unwrap().as_object().unwrap();
        assert_eq!(
            duplication.get("ignore").unwrap(),
            &serde_json::json!(["dist/**"])
        );
    }

    #[test]
    fn migrate_jscpd_empty_ignore_array() {
        let jscpd: serde_json::Value = serde_json::from_str(r#"{"ignore": []}"#).unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_jscpd(&jscpd, &mut config, &mut warnings);

        if let Some(duplication) = config.get("duplication") {
            assert!(duplication.get("ignore").is_none());
        }
    }

    #[test]
    fn migrate_jscpd_threshold_integer() {
        let jscpd: serde_json::Value = serde_json::from_str(r#"{"threshold": 10}"#).unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_jscpd(&jscpd, &mut config, &mut warnings);

        let mut config = serde_json::Value::Object(config);
        crate::migrate::duplication::pin_duplication_mode(&mut config);
        let duplication = config.get("duplication").unwrap().as_object().unwrap();
        assert_eq!(duplication.get("threshold").unwrap(), 10.0);
        assert_eq!(duplication["mode"], "exact");
    }

    #[test]
    fn migrate_jscpd_threshold_keeps_test_files() {
        let patterns = V3_TEST_PATTERNS.map(|pattern| format!("\"{pattern}\""));
        let all = format!(
            "to skip the same test files as Fallow 3, add {} to duplication.ignore",
            patterns.join(", ")
        );
        let counts = "The migrated gate counts test files, as jscpd does.";
        let higher = format!(
            "{counts} The percentage can be higher than in Fallow 3, which skipped some test files."
        );
        let rejected =
            |value: &str| format!("expected a number from 0 to 100, got `{value}`; not migrated");
        let some = "to skip the same test files as Fallow 3, add \"**/*.spec.*\", \"**/__mocks__/**\" to duplication.ignore";
        let invalid = "set duplication.threshold to keep a duplication gate";
        for (jscpd, keeps, notes) in [
            (
                serde_json::json!({"threshold": 5}),
                true,
                vec![(higher.clone(), Some(all.as_str()))],
            ),
            (
                serde_json::json!({"threshold": 0}),
                true,
                vec![(higher.clone(), Some(all.as_str()))],
            ),
            (
                serde_json::json!({"threshold": 5, "ignore": ["**/*.test.*", "**/__tests__/**"]}),
                true,
                vec![(higher, Some(some))],
            ),
            (
                serde_json::json!({"threshold": 5, "ignore": V3_TEST_PATTERNS}),
                true,
                vec![(counts.to_string(), None)],
            ),
            // Without a gate, the new default applies.
            (serde_json::json!({"minTokens": 50}), false, vec![]),
            (
                serde_json::json!({"threshold": null, "minTokens": 50}),
                false,
                vec![],
            ),
            // Fallow does not load a config with these limits.
            (
                serde_json::json!({"threshold": -1, "minTokens": 50}),
                false,
                vec![(rejected("-1"), Some(invalid))],
            ),
            (
                serde_json::json!({"threshold": 101, "minTokens": 50}),
                false,
                vec![(rejected("101"), Some(invalid))],
            ),
            (
                serde_json::json!({"threshold": "5", "minTokens": 50}),
                false,
                vec![(rejected("\"5\""), Some(invalid))],
            ),
        ] {
            let mut config = empty_config();
            let mut warnings = Vec::new();
            migrate_jscpd(&jscpd, &mut config, &mut warnings);

            let duplication = &config["duplication"];
            let tests = keeps.then(|| serde_json::json!({"ignore": false}));
            assert_eq!(duplication.get("tests"), tests.as_ref(), "{jscpd}");
            assert_eq!(duplication.get("threshold").is_some(), keeps, "{jscpd}");
            let found: Vec<_> = warnings
                .into_iter()
                .map(|w| (w.message, w.suggestion))
                .collect();
            let notes: Vec<_> = notes
                .into_iter()
                .map(|(message, suggestion)| (message, suggestion.map(str::to_string)))
                .collect();
            assert_eq!(found, notes, "{jscpd}");
        }
    }

    #[test]
    fn migrate_jscpd_all_unmappable_fields() {
        let jscpd: serde_json::Value = serde_json::from_str(
            r#"{
                "minTokens": 50,
                "maxLines": 1000,
                "maxSize": "100kb",
                "ignorePattern": ["foo"],
                "reporters": ["console"],
                "output": "./reports",
                "blame": true,
                "absolute": true,
                "noSymlinks": true,
                "ignoreCase": true,
                "format": ["javascript"],
                "formatsExts": {"js": ["mjs"]},
                "store": "redis",
                "tokensToSkip": ["if"],
                "exitCode": 1,
                "pattern": "*.ts",
                "path": ["src/"],
                "config": ".jscpd.json",
                "cache": true,
                "gitignore": true,
                "silent": true,
                "verbose": true,
                "debug": true,
                "noTips": true,
                "colors": false,
                "list": true,
                "formatsNames": {"javascript": ["Jakefile"]},
                "storePath": "./.jscpd",
                "reportersOptions": {},
                "listeners": ["log"],
                "hashFunction": "md5",
                "executionId": "run-1"
            }"#,
        )
        .unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_jscpd(&jscpd, &mut config, &mut warnings);

        assert_eq!(warnings.len(), JSCPD_UNMAPPABLE_FIELDS.len());

        let warning_fields: Vec<&str> = warnings.iter().map(|w| w.field.as_str()).collect();
        for expected in [
            "maxLines",
            "maxSize",
            "ignorePattern",
            "reporters",
            "output",
            "blame",
            "absolute",
            "noSymlinks",
            "ignoreCase",
            "format",
            "formatsExts",
            "store",
            "tokensToSkip",
            "exitCode",
            "pattern",
            "path",
        ] {
            assert!(
                warning_fields.contains(&expected),
                "missing warning for `{expected}`"
            );
        }

        for w in &warnings {
            assert_eq!(w.source, "jscpd");
        }

        let by_field = |f: &str| warnings.iter().find(|w| w.field == f).unwrap();
        assert_eq!(
            by_field("maxLines").message,
            "No maximum line count limit in fallow"
        );
        assert_eq!(
            by_field("reporters").message,
            "Reporters are not configurable in fallow"
        );
    }

    #[test]
    fn migrate_jscpd_complex_full_config() {
        let jscpd: serde_json::Value = serde_json::from_str(
            r#"{
                "minTokens": 75,
                "minLines": 8,
                "threshold": 3.5,
                "mode": "weak",
                "skipLocal": true,
                "ignore": ["**/vendor/**", "dist/**"],
                "maxLines": 5000,
                "reporters": ["json"],
                "blame": false
            }"#,
        )
        .unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_jscpd(&jscpd, &mut config, &mut warnings);

        let duplication = config.get("duplication").unwrap().as_object().unwrap();
        assert_eq!(duplication.get("minTokens").unwrap(), 75);
        assert_eq!(duplication.get("minLines").unwrap(), 8);
        assert_eq!(duplication.get("threshold").unwrap(), 3.5);
        assert_eq!(duplication.get("mode").unwrap(), "exact");
        assert_eq!(duplication.get("skipLocal").unwrap(), true);
        assert_eq!(
            duplication.get("ignore").unwrap(),
            &serde_json::json!(["**/vendor/**", "dist/**"])
        );

        assert_eq!(warnings.len(), 5);
        let warning_fields: Vec<&str> = warnings.iter().map(|w| w.field.as_str()).collect();
        assert!(warning_fields.contains(&"threshold"));
        assert!(warning_fields.contains(&"mode"));
        assert!(warning_fields.contains(&"maxLines"));
        assert!(warning_fields.contains(&"reporters"));
        assert!(warning_fields.contains(&"blame"));
    }

    #[test]
    fn migrate_jscpd_non_numeric_min_tokens_ignored() {
        let jscpd: serde_json::Value = serde_json::from_str(r#"{"minTokens": "fifty"}"#).unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_jscpd(&jscpd, &mut config, &mut warnings);

        assert!(!config.contains_key("duplication"));
    }

    #[test]
    fn migrate_jscpd_non_numeric_min_lines_ignored() {
        let jscpd: serde_json::Value = serde_json::from_str(r#"{"minLines": "ten"}"#).unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_jscpd(&jscpd, &mut config, &mut warnings);

        assert!(!config.contains_key("duplication"));
    }

    #[test]
    fn migrate_jscpd_mode_non_string_ignored() {
        let jscpd: serde_json::Value = serde_json::from_str(r#"{"mode": 42}"#).unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_jscpd(&jscpd, &mut config, &mut warnings);

        assert!(!config.contains_key("duplication"));
        assert!(warnings.is_empty());
    }

    #[test]
    fn migrate_jscpd_threshold_non_numeric_ignored() {
        let jscpd: serde_json::Value = serde_json::from_str(r#"{"threshold": "high"}"#).unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_jscpd(&jscpd, &mut config, &mut warnings);

        assert!(!config.contains_key("duplication"));
    }

    #[test]
    fn migrate_jscpd_skip_local_non_bool_ignored() {
        let jscpd: serde_json::Value = serde_json::from_str(r#"{"skipLocal": "yes"}"#).unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_jscpd(&jscpd, &mut config, &mut warnings);

        assert!(!config.contains_key("duplication"));
    }

    #[test]
    fn migrate_jscpd_ignore_mixed_types() {
        let jscpd: serde_json::Value =
            serde_json::from_str(r#"{"ignore": ["dist/**", 42, true]}"#).unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_jscpd(&jscpd, &mut config, &mut warnings);

        let duplication = config.get("duplication").unwrap().as_object().unwrap();
        assert_eq!(
            duplication.get("ignore").unwrap(),
            &serde_json::json!(["dist/**"])
        );
    }

    #[test]
    fn migrate_jscpd_only_unmappable_fields_no_duplication_key() {
        let jscpd: serde_json::Value =
            serde_json::from_str(r#"{"maxLines": 1000, "blame": true, "reporters": ["json"]}"#)
                .unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_jscpd(&jscpd, &mut config, &mut warnings);

        assert!(!config.contains_key("duplication"));
        assert_eq!(warnings.len(), 3);
    }

    /// Every key of jscpd's `IOptions`, plus `colors`, which jscpd reads off
    /// the config object for its `--colors` flag without declaring it in
    /// `IOptions`. A configured option must either reach the fallow
    /// `duplication` block or produce a warning, never vanish.
    const JSCPD_OPTIONS: &[&str] = &[
        "absolute",
        "blame",
        "cache",
        "colors",
        "config",
        "debug",
        "executionId",
        "exitCode",
        "format",
        "formatsExts",
        "formatsNames",
        "gitignore",
        "hashFunction",
        "ignore",
        "ignoreCase",
        "ignoreIdentifiers",
        "ignoreLiterals",
        "ignorePattern",
        "list",
        "listeners",
        "maxLines",
        "maxSize",
        "minLines",
        "minTokens",
        "mode",
        "noSymlinks",
        "noTips",
        "output",
        "path",
        "pattern",
        "reporters",
        "reportersOptions",
        "silent",
        "skipLocal",
        "storePath",
        "store",
        "threshold",
        "tokensToSkip",
        "verbose",
    ];

    #[test]
    fn every_jscpd_option_is_mapped_or_reported() {
        for option in JSCPD_OPTIONS {
            let mapped = JSCPD_MIGRATED_FIELDS.contains(option);
            let reported = JSCPD_UNMAPPABLE_FIELDS.iter().any(|(f, _, _)| f == option);
            assert!(
                mapped ^ reported,
                "jscpd option `{option}` should be either migrated or reported, not neither or both"
            );
        }
    }

    #[test]
    fn unmappable_jscpd_fields_are_real_jscpd_options() {
        for (field, _, _) in JSCPD_UNMAPPABLE_FIELDS {
            assert!(
                JSCPD_OPTIONS.contains(field),
                "JSCPD_UNMAPPABLE_FIELDS entry `{field}` is not a jscpd option"
            );
        }
    }

    #[test]
    fn unmappable_jscpd_fields_have_no_duplicates() {
        let mut seen = rustc_hash::FxHashSet::default();
        for (field, _, _) in JSCPD_UNMAPPABLE_FIELDS {
            assert!(
                seen.insert(*field),
                "JSCPD_UNMAPPABLE_FIELDS has duplicate entry `{field}`"
            );
        }
    }

    /// `$schema` is structural rather than an option, so it is the one entry
    /// that does not have to appear in jscpd's own option list.
    #[test]
    fn migrated_jscpd_fields_are_real_jscpd_options() {
        for field in JSCPD_MIGRATED_FIELDS {
            if *field == "$schema" {
                continue;
            }
            assert!(
                JSCPD_OPTIONS.contains(field),
                "JSCPD_MIGRATED_FIELDS entry `{field}` is not a jscpd option"
            );
        }
    }

    #[test]
    fn unknown_jscpd_option_is_reported() {
        let jscpd: serde_json::Value =
            serde_json::from_str(r#"{"minTokens": 50, "treatHintsAsErrors": true}"#).unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_jscpd(&jscpd, &mut config, &mut warnings);

        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].field, "treatHintsAsErrors");
        assert!(
            warnings[0].message.contains("unknown jscpd option"),
            "{}",
            warnings[0].message
        );
        let duplication = config.get("duplication").unwrap().as_object().unwrap();
        assert_eq!(duplication.get("minTokens").unwrap(), 50);
    }

    #[test]
    fn schema_key_is_not_reported_as_unknown() {
        let jscpd: serde_json::Value =
            serde_json::from_str(r#"{"$schema": "https://example.test/jscpd.json"}"#).unwrap();
        let mut config = empty_config();
        let mut warnings = Vec::new();
        migrate_jscpd(&jscpd, &mut config, &mut warnings);

        assert!(warnings.is_empty(), "{warnings:?}");
    }
}
