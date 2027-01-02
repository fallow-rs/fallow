use crate::audit::AuditAnalysisSelectionFlags;
use crate::audit::AuditFlags;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, SystemTime};

use fallow_engine::programmatic::public_signature_coverage::{
    EntryPointSignatures, PublicSignatureSide, SignatureGap,
};
use fallow_io::path_guard::CacheTarget;
use fallow_io::read_guard::ReadRefusal;
use fallow_output::{ExceededThreshold, FindingSeverity};
use fallow_types::audit_cache::{
    AuditCacheKeyBuilder, AuditConfigFingerprint, AuditCoverageFileFingerprint,
    AuditCoverageFingerprint, AuditRulePackFingerprint, AuditTypeAwareFingerprint,
    InstalledContextRecord,
};
use fallow_types::source_fingerprint::SourceFingerprint;
use rustc_hash::{FxHashMap, FxHashSet};
use xxhash_rust::xxh3::xxh3_64;

use super::base_run::BaseRunInputs;
use super::keys::{ComplexityBaseline, ComplexityMetrics};
use super::{AuditKeySnapshot, AuditOptions, AuditTypeAwareOptions};
use crate::base_worktree::{
    SECONDS_PER_DAY, SweepDecision, SweepDisposition, SweepEntry, SweepMode, SweepPass,
    git_rev_parse, git_toplevel,
};
use crate::error::emit_input_error;
use crate::runtime_support::loaded_config;
use fallow_engine::critical_entries::{CriticalEntryMatch, CriticalEntrySide, FoundEntry};
use fallow_engine::project_config::{ConfigFile, ConfigFileOptions};
use fallow_engine::resolved_run::ResolvedRun;

/// Version 11: complexity keys hold path and function name only, and each
/// complexity entry carries its metric values (#3277). A version-10 snapshot
/// holds keys with the exceeded category and no metric values. Version 10:
/// dead-code keys are line-free canonical keys with an occurrence suffix on
/// repeated keys. A version-9 snapshot holds the old keys, some of
/// which carry lines, so the head run must not compare against it. Version 9
/// gave the per-file branching payload a field, version 8 introduced that
/// payload, and version 7 rebased Istanbul coverage paths onto the base
/// worktree (#2347), so snapshots computed by the coverage-blind base pass must
/// not be reused. Version 12 added the clone-group instance locations that
/// the `diverged-clone-sibling` rule reads. Version 13 added `--brief` to the
/// key: only a brief base pass computes the public-export set, so a version-12
/// snapshot from a run without `--brief` holds an empty set that a brief run
/// would read as "every head export is new". Version 14 added the line count
/// of each complexity entry, which the worsened-finding check compares.
/// Version 15 added the exceeded flags, the severity tier and the coverage
/// source of each complexity entry, which the new-only attribution compares.
/// Version 16 added the dead-code collections that the base could not prove.
/// Version 17 adds thin-wrapper and duplicate-prop-shape attribution keys, so
/// inherited component findings are not mistaken for new findings.
/// Version 18 removes the line from styling keys, adds a hash of the rule
/// selector to selector-complexity keys, and adds an occurrence suffix on
/// repeated keys (#3956). A version-17 snapshot holds styling keys with
/// lines, so a line shift would mark inherited findings as introduced.
/// Version 19 adds the file-length flag of each complexity entry
/// (`health.maxFileLines`). A version-18 row has no way to hold it.
/// Version 20 changes the path in a duplicate block styling key to the list
/// of the paths of the whole group (#4344). A version-19 snapshot holds the
/// path of one occurrence, so a shift in a later occurrence would mark an
/// inherited finding as introduced.
/// Version 21 leaves `\r` out of the fragment hash of a clone-group key. A
/// version-20 snapshot of a CRLF checkout holds keys with `\r`, so its clone
/// groups would not match the head keys.
/// Version 22 keeps the keys of every unused file and unused export of the
/// base, also outside the changed files. A version-21 snapshot holds only the
/// keys in the changed files, so an old unused file outside them would look
/// introduced.
/// Version 23 makes the fragment hash of a clone-group key independent of
/// the instance order. A version-22 snapshot holds hashes in instance order,
/// so its clone groups with unequal fragments would not match the head keys.
/// Version 24 changes the key payload. The key holds each coverage file
/// that the base pass reads and the effective type-aware selection, and
/// it holds no saved-baseline path. A version-23 snapshot of a type-aware
/// base could serve a syntactic run.
/// Version 25 keeps the clone groups that `duplication.ignoredClones` hid at
/// the base. A version-24 snapshot has no such groups, so an accepted clone
/// that the change edited in every copy would look introduced.
/// Version 26 adds a styling key for each file that uses the value of a
/// Tailwind arbitrary value finding (#5537). A version-25 snapshot holds only
/// the key of the first use, so an old value in a changed file would look
/// introduced when an unchanged file sorts first.
/// Version 27 adds the split facts of the files with a complexity finding,
/// which the cleared-complexity comparison reads. A version-26 snapshot has
/// none, so a cleared finding would get no facts.
/// Version 28 adds the workspace consumers of each public export. A
/// version-27 snapshot has none, so a removed export would list no consumers.
/// Version 29 adds the type-aware signature fingerprint of each public export.
/// A version-28 snapshot has none, so the brief would not report a changed
/// signature.
/// Version 30 includes the content hash of each head rule pack in the cache
/// key. A version-29 snapshot was built from base rule packs without head
/// pack hashes, so an edited head pack could reuse a stale snapshot.
/// Version 31 keeps the boundary-edge and cycle keys of the whole base before
/// focus filtering (#6105). A version-30 snapshot drops keys whose files fall
/// outside the focus set, so a moved or inherited boundary edge looks new.
/// Version 32 keeps the unscoped dead-code identity keys whose identities do
/// not contain the use-site file (`unlisted_dependencies`, `unlisted_binaries`,
/// `package_cycles`, `prop_drilling_chains`) before focus filtering (#6113). A
/// version-31 snapshot drops those keys when their use sites fall outside the
/// focus set, so a moved inherited finding looks new.
/// Version 33 stores the signature evidence of each published entry point
/// (#6094). A version-32 snapshot holds only one flat map for all entry
/// points, so the comparison cannot report coverage for each entry point.
/// Version 34 includes fingerprints of Git-ignored outputs inside linked
/// workspace packages in the materialized context key (#6122). A version-33
/// snapshot was keyed without those files, so editing an ignored build output
/// could reuse a stale base snapshot.
/// Version 35 stores the eager closure of each `--critical-entry` selector
/// (#6140).
/// Version 37 uses `duplication` in the snapshot and the serialized cache key.
/// Version 38 drops React hook and prop weights from cognitive complexity.
/// Version 39 stores measured coverage for the CRAP comparison.
/// Version 40 stores invalid range marker and threshold override keys.
/// Version 4001 retains missing base projects for the type-aware warning.
/// Version 4002 reads installed packages from the checkout and stores the types
/// that a base kept because a tsconfig did not load (#6984). A version-4001
/// snapshot lacks the findings that an unread installed package hid.
/// Version 4003 drops the snapshots of a second base commit that an audit
/// built from the directory listings and manifests of the first one (#7015).
/// Version 4004 stores the installed files that the run read (#7016). A
/// version-4003 snapshot has no such record, so an edit of an installed preset
/// in place could reuse a stale base snapshot.
/// Version 4005 stores per-class scoped unused keys and canonical near-duplicate
/// token pair keys in `styling`.
/// Version 4007 adds the exact copies to the clone keys of `structural` mode
/// (#7390).
/// Version 4008 adds the syntax without a token to the clone keys (#7389).
/// Version 4009 folds code-config custom-rule digests into the config identity
/// so editing a custom rule or its tracked env inputs invalidates base snapshots.
/// Version 4010 includes clone keys for consecutive equal blocks before a similar block.
/// Version 4012 stores the files and package script names using unlisted packages and binaries.
/// Version 4013 keeps movable findings from other workspaces for move attribution.
/// Version 4014 keeps unused type and member keys outside the changed files.
/// Version 4015 stores the dead-code keys of every kind for the whole base. An
/// older snapshot holds only the kinds that omit the use site and the unused
/// code, so another old finding outside the changed files looks new.
/// Version 4016 stores source lines of base suppressions so equal suppressions
/// in untouched files keep their base identity (#7979).
/// Version 4017 includes inline-suppressed unused files and exports in
/// `own_config_unused_code` and `own_config_hidden_unused_code` (#7980).
/// Version 4018 compares code-config glob and workspace inputs in
/// `change_touches_config` and stores `own_config_type_aware` for type-aware
/// own-config base passes (#7982).
/// Version 4019 reads the packages of a linked pnpm global virtual store
/// (#8134). A version-4018 snapshot holds findings that an unread package
/// caused.
/// Version 4020 reads the packages of a linked Bun global store (#8156). A
/// version-4019 snapshot holds findings that an unread package caused.
/// Version 4021 reads the base text of declaration files and build scripts in
/// an in-memory base run, and holds the base path of a renamed
/// `--critical-entry` selector in the key. A version-4020 snapshot can hold
/// findings of the head text or the closure of another entry file.
pub(super) const AUDIT_BASE_SNAPSHOT_CACHE_VERSION: u32 = 4021;
const MAX_AUDIT_BASE_SNAPSHOT_CACHE_SIZE: usize = 16 * 1024 * 1024;
/// Most snapshot files that one cache version directory keeps. Each key folds
/// in the base SHA and the changed files, so every new commit or edit adds a
/// file; the cap bounds the directory at this many files of at most
/// [`MAX_AUDIT_BASE_SNAPSHOT_CACHE_SIZE`] each.
pub(super) const MAX_AUDIT_BASE_SNAPSHOT_FILES: usize = 32;
const SNAPSHOT_FILE_SUFFIX: &str = ".bin";
/// The size limit of one coverage file in the cache key, the same limit that
/// the coverage readers use.
const MAX_COVERAGE_FILE_BYTES: u64 = 1024 * 1024 * 1024;

pub(super) struct AuditBaseSnapshotCacheKey {
    pub(super) hash: u64,
    pub(super) base_sha: String,
}

#[derive(bitcode::Encode, bitcode::Decode)]
pub(super) struct CachedAuditKeySnapshot {
    pub(super) version: u32,
    pub(super) cli_version: String,
    pub(super) key_hash: u64,
    pub(super) base_sha: String,
    /// JSON-serialized `SemanticAnalysisIdentity` of the base pass, `None`
    /// when the base ran without type-aware analysis. Persisted so a warm
    /// cache hit still runs the identity compatibility check
    /// (`incompatible_fields`, not raw equality; see #2102) against the head
    /// identity: a genuinely incompatible cached base must keep degrading the
    /// new-only gate to syntactic attribution, and an identity-less cached
    /// base must not be mistaken for one that made semantic claims.
    pub(super) type_aware_identity: Option<String>,
    pub(super) type_aware_gap_signature: Vec<String>,
    pub(super) skipped_projects: Vec<String>,
    /// Pre-refinement syntactic dead-code keys of the base pass, `None` when
    /// the base ran without type-aware analysis (then `dead_code` is already
    /// syntactic). Persisted so the degraded attribution path compares true
    /// syntactic sets on both sides even on a warm cache.
    pub(super) syntactic_dead_code: Option<Vec<String>>,
    pub(super) dead_code: Vec<String>,
    /// Dead-code keys of the whole base, sorted.
    pub(super) unscoped_dead_code: Vec<String>,
    pub(super) unlisted_sites: fallow_engine::audit::audit_run::UnlistedSites,
    /// Dead-code collections that the base could not prove, sorted.
    pub(super) unprovable_dead_code: Vec<String>,
    /// The `unused-type` keys that the base could not check, each with the
    /// tsconfig that did not load, sorted by key.
    pub(super) assumed_used_types: Vec<(String, String)>,
    /// Base complexity findings, sorted by key and line.
    pub(super) health: Vec<CachedComplexityFinding>,
    pub(super) styling: Vec<String>,
    pub(super) invalid_thresholds: Vec<String>,
    pub(super) invalid_markers: Vec<String>,
    /// Sorted base suppression source lines per canonical key, sorted by key.
    pub(super) suppression_lines: Vec<(String, Vec<u32>)>,
    pub(super) duplication: Vec<String>,
    pub(super) boundary_edges: Vec<String>,
    pub(super) cycles: Vec<String>,
    pub(super) public_api: Vec<String>,
    /// Workspace consumers of each public export, sorted by key.
    pub(super) public_api_consumers: Vec<(String, Vec<String>)>,
    /// Signature evidence of each published entry point, sorted by path.
    /// `None` when the base pass did not ask for signatures.
    pub(super) public_api_signatures: Option<Vec<CachedEntryPointSignatures>>,
    /// Branching totals per root-relative path, sorted by path so the encoded
    /// bytes are stable for identical input.
    pub(super) branching: Vec<CachedFileBranching>,
    /// Split facts per root-relative path, sorted by path.
    pub(super) split_facts: Vec<CachedFileSplitFacts>,
    /// Instance locations of each base clone group, in snapshot order.
    pub(super) dupe_groups: Vec<Vec<CachedCloneSpan>>,
    /// The base clone groups that `duplication.ignoredClones` hid, each with
    /// the entry that hid it, in snapshot order.
    pub(super) accepted_dupe_groups: Vec<CachedAcceptedCloneGroup>,
    /// Unused-code keys of the base under its own config, sorted.
    pub(super) own_config_unused_code: Option<Vec<String>>,
    /// Keys of the unused files and exports that a report option hides, sorted.
    pub(super) own_config_hidden_unused_code: Vec<String>,
    /// Whether `own_config_unused_code` came from a type-aware pass compatible
    /// with the primary base pass.
    pub(super) own_config_type_aware: bool,
    /// The match of each `--critical-entry` selector, in selector order.
    /// `None` when the base pass had no selector.
    pub(super) critical_entries: Option<Vec<CachedCriticalEntry>>,
    /// The installed files that the run used. The snapshot is valid only
    /// while each record holds.
    pub(super) installed: InstalledContextRecord,
}

/// The match of one `--critical-entry` selector in the cached snapshot.
#[derive(bitcode::Encode, bitcode::Decode)]
pub(super) enum CachedCriticalEntry {
    Missing,
    Ambiguous(Vec<String>),
    Found {
        path: String,
        reachable: bool,
        eager: Vec<String>,
    },
}

fn cached_critical_entries(side: &CriticalEntrySide) -> Vec<CachedCriticalEntry> {
    side.entries
        .iter()
        .map(|entry| match entry {
            CriticalEntryMatch::Missing => CachedCriticalEntry::Missing,
            CriticalEntryMatch::Ambiguous(paths) => CachedCriticalEntry::Ambiguous(paths.clone()),
            CriticalEntryMatch::Found(found) => CachedCriticalEntry::Found {
                path: found.path.clone(),
                reachable: found.reachable,
                eager: found.eager.clone(),
            },
        })
        .collect()
}

fn critical_entries_from_cached(entries: Vec<CachedCriticalEntry>) -> CriticalEntrySide {
    CriticalEntrySide {
        entries: entries
            .into_iter()
            .map(|entry| match entry {
                CachedCriticalEntry::Missing => CriticalEntryMatch::Missing,
                CachedCriticalEntry::Ambiguous(paths) => CriticalEntryMatch::Ambiguous(paths),
                CachedCriticalEntry::Found {
                    path,
                    reachable,
                    eager,
                } => CriticalEntryMatch::Found(FoundEntry {
                    path,
                    reachable,
                    eager,
                    reached_by: Vec::new(),
                }),
            })
            .collect(),
    }
}

/// The signature evidence of one published entry point in the cached
/// snapshot.
#[derive(bitcode::Encode, bitcode::Decode)]
pub(super) struct CachedEntryPointSignatures {
    pub(super) path: String,
    /// The gap reason, `None` when the base has the complete set.
    pub(super) reason: Option<String>,
    /// The first owner project that is not ready.
    pub(super) project: Option<String>,
    pub(super) bin_script: bool,
    /// The `(key, fingerprint)` pairs, sorted.
    pub(super) signatures: Vec<(String, String)>,
}

fn cached_signature_side(side: &PublicSignatureSide) -> Vec<CachedEntryPointSignatures> {
    side.entry_points
        .iter()
        .map(|(path, evidence)| CachedEntryPointSignatures {
            path: path.clone(),
            reason: evidence.gap.as_ref().map(|gap| gap.reason.clone()),
            project: evidence.gap.as_ref().and_then(|gap| gap.project.clone()),
            bin_script: evidence.bin_script,
            signatures: evidence.signatures.clone(),
        })
        .collect()
}

fn signature_side_from_cached(cached: Vec<CachedEntryPointSignatures>) -> PublicSignatureSide {
    PublicSignatureSide {
        entry_points: cached
            .into_iter()
            .map(|entry| {
                let evidence = EntryPointSignatures {
                    gap: entry.reason.map(|reason| SignatureGap {
                        reason,
                        project: entry.project,
                    }),
                    bin_script: entry.bin_script,
                    signatures: entry.signatures,
                    declaration_lines: std::collections::BTreeMap::new(),
                };
                (entry.path, evidence)
            })
            .collect(),
        wildcard_packages: std::collections::BTreeMap::new(),
    }
}

fn cached_span(span: &fallow_engine::diff_risk::clones::CloneSpan) -> CachedCloneSpan {
    CachedCloneSpan {
        path: span.path.clone(),
        start_line: span.start_line,
        end_line: span.end_line,
    }
}

fn span_from_cached(span: CachedCloneSpan) -> fallow_engine::diff_risk::clones::CloneSpan {
    fallow_engine::diff_risk::clones::CloneSpan {
        path: span.path,
        start_line: span.start_line,
        end_line: span.end_line,
    }
}

/// One base clone group that an `ignoredClones` entry hid, in the cached
/// snapshot.
#[derive(bitcode::Encode, bitcode::Decode)]
pub(super) struct CachedAcceptedCloneGroup {
    pub(super) key: String,
    pub(super) instances: Vec<CachedCloneSpan>,
}

/// One clone instance location in the cached snapshot.
#[derive(bitcode::Encode, bitcode::Decode)]
pub(super) struct CachedCloneSpan {
    pub(super) path: String,
    pub(super) start_line: u32,
    pub(super) end_line: u32,
}

/// One base complexity finding in the cached snapshot.
#[derive(bitcode::Encode, bitcode::Decode)]
pub(super) struct CachedComplexityFinding {
    pub(super) key: String,
    pub(super) line: u32,
    pub(super) cyclomatic: u16,
    pub(super) cognitive: u16,
    pub(super) crap: Option<f64>,
    pub(super) measured_crap: Option<(f64, f64)>,
    pub(super) line_count: u32,
    pub(super) exceeded: [bool; 3],
    /// The entry is a file-length finding (`exceeded: "file_lines"`). Then
    /// every flag in `exceeded` is false.
    pub(super) file_lines: bool,
    /// 0 for moderate, 1 for high, 2 for critical.
    pub(super) severity: u8,
    pub(super) crap_estimated: bool,
}

/// One file's branching totals in the cached snapshot. A named struct rather
/// than a tuple so a later field addition stays readable in the decode path.
#[derive(bitcode::Encode, bitcode::Decode)]
pub(super) struct CachedFileBranching {
    pub(super) path: String,
    pub(super) totals: fallow_types::extract::FileBranching,
}

/// The split facts of one file in the cached snapshot.
#[derive(bitcode::Encode, bitcode::Decode)]
pub(super) struct CachedFileSplitFacts {
    pub(super) path: String,
    pub(super) facts: fallow_types::extract::FileSplitFacts,
}

pub(super) fn sorted_keys(keys: &FxHashSet<String>) -> Vec<String> {
    let mut keys: Vec<String> = keys.iter().cloned().collect();
    keys.sort_unstable();
    keys
}

/// Rehydrate an in-memory snapshot from its cached form. Returns `None` when
/// the persisted type-aware identity no longer deserializes or a complexity
/// row is invalid (treated as a cache miss so a stale payload can never
/// masquerade as an identity-less base).
pub(super) fn snapshot_from_cached(cached: CachedAuditKeySnapshot) -> Option<AuditKeySnapshot> {
    let type_aware_identity = match cached.type_aware_identity {
        Some(json) => Some(serde_json::from_str(&json).ok()?),
        None => None,
    };
    Some(AuditKeySnapshot {
        type_aware_identity,
        type_aware_gap_signature: cached.type_aware_gap_signature,
        skipped_projects: cached.skipped_projects,
        syntactic_dead_code: cached
            .syntactic_dead_code
            .map(|keys| keys.into_iter().collect()),
        dead_code: cached.dead_code.into_iter().collect(),
        unscoped_dead_code: cached.unscoped_dead_code.into_iter().collect(),
        unlisted_sites: cached.unlisted_sites,
        unprovable_dead_code: cached.unprovable_dead_code.into_iter().collect(),
        assumed_used_types: cached.assumed_used_types.into_iter().collect(),
        health: complexity_from_cached(cached.health)?,
        styling: cached.styling.into_iter().collect(),
        invalid_thresholds: cached.invalid_thresholds.into_iter().collect(),
        invalid_markers: cached.invalid_markers.into_iter().collect(),
        suppression_lines: cached.suppression_lines.into_iter().collect(),
        duplication: cached.duplication.into_iter().collect(),
        boundary_edges: cached.boundary_edges.into_iter().collect(),
        cycles: cached.cycles.into_iter().collect(),
        public_api: cached.public_api.into_iter().collect(),
        public_api_consumers: cached.public_api_consumers.into_iter().collect(),
        public_api_in_every_base: None,
        public_api_signatures: cached.public_api_signatures.map(signature_side_from_cached),
        public_api_signatures_fell_back: false,
        branching: cached
            .branching
            .into_iter()
            .map(|entry| (entry.path, entry.totals))
            .collect(),
        split_facts: cached
            .split_facts
            .into_iter()
            .map(|entry| (entry.path, entry.facts))
            .collect(),
        dupe_groups: cached
            .dupe_groups
            .into_iter()
            .map(
                |instances| fallow_engine::diff_risk::clones::BaseCloneGroup {
                    instances: instances
                        .into_iter()
                        .map(|span| fallow_engine::diff_risk::clones::CloneSpan {
                            path: span.path,
                            start_line: span.start_line,
                            end_line: span.end_line,
                        })
                        .collect(),
                },
            )
            .collect(),
        accepted_dupe_groups: cached
            .accepted_dupe_groups
            .into_iter()
            .map(
                |group| fallow_engine::diff_risk::clones::AcceptedCloneGroup {
                    key: group.key,
                    instances: group.instances.into_iter().map(span_from_cached).collect(),
                },
            )
            .collect(),
        inherited_health: Vec::new(),
        inherited_public_api_signatures: Vec::new(),
        own_config_unused_code: cached.own_config_unused_code.map(|findings| {
            fallow_engine::audit::audit_run::OwnConfigKeys {
                findings: findings.into_iter().collect(),
                hidden_unused_code: cached.own_config_hidden_unused_code.into_iter().collect(),
                type_aware: cached.own_config_type_aware,
            }
        }),
        critical_entries: cached.critical_entries.map(critical_entries_from_cached),
        inherited_critical_entries: Vec::new(),
        unused_owner_dead_code: FxHashSet::default(),
    })
}

/// Build the cached form of a base snapshot. Returns `None` when the
/// type-aware identity cannot be serialized; the caller then skips the save so
/// a warm cache can never resurrect an identity-less base for a type-aware
/// run. Also returns `None` when the signature query fell back, so a later
/// run computes the signature set again.
pub(super) fn cached_from_snapshot(
    key: &AuditBaseSnapshotCacheKey,
    snapshot: &AuditKeySnapshot,
) -> Option<CachedAuditKeySnapshot> {
    if snapshot.public_api_signatures_fell_back {
        return None;
    }
    let type_aware_identity = match snapshot.type_aware_identity.as_ref() {
        Some(identity) => Some(serde_json::to_string(identity).ok()?),
        None => None,
    };
    Some(CachedAuditKeySnapshot {
        version: AUDIT_BASE_SNAPSHOT_CACHE_VERSION,
        cli_version: env!("CARGO_PKG_VERSION").to_string(),
        key_hash: key.hash,
        base_sha: key.base_sha.clone(),
        type_aware_identity,
        type_aware_gap_signature: snapshot.type_aware_gap_signature.clone(),
        skipped_projects: snapshot.skipped_projects.clone(),
        syntactic_dead_code: snapshot.syntactic_dead_code.as_ref().map(sorted_keys),
        dead_code: sorted_keys(&snapshot.dead_code),
        unscoped_dead_code: sorted_keys(&snapshot.unscoped_dead_code),
        unlisted_sites: snapshot.unlisted_sites.clone(),
        unprovable_dead_code: sorted_keys(&snapshot.unprovable_dead_code),
        assumed_used_types: {
            let mut types: Vec<(String, String)> = snapshot
                .assumed_used_types
                .iter()
                .map(|(key, config)| (key.clone(), config.clone()))
                .collect();
            types.sort_unstable();
            types
        },
        health: sorted_complexity(&snapshot.health),
        styling: sorted_keys(&snapshot.styling),
        invalid_thresholds: sorted_keys(&snapshot.invalid_thresholds),
        invalid_markers: sorted_keys(&snapshot.invalid_markers),
        suppression_lines: {
            let mut entries: Vec<(String, Vec<u32>)> = snapshot
                .suppression_lines
                .iter()
                .map(|(key, lines)| (key.clone(), lines.clone()))
                .collect();
            entries.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));
            entries
        },
        duplication: sorted_keys(&snapshot.duplication),
        boundary_edges: sorted_keys(&snapshot.boundary_edges),
        cycles: sorted_keys(&snapshot.cycles),
        public_api: sorted_keys(&snapshot.public_api),
        public_api_consumers: {
            let mut consumers: Vec<(String, Vec<String>)> = snapshot
                .public_api_consumers
                .iter()
                .map(|(key, files)| (key.clone(), files.clone()))
                .collect();
            consumers.sort_unstable();
            consumers
        },
        public_api_signatures: snapshot
            .public_api_signatures
            .as_ref()
            .map(cached_signature_side),
        branching: sorted_branching(&snapshot.branching),
        split_facts: sorted_split_facts(&snapshot.split_facts),
        dupe_groups: snapshot
            .dupe_groups
            .iter()
            .map(|group| group.instances.iter().map(cached_span).collect())
            .collect(),
        accepted_dupe_groups: snapshot
            .accepted_dupe_groups
            .iter()
            .map(|group| CachedAcceptedCloneGroup {
                key: group.key.clone(),
                instances: group.instances.iter().map(cached_span).collect(),
            })
            .collect(),
        own_config_unused_code: snapshot
            .own_config_unused_code
            .as_ref()
            .map(|own| sorted_keys(&own.findings)),
        own_config_hidden_unused_code: snapshot
            .own_config_unused_code
            .as_ref()
            .map_or_default(|own| sorted_keys(&own.hidden_unused_code)),
        own_config_type_aware: snapshot
            .own_config_unused_code
            .as_ref()
            .is_some_and(|own| own.type_aware),
        critical_entries: snapshot
            .critical_entries
            .as_ref()
            .map(cached_critical_entries),
        installed: InstalledContextRecord::default(),
    })
}

fn sorted_complexity(baseline: &ComplexityBaseline) -> Vec<CachedComplexityFinding> {
    let mut rows: Vec<CachedComplexityFinding> = baseline
        .iter()
        .flat_map(|(key, findings)| {
            findings.iter().map(|metrics| CachedComplexityFinding {
                key: key.clone(),
                line: metrics.line,
                cyclomatic: metrics.cyclomatic,
                cognitive: metrics.cognitive,
                crap: metrics.crap,
                measured_crap: metrics.measured_crap,
                line_count: metrics.line_count,
                exceeded: [
                    metrics.exceeded.includes_cyclomatic(),
                    metrics.exceeded.includes_cognitive(),
                    metrics.exceeded.includes_crap(),
                ],
                file_lines: metrics.exceeded.is_file_lines(),
                severity: match metrics.severity {
                    FindingSeverity::Moderate => 0,
                    FindingSeverity::High => 1,
                    FindingSeverity::Critical => 2,
                },
                crap_estimated: metrics.crap_estimated,
            })
        })
        .collect();
    rows.sort_unstable_by(|a, b| a.key.cmp(&b.key).then(a.line.cmp(&b.line)));
    rows
}

/// Returns `None` for a row that no valid baseline can produce (no exceeded
/// flag, or an unknown severity tier), so a corrupt cache entry is a cache
/// miss instead of a panic.
fn complexity_from_cached(rows: Vec<CachedComplexityFinding>) -> Option<ComplexityBaseline> {
    let mut baseline = ComplexityBaseline::default();
    for row in rows {
        let [cyclomatic, cognitive, crap] = row.exceeded;
        let exceeded = if row.file_lines {
            if cyclomatic || cognitive || crap {
                return None;
            }
            ExceededThreshold::FileLines
        } else if cyclomatic || cognitive || crap {
            ExceededThreshold::from_bools(cyclomatic, cognitive, crap)
        } else {
            return None;
        };
        let severity = match row.severity {
            0 => FindingSeverity::Moderate,
            1 => FindingSeverity::High,
            2 => FindingSeverity::Critical,
            _ => return None,
        };
        baseline
            .entry(row.key)
            .or_default()
            .push(ComplexityMetrics {
                line: row.line,
                cyclomatic: row.cyclomatic,
                cognitive: row.cognitive,
                crap: row.crap,
                measured_crap: row.measured_crap,
                line_count: row.line_count,
                exceeded,
                severity,
                crap_estimated: row.crap_estimated,
            });
    }
    Some(baseline)
}

fn sorted_split_facts(
    split_facts: &FxHashMap<String, fallow_types::extract::FileSplitFacts>,
) -> Vec<CachedFileSplitFacts> {
    let mut rows: Vec<CachedFileSplitFacts> = split_facts
        .iter()
        .map(|(path, facts)| CachedFileSplitFacts {
            path: path.clone(),
            facts: facts.clone(),
        })
        .collect();
    rows.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    rows
}

fn sorted_branching(
    branching: &FxHashMap<String, fallow_types::extract::FileBranching>,
) -> Vec<CachedFileBranching> {
    let mut rows: Vec<CachedFileBranching> = branching
        .iter()
        .map(|(path, totals)| CachedFileBranching {
            path: path.clone(),
            totals: *totals,
        })
        .collect();
    rows.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    rows
}

pub(super) fn audit_base_snapshot_cache_dir(cache_dir: &Path) -> PathBuf {
    cache_dir
        .join("cache")
        .join(format!("audit-base-v{AUDIT_BASE_SNAPSHOT_CACHE_VERSION}"))
}

pub(super) fn audit_base_snapshot_cache_file(
    cache_dir: &Path,
    key: &AuditBaseSnapshotCacheKey,
) -> PathBuf {
    audit_base_snapshot_cache_dir(cache_dir).join(snapshot_file_name(key))
}

fn snapshot_file_name(key: &AuditBaseSnapshotCacheKey) -> String {
    format!("{:016x}{SNAPSHOT_FILE_SUFFIX}", key.hash)
}

pub(super) fn ensure_audit_base_snapshot_cache_dir(dir: &Path) -> Result<(), std::io::Error> {
    std::fs::create_dir_all(dir)?;
    sweep_stale_snapshot_cache_versions(dir);
    let gitignore = dir.join(".gitignore");
    if fallow_io::read_guard::read_regular_text(&gitignore)
        .ok()
        .as_deref()
        != Some("*\n")
    {
        std::fs::write(gitignore, "*\n")?;
    }
    Ok(())
}

/// Best-effort removal of lower-versioned `audit-base-v*` sibling directories.
/// A cache version bump would otherwise strand every previous payload
/// permanently: the age-based sweep governed by `audit.cacheMaxAgeDays`
/// targets the reusable worktrees, not stale snapshot cache versions.
fn sweep_stale_snapshot_cache_versions(current_dir: &Path) {
    let Some(parent) = current_dir.parent() else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(version) = name
            .to_str()
            .and_then(|n| n.strip_prefix("audit-base-v"))
            .and_then(|v| v.parse::<u32>().ok())
        else {
            continue;
        };
        if version < AUDIT_BASE_SNAPSHOT_CACHE_VERSION {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Load the base snapshot of `key`. The read is checked from `host_root`, the
/// checkout that the user runs in, as the save is.
pub(super) fn load_cached_base_snapshot(
    opts: &AuditOptions<'_>,
    host_root: &Path,
    key: &AuditBaseSnapshotCacheKey,
) -> Option<AuditKeySnapshot> {
    let dir = audit_base_snapshot_cache_dir(opts.cache_dir);
    let path = dir.join(snapshot_file_name(key));
    let data = CacheTarget::new(host_root, opts.cache_dir)
        .with_dir(&dir)
        .read_file(
            &snapshot_file_name(key),
            MAX_AUDIT_BASE_SNAPSHOT_CACHE_SIZE as u64,
        )
        .ok()?;
    let cached: CachedAuditKeySnapshot = bitcode::decode(&data).ok()?;
    if cached.version != AUDIT_BASE_SNAPSHOT_CACHE_VERSION
        || cached.cli_version != env!("CARGO_PKG_VERSION")
        || cached.key_hash != key.hash
        || cached.base_sha != key.base_sha
        || !fallow_engine::installed_reads::installed_context_is_current(&cached.installed)
    {
        return None;
    }
    let snapshot = snapshot_from_cached(cached)?;
    touch_snapshot_file(&path);
    Some(snapshot)
}

/// Mark a snapshot file as used now, so the age-based sweep measures the age
/// from the last reuse and not from the first write. Best effort.
fn touch_snapshot_file(path: &Path) {
    if let Ok(file) = std::fs::File::options().write(true).open(path) {
        let _ = file.set_modified(SystemTime::now());
    }
}

/// One snapshot file of the current cache version directory, with the
/// metadata the sweep sorts and reports on.
struct SnapshotFile {
    path: PathBuf,
    modified: SystemTime,
    len: u64,
}

/// Whether `name` has the exact shape that [`audit_base_snapshot_cache_file`]
/// writes: 16 lowercase hex digits and the snapshot suffix.
///
/// The sweep deletes files, so it matches only names that it wrote itself.
fn is_snapshot_file_name(name: &str) -> bool {
    name.strip_suffix(SNAPSHOT_FILE_SUFFIX).is_some_and(|stem| {
        stem.len() == 16
            && stem
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

fn list_snapshot_files(dir: &Path) -> Vec<SnapshotFile> {
    // A symlinked version directory can point outside the cache. The sweep
    // deletes files, so it does not follow the link.
    if std::fs::symlink_metadata(dir).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
        return Vec::new();
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<SnapshotFile> = entries
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(is_snapshot_file_name)
        })
        .filter_map(|entry| {
            let metadata = entry.metadata().ok()?;
            if !metadata.is_file() {
                return None;
            }
            Some(SnapshotFile {
                path: entry.path(),
                modified: metadata.modified().ok()?,
                len: metadata.len(),
            })
        })
        .collect();
    // Newest first. The path breaks ties so the order is stable.
    files.sort_by(|a, b| b.modified.cmp(&a.modified).then(a.path.cmp(&b.path)));
    files
}

fn snapshot_disposition(rank: usize, age: Duration, max_age: Option<Duration>) -> SweepDisposition {
    if max_age.is_some_and(|max_age| age >= max_age) {
        return SweepDisposition::ReclaimedAged;
    }
    if rank >= MAX_AUDIT_BASE_SNAPSHOT_FILES {
        return SweepDisposition::ReclaimedOverCapacity;
    }
    if max_age.is_none() {
        SweepDisposition::KeptAgeGcDisabled
    } else {
        SweepDisposition::KeptFresh
    }
}

/// Bound the base-snapshot files of the current cache version.
///
/// A file is removed when it is older than `max_age` (the
/// `audit.cacheMaxAgeDays` threshold, measured from the last write or reuse)
/// or when it is not among the newest [`MAX_AUDIT_BASE_SNAPSHOT_FILES`]
/// files. `fallow audit` runs this in [`SweepMode::Apply`] after each save,
/// and `fallow config cache prune` runs it in both modes and reports the
/// entries.
///
/// A symlink that leaves the base of `target` on the way to the snapshot
/// directory stops the sweep, so it never removes a file outside the project.
pub fn sweep_base_snapshot_cache(
    target: CacheTarget<'_>,
    max_age: Option<Duration>,
    mode: SweepMode,
    now: SystemTime,
) -> Vec<SweepEntry> {
    let dir = audit_base_snapshot_cache_dir(target.dir());
    if target.check(&dir).is_err() {
        return Vec::new();
    }
    list_snapshot_files(&dir)
        .into_iter()
        .enumerate()
        .map(|(rank, file)| {
            let age = now.duration_since(file.modified).unwrap_or_default();
            let mut disposition = snapshot_disposition(rank, age, max_age);
            if mode == SweepMode::Apply
                && disposition.decision() == SweepDecision::Removed
                && let Err(error) = std::fs::remove_file(&file.path)
                && error.kind() != std::io::ErrorKind::NotFound
            {
                disposition = SweepDisposition::RemoveFailed;
            }
            SweepEntry {
                path: file.path,
                pass: SweepPass::Snapshot,
                disposition,
                age_days: Some(age.as_secs() / SECONDS_PER_DAY),
                owner_root: None,
                size_bytes: Some(file.len),
            }
        })
        .collect()
}

/// Save the base snapshot into the cache directory of the audit. The writes
/// are checked from `host_root`, the checkout that the user runs in, which
/// is not `opts.root` for `--staged`. `installed` has the installed files
/// that the run used.
pub(super) fn save_cached_base_snapshot(
    opts: &AuditOptions<'_>,
    host_root: &Path,
    key: &AuditBaseSnapshotCacheKey,
    snapshot: &AuditKeySnapshot,
    installed: InstalledContextRecord,
) {
    let Some(mut cached) = cached_from_snapshot(key, snapshot) else {
        return;
    };
    cached.installed = installed;
    let dir = audit_base_snapshot_cache_dir(opts.cache_dir);
    let target = audit_base_snapshot_cache_file(opts.cache_dir, key);
    let cache = CacheTarget::new(host_root, opts.cache_dir);
    for path in [&dir.join(".gitignore"), &target] {
        if let Err(error) = cache.check(path) {
            tracing::warn!("Skipped the audit base snapshot cache save: {error}");
            return;
        }
    }
    if ensure_audit_base_snapshot_cache_dir(&dir).is_err() {
        return;
    }
    let data = bitcode::encode(&cached);
    if data.len() > MAX_AUDIT_BASE_SNAPSHOT_CACHE_SIZE {
        // The loader rejects anything over the cap, so the file could only ever
        // be written and never read. Skipping the write avoids leaving an
        // unreadable payload on disk; the cold base pass happens either way.
        return;
    }
    let Ok(mut tmp) = tempfile::NamedTempFile::new_in(&dir) else {
        return;
    };
    if tmp.write_all(&data).is_err() {
        return;
    }
    if tmp.persist(target).is_err() {
        return;
    }
    let max_age = crate::base_worktree::resolve_cache_max_age_with_options(
        opts.root,
        opts.config_path.as_ref(),
        opts.flags.contains(AuditFlags::ALLOW_REMOTE_EXTENDS),
    );
    let target = CacheTarget::new(host_root, opts.cache_dir);
    sweep_base_snapshot_cache(target, max_age, SweepMode::Apply, SystemTime::now());
}

fn normalized_changed_files(root: &Path, changed_files: &FxHashSet<PathBuf>) -> Vec<String> {
    let git_root = git_toplevel(root);
    let mut files: Vec<String> = changed_files
        .iter()
        .map(|path| {
            git_root
                .as_ref()
                .and_then(|root| path.strip_prefix(root).ok())
                .unwrap_or(path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    files.sort_unstable();
    files
}

/// The `workspaces.patterns` of the audit config.
///
/// A config that does not load gives no patterns. The head analysis loads the
/// same config and reports the error, so this function stays silent.
pub(super) fn audit_workspace_patterns(opts: &AuditOptions<'_>) -> Vec<String> {
    let env = fallow_config::EnvSnapshot::capture();
    let code_trust =
        crate::run_inputs::resolved_cli_code_config_trust(opts.code_config_trust(), &env);
    let options = ConfigFileOptions::new(
        opts.flags.contains(AuditFlags::ALLOW_REMOTE_EXTENDS),
        code_trust,
        &env,
    );
    loaded_config(opts.root, opts.config_path.as_deref(), options)
        .and_then(|config| config.workspaces)
        .map_or_default(|workspaces| workspaces.patterns)
}

/// The `ignoreWorkspaces` matcher of the audit config.
///
/// A config that does not load gives an empty matcher. The head analysis loads
/// the same config and reports the error, so this function stays silent.
pub(super) fn audit_ignore_workspaces(
    opts: &AuditOptions<'_>,
) -> fallow_config::IgnoreWorkspacesMatcher {
    let env = fallow_config::EnvSnapshot::capture();
    let code_trust =
        crate::run_inputs::resolved_cli_code_config_trust(opts.code_config_trust(), &env);
    let options = ConfigFileOptions::new(
        opts.flags.contains(AuditFlags::ALLOW_REMOTE_EXTENDS),
        code_trust,
        &env,
    );
    loaded_config(opts.root, opts.config_path.as_deref(), options).map_or_default(|config| {
        fallow_config::IgnoreWorkspacesMatcher::compile(&config.ignore_workspaces)
    })
}

#[cfg(test)]
pub(super) fn config_file_fingerprint(
    opts: &AuditOptions<'_>,
) -> Result<AuditConfigFingerprint, ExitCode> {
    config_identity(opts).map(|(fingerprint, _)| fingerprint)
}

// Use the same config serializer as the CLI. The preserve_order feature
// keeps the field order in the bytes that we hash for the cache.
fn config_bytes(config: &fallow_config::FallowConfig) -> serde_json::Result<Vec<u8>> {
    serde_json::to_vec(&serde_json::to_value(config)?)
}

fn config_identity(
    opts: &AuditOptions<'_>,
) -> Result<(AuditConfigFingerprint, fallow_config::TypeAwareConfig), ExitCode> {
    let env = fallow_config::EnvSnapshot::capture();
    let code_trust =
        crate::run_inputs::resolved_cli_code_config_trust(opts.code_config_trust(), &env);
    let file = crate::runtime_support::load_config_file_with_trust(
        opts.root,
        opts.config_path.as_deref(),
        opts.flags.contains(AuditFlags::ALLOW_REMOTE_EXTENDS),
        code_trust,
        opts.output,
    )?;
    let section = file.config.type_aware.clone();
    let ConfigFile {
        config,
        path: Some(path),
        ..
    } = file
    else {
        return Ok((
            AuditConfigFingerprint {
                path: None,
                resolved_hash: None,
                rule_packs: Vec::new(),
            },
            section,
        ));
    };
    let mut bytes = config_bytes(&config).map_err(|e| {
        emit_input_error(
            &format!("failed to serialize resolved config for audit cache key: {e}"),
            opts.output,
        )
    })?;
    bytes.extend_from_slice(b"\0rule-settings:");
    bytes.extend_from_slice(config.rules.unserialized_settings().as_bytes());
    if let Some(code_digest) = config
        .code
        .as_ref()
        .and_then(|state| state.code_digest(opts.root))
    {
        bytes.extend_from_slice(b"\0code-rules:");
        bytes.extend_from_slice(code_digest.as_bytes());
    }
    let rule_packs = rule_pack_fingerprints(config.config_base(opts.root), &config.rule_packs);
    Ok((
        AuditConfigFingerprint {
            path: Some(normalize_config_path(opts.root, &path)),
            resolved_hash: Some(format!("{:016x}", xxh3_64(&bytes))),
            rule_packs,
        },
        section,
    ))
}

/// Normalize a discovered or configured path relative to `root` when it lives
/// inside `root`, so `--staged` runs in ephemeral temporary worktrees produce
/// a stable cache key across runs.
fn normalize_config_path(root: &Path, path: &Path) -> String {
    if let Ok(relative) = path.strip_prefix(root) {
        return relative.to_string_lossy().replace('\\', "/");
    }
    if let (Ok(canonical_root), Ok(canonical_path)) =
        (dunce::canonicalize(root), dunce::canonicalize(path))
        && let Ok(relative) = canonical_path.strip_prefix(&canonical_root)
    {
        return relative.to_string_lossy().replace('\\', "/");
    }
    path.to_string_lossy().replace('\\', "/")
}

/// The content of each rule pack. `base` is the directory that the config
/// paths are relative to, which can be above the analysis root.
fn rule_pack_fingerprints(
    base: &Path,
    rule_packs: &[fallow_config::RulePackRef],
) -> Vec<AuditRulePackFingerprint> {
    rule_packs
        .iter()
        .map(|entry| match entry {
            fallow_config::RulePackRef::Path(pack_path) => {
                let full_path = base.join(pack_path);
                let content_hash = fallow_io::read_guard::read_bytes_inside(
                    base,
                    &full_path,
                    fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
                )
                .ok()
                .map(|bytes| format!("{:016x}", xxh3_64(&bytes)));
                AuditRulePackFingerprint {
                    path: pack_path.clone(),
                    content_hash,
                }
            }
            fallow_config::RulePackRef::Inline(def) => {
                let content_hash = serde_json::to_vec(def)
                    .ok()
                    .map(|bytes| format!("{:016x}", xxh3_64(&bytes)));
                AuditRulePackFingerprint {
                    path: entry.source_label(),
                    content_hash,
                }
            }
        })
        .collect()
}

/// The type-aware selection of the base pass, from the resolver of the
/// dead-code pass. `Err` when the run cannot use a type-aware variable or a
/// given project. The head pass reports that error, so this function stays
/// silent. `root` resolves a relative project path.
fn type_aware_fingerprint(
    head: &ResolvedRun,
    type_aware: AuditTypeAwareOptions<'_>,
    section: &fallow_config::TypeAwareConfig,
    root: &Path,
) -> Result<Option<AuditTypeAwareFingerprint>, String> {
    let request = type_aware.request();
    let values = crate::check::type_aware_values(Some(head), &request, section, root)?;
    Ok(values.enabled.then(|| AuditTypeAwareFingerprint {
        projects: values
            .projects
            .iter()
            .map(|path| path.to_string_lossy().replace('\\', "/"))
            .collect(),
        require: format!("{:?}", values.require),
    }))
}

/// `path` is the coverage path of the base pass. It is absolute. The base pass
/// does not read a link in `project_root` that leaves it, so the key does not
/// read it either.
fn coverage_fingerprint(path: &Path, project_root: &Path) -> AuditCoverageFingerprint {
    let (files, error) = match fallow_engine::health::coverage_input::selected_coverage_files(
        path,
        Some(project_root),
    ) {
        Ok(files) => (
            files
                .iter()
                .map(PathBuf::as_path)
                .map(coverage_file_fingerprint)
                .collect(),
            None,
        ),
        Err(message) => (Vec::new(), Some(message)),
    };
    AuditCoverageFingerprint {
        path: path.to_string_lossy().to_string(),
        files,
        error,
    }
}

fn coverage_file_fingerprint(file: &Path) -> AuditCoverageFileFingerprint {
    let path = file.to_string_lossy().to_string();
    match fallow_io::read_guard::read_bytes_bounded(file, MAX_COVERAGE_FILE_BYTES) {
        Ok(bytes) => AuditCoverageFileFingerprint {
            path,
            source: std::fs::metadata(file)
                .ok()
                .map(|metadata| SourceFingerprint::from_metadata(&metadata)),
            content_hash: Some(format!("{:016x}", xxh3_64(&bytes))),
            len: Some(bytes.len()),
            error: None,
        },
        Err(refusal) => AuditCoverageFileFingerprint {
            path,
            source: None,
            content_hash: None,
            len: None,
            error: Some(match refusal {
                ReadRefusal::Io { source, .. } => source.kind().to_string(),
                ReadRefusal::NotRegularFile { .. } => "not a regular file".to_string(),
                ReadRefusal::TooLarge { .. } => "too large".to_string(),
                ReadRefusal::OutsideRoot { .. } => "outside the root".to_string(),
            }),
        },
    }
}

/// The inputs of one base snapshot cache key.
pub(super) struct BaseKeyRequest<'a> {
    /// The head options.
    pub(super) opts: &'a AuditOptions<'a>,
    /// The checkout that supplies the base worktree overlays (`opts.root`
    /// except for `--staged`).
    pub(super) host_root: &'a Path,
    pub(super) base_run: &'a BaseRunInputs,
    pub(super) base_ref: &'a str,
    pub(super) changed_files: &'a FxHashSet<PathBuf>,
    /// The patterns that the base checkout gets, so the key covers each
    /// context directory that the checkout links.
    pub(super) workspace_patterns: &'a [String],
    /// The resolved run of the head side. Its environment snapshot holds
    /// the type-aware variables.
    pub(super) head: &'a ResolvedRun,
    pub(super) type_aware: AuditTypeAwareOptions<'a>,
}

/// The `--critical-entry` selectors that the base pass uses. The base pass
/// reads the base path of a renamed entry, so the key holds that path.
/// `base_selectors` starts git, so a run without selectors does not call it.
fn base_critical_entries(opts: &AuditOptions<'_>, base_ref: &str) -> Vec<String> {
    if !opts.flags.contains(AuditFlags::BRIEF) || opts.critical_entries.is_empty() {
        return Vec::new();
    }
    super::critical_entries::base_selectors(opts.critical_entries, opts.root, Some(base_ref))
}

pub(super) fn audit_base_snapshot_cache_key(
    request: &BaseKeyRequest<'_>,
) -> Result<Option<AuditBaseSnapshotCacheKey>, ExitCode> {
    let BaseKeyRequest {
        opts,
        host_root,
        base_run,
        base_ref,
        changed_files,
        workspace_patterns,
        head,
        type_aware,
    } = *request;
    if opts.flags.contains(AuditFlags::NO_CACHE) {
        return Ok(None);
    }
    let Some(base_sha) = git_rev_parse(opts.root, base_ref) else {
        return Ok(None);
    };
    let (config_file, section) = config_identity(opts)?;
    let Ok(type_aware) = type_aware_fingerprint(head, type_aware, &section, opts.root) else {
        return Ok(None);
    };
    // The options of the base pass. The key reads only the fields that do
    // not depend on the base worktree, so the head root stands in for it.
    let base = base_run.options(opts, opts.root, &base_run.config_path, opts.cache_dir);
    let coverage = base
        .coverage
        .map(|path| coverage_fingerprint(path, opts.root));
    let materialized_context = fallow_engine::repo_refs::audit_materialized_context_fingerprint(
        host_root,
        workspace_patterns,
    );
    if materialized_context
        .ignored_outputs
        .iter()
        .any(|package| package.incomplete)
    {
        return Ok(None);
    }
    let bytes = AuditCacheKeyBuilder::new(
        AUDIT_BASE_SNAPSHOT_CACHE_VERSION,
        env!("CARGO_PKG_VERSION"),
        base_sha.clone(),
        config_file,
        normalized_changed_files(opts.root, changed_files),
        materialized_context,
    )
    .production(
        base.flags.contains(AuditFlags::PRODUCTION),
        base.production_dead_code,
        base.production_health,
        base.production_duplication,
    )
    // The base pass reads these two from the head options: only a brief
    // base pass computes the public-export set of the snapshot, and the
    // workspace scope of the head run reaches the base run.
    .brief(opts.flags.contains(AuditFlags::BRIEF))
    .critical_entries(base_critical_entries(opts, base_ref))
    .scope(
        base.workspace.map(<[String]>::to_vec),
        opts.changed_workspaces.map(str::to_string),
        base.group_by.map(|g| format!("{g:?}")),
        base.flags.contains(AuditFlags::INCLUDE_ENTRY_EXPORTS),
    )
    .show_cascade(base.flags.contains(AuditFlags::SHOW_CASCADE))
    .health(
        base.max_crap,
        coverage,
        base.coverage_root.map(|p| p.to_string_lossy().to_string()),
    )
    .analyses(
        base.analyses
            .flags
            .contains(AuditAnalysisSelectionFlags::DEAD_CODE),
        base.analyses
            .flags
            .contains(AuditAnalysisSelectionFlags::HEALTH),
        base.analyses
            .flags
            .contains(AuditAnalysisSelectionFlags::DUPLICATION),
        base.analyses.architecture_label(),
    )
    .styling(
        base.flags.contains(AuditFlags::CSS),
        base.flags.contains(AuditFlags::CSS_DEEP),
    )
    .type_aware(type_aware)
    .type_aware_backend(
        std::env::var("FALLOW_TYPE_AWARE_BACKEND")
            .ok()
            .filter(|backend| !backend.trim().is_empty()),
    )
    .type_aware_run_external_code(fallow_type_aware::effective_run_external_code().unwrap_or(false))
    .to_json_bytes()
    .map_err(|e| {
        emit_input_error(
            &format!("failed to build audit cache key: {e}"),
            opts.output,
        )
    })?;
    Ok(Some(AuditBaseSnapshotCacheKey {
        hash: xxh3_64(&bytes),
        base_sha,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_bytes_match_the_audit_cache_key_input() {
        let config: fallow_config::FallowConfig = serde_json::from_str(
            r#"{"entry":["z.ts","a.ts"],"duplication":{"threshold":5.5},"minimumVersion":"3.34.0"}"#,
        )
        .expect("config");
        assert_eq!(
            config_bytes(&config).expect("cache key input"),
            serde_json::to_vec(&config).expect("direct serialization")
        );
    }

    /// A coverage input that is a named pipe gets an error fingerprint and
    /// does not wait for a writer.
    #[cfg(unix)]
    #[test]
    fn a_coverage_file_that_is_not_a_regular_file_is_not_read() {
        let dir = tempfile::tempdir().expect("temp dir");
        let fifo = dir.path().join("coverage.json");
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .expect("run mkfifo");
        assert!(made.success());
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = send.send(coverage_file_fingerprint(&fifo));
        });
        let fingerprint = receive
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the fingerprint does not wait for a writer");
        assert!(fingerprint.content_hash.is_none());
        assert!(fingerprint.error.is_some());
    }

    #[test]
    fn a_base_whose_signature_query_fell_back_is_not_cached() {
        let key = AuditBaseSnapshotCacheKey {
            hash: 1,
            base_sha: "abc123".to_string(),
        };
        let fell_back = AuditKeySnapshot {
            public_api_signatures_fell_back: true,
            ..AuditKeySnapshot::default()
        };
        assert!(cached_from_snapshot(&key, &fell_back).is_none());

        // A partial project or an omission also leaves no signature set, but
        // a later run gets the same result, so the cache keeps that base.
        let without_signatures = AuditKeySnapshot::default();
        let cached = cached_from_snapshot(&key, &without_signatures)
            .expect("a base without a signature set is cached");
        let decoded = snapshot_from_cached(cached).expect("the cached base decodes");
        assert!(decoded.public_api_signatures.is_none());
        assert!(!decoded.public_api_signatures_fell_back);
    }

    fn cached_row(exceeded: [bool; 3], severity: u8) -> CachedComplexityFinding {
        CachedComplexityFinding {
            key: "complexity:src/a.ts:f".to_string(),
            line: 3,
            cyclomatic: 25,
            cognitive: 4,
            crap: None,
            line_count: 40,
            measured_crap: None,
            exceeded,
            file_lines: false,
            severity,
            crap_estimated: false,
        }
    }

    #[test]
    fn complexity_row_without_exceeded_flag_is_a_cache_miss() {
        assert!(complexity_from_cached(vec![cached_row([false, false, false], 1)]).is_none());
    }

    #[test]
    fn complexity_row_with_unknown_severity_is_a_cache_miss() {
        assert!(complexity_from_cached(vec![cached_row([true, false, false], 3)]).is_none());
    }

    #[test]
    fn file_lines_row_round_trips_and_rejects_extra_flags() {
        let row = CachedComplexityFinding {
            file_lines: true,
            ..cached_row([false, false, false], 0)
        };
        let baseline = complexity_from_cached(vec![row]).expect("a file-length row decodes");
        assert_eq!(
            baseline["complexity:src/a.ts:f"][0].exceeded,
            ExceededThreshold::FileLines
        );
        let mixed = CachedComplexityFinding {
            file_lines: true,
            ..cached_row([true, false, false], 0)
        };
        assert!(complexity_from_cached(vec![mixed]).is_none());
    }

    #[test]
    fn complexity_row_with_valid_fields_decodes() {
        let baseline = complexity_from_cached(vec![cached_row([true, false, true], 2)])
            .expect("a valid row decodes");
        let metrics = &baseline["complexity:src/a.ts:f"][0];
        assert_eq!(metrics.exceeded, ExceededThreshold::CyclomaticCrap);
        assert_eq!(metrics.severity, FindingSeverity::Critical);
    }
}
