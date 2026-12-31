//! The shrink-only rule for a committed baseline.
//!
//! A baseline records debt that a repository still must pay. A change that adds
//! a finding can also re-save the baseline, and then the new finding is
//! suppressed and no stale entry exists. This module compares the baseline file
//! with the same file at a base ref and names each key that the base file does
//! not have. The comparison reads two file versions only. It needs no analysis
//! run, so it gives the same answer on a whole-project run and on a narrowed run.
//!
//! A key is compared as the file writes it. A renamed file gives a new key, so
//! the rule counts it as growth. The rule is strict on purpose: a reviewer
//! approves each new key, or the change removes it. A dead-code baseline with
//! an `identity` stores line-free keys once for each occurrence, so a moved
//! line is not growth and one more occurrence of a key is.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Map, Value};

use crate::baseline::{
    BaselineData, BaselineKind, GROWTH_HEALTH_DIMENSIONS, GROWTH_HEALTH_SEVERITIES,
    GrowthHealthCategory, GrowthHealthDimension, match_severity_slots,
};

mod v3_base;

pub use v3_base::{compare_v3_duplication, compare_v3_health, v3_base_error};

/// The keys that a baseline has and its version at the base ref does not have.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BaselineGrowth {
    /// One item per category that grew, sorted by category name.
    pub categories: Vec<GrownCategory>,
}

/// The new keys of one baseline category.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrownCategory {
    /// The category as the baseline file names it, for example `unused_files`.
    pub category: String,
    /// The new keys, sorted.
    pub keys: Vec<GrownKey>,
}

/// One new key of a baseline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrownKey {
    /// The key as a message shows it. A health key has its counts at the base
    /// and now, so the text depends on the base.
    text: String,
    /// The entry that grew, equal for every base: the key, or for health the
    /// path with the metric.
    bucket: String,
    /// How many findings the base does not cover.
    overflow: u64,
}

impl GrownKey {
    /// One more occurrence of `key`.
    fn occurrence(key: &str) -> Self {
        let text = display_key(key);
        Self {
            bucket: text.clone(),
            text,
            overflow: 1,
        }
    }
}

impl std::fmt::Display for GrownKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

impl BaselineGrowth {
    fn from_map(grown: BTreeMap<String, Vec<GrownKey>>) -> Self {
        Self {
            categories: grown
                .into_iter()
                .filter(|(_, keys)| !keys.is_empty())
                .map(|(category, keys)| GrownCategory { category, keys })
                .collect(),
        }
    }

    /// Keep only the growth that `other` has too. `other` compares the same
    /// baseline with another base, so each entry keeps the smaller growth.
    pub fn retain_common(&mut self, other: Self) {
        let mut other: BTreeMap<String, Vec<GrownKey>> = other
            .categories
            .into_iter()
            .map(|grown| (grown.category, grown.keys))
            .collect();
        for grown in &mut self.categories {
            let theirs = by_bucket(other.remove(&grown.category).unwrap_or_default());
            grown.keys = by_bucket(std::mem::take(&mut grown.keys))
                .into_iter()
                .filter_map(|(bucket, ours)| {
                    let theirs = theirs.get(&bucket)?;
                    Some(if total_overflow(theirs) < total_overflow(&ours) {
                        theirs.clone()
                    } else {
                        ours
                    })
                })
                .flatten()
                .collect();
        }
        self.categories.retain(|grown| !grown.keys.is_empty());
    }

    /// The number of new keys in all categories.
    #[must_use]
    pub fn added_entries(&self) -> usize {
        self.categories.iter().map(|grown| grown.keys.len()).sum()
    }

    /// True when the baseline has no key that the base does not have.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.categories.is_empty()
    }
}

fn by_bucket(keys: Vec<GrownKey>) -> BTreeMap<String, Vec<GrownKey>> {
    let mut buckets: BTreeMap<String, Vec<GrownKey>> = BTreeMap::new();
    for key in keys {
        buckets.entry(key.bucket.clone()).or_default().push(key);
    }
    buckets
}

fn total_overflow(keys: &[GrownKey]) -> u64 {
    keys.iter()
        .fold(0, |total, key| total.saturating_add(key.overflow))
}

/// Compare a baseline (`head`) with its version at the base ref (`base`).
///
/// Both files must have a comparable section for the selected analysis.
pub fn compare_files(kind: BaselineKind, base: &str, head: &str) -> Result<BaselineGrowth, String> {
    use crate::baseline::BaselineFile;
    let base = BaselineFile::parse(base)?;
    let head = BaselineFile::parse(head)?;
    if kind == BaselineKind::DeadCode
        && let (Some(left), Some(right)) = (&base.dead_code, &head.dead_code)
    {
        let fields = left
            .analysis_identity()
            .incompatible_option_fields(right.analysis_identity());
        if !fields.is_empty() {
            return Err(format!(
                "incompatible analysis identities at the base and head ({})",
                fields.join(", ")
            ));
        }
    }
    let mut base = base.section(kind)?;
    let mut head = head.section(kind)?;
    if kind == BaselineKind::Health {
        // Type-aware analysis changes no complexity finding.
        for section in [&mut base, &mut head] {
            section["settings"]["type_aware"] = false.into();
        }
    }
    if base["settings"] != head["settings"] {
        return Err(format!(
            "incompatible baseline settings at the base and head. Compare files with the same options. {}",
            fallow_types::MIGRATE_V4_HINT
        ));
    }
    Ok(baseline_growth(kind, &base, &head))
}

pub(crate) fn baseline_growth(kind: BaselineKind, base: &Value, head: &Value) -> BaselineGrowth {
    let (base, head) = (object(base), object(head));
    let mut grown: BTreeMap<String, Vec<GrownKey>> = BTreeMap::new();
    match kind {
        BaselineKind::DeadCode => {
            for &category in BaselineData::FINDING_FIELDS {
                add_new_occurrences(&mut grown, category, base, head);
            }
        }
        BaselineKind::Duplication => {
            add_new_occurrences(&mut grown, "normalized_clone_fingerprints", base, head);
        }
        BaselineKind::Health => {
            for category in [
                "runtime_coverage_findings",
                "runtime_coverage_source_hashes",
                "target_keys",
            ] {
                add_new_occurrences(&mut grown, category, base, head);
            }
            add_grown_counts(&mut grown, "identity_finding_counts", base, head);
        }
    }
    BaselineGrowth::from_map(grown)
}

/// The fields of a JSON object, or no fields for another value.
fn object(value: &Value) -> &Map<String, Value> {
    static EMPTY: std::sync::LazyLock<Map<String, Value>> = std::sync::LazyLock::new(Map::new);
    value.as_object().unwrap_or(&EMPTY)
}

/// The string members of the array `category`, with the number of times each
/// occurs.
fn key_counts<'a>(object: &'a Map<String, Value>, category: &str) -> BTreeMap<&'a str, usize> {
    let mut counts = BTreeMap::new();
    for key in object
        .get(category)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        *counts.entry(key).or_insert(0) += 1;
    }
    counts
}

/// One entry for each occurrence of a key beyond its count at the base.
fn add_new_occurrences(
    grown: &mut BTreeMap<String, Vec<GrownKey>>,
    category: &str,
    base: &Map<String, Value>,
    head: &Map<String, Value>,
) {
    let known: BTreeMap<String, usize> = key_counts(base, category)
        .into_iter()
        .map(|(key, count)| (key.to_owned(), count))
        .collect();
    push_new_occurrences(grown, category, &known, head);
}

/// Push one entry for each occurrence of a head key beyond its `known` count.
fn push_new_occurrences(
    grown: &mut BTreeMap<String, Vec<GrownKey>>,
    category: &str,
    known: &BTreeMap<String, usize>,
    head: &Map<String, Value>,
) {
    let mut added = Vec::new();
    for (key, now) in key_counts(head, category) {
        let before = known.get(key).copied().unwrap_or(0);
        added.extend(std::iter::repeat_n(
            GrownKey::occurrence(key),
            now.saturating_sub(before),
        ));
    }
    if !added.is_empty() {
        grown.entry(category.to_owned()).or_default().extend(added);
    }
}

fn add_grown_counts(
    grown: &mut BTreeMap<String, Vec<GrownKey>>,
    category: &str,
    base: &Map<String, Value>,
    head: &Map<String, Value>,
) {
    let Some(head_buckets) = head.get(category).and_then(Value::as_object) else {
        return;
    };
    let base_buckets = base.get(category).and_then(Value::as_object);
    let mut added = Vec::new();
    for (path, finding_counts) in head_buckets {
        let Some(finding_counts) = finding_counts.as_object() else {
            continue;
        };
        let base_counts = base_buckets
            .and_then(|buckets| buckets.get(path))
            .and_then(Value::as_object);
        add_grown_known_dimensions(&mut added, path, base_counts, finding_counts);
        for (finding, count) in finding_counts {
            if is_known_health_category(finding) {
                continue;
            }
            let now = bucket_count(Some(count));
            let before = bucket_count(base_counts.and_then(|counts| counts.get(finding)));
            if now > before {
                push_grown_bucket(&mut added, (path, finding), finding, before, now);
            }
        }
    }
    if !added.is_empty() {
        grown.entry(category.to_owned()).or_default().extend(added);
    }
}

fn add_grown_known_dimensions(
    added: &mut Vec<GrownKey>,
    path: &str,
    base_counts: Option<&Map<String, Value>>,
    head_counts: &Map<String, Value>,
) {
    for dimension in GROWTH_HEALTH_DIMENSIONS {
        let head_slots = json_severity_slots(Some(head_counts), dimension);
        let base_slots = json_severity_slots(base_counts, dimension);
        let matched = match_severity_slots(head_slots, base_slots);
        if matched.overflow.into_iter().any(std::convert::identity) {
            push_dimension_overflow(added, path, dimension, head_slots, base_slots);
        }
    }
}

/// Attribute uncovered head slots highest-severity first so each reported key
/// names the severity that actually grew, with its exact available allowance
/// below `now`.
fn push_dimension_overflow(
    added: &mut Vec<GrownKey>,
    path: &str,
    dimension: GrowthHealthDimension,
    head_slots: [usize; 3],
    mut available: [usize; 3],
) {
    // A finding can move between severities, so one bucket has all of them.
    let metric = GrowthHealthCategory {
        dimension,
        severity: GROWTH_HEALTH_SEVERITIES[0],
    }
    .key();
    for severity_idx in (0..3).rev() {
        let now = head_slots[severity_idx];
        if now == 0 {
            continue;
        }
        let compatible = available[severity_idx..]
            .iter()
            .copied()
            .fold(0usize, usize::saturating_add);
        let covered = now.min(compatible);
        consume_slots(&mut available[severity_idx..], covered);
        if now > covered {
            let finding = GrowthHealthCategory {
                dimension,
                severity: GROWTH_HEALTH_SEVERITIES[severity_idx],
            }
            .key();
            push_grown_bucket(added, (path, metric), finding, covered as u64, now as u64);
        }
    }
}

fn consume_slots(slots: &mut [usize], mut take: usize) {
    for slot in slots {
        if take == 0 {
            break;
        }
        let used = take.min(*slot);
        *slot -= used;
        take -= used;
    }
}

fn push_grown_bucket(
    added: &mut Vec<GrownKey>,
    (path, metric): (&str, &str),
    finding: &str,
    before: u64,
    now: u64,
) {
    let key = display_key(path);
    added.push(GrownKey {
        text: if before == 0 {
            format!("{key} {finding} (count {now})")
        } else {
            format!("{key} {finding} (count {before} -> {now})")
        },
        bucket: format!("{key} {metric}"),
        overflow: now - before,
    });
}

fn json_severity_slots(
    counts: Option<&Map<String, Value>>,
    dimension: GrowthHealthDimension,
) -> [usize; 3] {
    let mut slots = [0; 3];
    for (idx, severity) in GROWTH_HEALTH_SEVERITIES.into_iter().enumerate() {
        let key = GrowthHealthCategory {
            dimension,
            severity,
        }
        .key();
        let count = bucket_count(counts.and_then(|map| map.get(key)));
        slots[idx] = usize::try_from(count).unwrap_or(usize::MAX);
    }
    slots
}

fn is_known_health_category(key: &str) -> bool {
    GROWTH_HEALTH_DIMENSIONS.into_iter().any(|dimension| {
        GROWTH_HEALTH_SEVERITIES.into_iter().any(|severity| {
            GrowthHealthCategory {
                dimension,
                severity,
            }
            .key()
                == key
        })
    })
}

fn bucket_count(bucket: Option<&Value>) -> u64 {
    bucket
        .and_then(|bucket| bucket.get("count"))
        .and_then(Value::as_u64)
        .unwrap_or(0)
}

/// Some formats join key parts with a NUL byte. Show it as `:`, so the
/// message stays on one line and prints in every terminal.
fn display_key(key: &str) -> String {
    key.replace('\0', ":")
}

/// Why the baseline at the base ref could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BaseBaselineError {
    /// `git` could not be started.
    GitMissing(String),
    /// The baseline is not in a git work tree.
    NotARepository,
    /// Git cannot resolve the ref to a commit, typically because a shallow
    /// clone did not fetch it.
    RefUnavailable,
    /// Git failed for another reason.
    GitFailed(String),
}

/// Read the version of the file at `path` that the commit `git_ref` has.
///
/// `Ok(None)` when the commit has no file at that path, which is a baseline
/// that the change adds. The path is resolved relative to the directory of the
/// file, so a baseline in a nested directory or under `--root` reads correctly.
pub fn read_baseline_at_ref(
    path: &Path,
    git_ref: &str,
) -> Result<Option<String>, BaseBaselineError> {
    let dir = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return Err(BaseBaselineError::GitFailed(format!(
            "the baseline path {} has no file name",
            path.display()
        )));
    };
    let inside = run_git(dir, &["rev-parse", "--is-inside-work-tree"])?;
    if !inside.status.success() {
        return Err(BaseBaselineError::NotARepository);
    }
    let resolved = run_git(
        dir,
        &["rev-parse", "--verify", "--quiet", &peel_to_commit(git_ref)],
    )?;
    if !resolved.status.success() {
        return Err(BaseBaselineError::RefUnavailable);
    }
    let object = format!("{git_ref}:./{name}");
    // Use `rev-parse --verify` rather than `cat-file -e` so a missing blob in
    // a blobless partial clone is recognized as existing and prefetched.
    let resolved_blob = run_git(dir, &["rev-parse", "--verify", "--quiet", &object])?;
    if !resolved_blob.status.success() {
        return Ok(None);
    }
    let oid = String::from_utf8_lossy(&resolved_blob.stdout)
        .trim()
        .to_owned();
    let mut shown = run_git(dir, &["show", "--no-ext-diff", "--no-textconv", &object])?;
    if !shown.status.success()
        && !oid.is_empty()
        && crate::churn::prefetch::repo_has_promisor_pack(dir)
        && crate::churn::prefetch::prefetch_missing_blobs(dir, &[oid])
    {
        shown = run_git(dir, &["show", "--no-ext-diff", "--no-textconv", &object])?;
    }
    if !shown.status.success() {
        return Err(BaseBaselineError::GitFailed(
            String::from_utf8_lossy(&shown.stderr).trim().to_owned(),
        ));
    }
    Ok(Some(String::from_utf8_lossy(&shown.stdout).into_owned()))
}

/// True when `git_ref` names the commit that `HEAD` names in the repository
/// at `dir`. A base that resolves to `HEAD` compares a committed baseline with
/// itself, so only an uncommitted change can grow it.
#[must_use]
pub fn ref_is_head(dir: &Path, git_ref: &str) -> bool {
    let resolve = |rev: &str| {
        run_git(
            dir,
            &["rev-parse", "--verify", "--quiet", &peel_to_commit(rev)],
        )
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    };
    match (resolve(git_ref), resolve("HEAD")) {
        (Some(base), Some(head)) => base == head,
        _ => false,
    }
}

/// `rev^{commit}`: git resolves it only when `rev` names a commit.
fn peel_to_commit(rev: &str) -> String {
    format!("{rev}^{{commit}}")
}

fn run_git(dir: &Path, args: &[&str]) -> Result<std::process::Output, BaseBaselineError> {
    crate::git_env::git_command(dir)
        .args(args)
        .current_dir(dir)
        .output()
        .map_err(|error| BaseBaselineError::GitMissing(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn keys(growth: &BaselineGrowth) -> Vec<(String, Vec<String>)> {
        growth
            .categories
            .iter()
            .map(|grown| {
                (
                    grown.category.clone(),
                    grown.keys.iter().map(ToString::to_string).collect(),
                )
            })
            .collect()
    }

    #[test]
    fn dead_code_growth_is_each_new_key_per_category() {
        let base = json!({
            "kind": "dead-code",
            "unused_files": ["src/a.ts"],
            "boundary_violations": ["src/ui/a.ts->src/core/x.ts"],
        });
        let head = json!({
            "kind": "dead-code",
            "scope_reasons": ["workspace"],
            "unused_files": ["src/a.ts", "src/b.ts"],
            "boundary_violations": [
                "src/ui/a.ts->src/core/x.ts",
                "src/ui/c.ts->src/core/z.ts"
            ],
            "unused_exports": ["src/c.ts:x"],
        });
        let growth = baseline_growth(BaselineKind::DeadCode, &base, &head);
        assert_eq!(
            keys(&growth),
            vec![
                (
                    "boundary_violations".to_owned(),
                    vec!["src/ui/c.ts->src/core/z.ts".to_owned()]
                ),
                ("unused_exports".to_owned(), vec!["src/c.ts:x".to_owned()]),
                ("unused_files".to_owned(), vec!["src/b.ts".to_owned()]),
            ]
        );
        assert_eq!(growth.added_entries(), 3);
    }

    #[test]
    fn dead_code_growth_with_canonical_keys_counts_occurrences() {
        let base = json!({
            "identity": "dc1",
            "unused_class_members": ["unused-class-member:src/a.ts:A:value"],
        });
        let head = json!({
            "identity": "dc1",
            "unused_class_members": [
                "unused-class-member:src/a.ts:A:value",
                "unused-class-member:src/a.ts:A:value"
            ],
        });

        let growth = baseline_growth(BaselineKind::DeadCode, &base, &head);

        assert_eq!(
            keys(&growth),
            vec![(
                "unused_class_members".to_owned(),
                vec!["unused-class-member:src/a.ts:A:value".to_owned()]
            )]
        );
        assert!(baseline_growth(BaselineKind::DeadCode, &head, &base).is_empty());
    }

    #[test]
    fn a_removed_or_kept_key_is_not_growth() {
        let base = json!({ "unused_files": ["src/a.ts", "src/b.ts"] });
        let head = json!({ "unused_files": ["src/b.ts"] });
        assert!(baseline_growth(BaselineKind::DeadCode, &base, &head).is_empty());
    }

    #[test]
    fn duplication_growth_counts_one_key_per_clone_group() {
        let base = json!({
            "clone_groups": ["a.ts:1-9|b.ts:1-9"],
            "clone_fingerprints": ["f1"],
            "normalized_clone_fingerprints": ["n1"],
        });
        let head = json!({
            "clone_groups": ["a.ts:1-9|b.ts:1-9", "c.ts:1-9|d.ts:1-9"],
            "clone_fingerprints": ["f1", "f2"],
            "normalized_clone_fingerprints": ["n1", "n2"],
        });
        let growth = baseline_growth(BaselineKind::Duplication, &base, &head);
        assert_eq!(
            keys(&growth),
            vec![(
                "normalized_clone_fingerprints".to_owned(),
                vec!["n2".to_owned()]
            )]
        );
    }

    #[test]
    fn a_higher_health_count_is_growth() {
        let base = json!({
            "identity_finding_counts": { "src/a.ts\u{0}old": { "cyclomatic": { "count": 1 } } },
        });
        let head = json!({
            "identity_finding_counts": { "src/a.ts\u{0}new": { "cyclomatic": { "count": 1 } } },
        });
        let growth = baseline_growth(BaselineKind::Health, &base, &head);
        assert_eq!(
            keys(&growth),
            vec![(
                "identity_finding_counts".to_owned(),
                vec!["src/a.ts:new cyclomatic (count 1)".to_owned()]
            )]
        );
    }

    #[test]
    fn health_severity_downgrades_are_not_growth() {
        for (base_bucket, head_bucket) in [
            (
                json!({"complexity_high": {"count": 1}}),
                json!({"complexity_moderate": {"count": 1}}),
            ),
            (
                json!({"complexity_critical": {"count": 1}}),
                json!({"complexity_high": {"count": 1}}),
            ),
            (
                json!({"complexity_critical": {"count": 1}}),
                json!({"complexity_moderate": {"count": 1}}),
            ),
            (
                json!({"complexity_high": {"count": 1}, "complexity_critical": {"count": 1}}),
                json!({"complexity_moderate": {"count": 1}, "complexity_high": {"count": 1}}),
            ),
            (
                json!({"crap_critical": {"count": 1}}),
                json!({"crap_moderate": {"count": 1}}),
            ),
            (
                json!({"file_lines_high": {"count": 1}}),
                json!({"file_lines_moderate": {"count": 1}}),
            ),
        ] {
            let base = json!({"file_lines_categories": true, "identity_finding_counts": {"src/work.ts": base_bucket}});
            let head = json!({"file_lines_categories": true, "identity_finding_counts": {"src/work.ts": head_bucket}});
            assert!(
                baseline_growth(BaselineKind::Health, &base, &head).is_empty(),
                "base={base_bucket} head={head_bucket}"
            );
        }
    }

    #[test]
    fn health_severity_upgrades_splits_and_cross_dimension_swaps_are_growth() {
        for (base_bucket, head_bucket, expected) in [
            (
                json!({"complexity_moderate": {"count": 1}}),
                json!({"complexity_high": {"count": 1}}),
                vec!["src/work.ts complexity_high (count 1)"],
            ),
            (
                json!({"complexity_high": {"count": 1}}),
                json!({"complexity_moderate": {"count": 2}}),
                vec!["src/work.ts complexity_moderate (count 1 -> 2)"],
            ),
            (
                json!({"complexity_high": {"count": 1}}),
                json!({"complexity_moderate": {"count": 1}, "complexity_high": {"count": 1}}),
                vec!["src/work.ts complexity_moderate (count 1)"],
            ),
            (
                json!({"complexity_moderate": {"count": 1}, "complexity_critical": {"count": 1}}),
                json!({"complexity_high": {"count": 2}}),
                vec!["src/work.ts complexity_high (count 1 -> 2)"],
            ),
            (
                json!({"complexity_high": {"count": 1}}),
                json!({"crap_moderate": {"count": 1}}),
                vec!["src/work.ts crap_moderate (count 1)"],
            ),
        ] {
            let base = json!({"file_lines_categories": true, "identity_finding_counts": {"src/work.ts": base_bucket}});
            let head = json!({"file_lines_categories": true, "identity_finding_counts": {"src/work.ts": head_bucket}});
            let growth = baseline_growth(BaselineKind::Health, &base, &head);
            assert_eq!(
                keys(&growth),
                vec![(
                    "identity_finding_counts".to_owned(),
                    expected.into_iter().map(str::to_owned).collect()
                )],
                "base={base_bucket} head={head_bucket}"
            );
        }
    }

    /// The default branch raised a count and the change raises it again. The
    /// text of the key has the base count, so it differs for each base.
    #[test]
    fn growth_after_a_merge_of_the_default_branch_stays() {
        let health = |critical: u64, high: u64| {
            json!({"identity_finding_counts": {"src/a.ts\0f": {
                "complexity_critical": {"count": critical},
                "complexity_high": {"count": high},
            }}})
        };
        let growth = |base: &Value, head: &Value| baseline_growth(BaselineKind::Health, base, head);
        let head = health(3, 0);
        for base in [health(1, 0), health(0, 0)] {
            let mut grown = growth(&base, &head);
            grown.retain_common(growth(&health(2, 0), &head));
            assert_eq!(
                grown.categories[0].keys[0].to_string(),
                "src/a.ts:f complexity_critical (count 2 -> 3)"
            );
        }
        let mut merged = growth(&health(1, 0), &health(2, 0));
        merged.retain_common(growth(&health(2, 0), &health(2, 0)));
        assert!(merged.is_empty());

        let duplicated = |count: usize| json!({"unused_files": vec!["a.ts"; count]});
        let dead_code = |base: usize, head: usize| {
            baseline_growth(BaselineKind::DeadCode, &duplicated(base), &duplicated(head))
        };
        let mut grown = dead_code(0, 2);
        grown.retain_common(dead_code(1, 2));
        assert_eq!(grown.added_entries(), 1);
    }
}
