//! Construction of bounded semantic requests from syntactic candidates.

use super::*;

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
}

/// The semantic queries of one dead-code batch.
///
/// `type_coupling` holds the requested entry points of the type-coupling
/// query, or `None` for no query. With an empty list, the companion finds the
/// package entry points.
pub(super) fn build_dead_code_queries(
    root: &Path,
    results: &AnalysisResults,
    entry_points: &[PathBuf],
    include_symbol_use: bool,
    include_private_type_leaks: bool,
    type_coupling: Option<&[PathBuf]>,
) -> Result<DeadCodeQueryBatch, TypeAwareError> {
    let mut queries = Vec::new();
    let mut targets = BTreeMap::new();
    let dead_code_graph_query_count =
        usize::from(include_private_type_leaks && !entry_points.is_empty());
    let unrequested_symbol_count = if include_symbol_use {
        append_symbol_use_queries(
            root,
            results,
            MAX_SEMANTIC_QUERIES.saturating_sub(dead_code_graph_query_count),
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

fn append_symbol_use_queries(
    root: &Path,
    results: &AnalysisResults,
    capacity: usize,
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
                SemanticNamespace::Value,
            ),
            framework_contracts: Vec::new(),
        });
        targets.insert(id, QueryTarget::TestOnlyExport(index));
    }

    Ok(
        results.unused_class_members.len() - class_count + results.unused_exports.len()
            - export_count
            + results.unused_types.len()
            - type_count
            + results.test_only_exports.len()
            - test_only_count,
    )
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
}
