//! Per-call gate settings. The defaults leave all optional gates off.
use super::Tolerance;

/// Which dead-code findings a bare `fallow` run reports.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ArchitectureSelection {
    /// Every dead-code finding (the default).
    #[default]
    All,
    /// Only the architecture findings (`--only-analyses architecture`).
    Only,
    /// Every finding except the architecture findings (`--skip-analyses architecture`).
    Exclude,
}

impl ArchitectureSelection {
    /// Remove the findings the selection leaves out of the report.
    pub fn apply(self, results: &mut fallow_types::results::AnalysisResults) {
        match self {
            Self::All => {}
            Self::Only => {
                let selected =
                    crate::programmatic::ArchitectureOptions::default().dead_code_filters();
                fallow_types::finding_filter_set::Selection::Only(selected).apply(results);
            }
            Self::Exclude => results.exclude_architecture(),
        }
    }
}

/// Explicit files take precedence over the matching configuration entries.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct BaselinePaths {
    /// Baseline for dead code and architecture.
    pub dead_code: Option<std::path::PathBuf>,
    /// Baseline for duplicate code.
    pub duplication: Option<std::path::PathBuf>,
    /// Baseline for complexity findings.
    pub health: Option<std::path::PathBuf>,
}

/// A requested comparison against a saved dead-code count.
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct RegressionOptions {
    /// File with saved finding counts.
    pub regression_baseline: std::path::PathBuf,
    /// Allowed increase in the finding count.
    pub tolerance: Tolerance,
}

/// How much detail the caller needs about default ignores.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SkippedFiles {
    /// Omit the breakdown.
    #[default]
    Omit,
    /// Retain the counts for each pattern.
    Explain,
}

/// Which layers can request the semantic companion for a graph analysis.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TypeAwarePolicy {
    /// The host handles implicit requests. Explicit options still apply.
    #[default]
    Explicit,
    /// Resolve options, environment and project configuration in the runner.
    Configured,
}

/// Inputs shared by standalone reports and the sections of a combined run.
#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "The public input schema has one boolean per gate switch."
)]
pub struct GateOptions {
    /// Run only the named analyses. The list takes precedence over section defaults.
    pub only_analyses: Vec<super::AnalysisKind>,
    /// Skip the named analyses and keep the config defaults for the rest.
    pub skip_analyses: Vec<super::AnalysisKind>,
    /// Select the architecture findings of a combined run or audit.
    pub architecture: ArchitectureSelection,
    /// Select how the host handles implicit type-aware requests.
    pub type_aware_policy: TypeAwarePolicy,
    /// Explicit files for each analysis.
    pub baselines: BaselinePaths,
    /// Compare against these saved counts when present.
    pub fail_on_regression: Option<RegressionOptions>,
    /// Enforce the stale baseline verdict.
    pub fail_on_stale_baseline: bool,
    /// Enforce default findings gates. Explicit gates have their own settings.
    pub findings_gate: bool,
    /// Treat warnings and clone groups as blocking findings.
    pub fail_on_findings: bool,
    /// Keep the verdicts and disable gate enforcement.
    pub report_only: bool,
    /// Group findings by this ownership dimension.
    #[serde(deserialize_with = "deserialize_group_by")]
    pub group_by: Option<fallow_output::GroupByMode>,
    /// Retain default ignore counts before report filters run.
    pub explain_skipped: SkippedFiles,
}

impl Default for GateOptions {
    fn default() -> Self {
        Self {
            only_analyses: Vec::new(),
            skip_analyses: Vec::new(),
            architecture: ArchitectureSelection::default(),
            type_aware_policy: TypeAwarePolicy::default(),
            baselines: BaselinePaths::default(),
            fail_on_regression: None,
            fail_on_stale_baseline: false,
            findings_gate: true,
            fail_on_findings: false,
            report_only: false,
            group_by: None,
            explain_skipped: SkippedFiles::default(),
        }
    }
}

impl GateOptions {
    pub(crate) fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

fn deserialize_group_by<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<fallow_output::GroupByMode>, D::Error> {
    use serde::Deserialize;
    Option::<String>::deserialize(deserializer)?
        .map(|value| {
            crate::programmatic::runtime_json::group_by_mode_from_label(&value).ok_or_else(|| {
                serde::de::Error::unknown_variant(
                    &value,
                    &["owner", "directory", "package", "section"],
                )
            })
        })
        .transpose()
}

impl GateOptions {
    /// Resolve the group name and skipped-file switch used by the report hosts.
    pub fn report(group: Option<&str>, explain: bool) -> Result<Self, String> {
        let group_by = group
            .filter(|s| !s.is_empty())
            .map(|name| {
                crate::programmatic::runtime_json::group_by_mode_from_label(name).ok_or_else(|| {
                    format!("Unknown group '{name}'. Use owner, directory, package or section.")
                })
            })
            .transpose()?;
        Ok(Self {
            group_by,
            type_aware_policy: TypeAwarePolicy::Configured,
            explain_skipped: if explain {
                SkippedFiles::Explain
            } else {
                SkippedFiles::Omit
            },
            ..Self::default()
        })
    }

    /// Set the comparison only when the caller enables the regression gate.
    pub fn regression(
        &mut self,
        enabled: bool,
        path: Option<std::path::PathBuf>,
        tolerance: Option<&str>,
    ) -> Result<(), String> {
        if enabled {
            self.fail_on_regression = Some(RegressionOptions {
                regression_baseline: path
                    .ok_or("Specify a regression baseline for the regression gate.")?,
                tolerance: Tolerance::parse(tolerance.unwrap_or("0"))?,
            });
        }
        Ok(())
    }
}
