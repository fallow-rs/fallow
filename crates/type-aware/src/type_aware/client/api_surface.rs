//! Decode and check the data of an API-surface result.

use super::*;
use serde::Deserialize;

pub(super) fn decode_api_surface(
    query: &SemanticQuery,
    result: &SemanticQueryResponse,
) -> Result<ApiSurfaceResult, TypeAwareError> {
    let Some(data) = decode_api_surface_data(query, result)? else {
        return Ok(empty_api_surface_result(result));
    };
    Ok(api_surface_result(result, data))
}

pub(super) fn decode_api_surface_data(
    query: &SemanticQuery,
    result: &SemanticQueryResponse,
) -> Result<Option<ApiSurfaceData>, TypeAwareError> {
    if result.status == SemanticCompleteness::Unavailable {
        check_unavailable_entry_points(query, result)?;
        return Ok(None);
    }
    let data: ApiSurfaceData = Deserialize::deserialize(&result.data).map_err(|error| {
        TypeAwareError::from(format!("failed to decode type-aware API surface: {error}"))
    })?;
    validate_api_surface_data(query, result, &data)?;
    Ok(Some(data))
}

fn empty_api_surface_result(result: &SemanticQueryResponse) -> ApiSurfaceResult {
    ApiSurfaceResult {
        assertion: result.assertion.clone(),
        status: result.status,
        entries: Vec::new(),
        private_type_leaks: Vec::new(),
        omissions: result.omissions.clone(),
        actions: result.actions.clone(),
    }
}

fn validate_api_surface_data(
    query: &SemanticQuery,
    result: &SemanticQueryResponse,
    data: &ApiSurfaceData,
) -> Result<(), TypeAwareError> {
    let SemanticQuery::ApiSurface {
        private_leak_candidates,
        ..
    } = query
    else {
        return Err(TypeAwareError::from(
            "type-aware API surface data was paired with a different query operation".to_string(),
        ));
    };
    let confirmed_ids = &data.private_leak_confirmation.confirmed_candidate_ids;
    let ids_are_sorted_unique = confirmed_ids.windows(2).all(|ids| ids[0] < ids[1]);
    let requested_ids = private_leak_candidates
        .iter()
        .map(|candidate| candidate.id)
        .collect::<BTreeSet<_>>();
    let unsafe_confirmation = data.private_leak_confirmation.confirmation_complete
        && (result.status == SemanticCompleteness::Unavailable
            || result
                .omissions
                .iter()
                .any(|omission| omission.reason_code != SemanticGapReason::EvidenceLimit));
    if data.total_export_count < data.exports.len()
        || data.total_entry_count < data.entries.len()
        || data.total_leak_count < data.leaks.len()
        || data.total_public_signature_edge_count < data.public_signature_edges.len()
        || data.private_leak_confirmation.requested_candidate_count != private_leak_candidates.len()
        || !ids_are_sorted_unique
        || confirmed_ids.iter().any(|id| !requested_ids.contains(id))
        || unsafe_confirmation
        || data
            .entries
            .iter()
            .any(|entry| entry.total_referenced_type_count < entry.referenced_types.len())
        || !entry_points_are_valid(query, data)
    {
        return Err(TypeAwareError::from(
            "type-aware API surface totals are smaller than their returned arrays".to_string(),
        ));
    }
    Ok(())
}

/// An unavailable result has no entry data, but it reports a row for each
/// requested entry point. Each row must be unavailable and count no entries.
fn check_unavailable_entry_points(
    query: &SemanticQuery,
    result: &SemanticQueryResponse,
) -> Result<(), TypeAwareError> {
    let rows = match result.data.get("entry_points") {
        Some(rows) => Deserialize::deserialize(rows).map_err(|error| {
            TypeAwareError::from(format!(
                "failed to decode type-aware API entry points: {error}"
            ))
        })?,
        None => Vec::new(),
    };
    let valid = rows_match_request(query, &rows)
        && rows.iter().all(|row| {
            row.is_consistent()
                && row.status == SemanticCompleteness::Unavailable
                && row.entry_count == 0
        });
    if valid {
        Ok(())
    } else {
        Err(TypeAwareError::from(
            "type-aware API surface returned invalid entry point rows".to_string(),
        ))
    }
}

/// A query with entry points gets one row for each of them, in request
/// order. The paths match after [`normalized_path`].
fn rows_match_request(query: &SemanticQuery, rows: &[ApiSurfaceEntryPointData]) -> bool {
    let SemanticQuery::ApiSurface { entry_points, .. } = query else {
        return false;
    };
    entry_points.is_empty()
        || (rows.len() == entry_points.len()
            && rows
                .iter()
                .zip(entry_points)
                .all(|(row, path)| normalized_path(&row.path) == normalized_path(path)))
}

/// A root-relative path without `.` segments and empty segments, so
/// `./src/a.ts` and `src//a.ts` both give `src/a.ts`.
fn normalized_path(path: &str) -> String {
    path.split('/')
        .filter(|segment| !segment.is_empty() && *segment != ".")
        .collect::<Vec<_>>()
        .join("/")
}

/// The rows match the request, and each entry names at least one known row
/// in sorted order without duplicates. An unavailable row has no entries. A
/// result with all its entries returns exactly `entry_count` entries for each
/// row. A truncated result returns at most `entry_count` entries for a row.
fn entry_points_are_valid(query: &SemanticQuery, data: &ApiSurfaceData) -> bool {
    let untruncated = data.entries.len() == data.total_entry_count;
    let count = data.entry_points.len();
    let mut returned = vec![0_usize; count];
    let indexes_are_valid = data.entries.iter().all(|entry| {
        let indexes = &entry.entry_point_indexes;
        let valid = !indexes.is_empty()
            && indexes.windows(2).all(|pair| pair[0] < pair[1])
            && indexes.iter().all(|index| *index < count);
        if valid {
            for index in indexes {
                returned[*index] += 1;
            }
        }
        valid
    });
    indexes_are_valid
        && rows_match_request(query, &data.entry_points)
        && data
            .entry_points
            .iter()
            .zip(returned)
            .all(|(row, returned)| {
                let count_matches = if untruncated {
                    returned == row.entry_count
                } else {
                    returned <= row.entry_count
                };
                row.is_consistent()
                    && count_matches
                    && (returned == 0 || row.status != SemanticCompleteness::Unavailable)
                    && row.entry_count <= data.total_entry_count
            })
}

fn api_surface_result(result: &SemanticQueryResponse, data: ApiSurfaceData) -> ApiSurfaceResult {
    let semantic_leaks = data
        .leaks
        .iter()
        .map(|leak| SemanticPrivateTypeLeak {
            exposed: leak.exposed_symbol.clone(),
            private_declaration: leak.private_declaration.clone(),
            relation: leak.relation.clone(),
            diagnostic_code: None,
        })
        .collect::<Vec<_>>();
    let entries = data
        .entries
        .into_iter()
        .map(|entry| ApiSurfaceEntry {
            exposed: entry.exposed,
            origin: entry.origin,
            signature_fingerprint: entry.signature_fingerprint,
            referenced_types: entry
                .referenced_types
                .into_iter()
                .map(|reference| PublicTypeReference {
                    declaration: reference.declaration,
                    relation: reference.relation,
                })
                .collect(),
        })
        .collect();
    ApiSurfaceResult {
        assertion: result.assertion.clone(),
        status: result.status,
        entries,
        private_type_leaks: semantic_leaks,
        omissions: result.omissions.clone(),
        actions: result.actions.clone(),
    }
}

impl ApiSurfaceEntryPointData {
    /// A complete entry point has no reason and an incomplete one has a
    /// reason. An entry point without an owner project is unavailable with
    /// `unknown-entry-point`.
    fn is_consistent(&self) -> bool {
        let unowned = self.status == SemanticCompleteness::Unavailable
            && self.reason_code == Some(SemanticGapReason::UnknownEntryPoint);
        is_root_relative(&self.path)
            && (self.status == SemanticCompleteness::Complete) == self.reason_code.is_none()
            && (!self.projects.is_empty() || unowned)
            && self.projects.windows(2).all(|pair| pair[0] < pair[1])
    }
}

#[cfg(test)]
pub(super) fn apply_api_surface(
    root: &Path,
    results: &mut AnalysisResults,
    query: &SemanticQuery,
    result: &SemanticQueryResponse,
) -> Result<ApiSurfaceResult, TypeAwareError> {
    let (surface, mutation) = plan_api_surface(root, query, result)?;
    apply_api_surface_mutation(results, mutation);
    Ok(surface)
}

pub(super) fn plan_api_surface(
    root: &Path,
    query: &SemanticQuery,
    result: &SemanticQueryResponse,
) -> Result<(ApiSurfaceResult, ApiSurfaceMutation), TypeAwareError> {
    let Some(data) = decode_api_surface_data(query, result)? else {
        return Ok((
            empty_api_surface_result(result),
            ApiSurfaceMutation::default(),
        ));
    };
    let surface = api_surface_result(result, data.clone());
    let retention = data
        .private_leak_confirmation
        .confirmation_complete
        .then(|| PrivateLeakRetention {
            requested_candidate_count: data.private_leak_confirmation.requested_candidate_count,
            confirmed_candidate_ids: data
                .private_leak_confirmation
                .confirmed_candidate_ids
                .iter()
                .copied()
                .collect(),
        });
    let upserts = data
        .leaks
        .iter()
        .zip(&surface.private_type_leaks)
        .map(|(wire, semantic)| PrivateLeakUpsert {
            evidence_path: root.join(&wire.evidence.path),
            export_name: wire.exposed_symbol.exported_name.clone(),
            type_name: wire.private_declaration.local_name.clone(),
            line: wire.evidence.line,
            col: wire.evidence.col,
            semantic: semantic.clone(),
        })
        .collect();
    Ok((surface, ApiSurfaceMutation { retention, upserts }))
}

pub(super) fn apply_api_surface_mutation(
    results: &mut AnalysisResults,
    mutation: ApiSurfaceMutation,
) {
    if let Some(retention) = mutation.retention {
        let mut candidate_id = 0_usize;
        results.private_type_leaks.retain(|_| {
            let keep = candidate_id >= retention.requested_candidate_count
                || retention.confirmed_candidate_ids.contains(&candidate_id);
            candidate_id += 1;
            keep
        });
    }
    for upsert in mutation.upserts {
        attach_or_add_private_type_leak(results, upsert);
    }
}

fn attach_or_add_private_type_leak(results: &mut AnalysisResults, upsert: PrivateLeakUpsert) {
    if let Some(existing) = results.private_type_leaks.iter_mut().find(|finding| {
        finding.leak.path == upsert.evidence_path
            && finding.leak.export_name == upsert.export_name
            && finding.leak.type_name == upsert.type_name
    }) {
        existing.leak.semantic = Some(upsert.semantic);
        return;
    }
    results
        .private_type_leaks
        .push(PrivateTypeLeakFinding::with_actions(PrivateTypeLeak {
            path: upsert.evidence_path,
            export_name: upsert.export_name,
            type_name: upsert.type_name,
            line: upsert.line,
            col: upsert.col,
            span_start: 0,
            semantic: Some(upsert.semantic),
        }));
}

/// True for a relative path with `/` separators that stays below the root.
///
/// The companion sends root-relative paths with `/`. So the check refuses
/// only an absolute path and a `..` segment. An absolute path starts with `/`
/// or `\`, or with a drive letter, a colon and a separator (`C:/x`). A colon
/// or a backslash elsewhere is a valid file name character outside Windows,
/// so `a:v1.ts` passes.
fn is_root_relative(file: &str) -> bool {
    let absolute = file.starts_with(['/', '\\'])
        || matches!(
            file.as_bytes(),
            [letter, b':', b'/' | b'\\', ..] if letter.is_ascii_alphabetic()
        );
    !file.is_empty() && !absolute && file.split('/').all(|segment| segment != "..")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use tempfile::tempdir;

    use super::super::tests::{complete_result, private_leak};
    use super::*;

    #[test]
    fn rejects_invalid_private_leak_confirmation_ids_and_counts() {
        let query = SemanticQuery::ApiSurface {
            id: 0,
            entry_points: Vec::new(),
            include_cycles: false,
            private_leak_candidates: vec![
                PrivateLeakCandidate {
                    id: 2,
                    path: "src/api.ts".to_string(),
                    export_name: "first".to_string(),
                    type_name: "First".to_string(),
                },
                PrivateLeakCandidate {
                    id: 7,
                    path: "src/api.ts".to_string(),
                    export_name: "second".to_string(),
                    type_name: "Second".to_string(),
                },
            ],
            evidence_limit: None,
        };
        let decode = |confirmation| {
            serde_json::from_value::<ApiSurfaceData>(json!({
                "entry_points": [],
                "exports": [],
                "total_export_count": 0,
                "entries": [],
                "total_entry_count": 0,
                "leaks": [],
                "private_leak_confirmation": confirmation,
                "total_leak_count": 0,
                "public_signature_edges": [],
                "total_public_signature_edge_count": 0
            }))
            .expect("API surface data")
        };
        let result = complete_result(0, SemanticOperation::ApiSurface);

        assert!(
            validate_api_surface_data(
                &query,
                &result,
                &decode(json!({
                    "requested_candidate_count": 2,
                    "confirmation_complete": true,
                    "confirmed_candidate_ids": [2, 7]
                })),
            )
            .is_ok()
        );
        for confirmation in [
            json!({
                "requested_candidate_count": 1,
                "confirmation_complete": true,
                "confirmed_candidate_ids": [2]
            }),
            json!({
                "requested_candidate_count": 2,
                "confirmation_complete": true,
                "confirmed_candidate_ids": [7, 2]
            }),
            json!({
                "requested_candidate_count": 2,
                "confirmation_complete": true,
                "confirmed_candidate_ids": [2, 2]
            }),
            json!({
                "requested_candidate_count": 2,
                "confirmation_complete": true,
                "confirmed_candidate_ids": [99]
            }),
        ] {
            assert!(validate_api_surface_data(&query, &result, &decode(confirmation)).is_err());
        }
    }

    fn entry_point_query(paths: &[&str]) -> SemanticQuery {
        SemanticQuery::ApiSurface {
            id: 0,
            entry_points: paths.iter().map(ToString::to_string).collect(),
            include_cycles: false,
            private_leak_candidates: Vec::new(),
            evidence_limit: None,
        }
    }

    fn entry_point_row(path: &str) -> serde_json::Value {
        json!({
            "path": path,
            "status": "complete",
            "reason_code": null,
            "projects": ["tsconfig.json"],
            "entry_count": 1
        })
    }

    /// API-surface data with `rows` and one entry for each index list of
    /// `memberships`. `total` is the entry count before the evidence limit.
    fn entry_point_data(
        rows: &serde_json::Value,
        memberships: &serde_json::Value,
        total: usize,
    ) -> ApiSurfaceData {
        let entries = memberships
            .as_array()
            .expect("membership lists")
            .iter()
            .enumerate()
            .map(|(index, indexes)| {
                let symbol = json!({
                    "path": "src/index.ts",
                    "namespace": "value",
                    "declaration_kind": "function",
                    "exported_name": format!("run{index}"),
                    "local_name": format!("run{index}"),
                    "line": 1,
                    "col": 0
                });
                json!({
                    "exposed": symbol,
                    "origin": symbol,
                    "signature_fingerprint": "sha256:a",
                    "referenced_types": [],
                    "total_referenced_type_count": 0,
                    "entry_point_indexes": indexes
                })
            })
            .collect::<Vec<_>>();
        serde_json::from_value(json!({
            "entry_points": rows,
            "exports": [],
            "total_export_count": 0,
            "entries": entries,
            "total_entry_count": total,
            "leaks": [],
            "private_leak_confirmation": {
                "requested_candidate_count": 0,
                "confirmation_complete": true,
                "confirmed_candidate_ids": []
            },
            "total_leak_count": 0,
            "public_signature_edges": [],
            "total_public_signature_edge_count": 0
        }))
        .expect("API surface data")
    }

    #[test]
    fn rejects_entry_point_data_that_breaks_its_rules() {
        let query = entry_point_query(&["src/index.ts"]);
        let pair = entry_point_query(&["src/a.ts", "src/b.ts"]);
        let result = complete_result(0, SemanticOperation::ApiSurface);
        let row = entry_point_row("src/index.ts");
        let valid = |query: &SemanticQuery, data: &ApiSurfaceData| {
            validate_api_surface_data(query, &result, data).is_ok()
        };
        let counted = |path: &str, count: usize| {
            let mut row = entry_point_row(path);
            row["entry_count"] = json!(count);
            row
        };

        assert!(valid(
            &query,
            &entry_point_data(&json!([row]), &json!([[0]]), 1)
        ));
        // A colon is a valid file name character outside Windows.
        for path in ["src/api:v1.ts", "a:v1.ts"] {
            assert!(
                valid(
                    &entry_point_query(&[path]),
                    &entry_point_data(&json!([entry_point_row(path)]), &json!([[0]]), 1),
                ),
                "{path}"
            );
        }
        // The request and the row name one file in two forms.
        assert!(valid(
            &entry_point_query(&["./src/index.ts"]),
            &entry_point_data(&json!([row]), &json!([[0]]), 1),
        ));
        // A truncated result returns at most `entry_count` entries for a row.
        assert!(valid(
            &pair,
            &entry_point_data(
                &json!([counted("src/a.ts", 2), counted("src/b.ts", 1)]),
                &json!([[0], [1]]),
                3,
            ),
        ));
        let unowned = json!({
            "path": "src/index.ts",
            "status": "unavailable",
            "reason_code": "unknown-entry-point",
            "projects": [],
            "entry_count": 1
        });
        let mut invalid = vec![
            (&query, entry_point_data(&json!([]), &json!([[]]), 1)),
            (&query, entry_point_data(&json!([row]), &json!([[]]), 1)),
            (&query, entry_point_data(&json!([row]), &json!([[1]]), 1)),
            (&query, entry_point_data(&json!([row]), &json!([[0, 0]]), 1)),
            (
                &query,
                entry_point_data(&json!([entry_point_row("src/other.ts")]), &json!([[0]]), 1),
            ),
            // An untruncated result returns exactly `entry_count` entries.
            (
                &pair,
                entry_point_data(
                    &json!([counted("src/a.ts", 2), counted("src/b.ts", 1)]),
                    &json!([[0], [1]]),
                    2,
                ),
            ),
            // An unavailable row has no entries.
            (
                &query,
                entry_point_data(&json!([unowned]), &json!([[0]]), 1),
            ),
        ];
        for (field, value) in [
            ("reason_code", json!("blocking-diagnostics")),
            ("projects", json!([])),
            ("projects", json!(["b/tsconfig.json", "a/tsconfig.json"])),
            ("entry_count", json!(2)),
            ("entry_count", json!(0)),
        ] {
            let mut entry_point = row.clone();
            entry_point[field] = value;
            invalid.push((
                &query,
                entry_point_data(&json!([entry_point]), &json!([[0]]), 1),
            ));
        }
        for (query, data) in invalid {
            assert!(!valid(query, &data), "{:?}", data.entry_points);
        }
    }

    #[test]
    fn root_relative_paths_refuse_only_absolute_and_parent_paths() {
        for file in [
            "packages/a/src/index.ts",
            "a:v1.ts",
            "c:x.ts",
            "a\\b.ts",
            "./a.ts",
        ] {
            assert!(is_root_relative(file), "{file}");
        }
        for file in [
            "",
            "/abs.ts",
            "\\abs.ts",
            "C:/x.ts",
            "C:\\x.ts",
            "../up.ts",
            "a/../b.ts",
        ] {
            assert!(!is_root_relative(file), "{file}");
        }
    }

    #[test]
    fn checks_the_entry_point_rows_of_an_unavailable_result() {
        let query = entry_point_query(&["src/index.ts"]);
        let mut result = complete_result(0, SemanticOperation::ApiSurface);
        result.status = SemanticCompleteness::Unavailable;
        result.reason_code = Some(SemanticGapReason::UnknownEntryPoint);
        let unknown = json!({
            "path": "src/index.ts",
            "status": "unavailable",
            "reason_code": "unknown-entry-point",
            "projects": [],
            "entry_count": 0
        });
        let decode = |query: &SemanticQuery, data: serde_json::Value| {
            let mut result = result.clone();
            result.data = data;
            decode_api_surface_data(query, &result)
        };

        assert!(matches!(
            decode(&query, json!({ "entry_points": [unknown] })),
            Ok(None)
        ));
        // A query without entry points needs no rows.
        assert!(matches!(
            decode(&entry_point_query(&[]), json!({})),
            Ok(None)
        ));
        let mut outside = unknown;
        outside["path"] = json!("../outside.ts");
        for data in [
            // A query with entry points needs the rows.
            json!({}),
            json!({ "entry_points": [] }),
            json!({ "entry_points": [outside] }),
            json!({ "entry_points": [entry_point_row("src/index.ts")] }),
        ] {
            assert!(decode(&query, data).is_err());
        }
    }

    #[test]
    fn diagnostically_partial_api_surface_retains_syntactic_private_leak_guesses() {
        let directory = tempdir().expect("temporary directory");
        let root = directory.path();
        let mut results = AnalysisResults::default();
        results.private_type_leaks.push(private_leak(
            root.join("src/api.ts"),
            "InternalConfig",
            "ConfigOptions",
        ));
        let result = SemanticQueryResponse {
            query_id: 0,
            operation: SemanticOperation::ApiSurface,
            assertion: "no-leak-confirmed".to_string(),
            status: SemanticCompleteness::Partial,
            reason_code: Some(SemanticGapReason::BlockingDiagnostics),
            actions: vec!["Repair diagnostics.".to_string()],
            evidence: Vec::new(),
            total_evidence_count: 0,
            truncated: false,
            input_gaps: Vec::new(),
            omissions: vec![SemanticOmission {
                reason_code: SemanticGapReason::BlockingDiagnostics,
                count: 1,
            }],
            projects: None,
            failed_projects: Vec::new(),
            data: json!({
                "entry_points": [],
                "exports": [],
                "total_export_count": 0,
                "entries": [],
                "total_entry_count": 0,
                "leaks": [],
                "private_leak_confirmation": {
                    "requested_candidate_count": 1,
                    "confirmation_complete": false,
                    "confirmed_candidate_ids": []
                },
                "total_leak_count": 0,
                "public_signature_edges": [],
                "total_public_signature_edge_count": 0
            }),
        };
        let query = SemanticQuery::ApiSurface {
            id: 0,
            entry_points: Vec::new(),
            include_cycles: false,
            private_leak_candidates: vec![PrivateLeakCandidate {
                id: 0,
                path: "src/api.ts".to_string(),
                export_name: "InternalConfig".to_string(),
                type_name: "ConfigOptions".to_string(),
            }],
            evidence_limit: None,
        };

        let mut unsafe_result = result.clone();
        unsafe_result.data["private_leak_confirmation"]["confirmation_complete"] =
            serde_json::Value::Bool(true);
        assert!(apply_api_surface(root, &mut results, &query, &unsafe_result).is_err());
        assert_eq!(results.private_type_leaks.len(), 1);

        apply_api_surface(root, &mut results, &query, &result).expect("valid API surface");

        assert_eq!(results.private_type_leaks.len(), 1);
        assert!(results.private_type_leaks[0].leak.semantic.is_none());
    }
}
