//! Construction of bounded semantic requests from syntactic candidates.

use super::*;
use fallow_types::results::SuppressedSemanticCandidate;

pub(super) enum QueryTarget {
    ClassMember(usize),
    UnusedExport(usize),
    UnusedType(usize),
    TestOnlyExport(usize),
    SuppressedCandidate {
        group_index: usize,
        candidate_index: usize,
    },
    ApiSurface {
        unrequested_candidate_count: usize,
    },
    TypeCoupling,
    PublicSignatures,
}

/// The most entry points that the companion protocol accepts in one query.
pub(super) const MAX_REQUESTED_ENTRY_POINTS: usize = 256;

/// The project-relative wire paths of the requested type-coupling entry
/// points.
///
/// # Errors
///
/// Returns an error for more entry points than one query accepts, and for a
/// path outside `root`.
pub(super) fn type_coupling_wire_entry_points(
    root: &Path,
    entry_points: &[PathBuf],
) -> Result<Vec<String>, TypeAwareError> {
    if entry_points.len() > MAX_REQUESTED_ENTRY_POINTS {
        return Err(TypeAwareError::from(format!(
            "the type-coupling query has {} entry points, but one query accepts {MAX_REQUESTED_ENTRY_POINTS}. Select fewer files in typeAware.apiEntryPoints.",
            entry_points.len()
        )));
    }
    entry_points
        .iter()
        .map(|path| protocol_path(root, path).map(|path| path.to_string_lossy().replace('\\', "/")))
        .collect()
}

/// The capability families and entry points of one dead-code batch.
#[derive(Clone, Copy)]
pub(super) struct DeadCodeRequestScope<'a> {
    pub(super) entry_points: &'a [PathBuf],
    pub(super) include_symbol_use: bool,
    pub(super) include_private_type_leaks: bool,
    pub(super) type_coupling: Option<&'a [PathBuf]>,
    pub(super) public_signature_entry_points: Option<&'a [PathBuf]>,
    pub(super) production: bool,
    pub(super) unresolved_types: TypeAwareUnresolvedTypes,
}

/// The semantic queries of one dead-code batch.
///
/// `scope.type_coupling` holds the requested entry points of the type-coupling
/// query, or `None` for no query. With an empty list, the companion finds the
/// package entry points. When `scope.public_signature_entry_points` requests a
/// signature query, optional suppressed candidates leave one slot open so
/// `public_signatures::append_query` is never displaced.
pub(super) fn build_dead_code_queries_for_scope(
    root: &Path,
    results: &AnalysisResults,
    scope: DeadCodeRequestScope<'_>,
) -> Result<DeadCodeQueryBatch, TypeAwareError> {
    let DeadCodeRequestScope {
        entry_points,
        include_symbol_use,
        include_private_type_leaks,
        type_coupling,
        public_signature_entry_points,
        production: _,
        unresolved_types: _,
    } = scope;
    let mut queries = Vec::new();
    let mut targets = BTreeMap::new();
    let dead_code_graph_query_count =
        usize::from(include_private_type_leaks && !entry_points.is_empty());
    let reserved_optional_slots = usize::from(type_coupling.is_some())
        + usize::from(public_signatures::wants_query(
            public_signature_entry_points,
        ));
    let unrequested_symbol_count = if include_symbol_use {
        append_symbol_use_queries(
            root,
            results,
            MAX_SEMANTIC_QUERIES.saturating_sub(dead_code_graph_query_count),
            reserved_optional_slots,
            &mut queries,
            &mut targets,
        )?
    } else {
        0
    };
    if include_private_type_leaks && !entry_points.is_empty() {
        let id = queries.len();
        let unrequested_candidate_count = results
            .private_type_leaks
            .len()
            .saturating_sub(MAX_PRIVATE_LEAK_CANDIDATES);
        queries.push(SemanticQuery::ApiSurface {
            id,
            entry_points: entry_points
                .iter()
                .map(|path| protocol_path(root, path))
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .map(|path| path.to_string_lossy().replace('\\', "/"))
                .collect(),
            include_cycles: false,
            private_leak_candidates: results
                .private_type_leaks
                .iter()
                .enumerate()
                .take(MAX_PRIVATE_LEAK_CANDIDATES)
                .map(|(candidate_id, finding)| {
                    Ok(PrivateLeakCandidate {
                        id: candidate_id,
                        path: protocol_path(root, &finding.leak.path)?
                            .to_string_lossy()
                            .replace('\\', "/"),
                        export_name: finding.leak.export_name.clone(),
                        type_name: finding.leak.type_name.clone(),
                    })
                })
                .collect::<Result<Vec<_>, TypeAwareError>>()?,
            evidence_limit: None,
        });
        targets.insert(
            id,
            QueryTarget::ApiSurface {
                unrequested_candidate_count,
            },
        );
    }
    if let Some(coupling_entry_points) = type_coupling
        && queries.len() < MAX_SEMANTIC_QUERIES
    {
        let id = queries.len();
        queries.push(SemanticQuery::TypeCoupling {
            id,
            entry_points: type_coupling_wire_entry_points(root, coupling_entry_points)?,
            include_cycles: true,
            evidence_limit: TYPE_COUPLING_EVIDENCE_LIMIT,
        });
        targets.insert(id, QueryTarget::TypeCoupling);
    }
    Ok(DeadCodeQueryBatch {
        queries,
        targets,
        capacity: LocalCapacity {
            unrequested_symbol_count,
        },
    })
}

/// Convenience wrapper for tests that build a batch without public signature
/// entry points.
#[cfg(test)]
pub(super) fn build_dead_code_queries(
    root: &Path,
    results: &AnalysisResults,
    entry_points: &[PathBuf],
    include_symbol_use: bool,
    include_private_type_leaks: bool,
    type_coupling: Option<&[PathBuf]>,
) -> Result<DeadCodeQueryBatch, TypeAwareError> {
    build_dead_code_queries_for_scope(
        root,
        results,
        DeadCodeRequestScope {
            entry_points,
            include_symbol_use,
            include_private_type_leaks,
            type_coupling,
            public_signature_entry_points: None,
            production: false,
            unresolved_types: TypeAwareUnresolvedTypes::Warn,
        },
    )
}

fn append_symbol_use_queries(
    root: &Path,
    results: &AnalysisResults,
    capacity: usize,
    reserved_optional_slots: usize,
    queries: &mut Vec<SemanticQuery>,
    targets: &mut BTreeMap<usize, QueryTarget>,
) -> Result<usize, TypeAwareError> {
    let class_count = results.unused_class_members.len().min(capacity);
    for (index, finding) in results
        .unused_class_members
        .iter()
        .take(class_count)
        .enumerate()
    {
        let id = queries.len();
        queries.push(SemanticQuery::SymbolUse {
            id,
            symbol: SemanticSymbol {
                path: protocol_path(root, &finding.member.path)?,
                namespace: SemanticNamespace::Value,
                declaration_kind: member_kind_name(finding.member.kind).to_string(),
                exported_name: finding.member.member_name.clone(),
                local_name: finding.member.member_name.clone(),
                owner: Some(finding.member.parent_name.clone()),
                line: finding.member.line,
                col: finding.member.col,
            },
            framework_contracts: results
                .semantic_framework_contracts
                .iter()
                .filter(|contract| contract.members.contains(&finding.member.member_name))
                .cloned()
                .collect(),
        });
        targets.insert(id, QueryTarget::ClassMember(index));
    }

    let remaining = capacity - class_count;
    let export_count = results.unused_exports.len().min(remaining);
    for (index, finding) in results.unused_exports.iter().take(export_count).enumerate() {
        let id = queries.len();
        queries.push(SemanticQuery::SymbolUse {
            id,
            symbol: export_symbol(root, &finding.export, SemanticNamespace::Value)?,
            framework_contracts: Vec::new(),
        });
        targets.insert(id, QueryTarget::UnusedExport(index));
    }

    let remaining = remaining - export_count;
    let type_count = results.unused_types.len().min(remaining);
    for (index, finding) in results.unused_types.iter().take(type_count).enumerate() {
        let id = queries.len();
        queries.push(SemanticQuery::SymbolUse {
            id,
            symbol: export_symbol(root, &finding.export, SemanticNamespace::Type)?,
            framework_contracts: Vec::new(),
        });
        targets.insert(id, QueryTarget::UnusedType(index));
    }

    let remaining = remaining - type_count;
    let test_only_count = results.test_only_exports.len().min(remaining);
    for (index, finding) in results
        .test_only_exports
        .iter()
        .take(test_only_count)
        .enumerate()
    {
        let export = &finding.export;
        let id = queries.len();
        queries.push(SemanticQuery::SymbolUse {
            id,
            symbol: declared_export_symbol(
                protocol_path(root, &export.path)?,
                &export.export_name,
                (export.line, export.col),
                test_only_namespace(export.is_type_only),
            ),
            framework_contracts: Vec::new(),
        });
        targets.insert(id, QueryTarget::TestOnlyExport(index));
    }

    let unrequested_unsuppressed = results.unused_class_members.len() - class_count
        + results.unused_exports.len()
        - export_count
        + results.unused_types.len()
        - type_count
        + results.test_only_exports.len()
        - test_only_count;

    // Fill remaining `MAX_SEMANTIC_QUERIES` capacity with suppressed refinable
    // candidates after unsuppressed candidates, reserving slots for any
    // piggybacked type-coupling or public-signature queries and without
    // counting skipped suppressed candidates toward capacity gaps or D4 buckets.
    let remaining = (remaining - test_only_count).saturating_sub(reserved_optional_slots);
    append_suppressed_symbol_use_queries(root, results, remaining, queries, targets)?;

    Ok(unrequested_unsuppressed)
}

fn append_suppressed_symbol_use_queries(
    root: &Path,
    results: &AnalysisResults,
    mut remaining: usize,
    queries: &mut Vec<SemanticQuery>,
    targets: &mut BTreeMap<usize, QueryTarget>,
) -> Result<(), TypeAwareError> {
    if remaining == 0 || results.suppressed_semantic_groups.is_empty() {
        return Ok(());
    }
    for (group_index, group) in results.suppressed_semantic_groups.iter().enumerate() {
        if group.candidates.is_empty() || group.candidates.len() > remaining {
            continue;
        }
        for (candidate_index, candidate) in group.candidates.iter().enumerate() {
            let id = queries.len();
            queries.push(suppressed_candidate_query(root, results, id, candidate)?);
            targets.insert(
                id,
                QueryTarget::SuppressedCandidate {
                    group_index,
                    candidate_index,
                },
            );
        }
        remaining -= group.candidates.len();
        if remaining == 0 {
            break;
        }
    }
    Ok(())
}

fn suppressed_candidate_query(
    root: &Path,
    results: &AnalysisResults,
    id: usize,
    candidate: &SuppressedSemanticCandidate,
) -> Result<SemanticQuery, TypeAwareError> {
    match candidate {
        SuppressedSemanticCandidate::ClassMember(member) => Ok(SemanticQuery::SymbolUse {
            id,
            symbol: SemanticSymbol {
                path: protocol_path(root, &member.path)?,
                namespace: SemanticNamespace::Value,
                declaration_kind: member_kind_name(member.kind).to_string(),
                exported_name: member.member_name.clone(),
                local_name: member.member_name.clone(),
                owner: Some(member.parent_name.clone()),
                line: member.line,
                col: member.col,
            },
            framework_contracts: results
                .semantic_framework_contracts
                .iter()
                .filter(|contract| contract.members.contains(&member.member_name))
                .cloned()
                .collect(),
        }),
        SuppressedSemanticCandidate::UnusedExport(export) => Ok(SemanticQuery::SymbolUse {
            id,
            symbol: export_symbol(root, export, SemanticNamespace::Value)?,
            framework_contracts: Vec::new(),
        }),
        SuppressedSemanticCandidate::UnusedType(export) => Ok(SemanticQuery::SymbolUse {
            id,
            symbol: export_symbol(root, export, SemanticNamespace::Type)?,
            framework_contracts: Vec::new(),
        }),
        SuppressedSemanticCandidate::TestOnlyExport {
            path,
            export_name,
            is_type_only,
            line,
            col,
        } => Ok(SemanticQuery::SymbolUse {
            id,
            symbol: declared_export_symbol(
                protocol_path(root, path)?,
                export_name,
                (*line, *col),
                test_only_namespace(*is_type_only),
            ),
            framework_contracts: Vec::new(),
        }),
    }
}

fn test_only_namespace(is_type_only: bool) -> SemanticNamespace {
    if is_type_only {
        SemanticNamespace::Type
    } else {
        SemanticNamespace::Value
    }
}

fn export_symbol(
    root: &Path,
    export: &fallow_types::results::UnusedExport,
    namespace: SemanticNamespace,
) -> Result<SemanticSymbol, TypeAwareError> {
    Ok(declared_export_symbol(
        protocol_path(root, &export.path)?,
        &export.export_name,
        (export.line, export.col),
        namespace,
    ))
}

fn declared_export_symbol(
    path: PathBuf,
    export_name: &str,
    (line, col): (u32, u32),
    namespace: SemanticNamespace,
) -> SemanticSymbol {
    SemanticSymbol {
        path,
        namespace,
        declaration_kind: "export".to_string(),
        exported_name: export_name.to_string(),
        local_name: export_name.to_string(),
        owner: None,
        line,
        col,
    }
}

const fn member_kind_name(kind: MemberKind) -> &'static str {
    match kind {
        MemberKind::ClassMethod => "class_method",
        MemberKind::ClassProperty => "class_property",
        MemberKind::EnumMember => "enum_member",
        MemberKind::NamespaceMember => "namespace_member",
        MemberKind::StoreMember => "store_member",
        MemberKind::FrozenObjectMember => "frozen_object_member",
    }
}

pub(super) fn query_supports_guarded_fix(query: &SemanticQuery) -> bool {
    matches!(
        query,
        SemanticQuery::SymbolUse { symbol, .. } if symbol.declaration_kind == "class_method"
    )
}

#[cfg(test)]
mod tests {
    use super::{MAX_REQUESTED_ENTRY_POINTS, type_coupling_wire_entry_points};
    use std::path::PathBuf;

    /// A root that is absolute on every platform. Windows reads `/project`
    /// as relative, because it has no drive letter.
    fn project_root() -> PathBuf {
        std::env::temp_dir().join("project")
    }

    fn entry_points(root: &std::path::Path, count: usize) -> Vec<PathBuf> {
        (0..count)
            .map(|index| root.join(format!("src/m{index}.ts")))
            .collect()
    }

    #[test]
    fn wire_entry_points_are_project_relative_at_the_limit() {
        let root = project_root();
        let wire = type_coupling_wire_entry_points(
            &root,
            &entry_points(&root, MAX_REQUESTED_ENTRY_POINTS),
        )
        .expect("at the limit");

        assert_eq!(wire.len(), MAX_REQUESTED_ENTRY_POINTS);
        assert_eq!(wire[0], "src/m0.ts");
    }

    #[test]
    fn wire_entry_points_above_the_limit_fail_with_the_limit() {
        let root = project_root();
        let error = type_coupling_wire_entry_points(
            &root,
            &entry_points(&root, MAX_REQUESTED_ENTRY_POINTS + 1),
        )
        .expect_err("over the limit");

        assert!(
            error.to_string().contains("has 257 entry points"),
            "{error}"
        );
    }

    fn suppressed_capacity_fixture(
        root: &std::path::Path,
    ) -> (usize, fallow_types::results::AnalysisResults) {
        use super::MAX_SEMANTIC_QUERIES;
        use fallow_types::extract::MemberKind;
        use fallow_types::output_dead_code::UnusedTypeFinding;
        use fallow_types::results::{
            AnalysisResults, StaleSuppression, SuppressedSemanticCandidate,
            SuppressedSemanticGroup, SuppressionOrigin, UnusedExport, UnusedMember,
        };

        let make_stale = |line: u32| StaleSuppression {
            path: root.join("src/box.ts"),
            line,
            col: 0,
            origin: SuppressionOrigin::Comment {
                finding_kind: Some("unused-class-member".to_string()),
                reason: None,
                is_file_level: false,
                is_range: false,
                kind_known: true,
            },
            missing_reason: false,
            next_line_kinds: Vec::new(),
            next_line_blank: false,
            evidence: None,
            finding_id: None,
            actions: StaleSuppression::actions_for(false),
            effective_severity: None,
        };
        let make_member = |name: &str, line: u32| {
            SuppressedSemanticCandidate::ClassMember(UnusedMember {
                path: root.join("src/box.ts"),
                parent_name: "Box".to_string(),
                member_name: name.to_string(),
                kind: MemberKind::ClassMethod,
                line,
                col: 0,
            })
        };

        // Leave exactly 2 slots of MAX_SEMANTIC_QUERIES after unsuppressed candidates.
        let unsuppressed_count = MAX_SEMANTIC_QUERIES - 2;
        let unused_types = (0..unsuppressed_count)
            .map(|i| {
                UnusedTypeFinding::with_actions(UnusedExport {
                    path: root.join("src/types.ts"),
                    export_name: format!("T{i}"),
                    is_type_only: true,
                    line: (i + 1) as u32,
                    col: 0,
                    span_start: 0,
                    is_re_export: false,
                    deprecated: false,
                    deprecated_reason: None,
                })
            })
            .collect();
        let results = AnalysisResults {
            unused_types,
            suppressed_semantic_groups: vec![
                // Group 0: 3 candidates -> does not fit in remaining 2 slots, skipped without partial query.
                SuppressedSemanticGroup {
                    stale_entry: make_stale(1),
                    candidates: vec![
                        make_member("a", 2),
                        make_member("b", 3),
                        make_member("c", 4),
                    ],
                },
                // Group 1: 2 candidates -> fits exactly in remaining 2 slots.
                SuppressedSemanticGroup {
                    stale_entry: make_stale(10),
                    candidates: vec![make_member("d", 11), make_member("e", 12)],
                },
                // Group 2: 1 candidate -> overflows remaining 0 slots, skipped without capacity gap.
                SuppressedSemanticGroup {
                    stale_entry: make_stale(20),
                    candidates: vec![make_member("f", 21)],
                },
            ],
            ..AnalysisResults::default()
        };
        (unsuppressed_count, results)
    }

    #[test]
    fn unsuppressed_candidates_precede_suppressed_without_creating_capacity_gaps() {
        use super::{MAX_SEMANTIC_QUERIES, QueryTarget, build_dead_code_queries};

        let root = project_root();
        let (unsuppressed_count, results) = suppressed_capacity_fixture(&root);
        let batch =
            build_dead_code_queries(&root, &results, &[], true, false, None).expect("build batch");
        assert_eq!(batch.queries.len(), MAX_SEMANTIC_QUERIES);
        assert_eq!(
            batch.capacity.unrequested_symbol_count, 0,
            "skipped suppressed candidates must not create capacity gaps"
        );
        // All unsuppressed queries precede suppressed queries.
        assert!(matches!(
            batch.targets.get(&(unsuppressed_count - 1)),
            Some(QueryTarget::UnusedType(_))
        ));
        assert!(matches!(
            batch.targets.get(&unsuppressed_count),
            Some(QueryTarget::SuppressedCandidate {
                group_index: 1,
                candidate_index: 0,
            })
        ));
        assert!(matches!(
            batch.targets.get(&(unsuppressed_count + 1)),
            Some(QueryTarget::SuppressedCandidate {
                group_index: 1,
                candidate_index: 1,
            })
        ));
    }

    #[test]
    fn suppressed_candidates_reserve_slot_for_public_signatures() {
        use super::{MAX_SEMANTIC_QUERIES, QueryTarget};

        let root = project_root();
        let (unsuppressed_count, results) = suppressed_capacity_fixture(&root);
        let sig_entry = [root.join("src/index.ts")];
        let mut sig_batch = super::build_dead_code_queries_for_scope(
            &root,
            &results,
            super::DeadCodeRequestScope {
                entry_points: &[],
                include_symbol_use: true,
                include_private_type_leaks: false,
                type_coupling: None,
                public_signature_entry_points: Some(&sig_entry),
                production: false,
                unresolved_types: fallow_config::TypeAwareUnresolvedTypes::Warn,
            },
        )
        .expect("build batch with signature reservation");
        // Group 1 needs 2 slots, only 1 slot remains before reservation; Group 2 needs 1 slot
        // and fits in that 1 slot, leaving 1 reserved slot for public signatures.
        assert_eq!(sig_batch.queries.len(), MAX_SEMANTIC_QUERIES - 1);
        assert!(matches!(
            sig_batch.targets.get(&unsuppressed_count),
            Some(QueryTarget::SuppressedCandidate {
                group_index: 2,
                candidate_index: 0,
            })
        ));
        let appended = super::public_signatures::append_query(
            &root,
            Some(&sig_entry),
            &mut sig_batch.queries,
            &mut sig_batch.targets,
        )
        .expect("append signature query");
        assert!(
            appended,
            "public signature query must keep its reserved slot"
        );
        assert_eq!(sig_batch.queries.len(), MAX_SEMANTIC_QUERIES);
        assert!(matches!(
            sig_batch.targets.get(&(MAX_SEMANTIC_QUERIES - 1)),
            Some(QueryTarget::PublicSignatures)
        ));
    }
}
