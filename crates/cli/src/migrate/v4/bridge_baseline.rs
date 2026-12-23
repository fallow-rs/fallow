//! The second migration of a project that `migrate v4` of Fallow 3.59 changed.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};

use super::config::{
    PinnedTestFiles, TestOptInReason, V3_TEST_PATTERNS, apply_upgraded_duplication,
    has_test_patterns, pin_v3_duplication_files, section, set_tests_ignore_false,
};
use super::files::Edit;
use super::support::{
    self, BaselineConfigKeys, BaselineKind, BaselineSettings, DuplicationConfig, FallowConfig,
    clone_keys_need_files, configured_baseline,
};

/// `migrate v4` of Fallow 3.59 records `tests.ignore: false` in the baseline and
/// leaves the test patterns of v3 out of the baseline and of the config. Pin
/// the file set that v3 analyzed, unless a baseline accepts a clone in those
/// test files. `package` is the package of this run.
pub(super) fn pin_test_files(
    root: &Path,
    package: Option<&Path>,
    after: &mut Value,
    merged: &mut Value,
    pinned: &mut PinnedTestFiles,
) -> Result<(), String> {
    let current = &merged["duplication"];
    let explicit = current.pointer("/tests/ignore").is_some() && !pinned.set_tests_ignore_false;
    if current["ignoreDefaults"] == false || merged.pointer("/baselines/duplication").is_none() {
        return Ok(());
    }
    // The config without the patterns that this run added.
    let mut own = merged.clone();
    let list = own.pointer_mut("/duplication/ignore");
    if let Some(list) = list.and_then(Value::as_array_mut) {
        list.retain(|known| pinned.added.iter().all(|pattern| known != pattern));
    }
    let settings = support::load_upgraded_settings(&own)?;
    let mut roots = package_roots(root, &settings);
    roots.extend(
        [Some(root), package]
            .into_iter()
            .flatten()
            .map(Path::to_owned),
    );
    roots.sort();
    roots.dedup();
    let saved: Vec<(PathBuf, Value)> = roots
        .into_iter()
        .filter_map(|dir| read_v4_duplication(&dir, &settings).map(|source| (dir, source)))
        .collect();
    if explicit {
        if !saved.is_empty() {
            *merged = own;
        }
        return Ok(());
    }
    let duplication = &own["duplication"];
    let mode = duplication["mode"].as_str().unwrap_or("exact").to_owned();
    // Fallow 3.59 records `false` also when the config has no such key. V4
    // records its default, `true`.
    let ignore_symlinks = duplication["ignoreSymlinks"] == true;
    // One baseline that v4 saved settles the config.
    if saved.is_empty()
        || !saved.iter().all(|(_, source)| {
            has_bridge_shape(
                &duplication_section(source)["settings"],
                &mode,
                ignore_symlinks,
            )
        })
    {
        return Ok(());
    }
    for (dir, source) in &saved {
        if accepts_test_files(dir, source, &settings)? {
            // `keep_recorded_files` restores the list of the config itself.
            *merged = own;
            if !pinned.set_tests_ignore_false {
                set_tests_ignore_false(section(after, "duplication")?)?;
                set_tests_ignore_false(section(merged, "duplication")?)?;
                pinned.set_tests_ignore_false = true;
                pinned.opt_in_reason = TestOptInReason::PreserveFileSet;
            }
            return Ok(());
        }
    }
    if !has_test_patterns(&merged["duplication"]["ignore"]) {
        let mut current = merged["duplication"].clone();
        if let Some(tests) = current.get_mut("tests").and_then(Value::as_object_mut) {
            tests.remove("ignore");
        }
        pinned.set_tests_ignore_false = false;
        pin_v3_duplication_files(section(after, "duplication")?, &current, pinned)?;
        apply_upgraded_duplication(after, merged);
    }
    pinned.opt_in_reason = TestOptInReason::SavedByFallow3;
    Ok(())
}

pub(in crate::migrate) fn duplication_section(source: &Value) -> &Value {
    source
        .get("duplication")
        .unwrap_or_else(|| &source["dupes"])
}

pub(in crate::migrate) fn read_v4_duplication(root: &Path, config: &FallowConfig) -> Option<Value> {
    let keys = BaselineConfigKeys {
        baselines: &config.baselines,
    };
    configured_baseline(root, BaselineKind::Duplication, keys)
        .and_then(|path| Edit::read(root, &path).ok())
        .and_then(|edit| serde_json::from_str::<Value>(edit.before()).ok())
        .filter(|source| source.get("version").is_some())
}

/// V3 skipped the test files, so only a baseline that v4 saved can accept a
/// clone that needs them. The search uses the saved settings, because a command
/// line option can replace a value of the config.
fn accepts_test_files(root: &Path, source: &Value, config: &FallowConfig) -> Result<bool, String> {
    let section = duplication_section(source);
    let keys: Vec<String> =
        Deserialize::deserialize(&section["normalized_clone_fingerprints"]).unwrap_or_default();
    let settings = &section["settings"];
    let production = settings["production"] == true;
    let mut config = config.clone();
    if let Some(saved) = saved_duplication(settings) {
        config.duplication = saved;
    }
    clone_keys_need_files(root, &keys, &config, production, &V3_TEST_PATTERNS)
}

/// The config section that gives the settings of a baseline.
fn saved_duplication(settings: &Value) -> Option<DuplicationConfig> {
    let mut section = camel_case_keys(&settings["thresholds"]);
    let fields = section.as_object_mut()?;
    fields.insert("mode".into(), settings["mode"].clone());
    // These values do not change the clones, or a config cannot have them.
    for name in ["ignoredClones", "threshold"] {
        fields.remove(name);
    }
    if let Some(flags) = fields.get_mut("normalization") {
        flags.as_object_mut()?.remove("localsOnly");
    }
    Deserialize::deserialize(section).ok()
}

fn camel_case_keys(value: &Value) -> Value {
    let Some(fields) = value.as_object() else {
        return value.clone();
    };
    let camel = |name: &str| {
        let mut result = String::new();
        for (index, word) in name.split('_').enumerate() {
            let (head, tail) = word.split_at(word.len().min(1));
            if index == 0 {
                result.push_str(head);
            } else {
                result.push_str(&head.to_ascii_uppercase());
            }
            result.push_str(tail);
        }
        result
    };
    fields
        .iter()
        .map(|(name, value)| (camel(name), camel_case_keys(value)))
        .collect()
}

/// True for the settings that `migrate v4` of Fallow 3.59 records for a config
/// with this mode and this symlink setting. V4 can save the same settings.
fn has_bridge_shape(settings: &Value, mode: &str, ignore_symlinks: bool) -> bool {
    let thresholds = camel_case_keys(&settings["thresholds"]);
    settings["mode"] == mode
        && thresholds["ignoreSymlinks"] == ignore_symlinks
        && thresholds["ignoreDefaults"] == true
        && thresholds["tests"]["ignore"] == false
        && thresholds["ignore"].is_array()
}

/// Record the settings of the config in a baseline from Fallow 3.59, as the
/// migration of a v3 baseline does. A baseline that a parent config names has
/// the settings of the parent. The missing test patterns show the origin.
pub(in crate::migrate) fn adopt_settings(source: &mut Value, config: &DuplicationConfig) -> bool {
    let name = if source.get("duplication").is_some() {
        "duplication"
    } else {
        "dupes"
    };
    let Some(settings) = source.pointer_mut(&format!("/{name}/settings")) else {
        return false;
    };
    let from_fallow_3 =
        has_bridge_shape(settings, &config.mode.to_string(), config.ignore_symlinks)
            && !has_test_patterns(&settings["thresholds"]["ignore"]);
    if config.tests.ignore
        || !config.ignore_defaults
        || !has_test_patterns(&json!(config.ignore))
        || !from_fallow_3
    {
        return false;
    }
    let production = settings["production"] == true;
    let current = json!(BaselineSettings::duplication(config, production));
    for key in ["mode", "thresholds"] {
        settings[key] = current[key].clone();
    }
    true
}

/// The workspace packages without a config of their own.
fn package_roots(root: &Path, config: &FallowConfig) -> Vec<PathBuf> {
    let patterns = config
        .workspaces
        .as_ref()
        .map_or(&[][..], |workspaces| workspaces.patterns.as_slice());
    let shares_config = |dir: &Path| {
        let own = support::try_find_config_file(dir).ok().flatten();
        own.is_none_or(|own| {
            let dir = own.parent().and_then(|dir| dunce::canonicalize(dir).ok());
            dir.is_none_or(|dir| root.starts_with(&dir))
        })
    };
    support::discover_workspaces_with_patterns(root, patterns)
        .into_iter()
        .map(|workspace| workspace.root)
        .filter(|dir| shares_config(dir))
        .collect()
}
