//! The second migration of a project that `migrate v4` of Fallow 3.59 changed.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};

use super::config::{
    PinnedTestFiles, TestOptInReason, V3_TEST_PATTERNS, V3TestPatterns, apply_upgraded_duplication,
    has_test_patterns, pin_v3_duplication_files, section, set_tests_ignore_false,
};
use super::files::{Edit, Plan};
use super::support::{
    self, BaselineConfigKeys, BaselineKind, BaselineSettings, DuplicationConfig, FallowConfig,
    clone_keys_need_files, configured_baseline, matching_clone_keys,
};

/// The settings that a migration records for a parent config that names the
/// baseline. The migration of Fallow 3.59 leaves out the test patterns.
#[derive(PartialEq, Eq)]
pub(in crate::migrate) struct OwnerSettings(Value);

impl OwnerSettings {
    pub(super) fn from_config(config: &DuplicationConfig) -> Self {
        Self::from_baseline(&json!(BaselineSettings::duplication(config, false)))
    }

    fn from_baseline(settings: &Value) -> Self {
        let mut thresholds = camel_case_keys(&settings["thresholds"]);
        if let Some(fields) = thresholds.as_object_mut() {
            // The upgrade can change these values, and they find no clones.
            fields.remove("threshold");
            fields.remove("ignoredClones");
        }
        if let Some(list) = thresholds["ignore"].as_array_mut() {
            list.retain(|known| V3_TEST_PATTERNS.iter().all(|pattern| known != pattern));
        }
        Self(json!({"mode": settings["mode"], "thresholds": thresholds}))
    }
}

/// Scope for pinning v3 test files on a bridge baseline.
#[derive(Clone, Copy)]
pub(super) struct PinScope<'a> {
    pub root: &'a Path,
    pub package: Option<&'a Path>,
    pub owners: &'a [OwnerSettings],
    pub live: V3TestPatterns,
}

impl<'a> PinScope<'a> {
    pub(super) fn new(
        root: &'a Path,
        package: Option<&'a Path>,
        owners: &'a [OwnerSettings],
        live: V3TestPatterns,
    ) -> Self {
        Self {
            root,
            package,
            owners,
            live,
        }
    }
}

/// `migrate v4` of Fallow 3.59 records `tests.ignore: false` in the baseline and
/// leaves the test patterns of v3 out of the baseline and of the config. Pin
/// the file set that v3 analyzed, unless a baseline accepts a clone in those
/// test files. `scope.package` is the package of this run. `scope.owners` are
/// the settings of the parent configs that name the baseline.
pub(super) fn pin_test_files(
    scope: PinScope<'_>,
    after: &mut Value,
    merged: &mut Value,
    pinned: &mut PinnedTestFiles,
) -> Result<(), String> {
    let PinScope {
        root,
        package,
        owners,
        live,
    } = scope;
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
        // `keep_recorded_files` restores the list of the config itself when a
        // baseline does not have the patterns.
        let has_patterns = |source: &Value| {
            has_test_patterns(
                &duplication_section(source)["settings"]["thresholds"]["ignore"],
                live,
            )
        };
        if !saved.iter().all(|(_, source)| has_patterns(source)) {
            *merged = own;
        }
        return Ok(());
    }
    let duplication = &own["duplication"];
    let mode = duplication["mode"].as_str().unwrap_or("exact");
    // Fallow 3.59 records `false` also when the config has no such key. V4
    // records its default, `true`.
    let ignore_symlinks = duplication["ignoreSymlinks"] == true;
    // One baseline that v4 saved settles the config.
    if saved.is_empty()
        || !saved.iter().all(|(_, source)| {
            let settings = &duplication_section(source)["settings"];
            has_bridge_shape(settings, mode, ignore_symlinks)
                || owners.contains(&OwnerSettings::from_baseline(settings))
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
    if merged.pointer("/duplication/tests/ignore") != Some(&false.into())
        || !has_test_patterns(&merged["duplication"]["ignore"], live)
    {
        let mut current = merged["duplication"].clone();
        if let Some(tests) = current.get_mut("tests").and_then(Value::as_object_mut) {
            tests.remove("ignore");
        }
        pinned.set_tests_ignore_false = false;
        pin_v3_duplication_files(section(after, "duplication")?, &current, live, pinned)?;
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
    // Another version of v4 can record a setting that this version cannot read.
    let known = BaselineSettings::duplication(&DuplicationConfig::default(), false);
    let known = camel_case_keys(&json!(known)["thresholds"]);
    fields.retain(|name, _| name == "mode" || known.get(name).is_some());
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
            let mut rest = word.chars();
            if index > 0 {
                result.extend(rest.next().map(|first| first.to_ascii_uppercase()));
            }
            result.push_str(rest.as_str());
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

/// What `adopt_settings` did with a baseline.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::migrate) enum Adoption {
    /// The baseline does not come from a migration, or it needs no change.
    NotNeeded,
    Recorded,
    /// The baseline has the settings of a parent config. A migration or a
    /// command option can have recorded them.
    Uncertain,
    /// The settings of the config do not find an accepted clone.
    LosesClones,
}

/// Record the settings of the config in a baseline from Fallow 3.59, as the
/// migration of a v3 baseline does. The missing test patterns show the origin.
/// A baseline that a parent config names has the settings of the parent, and
/// `owners` are these settings.
pub(in crate::migrate) fn adopt_settings(
    root: &Path,
    source: &mut Value,
    config: &FallowConfig,
    owners: &[OwnerSettings],
    live: V3TestPatterns,
) -> Result<Adoption, String> {
    let duplication = &config.duplication;
    let settings = &duplication_section(source)["settings"];
    if duplication.tests.ignore || same_detection(settings, duplication) {
        return Ok(Adoption::NotNeeded);
    }
    let missing_test_patterns = if live.is_empty() {
        has_test_patterns(&json!(duplication.ignore), V3TestPatterns::all())
            && !has_test_patterns(&settings["thresholds"]["ignore"], V3TestPatterns::all())
    } else {
        has_test_patterns(&json!(duplication.ignore), live)
            && !has_test_patterns(&settings["thresholds"]["ignore"], live)
    };
    if owners.contains(&OwnerSettings::from_baseline(settings)) {
        if same_file_set(settings, duplication) {
            return Ok(Adoption::Uncertain);
        }
    } else if !duplication.ignore_defaults
        || !missing_test_patterns
        || !has_bridge_shape(
            settings,
            &duplication.mode.to_string(),
            duplication.ignore_symlinks,
        )
    {
        return Ok(Adoption::NotNeeded);
    }
    if !keeps_accepted_clones(root, source, config, live)? {
        return Ok(Adoption::LosesClones);
    }
    record_settings(source, duplication);
    Ok(Adoption::Recorded)
}

/// No command option changes these settings. Thus a baseline with other values
/// already fails each command that uses the config.
fn same_file_set(settings: &Value, config: &DuplicationConfig) -> bool {
    let current = json!(BaselineSettings::duplication(config, false));
    let saved = camel_case_keys(&settings["thresholds"]);
    let current = camel_case_keys(&current["thresholds"]);
    ["ignore", "ignoreDefaults", "tests"]
        .iter()
        .all(|key| saved[key] == current[key])
}

/// True when a baseline has the duplication settings of the config. The gate
/// limit does not change the clones, and a command option can replace it.
fn same_detection(settings: &Value, config: &DuplicationConfig) -> bool {
    let detection = |settings: &Value| {
        let mut thresholds = camel_case_keys(&settings["thresholds"]);
        if let Some(fields) = thresholds.as_object_mut() {
            fields.remove("threshold");
        }
        thresholds
    };
    let current = json!(BaselineSettings::duplication(config, false));
    settings["mode"] == current["mode"] && detection(settings) == detection(&current)
}

/// Whether the saved settings and the config agree on each setting that a
/// command option can change.
fn same_options(settings: &Value, config: &DuplicationConfig) -> bool {
    let current = json!(BaselineSettings::duplication(config, false));
    let saved = camel_case_keys(&settings["thresholds"]);
    let expected = camel_case_keys(&current["thresholds"]);
    settings["mode"] == current["mode"]
        && [
            "minTokens",
            "minLines",
            "minOccurrences",
            "skipLocal",
            "crossLanguage",
            "ignoreImports",
        ]
        .iter()
        .all(|key| saved[*key] == expected[*key])
}

fn record_settings(source: &mut Value, config: &DuplicationConfig) {
    let name = if source.get("duplication").is_some() {
        "duplication"
    } else {
        "dupes"
    };
    let settings = &mut source[name]["settings"];
    let production = settings["production"] == true;
    let current = json!(BaselineSettings::duplication(config, production));
    for key in ["mode", "thresholds"] {
        settings[key] = current[key].clone();
    }
}

/// True when `config` finds each accepted clone that the saved settings find,
/// with or without the test files that v3 skipped.
fn keeps_accepted_clones(
    root: &Path,
    source: &Value,
    config: &FallowConfig,
    live: V3TestPatterns,
) -> Result<bool, String> {
    let section = duplication_section(source);
    let keys: Vec<String> =
        Deserialize::deserialize(&section["normalized_clone_fingerprints"]).unwrap_or_default();
    let production = section["settings"]["production"] == true;
    let Some(saved) = saved_duplication(&section["settings"]) else {
        return Ok(keys.is_empty());
    };
    let mut search = config.clone();
    search.duplication = saved;
    let mut accepted = matching_clone_keys(root, &keys, &search, production)?;
    if !has_test_patterns(&json!(search.duplication.ignore), live) {
        let ignore = &mut search.duplication.ignore;
        ignore.extend(live.iter().map(str::to_owned));
        accepted.extend(matching_clone_keys(root, &keys, &search, production)?);
    }
    Ok(accepted.is_subset(&matching_clone_keys(root, &keys, config, production)?))
}

/// `--baseline <path>` repairs a baseline that has other settings than the
/// config. When a new save is necessary, the report names the command.
/// `config` has the settings after the migration.
pub(super) fn align_named(
    plan: &mut Plan,
    path: &Path,
    config: &FallowConfig,
) -> Result<(), String> {
    let mut edit = Edit::read(&plan.root, path)?;
    let content = plan
        .planned(&edit.path)
        .unwrap_or_else(|| edit.before())
        .to_owned();
    let source = serde_json::from_str::<Value>(&content).ok();
    let Some(mut source) = source.filter(|source| {
        source.get("version").is_some() && duplication_section(source).is_object()
    }) else {
        return Ok(());
    };
    let shown = edit.path.to_string_lossy().replace('\\', "/");
    // This run does the step that a plain migration prints.
    let align = support::align_duplication_note(plan, &shown);
    plan.required.retain(|step| *step != align);
    let settings = &duplication_section(&source)["settings"];
    // Only a migration, or a config with both keys, records this file set. A
    // save by a command with options also records the values of the options.
    let thresholds = camel_case_keys(&settings["thresholds"]);
    // `--no-ignore-symlinks` explains the only difference in the file set.
    let has_symlink_option =
        config.duplication.ignore_symlinks && same_file_set(settings, &config.duplication);
    let migrated = support::is_v3_baseline(edit.before())
        || (thresholds["ignoreSymlinks"] == false
            && thresholds["tests"]["ignore"] == false
            && !has_symlink_option
            && same_options(settings, &config.duplication));
    if same_detection(settings, &config.duplication) {
        if content == edit.before() {
            plan.notes.push(support::same_settings_note(&shown));
        }
    } else if migrated && keeps_accepted_clones(&plan.root, &source, config, plan.v3_test_patterns)?
    {
        record_settings(&mut source, &config.duplication);
        edit.after = serde_json::to_string_pretty(&source).map_err(|e| e.to_string())?;
        plan.replace(edit);
    } else {
        plan.require(support::save_duplication_note(plan, &shown));
    }
    Ok(())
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
