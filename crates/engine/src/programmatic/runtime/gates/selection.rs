//! Map a report selection to graph, duplication and health passes.
use super::{ArchitectureSelection, GateOptions};
use fallow_config::{CommandKind, PlannedAnalysis};
use fallow_output::ProgrammaticError;

/// A report the caller can include or omit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum AnalysisKind {
    /// Findings outside the architecture report.
    DeadCode,
    /// Cycles, boundary violations and policy violations.
    Architecture,
    /// Clone groups.
    Duplication,
    /// Complexity and health findings.
    Health,
}

/// The reports that share the dead-code pass and the passes to run.
pub struct AnalysisSelection {
    /// Named passes.
    pub only: Vec<PlannedAnalysis>,
    /// Excluded passes.
    pub skip: Vec<PlannedAnalysis>,
    /// Findings to keep from the shared graph.
    pub architecture: ArchitectureSelection,
}

impl AnalysisSelection {
    /// Audit includes architecture in its dead-code gate. A combined run
    /// keeps the graph pass until the caller excludes both reports.
    #[must_use]
    pub fn from_lists(command: CommandKind, only: &[AnalysisKind], skip: &[AnalysisKind]) -> Self {
        let audit = command == CommandKind::Audit;
        let selected = |kind| {
            if only.is_empty() {
                !skip.contains(&kind)
            } else {
                only.contains(&kind)
            }
        };
        let architecture = if audit
            && (only.contains(&AnalysisKind::DeadCode) || skip.contains(&AnalysisKind::DeadCode))
        {
            ArchitectureSelection::All
        } else {
            match (
                selected(AnalysisKind::DeadCode),
                selected(AnalysisKind::Architecture),
            ) {
                (true, false) => ArchitectureSelection::Exclude,
                (false, true) => ArchitectureSelection::Only,
                _ => ArchitectureSelection::All,
            }
        };
        let planned = |kind: &AnalysisKind| match kind {
            AnalysisKind::DeadCode | AnalysisKind::Architecture => PlannedAnalysis::DeadCode,
            AnalysisKind::Duplication => PlannedAnalysis::Duplication,
            AnalysisKind::Health => PlannedAnalysis::Health,
        };
        Self {
            only: only.iter().map(planned).collect(),
            skip: skip
                .iter()
                .filter(|kind| match kind {
                    AnalysisKind::Architecture => false,
                    AnalysisKind::DeadCode => audit || skip.contains(&AnalysisKind::Architecture),
                    AnalysisKind::Health | AnalysisKind::Duplication => true,
                })
                .map(planned)
                .collect(),
            architecture,
        }
    }
}

impl GateOptions {
    /// Whether the explicit analysis filters permit health evidence in an audit.
    #[must_use]
    pub fn includes_health(&self) -> bool {
        (self.only_analyses.is_empty() || self.only_analyses.contains(&AnalysisKind::Health))
            && !self.skip_analyses.contains(&AnalysisKind::Health)
    }

    pub(in crate::programmatic) fn selection(
        &self,
        command: CommandKind,
    ) -> Option<AnalysisSelection> {
        (matches!(command, CommandKind::Combined | CommandKind::Audit)
            && (!self.only_analyses.is_empty() || !self.skip_analyses.is_empty()))
        .then(|| AnalysisSelection::from_lists(command, &self.only_analyses, &self.skip_analyses))
    }

    pub(in crate::programmatic::runtime) fn validate_selection(
        &self,
    ) -> Result<(), ProgrammaticError> {
        if !self.only_analyses.is_empty() && !self.skip_analyses.is_empty() {
            return Err(ProgrammaticError::new(
                "only_analyses and skip_analyses cannot be used together",
                2,
            ));
        }
        Ok(())
    }
}
