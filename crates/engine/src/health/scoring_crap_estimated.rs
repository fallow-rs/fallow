//! The static coverage estimate of the module graph, and the CRAP scores it
//! gives.

use super::{
    CrapCeilingLookup, CrapThresholdSignals, DIRECT_TEST_COVERAGE_ESTIMATE,
    INDIRECT_TEST_COVERAGE_ESTIMATE, PerFunctionCrap, crap_formula,
};

/// Compute per-function CRAP scores using graph-based coverage estimation.
///
/// For each function, estimates coverage from the module graph:
/// - Function name matches an export with test-reachable references: 85%
/// - File is test-reachable but function not directly referenced: 40%
/// - File is not test-reachable at all: 0%
///
/// Applies the canonical CRAP formula with these estimates.
/// Estimated CRAP result: score aggregates plus per-function data.
#[derive(Debug)]
pub(super) struct EstimatedCrapResult {
    pub max_crap: f64,
    /// Threshold-relative counts and the lowest effective ceiling.
    pub signals: CrapThresholdSignals,
    pub per_function: Vec<PerFunctionCrap>,
}

pub(super) fn compute_crap_scores_estimated(
    complexity: &[fallow_types::extract::FunctionComplexity],
    test_referenced_exports: &rustc_hash::FxHashSet<String>,
    is_test_reachable: bool,
    coverage_source: fallow_output::CoverageSource,
    ceilings: &CrapCeilingLookup<'_>,
) -> EstimatedCrapResult {
    if complexity.is_empty() {
        return EstimatedCrapResult {
            max_crap: 0.0,
            signals: CrapThresholdSignals::default(),
            per_function: Vec::new(),
        };
    }
    let mut max = 0.0_f64;
    let mut signals = CrapThresholdSignals::default();
    let mut per_function = Vec::with_capacity(complexity.len());
    for f in complexity {
        // Template-family units leave the CRAP dimension: their name never
        // appears in `test_referenced_exports`, so the estimate could only
        // ever restate the file's reachability as a disguised cyclomatic gate.
        // The module-scope unit is not an export either, so it leaves too.
        if fallow_types::extract::is_synthetic_template_unit(&f.name)
            || fallow_types::extract::is_synthetic_module_unit(&f.name)
        {
            continue;
        }
        let cc = f64::from(ceilings.resolver.gate_cyclomatic(f));
        // A context name is not an export name, also when it repeats the name
        // of the export that returns the function (`const load = () =>
        // Effect.gen(...)`), so the lookup uses the identity name.
        let estimated_coverage = estimated_coverage_pct(
            test_referenced_exports.contains(f.identity_name()),
            is_test_reachable,
        );
        let crap = crap_formula(cc, estimated_coverage);
        let crap_rounded = (crap * 10.0).round() / 10.0;
        max = max.max(crap);
        ceilings.observe(f, crap_rounded, &mut signals);
        per_function.push(PerFunctionCrap {
            line: f.line,
            col: f.col,
            crap: crap_rounded,
            coverage_pct: None,
            coverage_tier: fallow_output::CoverageTier::from_pct(estimated_coverage),
            coverage_source,
            unmatched: matches!(
                coverage_source,
                fallow_output::CoverageSource::EstimatedComponentInherited
            )
            .then_some(fallow_output::CrapUnmatchedReason::TemplateInherited),
        });
    }
    EstimatedCrapResult {
        max_crap: (max * 10.0).round() / 10.0,
        signals,
        per_function,
    }
}

/// The static coverage estimate of the functions in one file. The set of
/// exports that tests import is built on first use, so a file whose functions
/// the coverage map all matches does not pay for it.
pub(super) struct StaticCoverageEstimate<'a> {
    is_test_reachable: bool,
    test_referenced_exports: std::cell::OnceCell<rustc_hash::FxHashSet<String>>,
    build_test_referenced_exports: &'a dyn Fn() -> rustc_hash::FxHashSet<String>,
}

impl<'a> StaticCoverageEstimate<'a> {
    pub(super) fn new(
        is_test_reachable: bool,
        build_test_referenced_exports: &'a dyn Fn() -> rustc_hash::FxHashSet<String>,
    ) -> Self {
        Self {
            is_test_reachable,
            test_referenced_exports: std::cell::OnceCell::new(),
            build_test_referenced_exports,
        }
    }

    /// The estimated coverage percentage of `f`.
    pub(super) fn coverage_pct(&self, f: &fallow_types::extract::FunctionComplexity) -> f64 {
        let referenced = self
            .test_referenced_exports
            .get_or_init(self.build_test_referenced_exports)
            .contains(f.identity_name());
        estimated_coverage_pct(referenced, self.is_test_reachable)
    }
}

/// The static coverage estimate: 85% for an export that a test imports, 40%
/// for other code in a file that tests reach, and 0% for the rest.
const fn estimated_coverage_pct(test_referenced: bool, is_test_reachable: bool) -> f64 {
    if test_referenced {
        DIRECT_TEST_COVERAGE_ESTIMATE
    } else if is_test_reachable {
        INDIRECT_TEST_COVERAGE_ESTIMATE
    } else {
        0.0
    }
}
