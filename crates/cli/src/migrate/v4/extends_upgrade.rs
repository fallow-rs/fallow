//! Upgrade local in-repo `extends` ancestors in topological order before
//! migrating the child config that extends them.

use std::path::{Path, PathBuf};

use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Value, json};

use super::files::{Edit, Plan};
use super::support::{self, render_config_edits};
use super::{
    config, config_format, config_names, config_paths, extract_embedded_regression, parse,
    promoted, security, take_ignored_clones,
};

pub(super) struct LocalExtendsState {
    pub overrides: FxHashMap<PathBuf, Value>,
    pub handled: FxHashSet<PathBuf>,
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
        return Ok(LocalExtendsState { overrides, handled });
    }
    let ancestors = support::migration_extends_order(&plan.root, path)?;
    for ancestor in ancestors {
        handled.insert(ancestor.clone());
        upgrade_ancestor(plan, &ancestor, &mut overrides)?;
    }
    Ok(LocalExtendsState { overrides, handled })
}

fn upgrade_ancestor(
    plan: &mut Plan,
    ancestor: &Path,
    overrides: &mut FxHashMap<PathBuf, Value>,
) -> Result<(), String> {
    let mut file = Edit::read(&plan.root, ancestor)?;
    let format = config_format(ancestor);
    let before = parse(&file.before, format)?;
    if !support::config_needs_v4_upgrade(&before) {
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
    extract_embedded_regression(plan, ancestor, &before)?;
    if let Some(keys) = ignored {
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
        let mut settings = support::load_upgraded_settings(merged)?;
        let mut clones = support::CloneKeys::new(&plan.root);
        let full = support::recover_ignored(&mut clones, &mut settings, &keys)?;
        if full != keys {
            notes.push("Check the recovered clone keys against the original revision.".into());
        }
        after["duplication"]["ignoredClones"] = json!(full);
    }
    notes.extend(config::test_patterns_note(&pinned));
    for note in notes {
        if note != security::DEFAULT_SCOPE_NOTE && !plan.notes.contains(&note) {
            plan.notes.push(note);
        }
    }
    if after.pointer("/duplication/tests/ignore").is_some() {
        plan.note_v4_only_key("duplication.tests.ignore");
    }
    if before != after {
        file.after = render_config_edits(
            &file.before,
            format,
            before.as_object().ok_or("Expected a config object")?,
            after.as_object().ok_or("Expected a config object")?,
            &|key| {
                config_names::v4_name(key)
                    .or_else(|| support::replacement_rule_code(key))
                    .or_else(|| support::closest_rule_name(key))
                    .map(str::to_owned)
            },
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
