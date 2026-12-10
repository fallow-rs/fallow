//! The signature fingerprints of the public exports, for the review brief.
//!
//! The query travels in the dead-code batch, so the companion reuses the
//! TypeScript Program of that batch. It is advisory evidence: its result
//! stays out of the query summaries, the semantic identity and the
//! completeness of the run, and it never adds a private-type-leak finding.

use super::queries::MAX_REQUESTED_ENTRY_POINTS;
use super::*;

/// The most items of each API-surface collection that the signature query
/// returns. The companion accepts the same bound as for a type-coupling query.
const PUBLIC_SIGNATURE_EVIDENCE_LIMIT: usize = TYPE_COUPLING_EVIDENCE_LIMIT;

/// Append the signature query for `entry_points` to a dead-code batch, and
/// return whether the batch now holds it.
///
/// No query is sent without an entry point, with more entry points than one
/// query accepts, or when the batch already holds the most queries that the
/// companion accepts. The run then has no signature set, and the brief does
/// not report signature changes.
pub(super) fn append_query(
    root: &Path,
    entry_points: &[PathBuf],
    queries: &mut Vec<SemanticQuery>,
    targets: &mut BTreeMap<usize, QueryTarget>,
) -> Result<bool, TypeAwareError> {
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

/// The signature fingerprint of each public export, or `None` when the
/// companion did not return the complete set.
///
/// A partial set cannot prove that the other exports kept their signature,
/// so the brief must not compare it.
pub(super) fn decode(
    query: &SemanticQuery,
    result: &SemanticQueryResponse,
) -> Option<FxHashMap<String, String>> {
    if result.status != SemanticCompleteness::Complete
        || result.truncated
        || !result.omissions.is_empty()
    {
        return None;
    }
    let data = decode_api_surface_data(query, result).ok().flatten()?;
    (data.entries.len() == data.total_entry_count).then(|| signature_map(&data.entries))
}

/// Key each entry as `<declaration path>::<exported name>`. The key of a
/// type-namespace entry ends in `:type`, so a value and a type with one name
/// keep separate keys, and a new value beside a type does not move a key.
/// One key with fingerprints from more than one project keeps all of them, so
/// a change in any project shows.
fn signature_map(entries: &[ApiSurfaceEntryData]) -> FxHashMap<String, String> {
    let mut fingerprints: BTreeMap<String, BTreeSet<&str>> = BTreeMap::new();
    for entry in entries {
        let suffix = if entry.exposed.namespace == SemanticNamespace::Type {
            ":type"
        } else {
            ""
        };
        let key = format!(
            "{}::{}{suffix}",
            entry.exposed.path.to_string_lossy().replace('\\', "/"),
            entry.exposed.exported_name
        );
        fingerprints
            .entry(key)
            .or_default()
            .insert(entry.signature_fingerprint.as_str());
    }
    fingerprints
        .into_iter()
        .map(|(key, values)| (key, values.into_iter().collect::<Vec<_>>().join(",")))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(
        path: &str,
        name: &str,
        namespace: SemanticNamespace,
        fingerprint: &str,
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
            entry_point_indexes: vec![0],
        }
    }

    #[test]
    fn a_type_that_shares_a_value_name_keeps_its_own_key() {
        let map = signature_map(&[
            entry("src/a.ts", "Shape", SemanticNamespace::Value, "sha256:v"),
            entry("src/a.ts", "Shape", SemanticNamespace::Type, "sha256:t"),
            entry("src/a.ts", "Only", SemanticNamespace::Type, "sha256:o"),
        ]);

        assert_eq!(
            map.get("src/a.ts::Shape").map(String::as_str),
            Some("sha256:v")
        );
        assert_eq!(
            map.get("src/a.ts::Shape:type").map(String::as_str),
            Some("sha256:t")
        );
        assert_eq!(
            map.get("src/a.ts::Only:type").map(String::as_str),
            Some("sha256:o")
        );
        assert_eq!(map.len(), 3);
    }

    #[test]
    fn one_export_in_two_projects_keeps_both_fingerprints() {
        let map = signature_map(&[
            entry("src/a.ts", "f", SemanticNamespace::Value, "sha256:2"),
            entry("src/a.ts", "f", SemanticNamespace::Value, "sha256:1"),
        ]);

        assert_eq!(
            map.get("src/a.ts::f").map(String::as_str),
            Some("sha256:1,sha256:2")
        );
    }

    #[test]
    fn a_new_value_beside_an_unchanged_type_is_no_signature_change() {
        let base = signature_map(&[entry(
            "src/a.ts",
            "Shape",
            SemanticNamespace::Type,
            "sha256:t",
        )]);
        let head = signature_map(&[
            entry("src/a.ts", "Shape", SemanticNamespace::Value, "sha256:v"),
            entry("src/a.ts", "Shape", SemanticNamespace::Type, "sha256:t"),
        ]);

        assert!(
            crate::review_deltas::public_api_signature_changes(Some(&head), Some(&[&base]))
                .is_empty()
        );
    }

    fn request_with(queries: Vec<SemanticQuery>) -> SemanticRequest {
        SemanticRequest {
            protocol_version: PROTOCOL_VERSION,
            operation: OPERATION,
            root: "/project".to_string(),
            projects: Vec::new(),
            evidence_limit: EVIDENCE_LIMIT,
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
        assert!(
            append_query(
                root,
                &[root.join("src/index.ts")],
                &mut queries,
                &mut targets
            )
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

        append_query(
            root,
            &[root.join("src/index.ts")],
            &mut queries,
            &mut targets,
        )
        .expect("a full batch is no error");

        assert_eq!(queries.len(), MAX_SEMANTIC_QUERIES);
        assert!(targets.is_empty());
    }
}
