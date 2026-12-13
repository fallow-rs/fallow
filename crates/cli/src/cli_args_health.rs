//! Value enums of the `fallow health` arguments.

/// Filter refactoring targets by effort level.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum EffortFilter {
    Low,
    Medium,
    High,
}

impl EffortFilter {
    /// Convert to the corresponding `EffortEstimate` for comparison.
    pub(crate) const fn to_estimate(self) -> fallow_output::EffortEstimate {
        match self {
            Self::Low => fallow_output::EffortEstimate::Low,
            Self::Medium => fallow_output::EffortEstimate::Medium,
            Self::High => fallow_output::EffortEstimate::High,
        }
    }
}

/// CLI parser for the health severity gate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum HealthSeverityCli {
    Moderate,
    High,
    Critical,
}

impl HealthSeverityCli {
    /// Convert to the typed health output severity.
    pub(crate) const fn to_health_severity(self) -> fallow_output::FindingSeverity {
        match self {
            Self::Moderate => fallow_output::FindingSeverity::Moderate,
            Self::High => fallow_output::FindingSeverity::High,
            Self::Critical => fallow_output::FindingSeverity::Critical,
        }
    }
}

/// CLI value of `--fail-on-stale-threshold-override`, mirroring
/// `fallow_config::StaleThresholdOverrideLevel`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum StaleThresholdOverrideLevelArg {
    /// Fail on an entry that matches no analyzed file or function. A bare
    /// `--fail-on-stale-threshold-override` gives this value.
    NoMatch,
    /// Also fail on an entry that changes no result for one of its
    /// threshold dimensions.
    Stale,
}

impl StaleThresholdOverrideLevelArg {
    /// Convert to the config level.
    pub(crate) const fn to_config(self) -> fallow_config::StaleThresholdOverrideLevel {
        match self {
            Self::NoMatch => fallow_config::StaleThresholdOverrideLevel::NoMatch,
            Self::Stale => fallow_config::StaleThresholdOverrideLevel::Stale,
        }
    }
}

/// Privacy mode for author emails emitted by `--ownership`.
///
/// CLI mirror of [`fallow_config::EmailMode`]. Kept as a separate enum so
/// the help text controls rendering and we don't leak config-internal
/// schema details into clap.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum EmailModeArg {
    /// Show full email addresses from git history.
    Raw,
    /// Show only the email local part (default), unwrapping GitHub noreply prefixes.
    Handle,
    /// Show stable non-cryptographic pseudonyms (`xxh3:<hex>`).
    Anonymized,
    /// Alias for `anonymized`.
    #[value(hide = true)]
    Hash,
}

impl EmailModeArg {
    /// Convert to the equivalent config-level mode.
    pub(crate) const fn to_config(self) -> fallow_config::EmailMode {
        match self {
            Self::Raw => fallow_config::EmailMode::Raw,
            Self::Handle => fallow_config::EmailMode::Handle,
            Self::Anonymized => fallow_config::EmailMode::Anonymized,
            Self::Hash => fallow_config::EmailMode::Hash,
        }
    }
}

/// CLI mirror of [`fallow_config::CrapCoverage`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum CrapCoverageArg {
    /// A function that the coverage map does not match uses the static
    /// estimate.
    Estimate,
    /// Only a function that the coverage map matches can raise a CRAP finding.
    Measured,
}

impl CrapCoverageArg {
    /// The config value of this argument.
    #[must_use]
    pub const fn to_config(self) -> fallow_config::CrapCoverage {
        match self {
            Self::Estimate => fallow_config::CrapCoverage::Estimate,
            Self::Measured => fallow_config::CrapCoverage::Measured,
        }
    }
}

/// CLI mirror of [`fallow_engine::baseline::HealthBaselineMode`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum BaselineModeArg {
    /// Match a saved health baseline per file and finding category.
    #[default]
    Count,
    /// Match a saved health baseline per function identity and finding
    /// category, so a new hotspot replacing an old one is still reported.
    Identity,
}
