//! Recover a full clone key only from a unique group in the original sources.

use std::path::Path;

use fallow_config::{FallowConfig, OutputFormat, ProductionAnalysis};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::Deserialize;

use super::relative_path;
use crate::duplication::{CloneFingerprintSet, DuplicationReport};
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

fn detect_clones(
    root: &Path,
    config: &FallowConfig,
    production: bool,
) -> Result<DuplicationReport, String> {
    let mut input = config.clone();
    input.production = config.production.for_run(production);
    let resolved = input.resolve(root.to_owned(), OutputFormat::Json, 0, true, true, None);
    let session = AnalysisSession::from_config_without_run(resolved).map_err(|e| e.to_string())?;
    let mut options = config.duplication.clone();
    options.ignored_clones.clear();
    Ok(session
        .find_duplication_with_defaults(&options, None)
        .report)
}

/// True when a full clone key in `keys` names a clone group that exists only
/// while the files of `patterns` are part of the analysis.
///
/// # Errors
///
/// Returns an error if clone detection fails.
pub fn clone_keys_need_files(
    root: &Path,
    keys: &[String],
    config: &FallowConfig,
    production: bool,
    patterns: &[&str],
) -> Result<bool, String> {
    if keys.is_empty() {
        return Ok(false);
    }
    let mut config = config.clone();
    config.duplication.tests.ignore = false;
    let all = matching_clone_keys(root, keys, &config, production)?;
    let ignore = &mut config.duplication.ignore;
    ignore.extend(patterns.iter().map(|&pattern| pattern.to_owned()));
    Ok(!all.is_empty() && !all.is_subset(&matching_clone_keys(root, keys, &config, production)?))
}

/// The full clone keys in `keys` that name a clone group of the current sources.
///
/// # Errors
///
/// Returns an error if clone detection fails.
pub fn matching_clone_keys(
    root: &Path,
    keys: &[String],
    config: &FallowConfig,
    production: bool,
) -> Result<FxHashSet<String>, String> {
    if keys.is_empty() {
        return Ok(FxHashSet::default());
    }
    let report = detect_clones(root, config, production)?;
    let fingerprints = CloneFingerprintSet::from_groups(&report.clone_groups);
    let groups = report.clone_groups.iter();
    Ok(groups
        .map(|group| fingerprints.ignored_clone_key_for_group(group))
        .filter(|key| keys.contains(key))
        .collect())
}

impl Matches {
    fn detect(root: &Path, config: &FallowConfig, production: bool) -> Result<Self, String> {
        let report = detect_clones(root, config, production)?;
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

    /// Pair each ignored-clone key with its full v4 key, in the scope of v3.
    /// A key that names no single clone group has no v4 key. A key with a
    /// legacy numeric suffix (`-2`) is one of them, because v3.59 also reports
    /// the clone of such a key.
    ///
    /// # Errors
    ///
    /// Returns an error if clone detection fails.
    pub fn ignored(
        &mut self,
        keys: &[String],
        config: &FallowConfig,
    ) -> Result<Vec<(String, Option<String>)>, String> {
        let production = config
            .production
            .for_analysis(ProductionAnalysis::Duplication);
        keys.iter()
            .map(|key| {
                let full = if is_short_clone_key(key) {
                    self.lookup(config, production)?
                        .normalized
                        .get(key)
                        .cloned()
                        .flatten()
                } else {
                    fallow_config::is_valid_ignored_clone_key(key).then(|| key.clone())
                };
                Ok((key.clone(), full))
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
                i.identity_end_line()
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
        .map_or("", |i| i.identity_fragment());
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
