//! The signature fingerprints of the public exports, for the review brief.
//!
//! The query travels in the dead-code batch, so the companion reuses the
//! TypeScript Program of that batch. It is advisory evidence: its result
//! stays out of the query summaries, the semantic identity and the
//! completeness of the run, and it never adds a private-type-leak finding.

use super::queries::MAX_REQUESTED_ENTRY_POINTS;
use super::*;
use fallow_engine::programmatic::public_signature_coverage::{EntryPointSignatures, SignatureGap};
use rustc_hash::FxHashSet;
use serde::Deserialize;

/// The most items of each API-surface collection that the signature query
/// returns. The companion accepts the same bound as for a type-coupling query.
const PUBLIC_SIGNATURE_EVIDENCE_LIMIT: usize = TYPE_COUPLING_EVIDENCE_LIMIT;

/// Whether `append_query` will request a query slot for `entry_points`.
pub(super) fn wants_query(entry_points: Option<&[PathBuf]>) -> bool {
    entry_points
        .is_some_and(|points| !points.is_empty() && points.len() <= MAX_REQUESTED_ENTRY_POINTS)
}

/// Append the signature query for `entry_points` to a dead-code batch, and
/// return whether the batch now holds it.
///
/// No query is sent when the caller asked for no signatures, without an entry point, with more entry points than one
/// query accepts, or when the batch already holds the most queries that the
/// companion accepts. The run then has no signature set, and the brief does
/// not report signature changes.
pub(super) fn append_query(
    root: &Path,
    entry_points: Option<&[PathBuf]>,
    queries: &mut Vec<SemanticQuery>,
    targets: &mut BTreeMap<usize, QueryTarget>,
) -> Result<bool, TypeAwareError> {
    let Some(entry_points) = entry_points else {
        return Ok(false);
    };
    if entry_points.is_empty()
        || entry_points.len() > MAX_REQUESTED_ENTRY_POINTS
        || queries.len() >= MAX_SEMANTIC_QUERIES
    {
        return Ok(false);
    }
    let id = queries.len();
    queries.push(SemanticQuery::ApiSurface {
        id,
        entry_points: entry_points
            .iter()
            .map(|path| {
                protocol_path(root, path).map(|path| path.to_string_lossy().replace('\\', "/"))
            })
            .collect::<Result<Vec<_>, _>>()?,
        include_cycles: false,
        private_leak_candidates: Vec::new(),
        evidence_limit: Some(PUBLIC_SIGNATURE_EVIDENCE_LIMIT),
    });
    targets.insert(id, QueryTarget::PublicSignatures);
    Ok(true)
}

/// The response to a dead-code batch.
pub(super) struct SentBatch {
    /// `None` when the batch held only the signature query and the companion
    /// failed it.
    pub(super) response: Option<SemanticResponse>,
    /// Whether the companion failed the first request, so the batch went out
    /// once more without the signature query. The base snapshot cache must
    /// not keep this run, because a later run can get the signature set.
    pub(super) signatures_fell_back: bool,
}

/// Send `request`, and when it fails with the signature query, send it once
/// more without that query.
///
/// The signature query is advisory. A companion that rejects its per-query
/// evidence limit, or a response over the byte limit, must not fail the
/// dead-code refinement. The retry has no signature set, so the brief does
/// not report signature changes.
pub(super) fn send_with_fallback(
    request: &mut SemanticRequest,
    targets: &mut BTreeMap<usize, QueryTarget>,
    has_signature_query: bool,
    mut send: impl FnMut(&SemanticRequest) -> Result<SemanticResponse, TypeAwareError>,
) -> Result<SentBatch, TypeAwareError> {
    match send(request) {
        Err(_) if has_signature_query => {
            if let Some(query) = request.queries.pop() {
                targets.remove(&query.id());
            }
            let response = if request.queries.is_empty() {
                None
            } else {
                Some(send(request)?)
            };
            Ok(SentBatch {
                response,
                signatures_fell_back: true,
            })
        }
        result => result.map(|response| SentBatch {
            response: Some(response),
            signatures_fell_back: false,
        }),
    }
}

/// The signature evidence of each requested entry point, in request order,
/// or `None` when the result does not decode.
///
/// An entry point is complete when its row is complete and the result holds
/// each of its entries. A row with fewer entries than its `entry_count` lost
/// entries to the evidence limit, so it gets the reason `evidence-limit`. A
/// row that is not complete keeps the reason of the companion and names the
/// first owner project that is not ready.
pub(super) fn decode(
    query: &SemanticQuery,
    result: &SemanticQueryResponse,
    projects: &[SemanticProjectResponse],
) -> Option<Vec<EntryPointSignatures>> {
    let (rows, entries) = match decode_api_surface_data(query, result).ok()? {
        Some(data) => (data.entry_points, data.entries),
        None => (
            Vec::<ApiSurfaceEntryPointData>::deserialize(result.data.get("entry_points")?).ok()?,
            Vec::new(),
        ),
    };
    let mut signatures = vec![Vec::new(); rows.len()];
    let mut lines = vec![std::collections::BTreeMap::new(); rows.len()];
    for entry in &entries {
        let key = signature_key(entry);
        for index in &entry.entry_point_indexes {
            signatures[*index].push((key.clone(), entry.signature_fingerprint.clone()));
            lines[*index]
                .entry(key.clone())
                .or_insert(entry.exposed.line);
        }
    }
    let not_ready = projects
        .iter()
        .filter(|project| {
            matches!(
                project.status,
                TypeAwareProjectStatus::Unavailable | TypeAwareProjectStatus::Abstained
            )
        })
        .map(|project| project.config.as_str())
        .collect::<FxHashSet<_>>();
    Some(
        rows.iter()
            .zip(signatures)
            .zip(lines)
            .map(|((row, mut signatures), declaration_lines)| {
                let returned = signatures.len();
                signatures.sort_unstable();
                signatures.dedup();
                EntryPointSignatures {
                    gap: row_gap(row, returned, &not_ready),
                    bin_script: false,
                    signatures,
                    declaration_lines,
                }
            })
            .collect(),
    )
}

fn row_gap(
    row: &ApiSurfaceEntryPointData,
    returned: usize,
    not_ready: &FxHashSet<&str>,
) -> Option<SignatureGap> {
    if row.status != SemanticCompleteness::Complete {
        return Some(SignatureGap {
            reason: row
                .reason_code
                .map_or_else(|| "unknown-entry-point".to_string(), gap_reason_code),
            project: row
                .projects
                .iter()
                .find(|project| not_ready.contains(project.as_str()))
                .cloned(),
        });
    }
    (returned < row.entry_count).then(|| SignatureGap {
        reason: fallow_engine::programmatic::public_signature_coverage::EVIDENCE_LIMIT.to_string(),
        project: None,
    })
}

/// The wire code of a gap reason, for example `blocking-diagnostics`.
fn gap_reason_code(reason: SemanticGapReason) -> String {
    serde_json::to_value(reason)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_else(|| format!("{reason:?}"))
}

/// Key an entry as `<declaration path>::<exported name>`. The key of a
/// type-namespace entry ends in `:type`, so a value and a type with one name
/// keep separate keys, and a new value beside a type does not move a key.
fn signature_key(entry: &ApiSurfaceEntryData) -> String {
    let suffix = if entry.exposed.namespace == SemanticNamespace::Type {
        ":type"
    } else {
        ""
    };
    format!(
        "{}::{}{suffix}",
        entry.exposed.path.to_string_lossy().replace('\\', "/"),
        entry.exposed.exported_name
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(
        path: &str,
        name: &str,
        namespace: SemanticNamespace,
        fingerprint: &str,
        entry_point_indexes: Vec<usize>,
    ) -> ApiSurfaceEntryData {
        let symbol = SemanticSymbol {
            path: PathBuf::from(path),
            namespace,
            declaration_kind: "export".to_string(),
            exported_name: name.to_string(),
            local_name: name.to_string(),
            owner: None,
            line: 1,
            col: 0,
        };
        ApiSurfaceEntryData {
            exposed: symbol.clone(),
            origin: symbol,
            signature_fingerprint: fingerprint.to_string(),
            referenced_types: Vec::new(),
            total_referenced_type_count: 0,
            entry_point_indexes,
        }
    }

    fn api_surface_query(entry_points: &[&str]) -> SemanticQuery {
        SemanticQuery::ApiSurface {
            id: 0,
            entry_points: entry_points
                .iter()
                .map(|path| (*path).to_string())
                .collect(),
            include_cycles: false,
            private_leak_candidates: Vec::new(),
            evidence_limit: Some(PUBLIC_SIGNATURE_EVIDENCE_LIMIT),
        }
    }

    fn project_response(config: &str, status: TypeAwareProjectStatus) -> SemanticProjectResponse {
        SemanticProjectResponse {
            config: config.to_string(),
            effective_config_hash: "hash".to_string(),
            source: TypeAwareProjectSource::Auto,
            status,
            reason_code: (status == TypeAwareProjectStatus::Unavailable)
                .then_some(SemanticGapReason::BlockingDiagnostics),
            blocking_diagnostic_count: usize::from(status == TypeAwareProjectStatus::Unavailable),
            blocking_diagnostics: Vec::new(),
            unresolved_requests: None,
            source_file_count: 1,
            program_reused: false,
            program_reused_from_previous_snapshot: None,
            snapshot_revision: None,
            invalidation_kind: None,
        }
    }

    fn api_surface_response(
        status: SemanticCompleteness,
        entry_points: &[ApiSurfaceEntryPointData],
        entries: &[ApiSurfaceEntryData],
        total_entry_count: usize,
        omissions: Vec<SemanticOmission>,
    ) -> SemanticQueryResponse {
        let confirmation_complete = status != SemanticCompleteness::Unavailable
            && omissions
                .iter()
                .all(|omission| omission.reason_code == SemanticGapReason::EvidenceLimit);
        let data = serde_json::json!({
            "entry_points": entry_points.iter().map(|row| serde_json::json!({
                "path": row.path,
                "status": row.status,
                "reason_code": row.reason_code,
                "projects": row.projects,
                "entry_count": row.entry_count,
            })).collect::<Vec<_>>(),
            "exports": [],
            "total_export_count": 0,
            "entries": entries.iter().map(|item| serde_json::json!({
                "exposed": item.exposed,
                "origin": item.origin,
                "signature_fingerprint": item.signature_fingerprint,
                "referenced_types": [],
                "total_referenced_type_count": item.total_referenced_type_count,
                "entry_point_indexes": item.entry_point_indexes,
            })).collect::<Vec<_>>(),
            "total_entry_count": total_entry_count,
            "leaks": [],
            "total_leak_count": 0,
            "public_signature_edges": [],
            "total_public_signature_edge_count": 0,
            "private_leak_confirmation": {
                "requested_candidate_count": 0,
                "confirmed_candidate_ids": [],
                "confirmation_complete": confirmation_complete,
            },
        });
        SemanticQueryResponse {
            query_id: 0,
            operation: SemanticOperation::ApiSurface,
            assertion: "api-surface".to_string(),
            status,
            reason_code: None,
            evidence: Vec::new(),
            total_evidence_count: 0,
            truncated: entries.len() < total_entry_count,
            input_gaps: Vec::new(),
            omissions,
            actions: Vec::new(),
            projects: None,
            failed_projects: Vec::new(),
            data,
        }
    }

    #[test]
    fn decode_returns_complete_and_skipped_entry_points_for_a_partial_result() {
        let query = api_surface_query(&[
            "packages/core/src/index.ts",
            "packages/forms/src/index.ts",
            "packages/tool/src/main.ts",
        ]);
        let result = api_surface_response(
            SemanticCompleteness::Partial,
            &[
                ApiSurfaceEntryPointData {
                    path: "packages/core/src/index.ts".to_string(),
                    status: SemanticCompleteness::Complete,
                    reason_code: None,
                    projects: vec!["packages/core/tsconfig.json".to_string()],
                    entry_count: 2,
                },
                ApiSurfaceEntryPointData {
                    path: "packages/forms/src/index.ts".to_string(),
                    status: SemanticCompleteness::Unavailable,
                    reason_code: Some(SemanticGapReason::BlockingDiagnostics),
                    projects: vec![
                        "packages/core/tsconfig.json".to_string(),
                        "packages/forms/tsconfig.json".to_string(),
                    ],
                    entry_count: 0,
                },
                ApiSurfaceEntryPointData {
                    path: "packages/tool/src/main.ts".to_string(),
                    status: SemanticCompleteness::Unavailable,
                    reason_code: Some(SemanticGapReason::UnknownEntryPoint),
                    projects: Vec::new(),
                    entry_count: 0,
                },
            ],
            &[
                entry(
                    "packages/core/src/a.ts",
                    "Shape",
                    SemanticNamespace::Value,
                    "sha256:v",
                    vec![0],
                ),
                entry(
                    "packages/core/src/a.ts",
                    "Shape",
                    SemanticNamespace::Type,
                    "sha256:t",
                    vec![0],
                ),
            ],
            2,
            vec![SemanticOmission {
                reason_code: SemanticGapReason::BlockingDiagnostics,
                count: 1,
            }],
        );
        let projects = vec![
            project_response(
                "packages/core/tsconfig.json",
                TypeAwareProjectStatus::Complete,
            ),
            project_response(
                "packages/forms/tsconfig.json",
                TypeAwareProjectStatus::Unavailable,
            ),
        ];

        let decoded = decode(&query, &result, &projects).expect("partial result decodes");

        assert_eq!(decoded.len(), 3);
        assert_eq!(decoded[0].gap, None);
        assert_eq!(
            decoded[0].signatures,
            vec![
                (
                    "packages/core/src/a.ts::Shape".to_string(),
                    "sha256:v".to_string()
                ),
                (
                    "packages/core/src/a.ts::Shape:type".to_string(),
                    "sha256:t".to_string()
                ),
            ]
        );
        assert_eq!(
            decoded[1].gap,
            Some(SignatureGap {
                reason: "blocking-diagnostics".to_string(),
                project: Some("packages/forms/tsconfig.json".to_string()),
            })
        );
        assert_eq!(
            decoded[2].gap,
            Some(SignatureGap {
                reason: "unknown-entry-point".to_string(),
                project: None,
            })
        );
    }

    #[test]
    fn decode_skips_only_entry_points_that_lost_entries_to_the_evidence_limit() {
        let query = api_surface_query(&["packages/a/src/index.ts", "packages/b/src/index.ts"]);
        let result = api_surface_response(
            SemanticCompleteness::Partial,
            &[
                ApiSurfaceEntryPointData {
                    path: "packages/a/src/index.ts".to_string(),
                    status: SemanticCompleteness::Complete,
                    reason_code: None,
                    projects: vec!["tsconfig.json".to_string()],
                    entry_count: 1,
                },
                ApiSurfaceEntryPointData {
                    path: "packages/b/src/index.ts".to_string(),
                    status: SemanticCompleteness::Complete,
                    reason_code: None,
                    projects: vec!["tsconfig.json".to_string()],
                    entry_count: 2,
                },
            ],
            &[
                entry(
                    "packages/a/src/index.ts",
                    "a",
                    SemanticNamespace::Value,
                    "sha256:a",
                    vec![0],
                ),
                entry(
                    "packages/b/src/index.ts",
                    "b1",
                    SemanticNamespace::Value,
                    "sha256:b1",
                    vec![1],
                ),
            ],
            3,
            vec![SemanticOmission {
                reason_code: SemanticGapReason::EvidenceLimit,
                count: 1,
            }],
        );
        let projects = vec![project_response(
            "tsconfig.json",
            TypeAwareProjectStatus::Complete,
        )];

        let decoded = decode(&query, &result, &projects).expect("truncated result decodes");

        assert_eq!(decoded[0].gap, None, "a received all of its entries");
        assert_eq!(
            decoded[1].gap,
            Some(SignatureGap {
                reason: "evidence-limit".to_string(),
                project: None,
            }),
            "b lost one entry to the evidence limit"
        );
    }

    #[test]
    fn decode_counts_returned_entries_before_deduping_identical_fingerprints() {
        // Two owner projects can emit two entries with the same key and
        // fingerprint. Counting after dedup would misread the entry point as
        // truncated by the evidence limit.
        let query = api_surface_query(&["packages/vite/src/node/index.ts"]);
        let result = api_surface_response(
            SemanticCompleteness::Complete,
            &[ApiSurfaceEntryPointData {
                path: "packages/vite/src/node/index.ts".to_string(),
                status: SemanticCompleteness::Complete,
                reason_code: None,
                projects: vec![
                    "packages/vite/src/module-runner/tsconfig.json".to_string(),
                    "packages/vite/src/node/tsconfig.json".to_string(),
                ],
                entry_count: 2,
            }],
            &[
                entry(
                    "packages/vite/src/node/utils.ts",
                    "normalizePath",
                    SemanticNamespace::Value,
                    "sha256:same",
                    vec![0],
                ),
                entry(
                    "packages/vite/src/node/utils.ts",
                    "normalizePath",
                    SemanticNamespace::Value,
                    "sha256:same",
                    vec![0],
                ),
            ],
            2,
            Vec::new(),
        );
        let projects = vec![
            project_response(
                "packages/vite/src/module-runner/tsconfig.json",
                TypeAwareProjectStatus::Complete,
            ),
            project_response(
                "packages/vite/src/node/tsconfig.json",
                TypeAwareProjectStatus::Complete,
            ),
        ];

        let decoded = decode(&query, &result, &projects).expect("complete result decodes");

        assert_eq!(decoded[0].gap, None);
        assert_eq!(
            decoded[0].signatures,
            vec![(
                "packages/vite/src/node/utils.ts::normalizePath".to_string(),
                "sha256:same".to_string()
            )]
        );
        assert_eq!(
            decoded[0]
                .declaration_lines
                .get("packages/vite/src/node/utils.ts::normalizePath"),
            Some(&1),
            "the checker line of each key stays with the evidence"
        );
    }

    fn request_with(queries: Vec<SemanticQuery>) -> SemanticRequest {
        SemanticRequest {
            protocol_version: PROTOCOL_VERSION,
            operation: OPERATION,
            root: "/project".to_string(),
            projects: Vec::new(),
            evidence_limit: EVIDENCE_LIMIT,
            scope_files: None,
            queries,
        }
    }

    fn response() -> SemanticResponse {
        SemanticResponse {
            protocol_version: PROTOCOL_VERSION,
            operation: OPERATION.to_string(),
            sidecar_version: String::new(),
            backend: String::new(),
            backend_version: String::new(),
            selected_tsconfigs: Vec::new(),
            projects: Vec::new(),
            results: Vec::new(),
            phase_timings_ms: SemanticPhaseTimings {
                project_setup: 0,
                diagnostics: 0,
                semantic_queries: 0,
            },
            warnings: Vec::new(),
            elapsed_ms: 0,
        }
    }

    #[test]
    fn a_failed_signature_query_marks_the_batch_as_fallen_back() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path();
        let coupling = SemanticQuery::TypeCoupling {
            id: 0,
            entry_points: Vec::new(),
            include_cycles: false,
            evidence_limit: 1,
        };
        let mut queries = vec![coupling];
        let mut targets = BTreeMap::new();
        let entry_paths = [root.join("src/index.ts")];
        assert!(
            append_query(root, Some(&entry_paths), &mut queries, &mut targets)
                .expect("the query fits")
        );
        let mut request = request_with(queries);
        let mut sends = 0;

        let sent = send_with_fallback(&mut request, &mut targets, true, |_| {
            sends += 1;
            if sends == 1 {
                Err(TypeAwareError::from("rejected".to_string()))
            } else {
                Ok(response())
            }
        })
        .expect("the retry succeeds");

        assert!(sent.signatures_fell_back);
        assert!(sent.response.is_some());
        assert_eq!(
            request.queries.len(),
            1,
            "the retry drops the signature query"
        );
        assert!(targets.is_empty());
    }

    #[test]
    fn a_batch_that_succeeds_at_once_did_not_fall_back() {
        let mut request = request_with(Vec::new());

        let sent = send_with_fallback(&mut request, &mut BTreeMap::new(), true, |_| Ok(response()))
            .expect("the request succeeds");

        assert!(!sent.signatures_fell_back);
    }

    #[test]
    fn a_full_batch_gets_no_signature_query() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let root = directory.path();
        let filler = SemanticQuery::TypeCoupling {
            id: 0,
            entry_points: Vec::new(),
            include_cycles: false,
            evidence_limit: 1,
        };
        let mut queries = vec![filler; MAX_SEMANTIC_QUERIES];
        let mut targets = BTreeMap::new();
        let entry_paths = [root.join("src/index.ts")];

        append_query(root, Some(&entry_paths), &mut queries, &mut targets)
            .expect("a full batch is no error");

        assert_eq!(queries.len(), MAX_SEMANTIC_QUERIES);
        assert!(targets.is_empty());
    }
}
