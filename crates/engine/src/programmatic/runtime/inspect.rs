//! Assemble file and symbol evidence and check semantic completeness.

use fallow_output::{
    InspectEvidence, InspectEvidenceScope, InspectEvidenceSection, InspectFileIdentity,
    InspectIdentity, InspectOutput, InspectSectionStatus, InspectSymbolIdentity,
    InspectTargetDescriptor,
};
use serde_json::{Value, json};
use std::path::{Component, Path};
#[derive(Clone)]
#[doc(hidden)]
pub enum InspectTarget {
    File { file: String },
    Symbol { file: String, export_name: String },
}

#[derive(Debug)]
#[doc(hidden)]
pub struct NormalizedTarget {
    pub file: String,
    pub export_name: Option<String>,
}

impl NormalizedTarget {
    #[doc(hidden)]
    pub fn new(root: &Path, target: &InspectTarget) -> Result<Self, String> {
        match target {
            InspectTarget::File { file } => {
                require_non_empty("file", file)?;
                let file = normalize_target_file(root, file)?;
                Ok(Self {
                    file,
                    export_name: None,
                })
            }
            InspectTarget::Symbol { file, export_name } => {
                require_non_empty("symbol file", file)?;
                require_non_empty("symbol export", export_name)?;
                let file = normalize_target_file(root, file)?;
                Ok(Self {
                    file,
                    export_name: Some(export_name.clone()),
                })
            }
        }
    }

    #[doc(hidden)]
    pub fn target_descriptor(&self) -> InspectTargetDescriptor {
        match self.export_name.as_deref() {
            Some(export_name) => InspectTargetDescriptor::Symbol {
                file: self.file.clone(),
                export_name: export_name.to_string(),
            },
            None => InspectTargetDescriptor::File {
                file: self.file.clone(),
            },
        }
    }
}

#[doc(hidden)]
pub fn inspect_type_aware_completeness_failed(bundle: &InspectOutput) -> bool {
    let type_aware = bundle
        .meta
        .as_ref()
        .and_then(|meta| meta.type_aware.as_ref());
    inspect_requires_complete(type_aware)
        && (inspect_semantic_incomplete(&bundle.evidence)
            || type_aware.is_some_and(inspect_type_aware_meta_incomplete))
}

fn inspect_requires_complete(meta: Option<&fallow_types::envelope::TypeAwareMeta>) -> bool {
    meta.and_then(|meta| meta.required_completeness)
        == Some(fallow_types::semantic::SemanticCompletenessRequirement::Complete)
}

fn inspect_type_aware_meta_incomplete(meta: &fallow_types::envelope::TypeAwareMeta) -> bool {
    meta.identity.as_ref().is_some_and(|identity| {
        identity.completeness != fallow_types::semantic::SemanticCompleteness::Complete
    }) || meta
        .queries
        .iter()
        .any(|query| query.status != fallow_types::semantic::SemanticCompleteness::Complete)
}

fn inspect_semantic_incomplete(evidence: &InspectEvidence) -> bool {
    [
        evidence.semantic_trace.as_ref(),
        evidence.api_surface.as_ref(),
        evidence.symbol_impact.as_ref(),
    ]
    .into_iter()
    .flatten()
    .any(|section| {
        section.status != InspectSectionStatus::Ok
            || section
                .data
                .as_ref()
                .and_then(|value| value.get("status"))
                .and_then(Value::as_str)
                .is_some_and(|status| status != "complete")
    })
}

#[doc(hidden)]
pub struct InspectSemanticEvidence {
    pub semantic_trace: Option<InspectEvidenceSection>,
    pub api_surface: Option<InspectEvidenceSection>,
    pub symbol_impact: Option<InspectEvidenceSection>,
    pub targeted_tests: Option<InspectEvidenceSection>,
    pub type_aware: Option<fallow_types::envelope::TypeAwareMeta>,
    pub warnings: Vec<String>,
}

#[doc(hidden)]
pub fn semantic_error_sections(
    message: &str,
    required_completeness: Option<fallow_types::semantic::SemanticCompletenessRequirement>,
) -> InspectSemanticEvidence {
    let section =
        || InspectEvidenceSection::error(InspectEvidenceScope::Symbol, message.to_string());
    InspectSemanticEvidence {
        semantic_trace: Some(section()),
        api_surface: Some(section()),
        symbol_impact: Some(section()),
        targeted_tests: Some(section()),
        type_aware: Some(fallow_types::envelope::TypeAwareMeta {
            required_completeness,
            ..Default::default()
        }),
        warnings: Vec::new(),
    }
}

#[doc(hidden)]
pub struct InspectChildEvidence {
    pub dead_code: InspectEvidenceSection,
    pub duplication: InspectEvidenceSection,
    pub complexity: InspectEvidenceSection,
    pub security: InspectEvidenceSection,
    pub impact_closure: InspectEvidenceSection,
    pub churn: Option<InspectEvidenceSection>,
}

#[doc(hidden)]
pub const fn parallel_child_threads(parent_threads: usize) -> usize {
    let threads = parent_threads / 4;
    if threads == 0 { 1 } else { threads }
}

#[doc(hidden)]
pub fn join_inspect_child_evidence(
    dead_code: std::thread::ScopedJoinHandle<'_, InspectEvidenceSection>,
    duplication: std::thread::ScopedJoinHandle<'_, InspectEvidenceSection>,
    complexity: std::thread::ScopedJoinHandle<'_, InspectEvidenceSection>,
    security: std::thread::ScopedJoinHandle<'_, InspectEvidenceSection>,
    impact_closure: std::thread::ScopedJoinHandle<'_, InspectEvidenceSection>,
    churn: Option<std::thread::ScopedJoinHandle<'_, InspectEvidenceSection>>,
) -> InspectChildEvidence {
    InspectChildEvidence {
        dead_code: join_inspect_section(dead_code, InspectEvidenceScope::File),
        duplication: join_inspect_section(duplication, InspectEvidenceScope::ProjectFilteredToFile),
        complexity: join_inspect_section(complexity, InspectEvidenceScope::ProjectFilteredToFile),
        security: join_inspect_section(security, InspectEvidenceScope::File),
        impact_closure: join_inspect_section(
            impact_closure,
            InspectEvidenceScope::ProjectFilteredToFile,
        ),
        churn: join_optional_inspect_section(churn, InspectEvidenceScope::ProjectFilteredToFile),
    }
}

fn join_optional_inspect_section(
    handle: Option<std::thread::ScopedJoinHandle<'_, InspectEvidenceSection>>,
    scope: InspectEvidenceScope,
) -> Option<InspectEvidenceSection> {
    handle.map(|handle| join_inspect_section(handle, scope))
}

fn join_inspect_section(
    handle: std::thread::ScopedJoinHandle<'_, InspectEvidenceSection>,
    scope: InspectEvidenceScope,
) -> InspectEvidenceSection {
    match handle.join() {
        Ok(section) => section,
        Err(_) => {
            InspectEvidenceSection::error(scope, "inspect evidence worker panicked".to_string())
        }
    }
}

#[doc(hidden)]
pub fn churn_section_from_result(
    target_file: &str,
    result: Result<crate::health::TargetChurnOutcome, String>,
) -> InspectEvidenceSection {
    let scope = InspectEvidenceScope::ProjectFilteredToFile;
    match result {
        Ok(crate::health::TargetChurnOutcome::Found(evidence)) => InspectEvidenceSection::ok(
            scope,
            json!({
                "file": target_file,
                "matched_count": 1,
                "commits": evidence.file.commits,
                "weighted_commits": evidence.file.weighted_commits,
                "lines_added": evidence.file.lines_added,
                "lines_deleted": evidence.file.lines_deleted,
                "trend": evidence.file.trend,
                "window": evidence.since.display,
                "minimum_commits": evidence.min_commits,
                "shallow_clone": evidence.shallow_clone,
            }),
        ),
        Ok(crate::health::TargetChurnOutcome::NoQualifyingChurn {
            observed_commits,
            since,
            min_commits,
            shallow_clone,
        }) => InspectEvidenceSection::ok(
            scope,
            json!({
                "file": target_file,
                "matched_count": 0,
                "observed_commits": observed_commits,
                "window": since.display,
                "minimum_commits": min_commits,
                "shallow_clone": shallow_clone,
            }),
        ),
        Ok(crate::health::TargetChurnOutcome::Unavailable { message }) => {
            InspectEvidenceSection::unavailable(scope, message)
        }
        Err(message) => InspectEvidenceSection::error(scope, message),
    }
}

/// Derive the identity summary from the trace evidence (symbol when an export
/// trace is present, file otherwise).
#[doc(hidden)]
pub fn build_inspect_identity(
    target: &NormalizedTarget,
    trace_file: &Value,
    trace_export: Option<&Value>,
) -> InspectIdentity {
    match trace_export {
        Some(export) => InspectIdentity::Symbol(InspectSymbolIdentity {
            file: target.file.clone(),
            export_name: target.export_name.clone().unwrap_or_default(),
            file_reachable: export.get("file_reachable").cloned(),
            is_entry_point: export.get("is_entry_point").cloned(),
            is_used: export.get("is_used").cloned(),
            reason: export.get("reason").cloned(),
        }),
        None => InspectIdentity::File(InspectFileIdentity {
            file: target.file.clone(),
            is_reachable: trace_file.get("is_reachable").cloned(),
            is_entry_point: trace_file.get("is_entry_point").cloned(),
            export_count: trace_file
                .get("exports")
                .and_then(Value::as_array)
                .map(Vec::len),
            import_count: trace_file
                .get("imports_from")
                .and_then(Value::as_array)
                .map(Vec::len),
            imported_by_count: trace_file
                .get("imported_by")
                .and_then(Value::as_array)
                .map(Vec::len),
        }),
    }
}

#[doc(hidden)]
pub fn filter_path_array(value: &Value, file: &str, key: &str) -> Value {
    let matched = value
        .get(key)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter(|item| value_mentions_file(item, file))
                .cloned()
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let matched_count = matched.len();

    json!({
        key: matched,
        "matched_count": matched_count,
        "summary": value.get("summary").cloned(),
        "stats": value.get("stats").cloned(),
    })
}

fn value_mentions_file(value: &Value, file: &str) -> bool {
    match value {
        Value::String(s) => path_eq(s, file),
        Value::Array(items) => items.iter().any(|item| value_mentions_file(item, file)),
        Value::Object(map) => map.values().any(|item| value_mentions_file(item, file)),
        _ => false,
    }
}

fn path_eq(left: &str, right: &str) -> bool {
    left.replace('\\', "/") == right.replace('\\', "/")
}

fn normalize_target_file(root: &Path, file: &str) -> Result<String, String> {
    let raw = file.trim();
    let normalized_raw = raw.replace('\\', "/");
    let path = Path::new(&normalized_raw);
    let relative = if path.is_absolute() {
        let absolute = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        absolute
            .strip_prefix(root)
            .map_err(|_| {
                format!(
                    "inspect target must be inside the project root: {}",
                    absolute.display()
                )
            })?
            .to_path_buf()
    } else {
        path.to_path_buf()
    };
    let mut parts = Vec::new();
    for component in relative.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => parts.push(part.to_string_lossy().to_string()),
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!(
                    "inspect target must be a root-relative path inside the project: {raw}"
                ));
            }
        }
    }
    if parts.is_empty() {
        return Err("inspect target file must not be empty".to_string());
    }
    Ok(parts.join("/"))
}

#[doc(hidden)]
pub fn push_inspect_warnings(warnings: &mut Vec<String>, evidence: &InspectEvidence) {
    push_warning(warnings, "dead_code", &evidence.dead_code);
    push_warning(warnings, "duplication", &evidence.duplication);
    push_warning(warnings, "complexity", &evidence.complexity);
    push_warning(warnings, "security", &evidence.security);
    push_warning(warnings, "impact_closure", &evidence.impact_closure);
    if let Some(churn) = evidence.churn.as_ref() {
        push_warning(warnings, "churn", churn);
    }
}

fn push_warning(warnings: &mut Vec<String>, section: &str, evidence: &InspectEvidenceSection) {
    if !matches!(evidence.status, InspectSectionStatus::Ok)
        && let Some(message) = evidence.message.as_ref()
    {
        warnings.push(format!("{section} evidence unavailable: {message}"));
    }
}

fn require_non_empty(field: &str, value: &str) -> Result<(), String> {
    if value.trim().is_empty() {
        return Err(format!("{field} must not be empty"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    #[test]
    fn normalized_target_uses_root_relative_posix_path() {
        let root = std::env::current_dir().unwrap();
        let file = root
            .join("src")
            .join("api.ts")
            .to_string_lossy()
            .to_string();

        let target = NormalizedTarget::new(&root, &InspectTarget::File { file }).unwrap();

        assert_eq!(target.file, "src/api.ts");
    }

    #[test]
    fn normalized_target_rejects_parent_paths() {
        let root = PathBuf::from("/repo");
        let file = "../other.ts".to_string();

        let err = NormalizedTarget::new(&root, &InspectTarget::File { file }).unwrap_err();

        assert!(err.contains("inside the project"));
    }

    #[test]
    fn completeness_gate_uses_effective_metadata_requirement() {
        let mut meta = fallow_types::envelope::TypeAwareMeta {
            required_completeness: Some(
                fallow_types::semantic::SemanticCompletenessRequirement::Complete,
            ),
            ..Default::default()
        };

        assert!(inspect_requires_complete(Some(&meta)));
        meta.queries
            .push(fallow_types::semantic::SemanticQuerySummary {
                query_id: 0,
                capability: fallow_types::semantic::SemanticCapability::SymbolTrace,
                assertion: "exact symbol trace".to_string(),
                status: fallow_types::semantic::SemanticCompleteness::Partial,
                reason_code: None,
                total_evidence_count: 0,
                truncated: false,
                omissions: Vec::new(),
                actions: Vec::new(),
            });
        assert!(inspect_type_aware_meta_incomplete(&meta));
    }

    #[test]
    fn semantic_error_preserves_effective_completeness_policy() {
        let evidence = semantic_error_sections(
            "sidecar unavailable",
            Some(fallow_types::semantic::SemanticCompletenessRequirement::Complete),
        );

        assert!(inspect_requires_complete(evidence.type_aware.as_ref()));
        assert_eq!(
            evidence
                .semantic_trace
                .as_ref()
                .map(|section| section.status),
            Some(InspectSectionStatus::Error)
        );
    }

    #[test]
    fn parallel_child_threads_caps_optional_evidence_workers() {
        assert_eq!(parallel_child_threads(1), 1);
        assert_eq!(parallel_child_threads(4), 1);
        assert_eq!(parallel_child_threads(8), 2);
    }

    #[test]
    fn churn_section_distinguishes_no_history_unavailable_and_failure() {
        let since = crate::churn::parse_since("6m").unwrap();
        let no_history = churn_section_from_result(
            "src/api.ts",
            Ok(crate::health::TargetChurnOutcome::NoQualifyingChurn {
                observed_commits: Some(2),
                since,
                min_commits: 3,
                shallow_clone: false,
            }),
        );
        let unavailable = churn_section_from_result(
            "src/api.ts",
            Ok(crate::health::TargetChurnOutcome::Unavailable {
                message: "git repository unavailable".to_string(),
            }),
        );
        let failed =
            churn_section_from_result("src/api.ts", Err("git churn analysis failed".to_string()));

        assert_eq!(no_history.status, InspectSectionStatus::Ok);
        assert_eq!(no_history.data.unwrap()["matched_count"], 0);
        assert_eq!(unavailable.status, InspectSectionStatus::Unavailable);
        assert_eq!(failed.status, InspectSectionStatus::Error);
    }

    #[test]
    fn churn_worker_failure_remains_a_partial_evidence_section() {
        std::thread::scope(|scope| {
            let churn = scope
                .spawn(|| -> InspectEvidenceSection { panic!("simulated churn worker failure") });
            let section = join_optional_inspect_section(
                Some(churn),
                InspectEvidenceScope::ProjectFilteredToFile,
            )
            .expect("requested churn must retain a section");

            assert_eq!(section.status, InspectSectionStatus::Error);
            assert_eq!(
                section.message.as_deref(),
                Some("inspect evidence worker panicked")
            );
        });
    }
}
