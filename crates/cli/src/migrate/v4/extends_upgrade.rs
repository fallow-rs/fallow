//! Upgrade local in-repo `extends` ancestors in topological order before
//! migrating the child config that extends them.

use std::path::{Path, PathBuf};

use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Value, json};

use super::bridge_baseline::OwnerSettings;
use super::files::{Edit, Plan};
use super::support::{self, render_config_edits};
use super::{
    config, config_format, config_names, config_paths, extract_embedded_regression, parse,
    security, shown_path, take_ignored_clones, v4_spelling,
};

pub(super) struct LocalExtendsState {
    pub overrides: FxHashMap<PathBuf, Value>,
    pub handled: FxHashSet<PathBuf>,
    pub pre_upgrade_merged: FxHashMap<PathBuf, Value>,
    pub chain: ConfigChain,
}

/// The configs of one run, from the config of the run to its first parent.
pub(super) struct ConfigChain {
    /// The v3 values of each config with the values of its parents.
    merged: Vec<Value>,
    live: config::V3TestPatterns,
}

impl ConfigChain {
    /// The settings of the parent configs that name a duplication baseline.
    /// A migration records the settings of the config that it upgrades.
    pub(super) fn baseline_owners(&self, root: &Path) -> Result<Vec<OwnerSettings>, String> {
        let names_baseline = |merged: &&Value| {
            [
                "/baselines/duplication",
                "/baselines/dupes",
                "/audit/dupesBaseline",
            ]
            .iter()
            .any(|path| merged.pointer(path).is_some())
        };
        self.merged
            .iter()
            .skip(1)
            .filter(names_baseline)
            .map(|merged| {
                let settings = clone_search_settings(root, self.live, merged)?;
                Ok(OwnerSettings::from_config(&settings.duplication))
            })
            .collect()
    }

    /// Give each v3 clone key its v4 name. `settings` are the upgraded
    /// settings of the config that has the keys. Each config of the chain can
    /// change the detection, and v4 can skip test files that v3 reads. Thus a
    /// clone can exist only with the v3 settings of one of the configs.
    pub(super) fn recover_ignored(
        &self,
        clones: &mut support::CloneKeys<'_>,
        settings: &mut support::FallowConfig,
        root: &Path,
        keys: &[String],
    ) -> Result<support::RecoveredClones, String> {
        let mut recovered = support::recover_ignored(clones, settings, keys)?;
        for (index, merged) in self.merged.iter().enumerate() {
            if recovered.omitted.is_empty() {
                break;
            }
            if self.merged[..index].contains(merged) {
                continue;
            }
            let mut search = clone_search_settings(root, self.live, merged)?;
            let mut clones = support::CloneKeys::new(root);
            let omitted = std::mem::take(&mut recovered.omitted);
            let found = support::recover_ignored(&mut clones, &mut search, &omitted)?;
            recovered.add_found(keys, found);
        }
        settings
            .duplication
            .ignored_clones
            .clone_from(&recovered.kept);
        Ok(recovered)
    }
}

/// Upgrade every unmigrated local in-repo `extends` ancestor of `path` in
/// topological order (parents before children), recording upgraded values in
/// memory so the child resolves against the upgraded parents.
pub(super) fn upgrade_local_extends(
    plan: &mut Plan,
    path: &Path,
    before: &Value,
) -> Result<LocalExtendsState, String> {
    let mut overrides = FxHashMap::default();
    let mut handled = FxHashSet::default();
    let entry = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    handled.insert(entry.clone());
    if before.get("extends").is_none() {
        return Ok(LocalExtendsState {
            overrides,
            handled,
            pre_upgrade_merged: FxHashMap::default(),
            chain: ConfigChain {
                merged: vec![before.clone()],
                live: plan.v3_test_patterns,
            },
        });
    }
    let (ancestors, pre_upgrade_merged) = support::migration_extends_order(&plan.root, path)?;
    let merged = std::iter::once(&entry)
        .chain(ancestors.iter().rev())
        .filter_map(|config| pre_upgrade_merged.get(config).cloned())
        .collect();
    let chain = ConfigChain {
        merged,
        live: plan.v3_test_patterns,
    };
    for ancestor in &ancestors {
        handled.insert(ancestor.clone());
        upgrade_ancestor(plan, ancestor, &chain, &pre_upgrade_merged, &mut overrides)?;
    }
    Ok(LocalExtendsState {
        overrides,
        handled,
        pre_upgrade_merged,
        chain,
    })
}

/// The settings of one config of the chain, for a clone search in the v3 file
/// set. `merged` has the values of its parents.
fn clone_search_settings(
    root: &Path,
    live: config::V3TestPatterns,
    merged: &Value,
) -> Result<support::FallowConfig, String> {
    let mut value = merged.clone();
    config_names::to_v4(&mut value)?;
    take_ignored_clones(&mut value)?;
    let before = value.clone();
    config::upgrade(&mut value, &before, false, live, &mut Vec::new())?;
    config::pin_v3_files(&mut value, live)?;
    if let Some(map) = value.as_object_mut() {
        map.remove("extends");
    }
    config_paths::retain_saved(root, &mut value);
    support::load_upgraded_settings(&value)
}

fn upgrade_ancestor(
    plan: &mut Plan,
    ancestor: &Path,
    chain: &ConfigChain,
    pre_upgrade_merged: &FxHashMap<PathBuf, Value>,
    overrides: &mut FxHashMap<PathBuf, Value>,
) -> Result<(), String> {
    let file = Edit::read(&plan.root, ancestor)?;
    let format = config_format(ancestor);
    let before = parse(file.before(), format)?;
    let check_inherited = plan.check_inherited();
    if before.pointer("/duplication/tests/ignore").is_some() {
        plan.note_v4_only_key("duplication.tests.ignore");
    }
    if !support::config_needs_v4_upgrade(&before) {
        if !overrides.is_empty()
            && before.get("extends").is_some()
            && let Some(pre_upgrade) = pre_upgrade_merged.get(ancestor)
        {
            let effective = support::effective_migration_input_with_overrides(
                &plan.root,
                ancestor,
                overrides,
                |local, parent, _| check_inherited(local, parent),
            )?
            .0;
            let mut after = before.clone();
            config::reconcile_inherited_normalization(&mut after, &effective, pre_upgrade)?;
            let upgrade = AncestorUpgrade {
                before: &before,
                after,
                clone_names: FxHashMap::default(),
            };
            record_ancestor_edit(plan, ancestor, file, upgrade, overrides)?;
        }
        return Ok(());
    }
    let effective = if before.get("extends").is_some() {
        support::effective_migration_input_with_overrides(
            &plan.root,
            ancestor,
            overrides,
            |local, parent, _| check_inherited(local, parent),
        )?
        .0
    } else {
        before.clone()
    };
    let mut after = before.clone();
    let ignored = take_ignored_clones(&mut after)?;
    let mut notes = Vec::new();
    let pinned = config::upgrade(
        &mut after,
        &effective,
        false,
        plan.v3_test_patterns,
        &mut notes,
    )?;
    if !overrides.is_empty()
        && let Some(pre_upgrade) = pre_upgrade_merged.get(ancestor)
    {
        config::reconcile_inherited_normalization(&mut after, &effective, pre_upgrade)?;
    } else {
        let parent_mode = ancestor_duplication_mode(&plan.root, ancestor, pre_upgrade_merged);
        config::keep_own_v3_mode(&mut after, &before, &effective, parent_mode.as_deref())?;
    }
    extract_embedded_regression(plan, ancestor, &before)?;
    let clone_names = match ignored {
        Some(keys) => recover_ancestor_ignored_clones(
            plan,
            AncestorCloneInput {
                ancestor,
                chain,
                before: &before,
                effective,
                keys: &keys,
            },
            &mut after,
            &mut notes,
        )?,
        None => FxHashMap::default(),
    };
    notes.extend(config::test_patterns_note(&pinned));
    for note in notes {
        if note != security::DEFAULT_SCOPE_NOTE && !plan.notes.contains(&note) {
            plan.notes.push(note);
        }
    }
    if after.pointer("/duplication/tests/ignore").is_some() {
        plan.note_v4_only_key("duplication.tests.ignore");
    }
    let upgrade = AncestorUpgrade {
        before: &before,
        after,
        clone_names,
    };
    record_ancestor_edit(plan, ancestor, file, upgrade, overrides)
}

struct AncestorCloneInput<'a> {
    ancestor: &'a Path,
    chain: &'a ConfigChain,
    before: &'a Value,
    effective: Value,
    keys: &'a [String],
}

fn recover_ancestor_ignored_clones(
    plan: &Plan,
    input: AncestorCloneInput<'_>,
    after: &mut Value,
    notes: &mut Vec<String>,
) -> Result<FxHashMap<String, String>, String> {
    let AncestorCloneInput {
        ancestor,
        chain,
        before,
        effective,
        keys,
    } = input;
    let mut merged = effective;
    if merged == *before {
        merged = after.clone();
    } else {
        take_ignored_clones(&mut merged)?;
        let original = merged.clone();
        config::upgrade(
            &mut merged,
            &original,
            false,
            plan.v3_test_patterns,
            &mut Vec::new(),
        )?;
        config::apply_upgraded_duplication(after, &mut merged);
    }
    if let Some(map) = merged.as_object_mut() {
        map.remove("extends");
    }
    config_paths::retain_saved(&plan.root, &mut merged);
    let mut settings = support::load_upgraded_settings(&merged)?;
    let mut clones = support::CloneKeys::new(&plan.root);
    let recovered = chain.recover_ignored(&mut clones, &mut settings, &plan.root, keys)?;
    notes.extend(recovered.notes(&shown_path(&plan.root, ancestor)));
    after["duplication"]["ignoredClones"] = json!(recovered.kept);
    Ok(recovered.renamed)
}

/// The values of one extended config before and after its upgrade.
struct AncestorUpgrade<'a> {
    before: &'a Value,
    after: Value,
    /// Each short clone key with its full v4 key.
    clone_names: FxHashMap<String, String>,
}

fn record_ancestor_edit(
    plan: &mut Plan,
    ancestor: &Path,
    mut file: Edit,
    upgrade: AncestorUpgrade<'_>,
    overrides: &mut FxHashMap<PathBuf, Value>,
) -> Result<(), String> {
    let AncestorUpgrade {
        before,
        after,
        clone_names,
    } = upgrade;
    if before != &after {
        let format = config_format(ancestor);
        file.after = render_config_edits(
            file.before(),
            format,
            before.as_object().ok_or("Expected a config object")?,
            after.as_object().ok_or("Expected a config object")?,
            &|key| v4_spelling(key, &clone_names),
        )
        .map_err(|e| e.to_string())?;
        if parse(&file.after, format)? != after {
            return Err("Cannot represent the migration in this config. No files written.".into());
        }
        plan.add(file)?;
        overrides.insert(ancestor.to_path_buf(), after);
    }
    Ok(())
}

/// Effective `duplication.mode` (or v3 `duplicates.mode`) set by any actual
/// transitive `extends` ancestor of `path`, never siblings or descendants.
pub(super) fn ancestor_duplication_mode(
    root: &Path,
    path: &Path,
    pre_upgrade_merged: &FxHashMap<PathBuf, Value>,
) -> Option<String> {
    let (actual_ancestors, _) = support::migration_extends_order(root, path).ok()?;
    actual_ancestors.iter().rev().find_map(|ancestor| {
        let value = pre_upgrade_merged.get(ancestor)?;
        value
            .pointer("/duplication/mode")
            .or_else(|| value.pointer("/duplicates/mode"))
            .and_then(Value::as_str)
            .map(str::to_owned)
    })
}
