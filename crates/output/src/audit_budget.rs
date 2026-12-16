//! Saved and effective complexity budgets for audit findings.

use fallow_config::WorsenedTolerance;

impl crate::ComplexityViolation {
    /// Include a measured score in a saved or pruned anchor even if the
    /// function exceeds only a different threshold.
    #[must_use]
    pub fn with_measured_crap(&self, measured: Option<(f64, f64)>) -> Self {
        let mut row = self.clone();
        if let Some((score, coverage)) = measured {
            row.crap = Some(score);
            row.coverage_pct = Some(coverage);
            row.coverage_source = Some(crate::CoverageSource::Istanbul);
        }
        row
    }
}

/// Metrics for one health baseline identity.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct AuditAnchor {
    /// Cyclomatic complexity.
    pub cyclomatic: u16,
    /// Cognitive complexity.
    pub cognitive: u16,
    /// Physical lines in the function or file.
    pub lines: u32,
    /// CRAP score from measured coverage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crap: Option<f64>,
    /// Measured coverage floor, as a percentage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage: Option<f64>,
}

/// Source of the values used to check growth.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum AuditAnchorSource {
    /// A saved health anchor tightened by the base values.
    Baseline,
    /// The base of this change, without a saved anchor.
    Base,
}

/// Comparison that determined the worsened metrics.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AuditBudget {
    /// Effective values before the margins.
    pub anchor: AuditAnchor,
    /// Allowed increases. Zero for the base comparison, which keeps its five-line minimum.
    pub tolerance: WorsenedTolerance,
    /// Whether a saved health anchor applied.
    pub anchor_source: AuditAnchorSource,
}

impl AuditBudget {
    /// Comparison details for text reports, annotations and review comments.
    #[must_use]
    pub fn describe(self) -> String {
        let source = match self.anchor_source {
            AuditAnchorSource::Baseline => "baseline",
            AuditAnchorSource::Base => "base",
        };
        let a = self.anchor;
        let t = self.tolerance;
        let measured = match (a.crap, a.coverage) {
            (Some(crap), Some(coverage)) => format!(", crap={crap}, coverage={coverage}%"),
            _ => String::new(),
        };
        format!(
            "anchor_source={source}, anchor(cyclomatic={}, cognitive={}, lines={}{measured}), tolerance(cyclomatic={}, cognitive={}, lines={})",
            a.cyclomatic, a.cognitive, a.lines, t.cyclomatic, t.cognitive, t.lines
        )
    }
}
