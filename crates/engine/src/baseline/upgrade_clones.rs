//! Recover a full clone key only from a unique group in the original sources.

use std::path::Path;

use fallow_config::{FallowConfig, OutputFormat, ProductionAnalysis};
use rustc_hash::FxHashMap;

use super::super::{DuplicationBaselineData, clone_group_key, legacy_clone_group_fingerprint_key};
use crate::duplicates::{CloneFingerprintSet, clone_instance_hash};
use crate::session::AnalysisSession;

type Lookup = FxHashMap<String, Option<String>>;

#[derive(Default)]
struct Matches {
    normalized: Lookup,
    raw: Lookup,
    locations: Lookup,
}

fn record(map: &mut Lookup, old: String, new: &str) {
    map.entry(old)
        .and_modify(|key| *key = None)
        .or_insert_with(|| Some(new.to_owned()));
}

impl Matches {
    fn detect(root: &Path, config: &FallowConfig, production: bool) -> Result<Self, String> {
        let mut resolved =
            config
                .clone()
                .resolve(root.to_owned(), OutputFormat::Json, 0, true, true, None);
        resolved.production = production;
        let session =
            AnalysisSession::from_config_without_run(resolved).map_err(|e| e.to_string())?;
        let mut options = config.duplicates.clone();
        options.ignored_clones.clear();
        let report = session.find_duplicates_with_defaults(&options, None).report;
        let fingerprints = CloneFingerprintSet::from_groups(&report.clone_groups);
        let mut result = Self::default();
        for group in &report.clone_groups {
            let hash = clone_instance_hash(&group.instances);
            let count = group.instances.len();
            let short = format!("dup:{:08x}:{count}", hash as u32);
            let assigned = fingerprints.ignored_clone_key_for_group(group);
            let full = if assigned == short {
                format!("dup:{hash:016x}:{count}")
            } else {
                assigned
            };
            record(&mut result.normalized, short, &full);
            record(
                &mut result.raw,
                legacy_clone_group_fingerprint_key(group),
                &full,
            );
            record(&mut result.locations, clone_group_key(group, root), &full);
        }
        Ok(result)
    }
}

/// One migration can need the same detection pass for ignored clones and a baseline.
pub struct CloneKeys<'a> {
    root: &'a Path,
    matches: Option<(bool, Matches)>,
}

impl<'a> CloneKeys<'a> {
    /// Start with no source reads. Full fingerprints need no detection pass.
    #[must_use]
    pub const fn new(root: &'a Path) -> Self {
        Self {
            root,
            matches: None,
        }
    }

    fn lookup(&mut self, config: &FallowConfig, production: bool) -> Result<&Matches, String> {
        if self
            .matches
            .as_ref()
            .is_none_or(|(saved, _)| *saved != production)
        {
            self.matches = Some((production, Matches::detect(self.root, config, production)?));
        }
        self.matches
            .as_ref()
            .map(|(_, keys)| keys)
            .ok_or_else(|| "No clone keys available".into())
    }

    /// Expand short ignored-clone fingerprints in the same scope as v3.
    ///
    /// # Errors
    ///
    /// A missing or ambiguous match requires a review of the original project.
    pub fn ignored(&mut self, config: &FallowConfig) -> Result<Vec<String>, String> {
        let production = config.production.for_analysis(ProductionAnalysis::Dupes);
        self.normalized(&config.duplicates.ignored_clones, config, production)
    }

    fn normalized(
        &mut self,
        keys: &[String],
        config: &FallowConfig,
        production: bool,
    ) -> Result<Vec<String>, String> {
        keys.iter()
            .map(|key| {
                if key
                    .strip_prefix("dup:")
                    .and_then(|s| s.split_once(':'))
                    .is_some_and(|(digest, _)| digest.len() == 8)
                {
                    recover(&self.lookup(config, production)?.normalized, key)
                } else {
                    Ok(key.clone())
                }
            })
            .collect()
    }

    pub(super) fn baseline(
        &mut self,
        data: &DuplicationBaselineData,
        config: &FallowConfig,
    ) -> Result<Vec<String>, String> {
        let production = data.saved_mode().production;
        if !data.normalized_clone_fingerprints.is_empty() || data.entry_count() == 0 {
            return self.normalized(&data.normalized_clone_fingerprints, config, production);
        }
        let matches = self.lookup(config, production)?;
        let (keys, lookup) = if data.clone_fingerprints.is_empty() {
            (&data.clone_groups, &matches.locations)
        } else {
            (&data.clone_fingerprints, &matches.raw)
        };
        keys.iter().map(|key| recover(lookup, key)).collect()
    }
}

fn recover(lookup: &Lookup, key: &str) -> Result<String, String> {
    lookup.get(key).cloned().flatten().ok_or_else(|| format!(
        "Cannot match clone key {key:?} to one group. Migrate on the original revision or review ignoredClones and run fallow dupes --save-baseline <path>."
    ))
}
