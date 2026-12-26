//! Select saved counts with the same rules and settings as the live report.

use fallow_config::{ResolvedConfig, Severity};
use fallow_types::finding_filter_set::Selection;
use fallow_types::rules::{RuleSet, RuleSurface};

use super::{ArchitectureSelection, counts::CheckCounts};

/// The rules and settings of a regression comparison.
pub struct CountScope {
    selected: RuleSet,
    architecture: ArchitectureSelection,
    reported: RuleSet,
    settings: Vec<String>,
}

impl From<ArchitectureSelection> for CountScope {
    fn from(architecture: ArchitectureSelection) -> Self {
        Self {
            selected: Selection::Default.selected(),
            architecture,
            reported: Selection::Default.selected(),
            settings: Vec::new(),
        }
    }
}

impl CountScope {
    /// Use the resolved settings, including defaults and explicit rule choices.
    #[must_use]
    pub fn new(
        config: &ResolvedConfig,
        selection: Selection<RuleSet>,
        architecture: ArchitectureSelection,
        findings_baseline: bool,
    ) -> Self {
        let reported = selection
            .selected()
            .iter()
            .filter(|&rule| config.rules.severity_for_kind(rule) != Severity::Off)
            .fold(RuleSet::empty(), RuleSet::with);
        let settings = [
            ("production", config.production()),
            ("include-entry-exports", config.include_entry_exports()),
            ("show-cascade", config.show_cascade()),
            ("findings-baseline", findings_baseline),
        ]
        .into_iter()
        .filter(|(_, active)| *active)
        .map(|(key, _)| key.to_owned())
        .collect();
        Self {
            selected: selection.selected(),
            architecture,
            reported,
            settings,
        }
    }

    /// The count settings in file order.
    #[must_use]
    pub fn settings(&self) -> &[String] {
        &self.settings
    }

    /// Compare the counts only when the saved and current settings agree.
    pub fn compare(
        &self,
        results: &fallow_types::results::AnalysisResults,
        mut counts: CheckCounts,
        settings: Option<&[String]>,
        tolerance: super::Tolerance,
        embedded: bool,
    ) -> Result<super::RegressionOutcome, &'static str> {
        if settings.is_some_and(|saved| saved != self.settings) {
            return Err("The regression baseline uses different count settings.");
        }
        let legacy = self.project(&mut counts);
        if legacy > 0 && self.selected != Selection::Default.selected() {
            return Err(
                "The regression baseline has unnamed findings. Fallow cannot compare a subset of the rules.",
            );
        }
        Ok(super::compare_totals(results, &counts, tolerance, embedded))
    }

    /// Return the part of the retained total that has no rule name.
    pub(super) fn project(&self, counts: &mut CheckCounts) -> usize {
        let unnamed = counts.unnamed_findings();
        let architecture = RuleSurface::Architecture.rules();
        let (reported, legacy) = match self.architecture {
            ArchitectureSelection::Only => (self.reported.intersection(architecture), 0),
            ArchitectureSelection::Exclude => (self.reported.difference(architecture), unnamed),
            ArchitectureSelection::All => (self.reported, unnamed),
        };
        counts.retain(reported, legacy);
        legacy
    }
}
