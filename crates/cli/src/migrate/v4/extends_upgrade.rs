//! Upgrade local in-repo `extends` ancestors in topological order before
//! migrating the child config that extends them.

use std::path::{Path, PathBuf};

use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Value, json};

use super::files::{Edit, Plan};
use super::support::{self, render_config_edits};
use super::{
    config, config_format, config_paths, extract_embedded_regression, parse, promoted, security,
    shown_path, take_ignored_clones, v4_spelling,
};

pub(super) struct LocalExtendsState {
    pub overrides: FxHashMap<PathBuf, Value>,
    pub handled: FxHashSet<PathBuf>,
    pub pre_upgrade_merged: FxHashMap<PathBuf, Value>,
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
    if let Ok(canonical) = dunce::canonicalize(path) {
        handled.insert(canonical);
    }
    if before.get("extends").is_none() {
        return Ok(LocalExtendsState {
            overrides,
            handled,
            pre_upgrade_merged: FxHashMap::default(),
        });
    }
    let (ancestors, pre_upgrade_merged) = support::migration_extends_order(&plan.root, path)?;
    for ancestor in ancestors {
        handled.insert(ancestor.clone());
        upgrade_ancestor(plan, &ancestor, &pre_upgrade_merged, &mut overrides)?;
    }
    Ok(LocalExtendsState {
        overrides,
        handled,
        pre_upgrade_merged,
    })
}

fn upgrade_ancestor(
    plan: &mut Plan,
    ancestor: &Path,
    pre_upgrade_merged: &FxHashMap<PathBuf, Value>,
    overrides: &mut FxHashMap<PathBuf, Value>,
) -> Result<(), String> {
    let file = Edit::read(&plan.root, ancestor)?;
    let format = config_format(ancestor);
    let before = parse(file.before(), format)?;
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
                |local, parent, _| promoted::check_inherited(local, parent),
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
            |local, parent, _| promoted::check_inherited(local, parent),
        )?
        .0
    } else {
        before.clone()
    };
    let mut after = before.clone();
    let ignored = take_ignored_clones(&mut after)?;
    let mut notes = Vec::new();
    let pinned = config::upgrade(&mut after, &effective, false, &mut notes)?;
    if !overrides.is_empty()
        && let Some(pre_upgrade) = pre_upgrade_merged.get(ancestor)
    {
        config::reconcile_inherited_normalization(&mut after, &effective, pre_upgrade)?;
    } else {
        config::keep_own_v3_mode(&mut after, &before, &effective)?;
    }
    extract_embedded_regression(plan, ancestor, &before)?;
    let clone_names = if let Some(keys) = ignored {
        let mut merged = effective;
        if merged == before {
            merged = after.clone();
        } else {
            take_ignored_clones(&mut merged)?;
            let original = merged.clone();
            config::upgrade(&mut merged, &original, false, &mut Vec::new())?;
            config::apply_upgraded_duplication(&after, &mut merged);
        }
        if let Some(map) = merged.as_object_mut() {
            map.remove("extends");
        }
        config_paths::retain_saved(&plan.root, &mut merged);
        let mut settings = support::load_upgraded_settings(&merged)?;
        let mut clones = support::CloneKeys::new(&plan.root);
        let recovered = support::recover_ignored(&mut clones, &mut settings, &keys)?;
        notes.extend(recovered.notes(&shown_path(&plan.root, ancestor)));
        after["duplication"]["ignoredClones"] = json!(recovered.kept);
        recovered.renamed
    } else {
        FxHashMap::default()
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
