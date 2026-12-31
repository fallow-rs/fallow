//! Which dead-code findings of one audit side the audit compares and reports.
//!
//! Each side analyzes the whole project, and the surface hands over its
//! findings without a change scope. The report of a `new-only` audit holds two
//! groups of head findings:
//!
//! - the findings in the changed files, introduced or not;
//! - each finding that no base file reports, in any file. A change can remove
//!   the last use of a dependency, a class member or a type in a file that it
//!   does not touch.
//!
//! A finding outside the change that the base also reports is not in the
//! report. A duplicate export that the change introduced or extended names all
//! its files. An inherited one names only its changed files.

use std::cell::{OnceCell, RefCell};
use std::path::{Path, PathBuf};

use fallow_config::{FindingIgnoreMatcher, ResolvedConfig};
use fallow_output::DiffIndex;
use fallow_types::results::{AnalysisResults, SecurityFinding};
use rustc_hash::{FxHashMap, FxHashSet};

use super::AuditKeySnapshot;
use crate::audit::audit_keys::{
    EqualFindingOrder, FindingCounts, SplitPart, append_compared_findings, key_omits_use_site,
    set_members, split_compared_findings, visit_compared_findings,
};
use crate::result_scope::{
    Anchor, ComponentRule, OwnerRule, ProjectFinding, ResultScope, SiteRule, retain_in_scope,
};

/// The change of one audit side, as a scope of dead-code findings.
pub(super) struct ChangeFindings<'a> {
    paths: ChangedPathScope<'a>,
    /// The opt-in diff of the run, with the root that finding paths resolve
    /// against. A base side has none, because the diff has head lines.
    diff: Option<(&'a DiffIndex, &'a Path)>,
    ignored: IgnoredFindings,
}

/// The `ignoreFindings` patterns and their root, when the config has any.
pub(super) struct IgnoredFindings(Option<(FindingIgnoreMatcher, PathBuf)>);

impl IgnoredFindings {
    pub(super) fn of(config: &ResolvedConfig) -> Self {
        Self(
            (!config.ignore_findings.is_empty())
                .then(|| (config.ignore_findings.clone(), config.root.clone())),
        )
    }
}

impl<'a> ChangeFindings<'a> {
    pub(super) fn new(
        root: &'a Path,
        changed_files: &FxHashSet<PathBuf>,
        diff: Option<(&'a DiffIndex, &'a Path)>,
        ignored: IgnoredFindings,
    ) -> Self {
        Self {
            paths: ChangedPathScope::new(root, changed_files),
            diff,
            ignored,
        }
    }

    /// Whether the opt-in diff names no file. Such a diff states a change
    /// without files, so no finding is outside it. A diff that only deletes a
    /// file is not empty.
    fn has_empty_diff(&self) -> bool {
        self.diff.is_some_and(|(diff, _)| diff.is_empty())
    }

    /// Keep the findings that belong to the change.
    ///
    /// A dependency finding belongs to it when the change touched the manifest
    /// or the catalog file that declares the dependency. The `ignoreFindings`
    /// patterns run again, because the scope removes locations from a
    /// duplicate export, and the locations that stay can all be ignored.
    pub(super) fn retain(&self, results: &mut AnalysisResults) {
        retain_in_scope(results, &self.paths);
        results
            .unused_catalog_entries
            .retain(|finding| self.paths.contains(&finding.entry.path));
        if let Some((diff, root)) = self.diff {
            crate::diff_scope::filter_dead_code_by_diff(results, diff, root);
        }
        if let Some((ignored, root)) = self.ignored.0.as_ref() {
            results.remove_ignored_dead_code_findings(|path| ignored.is_ignored_path(root, path));
        }
    }
}

/// The base evidence that decides whether a head finding is new.
pub(super) struct BaseEvidence<'a> {
    snapshot: &'a AuditKeySnapshot,
    /// The type-aware identities of the two sides do not compare, so the
    /// syntactic keys decide.
    syntactic: bool,
    /// The syntactic keys of the head, when the surface captured them.
    head_syntactic: Option<FxHashSet<String>>,
    /// The file sets of the base duplicates and cycles, built for the first
    /// head finding that needs them.
    sets: OnceCell<ReportedSets<'a>>,
}

/// What the base says about one head finding.
enum Origin {
    /// No file of the base reports the finding, and the base could have
    /// reported it.
    Introduced,
    /// The base reports the finding or could not check it.
    Inherited,
    /// The base reports a finding with this identity, possibly at another use
    /// site. The report keeps the finding only in the change, and the keys of
    /// the base findings in the change decide.
    ComparesInChange,
}

impl<'a> BaseEvidence<'a> {
    pub(super) const fn new(
        snapshot: &'a AuditKeySnapshot,
        syntactic: bool,
        head_syntactic: Option<FxHashSet<String>>,
    ) -> Self {
        Self {
            snapshot,
            syntactic,
            head_syntactic,
            sets: OnceCell::new(),
        }
    }

    /// The keys of the whole base side.
    fn reported(&self) -> &'a FxHashSet<String> {
        self.snapshot
            .syntactic_dead_code
            .as_ref()
            .filter(|_| self.syntactic)
            .unwrap_or(&self.snapshot.unscoped_dead_code)
    }

    fn origin(&self, collection: &str, key: &str) -> Origin {
        let base = self.snapshot;
        if base.unprovable_dead_code.contains(collection)
            || base.assumed_used_types.contains_key(key)
        {
            return Origin::Inherited;
        }
        let is_duplicate = key.starts_with("duplicate-export:");
        // Type-aware analysis can give a finding that the syntactic keys lack,
        // for example a stale suppression. The refined keys of the whole base
        // then still show that the finding is old.
        if self.reported().contains(key)
            || base.unscoped_dead_code.contains(key)
            || base.unused_owner_dead_code.contains(key)
        {
            // The base keys in the change name only the changed files of a
            // duplicate, so the key of the whole duplicate decides.
            return if is_duplicate {
                Origin::Inherited
            } else {
                Origin::ComparesInChange
            };
        }
        // Without a comparable base, a finding that only semantic evidence
        // gives has no counterpart to compare with.
        if self.syntactic
            && self
                .head_syntactic
                .as_ref()
                .is_some_and(|head| !head.contains(key))
        {
            return Origin::Inherited;
        }
        // The base reports the same duplicate or cycle with more files, so
        // the change removed a file from it. A cycle that the change edited
        // can be a new, shorter path through the same files.
        let sets = self.sets.get_or_init(|| ReportedSets::of(self.reported()));
        match (sets.contain(key), is_duplicate) {
            (true, true) => Origin::Inherited,
            (true, false) => Origin::ComparesInChange,
            (false, _) => Origin::Introduced,
        }
    }

    /// Whether the base findings in the change have the finding with `key`.
    fn reports_in_change(&self, key: &str) -> bool {
        // The keys without a use site are syntactic, and only the keys of the
        // findings in the change tell a new use site from an old one.
        self.snapshot
            .syntactic_dead_code
            .as_ref()
            .filter(|_| self.syntactic && !key_omits_use_site(key))
            .unwrap_or(&self.snapshot.dead_code)
            .contains(key)
    }
}

/// The file sets of the duplicate and cycle keys of a base, by member.
#[derive(Default)]
pub(super) struct ReportedSets<'a> {
    sets: Vec<FxHashSet<&'a str>>,
    /// The sets that hold a member, by the text before the set and the member.
    by_member: FxHashMap<(&'a str, &'a str), Vec<usize>>,
}

impl<'a> ReportedSets<'a> {
    pub(super) fn of(keys: &'a FxHashSet<String>) -> Self {
        let mut index = Self::default();
        for (prefix, members) in keys.iter().filter_map(|key| set_members(key)) {
            for member in &members {
                index
                    .by_member
                    .entry((prefix, member))
                    .or_default()
                    .push(index.sets.len());
            }
            index.sets.push(members);
        }
        index
    }

    /// Whether one set holds every member of the set in `key`.
    pub(super) fn contain(&self, key: &str) -> bool {
        let Some((prefix, members)) = set_members(key) else {
            return false;
        };
        members
            .iter()
            .next()
            .and_then(|member| self.by_member.get(&(prefix, *member)))
            .is_some_and(|sets| sets.iter().any(|&set| members.is_subset(&self.sets[set])))
    }
}

/// The keys of the head findings, before and after the audit narrows them.
#[derive(Debug, Default)]
pub(super) struct NarrowedKeys {
    /// Keys of the whole head side, with the hidden findings.
    pub(super) reported: FxHashSet<String>,
    /// Keys of the inherited findings in the report.
    pub(super) inherited: FxHashSet<String>,
    /// Keys of the hidden findings that no base file reports.
    pub(super) hidden_introduced: FxHashSet<String>,
}

/// Narrow the head findings to the report of the audit: the findings that
/// belong to the change, and each finding that the change introduced.
///
/// Without `base` (`--gate all`), only the findings that belong to the change
/// stay. `on_added_line` tells whether the change wrote the line of a finding
/// in a root-relative file. Of two equal findings, the one on the added line
/// is the new one.
///
/// `hidden` holds the head findings that the surface keeps out of the report,
/// for example with a baseline. The head still has them, so a base finding
/// that equals one of them is not evidence for a finding in the report.
///
/// The returned inherited keys number the findings of the report, so they
/// agree with the keys that the ledger and the renderers take from it.
pub(super) fn scope_head_findings(
    results: &mut AnalysisResults,
    hidden: Option<&AnalysisResults>,
    root: &Path,
    change: &ChangeFindings<'_>,
    base: Option<&BaseEvidence<'_>>,
    order: &EqualFindingOrder<'_>,
) -> NarrowedKeys {
    let Some(base) = base else {
        change.retain(results);
        return NarrowedKeys::default();
    };
    let mut reported = FxHashSet::default();
    let mut hidden_introduced = FxHashSet::default();
    let [mut introduced, mut compared] = split_compared_findings(
        results,
        hidden,
        root,
        order,
        |collection, key, is_hidden| {
            let part = match base.origin(collection, key) {
                Origin::Introduced => SplitPart::First,
                Origin::ComparesInChange => SplitPart::Second,
                Origin::Inherited => SplitPart::Stays,
            };
            if is_hidden && matches!(part, SplitPart::First) {
                hidden_introduced.insert(key.to_string());
            }
            reported.insert(key.to_string());
            part
        },
    );
    change.retain(results);
    change.retain(&mut compared);
    if change.has_empty_diff() {
        change.retain(&mut introduced);
    }
    let changed_order = EqualFindingOrder {
        base_suppression_lines: None,
        ..*order
    };
    let [mut in_change, _] =
        split_compared_findings(&mut compared, None, root, &changed_order, |_, key, _| {
            if base.reports_in_change(key) {
                SplitPart::Stays
            } else {
                SplitPart::First
            }
        });
    append_compared_findings(&mut introduced, &mut in_change);
    append_compared_findings(results, &mut compared);

    let mut new_findings = FindingCounts::of(&introduced, root);
    append_compared_findings(results, &mut introduced);
    results.sort();
    let mut inherited = FxHashSet::default();
    visit_compared_findings(results, root, |finding, key| {
        if !new_findings.take(&finding) {
            inherited.insert(key.to_string());
        }
    });
    NarrowedKeys {
        reported,
        inherited,
        hidden_introduced,
    }
}

/// The changed files of one audit, for a membership test of finding paths.
struct ChangedPathScope<'a> {
    root: &'a Path,
    changed: FxHashSet<PathBuf>,
    /// The answer for each path that is not literally a changed file, because
    /// that answer reads the file system.
    resolved: RefCell<FxHashMap<PathBuf, bool>>,
}

impl<'a> ChangedPathScope<'a> {
    fn new(root: &'a Path, changed_files: &FxHashSet<PathBuf>) -> Self {
        Self {
            root,
            changed: changed_files
                .iter()
                .map(|path| dunce::simplified(path).to_path_buf())
                .collect(),
            resolved: RefCell::default(),
        }
    }

    /// Whether `path` is a changed file. A relative `path` is relative to the
    /// root. Git reports changed files under the canonical top level, while a
    /// root can be spelled through a symbolic link, so the canonical form is
    /// tried as well.
    fn contains(&self, path: &Path) -> bool {
        let anchored = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.root.join(path)
        };
        if self.changed.contains(dunce::simplified(&anchored)) {
            return true;
        }
        if let Some(known) = self.resolved.borrow().get(&anchored) {
            return *known;
        }
        let changed =
            dunce::canonicalize(&anchored).is_ok_and(|canonical| self.changed.contains(&canonical));
        self.resolved.borrow_mut().insert(anchored, changed);
        changed
    }
}

impl ResultScope for ChangedPathScope<'_> {
    fn keeps(&self, anchor: Anchor<'_>) -> bool {
        match anchor {
            Anchor::Line { path, .. } | Anchor::File { path } => self.contains(path),
        }
    }

    fn keeps_project_finding(&self, finding: ProjectFinding<'_>) -> bool {
        match finding {
            ProjectFinding::ManifestDependency { manifest: path }
            | ProjectFinding::EmptyCatalogGroup { path }
            | ProjectFinding::CatalogReference { path }
            | ProjectFinding::DependencyOverride { path } => self.contains(path),
            // The anchor has no path. `ChangeFindings::retain` tests the file.
            ProjectFinding::CatalogEntry => true,
        }
    }

    /// The audit does not compare security findings.
    fn keeps_security_finding(&self, _finding: &SecurityFinding) -> bool {
        true
    }

    fn site_rule(&self) -> SiteRule {
        SiteRule::AnySite
    }

    fn owner_rule(&self) -> OwnerRule {
        OwnerRule::TrimOwners
    }

    fn component_rule(&self) -> ComponentRule {
        ComponentRule::All
    }
}

/// Move the first unlisted caller matching `matches` to the front of each
/// unlisted dependency and binary finding, keeping every caller and the
/// relative order of the rest.
pub fn prefer_unlisted_callers(results: &mut AnalysisResults, matches: impl Fn(&Path) -> bool) {
    fn prefer<T>(sites: &mut [T], path: impl Fn(&T) -> &Path, matches: &impl Fn(&Path) -> bool) {
        if let Some(index) = sites.iter().position(|site| matches(path(site)))
            && index > 0
        {
            sites[..=index].rotate_right(1);
        }
    }

    for finding in &mut results.unlisted_dependencies {
        prefer(&mut finding.dep.imported_from, |site| &site.path, &matches);
    }
    for finding in &mut results.unlisted_binaries {
        prefer(&mut finding.binary.used_in, |site| &site.path, &matches);
    }
}

/// Move the first changed caller to the front of each unlisted dependency and
/// binary finding so JSON, GitHub summary, MCP, and programmatic outputs lead
/// with a file touched by the change while keeping the full caller list.
pub(super) fn prefer_changed_unlisted_callers(
    results: &mut AnalysisResults,
    root: &Path,
    changed_files: &FxHashSet<PathBuf>,
) {
    if changed_files.is_empty()
        || (results.unlisted_dependencies.is_empty() && results.unlisted_binaries.is_empty())
    {
        return;
    }
    let changed = ChangedPathScope::new(root, changed_files);
    prefer_unlisted_callers(results, |path| changed.contains(path));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The syntactic head has a stale suppression that the syntactic base
    /// lacks. The refined base reports it, so it is old outside the change, and
    /// only the keys in the change decide for a changed file.
    #[test]
    fn a_degraded_comparison_reads_the_refined_keys_of_the_whole_base() {
        const OLD: &str = "stale-suppression:src/box.ts:comment:unused-class-member";
        const NEW: &str = "stale-suppression:src/new.ts:comment:unused-class-member";
        let base = AuditKeySnapshot {
            syntactic_dead_code: Some(FxHashSet::default()),
            unscoped_dead_code: std::iter::once(OLD.to_owned()).collect(),
            ..AuditKeySnapshot::default()
        };
        let head = [OLD, NEW].map(str::to_owned).into_iter().collect();
        let evidence = BaseEvidence::new(&base, true, Some(head));

        assert!(matches!(
            evidence.origin("stale_suppressions", OLD),
            Origin::ComparesInChange
        ));
        assert!(!evidence.reports_in_change(OLD));
        assert!(matches!(
            evidence.origin("stale_suppressions", NEW),
            Origin::Introduced
        ));
    }
}
