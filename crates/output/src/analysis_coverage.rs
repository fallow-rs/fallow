//! One answer to "did the analysis see everything it needed".
//!
//! The dead-code report already states each fact that limits the analysis, but
//! in more than one place: `workspace_diagnostics[]`, `_meta.type_aware` and
//! an abstention flag. [`AnalysisCoverage`] collects those facts under the root
//! `analysis_coverage`.
//!
//! The object is a view. [`AnalysisCoverage::derive`] reads facts that the
//! envelope already carries, and no finding, gate or exit code reads it back.
//!
//! `request_outcomes` is not a source. A request that was not applied gives a
//! report that is wider than requested, not an analysis that saw less.
//!
//! The value sets of `kind` and `affects` are open. A later version can add a
//! value without a new `schema_version`.

use std::collections::BTreeMap;

use fallow_types::envelope::TypeAwareMeta;
use fallow_types::semantic::SemanticCompleteness;
use fallow_types::workspace::WorkspaceDiagnostic;
use serde::Serialize;

const DEAD_CODE: &str = "dead-code";

/// Whether the analysis saw everything it needed, and what it did not see.
///
/// This object repeats facts of the same report. It does not change a finding,
/// a verdict or the exit code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AnalysisCoverage {
    /// `true` when `blind_spots` is empty.
    pub complete: bool,
    /// What the analysis did not see, one entry per `kind`. Diagnostics come
    /// first, in the order of their `kind`. Skipped analyses follow.
    pub blind_spots: Vec<BlindSpot>,
}

/// One kind of fact that limits what the analysis saw.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BlindSpot {
    /// Name of the limit. For the origin `workspace_diagnostic` it is equal to
    /// `workspace_diagnostics[].kind`. The skipped analyses are
    /// `type-aware-unavailable` (no semantic evidence), `type-aware-partial`
    /// (some semantic queries have no complete answer),
    /// `type-aware-unresolved-types` (the checker did not have some types) and
    /// `unused-load-data-keys-abstained` (the rule did not run safely). The
    /// set is open: read an unknown value as "some limit".
    pub kind: &'static str,
    /// Which class of report fact the entry comes from.
    pub origin: BlindSpotOrigin,
    /// Number of facts of this kind in the report. It is 1 for a skipped
    /// analysis.
    pub count: usize,
    /// The analyses whose result the limit can change, for example
    /// `dead-code`. The set is open.
    pub affects: Vec<&'static str>,
    /// JSON Pointer (RFC 6901) from the report root to the member that holds
    /// the detail.
    pub pointer: &'static str,
}

/// Which class of report fact a blind spot comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum BlindSpotOrigin {
    /// An entry of `workspace_diagnostics[]`: the run did not read a source
    /// file, or the diagnostic has `degrades_analysis: true`.
    WorkspaceDiagnostic,
    /// The report leaves out data that the analysis has.
    Omission,
    /// An analysis or a rule that did not run, or did not finish.
    SkippedAnalysis,
}

impl BlindSpot {
    fn new(
        kind: &'static str,
        origin: BlindSpotOrigin,
        count: usize,
        pointer: &'static str,
    ) -> Self {
        Self {
            kind,
            origin,
            count,
            affects: vec![DEAD_CODE],
            pointer,
        }
    }
}

impl AnalysisCoverage {
    /// Derive the view from the facts of a dead-code report.
    #[must_use]
    pub fn derive(
        diagnostics: &[WorkspaceDiagnostic],
        type_aware: Option<&TypeAwareMeta>,
        load_data_keys_abstained: bool,
    ) -> Self {
        let mut counts: BTreeMap<&'static str, usize> = BTreeMap::new();
        for diagnostic in diagnostics {
            if diagnostic.kind.source_never_analyzed() || diagnostic.degrades_analysis {
                *counts.entry(diagnostic.kind.id()).or_default() += 1;
            }
        }
        let mut blind_spots: Vec<BlindSpot> = counts
            .into_iter()
            .map(|(kind, count)| {
                BlindSpot::new(
                    kind,
                    BlindSpotOrigin::WorkspaceDiagnostic,
                    count,
                    "/workspace_diagnostics",
                )
            })
            .collect();
        let skipped = [
            (type_aware.and_then(type_aware_gap), "/_meta/type_aware"),
            (
                load_data_keys_abstained.then_some("unused-load-data-keys-abstained"),
                "/_meta/unused_load_data_keys_global_abstain",
            ),
        ];
        blind_spots.extend(skipped.into_iter().filter_map(|(kind, pointer)| {
            kind.map(|kind| BlindSpot::new(kind, BlindSpotOrigin::SkippedAnalysis, 1, pointer))
        }));
        Self {
            complete: blind_spots.is_empty(),
            blind_spots,
        }
    }
}

/// The gap in the evidence of a requested type-aware pass.
///
/// A pass with no identity did not run, because the companion was missing or
/// failed. A pass that had no query to send has a complete identity. The
/// identity holds the worst status of the queries, so one complete query makes
/// an unavailable identity partial evidence.
///
/// `complete` is never `true` for a report that fails `type-aware-require` or
/// has the `type-aware-unresolved-types` note.
fn type_aware_gap(meta: &TypeAwareMeta) -> Option<&'static str> {
    let has_status = |status| meta.queries.iter().any(|query| query.status == status);
    let partial = has_status(SemanticCompleteness::Partial);
    let complete = has_status(SemanticCompleteness::Complete);
    let unavailable = has_status(SemanticCompleteness::Unavailable);
    let identity = meta
        .identity
        .as_ref()
        .map_or(SemanticCompleteness::Unavailable, |identity| {
            identity.completeness
        });
    if identity == SemanticCompleteness::Unavailable && !partial && !complete {
        return Some("type-aware-unavailable");
    }
    if identity != SemanticCompleteness::Complete || partial || unavailable {
        return Some("type-aware-partial");
    }
    meta.queries
        .iter()
        .any(|query| !query.input_gaps.is_empty())
        .then_some("type-aware-unresolved-types")
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use fallow_types::semantic::SemanticAnalysisIdentity;
    use fallow_types::workspace::WorkspaceDiagnosticKind;
    use serde_json::json;

    use super::*;

    fn diagnostic(file: &str, kind: WorkspaceDiagnosticKind) -> WorkspaceDiagnostic {
        let root = Path::new("/project");
        WorkspaceDiagnostic::new(root, root.join(file), kind)
    }

    fn read_failure(file: &str) -> WorkspaceDiagnostic {
        diagnostic(
            file,
            WorkspaceDiagnosticKind::SourceReadFailure {
                error: "denied".into(),
            },
        )
    }

    fn type_aware(completeness: SemanticCompleteness) -> TypeAwareMeta {
        TypeAwareMeta {
            identity: Some(SemanticAnalysisIdentity {
                completeness,
                ..SemanticAnalysisIdentity::default()
            }),
            ..TypeAwareMeta::default()
        }
    }

    #[test]
    fn blind_spots_group_by_kind_in_an_order_that_ignores_the_input_order() {
        let mut diagnostics = vec![
            read_failure("b.ts"),
            diagnostic("skipped", WorkspaceDiagnosticKind::SkippedSourceDotdir),
            read_failure("a.ts"),
            diagnostic("", WorkspaceDiagnosticKind::BoundariesNotConfigured),
        ];
        let coverage =
            AnalysisCoverage::derive(&diagnostics, Some(&TypeAwareMeta::default()), true);
        diagnostics.reverse();
        assert_eq!(
            coverage,
            AnalysisCoverage::derive(&diagnostics, Some(&TypeAwareMeta::default()), true)
        );
        let entry = |kind: &str, origin: &str, count: usize, pointer: &str| {
            json!({
                "kind": kind, "origin": origin, "count": count,
                "affects": ["dead-code"], "pointer": pointer,
            })
        };
        assert_eq!(
            serde_json::to_value(coverage).expect("coverage JSON"),
            json!({
                "complete": false,
                "blind_spots": [
                    entry("skipped-source-dotdir", "workspace_diagnostic", 1, "/workspace_diagnostics"),
                    entry("source-read-failure", "workspace_diagnostic", 2, "/workspace_diagnostics"),
                    entry("type-aware-unavailable", "skipped_analysis", 1, "/_meta/type_aware"),
                    entry(
                        "unused-load-data-keys-abstained",
                        "skipped_analysis",
                        1,
                        "/_meta/unused_load_data_keys_global_abstain",
                    ),
                ],
            })
        );
    }

    #[test]
    fn type_aware_evidence_limits_the_coverage_only_when_it_is_incomplete() {
        for (completeness, expected) in [
            (SemanticCompleteness::Complete, None),
            (SemanticCompleteness::Partial, Some("type-aware-partial")),
            (
                SemanticCompleteness::Unavailable,
                Some("type-aware-unavailable"),
            ),
        ] {
            assert_eq!(type_aware_gap(&type_aware(completeness)), expected);
        }
        assert!(AnalysisCoverage::derive(&[], None, false).complete);
    }

    #[test]
    fn the_status_and_the_input_of_each_query_decide_the_type_aware_gap() {
        use SemanticCompleteness::{Complete, Partial, Unavailable};
        let gap = json!([{ "kind": "unresolved-module-request", "count": 1 }]);
        for (identity, queries, expected) in [
            (
                Unavailable,
                vec![(Unavailable, json!([]))],
                Some("type-aware-unavailable"),
            ),
            (
                Unavailable,
                vec![(Complete, json!([])), (Unavailable, json!([]))],
                Some("type-aware-partial"),
            ),
            (
                Complete,
                vec![(Partial, json!([]))],
                Some("type-aware-partial"),
            ),
            (
                Complete,
                vec![(Complete, gap)],
                Some("type-aware-unresolved-types"),
            ),
            (Complete, vec![(Complete, json!([]))], None),
        ] {
            let mut meta = type_aware(identity);
            meta.queries = queries
                .into_iter()
                .map(|(status, input_gaps)| {
                    serde_json::from_value(json!({
                        "query_id": 1, "capability": "symbol-use", "assertion": "references",
                        "status": status, "total_evidence_count": 0, "truncated": false,
                        "input_gaps": input_gaps,
                    }))
                    .expect("query summary")
                })
                .collect();
            assert_eq!(type_aware_gap(&meta), expected);
        }
    }
}
