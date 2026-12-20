//! Recover a full clone key only from a unique group in the original sources.

use std::path::Path;

use fallow_config::{FallowConfig, OutputFormat, ProductionAnalysis};
use rustc_hash::FxHashMap;
use serde::Deserialize;

use super::relative_path;
use crate::duplication::CloneFingerprintSet;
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
        let mut input = config.clone();
        input.production = config.production.for_run(production);
        let resolved = input.resolve(root.to_owned(), OutputFormat::Json, 0, true, true, None);
        let session =
            AnalysisSession::from_config_without_run(resolved).map_err(|e| e.to_string())?;
        let mut options = config.duplication.clone();
        options.ignored_clones.clear();
        let report = session
            .find_duplication_with_defaults(&options, None)
            .report;
        let fingerprints = CloneFingerprintSet::from_groups(&report.clone_groups);
        let mut result = Self::default();
        for group in &report.clone_groups {
            let full = fingerprints.ignored_clone_key_for_group(group);
            // V3 kept the low 32 bits of the normalized 64-bit fingerprint.
            let digest = full
                .strip_prefix(crate::duplication::FINGERPRINT_PREFIX)
                .and_then(|key| key.get(8..16))
                .ok_or("Expected a 16-digit clone fingerprint")?;
            let short = format!("dup:{digest}:{}", group.instances.len());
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

/// Result of upgrading saved duplication baseline keys against the current sources.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct BaselineCloneUpgrade {
    /// Full v4 clone keys recovered or kept from the saved baseline.
    pub upgraded: Vec<String>,
    /// Legacy or invalid keys that did not match a single current clone group.
    pub dropped: Vec<String>,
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
    pub fn ignored(
        &mut self,
        keys: &[String],
        config: &FallowConfig,
    ) -> Result<Vec<String>, String> {
        let production = config
            .production
            .for_analysis(ProductionAnalysis::Duplication);
        self.normalized(keys, config, production)
    }

    fn normalized(
        &mut self,
        keys: &[String],
        config: &FallowConfig,
        production: bool,
    ) -> Result<Vec<String>, String> {
        keys.iter()
            .map(|key| {
                if is_short_clone_key(key) {
                    recover(&self.lookup(config, production)?.normalized, key)
                } else if fallow_config::is_valid_ignored_clone_key(key) {
                    Ok(key.clone())
                } else {
                    Err(format!(
                        "Invalid clone key {key:?}. Expected a fingerprint and an instance count."
                    ))
                }
            })
            .collect()
    }

    /// Upgrade v3 baseline keys in the production scope of the saved run.
    ///
    /// Uniquely matched keys upgrade to their v4 form. Stale, ambiguous, or
    /// malformed keys are returned in `dropped` so migration does not abort on
    /// baseline drift.
    ///
    /// # Errors
    ///
    /// Returns an error if the legacy payload cannot be deserialized or clone
    /// detection fails.
    pub fn baseline(
        &mut self,
        source: &serde_json::Value,
        config: &FallowConfig,
    ) -> Result<BaselineCloneUpgrade, String> {
        #[derive(Default, serde::Deserialize)]
        #[serde(default)]
        struct Legacy {
            scope_reasons: Vec<String>,
            normalized_clone_fingerprints: Vec<String>,
            clone_fingerprints: Vec<String>,
            clone_groups: Vec<String>,
        }
        let data = Legacy::deserialize(source).map_err(|e| e.to_string())?;
        let production =
            fallow_output::BaselineMode::from_saved_names(&data.scope_reasons).production;
        let mut upgrade = BaselineCloneUpgrade::default();
        if !data.normalized_clone_fingerprints.is_empty()
            || (data.clone_fingerprints.is_empty() && data.clone_groups.is_empty())
        {
            for key in &data.normalized_clone_fingerprints {
                if is_short_clone_key(key) {
                    if let Some(full) = self
                        .lookup(config, production)?
                        .normalized
                        .get(key)
                        .cloned()
                        .flatten()
                    {
                        upgrade.upgraded.push(full);
                    } else {
                        upgrade.dropped.push(key.clone());
                    }
                } else if fallow_config::is_valid_ignored_clone_key(key)
                    && !crate::duplication::is_unparsed_collision_key(key)
                {
                    upgrade.upgraded.push(key.clone());
                } else {
                    upgrade.dropped.push(key.clone());
                }
            }
            return Ok(upgrade);
        }
        let matches = self.lookup(config, production)?;
        let (keys, lookup) = if data.clone_fingerprints.is_empty() {
            (&data.clone_groups, &matches.locations)
        } else {
            (&data.clone_fingerprints, &matches.raw)
        };
        for key in keys {
            if let Some(full) = lookup.get(key).cloned().flatten() {
                upgrade.upgraded.push(full);
            } else {
                upgrade.dropped.push(key.clone());
            }
        }
        Ok(upgrade)
    }
}

fn is_short_clone_key(key: &str) -> bool {
    key.strip_prefix("dup:")
        .and_then(|s| s.split_once(':'))
        .is_some_and(|(digest, _)| digest.len() == 8)
}

fn recover(lookup: &Lookup, key: &str) -> Result<String, String> {
    lookup.get(key).cloned().flatten().ok_or_else(|| {
        format!(
            "Cannot match clone key {key:?} to one group. Migrate on the original revision or review duplication.ignoredClones."
        )
    })
}

/// Generate a stable key for a clone group based on its instance locations.
fn clone_group_key(group: &crate::duplication::CloneGroup, root: &Path) -> String {
    let mut parts: Vec<String> = group
        .instances
        .iter()
        .map(|i| {
            format!(
                "{}:{}-{}",
                relative_path(&i.file, root),
                i.start_line,
                i.end_line
            )
        })
        .collect();
    parts.sort();
    parts.join("|")
}

/// Recreate the raw-fragment key written by baseline versions before normalized
/// clone identity. Kept only as a read fallback during migration.
fn legacy_clone_group_fingerprint_key(group: &crate::duplication::CloneGroup) -> String {
    let representative = group
        .instances
        .iter()
        .min_by(|a, b| (a.file.as_path(), a.start_line).cmp(&(b.file.as_path(), b.start_line)))
        .map_or("", |i| i.fragment.as_str());
    let hash = if representative.as_bytes().contains(&b'\r') {
        xxhash_rust::xxh3::xxh3_64(representative.replace('\r', "").as_bytes())
    } else {
        xxhash_rust::xxh3::xxh3_64(representative.as_bytes())
    };
    format!(
        "{}{:08x}:{}",
        crate::duplication::FINGERPRINT_PREFIX,
        hash as u32,
        group.instances.len()
    )
}
