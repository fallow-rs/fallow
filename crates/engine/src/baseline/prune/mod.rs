//! Prune a saved baseline to the entries that still match a current finding.
//!
//! Each function keeps exactly the entries that `--baseline` matches for the
//! same findings, in the old file order. A pruned file therefore hides the same
//! findings as before, and `--fail-on-stale-baseline` finds no stale entry in
//! it. Prune never adds an entry: a new finding stays outside the baseline, and
//! the normal gates report it.

use rustc_hash::FxHashMap;
use std::path::Path;

use fallow_output::BaselineMode;
use fallow_types::identity::IdentityPaths;

use super::{
    BASELINE_KEY_SCHEME, BaselineData, BaselineFileKind, BaselineKind, DuplicationBaselineData,
    HEALTH_FINDING_DIMENSIONS, HEALTH_FINDING_SEVERITIES, HealthBaselineCount, HealthBaselineData,
    HealthBaselineMode, HealthFindingCategory, HealthFindingCountMap, HealthMatch, canonical_keys,
    classify_baseline_value, clone_group_fingerprint_key, consume_baseline_key,
    health_finding_counts, match_health_baseline, severity_counts_for_dimension, severity_index,
    severity_tightenings,
};
use crate::duplicates::{CloneFingerprintSet, DuplicationReport};
use crate::saved_file::json_error_position;

/// One baseline entry that matched no current finding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrunedEntry {
    /// The baseline field that held the entry, for example `unused_exports`.
    /// A health count names the bucket field and the category, for example
    /// `finding_counts.complexity_high`.
    pub category: String,
    /// The entry key as the file stores it.
    pub key: String,
    /// The number of occurrences removed under this key.
    pub count: usize,
}

/// One health baseline slot whose severity bucket tightened to match a lower
/// current finding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TightenedEntry {
    /// The entry key as the file stores it.
    pub key: String,
    /// The saved severity category before tightening, for example `complexity_high`.
    pub from: String,
    /// The tightened severity category, for example `complexity_moderate`.
    pub to: String,
    /// The number of slots tightened from `from` to `to` under this key.
    pub count: usize,
}

/// The result of pruning one baseline file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaselinePrune {
    /// Entries in the file before the prune, counted as `--baseline` counts
    /// them for the stale-baseline check.
    pub entries_before: usize,
    /// Entries left after the prune.
    pub entries_after: usize,
    /// The removed entries, in file order.
    pub removed: Vec<PrunedEntry>,
    /// Health only: the slots tightened to a lower severity bucket, in file order.
    pub tightened: Vec<TightenedEntry>,
    /// The new file content. `None` when nothing was removed or tightened, so
    /// the caller leaves the file as it is.
    pub content: Option<String>,
}

/// Why a baseline file cannot be pruned. The file stays as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BaselinePruneRefusal {
    /// The file is not valid JSON or not a valid baseline of this kind.
    Parse(String),
    /// Another command saved the file, or nothing in it names this kind.
    NotThisKind {
        /// The command that saved the file, when the file names one.
        saved_by: Option<BaselineKind>,
    },
    /// The file uses a key form from an older version, which prune cannot
    /// match entry by entry.
    LegacyKeys,
    /// The file uses a key scheme that this version does not know.
    UnknownKeyScheme(String),
    /// The file was saved with another analysis identity, for example a
    /// type-aware run. The fields that differ are listed.
    IncompatibleIdentity(Vec<&'static str>),
    /// The duplication baseline holds clone keys that older versions shared
    /// between unrelated groups (issue #3290).
    SharedCloneKeys,
    /// The file has fields that this version does not know, probably from a
    /// newer version. A rewrite would drop them.
    UnknownFields(Vec<String>),
    /// A version 4 file records settings that differ from the settings of this
    /// run. The names of the settings that differ are listed.
    SettingsMismatch(Vec<String>),
    /// The file and the run differ in a mode that decides which findings exist.
    /// A prune would remove entries that are valid in the mode of the file.
    ScopeMismatch {
        /// The channels the file records and this run does not use.
        saved_only: BaselineMode,
        /// The channels this run uses and the file does not record. A file
        /// saved before the file recorded its scope reads the same as a file
        /// saved without the channel.
        run_only: BaselineMode,
    },
}

impl BaselinePruneRefusal {
    /// A stable token for machine output.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Parse(_) => "parse-error",
            Self::NotThisKind { .. } => "not-this-kind",
            Self::LegacyKeys => "legacy-keys",
            Self::UnknownKeyScheme(_) => "unknown-key-scheme",
            Self::IncompatibleIdentity(_) => "incompatible-identity",
            Self::SharedCloneKeys => "shared-clone-keys",
            Self::UnknownFields(_) => "unknown-fields",
            Self::ScopeMismatch { .. } => "scope-mismatch",
            Self::SettingsMismatch(_) => "settings-mismatch",
        }
    }

    /// A one-sentence reason for people.
    #[must_use]
    pub fn reason(&self) -> String {
        match self {
            Self::Parse(error) => format!("the file is not a valid baseline: {error}"),
            Self::NotThisKind {
                saved_by: Some(kind),
            } => format!("`fallow {}` saved this file", kind.as_str()),
            Self::NotThisKind { saved_by: None } => {
                "nothing in the file names this baseline kind".to_owned()
            }
            Self::LegacyKeys => {
                "the file uses an older key form that prune cannot match".to_owned()
            }
            Self::UnknownKeyScheme(scheme) => {
                format!("the file uses the key scheme `{scheme}`, which this version does not know")
            }
            Self::IncompatibleIdentity(fields) => format!(
                "the file was saved with another analysis mode ({}).{}",
                fields.join(", "),
                fallow_types::semantic::incompatible_identity_advice(fields),
            ),
            Self::SharedCloneKeys => {
                "the file has clone keys that older versions shared between unrelated groups"
                    .to_owned()
            }
            Self::UnknownFields(fields) => format!(
                "the file has fields that this version does not know ({}); a newer fallow version probably saved it",
                fields.join(", ")
            ),
            Self::SettingsMismatch(fields) => format!(
                "the file was saved with other settings ({}), so a prune would remove valid entries",
                fields.join(", ")
            ),
            Self::ScopeMismatch {
                saved_only,
                run_only,
            } => {
                let mut facts = Vec::new();
                if !saved_only.is_empty() {
                    facts.push(format!(
                        "the file was saved with {} and this run does not use it",
                        saved_only.flags_prose()
                    ));
                }
                if !run_only.is_empty() {
                    facts.push(format!(
                        "the file does not record {} and this run uses it",
                        run_only.unrecorded_prose()
                    ));
                }
                format!(
                    "{}, so a prune would remove valid entries. Pass `--only <kind>` to prune only matching baseline kinds",
                    facts.join(", and ")
                )
            }
        }
    }
}

/// Refuse a file with entries when the file and the run differ in a mode. A file
/// with no entries has nothing to lose.
fn check_saved_mode(
    content: &str,
    kind: BaselineKind,
    entries: usize,
    run: BaselineMode,
) -> Result<(), BaselinePruneRefusal> {
    if entries == 0 {
        return Ok(());
    }
    // A version 4 file records the mode in its settings.
    let content = super::v4_read::v3_view(content, kind);
    let saved = BaselineMode::from_saved_names(&super::saved_scope_reasons(&content));
    if saved == run {
        return Ok(());
    }
    Err(BaselinePruneRefusal::ScopeMismatch {
        saved_only: saved.minus(run),
        run_only: run.minus(saved),
    })
}

/// Refuse a version 4 file whose recorded settings differ from the settings of
/// this run. `mode` and `thresholds` are the values that the run would record.
/// A v3 file records no settings and passes.
///
/// # Errors
///
/// Returns [`BaselinePruneRefusal::SettingsMismatch`] with the names of the
/// settings that differ.
pub fn check_v4_settings(
    content: &str,
    kind: BaselineKind,
    mode: &str,
    thresholds: &serde_json::Value,
) -> Result<(), BaselinePruneRefusal> {
    let Some(section) = super::v4_read::raw_section(content, kind) else {
        return Ok(());
    };
    let saved = &section["settings"];
    let mut differ = Vec::new();
    if saved["mode"] != mode {
        differ.push("mode".to_owned());
    }
    let empty = serde_json::Map::new();
    let saved_thresholds = saved["thresholds"].as_object().unwrap_or(&empty);
    let run_thresholds = thresholds.as_object().unwrap_or(&empty);
    let mut names: Vec<&String> = saved_thresholds
        .keys()
        .chain(run_thresholds.keys())
        .collect();
    names.sort();
    names.dedup();
    for name in names {
        if saved_thresholds.get(name) != run_thresholds.get(name) {
            differ.push(name.clone());
        }
    }
    if differ.is_empty() {
        Ok(())
    } else {
        Err(BaselinePruneRefusal::SettingsMismatch(differ))
    }
}

/// Parse the file as the v3 file of `kind`. A version 4 file from
/// `fallow migrate v4` gives the v3 view of its section.
fn parse_own_kind(
    content: &str,
    kind: BaselineKind,
) -> Result<serde_json::Value, BaselinePruneRefusal> {
    let content = super::v4_read::v3_view(content, kind);
    let parsed = serde_json::from_str::<serde_json::Value>(&content)
        .map_err(|error| BaselinePruneRefusal::Parse(json_error_position(&error)))?;
    match classify_baseline_value(&parsed, kind) {
        BaselineFileKind::Own | BaselineFileKind::NotAnObject => Ok(parsed),
        other @ (BaselineFileKind::Foreign(_) | BaselineFileKind::Unrecognised) => {
            Err(BaselinePruneRefusal::NotThisKind {
                saved_by: other.saved_by(),
            })
        }
    }
}

/// Parse the file and refuse it when a rewrite would drop a field with data.
///
/// The structs skip empty fields on save, so a field that is absent from the
/// round trip is unknown only when the file holds data in it.
fn parse_value<T: serde::de::DeserializeOwned + serde::Serialize>(
    value: &serde_json::Value,
) -> Result<T, BaselinePruneRefusal> {
    let parsed = T::deserialize(value)
        .map_err(|error| BaselinePruneRefusal::Parse(json_error_position(&error)))?;
    let round_trip = serde_json::to_value(&parsed)
        .map_err(|error| BaselinePruneRefusal::Parse(error.to_string()))?;
    if let (Some(original), Some(known)) = (value.as_object(), round_trip.as_object()) {
        let unknown: Vec<String> = original
            .iter()
            .filter(|(key, field)| {
                key.as_str() != "kind" && !known.contains_key(key.as_str()) && !is_empty_json(field)
            })
            .map(|(key, _)| key.clone())
            .collect();
        if !unknown.is_empty() {
            return Err(BaselinePruneRefusal::UnknownFields(unknown));
        }
    }
    Ok(parsed)
}

fn is_empty_json(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Null => true,
        serde_json::Value::Array(items) => items.is_empty(),
        serde_json::Value::Object(fields) => fields.is_empty(),
        serde_json::Value::String(text) => text.is_empty(),
        serde_json::Value::Bool(_) | serde_json::Value::Number(_) => false,
    }
}

/// Serialize the pruned baseline. A version 4 `original` keeps its format.
fn serialize<T: serde::Serialize>(
    baseline: &T,
    original: &str,
    kind: BaselineKind,
    trailing_newline: bool,
) -> Result<String, BaselinePruneRefusal> {
    let mut json = serde_json::to_string_pretty(baseline)
        .map_err(|error| BaselinePruneRefusal::Parse(error.to_string()))?;
    if let Some(container) = super::v4_read::into_container(original, kind, &json)
        .map_err(BaselinePruneRefusal::Parse)?
    {
        return Ok(container);
    }
    if trailing_newline {
        json.push('\n');
    }
    Ok(json)
}

/// Keep the saved keys that a current key matches, one saved occurrence for
/// each current occurrence, and record the rest.
fn retain_matched(
    saved: &mut Vec<String>,
    current: &[String],
    category: &str,
    removed: &mut Vec<PrunedEntry>,
) {
    let mut remaining: FxHashMap<&str, usize> = FxHashMap::default();
    for key in current {
        *remaining.entry(key.as_str()).or_default() += 1;
    }
    saved.retain(|key| {
        if consume_baseline_key(&mut remaining, key) {
            return true;
        }
        removed.push(PrunedEntry {
            category: category.to_owned(),
            key: key.clone(),
            count: 1,
        });
        false
    });
}

/// Prune a dead-code baseline (the format `fallow dead-code --save-baseline`
/// writes) against the results of a whole-project run.
///
/// # Errors
///
/// Returns [`BaselinePruneRefusal`] when the file is not a canonical dead-code
/// baseline of the same analysis identity, or when `mode` differs from the mode
/// the file records.
pub fn prune_dead_code_baseline(
    content: &str,
    results: &crate::results::AnalysisResults,
    root: &Path,
    identity: &fallow_types::semantic::SemanticAnalysisIdentity,
    mode: BaselineMode,
) -> Result<BaselinePrune, BaselinePruneRefusal> {
    let mut baseline: BaselineData =
        parse_value(&parse_own_kind(content, BaselineKind::DeadCode)?)?;
    match baseline.identity.as_deref() {
        None => return Err(BaselinePruneRefusal::LegacyKeys),
        Some(scheme) if scheme != BASELINE_KEY_SCHEME => {
            return Err(BaselinePruneRefusal::UnknownKeyScheme(scheme.to_owned()));
        }
        Some(_) => {}
    }
    let saved_identity = baseline.analysis_identity();
    let mut incompatible = saved_identity.incompatible_option_fields(identity);
    // A run that is less complete than the saved run can miss findings, for
    // example a stale suppression of a type-aware kind. A prune would then
    // remove entries that are still valid (#6344).
    if identity
        .completeness
        .is_less_complete_than(saved_identity.completeness)
    {
        incompatible.push("completeness");
    }
    if !incompatible.is_empty() {
        return Err(BaselinePruneRefusal::IncompatibleIdentity(incompatible));
    }

    let entries_before = baseline.total_entries();
    check_saved_mode(content, BaselineKind::DeadCode, entries_before, mode)?;
    let paths = IdentityPaths::new(root);
    // A finding that the cascade filter hid still exists, so its entry stays.
    let hidden = results.cascade.hidden.to_results();
    let mut removed = Vec::new();
    macro_rules! prune {
        ($($field:ident),* $(,)?) => {
            $({
                let mut current = canonical_keys(&results.$field, &paths);
                current.extend(canonical_keys(&hidden.$field, &paths));
                retain_matched(
                    &mut baseline.$field,
                    &current,
                    stringify!($field),
                    &mut removed,
                );
            })*
        };
    }
    with_baseline_fields!(prune);

    let content = if removed.is_empty() {
        None
    } else {
        baseline.kind = Some(BaselineKind::DeadCode);
        Some(serialize(&baseline, content, BaselineKind::DeadCode, true)?)
    };
    Ok(BaselinePrune {
        entries_before,
        entries_after: baseline.total_entries(),
        removed,
        tightened: Vec::new(),
        content,
    })
}

/// Prune a duplication baseline against the report of a whole-project run.
///
/// The three key arrays of the format hold one row for each clone group. A row
/// stays when its normalized key matches a current group, and the older arrays
/// lose the same rows so they stay aligned.
///
/// # Errors
///
/// Returns [`BaselinePruneRefusal`] when the file is not a duplication baseline
/// with normalized keys, when it holds the shared clone keys of issue #3290, or
/// when `production` differs from the mode the file records.
pub fn prune_dupes_baseline(
    content: &str,
    report: &DuplicationReport,
    production: bool,
) -> Result<BaselinePrune, BaselinePruneRefusal> {
    let mut baseline: DuplicationBaselineData =
        parse_value(&parse_own_kind(content, BaselineKind::Dupes)?)?;
    // A version 4 file holds the full 16 hex digit keys. Prune compares the
    // full keys, because two groups can share the low 32 bits.
    let full_keys = super::v4_read::raw_section(content, BaselineKind::Dupes).map(|section| {
        section["normalized_clone_fingerprints"]
            .as_array()
            .map(|keys| {
                keys.iter()
                    .filter_map(|key| key.as_str().map(str::to_owned))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    });
    if let Some(keys) = &full_keys {
        baseline.normalized_clone_fingerprints.clone_from(keys);
    }
    if baseline.has_unparsed_collision_keys() {
        return Err(BaselinePruneRefusal::SharedCloneKeys);
    }
    let entries_before = baseline.entry_count();
    if baseline.normalized_clone_fingerprints.is_empty() {
        if entries_before == 0 {
            return Ok(BaselinePrune {
                entries_before,
                entries_after: 0,
                removed: Vec::new(),
                tightened: Vec::new(),
                content: None,
            });
        }
        return Err(BaselinePruneRefusal::LegacyKeys);
    }
    check_saved_mode(
        content,
        BaselineKind::Dupes,
        entries_before,
        BaselineMode {
            production,
            include_entry_exports: false,
        },
    )?;

    let fingerprints = CloneFingerprintSet::from_groups(&report.clone_groups);
    let current: Vec<String> = report
        .clone_groups
        .iter()
        .map(|group| {
            let key = clone_group_fingerprint_key(group, &fingerprints);
            if full_keys.is_none() {
                return key;
            }
            CloneFingerprintSet::full_ignored_clone_key(group, &key).unwrap_or(key)
        })
        .collect();
    let mut remaining: FxHashMap<&str, usize> = FxHashMap::default();
    for key in &current {
        *remaining.entry(key.as_str()).or_default() += 1;
    }
    let keep: Vec<bool> = baseline
        .normalized_clone_fingerprints
        .iter()
        .map(|key| consume_baseline_key(&mut remaining, key))
        .collect();
    let removed: Vec<PrunedEntry> = baseline
        .normalized_clone_fingerprints
        .iter()
        .zip(&keep)
        .filter(|(_, kept)| !**kept)
        .map(|(key, _)| PrunedEntry {
            category: "normalized_clone_fingerprints".to_owned(),
            key: key.clone(),
            count: 1,
        })
        .collect();
    if removed.is_empty() {
        return Ok(BaselinePrune {
            entries_before,
            entries_after: entries_before,
            removed,
            tightened: Vec::new(),
            content: None,
        });
    }

    let rows = keep.len();
    retain_rows(&mut baseline.normalized_clone_fingerprints, &keep);
    // A hand-edited file can break the row alignment. Older binaries read the
    // older arrays only, so leave a misaligned array as it is.
    if baseline.clone_groups.len() == rows {
        retain_rows(&mut baseline.clone_groups, &keep);
    }
    if baseline.clone_fingerprints.len() == rows {
        retain_rows(&mut baseline.clone_fingerprints, &keep);
    }
    baseline.kind = Some(BaselineKind::Dupes);
    Ok(BaselinePrune {
        entries_before,
        entries_after: baseline.entry_count(),
        removed,
        tightened: Vec::new(),
        content: Some(serialize(&baseline, content, BaselineKind::Dupes, false)?),
    })
}

fn retain_rows(rows: &mut Vec<String>, keep: &[bool]) {
    let mut index = 0;
    rows.retain(|_| {
        let kept = keep[index];
        index += 1;
        kept
    });
}

/// Prune a health baseline against the findings of a whole-project run.
///
/// `finding_counts` and `identity_finding_counts` lose the slots that matched
/// no current finding. Identity buckets follow a moved file as `--baseline`
/// does and keep their saved key. A placeholder bucket keeps a slot that
/// covers a named function of its file. An emptied identity bucket stays as an
/// empty map when the run reports its key, so the move matching does not
/// change. The runtime-coverage keys and the refactoring target keys stay as
/// they are, because this run does not compute them.
///
/// # Errors
///
/// Returns [`BaselinePruneRefusal`] when the file is not a health baseline with
/// count buckets.
pub fn prune_health_baseline(
    content: &str,
    findings: &[fallow_output::ComplexityViolation],
    root: &Path,
    production: bool,
) -> Result<BaselinePrune, BaselinePruneRefusal> {
    let mut baseline: HealthBaselineData =
        parse_value(&parse_own_kind(content, BaselineKind::Health)?)?;
    // A version 4 file holds only the counts per function. The v3 view adds
    // the counts per file for a v3 run, but they cannot follow a moved file,
    // so prune leaves them out.
    if super::v4_read::is_container(content) {
        baseline.finding_counts.clear();
    }
    if baseline.finding_counts.is_empty() && !baseline.findings.is_empty() {
        return Err(BaselinePruneRefusal::LegacyKeys);
    }
    let entries_before = baseline.prunable_slot_count();
    check_saved_mode(
        content,
        BaselineKind::Health,
        entries_before,
        BaselineMode {
            production,
            include_entry_exports: false,
        },
    )?;

    let mut removed = Vec::new();
    let mut tightened = Vec::new();
    let counting = baseline.file_length_counting();
    let current_counts = health_finding_counts(findings, root, HealthBaselineMode::Count, counting);
    let matched = match_health_baseline(
        &baseline.finding_counts,
        &current_counts,
        HealthBaselineMode::Count,
        root,
    );
    prune_count_buckets(
        &mut baseline.finding_counts,
        &matched,
        "finding_counts",
        &mut removed,
        &mut tightened,
    );
    baseline
        .finding_counts
        .retain(|_, counts| !counts.is_empty());
    if !baseline.identity_finding_counts.is_empty() {
        let current_identity =
            health_finding_counts(findings, root, HealthBaselineMode::Identity, counting);
        let matched = match_health_baseline(
            &baseline.identity_finding_counts,
            &current_identity,
            HealthBaselineMode::Identity,
            root,
        );
        prune_count_buckets(
            &mut baseline.identity_finding_counts,
            &matched,
            "identity_finding_counts",
            &mut removed,
            &mut tightened,
        );
        // A saved identity key that the run also reports is never a move
        // candidate. Dropping its emptied bucket would make it one, and a
        // second candidate with the same function name stops another bucket
        // from following its move. So the key stays, with no slots.
        baseline
            .identity_finding_counts
            .retain(|key, counts| !counts.is_empty() || current_identity.contains_key(key));
    }

    let content = if removed.is_empty() && tightened.is_empty() {
        None
    } else {
        baseline.kind = Some(BaselineKind::Health);
        Some(serialize(&baseline, content, BaselineKind::Health, false)?)
    };
    Ok(BaselinePrune {
        entries_before,
        entries_after: baseline.prunable_slot_count(),
        removed,
        tightened,
        content,
    })
}

struct PruneLedger<'a> {
    field: &'a str,
    removed: &'a mut Vec<PrunedEntry>,
    tightened: &'a mut Vec<TightenedEntry>,
}

/// Reduce each saved bucket to the tightened slots that the `--baseline` match
/// uses, recording unmatched slots in `removed` and downgraded severities in
/// `tightened`.
fn prune_count_buckets(
    saved: &mut HealthFindingCountMap,
    matched: &HealthMatch,
    field: &str,
    removed: &mut Vec<PrunedEntry>,
    tightened: &mut Vec<TightenedEntry>,
) {
    let mut ledger = PruneLedger {
        field,
        removed,
        tightened,
    };
    for (bucket, saved_counts) in saved.iter_mut() {
        for dimension in HEALTH_FINDING_DIMENSIONS {
            prune_bucket_dimension(bucket, saved_counts, dimension, matched, &mut ledger);
        }
    }
}

fn prune_bucket_dimension(
    bucket: &str,
    saved_counts: &mut std::collections::BTreeMap<String, HealthBaselineCount>,
    dimension: super::HealthFindingDimension,
    matched: &HealthMatch,
    ledger: &mut PruneLedger<'_>,
) {
    let baseline = severity_counts_for_dimension(Some(saved_counts), dimension);
    let used = matched.used_for_dimension(bucket, dimension);
    let covered = matched.covered_for_dimension(bucket, dimension);
    for severity in HEALTH_FINDING_SEVERITIES {
        let index = severity_index(severity);
        if used[index] == baseline[index] {
            continue;
        }
        let category = HealthFindingCategory {
            dimension,
            severity,
        }
        .key();
        ledger.removed.push(PrunedEntry {
            category: format!("{}.{category}", ledger.field),
            key: bucket.to_owned(),
            count: baseline[index] - used[index],
        });
    }
    for (from_idx, to_idx, count) in severity_tightenings(used, covered) {
        if count == 0 {
            continue;
        }
        let from = HealthFindingCategory {
            dimension,
            severity: HEALTH_FINDING_SEVERITIES[from_idx],
        }
        .key();
        let to = HealthFindingCategory {
            dimension,
            severity: HEALTH_FINDING_SEVERITIES[to_idx],
        }
        .key();
        ledger.tightened.push(TightenedEntry {
            key: bucket.to_owned(),
            from: from.to_owned(),
            to: to.to_owned(),
            count,
        });
    }
    if covered != baseline {
        rewrite_dimension_counts(saved_counts, dimension, covered);
    }
}

fn rewrite_dimension_counts(
    saved_counts: &mut std::collections::BTreeMap<String, HealthBaselineCount>,
    dimension: super::HealthFindingDimension,
    covered: [usize; 3],
) {
    for severity in HEALTH_FINDING_SEVERITIES {
        let index = severity_index(severity);
        let category = HealthFindingCategory {
            dimension,
            severity,
        }
        .key();
        if covered[index] == 0 {
            saved_counts.remove(category);
        } else {
            saved_counts.insert(
                category.to_owned(),
                HealthBaselineCount {
                    count: covered[index],
                },
            );
        }
    }
}

#[cfg(test)]
mod tests;
