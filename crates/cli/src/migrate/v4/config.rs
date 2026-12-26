use super::rule_codes::{correct_rules, pin_severities, pin_worsened_gate};
use super::support;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::path::Path;

type Object = Map<String, Value>;

pub(super) fn embedded_baseline(mut value: Value) -> Result<support::RegressionBaseline, String> {
    if let Some(counts) = value.as_object_mut()
        && let Some(total) = counts.remove("totalIssues")
        && counts.insert("totalFindings".into(), total).is_some()
    {
        return Err("Conflicting totalIssues and totalFindings regression counts".into());
    }
    Deserialize::deserialize(&value).map_err(|e| e.to_string())
}

/// Returns the test-file settings that the upgrade pinned for v3 compatibility.
pub(super) fn upgrade(
    config: &mut Value,
    effective: &Value,
    preserve: bool,
    live: V3TestPatterns,
    notes: &mut Vec<String>,
) -> Result<PinnedTestFiles, String> {
    // 3.59 also reads the v4 modes. A section with the v3 name is not upgraded.
    let v3_section = config.get("duplicates").is_some() || effective.get("duplicates").is_some();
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
    pin_worsened_gate(config, effective, notes)?;
    super::config_names::to_v4(config)?;
    if let Some(email_mode) = config
        .get_mut("health")
        .and_then(|health| health.get_mut("ownership"))
        .and_then(|ownership| ownership.get_mut("emailMode"))
        && email_mode.as_str() == Some("hash")
    {
        *email_mode = Value::String("anonymized".into());
    }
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
            "Use `--regression-baseline fallow-regression.json` with `--fail-on-regression`. In the GitHub Action, set `regression-baseline: fallow-regression.json`. In the GitLab template, set `FALLOW_REGRESSION_BASELINE: fallow-regression.json`.".into(),
        );
    }
    config
        .as_object_mut()
        .ok_or("Expected a config object")?
        .remove("regression");
    notes.extend(inherited_patterns_note(config, effective));
    upgrade_duplication(config, effective, preserve, v3_section, live)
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
            "dupes" => "duplication",
            _ => name,
        };
        if paths
            .insert(name.into(), path.clone())
            .is_some_and(|prior| prior != path)
        {
            return Err(format!("Conflicting paths for baselines.{name}"));
        }
        let command = if name == "deadCode" {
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
pub(in crate::migrate) const V3_TEST_PATTERNS: [&str; 4] = [
    "**/*.test.*",
    "**/*.spec.*",
    "**/__tests__/**",
    "**/__mocks__/**",
];

/// The subset of [`V3_TEST_PATTERNS`] that matches at least one project file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::migrate) struct V3TestPatterns(u8);

impl Default for V3TestPatterns {
    fn default() -> Self {
        Self::all()
    }
}

impl V3TestPatterns {
    const ALL_MASK: u8 = (1 << V3_TEST_PATTERNS.len()) - 1;

    /// All four v3 test patterns.
    pub(in crate::migrate) const fn all() -> Self {
        Self(Self::ALL_MASK)
    }

    /// No v3 test pattern matches a project file.
    #[cfg(test)]
    pub(in crate::migrate) const fn empty() -> Self {
        Self(0)
    }

    /// Build from an explicit subset of [`V3_TEST_PATTERNS`].
    #[cfg(test)]
    pub(in crate::migrate) fn from_slice(patterns: &[&str]) -> Self {
        let mut mask = 0;
        for (index, pattern) in V3_TEST_PATTERNS.iter().enumerate() {
            if patterns.contains(pattern) {
                mask |= 1 << index;
            }
        }
        Self(mask)
    }

    /// Find which v3 test patterns match at least one file under `root`.
    pub(in crate::migrate) fn matching_in(root: &Path) -> Self {
        let flags = support::matching_glob_flags(root, &V3_TEST_PATTERNS);
        let mut mask = 0;
        for (index, matched) in flags.into_iter().enumerate().take(V3_TEST_PATTERNS.len()) {
            if matched {
                mask |= 1 << index;
            }
        }
        Self(mask)
    }

    pub(in crate::migrate) fn iter(self) -> impl Iterator<Item = &'static str> {
        V3_TEST_PATTERNS
            .into_iter()
            .enumerate()
            .filter(move |(index, _)| (self.0 & (1 << index)) != 0)
            .map(|(_, pattern)| pattern)
    }

    pub(in crate::migrate) fn dropped(self) -> impl Iterator<Item = &'static str> {
        V3_TEST_PATTERNS
            .into_iter()
            .enumerate()
            .filter(move |(index, _)| (self.0 & (1 << index)) == 0)
            .map(|(_, pattern)| pattern)
    }

    pub(in crate::migrate) const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

/// Reason `migrate v4` inferred `duplication.tests.ignore = false`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum TestOptInReason {
    #[default]
    None,
    PreserveFileSet,
    /// The baseline has the state that Fallow 3.59 writes.
    SavedByFallow3,
    IgnoreDefaultsFalse,
    TestMinimums,
}

/// Test-file settings pinned during duplication migration to preserve the v3 file set.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct PinnedTestFiles {
    pub added: Vec<&'static str>,
    pub dropped: Vec<&'static str>,
    pub set_tests_ignore_false: bool,
    pub opt_in_reason: TestOptInReason,
    pub live_patterns: V3TestPatterns,
}

/// The text for a config that does not say if v4 analyzes test files.
pub(super) enum UnsettledFiles {
    /// A required step, because a duplication gate can pass with fewer files.
    Gate(String),
    /// A note for a baseline without the test files. The migration of
    /// 4.0.0-rc.1 did not report this change for a config with `extends`.
    Baseline(String),
}

/// `before` is the config itself. `effective` has the inherited values from
/// before the upgrade. The upgrade settles a v3 config. Fallow 3 or v4 can have
/// written a config with only v4 names.
pub(super) fn unsettled_files(
    before: &Value,
    effective: &Value,
    format: support::ConfigFormat,
    live: V3TestPatterns,
) -> Result<Option<UnsettledFiles>, String> {
    let mut config = effective.clone();
    super::config_names::to_v4(&mut config)?;
    let section = &config["duplication"];
    if section.pointer("/tests/ignore").is_some() {
        return Ok(None);
    }
    let gates = super::gates::duplication_gates(&config);
    if !gates.is_empty() {
        let settings = v3_file_set(section, format, live)?;
        let names = gates.join(" and ");
        return Ok(Some(UnsettledFiles::Gate(format!(
            "This duplication gate can change in v4: {names}. V4 excludes all detected test files by default, while v3 skipped only four test patterns. To keep the v3 file set, {settings}. To use the v4 file set, set only `duplication.tests.ignore` to `true`. After a change of the file set, save each duplication baseline again."
        ))));
    }
    if config.pointer("/baselines/duplication").is_none()
        || before.get("extends").is_none()
        || !section["mode"].is_string()
    {
        return Ok(None);
    }
    let settings = v3_file_set(section, format, live)?;
    Ok(Some(UnsettledFiles::Baseline(format!(
        "The duplication baseline excludes all detected test files, while v3 skipped only four test patterns. The migration of 4.0.0-rc.1 can have made this change without a note. To get the v3 file set, {settings}, and save the baseline again. To confirm the v4 file set, set only `duplication.tests.ignore` to `true`."
    ))))
}

/// The instruction that gives a duplication section the v3 file set. The user
/// can copy the values into the config.
fn v3_file_set(
    section: &Value,
    format: support::ConfigFormat,
    live: V3TestPatterns,
) -> Result<String, String> {
    let own = if section.is_null() {
        json!({})
    } else {
        section.clone()
    };
    let mut config = json!({"duplication": own});
    pin_v3_files(&mut config, live)?;
    let mut changed = Object::new();
    for key in ["ignoreSymlinks", "tests", "ignore"] {
        let value = &config["duplication"][key];
        if *value != section[key] {
            changed.insert(key.into(), value.clone());
        }
    }
    if matches!(format, support::ConfigFormat::Json) {
        let values = json!({"duplication": changed});
        return Ok(format!("set these values in the config: `{values}`"));
    }
    // A JSON scalar or list of strings is also a TOML value.
    let lines: Vec<String> = changed
        .iter()
        .map(|(key, value)| match key.as_str() {
            "tests" => "`tests.ignore = false`".to_owned(),
            _ => format!("`{key} = {value}`"),
        })
        .collect();
    Ok(format!(
        "set these values in the `[duplication]` table: {}",
        lines.join(", ")
    ))
}

fn dropped_patterns_note(dropped: &[&str]) -> String {
    match dropped {
        [] => String::new(),
        [one] => format!(" No file matches {one}, so the migration did not add it."),
        many => format!(
            " No file matches {}, so the migration did not add them.",
            many.join(", ")
        ),
    }
}

pub(super) fn test_patterns_note(pinned: &PinnedTestFiles) -> Option<String> {
    let dropped_note = dropped_patterns_note(&pinned.dropped);
    if pinned.opt_in_reason == TestOptInReason::SavedByFallow3 && !pinned.added.is_empty() {
        let added = pinned.added.join(", ");
        let noun = if pinned.added.len() == 1 {
            "this pattern"
        } else {
            "these patterns"
        };
        let remove = if pinned.added.len() == 1 {
            "the pattern"
        } else {
            "the patterns"
        };
        return Some(format!(
            "The saved duplication baseline has duplication.tests.ignore set to false, and the config does not have this key. Fallow 3.59 writes this state, and it did not analyze {added}. The migration set duplication.tests.ignore to false and added {noun} to duplication.ignore.{dropped_note} To analyze these test files, remove {remove} from duplication.ignore and save the baseline again."
        ));
    }
    match (!pinned.added.is_empty(), pinned.set_tests_ignore_false) {
        (true, true) => Some(format!(
            "Set duplication.tests.ignore to false and added {} to duplication.ignore to keep the v3 duplication file set.{dropped_note} V4 excludes all detected test files by default; remove these settings to use the v4 default.",
            pinned.added.join(", ")
        )),
        (true, false) => Some(format!(
            "Added {} to duplication.ignore to keep the v3 duplication file set.{dropped_note} V4 excludes all detected test files by default; remove these patterns and duplication.tests.ignore to use the v4 default.",
            pinned.added.join(", ")
        )),
        (false, true) => Some(match pinned.opt_in_reason {
            TestOptInReason::IgnoreDefaultsFalse => {
                "Set duplication.tests.ignore to false. V3 analyzed test files when ignoreDefaults was false, and v4 excludes detected test files by default. Remove duplication.tests.ignore to exclude tests."
                    .to_owned()
            }
            TestOptInReason::TestMinimums => {
                "Set duplication.tests.ignore to false so duplication.tests minimums still apply. V4 excludes detected test files by default."
                    .to_owned()
            }
            TestOptInReason::PreserveFileSet
            | TestOptInReason::SavedByFallow3
            | TestOptInReason::None
                if pinned.live_patterns.is_empty() =>
            {
                "Set duplication.tests.ignore to false to keep the v3 duplication file set. No file matches a v3 test pattern, so the migration added no pattern to duplication.ignore."
                    .to_owned()
            }
            TestOptInReason::PreserveFileSet
            | TestOptInReason::SavedByFallow3
            | TestOptInReason::None => {
                "Set duplication.tests.ignore to false to keep the v3 duplication file set. V4 excludes all detected test files by default; remove duplication.tests.ignore to use the v4 default."
                    .to_owned()
            }
        }),
        (false, false) => None,
    }
}

pub(super) fn set_tests_ignore_false(section: &mut Object) -> Result<(), String> {
    let tests = section
        .entry("tests")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("duplication.tests must be an object")?;
    tests.insert("ignore".into(), false.into());
    Ok(())
}

/// Missing test-file settings for a script-only duplication threshold.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum TestFileState {
    #[default]
    NeedsTestsFalseAndPatterns,
    NeedsTestsFalseOnly,
    NeedsPatternsOnly,
    Settled,
}

/// What the config says about the files that v3 did not analyze.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct DuplicationFiles {
    /// The config settles test-file inclusion so v4 keeps the v3 file set.
    pub settled: bool,
    pub sets_symlinks: bool,
    pub test_files: TestFileState,
    pub v3_patterns: V3TestPatterns,
}

impl DuplicationFiles {
    pub(super) fn from_config(config: &Value, live: V3TestPatterns) -> Self {
        let section = config
            .get("duplication")
            .unwrap_or_else(|| &config["duplicates"]);
        let ignore_defaults_false = section["ignoreDefaults"] == false;
        let tests_ignore_true = section.pointer("/tests/ignore") == Some(&true.into());
        let sets_tests_ignore_false = section.pointer("/tests/ignore") == Some(&false.into());
        let has_patterns = has_test_patterns(&section["ignore"], live);
        let test_files = if tests_ignore_true
            || (sets_tests_ignore_false && (ignore_defaults_false || has_patterns))
        {
            TestFileState::Settled
        } else if sets_tests_ignore_false {
            TestFileState::NeedsPatternsOnly
        } else if ignore_defaults_false || has_patterns {
            TestFileState::NeedsTestsFalseOnly
        } else {
            TestFileState::NeedsTestsFalseAndPatterns
        };
        Self {
            settled: test_files == TestFileState::Settled,
            sets_symlinks: !section["ignoreSymlinks"].is_null(),
            test_files,
            v3_patterns: live,
        }
    }

    /// The manual step for a threshold outside the config. The scan finds it
    /// after the upgrade wrote the config, so the user adds only the missing settings.
    pub(super) fn advice(self) -> String {
        format!(
            "This duplication threshold can change in v4. {}",
            self.file_set_step("the config")
        )
    }

    /// The settings that keep the v3 file set. `place` is the config.
    pub(super) fn file_set_step(self, place: &str) -> String {
        let mut steps = Vec::new();
        if !self.sets_symlinks {
            steps.push("set `duplication.ignoreSymlinks` to `false`".to_owned());
        }
        if matches!(
            self.test_files,
            TestFileState::NeedsTestsFalseOnly | TestFileState::NeedsTestsFalseAndPatterns
        ) {
            steps.push("set `duplication.tests.ignore` to `false`".to_owned());
        }
        if matches!(
            self.test_files,
            TestFileState::NeedsPatternsOnly | TestFileState::NeedsTestsFalseAndPatterns
        ) && !self.v3_patterns.is_empty()
        {
            let patterns = self
                .v3_patterns
                .iter()
                .map(|pattern| format!("`{pattern}`"))
                .collect::<Vec<_>>()
                .join(", ");
            steps.push(format!("add {patterns} to `duplication.ignore`"));
        }
        let joined = match steps.as_slice() {
            [] => "keep your test-file ignore settings".to_owned(),
            [one] => one.clone(),
            [first, second] => format!("{first} and {second}"),
            [head @ .., last] => format!("{}, and {last}", head.join(", ")),
        };
        format!(
            "V4 excludes all detected test files by default, while v3 skipped only four test patterns. To keep the v3 file set, {joined} in {place}."
        )
    }
}

pub(super) fn has_test_patterns(ignore: &Value, live: V3TestPatterns) -> bool {
    let list = ignore.as_array().map_or(&[][..], Vec::as_slice);
    live.iter()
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
    let has_v3_pattern = inherited.as_array().is_some_and(|list| {
        list.iter()
            .any(|known| V3_TEST_PATTERNS.iter().any(|pattern| known == pattern))
    });
    if get(config, "ignoreDefaults") != Some(false.into())
        || get(config, "ignore").is_some()
        || !has_v3_pattern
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
    merged: &Value,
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
    {
        if tests_ignore && pinned.set_tests_ignore_false {
            match own("tests") {
                Some(tests) => section.insert("tests".into(), tests.clone()),
                None => section.remove("tests"),
            };
            pinned.set_tests_ignore_false = false;
            pinned.opt_in_reason = TestOptInReason::None;
        } else if !tests_ignore
            && merged.pointer("/duplication/tests/ignore") != Some(&false.into())
            && section
                .get("tests")
                .and_then(|tests| tests.get("ignore"))
                .is_none()
            && set_tests_ignore_false(section).is_ok()
        {
            pinned.set_tests_ignore_false = true;
            pinned.opt_in_reason = TestOptInReason::PreserveFileSet;
        }
    }
}

/// V3 did not check a threshold of 0, and the upgrade removes it. The merged
/// values must lose it too, because a baseline records the threshold.
pub(super) fn drop_disabled_gate(before: &Value, after: &Value, merged: &mut Value) {
    let own = before
        .pointer("/duplicates/threshold")
        .or_else(|| before.pointer("/duplication/threshold"));
    if own.and_then(Value::as_f64) == Some(0.0) && after.pointer("/duplication/threshold").is_none()
    {
        remove_zero_threshold(merged);
    }
}

fn remove_zero_threshold(config: &mut Value) {
    if let Some(section) = config.get_mut("duplication").and_then(Value::as_object_mut)
        && section.get("threshold").and_then(Value::as_f64) == Some(0.0)
    {
        section.remove("threshold");
    }
}

/// Overlay upgraded child duplication keys onto the merged effective config so
/// baseline conversion uses the exact settings written to the child config.
pub(super) fn apply_upgraded_duplication(after: &Value, merged: &mut Value) {
    let Some(child_dup) = after.get("duplication").and_then(Value::as_object) else {
        return;
    };
    let Ok(merged_dup) = section(merged, "duplication") else {
        return;
    };
    for key in ["mode", "ignore", "ignoreSymlinks"] {
        if let Some(val) = child_dup.get(key) {
            merged_dup.insert(key.into(), val.clone());
        }
    }
    if let Some(ignore) = child_dup.get("tests").and_then(|tests| tests.get("ignore"))
        && let Some(tests) = merged_dup
            .entry("tests")
            .or_insert_with(|| json!({}))
            .as_object_mut()
    {
        tests.insert("ignore".into(), ignore.clone());
    }
    if let Some(norm) = child_dup.get("normalization").and_then(Value::as_object)
        && let Some(merged_norm) = merged_dup
            .entry("normalization")
            .or_insert_with(|| json!({}))
            .as_object_mut()
    {
        for (key, val) in norm {
            merged_norm.insert(key.clone(), val.clone());
        }
    }
}

/// Ensure upgrading an `extends` ancestor did not alter a child's resolved
/// duplication normalization (for example, a `weak` parent gaining
/// `normalization.ignoreStringValues: true` bleeding into a `strict` child).
pub(super) fn reconcile_inherited_normalization(
    config: &mut Value,
    effective: &Value,
    pre_upgrade: &Value,
) -> Result<(), String> {
    let resolved_of =
        |source: &Value, v3_defaults: bool| -> Result<support::DuplicationSettings, String> {
            let mut copy = source.clone();
            super::config_names::to_v4(&mut copy)?;
            let mut dup = copy["duplication"].take();
            if let Some(section) = dup.as_object_mut() {
                section.remove("ignoredClones");
            }
            support::duplication_settings((!dup.is_null()).then_some(&dup), v3_defaults)
        };
    let before_settings = resolved_of(pre_upgrade, true)?;
    let mut post = effective.clone();
    super::config_names::to_v4(&mut post)?;
    apply_upgraded_duplication(config, &mut post);
    let after_settings = resolved_of(&post, false)?;

    let want = &before_settings.resolved;
    let got = &after_settings.resolved;
    if want == got {
        return Ok(());
    }
    let dup = section(config, "duplication")?;
    let flags = dup
        .entry("normalization")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("Expected normalization settings")?;
    if got.ignore_identifiers != want.ignore_identifiers {
        flags.insert("ignoreIdentifiers".into(), want.ignore_identifiers.into());
    }
    if got.ignore_string_values != want.ignore_string_values {
        flags.insert(
            "ignoreStringValues".into(),
            want.ignore_string_values.into(),
        );
    }
    if got.ignore_numeric_values != want.ignore_numeric_values {
        flags.insert(
            "ignoreNumericValues".into(),
            want.ignore_numeric_values.into(),
        );
    }
    if want.ignore_identifiers && got.consistent_identifiers != want.consistent_identifiers {
        flags.insert(
            "consistentIdentifiers".into(),
            want.consistent_identifiers.into(),
        );
    }
    Ok(())
}

/// Keep the v3 meaning of the mode that a config sets itself. A parent from
/// an earlier migration has explicit normalization flags, and the v3 mode of
/// the child did not inherit them.
pub(super) fn keep_own_v3_mode(
    config: &mut Value,
    before: &Value,
    effective: &Value,
    parent_mode: Option<&str>,
) -> Result<(), String> {
    if before.get("extends").is_none() {
        return Ok(());
    }
    let mut own = before.clone();
    super::config_names::to_v4(&mut own)?;
    let mut section = own["duplication"].take();
    if !matches!(
        section["mode"].as_str(),
        Some("strict" | "mild" | "weak" | "semantic")
    ) {
        return Ok(());
    }
    // When no ancestor sets `duplication.mode`, every inherited normalization
    // flag was authored directly (not synthesized by an earlier v4 migration).
    let Some(parent_mode) = parent_mode else {
        return Ok(());
    };
    // Even when an ancestor sets `duplication.mode`, an earlier v4 migration
    // never synthesizes `false` for ignore* flags, `true` for
    // `consistentIdentifiers`, or `ignoreNumericValues: true` on non-`loose`
    // modes, so preserve those explicit parent overrides.
    let mut inherited = effective.clone();
    super::config_names::to_v4(&mut inherited)?;
    if let Some(inherited_norm) = inherited
        .pointer("/duplication/normalization")
        .and_then(Value::as_object)
        && let Some(section_obj) = section.as_object_mut()
    {
        for (key, explicit_val) in [
            ("ignoreIdentifiers", false),
            ("ignoreStringValues", false),
            ("ignoreNumericValues", false),
            ("consistentIdentifiers", true),
        ] {
            if inherited_norm.get(key) == Some(&Value::Bool(explicit_val)) {
                let norm = section_obj
                    .entry("normalization")
                    .or_insert_with(|| json!({}));
                if let Some(norm_obj) = norm.as_object_mut() {
                    norm_obj.entry(key).or_insert(Value::Bool(explicit_val));
                }
            }
        }
        if parent_mode != "loose"
            && inherited_norm.get("ignoreNumericValues") == Some(&Value::Bool(true))
        {
            let norm = section_obj
                .entry("normalization")
                .or_insert_with(|| json!({}));
            if let Some(norm_obj) = norm.as_object_mut() {
                norm_obj
                    .entry("ignoreNumericValues")
                    .or_insert(Value::Bool(true));
            }
        }
    }
    reconcile_inherited_normalization(config, effective, &json!({"duplication": section}))
}

fn preserve_v3_test_opt_in(
    config: &mut Value,
    current: &Value,
    pinned: &mut PinnedTestFiles,
) -> Result<bool, String> {
    if current.pointer("/tests/ignore").is_some() {
        return Ok(false);
    }
    let reason = if current["ignoreDefaults"] == false {
        TestOptInReason::IgnoreDefaultsFalse
    } else if current.pointer("/tests/minTokens").is_some()
        || current.pointer("/tests/minLines").is_some()
    {
        TestOptInReason::TestMinimums
    } else {
        return Ok(false);
    };
    set_tests_ignore_false(section(config, "duplication")?)?;
    pinned.set_tests_ignore_false = true;
    pinned.opt_in_reason = reason;
    Ok(true)
}

pub(super) fn pin_v3_duplication_files(
    section: &mut Object,
    current: &Value,
    live: V3TestPatterns,
    pinned: &mut PinnedTestFiles,
) -> Result<(), String> {
    pinned.live_patterns = live;
    if current["ignoreSymlinks"].is_null() {
        section.insert("ignoreSymlinks".into(), false.into());
    }
    if current["ignoreDefaults"] == false || current.pointer("/tests/ignore") == Some(&true.into())
    {
        return Ok(());
    }
    if !pinned.set_tests_ignore_false && current.pointer("/tests/ignore").is_none() {
        set_tests_ignore_false(section)?;
        pinned.set_tests_ignore_false = true;
        pinned.opt_in_reason = TestOptInReason::PreserveFileSet;
    }
    // A local list replaces an inherited list, so it starts with that list.
    let mut ignore = current["ignore"].as_array().cloned().unwrap_or_default();
    let mut added: Vec<&'static str> = live.iter().collect();
    added.retain(|pattern| !ignore.iter().any(|known| known == pattern));
    let mut dropped: Vec<&'static str> = live.dropped().collect();
    dropped.retain(|pattern| !ignore.iter().any(|known| known == pattern));
    if !added.is_empty() {
        ignore.extend(added.iter().map(|pattern| json!(pattern)));
        section.insert("ignore".into(), ignore.into());
    }
    pinned.added = added;
    pinned.dropped = dropped;
    Ok(())
}

/// Pin the v3 file set for a clone search. `upgrade` leaves it out when the
/// config inherits a v4 mode from a parent.
pub(super) fn pin_v3_files(config: &mut Value, live: V3TestPatterns) -> Result<(), String> {
    let current = config["duplication"].clone();
    let mut pinned = PinnedTestFiles::default();
    preserve_v3_test_opt_in(config, &current, &mut pinned)?;
    pin_v3_duplication_files(section(config, "duplication")?, &current, live, &mut pinned)
}

/// Pin the v3 duplication settings that a gate or a saved result depends on.
/// `effective` also has the inherited settings. Returns the test-file settings
/// that the upgrade pinned.
pub(super) fn upgrade_duplication(
    config: &mut Value,
    effective: &Value,
    preserve: bool,
    v3_section: bool,
    live: V3TestPatterns,
) -> Result<PinnedTestFiles, String> {
    const V4_MODES: [&str; 3] = ["exact", "structural", "loose"];
    let v4_mode = |section: &Value| {
        let mode = section["mode"].as_str()?;
        V4_MODES.into_iter().find(|name| *name == mode)
    };
    let mode_upgraded = v4_mode(&config["duplication"]).is_some() && !v3_section;
    if !mode_upgraded {
        remove_zero_threshold(config);
    }
    let mut inherited = effective.clone();
    super::config_names::to_v4(&mut inherited)?;
    let baseline = [&*config, &inherited]
        .iter()
        .any(|value| value.pointer("/baselines/duplication").is_some());
    let has_gate = !super::gates::duplication_gates(&inherited).is_empty();
    let mut current = inherited["duplication"].take();
    let ignored = current.get("ignoredClones").is_some();
    // Strict v4 deserialization accepts only full keys. The caller has already
    // taken the short keys out of `config`, but not out of `effective`.
    if let Some(section) = current.as_object_mut().filter(|_| ignored) {
        let own = config.pointer("/duplication/ignoredClones").cloned();
        section.insert("ignoredClones".into(), own.unwrap_or_else(|| json!([])));
    }
    let pin = preserve || baseline || ignored || has_gate;
    let mut pinned = PinnedTestFiles::default();
    if !mode_upgraded || preserve || baseline {
        preserve_v3_test_opt_in(config, &current, &mut pinned)?;
    }
    if mode_upgraded && !preserve {
        return Ok(pinned);
    }
    let unset = config.pointer("/duplication/mode").is_none()
        && config.pointer("/duplication/normalization/ignoreIdentifiers") != Some(&true.into());
    if !pin && unset {
        return Ok(pinned);
    }
    let settings = support::duplication_settings((!current.is_null()).then_some(&current), true)?;
    let section = section(config, "duplication")?;
    if !mode_upgraded {
        if let Some(mode) = v4_mode(&current) {
            section.insert("mode".into(), mode.into());
        } else {
            pin_mode(section, &settings)?;
        }
    }
    if !pin {
        return Ok(pinned);
    }
    pin_v3_duplication_files(section, &current, live, &mut pinned)?;
    Ok(pinned)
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
        upgrade(
            &mut value,
            &effective,
            preserve,
            V3TestPatterns::all(),
            &mut Vec::new(),
        )?;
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
            support::load_upgraded_settings(&upgraded)
                .unwrap_or_else(|err| panic!("migrated config for {old} failed to load: {err}"));
        }
    }

    #[test]
    fn baselines_dead_code_stays_camel_case_and_snake_case_migrates() {
        let camel = json!({"baselines":{"deadCode":"baselines/dead.json"}});
        let kept = migrate(camel.clone(), false).unwrap();
        assert_eq!(kept, camel);
        assert_eq!(
            support::load_upgraded_settings(&kept)
                .unwrap()
                .baselines
                .dead_code
                .as_deref(),
            Some("baselines/dead.json")
        );

        let snake = json!({"baselines":{"dead_code":"baselines/dead.json"}});
        let migrated = migrate(snake, false).unwrap();
        assert_eq!(migrated, camel);
        assert_eq!(
            support::load_upgraded_settings(&migrated)
                .unwrap()
                .baselines
                .dead_code
                .as_deref(),
            Some("baselines/dead.json")
        );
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
        let pinned =
            upgrade_duplication(&mut value, &v3, false, true, V3TestPatterns::all()).unwrap();
        assert_eq!(pinned.added, V3_TEST_PATTERNS);
        assert!(pinned.set_tests_ignore_false);
        assert_eq!(value["duplication"]["tests"]["ignore"], false);
        // A live subset adds only matching patterns and names the dropped ones.
        let spec_only = V3TestPatterns::from_slice(&["**/*.spec.*"]);
        let mut subset = json!({"duplication":{"threshold":5}});
        let subset_effective = subset.clone();
        let subset_pinned = upgrade(
            &mut subset,
            &subset_effective,
            false,
            spec_only,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(subset["duplication"]["ignore"], json!(["**/*.spec.*"]));
        assert_eq!(subset["duplication"]["tests"]["ignore"], false);
        let subset_note = test_patterns_note(&subset_pinned).unwrap();
        assert!(subset_note.contains("added **/*.spec.*"), "{subset_note}");
        assert!(
            subset_note.contains("No file matches **/*.test.*, **/__tests__/**, **/__mocks__/**, so the migration did not add them."),
            "{subset_note}"
        );
        // Singular dropped pattern uses singular pronoun and excludes patterns already in user's ignore list.
        let two_live = V3TestPatterns::from_slice(&["**/*.test.*", "**/*.spec.*"]);
        let mut partial = json!({"duplication":{"threshold":5,"ignore":["**/__tests__/**"]}});
        let partial_effective = partial.clone();
        let partial_pinned = upgrade(
            &mut partial,
            &partial_effective,
            false,
            two_live,
            &mut Vec::new(),
        )
        .unwrap();
        let partial_note = test_patterns_note(&partial_pinned).unwrap();
        assert!(
            partial_note
                .contains("No file matches **/__mocks__/**, so the migration did not add it."),
            "{partial_note}"
        );
        assert!(
            !partial_note.contains("**/__tests__/**"),
            "user-present pattern must not be listed as omitted: {partial_note}"
        );
        // When no v3 test pattern matches a file, no ignore entry is added.
        let mut none = json!({"duplication":{"threshold":5}});
        let none_effective = none.clone();
        let none_pinned = upgrade(
            &mut none,
            &none_effective,
            false,
            V3TestPatterns::empty(),
            &mut Vec::new(),
        )
        .unwrap();
        assert!(none["duplication"].get("ignore").is_none());
        assert_eq!(none["duplication"]["tests"]["ignore"], false);
        assert!(
            test_patterns_note(&none_pinned)
                .unwrap()
                .contains("No file matches a v3 test pattern")
        );
        // ignoreDefaults: false sets tests.ignore: false without adding the four patterns.
        let mut value = json!({"duplication":{"threshold":5,"ignoreDefaults":false}});
        let effective = value.clone();
        let pinned = upgrade(
            &mut value,
            &effective,
            false,
            V3TestPatterns::all(),
            &mut Vec::new(),
        )
        .unwrap();
        assert!(value["duplication"].get("ignore").is_none());
        assert_eq!(value["duplication"]["tests"]["ignore"], false);
        assert!(
            test_patterns_note(&pinned)
                .unwrap()
                .contains("duplication.tests.ignore")
        );

        // Ungated ignoreDefaults: false also sets tests.ignore: false without pinning mode.
        let mut value = json!({"duplicates":{"ignoreDefaults":false}});
        let effective = value.clone();
        let pinned = upgrade(
            &mut value,
            &effective,
            false,
            V3TestPatterns::all(),
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(
            value,
            json!({"duplication":{"ignoreDefaults":false,"tests":{"ignore":false}}})
        );
        assert!(
            test_patterns_note(&pinned)
                .unwrap()
                .contains("duplication.tests.ignore")
        );
        assert_eq!(migrate(value.clone(), false).unwrap(), value);

        // tests.minTokens without tests.ignore sets tests.ignore: false.
        let mut value = json!({"duplication":{"tests":{"minTokens":120}}});
        let effective = value.clone();
        let pinned = upgrade(
            &mut value,
            &effective,
            false,
            V3TestPatterns::all(),
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(
            value,
            json!({"duplication":{"tests":{"minTokens":120,"ignore":false}}})
        );
        assert!(
            test_patterns_note(&pinned)
                .unwrap()
                .contains("minimums still apply")
        );

        // 3.59-migrated config with ignoreDefaults: false keeps tests under --preserve-v3-defaults
        // or with a recorded false baseline without adding the four test globs.
        let mut v359 = json!({
            "duplication":{"mode":"exact","ignoreDefaults":false,"ignoreSymlinks":false,"threshold":5}
        });
        let eff = v359.clone();
        let pinned = upgrade(
            &mut v359,
            &eff,
            true,
            V3TestPatterns::all(),
            &mut Vec::new(),
        )
        .unwrap();
        assert!(v359["duplication"].get("ignore").is_none());
        assert_eq!(v359["duplication"]["tests"]["ignore"], false);
        assert!(pinned.set_tests_ignore_false);

        // Saved v4 baseline with tests.ignore: true reconciles inferred tests.ignore: false cleanly.
        let before = json!({"duplication":{"ignoreDefaults":false}});
        let mut after = before.clone();
        let mut pinned = upgrade(
            &mut after,
            &before,
            false,
            V3TestPatterns::all(),
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(after["duplication"]["tests"]["ignore"], false);
        let saved = support::SavedDuplication {
            ignore_symlinks: None,
            ignore: None,
            tests_ignore: Some(true),
        };
        keep_recorded_files(&before, &mut after, &before, &saved, &mut pinned);
        assert!(after["duplication"].get("tests").is_none());
        assert!(!pinned.set_tests_ignore_false);
        assert!(test_patterns_note(&pinned).is_none());

        // Saved v4 baseline with tests.ignore: false honors recorded false on already-mode-upgraded config.
        let before = json!({"duplication":{"mode":"exact","ignoreDefaults":false,"ignoreSymlinks":false,"threshold":5}});
        let mut after = before.clone();
        let mut pinned = upgrade(
            &mut after,
            &before,
            false,
            V3TestPatterns::all(),
            &mut Vec::new(),
        )
        .unwrap();
        let saved = support::SavedDuplication {
            ignore_symlinks: Some(false),
            ignore: Some(Vec::new()),
            tests_ignore: Some(false),
        };
        keep_recorded_files(&before, &mut after, &before, &saved, &mut pinned);
        assert_eq!(after["duplication"]["tests"]["ignore"], false);
        assert!(pinned.set_tests_ignore_false);

        // Ungated mode upgrade leaves tests.ignore unset (uses v4 default true).
        let upgraded = migrate(json!({"duplication":{"mode":"mild"}}), false).unwrap();
        assert!(upgraded["duplication"].get("ignore").is_none());
        assert!(upgraded["duplication"].get("tests").is_none());
    }

    #[test]
    fn a_child_config_keeps_the_inherited_duplication_settings() {
        let upgrade = |mut child: Value, effective: Value| {
            upgrade_duplication(&mut child, &effective, false, false, V3TestPatterns::all())
                .unwrap();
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

    #[test]
    fn migrate_ownership_email_mode_hash_to_anonymized() {
        let config = json!({"health":{"ownership":{"emailMode":"hash"}}});
        let upgraded = migrate(config, false).unwrap();
        assert_eq!(upgraded["health"]["ownership"]["emailMode"], "anonymized");
        assert_eq!(migrate(upgraded.clone(), false).unwrap(), upgraded);
    }
}
