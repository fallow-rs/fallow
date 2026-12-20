//! The sub-analyses of one `fallow audit` run.

use crate::check::ArchitectureSelection;

fallow_types::flag_set! {
    /// Flags for [`AuditAnalysisSelection`].
    pub struct AuditAnalysisSelectionFlags {
        DEAD_CODE,
        HEALTH,
        DUPLICATION,
        /// `duplication.enabled` is false, whatever the flags select.
        DUPLICATION_OFF_IN_CONFIG,
    }
}

/// The sub-analyses one audit runs, resolved from `--only-analyses`, `--skip-analyses` and the
/// `audit.deadCode` / `audit.health` / `audit.duplication` config keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AuditAnalysisSelection {
    pub(crate) flags: AuditAnalysisSelectionFlags,
    /// Which dead-code findings stay in the report (`--only-analyses architecture`,
    /// `--skip-analyses architecture`).
    pub architecture: ArchitectureSelection,
}

impl AuditAnalysisSelection {
    /// Every sub-analysis with every dead-code finding: the default.
    pub const ALL: Self = Self {
        flags: fallow_types::flag_set!(AuditAnalysisSelectionFlags {
            DEAD_CODE: true,
            HEALTH: true,
            DUPLICATION: true,
        }),
        architecture: ArchitectureSelection::All,
    };

    /// The cache-key label of the architecture selection.
    pub const fn architecture_label(self) -> &'static str {
        match self.architecture {
            ArchitectureSelection::All => "all",
            ArchitectureSelection::Only => "only",
            ArchitectureSelection::Exclude => "exclude",
        }
    }

    /// Whether the dead-code and health sub-analyses run with every dead-code
    /// finding. The duplication sub-analysis can run or not.
    pub const fn is_full_without_duplication(self) -> bool {
        self.flags.contains(AuditAnalysisSelectionFlags::DEAD_CODE)
            && self.flags.contains(AuditAnalysisSelectionFlags::HEALTH)
            && matches!(self.architecture, ArchitectureSelection::All)
    }

    /// Whether a run with this selection writes an Impact record. The audit
    /// and the bare `fallow` run both use this rule.
    ///
    /// A skipped analysis reports no findings, which Impact would credit as
    /// resolved. So only a full selection writes a record. Duplication that
    /// `duplication.enabled: false` turned off for the project is no skip of
    /// one run: the other findings still need a history. A record whose run
    /// did not execute duplication credits no clone group as resolved and
    /// keeps the clone groups that an earlier run stored.
    pub const fn records_impact(self) -> bool {
        self.is_full_without_duplication()
            && (self
                .flags
                .contains(AuditAnalysisSelectionFlags::DUPLICATION)
                || self
                    .flags
                    .contains(AuditAnalysisSelectionFlags::DUPLICATION_OFF_IN_CONFIG))
    }
}
