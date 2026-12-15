//! The public signature evidence of each published entry point, and the
//! comparison that gives the changed public signatures of the review brief.
//!
//! Each entry point gets one state for a run. An entry point is compared when
//! the head, the primary base and each inherited base have its complete
//! signature set. One signature set of all compared entry points on each side
//! gives the changed keys. A re-export that moves between two compared entry
//! points then keeps a changed signature visible.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::project_analysis::PublicApiEntryPoints;
use fallow_output::{PublicApiSignatureCoverage, SkippedSignatureEntryPoint};
use rustc_hash::FxHashMap;

/// The reason for a declaration file entry point. The companion makes no
/// signature fingerprint for a declaration file.
const DECLARATION_FILE: &str = "declaration-file";
/// The reason for an `exports` subpath with a `*`. It has no source file.
const WILDCARD_SUBPATH: &str = "wildcard-subpath";
/// The reason for an entry point that lost entries to the evidence limit.
/// Gap reason when signature evidence exceeds the limit.
pub const EVIDENCE_LIMIT: &str = "evidence-limit";
/// The reason when a side has no signature result.
const SIGNATURES_UNAVAILABLE: &str = "signatures-unavailable";
/// The companion reason for an entry point that no project owns.
const UNKNOWN_ENTRY_POINT: &str = "unknown-entry-point";

/// Why a side has no complete signature set for an entry point.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureGap {
    /// A gap reason code of the type-aware protocol, or a Fallow reason such
    /// as `declaration-file`.
    pub reason: String,
    /// The config path of the first owner project that is not ready, when
    /// the reason comes from such a project.
    pub project: Option<String>,
}

/// The signature evidence of one entry point on one side.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EntryPointSignatures {
    /// The gap of this side, or `None` when the side has the complete set.
    pub gap: Option<SignatureGap>,
    /// Whether only the `bin` field names the file and the file has a
    /// JavaScript extension.
    pub bin_script: bool,
    /// The `(<declaration path>::<exported name>, fingerprint)` pairs of the
    /// entries of this entry point, sorted, without duplicates.
    pub signatures: Vec<(String, String)>,
    /// The 1-based declaration line of each key of `signatures`, from the
    /// type checker. Only the head side reads it, so the base snapshot cache
    /// does not store it.
    pub declaration_lines: BTreeMap<String, u32>,
}

/// The signature evidence of one side, keyed by the root-relative path of
/// each entry point with `/` separators.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PublicSignatureSide {
    /// The evidence of each entry point.
    pub entry_points: BTreeMap<String, EntryPointSignatures>,
    /// Each `exports` wildcard target mapped to the root-relative directories
    /// of the manifests that declare it (`""` for the root package). Only the
    /// head side reads this when checking whether a change touches a wildcard.
    pub wildcard_packages: BTreeMap<String, Vec<String>>,
}

impl PublicSignatureSide {
    /// The 1-based declaration line of the signature `key`. `0` when no
    /// entry point of this side records the line.
    #[must_use]
    pub fn declaration_line(&self, key: &str) -> u32 {
        self.entry_points
            .values()
            .find_map(|entry| entry.declaration_lines.get(key).copied())
            .unwrap_or(0)
    }

    /// Move the base paths of renamed files onto their head paths: the entry
    /// point paths and the declaration paths of the signature keys.
    pub fn remap_for_renames(&mut self, rename_map: &FxHashMap<String, String>) {
        let entry_points = std::mem::take(&mut self.entry_points);
        for (path, mut evidence) in entry_points {
            for (key, _) in &mut evidence.signatures {
                *key = crate::audit::audit_keys::remap_public_export_key(key, rename_map);
            }
            evidence.signatures.sort_unstable();
            evidence.signatures.dedup();
            let path = rename_map.get(&path).cloned().unwrap_or(path);
            self.entry_points.insert(path, evidence);
        }
    }
}

/// The entry points of `entry_points` that the signature query names. A
/// declaration file gets no query, because the companion makes no signature
/// fingerprint for it.
#[must_use]
pub fn signature_query_paths(entry_points: &PublicApiEntryPoints) -> Vec<PathBuf> {
    entry_points
        .paths
        .iter()
        .filter(|path| !is_declaration_file(path))
        .cloned()
        .collect()
}

fn is_declaration_file(path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    [".d.ts", ".d.mts", ".d.cts"]
        .iter()
        .any(|suffix| name.ends_with(suffix))
}

/// The signature evidence of one side.
///
/// `evidence` holds the companion result for each path of `query_paths`, in
/// the same order, or `None` when the side has no signature result. Each
/// entry point then gets the reason `signatures-unavailable`. A declaration
/// file and a wildcard subpath get their own reason.
#[must_use]
pub fn public_signature_side(
    root: &Path,
    entry_points: &PublicApiEntryPoints,
    query_paths: &[PathBuf],
    evidence: Option<Vec<EntryPointSignatures>>,
) -> PublicSignatureSide {
    let evidence = evidence.filter(|evidence| evidence.len() == query_paths.len());
    let mut by_path: FxHashMap<&Path, EntryPointSignatures> = FxHashMap::default();
    if let Some(evidence) = evidence {
        by_path.extend(query_paths.iter().map(PathBuf::as_path).zip(evidence));
    }
    let gap = |reason: &str| EntryPointSignatures {
        gap: Some(SignatureGap {
            reason: reason.to_string(),
            project: None,
        }),
        ..EntryPointSignatures::default()
    };
    let mut side = PublicSignatureSide::default();
    for path in &entry_points.paths {
        let mut signatures = if is_declaration_file(path) {
            gap(DECLARATION_FILE)
        } else {
            by_path
                .remove(path.as_path())
                .unwrap_or_else(|| gap(SIGNATURES_UNAVAILABLE))
        };
        signatures.bin_script = entry_points.bin_scripts.contains(path);
        side.entry_points.insert(
            crate::module_graph::relative_key_path(path, root),
            signatures,
        );
    }
    for (target, packages) in &entry_points.wildcard_targets {
        side.entry_points
            .entry(target.clone())
            .or_insert_with(|| gap(WILDCARD_SUBPATH));
        side.wildcard_packages
            .insert(target.clone(), packages.clone());
    }
    side
}

/// The changed public signatures and the coverage of one comparison.
#[derive(Debug, Default)]
pub struct SignatureComparison {
    /// The keys whose head fingerprint differs from the fingerprint of every
    /// base that has the key, sorted.
    pub changed: Vec<String>,
    /// What the comparison covered. `None` when a side has no evidence, or
    /// when no entry point exists on the head and on the primary base.
    pub coverage: Option<PublicApiSignatureCoverage>,
}

/// Compare the head evidence with the primary base and each inherited base.
///
/// An inherited base is a commit of the default branch that the change
/// merged. Without its complete set for an entry point, or when the inherited
/// base does not expose that entry point, Fallow cannot prove that the default
/// branch did not make the change. Fallow then skips the entry point.
///
/// For compared entry points, a key is reported as changed when at least one
/// base (primary or inherited) has the key and the head fingerprint differs
/// from every base that has it. This matches `public_api_added`, which
/// compares against all bases.
#[must_use]
pub fn compare_public_signatures(
    head: Option<&PublicSignatureSide>,
    base: Option<&PublicSignatureSide>,
    inherited: &[Option<PublicSignatureSide>],
) -> SignatureComparison {
    let Some((head, base)) = head.zip(base) else {
        return SignatureComparison::default();
    };
    let mut coverage = PublicApiSignatureCoverage::default();
    let mut compared = Vec::new();
    for (path, head_entry) in &head.entry_points {
        let Some(base_entry) = base.entry_points.get(path) else {
            continue;
        };
        let head_gap = head_entry.gap.as_ref();
        if head_entry.bin_script && head_gap.is_some_and(|gap| gap.reason == UNKNOWN_ENTRY_POINT) {
            coverage.entry_points_out_of_scope.push(path.clone());
            continue;
        }
        let base_gap = base_entry
            .gap
            .clone()
            .or_else(|| inherited_gap(inherited, path));
        if head_gap.is_none() && base_gap.is_none() {
            coverage.entry_points_compared.push(path.clone());
            compared.push(path.as_str());
            continue;
        }
        coverage
            .entry_points_skipped
            .push(SkippedSignatureEntryPoint {
                entry_point: path.clone(),
                project: head_gap
                    .and_then(|gap| gap.project.clone())
                    .or_else(|| base_gap.as_ref().and_then(|gap| gap.project.clone())),
                base: base_gap.map(|gap| gap.reason),
                head: head_gap.map(|gap| gap.reason.clone()),
                touched: false,
            });
    }
    let has_entry_point = !coverage.entry_points_compared.is_empty()
        || !coverage.entry_points_skipped.is_empty()
        || !coverage.entry_points_out_of_scope.is_empty();
    let head_set = signature_set(head, &compared);
    let base_sets = std::iter::once(Some(base))
        .chain(inherited.iter().map(Option::as_ref))
        .flatten()
        .map(|side| signature_set(side, &compared))
        .collect::<Vec<_>>();
    let base_refs = base_sets.iter().collect::<Vec<_>>();
    SignatureComparison {
        changed: crate::programmatic::review_deltas::public_api_signature_changes(
            Some(&head_set),
            Some(&base_refs),
        ),
        coverage: has_entry_point.then_some(coverage),
    }
}

/// The gap of the first inherited base that has no complete set for `path`.
/// An inherited base without any signature result, or without `path`, has no
/// complete set for that entry point.
fn inherited_gap(inherited: &[Option<PublicSignatureSide>], path: &str) -> Option<SignatureGap> {
    inherited.iter().find_map(|side| match side {
        Some(side) => match side.entry_points.get(path) {
            Some(entry) => entry.gap.clone(),
            None => Some(SignatureGap {
                reason: SIGNATURES_UNAVAILABLE.to_string(),
                project: None,
            }),
        },
        None => Some(SignatureGap {
            reason: SIGNATURES_UNAVAILABLE.to_string(),
            project: None,
        }),
    })
}

/// One signature set of the entries of the `compared` entry points. One key
/// with fingerprints from more than one owner project keeps all of them, so a
/// change in any project shows.
fn signature_set(side: &PublicSignatureSide, compared: &[&str]) -> FxHashMap<String, String> {
    let mut fingerprints: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for entry in compared
        .iter()
        .filter_map(|path| side.entry_points.get(*path))
    {
        for (key, fingerprint) in &entry.signatures {
            fingerprints
                .entry(key.as_str())
                .or_default()
                .insert(fingerprint.as_str());
        }
    }
    fingerprints
        .into_iter()
        .map(|(key, values)| {
            (
                key.to_string(),
                values.into_iter().collect::<Vec<_>>().join(","),
            )
        })
        .collect()
}

#[cfg(test)]
#[path = "public_signature_coverage_tests.rs"]
mod tests;
