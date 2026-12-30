//! The dead-code findings of the files that a report covers.

use std::path::Path;

use fallow_types::results::{AnalysisResults, SecurityFinding};

use crate::result_scope::{
    Anchor, ComponentRule, OwnerRule, ProjectFinding, ResultScope, SiteRule,
};

/// Keep the dead-code findings with a file that `in_report` accepts.
///
/// A finding with several files stays complete when one of them is accepted.
/// The file of a dependency finding is its manifest or catalog file, and a
/// relative file is relative to `root`.
pub fn retain_findings_in_files(
    results: &mut AnalysisResults,
    root: &Path,
    in_report: impl Fn(&Path) -> bool,
) {
    let in_report = |path: &Path| {
        if path.is_absolute() {
            in_report(path)
        } else {
            in_report(&root.join(path))
        }
    };
    crate::result_scope::retain_in_scope(results, &ReportFiles(&in_report));
    results
        .unused_catalog_entries
        .retain(|finding| in_report(&finding.entry.path));
}

/// A test of finding files as a result scope that never edits a finding.
struct ReportFiles<'a, F: Fn(&Path) -> bool>(&'a F);

impl<F: Fn(&Path) -> bool> ResultScope for ReportFiles<'_, F> {
    fn keeps(&self, anchor: Anchor<'_>) -> bool {
        match anchor {
            Anchor::Line { path, .. } | Anchor::File { path } => (self.0)(path),
        }
    }

    fn keeps_project_finding(&self, finding: ProjectFinding<'_>) -> bool {
        match finding {
            ProjectFinding::ManifestDependency { manifest: path }
            | ProjectFinding::EmptyCatalogGroup { path }
            | ProjectFinding::CatalogReference { path }
            | ProjectFinding::DependencyOverride { path } => (self.0)(path),
            // The anchor has no path. `retain_findings_in_files` tests it.
            ProjectFinding::CatalogEntry => true,
        }
    }

    fn keeps_security_finding(&self, finding: &SecurityFinding) -> bool {
        (self.0)(&finding.path)
    }

    fn site_rule(&self) -> SiteRule {
        SiteRule::AnySite
    }

    fn owner_rule(&self) -> OwnerRule {
        OwnerRule::AnyOwner
    }

    fn component_rule(&self) -> ComponentRule {
        ComponentRule::All
    }
}
