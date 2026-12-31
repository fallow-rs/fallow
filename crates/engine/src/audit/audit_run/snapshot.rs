//! The attribution key snapshot of one audit side, and the rules that make a
//! base snapshot comparable with the head run.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::changed_files::RenamedFile;
use crate::module_graph::relative_key_path;
use fallow_types::identity::{IdentifiedFinding, IdentityPaths, dead_code_canonical_key};
use fallow_types::results::AnalysisResults;
use fallow_types::trace::SignatureBackingReason;
use rustc_hash::{FxHashMap, FxHashSet};

use super::finding_scope::{ChangeFindings, IgnoredFindings, NarrowedKeys, ReportedSets};
use super::{AuditAnalysesView, DeadCodeView, OwnConfigKeys};
use crate::audit::audit_keys::{
    ComplexityBaseline, clone_compared_findings, collection_keys, complexity_baseline,
    complexity_baseline_keys, dead_code_audit_ledger, dead_code_keys, key_omits_use_site,
    remap_complexity_baseline_for_renames, remap_dead_code_key, remap_dead_code_keys,
    remap_keys_for_renames, remap_public_export_key, styling_keys,
};
use crate::audit::audit_moved::is_movable;
use crate::programmatic::public_signature_coverage::PublicSignatureSide;
use fallow_output::runtime_output::AuditProgrammaticKeySnapshot;

/// Package or binary key to the files and optional package scripts using it.
/// Line shifts in a caller do not introduce a new use.
pub type UnlistedSites = BTreeMap<String, BTreeSet<(String, Option<String>)>>;

/// Attribution keys of one audit side (the base commit, or the head run when
/// the base pass is skipped).
///
/// Every key set is root-relative, so a base snapshot taken in a temporary
/// worktree joins the head run by key.
#[derive(Debug, Clone, Default)]
pub struct AuditKeySnapshot {
    /// Semantic identity of a type-aware dead-code pass, `None` for a
    /// syntactic pass.
    pub type_aware_identity: Option<fallow_types::semantic::SemanticAnalysisIdentity>,
    /// Sorted reasons and omissions of the semantic queries that did not
    /// complete. Two sides with different gaps cannot compare semantic keys.
    pub type_aware_gap_signature: Vec<String>,
    /// Named projects absent from a base checkout, retained across cache hits.
    pub skipped_projects: Vec<String>,
    /// Dead-code keys captured before type-aware refinement. `None` when the
    /// pass ran without type-aware analysis (then `dead_code` is already
    /// syntactic). The degraded attribution path compares these.
    pub syntactic_dead_code: Option<FxHashSet<String>>,
    /// Dead-code keys of the findings in the focus set (the changed files and
    /// their old paths). The introduced flag of a finding compares with these.
    pub dead_code: FxHashSet<String>,
    /// Dead-code keys of the whole side, before the focus set narrows it. A
    /// head finding outside the changed files is introduced when it is not in
    /// this set.
    ///
    /// Kept separate from `dead_code`, because some keys omit the use site
    /// (`unlisted_dependencies`, `unlisted_binaries`, `package_cycles`,
    /// `prop_drilling_chains`). A new import site in a changed file is
    /// introduced also when an old site stays outside the focus set.
    /// [`Self::absorb_inherited`] merges these keys into `dead_code` so a
    /// moved finding from an inherited base stays inherited (#6113).
    pub unscoped_dead_code: FxHashSet<String>,
    /// Root-relative files using each unlisted package or binary. The public
    /// identity stays package-wide even when the change adds a second user.
    pub unlisted_sites: UnlistedSites,
    /// Dead-code collections, by JSON key, that this side did not report
    /// because it could not prove their findings (see
    /// [`crate::unprovable::unprovable_dead_code_collections`]). A
    /// head finding of such a collection is inherited.
    pub unprovable_dead_code: FxHashSet<String>,
    /// The `unused-type` keys that this side did not report because a
    /// tsconfig did not load, each with the root-relative path of that
    /// tsconfig. The side then assumes that the project emits declarations
    /// and keeps the type. A head finding with such a key is inherited.
    pub assumed_used_types: FxHashMap<String, String>,
    /// Complexity findings by identity key, with their metric values. The
    /// new-only gate compares the metric values of matched findings.
    pub health: ComplexityBaseline,
    /// Keys of invalid markers.
    pub invalid_markers: FxHashSet<String>,
    /// Sorted source lines of base suppression findings keyed by canonical
    /// audit key (without any `:~N` occurrence suffix), so equal suppressions
    /// in an untouched file keep their base identity (#7979).
    pub suppression_lines: FxHashMap<String, Vec<u32>>,
    /// Keys of invalid thresholds.
    pub invalid_thresholds: FxHashSet<String>,
    /// Styling keys.
    pub styling: FxHashSet<String>,
    /// Clone-group keys.
    pub duplication: FxHashSet<String>,
    /// Instance locations of the clone groups, for the `diverged-clone-sibling`
    /// rule. The paths stay base paths: the rename remap does not move them.
    pub dupe_groups: Vec<crate::diff_risk::clones::BaseCloneGroup>,
    /// Instance locations of the clone groups that `duplication.ignoredClones`
    /// hid, with the entry that hid each one. An entry follows a clone that
    /// the change edited in every copy. The paths stay base paths.
    pub accepted_dupe_groups: Vec<crate::diff_risk::clones::AcceptedCloneGroup>,
    /// Cross-zone boundary edge keys (`<from_zone>->-<to_zone>`), one for each
    /// zone pair.
    pub boundary_edges: FxHashSet<String>,
    /// Canonical circular-dependency keys.
    pub cycles: FxHashSet<String>,
    /// Exports-aware public-export keys (`<rel_path>::<name>`). Empty unless
    /// the surface computed them from the retained module graph.
    pub public_api: FxHashSet<String>,
    /// Workspace consumers of each public export, keyed like `public_api`.
    /// A consumer is a root-relative base path of a file in another package
    /// than the entry point. Keys without a consumer are absent. These stay
    /// the consumers of the primary base: an inherited base does not add any.
    pub public_api_consumers: FxHashMap<String, Vec<String>>,
    /// The public-export keys that the primary base and every inherited base
    /// expose. `None` until a base is absorbed, which means `public_api`. A
    /// key that an inherited base dropped was removed upstream, not by the
    /// change.
    pub public_api_in_every_base: Option<FxHashSet<String>>,
    /// Signature evidence of each published entry point of the primary base,
    /// keyed by its root-relative path. Each signature key has the form
    /// `<declaration path>::<exported name>`, and the key of a type ends in
    /// `:type`. `None` when this side did not ask for signatures.
    pub public_api_signatures: Option<PublicSignatureSide>,
    /// Whether the companion failed the batch with the signature query. A
    /// later run can get the evidence, so the base snapshot cache must not
    /// keep this side. The cache does not store the flag.
    pub public_api_signatures_fell_back: bool,
    /// Signature evidence of each inherited base, `None` for an inherited
    /// base that did not ask for signatures. The cache does not store it,
    /// because the audit absorbs the inherited bases after the cache load.
    pub inherited_public_api_signatures: Vec<Option<PublicSignatureSide>>,
    /// Branching totals per root-relative path. Threshold-blind and
    /// suppression-blind, so a threshold override or an ignore comment cannot
    /// move the head-versus-base comparison.
    pub branching: FxHashMap<String, fallow_types::extract::FileBranching>,
    /// Split facts per root-relative path, for the files that this side can
    /// compare: the changed files and the files with a complexity finding.
    pub split_facts: FxHashMap<String, fallow_types::extract::FileSplitFacts>,
    /// Complexity findings of the inherited bases (see
    /// [`AuditKeySnapshot::absorb_inherited`]). A head finding is introduced
    /// only when it is introduced against `health` and against each of these.
    pub inherited_health: Vec<ComplexityBaseline>,
    /// Keys of the findings that the base reports with the entry points, the
    /// plugins and the other options about use of the base commit (see
    /// [`crate::resolved_run::resolve_base_own_config_run`]). The other key
    /// sets come from a base pass with the head config, so a rule that the
    /// change turns on does not make old findings look new. That pass cannot
    /// see a file that a config change made unreachable, for example a removed
    /// entry point. The set also holds the findings that the base config cannot
    /// prove wrong, for example in code that it ignores (see
    /// [`super::own_config_unused_code_keys`]). `None` when the change did not
    /// touch the config, or when the base config does not load.
    pub own_config_unused_code: Option<OwnConfigKeys>,
    /// Keys of head types and members in code that a base leaves unused under
    /// its own config. The base gives no finding for the declaration itself, so
    /// a key is evidence only for an unchanged file. The settle step computes
    /// the set, and the snapshot cache does not hold it.
    pub unused_owner_dead_code: FxHashSet<String>,
    /// The match and eager closure of each `--critical-entry` selector on
    /// this side. `None` when the run selected no entry or kept no module
    /// graph. The eager paths follow the rename map; the matched path stays
    /// the base path.
    pub critical_entries: Option<crate::critical_entries::CriticalEntrySide>,
    /// The critical-entry side of each inherited base. The cache does not
    /// store it, because the audit absorbs the inherited bases after the
    /// cache load.
    pub inherited_critical_entries: Vec<Option<crate::critical_entries::CriticalEntrySide>>,
}

impl AuditKeySnapshot {
    /// The public-export keys that a removal compares against: the keys of
    /// the primary base that every inherited base also exposes.
    #[must_use]
    pub fn public_api_removal_base(&self) -> &FxHashSet<String> {
        self.public_api_in_every_base
            .as_ref()
            .unwrap_or(&self.public_api)
    }

    /// Take the attribution keys of one set of analyses.
    #[must_use]
    pub fn from_view(view: &AuditAnalysesView<'_>) -> Self {
        let mut snapshot = Self::default();
        if let Some(dead_code) = view.dead_code.as_ref() {
            snapshot.type_aware_identity =
                dead_code.type_aware.and_then(|meta| meta.identity.clone());
            snapshot.type_aware_gap_signature = dead_code
                .type_aware
                .map_or_else(Vec::new, type_aware_gap_signature);
            snapshot.syntactic_dead_code = dead_code.syntactic_keys.cloned();
            snapshot.dead_code = dead_code_keys(dead_code.results, dead_code.root);
            snapshot.suppression_lines =
                suppression_lines(&dead_code.results.stale_suppressions, dead_code.root);
            snapshot.unlisted_sites = unlisted_sites(dead_code.results, dead_code.root);
            snapshot.unprovable_dead_code =
                crate::unprovable::unprovable_dead_code_collections(dead_code.config)
                    .into_iter()
                    .map(str::to_owned)
                    .collect();
            snapshot.assumed_used_types = assumed_used_types(dead_code);
            snapshot.unscoped_dead_code = snapshot.dead_code.clone();
            snapshot.boundary_edges = crate::programmatic::review_deltas::boundary_edge_keys(
                &dead_code.results.boundary_violations,
            );
            snapshot.cycles = crate::programmatic::review_deltas::cycle_keys(
                &dead_code.results.circular_dependencies,
                dead_code.root,
            );
            snapshot.add_other_workspace_moves(dead_code);
            snapshot.public_api = dead_code.public_api.cloned().unwrap_or_default();
            snapshot.public_api_consumers =
                dead_code.public_api_consumers.cloned().unwrap_or_default();
            snapshot.public_api_signatures = dead_code.public_api_signatures.cloned();
            snapshot.public_api_signatures_fell_back = dead_code.public_api_signatures_fell_back;
            snapshot.own_config_unused_code = dead_code.own_config_unused_code.cloned();
            snapshot.critical_entries = dead_code.critical_entries.cloned();
        }
        snapshot.invalid_thresholds = super::comments::invalid_thresholds(view).collect();
        snapshot.invalid_markers = super::comments::invalid_markers(view).collect();
        if let Some(health) = view.health.as_ref() {
            snapshot.health = complexity_baseline(health.report, health.root);
            snapshot.styling = styling_keys(health.report, health.root);
            snapshot.branching = health.branching.map_or_else(FxHashMap::default, |by_file| {
                branching_keys(by_file, health.root)
            });
            snapshot.split_facts = health
                .split_facts
                .map_or_else(FxHashMap::default, |by_file| {
                    split_facts_keys(by_file, health.root)
                });
        }
        if let Some(duplication) = view.duplication.as_ref() {
            snapshot.duplication = duplication
                .clone_groups
                .iter()
                .map(|group| crate::audit::audit_keys::dupe_group_key(group, duplication.root))
                .collect();
            snapshot.dupe_groups = duplication
                .clone_groups
                .iter()
                .map(|group| crate::diff_risk::clones::BaseCloneGroup {
                    instances: crate::diff_risk::clone_spans(group, duplication.root),
                })
                .collect();
            snapshot.accepted_dupe_groups = duplication
                .ignored_groups
                .iter()
                .map(|ignored| crate::diff_risk::clones::AcceptedCloneGroup {
                    key: ignored.key.clone(),
                    instances: crate::diff_risk::clone_spans(&ignored.group, duplication.root),
                })
                .collect();
        }
        snapshot
    }

    /// Take the attribution keys of a base side whose dead-code findings cover
    /// the whole project. `focus` holds the changed files and their old paths
    /// under the root of the side. Without it, `dead_code` covers the project
    /// too, so an inherited head finding never looks introduced.
    #[must_use]
    pub fn from_base_view(
        view: &AuditAnalysesView<'_>,
        focus: Option<&FxHashSet<PathBuf>>,
    ) -> Self {
        let mut snapshot = Self::from_view(view);
        if let (Some(dead_code), Some(focus)) = (view.dead_code.as_ref(), focus) {
            let mut in_focus = clone_compared_findings(dead_code.results);
            ChangeFindings::new(
                dead_code.root,
                focus,
                None,
                IgnoredFindings::of(dead_code.config),
            )
            .retain(&mut in_focus);
            snapshot.dead_code = dead_code_keys(&in_focus, dead_code.root);
            snapshot.add_other_workspace_moves(dead_code);
        }
        snapshot
    }

    /// Add the movable findings outside the selected workspaces, so code that
    /// moves into a selected workspace has its old key.
    ///
    /// The keys come from before the type-aware refinement, so they stay out
    /// of the refined sets, where the semantic pass can prove a symbol used.
    fn add_other_workspace_moves(&mut self, view: &DeadCodeView<'_>) {
        let Some(moves) = view.other_workspace_moves else {
            return;
        };
        if let Some(syntactic) = self.syntactic_dead_code.as_mut() {
            syntactic.extend(moves.iter().cloned());
        }
        if self.type_aware_identity.is_none() {
            self.dead_code.extend(moves.iter().cloned());
            self.unscoped_dead_code.extend(moves.iter().cloned());
        }
    }

    /// Remove `keys` from every set that the attribution compares with.
    pub(crate) fn forget_dead_code<'k>(&mut self, keys: impl IntoIterator<Item = &'k String>) {
        for key in keys {
            self.dead_code.remove(key);
            self.unscoped_dead_code.remove(key);
            if let Some(syntactic) = self.syntactic_dead_code.as_mut() {
                syntactic.remove(key);
            }
        }
    }

    /// Forget each unlisted package or binary that got a new caller in the
    /// report scope. A finding groups all uses under one key, so an edit at an
    /// old site must not hide a new use in another changed file (#7971).
    ///
    /// `changed` holds all changed files, because a caller can move into the
    /// scope from a file outside it. `scope` holds the changed files and the
    /// diff that limit the report.
    pub(super) fn forget_new_unlisted_sites(
        &mut self,
        head: &DeadCodeView<'_>,
        changed: &FxHashSet<PathBuf>,
        scope: (&FxHashSet<PathBuf>, &ChangeFindings<'_>),
    ) {
        if self.unlisted_sites.is_empty()
            || (head.results.unlisted_dependencies.is_empty()
                && head.results.unlisted_binaries.is_empty())
        {
            return;
        }
        let keys_of = |files: &FxHashSet<PathBuf>| -> FxHashSet<String> {
            files
                .iter()
                .map(|path| relative_key_path(path, head.root))
                .collect()
        };
        let changed = keys_of(changed);
        let (scope_files, scope_findings) = scope;
        let scope_files = keys_of(scope_files);
        let mut in_scope = AnalysisResults {
            unlisted_dependencies: head.results.unlisted_dependencies.clone(),
            unlisted_binaries: head.results.unlisted_binaries.clone(),
            ..AnalysisResults::default()
        };
        scope_findings.retain(&mut in_scope);
        let in_scope = unlisted_sites(&in_scope, head.root);

        for (key, sites) in unlisted_sites(head.results, head.root) {
            let Some(old) = self.unlisted_sites.get(&key) else {
                continue;
            };
            let has_new_site_in_scope = in_scope.get(&key).is_some_and(|sites| {
                sites
                    .difference(old)
                    .any(|(path, _)| scope_files.contains(path))
            });
            let added = sites
                .difference(old)
                .filter(|(path, _)| changed.contains(path))
                .count();
            // A moved use removes one site for each site that it adds.
            if has_new_site_in_scope && added > old.difference(&sites).count() {
                self.dead_code.remove(&key);
                if let Some(syntactic) = self.syntactic_dead_code.as_mut() {
                    syntactic.remove(&key);
                }
            }
        }
    }

    /// Make every set that the attribution compares with agree with the
    /// origin of the head findings in the report.
    ///
    /// The keys of the report number only the findings in it, so they can
    /// differ from the keys of the whole head. A base key that the head still
    /// reports outside the report leaves the sets, so its finding is not a
    /// candidate for moved code.
    pub(super) fn settle_dead_code(&mut self, head: &NarrowedKeys) {
        for keys in [&mut self.dead_code, &mut self.unscoped_dead_code]
            .into_iter()
            .chain(self.syntactic_dead_code.as_mut())
        {
            keys.retain(|key| !head.reported.contains(key));
            keys.extend(head.inherited.iter().cloned());
        }
    }

    /// Whether this side reports the dead-code finding with `key`, in the
    /// refined or in the syntactic key set.
    #[must_use]
    pub(crate) fn reports_dead_code(&self, key: &str) -> bool {
        self.dead_code.contains(key)
            || self
                .syntactic_dead_code
                .as_ref()
                .is_some_and(|syntactic| syntactic.contains(key))
    }

    /// Make the keys of this side agree with the pass under the config of the
    /// base commit, for each head finding.
    ///
    /// The change touched the config. When the old config used the code (for
    /// example as an entry point), the head finding is introduced. When the
    /// old config already gave the finding, it is inherited, also when the
    /// head config does not reach the code at the base, for example after a
    /// rename of the entry point. The pass with the base config has no policy,
    /// so a policy finding stays.
    pub(crate) fn settle_own_config(&mut self, head: &DeadCodeView<'_>) {
        let Some(own) = self.own_config_unused_code.take() else {
            return;
        };
        let mut results = head.with_hidden().into_owned();
        results.policy_violations.clear();
        let in_head = dead_code_keys(&results, head.root);
        let compare_type_aware = own.type_aware && self.type_aware_identity.is_some();
        if !compare_type_aware {
            // A syntactic pass with the base config proves nothing about a
            // class member that only type-aware analysis reports.
            results
                .unused_class_members
                .retain(|finding| !finding.semantic_only_candidate);
        }
        let mut keys = dead_code_keys(&results, head.root);
        // A finding that is gone from the head can be the source of moved code,
        // so its base key has to agree with the base config too.
        let reported_set = if compare_type_aware {
            &self.unscoped_dead_code
        } else {
            self.reported_dead_code()
        };
        keys.extend(
            own.findings
                .iter()
                .chain(reported_set)
                .filter(|key| is_movable(key) && !in_head.contains(*key))
                .cloned(),
        );
        // A change of the entry points can remove a file from a duplicate.
        let sets = ReportedSets::of(&own.findings);
        for key in keys {
            let reported = if compare_type_aware {
                self.unscoped_dead_code.contains(&key)
            } else {
                self.reported_dead_code().contains(&key)
            };
            let in_own_set = sets.contain(&key);
            let in_own =
                own.findings.contains(&key) || (in_own_set && key.starts_with("duplicate-export:"));
            if reported && !in_own && !in_own_set {
                self.forget_dead_code([&key]);
            } else if !reported && in_own {
                self.restore_dead_code(key);
            } else if !reported && own.has_unused_owner(&key) {
                self.unused_owner_dead_code.insert(key);
            }
        }
    }

    /// The keys of this side before a type-aware refinement.
    fn reported_dead_code(&self) -> &FxHashSet<String> {
        self.syntactic_dead_code
            .as_ref()
            .unwrap_or(&self.unscoped_dead_code)
    }

    /// Add the key of a finding that this side reports under its own config.
    fn restore_dead_code(&mut self, key: String) {
        if let Some(syntactic) = self.syntactic_dead_code.as_mut() {
            syntactic.insert(key.clone());
        }
        // Without a use site in the key, an old use outside the change must
        // not hide a new use in it.
        if !key_omits_use_site(&key) {
            self.dead_code.insert(key.clone());
        }
        self.unscoped_dead_code.insert(key);
    }

    /// Treat the findings of an inherited base as inherited too.
    ///
    /// An inherited base is a commit of the default branch that the change
    /// merged. A key set takes the union, so a key that either side has is not
    /// introduced. Complexity findings keep one baseline per side, because
    /// their match rule pairs each base finding with at most one head finding.
    /// The clone locations, the branching totals, the split facts and the
    /// type-aware identity stay those of the primary base. The public
    /// signature evidence of each base stays apart. When the type-aware identity or the query gaps differ,
    /// the refined dead-code keys stay out. `inherited` must already use head
    /// paths.
    pub fn absorb_inherited(&mut self, inherited: Self) {
        self.skipped_projects.extend(inherited.skipped_projects);
        self.skipped_projects.sort();
        self.skipped_projects.dedup();
        // For a name first seen on the inherited branch, keep the existing
        // move handling. Only compare sites for names on the primary base.
        for (key, sites) in inherited.unlisted_sites {
            if self.unscoped_dead_code.contains(&key) {
                self.unlisted_sites.entry(key).or_default().extend(sites);
            }
        }
        // Refined keys of another semantic identity do not compare with the
        // keys of this side, so in a changed file they could hide a real
        // finding. The kinds that omit the use site are purely syntactic, so
        // their keys always compare.
        let refined_keys_compare = self.type_aware_identity == inherited.type_aware_identity
            && self.type_aware_gap_signature == inherited.type_aware_gap_signature;
        // Absorb only keys absent from the primary base's unscoped set, so an
        // unrelated merge cannot hide a new import site added against the
        // primary base.
        let inherited_unscoped: Vec<String> = inherited
            .unscoped_dead_code
            .iter()
            .filter(|key| refined_keys_compare || key_omits_use_site(key))
            .filter(|key| !self.unscoped_dead_code.contains(*key))
            .cloned()
            .collect();
        let mut inherited_syntactic = inherited
            .syntactic_dead_code
            .unwrap_or_else(|| inherited.dead_code.clone());
        inherited_syntactic.extend(inherited_unscoped.iter().cloned());
        if let Some(syntactic) = self.syntactic_dead_code.as_mut() {
            syntactic.extend(inherited_syntactic);
        }
        if refined_keys_compare {
            self.dead_code.extend(inherited.dead_code);
        }
        self.unscoped_dead_code.extend(inherited.unscoped_dead_code);
        self.dead_code.extend(inherited_unscoped);
        self.unused_owner_dead_code
            .extend(inherited.unused_owner_dead_code);
        self.unprovable_dead_code
            .extend(inherited.unprovable_dead_code);
        self.assumed_used_types.extend(inherited.assumed_used_types);
        self.styling.extend(inherited.styling);
        self.invalid_thresholds.extend(inherited.invalid_thresholds);
        self.invalid_markers.extend(inherited.invalid_markers);
        for (key, lines) in inherited.suppression_lines {
            merge_sorted_lines(self.suppression_lines.entry(key).or_default(), lines);
        }
        self.duplication.extend(inherited.duplication);
        self.boundary_edges.extend(inherited.boundary_edges);
        self.cycles.extend(inherited.cycles);
        let mut in_every_base = self
            .public_api_in_every_base
            .take()
            .unwrap_or_else(|| self.public_api.clone());
        in_every_base.retain(|key| inherited.public_api.contains(key));
        self.public_api_in_every_base = Some(in_every_base);
        self.public_api.extend(inherited.public_api);
        self.inherited_public_api_signatures
            .push(inherited.public_api_signatures);
        self.inherited_public_api_signatures
            .extend(inherited.inherited_public_api_signatures);
        self.inherited_health.push(inherited.health);
        self.inherited_health.extend(inherited.inherited_health);
        self.inherited_critical_entries
            .push(inherited.critical_entries);
        self.inherited_critical_entries
            .extend(inherited.inherited_critical_entries);
    }

    /// Treat the head findings of each collection that this side could not
    /// prove as inherited.
    ///
    /// The base snapshot is a checkout of committed files. A gitignored
    /// workspace member (a cloned sub-repository) is missing there, so the
    /// base does not report a class that the head reports. The keys of those
    /// head findings join the dead-code key sets, so every surface that
    /// compares keys (verdict, attribution counts, `introduced` flags) reads
    /// them as inherited.
    pub(crate) fn inherit_unprovable_dead_code(&mut self, head: &DeadCodeView<'_>) {
        if self.unprovable_dead_code.is_empty() {
            return;
        }
        let results = head.with_hidden();
        let ledger = dead_code_audit_ledger(&results, head.root, head.config, None);
        let keys: Vec<String> = ledger
            .records()
            .iter()
            .filter(|record| self.unprovable_dead_code.contains(record.collection))
            .map(|record| record.stable_key.clone())
            .collect();
        if let Some(syntactic) = self.syntactic_dead_code.as_mut() {
            syntactic.extend(keys.iter().cloned());
        }
        self.dead_code.extend(keys);
    }

    /// Treat each head `unused-type` finding that this side could not check,
    /// because a tsconfig did not load, as inherited.
    ///
    /// Returns the number of such findings for each tsconfig, by its
    /// root-relative path. A finding that this side reports anyway does not
    /// count.
    #[must_use]
    pub fn inherit_assumed_used_types(
        &mut self,
        head: &DeadCodeView<'_>,
    ) -> BTreeMap<String, usize> {
        let mut by_config = BTreeMap::new();
        if self.assumed_used_types.is_empty() {
            return by_config;
        }
        for key in collection_keys(&head.results.unused_types, head.root) {
            let Some(config) = self.assumed_used_types.get(&key) else {
                continue;
            };
            if self.reports_dead_code(&key) {
                continue;
            }
            *by_config.entry(config.clone()).or_default() += 1;
            if let Some(syntactic) = self.syntactic_dead_code.as_mut() {
                syntactic.insert(key.clone());
            }
            self.dead_code.insert(key);
        }
        by_config
    }

    /// Relocate the keys of renamed files onto their head paths.
    ///
    /// Applies to every path-keyed family (dead code, syntactic dead code,
    /// complexity, styling, duplication, cycles, public API, branching, split
    /// facts). Boundary-edge keys are zone-pair keys without a path, and the
    /// type-aware identity has no path, so they stay as they are.
    pub(crate) fn remap_for_renames(&mut self, renames: &[RenamedFile], root: &Path) {
        let rename_map: FxHashMap<String, String> = renames
            .iter()
            .filter_map(|rename| {
                let from = relative_key_path(&rename.from, root);
                let to = relative_key_path(&rename.to, root);
                (from != to).then_some((from, to))
            })
            .collect();
        if rename_map.is_empty() {
            return;
        }
        for paths in self.unlisted_sites.values_mut() {
            *paths = std::mem::take(paths)
                .into_iter()
                .map(|(path, script)| (rename_map.get(&path).cloned().unwrap_or(path), script))
                .collect();
        }
        self.dead_code = remap_dead_code_keys(&self.dead_code, &rename_map);
        self.suppression_lines = self
            .suppression_lines
            .drain()
            .map(|(key, lines)| (remap_dead_code_key(&key, &rename_map), lines))
            .collect();
        if let Some(syntactic) = self.syntactic_dead_code.as_mut() {
            *syntactic = remap_dead_code_keys(syntactic, &rename_map);
        }
        self.assumed_used_types = self
            .assumed_used_types
            .drain()
            .map(|(key, config)| (remap_dead_code_key(&key, &rename_map), config))
            .collect();
        self.unscoped_dead_code = remap_dead_code_keys(&self.unscoped_dead_code, &rename_map);
        if let Some(own) = self.own_config_unused_code.as_mut() {
            own.remap(|keys| remap_dead_code_keys(keys, &rename_map));
        }
        self.health =
            remap_complexity_baseline_for_renames(std::mem::take(&mut self.health), &rename_map);
        self.styling = remap_keys_for_renames(&self.styling, &rename_map);
        super::comments::remap(&mut self.invalid_thresholds, &rename_map);
        super::comments::remap(&mut self.invalid_markers, &rename_map);
        self.duplication = remap_keys_for_renames(&self.duplication, &rename_map);
        self.cycles = remap_keys_for_renames(&self.cycles, &rename_map);
        self.public_api = self
            .public_api
            .iter()
            .map(|key| remap_public_export_key(key, &rename_map))
            .collect();
        // The consumer paths stay base paths: they name the files that
        // imported the export at the base.
        self.public_api_consumers = self
            .public_api_consumers
            .drain()
            .map(|(key, consumers)| (remap_public_export_key(&key, &rename_map), consumers))
            .collect();
        if let Some(signatures) = self.public_api_signatures.as_mut() {
            signatures.remap_for_renames(&rename_map);
        }
        if let Some(side) = self.critical_entries.as_mut() {
            side.remap_eager_paths(&rename_map);
        }
        // The branching payload is keyed by a bare path, not by an opaque key
        // string, so it needs its own remap.
        self.branching = self
            .branching
            .drain()
            .map(|(path, totals)| match rename_map.get(&path) {
                Some(renamed) => (renamed.clone(), totals),
                None => (path, totals),
            })
            .collect();
        self.split_facts = self
            .split_facts
            .drain()
            .map(|(path, facts)| match rename_map.get(&path) {
                Some(renamed) => (renamed.clone(), facts),
                None => (path, facts),
            })
            .collect();
    }

    /// The public key snapshot of the programmatic audit output. Its health
    /// set also holds styling and invalid threshold keys.
    #[must_use]
    pub(crate) fn to_programmatic(&self) -> AuditProgrammaticKeySnapshot {
        let mut health = complexity_baseline_keys(&self.health);
        health.extend(self.styling.iter().cloned());
        health.extend(self.invalid_thresholds.iter().cloned());
        AuditProgrammaticKeySnapshot {
            dead_code: self.dead_code.clone(),
            health,
            duplication: self
                .duplication
                .union(&self.invalid_markers)
                .cloned()
                .collect(),
        }
    }
}

/// Sorted source lines per canonical key for stale and reasonless suppressions.
fn suppression_lines(
    suppressions: &[fallow_types::results::StaleSuppression],
    root: &Path,
) -> FxHashMap<String, Vec<u32>> {
    let paths = IdentityPaths::new(root);
    let mut by_key: FxHashMap<String, Vec<u32>> = FxHashMap::default();
    for suppression in suppressions {
        by_key
            .entry(suppression.canonical_key(&paths))
            .or_default()
            .push(suppression.line);
    }
    for lines in by_key.values_mut() {
        lines.sort_unstable();
    }
    by_key
}

/// Merge two sorted line lists keeping the maximum multiplicity of each line so
/// an inherited base does not double-count lines already present on the primary
/// base.
fn merge_sorted_lines(target: &mut Vec<u32>, incoming: Vec<u32>) {
    if target.is_empty() {
        *target = incoming;
        return;
    }
    let mut merged = Vec::with_capacity(target.len() + incoming.len());
    let (mut i, mut j) = (0, 0);
    while i < target.len() && j < incoming.len() {
        match target[i].cmp(&incoming[j]) {
            std::cmp::Ordering::Less => {
                merged.push(target[i]);
                i += 1;
            }
            std::cmp::Ordering::Greater => {
                merged.push(incoming[j]);
                j += 1;
            }
            std::cmp::Ordering::Equal => {
                merged.push(target[i]);
                i += 1;
                j += 1;
            }
        }
    }
    merged.extend_from_slice(&target[i..]);
    merged.extend_from_slice(&incoming[j..]);
    *target = merged;
}

/// The `unused-type` keys of the types that the analysis kept because a
/// tsconfig did not load, each with the root-relative path of that tsconfig.
fn assumed_used_types(dead_code: &DeadCodeView<'_>) -> FxHashMap<String, String> {
    dead_code
        .results
        .signature_backed_types
        .iter()
        .filter(|kept| kept.assumed)
        .filter_map(|kept| {
            let SignatureBackingReason::DeclarationEmit { config } = &kept.backing.reason else {
                return None;
            };
            let path = IdentityPaths::new(dead_code.root).key(&kept.path);
            Some((
                dead_code_canonical_key("unused-type", &[&path, &kept.export_name]),
                relative_key_path(config, dead_code.root),
            ))
        })
        .collect()
}

/// Re-key absolute branching paths into the root-relative key space of the
/// audit, so base and head entries join and the rename remap can move them.
#[must_use]
pub fn branching_keys(
    by_file: &crate::health::BranchingByFile,
    root: &Path,
) -> FxHashMap<String, fallow_types::extract::FileBranching> {
    by_file
        .iter()
        .map(|(path, totals)| (relative_key_path(path, root), *totals))
        .collect()
}

/// Re-key absolute split-fact paths into the root-relative key space of the
/// audit, as [`branching_keys`] does.
#[must_use]
pub fn split_facts_keys(
    by_file: &crate::health::SplitFactsByFile,
    root: &Path,
) -> FxHashMap<String, fallow_types::extract::FileSplitFacts> {
    by_file
        .iter()
        .map(|(path, facts)| (relative_key_path(path, root), facts.clone()))
        .collect()
}

fn unlisted_sites(results: &AnalysisResults, root: &Path) -> UnlistedSites {
    let mut sites = BTreeMap::new();
    let dependencies = &results.unlisted_dependencies;
    for (finding, key) in dependencies.iter().zip(collection_keys(dependencies, root)) {
        sites.insert(
            key,
            finding
                .dep
                .imported_from
                .iter()
                .map(|site| (relative_key_path(&site.path, root), None))
                .collect(),
        );
    }
    let binaries = &results.unlisted_binaries;
    for (finding, key) in binaries.iter().zip(collection_keys(binaries, root)) {
        sites.insert(
            key,
            finding
                .binary
                .used_in
                .iter()
                .map(|site| {
                    (
                        relative_key_path(&site.path, root),
                        site.script_name.clone(),
                    )
                })
                .collect(),
        );
    }
    sites
}

/// Why type-aware base and head attribution cannot be compared directly, or
/// `None` when the comparison is sound (fully syntactic runs included).
///
/// With a reason, the audit does not fail. It compares the syntactic key sets
/// that each side captured before refinement, so `--gate new-only` keeps
/// working when base and head resolve incompatible semantic identities.
/// Compatibility comes from `SemanticAnalysisIdentity::incompatible_fields`,
/// not raw equality: a deferred project-config hash and an absent identity
/// both mean a side ran no semantic queries, which is compatible with any
/// concrete identity on the other side (#2102).
#[must_use]
pub fn type_aware_attribution_degrade_reason(
    base: Option<&AuditKeySnapshot>,
    head: Option<&fallow_types::envelope::TypeAwareMeta>,
) -> Option<&'static str> {
    let base = base?;
    let base_identity = base.type_aware_identity.as_ref();
    let head_identity = head.and_then(|meta| meta.identity.as_ref());
    if let (Some(base_identity), Some(head_identity)) = (base_identity, head_identity)
        && !base_identity.incompatible_fields(head_identity).is_empty()
    {
        return Some("their semantic analysis identities are incompatible");
    }
    if let Some(head) = head
        && base.type_aware_gap_signature != type_aware_gap_signature(head)
    {
        return Some("their incomplete semantic query reasons or omissions differ");
    }
    None
}

impl AuditKeySnapshot {
    /// Missing projects can affect attribution. Only head evidence decides
    /// the completeness gate.
    #[must_use]
    pub fn skipped_projects_warning(&self) -> Option<String> {
        if self.skipped_projects.is_empty() {
            return None;
        }
        let paths = self
            .skipped_projects
            .iter()
            .map(|path| format!("\"{path}\""))
            .collect::<Vec<_>>()
            .join(", ");
        Some(format!(
            "The audit base ran without {paths}. These projects were absent at the base, so findings in their files can be classified as inherited."
        ))
    }
}

/// The warning that an audit records when it degrades type-aware attribution
/// for `reason`.
#[must_use]
pub fn type_aware_degrade_warning(reason: &str) -> String {
    format!(
        "audit compared base and head with syntactic attribution because {reason} \
(usually a tsconfig or compiler-options change between base and head); \
type-aware refinement still applies to head findings, and \
semantic-only findings stay out of the new-only gate for this run; set \
audit.typeAware: false or pass --no-type-aware to keep the gate syntactic"
    )
}

/// Sorted reasons and omissions of the semantic queries that did not complete.
#[must_use]
pub(super) fn type_aware_gap_signature(
    meta: &fallow_types::envelope::TypeAwareMeta,
) -> Vec<String> {
    let mut signature = meta
        .queries
        .iter()
        .filter(|query| query.status != fallow_types::semantic::SemanticCompleteness::Complete)
        .map(|query| {
            let mut omissions = query
                .omissions
                .iter()
                .map(|omission| format!("{:?}:{}", omission.reason_code, omission.count))
                .collect::<Vec<_>>();
            omissions.sort();
            format!(
                "{:?}:{:?}:{}",
                query.capability,
                query.reason_code,
                omissions.join(",")
            )
        })
        .collect::<Vec<_>>();
    signature.sort();
    signature
}
