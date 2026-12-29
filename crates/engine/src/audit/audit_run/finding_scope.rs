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
//! report.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use fallow_config::{FindingIgnoreMatcher, ResolvedConfig};
use fallow_output::DiffIndex;
use fallow_types::results::{AnalysisResults, SecurityFinding};
use rustc_hash::{FxHashMap, FxHashSet};

use super::AuditKeySnapshot;
use crate::audit::audit_keys::{append_compared_findings, dead_code_keys, take_compared_findings};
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
    pub(super) snapshot: &'a AuditKeySnapshot,
    /// The type-aware identities of the two sides do not compare, so the
    /// syntactic keys decide.
    pub(super) syntactic: bool,
    /// The syntactic keys of the head, when the surface captured them.
    pub(super) head_syntactic: Option<FxHashSet<String>>,
}

impl BaseEvidence<'_> {
    /// Whether the change introduced the finding with `key`: no file of the
    /// base reports it, and the base could have reported it.
    fn is_introduced(&self, collection: &str, key: &str) -> bool {
        let base = self.snapshot;
        if base.unprovable_dead_code.contains(collection)
            || base.assumed_used_types.contains_key(key)
        {
            return false;
        }
        let reported = if self.syntactic {
            base.syntactic_dead_code
                .as_ref()
                .unwrap_or(&base.unscoped_dead_code)
        } else {
            &base.unscoped_dead_code
        };
        if reported.contains(key) {
            return false;
        }
        // Without a comparable base, a finding that only semantic evidence
        // gives has no counterpart to compare with.
        if self.syntactic
            && self
                .head_syntactic
                .as_ref()
                .is_some_and(|head| !head.contains(key))
        {
            return false;
        }
        !is_part_of_reported_set(key, reported)
    }
}

/// The key of a finding about a set of files, split into the text before the
/// set and the members. `None` for a finding about one symbol.
fn file_set_key(key: &str) -> Option<(&str, FxHashSet<&str>)> {
    let set_part = match key.split(':').next()? {
        "circular-dependency" | "package-cycle" => 1,
        "duplicate-export" | "re-export-cycle" => 2,
        _ => return None,
    };
    let set = key.split(':').nth(set_part)?;
    let prefix = key.split_inclusive(':').take(set_part).map(str::len).sum();
    Some((&key[..prefix], set.split('|').collect()))
}

/// Whether the base reports the same duplicate or cycle with more files. The
/// change then removed a file from it, and introduced nothing.
fn is_part_of_reported_set(key: &str, reported: &FxHashSet<String>) -> bool {
    let Some((prefix, members)) = file_set_key(key) else {
        return false;
    };
    reported
        .iter()
        .filter(|base| base.starts_with(prefix))
        .filter_map(|base| file_set_key(base))
        .any(|(_, base)| members.is_subset(&base))
}

/// Narrow the head findings to the report of the audit: the findings that
/// belong to the change, and each finding that the change introduced.
///
/// Without `base` (`--gate all`), only the findings that belong to the change
/// stay. Returns the keys of the introduced findings outside the change, as
/// the narrowed collections number them. The caller removes them from the
/// base keys: an occurrence number counts the findings in the report, so the
/// second of two equal findings gets the key of the first one when only the
/// second one is in the report.
pub(super) fn scope_head_findings(
    results: &mut AnalysisResults,
    root: &Path,
    change: &ChangeFindings<'_>,
    base: Option<&BaseEvidence<'_>>,
) -> FxHashSet<String> {
    let mut introduced = base.map_or_else(AnalysisResults::default, |base| {
        take_compared_findings(results, root, |collection, key| {
            base.is_introduced(collection, key)
        })
    });
    change.retain(results);
    // A duplicate with two or more changed files lists only those files.
    let duplicates = std::mem::take(&mut introduced.duplicate_exports);
    for duplicate in duplicates {
        let mut in_change = AnalysisResults::default();
        in_change.duplicate_exports.push(duplicate.clone());
        change.retain(&mut in_change);
        if in_change.duplicate_exports.is_empty() {
            introduced.duplicate_exports.push(duplicate);
        } else {
            results
                .duplicate_exports
                .append(&mut in_change.duplicate_exports);
        }
    }
    let in_change = dead_code_keys(results, root);
    append_compared_findings(results, &mut introduced);
    results.sort();
    let mut keys = dead_code_keys(results, root);
    keys.retain(|key| !in_change.contains(key));
    keys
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
