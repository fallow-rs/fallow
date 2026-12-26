use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use fallow_io::path_guard::{is_protected_link_target, outside_link};
use fallow_io::read_guard::{DEFAULT_MAX_READ_BYTES, read_bytes_inside, read_to_string_inside};
use serde_json::Value;

pub(in crate::migrate) enum OptionalEdit {
    Text(Edit),
    NonUtf8(PathBuf),
}

pub(in crate::migrate) struct Edit {
    pub path: PathBuf,
    /// The text on disk. `None` for a file that the migration creates.
    before: Option<String>,
    pub after: String,
}

impl Edit {
    pub(in crate::migrate) fn before(&self) -> &str {
        self.before.as_deref().unwrap_or_default()
    }

    pub(in crate::migrate) fn read(root: &Path, path: &Path) -> Result<Self, String> {
        if outside_link(root, path).is_some() {
            return Err(format!("Unsafe migration path: {}", path.display()));
        }
        let target = dunce::canonicalize(path).map_err(|e| format!("{}: {e}", path.display()))?;
        if !target.starts_with(root) || is_protected_link_target(root, &target) {
            return Err(format!("Protected migration path: {}", path.display()));
        }
        let before = read_to_string_inside(root, &target, DEFAULT_MAX_READ_BYTES)
            .map_err(|e| e.to_string())?;
        let path = target
            .strip_prefix(root)
            .map_err(|e| e.to_string())?
            .to_owned();
        Ok(Self {
            path,
            before: Some(before),
            after: String::new(),
        })
    }

    /// Read an optional migration scan target, keeping all path and I/O guards
    /// strict while returning [`OptionalEdit::NonUtf8`] for non-UTF-8 text so
    /// optional scans preserve the bytes and record a manual-review note.
    pub(in crate::migrate) fn read_optional(
        root: &Path,
        path: &Path,
    ) -> Result<OptionalEdit, String> {
        if outside_link(root, path).is_some() {
            return Err(format!("Unsafe migration path: {}", path.display()));
        }
        let target = dunce::canonicalize(path).map_err(|e| format!("{}: {e}", path.display()))?;
        if !target.starts_with(root) || is_protected_link_target(root, &target) {
            return Err(format!("Protected migration path: {}", path.display()));
        }
        let bytes =
            read_bytes_inside(root, &target, DEFAULT_MAX_READ_BYTES).map_err(|e| e.to_string())?;
        let rel = target
            .strip_prefix(root)
            .map_err(|e| e.to_string())?
            .to_owned();
        match String::from_utf8(bytes) {
            Ok(before) => Ok(OptionalEdit::Text(Self {
                path: rel,
                before: Some(before),
                after: String::new(),
            })),
            Err(_) => Ok(OptionalEdit::NonUtf8(rel)),
        }
    }

    fn check(&self, root: &Path) -> Result<(), String> {
        let path = root.join(&self.path);
        let same = if self.before.is_none() {
            !path.try_exists().map_err(|e| e.to_string())? && outside_link(root, &path).is_none()
        } else {
            let current = Self::read(root, &path)?;
            current.path == self.path && current.before == self.before
        };
        if !same {
            return Err(format!(
                "{} already exists or changed. Review it before migration.",
                self.path.display()
            ));
        }
        Ok(())
    }
}

pub(super) use super::support::Change;

pub(in crate::migrate) struct Plan {
    pub root: PathBuf,
    pub notes: Vec<String>,
    /// Steps that the user must complete before v4 can run.
    pub required: Vec<String>,
    /// The commands of the project after the edits.
    pub(super) commands: Vec<super::gates::Command>,
    /// The `--config` option for the printed commands, with a space after it.
    pub config_option: String,
    /// The config that this plan upgrades.
    pub(super) config_path: Option<PathBuf>,
    /// The settings of the parent configs that name the duplication baseline.
    pub baseline_owners: Vec<super::bridge_baseline::OwnerSettings>,
    /// The baselines that the config names, relative to the root.
    pub config_baselines: Vec<(super::support::BaselineKind, PathBuf)>,
    edits: Vec<Edit>,
    noted_baselines: rustc_hash::FxHashSet<PathBuf>,
    regression_source: Option<PathBuf>,
    pub(super) shared: super::config_paths::SharedConfigs,
    /// The plan upgrades a config of another root in memory only.
    pub(super) dropped: bool,
    /// The v3 test patterns that match at least one file under `root`.
    pub(in crate::migrate) v3_test_patterns: super::config::V3TestPatterns,
}

impl Plan {
    pub(super) fn new(root: &Path) -> Self {
        Self {
            root: root.into(),
            notes: vec![
                "fallow 3.59 and later read the upgraded files. Earlier versions do not.".into(),
            ],
            required: Vec::new(),
            commands: Vec::new(),
            config_option: String::new(),
            config_path: None,
            baseline_owners: Vec::new(),
            config_baselines: Vec::new(),
            edits: Vec::new(),
            noted_baselines: rustc_hash::FxHashSet::default(),
            regression_source: None,
            shared: super::config_paths::SharedConfigs::default(),
            dropped: false,
            v3_test_patterns: super::config::V3TestPatterns::matching_in(root),
        }
    }

    /// The config of this run. The printed commands repeat `--config` when they
    /// do not find this config without it.
    pub(super) fn select_config(
        &mut self,
        explicit: Option<&Path>,
    ) -> Result<Option<PathBuf>, String> {
        let default = super::support::try_find_config_file(&self.root);
        let Some(explicit) = explicit else {
            self.config_path = default.clone().ok().flatten();
            return default;
        };
        let path = super::below_root(&self.root, explicit);
        if default.ok().flatten().as_ref() != Some(&path)
            && let Some(arg) = super::support::shell_path_arg(&super::shown_path(&self.root, &path))
        {
            self.config_option = format!("--config {arg} ");
        }
        self.config_path = Some(path.clone());
        Ok(Some(path))
    }

    pub(super) fn report_unsettled(
        &mut self,
        files: Option<super::config::UnsettledFiles>,
        saved: &super::support::SavedDuplication,
        config: &str,
    ) {
        use super::config::UnsettledFiles::{Baseline, Gate};
        match files {
            Some(Gate(step)) => self.require(format!("{config}: {step}")),
            Some(Baseline(note)) if saved.tests_ignore == Some(true) => {
                self.notes.push(format!("{config}: {note}"));
            }
            Some(Baseline(_)) | None => {}
        }
    }

    /// A plan that gives the upgraded values of a shared config to a package
    /// run. The run in the directory of that config reports its conflicts.
    pub(super) fn dropped(root: &Path) -> Self {
        Self {
            dropped: true,
            ..Self::new(root)
        }
    }

    /// The check of a config against each parent that it inherits from.
    pub(super) fn check_inherited(&self) -> fn(&Value, &Value) -> Result<(), String> {
        if self.dropped {
            |_, _| Ok(())
        } else {
            super::promoted::check_inherited
        }
    }

    pub(super) fn claim_regression_source(&mut self, path: &Path) -> Result<(), String> {
        let display = |p: &Path| {
            p.strip_prefix(&self.root)
                .unwrap_or(p)
                .to_string_lossy()
                .replace('\\', "/")
        };
        if let Some(prior) = &self.regression_source {
            return Err(format!(
                "Multiple configs define regression.baseline ({} and {}), which both target fallow-regression.json. Remove one embedded regression baseline before migration.",
                display(prior),
                display(path)
            ));
        }
        self.regression_source = Some(path.to_path_buf());
        Ok(())
    }

    pub(super) fn note_v4_only_key(&mut self, key: &str) {
        let replacement = format!(
            "fallow 4.0 and later read the upgraded files. Earlier versions, including 3.59, do not accept {key}."
        );
        if let Some(first) = self.notes.first_mut()
            && first.starts_with("fallow 3.59 and later read the upgraded files.")
        {
            *first = replacement;
        } else if !self.notes.iter().any(|note| note == &replacement) {
            self.notes.insert(0, replacement);
        }
    }

    pub(super) fn create(&mut self, path: PathBuf, after: String) -> Result<(), String> {
        let edit = Edit {
            path,
            before: None,
            after,
        };
        edit.check(&self.root)?;
        self.add(edit)
    }

    pub(in crate::migrate) fn has(&self, path: &Path) -> bool {
        self.edits.iter().any(|e| e.path == path)
    }

    pub(in crate::migrate) fn note_baseline(&mut self, path: PathBuf) {
        self.noted_baselines.insert(path);
    }

    pub(in crate::migrate) fn is_noted_baseline(&self, path: &Path) -> bool {
        self.noted_baselines.contains(path)
    }

    /// Whether an edit adds `text` to a file.
    pub(super) fn introduces(&self, text: &str) -> bool {
        self.edits
            .iter()
            .any(|edit| edit.after.matches(text).count() > edit.before().matches(text).count())
    }

    pub(in crate::migrate) fn read_optional(
        &mut self,
        path: &Path,
    ) -> Result<Option<Edit>, String> {
        match Edit::read_optional(&self.root, path)? {
            OptionalEdit::Text(edit) => Ok(Some(edit)),
            OptionalEdit::NonUtf8(rel_path) => {
                let display = rel_path.to_string_lossy().replace('\\', "/");
                let note = format!(
                    "{display}: left unchanged. File is not valid UTF-8. Check it by hand."
                );
                if !self.notes.iter().any(|existing| existing == &note) {
                    self.notes.push(note);
                }
                Ok(None)
            }
        }
    }

    pub(in crate::migrate) fn add(&mut self, edit: Edit) -> Result<(), String> {
        if let Some(existing) = self.edits.iter().find(|e| e.path == edit.path) {
            // Several analyses can use one baseline file.
            if existing.before == edit.before && existing.after == edit.after {
                return Ok(());
            }
            return Err(format!("Multiple outputs use {}", edit.path.display()));
        }
        self.edits.push(edit);
        Ok(())
    }

    /// The content that the plan gives to a file.
    pub(super) fn planned(&self, path: &Path) -> Option<&str> {
        let edit = self.edits.iter().find(|edit| edit.path == path)?;
        Some(&edit.after)
    }

    /// Add an edit, or change the edit that the plan already has for the file.
    pub(super) fn replace(&mut self, edit: Edit) {
        match self.edits.iter_mut().find(|known| known.path == edit.path) {
            Some(known) => known.after = edit.after,
            None => self.edits.push(edit),
        }
    }

    pub(in crate::migrate) fn require(&mut self, step: String) {
        if !self.required.contains(&step) {
            self.required.push(step);
        }
    }

    pub(super) fn changes(&self) -> Vec<Change> {
        self.edits
            .iter()
            .map(|edit| {
                let path = edit.path.to_string_lossy().replace('\\', "/");
                let diff = super::support::unified_diff(
                    edit.before(),
                    &edit.after,
                    &format!("v3/{path}"),
                    &format!("v4/{path}"),
                );
                Change { path, diff }
            })
            .collect()
    }

    pub(super) fn apply(&self) -> Result<(), String> {
        for edit in &self.edits {
            edit.check(&self.root)?;
        }
        for (index, edit) in self.edits.iter().enumerate() {
            if let Err(error) = self.write(edit) {
                let mut message = format!("Cannot write {}: {error}", edit.path.display());
                for written in self.edits[..index].iter().rev() {
                    if self.restore(written).is_err() {
                        let _ = write!(
                            message,
                            ". Check {}. Rollback failed",
                            written.path.display()
                        );
                    }
                }
                return Err(message);
            }
        }
        Ok(())
    }

    fn write(&self, edit: &Edit) -> Result<(), String> {
        edit.check(&self.root)?;
        let path = self.root.join(&edit.path);
        if edit.before.is_none() {
            let mut file =
                tempfile::NamedTempFile::new_in(&self.root).map_err(|e| e.to_string())?;
            file.write_all(edit.after.as_bytes())
                .map_err(|e| e.to_string())?;
            file.persist_noclobber(path).map_err(|e| e.to_string())?;
        } else {
            fallow_io::atomic_file::replace_user_file(&path, edit.after.as_bytes())
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn restore(&self, edit: &Edit) -> Result<(), String> {
        let path = self.root.join(&edit.path);
        let current = Edit::read(&self.root, &path)?;
        let contents_changed = current.before() != edit.after;
        if current.path != edit.path || contents_changed {
            return Err("File changed".into());
        }
        match &edit.before {
            None => std::fs::remove_file(path),
            Some(before) => fallow_io::atomic_file::replace_user_file(&path, before.as_bytes()),
        }
        .map_err(|e| e.to_string())
    }
}
