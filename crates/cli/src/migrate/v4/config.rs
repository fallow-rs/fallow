use super::rule_codes::{correct_rules, pin_severities};
use super::support;
use serde_json::{Map, Value, json};

type Object = Map<String, Value>;

pub(super) fn embedded_baseline(mut value: Value) -> Result<support::RegressionBaseline, String> {
    if let Some(counts) = value.as_object_mut()
        && let Some(total) = counts.remove("totalIssues")
        && counts.insert("totalFindings".into(), total).is_some()
    {
        return Err("Conflicting totalIssues and totalFindings regression counts".into());
    }
    serde_json::from_value(value).map_err(|e| e.to_string())
}

/// Returns the test-file settings that the upgrade pinned for v3 compatibility.
pub(super) fn upgrade(
    config: &mut Value,
    effective: &Value,
    preserve: bool,
    notes: &mut Vec<String>,
) -> Result<PinnedTestFiles, String> {
    if let Some(rules) = config.get_mut("rules") {
        super::security::remove_top_level_security_off(rules, notes);
    }
    super::promoted::upgrade(config, effective, preserve, notes)?;
    super::security::upgrade_security(config, effective, preserve, notes)?;
    if let Some(rules) = config.get_mut("rules") {
        correct_rules(rules, &effective["rules"], "rules", notes)?;
    }
    if let Some(overrides) = config.get_mut("overrides").and_then(Value::as_array_mut) {
        for (index, item) in overrides.iter_mut().enumerate() {
            if let Some(rules) = item.get_mut("rules") {
                correct_rules(
                    rules,
                    &Value::Null,
                    &format!("overrides[{index}].rules"),
                    notes,
                )?;
            }
        }
    }
    if preserve {
        pin_severities(config, effective)?;
    }
    super::config_names::to_v4(config)?;
    move_paths(config, notes)?;
    if let Some(value) = config
        .pointer("/regression/baseline")
        .filter(|v| !v.is_null())
    {
        let baseline = embedded_baseline(value.clone())?;
        let known = json!(baseline);
        if let Some(fields) = config["regression"]["baseline"].as_object()
            && let Some(key) = fields.keys().find(|k| {
                known.get(*k).is_none()
                    && !matches!(k.as_str(), "constantParameters" | "totalIssues")
            })
        {
            return Err(format!(
                "Unknown count regression.baseline.{key}. Check this value before migration."
            ));
        }
        notes.push(
            "Use --regression-baseline fallow-regression.json with --fail-on-regression.".into(),
        );
    }
    config
        .as_object_mut()
        .ok_or("Expected a config object")?
        .remove("regression");
    notes.extend(inherited_patterns_note(config, effective));
    upgrade_duplication(config, effective, preserve, notes)
}

pub(super) fn section<'a>(config: &'a mut Value, key: &str) -> Result<&'a mut Object, String> {
    config
        .as_object_mut()
        .ok_or("Expected a config object")?
        .entry(key)
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| format!("{key} must be an object"))
}

pub(super) fn move_paths(config: &mut Value, notes: &mut Vec<String>) -> Result<(), String> {
    for name in ["deadCode", "health", "dupes"] {
        let old = format!("{name}Baseline");
        let Some(path) = config
            .get_mut("audit")
            .and_then(Value::as_object_mut)
            .and_then(|audit| audit.remove(&old))
        else {
            continue;
        };
        if path.is_null() {
            continue;
        }
        let paths = section(config, "baselines")?;
        let name = match name {
            "deadCode" => "dead_code",
            "dupes" => "duplication",
            _ => name,
        };
        if paths
            .insert(name.into(), path.clone())
            .is_some_and(|prior| prior != path)
        {
            return Err(format!("Conflicting paths for baselines.{name}"));
        }
        let command = if name == "dead_code" {
            "dead-code"
        } else {
            name
        };
        let file = path.as_str().unwrap_or("the baseline file");
        notes.push(format!(
            "audit.{old} moves to baselines.{name}. Both `fallow {command}` and bare `fallow` will compare against {file} and hide matching findings, as `fallow audit` does."
        ));
    }
    if config["audit"].as_object().is_some_and(Object::is_empty)
        && let Some(root) = config.as_object_mut()
    {
        root.remove("audit");
    }
    Ok(())
}

/// The built-in duplication ignores of v3 that v4 does not have in `ignoreDefaults`.
const V3_TEST_PATTERNS: [&str; 4] = [
    "**/*.test.*",
    "**/*.spec.*",
    "**/__tests__/**",
    "**/__mocks__/**",
];

/// Test-file settings pinned during duplication migration to preserve the v3 file set.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct PinnedTestFiles {
    pub added: Vec<&'static str>,
    pub set_tests_ignore_false: bool,
}

pub(super) fn test_patterns_note(pinned: &PinnedTestFiles) -> Option<String> {
    match (!pinned.added.is_empty(), pinned.set_tests_ignore_false) {
        (true, true) => Some(format!(
            "Set duplication.tests.ignore to false and added {} to duplication.ignore to keep the v3 duplication file set. V4 excludes all detected test files by default; remove these settings to use the v4 default.",
            pinned.added.join(", ")
        )),
        (true, false) => Some(format!(
            "Added {} to duplication.ignore to keep the v3 duplication file set. V4 excludes all detected test files by default; remove these patterns to use the v4 default.",
            pinned.added.join(", ")
        )),
        (false, true) => Some(
            "Set duplication.tests.ignore to false to keep the v3 duplication file set. V4 excludes all detected test files by default; remove duplication.tests.ignore to use the v4 default."
                .to_owned(),
        ),
        (false, false) => None,
    }
}

fn set_tests_ignore_false(section: &mut Object) -> Result<(), String> {
    let tests = section
        .entry("tests")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("duplication.tests must be an object")?;
    tests.insert("ignore".into(), false.into());
    Ok(())
}

/// What the config says about the files that v3 did not analyze.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct DuplicationFiles {
    /// The config excludes the v3 test patterns, or the project turned the
    /// built-in ignores off.
    pub settled: bool,
    pub sets_symlinks: bool,
}

impl DuplicationFiles {
    pub(super) fn from_config(config: &Value) -> Self {
        let section = config
            .get("duplication")
            .unwrap_or_else(|| &config["duplicates"]);
        Self {
            settled: section["ignoreDefaults"] == false
                || section.pointer("/tests/ignore") == Some(&true.into())
                || has_test_patterns(&section["ignore"]),
            sets_symlinks: !section["ignoreSymlinks"].is_null(),
        }
    }

    /// The manual step for a threshold outside the config. The scan finds it
    /// after the upgrade wrote the config, so the user adds the settings.
    pub(super) fn advice(self) -> String {
        let symlinks = if self.sets_symlinks {
            ""
        } else {
            "set `duplication.ignoreSymlinks` to `false`, "
        };
        format!(
            "This duplication threshold can change in v4. V4 excludes all detected test files by default, while v3 skipped only four test patterns. To keep the v3 file set, {symlinks}set `duplication.tests.ignore` to `false` and add {} to `duplication.ignore` in the config.",
            V3_TEST_PATTERNS
                .map(|pattern| format!("`{pattern}`"))
                .join(", ")
        )
    }
}

fn has_test_patterns(ignore: &Value) -> bool {
    let list = ignore.as_array().map_or(&[][..], Vec::as_slice);
    V3_TEST_PATTERNS
        .iter()
        .all(|pattern| list.iter().any(|known| known == pattern))
}

/// V3 analyzed the test files of a config with `ignoreDefaults: false`. The
/// migration of its parent can add the test patterns, and the config inherits
/// them.
fn inherited_patterns_note(config: &Value, effective: &Value) -> Option<String> {
    let get = |value: &Value, key: &str| {
        let section = ["duplication", "duplicates"];
        section
            .iter()
            .find_map(|name| value.get(name)?.get(key))
            .cloned()
    };
    let inherited = get(effective, "ignore")?;
    if get(config, "ignoreDefaults") != Some(false.into())
        || get(config, "ignore").is_some()
        || !has_test_patterns(&inherited)
    {
        return None;
    }
    let mut rest = inherited;
    if let Some(list) = rest.as_array_mut() {
        list.retain(|known| V3_TEST_PATTERNS.iter().all(|pattern| known != pattern));
    }
    Some(format!(
        "The config sets duplication.ignoreDefaults to false and inherits a duplication.ignore list with test patterns. If the migration added these patterns to the extended config, set duplication.ignore to {rest} in this config. Without this change, v4 skips test files that v3 analyzed."
    ))
}

/// A v4 container records the file set. Keep it when the config leaves the
/// file set implicit and the upgrade would pin the v3 default.
pub(super) fn keep_recorded_files(
    before: &Value,
    after: &mut Value,
    saved: &support::SavedDuplication,
    pinned: &mut PinnedTestFiles,
) {
    let own = |key: &str| {
        let section = ["duplicates", "duplication"];
        section.iter().find_map(|name| before.get(name)?.get(key))
    };
    let Some(section) = after.get_mut("duplication").and_then(Value::as_object_mut) else {
        return;
    };
    if let Some(recorded) = &saved.ignore
        && !pinned
            .added
            .iter()
            .all(|pattern| recorded.iter().any(|known| known == pattern))
    {
        match own("ignore") {
            Some(list) => section.insert("ignore".into(), list.clone()),
            None => section.remove("ignore"),
        };
        pinned.added.clear();
    }
    if let Some(ignore) = saved.ignore_symlinks
        && own("ignoreSymlinks").is_none()
        && let Some(setting) = section.get_mut("ignoreSymlinks")
    {
        *setting = ignore.into();
    }
    if let Some(tests_ignore) = saved.tests_ignore
        && own("tests").and_then(|tests| tests.get("ignore")).is_none()
        && pinned.set_tests_ignore_false
        && tests_ignore
    {
        match own("tests") {
            Some(tests) => section.insert("tests".into(), tests.clone()),
            None => section.remove("tests"),
        };
        pinned.set_tests_ignore_false = false;
    }
}

fn preserve_v3_test_opt_in(
    config: &mut Value,
    current: &Value,
    notes: &mut Vec<String>,
) -> Result<bool, String> {
    if current.pointer("/tests/ignore").is_some() {
        return Ok(false);
    }
    let note = if current["ignoreDefaults"] == false {
        "Set duplication.tests.ignore to false. V3 analyzed test files when ignoreDefaults was false, and v4 excludes detected test files by default. Remove duplication.tests.ignore to exclude tests."
    } else if current.pointer("/tests/minTokens").is_some()
        || current.pointer("/tests/minLines").is_some()
    {
        "Set duplication.tests.ignore to false so duplication.tests minimums still apply. V4 excludes detected test files by default."
    } else {
        return Ok(false);
    };
    set_tests_ignore_false(section(config, "duplication")?)?;
    notes.push(note.into());
    Ok(true)
}

fn pin_v3_duplication_files(
    section: &mut Object,
    current: &Value,
    opted_in_tests: bool,
) -> Result<PinnedTestFiles, String> {
    if current["ignoreSymlinks"].is_null() {
        section.insert("ignoreSymlinks".into(), false.into());
    }
    if current["ignoreDefaults"] == false || current.pointer("/tests/ignore") == Some(&true.into())
    {
        return Ok(PinnedTestFiles::default());
    }
    let mut pinned = PinnedTestFiles::default();
    if !opted_in_tests && current.pointer("/tests/ignore").is_none() {
        set_tests_ignore_false(section)?;
        pinned.set_tests_ignore_false = true;
    }
    // A local list replaces an inherited list, so it starts with that list.
    let mut ignore = current["ignore"].as_array().cloned().unwrap_or_default();
    let mut added = V3_TEST_PATTERNS.to_vec();
    added.retain(|pattern| !ignore.iter().any(|known| known == pattern));
    if !added.is_empty() {
        ignore.extend(added.iter().map(|pattern| json!(pattern)));
        section.insert("ignore".into(), ignore.into());
    }
    pinned.added = added;
    Ok(pinned)
}

/// Pin the v3 duplication settings that a gate or a saved result depends on.
/// `effective` also has the inherited settings. Returns the test-file settings
/// that the upgrade pinned.
pub(super) fn upgrade_duplication(
    config: &mut Value,
    effective: &Value,
    preserve: bool,
    notes: &mut Vec<String>,
) -> Result<PinnedTestFiles, String> {
    const V4_MODES: [&str; 3] = ["exact", "structural", "loose"];
    let v4_mode = |section: &Value| {
        let mode = section["mode"].as_str()?;
        V4_MODES.into_iter().find(|name| *name == mode)
    };
    // 3.59 also reads the v4 modes. A section with the v3 name is not upgraded.
    let upgraded =
        v4_mode(&config["duplication"]).is_some() && effective.get("duplicates").is_none();
    if upgraded && !preserve {
        return Ok(PinnedTestFiles::default());
    }
    if !upgraded
        && let Some(section) = config.get_mut("duplication").and_then(Value::as_object_mut)
        && section.get("threshold").and_then(Value::as_f64) == Some(0.0)
    {
        section.remove("threshold");
    }
    let mut inherited = effective.clone();
    super::config_names::to_v4(&mut inherited)?;
    let baseline = [&*config, &inherited]
        .iter()
        .any(|value| value.pointer("/baselines/duplication").is_some());
    let mut current = inherited["duplication"].take();
    let ignored = current.get("ignoredClones").is_some();
    // Strict v4 deserialization accepts only full keys. The caller has already
    // taken the short keys out of `config`, but not out of `effective`.
    if let Some(section) = current.as_object_mut().filter(|_| ignored) {
        let own = config.pointer("/duplication/ignoredClones").cloned();
        section.insert("ignoredClones".into(), own.unwrap_or_else(|| json!([])));
    }
    let settings = support::duplication_settings((!current.is_null()).then_some(&current))?;
    let unset = config.pointer("/duplication/mode").is_none()
        && config.pointer("/duplication/normalization/ignoreIdentifiers") != Some(&true.into());
    let pin =
        preserve || baseline || ignored || current["threshold"].as_f64().is_some_and(|v| v > 0.0);
    let opted_in_tests = if upgraded {
        false
    } else {
        preserve_v3_test_opt_in(config, &current, notes)?
    };
    if !pin && unset {
        return Ok(PinnedTestFiles::default());
    }
    let section = section(config, "duplication")?;
    if !upgraded {
        if let Some(mode) = v4_mode(&current) {
            section.insert("mode".into(), mode.into());
        } else {
            pin_mode(section, &settings)?;
        }
    }
    if !pin {
        return Ok(PinnedTestFiles::default());
    }
    pin_v3_duplication_files(section, &current, opted_in_tests)
}

fn pin_mode(
    section: &mut Object,
    duplication: &support::DuplicationSettings,
) -> Result<(), String> {
    let new = if duplication.mode == "loose" {
        "loose"
    } else {
        "exact"
    };
    let pin_strings = matches!(duplication.mode, "weak" | "loose");
    section.insert("mode".into(), new.into());
    let resolved = &duplication.resolved;
    if pin_strings || resolved.ignore_identifiers {
        let flags = section
            .entry("normalization")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .ok_or("Expected normalization settings")?;
        if pin_strings {
            flags.insert(
                "ignoreStringValues".into(),
                resolved.ignore_string_values.into(),
            );
        }
        if new == "loose" {
            flags.insert(
                "ignoreNumericValues".into(),
                resolved.ignore_numeric_values.into(),
            );
        }
        if resolved.ignore_identifiers {
            flags.insert(
                "consistentIdentifiers".into(),
                duplication.consistent_identifiers.into(),
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn migrate(mut value: Value, preserve: bool) -> Result<Value, String> {
        let effective = value.clone();
        upgrade(&mut value, &effective, preserve, &mut Vec::new())?;
        Ok(value)
    }

    #[test]
    fn modes_preserve_v3_normalization_and_explicit_exceptions() {
        for (old, new) in [
            (json!({"mode":"strict"}), json!({"mode":"exact"})),
            (json!({"mode":"mild"}), json!({"mode":"exact"})),
            (
                json!({"mode":"weak"}),
                json!({"mode":"exact","normalization":{"ignoreStringValues":true}}),
            ),
            (
                json!({"mode":"weak","normalization":{"ignoreStringValues":false}}),
                json!({"mode":"exact","normalization":{"ignoreStringValues":false}}),
            ),
            (
                json!({"mode":"semantic"}),
                json!({"mode":"loose","normalization":{
                    "consistentIdentifiers":false,"ignoreNumericValues":true,"ignoreStringValues":true
                }}),
            ),
            (
                json!({"mode":"semantic","normalization":{"consistentIdentifiers":true,"ignoreNumericValues":false}}),
                json!({"mode":"loose","normalization":{"consistentIdentifiers":true,"ignoreNumericValues":false,"ignoreStringValues":true}}),
            ),
        ] {
            let upgraded = migrate(json!({"duplication":old}), false).unwrap();
            assert_eq!(upgraded["duplication"], new, "{old}");
        }
    }

    #[test]
    fn gates_pin_an_implicit_mode() {
        for value in [
            json!({"duplication":{"ignoredClones":["dup:0123abcd0123abcd:2"]}}),
            json!({"duplication":{"threshold":0.1}}),
            json!({"baselines":{"duplication":"clones.json"}}),
            json!({"audit":{"dupesBaseline":"clones.json"}}),
        ] {
            assert_eq!(
                migrate(value, false).unwrap()["duplication"]["mode"],
                "exact"
            );
        }
        assert!(
            migrate(json!({"duplication":{"minLines":6}}), false).unwrap()["duplication"]
                .get("mode")
                .is_none()
        );
    }

    #[test]
    fn a_pinned_file_set_keeps_the_v3_test_patterns() {
        let v3 = json!(V3_TEST_PATTERNS);
        for (value, preserve) in [
            (json!({"duplication":{"threshold":5}}), false),
            (json!({"duplication":{"ignoredClones":[]}}), false),
            (json!({"baselines":{"duplication":"clones.json"}}), false),
            (json!({}), true),
            (json!({"duplication":{"mode":"exact"}}), true),
        ] {
            let upgraded = migrate(value, preserve).unwrap();
            assert_eq!(upgraded["duplication"]["ignore"], v3, "{upgraded}");
            assert_eq!(upgraded["duplication"]["ignoreSymlinks"], false);
            assert_eq!(upgraded["duplication"]["tests"]["ignore"], false);
            assert_eq!(migrate(upgraded.clone(), preserve).unwrap(), upgraded);
        }
        // The order of the user stays, and no pattern occurs twice.
        let value = json!({"duplication":{"threshold":5,"ignore":["**/*.spec.*","gen/**"]}});
        assert_eq!(
            migrate(value, false).unwrap()["duplication"]["ignore"],
            json!([
                "**/*.spec.*",
                "gen/**",
                "**/*.test.*",
                "**/__tests__/**",
                "**/__mocks__/**"
            ])
        );
        // 3.59 reads the v4 mode names too.
        let mut value = json!({"duplication":{"mode":"exact","threshold":5}});
        let v3 = json!({"duplicates":{"mode":"exact","threshold":5}});
        let pinned = upgrade_duplication(&mut value, &v3, false, &mut Vec::new()).unwrap();
        assert_eq!(pinned.added, V3_TEST_PATTERNS);
        assert!(pinned.set_tests_ignore_false);
        assert_eq!(value["duplication"]["tests"]["ignore"], false);
        // ignoreDefaults: false sets tests.ignore: false without adding the four patterns.
        let mut notes = Vec::new();
        let mut value = json!({"duplication":{"threshold":5,"ignoreDefaults":false}});
        let effective = value.clone();
        upgrade(&mut value, &effective, false, &mut notes).unwrap();
        assert!(value["duplication"].get("ignore").is_none());
        assert_eq!(value["duplication"]["tests"]["ignore"], false);
        assert!(notes.iter().any(|n| n.contains("duplication.tests.ignore")));

        // Ungated ignoreDefaults: false also sets tests.ignore: false without pinning mode.
        let mut notes = Vec::new();
        let mut value = json!({"duplicates":{"ignoreDefaults":false}});
        let effective = value.clone();
        upgrade(&mut value, &effective, false, &mut notes).unwrap();
        assert_eq!(
            value,
            json!({"duplication":{"ignoreDefaults":false,"tests":{"ignore":false}}})
        );
        assert!(notes.iter().any(|n| n.contains("duplication.tests.ignore")));
        assert_eq!(migrate(value.clone(), false).unwrap(), value);

        // tests.minTokens without tests.ignore sets tests.ignore: false.
        let mut notes = Vec::new();
        let mut value = json!({"duplication":{"tests":{"minTokens":120}}});
        let effective = value.clone();
        upgrade(&mut value, &effective, false, &mut notes).unwrap();
        assert_eq!(
            value,
            json!({"duplication":{"tests":{"minTokens":120,"ignore":false}}})
        );
        assert!(notes.iter().any(|n| n.contains("minimums still apply")));

        // Ungated mode upgrade leaves tests.ignore unset (uses v4 default true).
        let upgraded = migrate(json!({"duplication":{"mode":"mild"}}), false).unwrap();
        assert!(upgraded["duplication"].get("ignore").is_none());
        assert!(upgraded["duplication"].get("tests").is_none());
    }

    #[test]
    fn a_child_config_keeps_the_inherited_duplication_settings() {
        let upgrade = |mut child: Value, effective: Value| {
            upgrade_duplication(&mut child, &effective, false, &mut Vec::new()).unwrap();
            child["duplication"].take()
        };
        let child = json!({"duplication":{"threshold":5}});
        let merged = json!({"duplicates":{
            "threshold":5,"mode":"semantic","ignore":["gen/**"],"ignoreSymlinks":true
        }});
        let result = upgrade(child.clone(), merged);
        assert_eq!(result["mode"], "loose");
        assert_eq!(result["ignore"][0], "gen/**");
        assert_eq!(result["ignore"].as_array().unwrap().len(), 5);
        assert!(result.get("ignoreSymlinks").is_none());
        let merged = json!({"duplication":{"threshold":5,"mode":"structural"}});
        assert_eq!(upgrade(child, merged)["mode"], "structural");
        // A gate in the parent config pins the settings of the child.
        for merged in [
            json!({"baselines":{"duplication":"clones.json"}}),
            json!({"duplication":{"ignoredClones":["dup:0123abcd0123abcd:2"]}}),
        ] {
            assert_eq!(upgrade(json!({}), merged)["ignoreSymlinks"], false);
        }
    }

    #[test]
    fn a_child_without_default_ignores_hears_about_the_added_patterns() {
        let child = json!({"duplication":{"ignoreDefaults":false}});
        let mut patterns = vec!["gen/**"];
        patterns.extend(V3_TEST_PATTERNS);
        let merged = json!({"duplication":{"ignoreDefaults":false,"ignore":patterns}});
        let note = inherited_patterns_note(&child, &merged).unwrap();
        assert!(
            note.contains(r#"duplication.ignore to ["gen/**"]"#),
            "{note}"
        );
        assert!(inherited_patterns_note(&merged, &merged).is_none());
        assert!(inherited_patterns_note(&json!({}), &merged).is_none());
    }

    #[test]
    fn disabled_v3_threshold_does_not_become_a_zero_gate() {
        let result = migrate(
            json!({"duplication":{"threshold":0}, "regression":{}}),
            false,
        )
        .unwrap();
        assert_eq!(result, json!({"duplication":{}}));
    }

    #[test]
    fn preserve_rules_upgrades_keys_and_keeps_dynamic_defaults() {
        let value = json!({"rules":{"unused-export":"off","unused-files":"warn"}});
        let upgraded = migrate(value.clone(), true).unwrap();
        let rules = &upgraded["rules"];
        assert_eq!(rules["unused-export"], "off");
        assert!(rules.get("unused-exports").is_none());
        assert_eq!(rules["unused-file"], "warn");
        assert_eq!(rules["unused-type"], "error");
        assert_eq!(rules["unused-dev-dependency"], "warn");
        assert!(rules.get("security-sinks").is_none());
        assert!(rules.get("coverage-gaps").is_none());
        assert_eq!(
            upgraded["security"]["candidates"],
            json!(["security-sinks", "server-leaks"])
        );
        assert!(rules.get("private-type-leak").is_none());
        assert_eq!(
            migrate(value, false).unwrap(),
            json!({"rules":{"unused-export":"off","unused-file":"warn"}})
        );
    }

    #[test]
    fn migrate_boundary_severity_in_each_scope() {
        let config = json!({"rules":{"boundary-violation":"off"},
            "overrides":[{"files":["src/**"],"rules":{"boundary-violations":"error"}}]});
        let upgraded = migrate(config, false).unwrap();
        for code in [
            "boundary-violation",
            "boundary-coverage",
            "boundary-call-violation",
        ] {
            assert_eq!(upgraded["rules"][code], "off");
            assert_eq!(upgraded["overrides"][0]["rules"][code], "error");
        }
        assert_eq!(migrate(upgraded.clone(), false).unwrap(), upgraded);
    }

    #[test]
    fn conflicting_or_unknown_keys_require_review() {
        for value in [
            json!({"duplication":{"ignoredClones":["dup:12345678:2"]}}),
            json!({"rules":{"unused-exportss":"off","unused-exports":"error"}}),
            json!({"rules":{"unused-exportss":"off","unused-export":"error"}}),
            json!({"rules":{"no-such-rule-ever":"warn"}}),
            json!({"audit":{"healthBaseline":"a"},"baselines":{"health":"b"}}),
        ] {
            assert!(migrate(value.clone(), false).is_err(), "{value}");
        }
    }
}
