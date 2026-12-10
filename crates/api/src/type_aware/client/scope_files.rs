//! Project-relative protocol paths and request-side scope-file bounding.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use fallow_types::results::AnalysisResults;

use super::super::transport::{MAX_REQUEST_BYTES, TypeAwareError};
use super::{SemanticRequest, SemanticRequestTransport};

/// Maximum number of scope files accepted in one semantic request.
/// Matches `MAX_PROJECT_FILES` in `tools/type-aware-sidecar/src/protocol.mjs`.
pub(super) const MAX_SCOPE_FILES: usize = 100_000;

/// Normalize a path to a project-root-relative path for the wire protocol.
pub(super) fn protocol_path(root: &Path, path: &Path) -> Result<PathBuf, TypeAwareError> {
    let root = dunce::simplified(root);
    let path = dunce::simplified(path);
    let canonical: Option<(PathBuf, PathBuf)>;
    let relative = if path.is_absolute() {
        match path.strip_prefix(root) {
            Ok(relative) => relative,
            Err(_) => {
                // Symlinked prefixes (macOS temp dirs live in /var, a symlink
                // to /private/var) make one side canonical and the other not.
                // Canonicalize both sides before concluding the path escapes
                // the project root.
                canonical = dunce::canonicalize(path)
                    .ok()
                    .zip(dunce::canonicalize(root).ok());
                canonical
                    .as_ref()
                    .and_then(|(canonical_path, canonical_root)| {
                        canonical_path.strip_prefix(canonical_root).ok()
                    })
                    .ok_or_else(|| {
                        TypeAwareError::from(format!(
                            "type-aware path {} is outside project root {}",
                            path.display(),
                            root.display()
                        ))
                    })?
            }
        }
    } else {
        path
    };
    if relative.components().any(|component| {
        matches!(
            component,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )
    }) {
        return Err(TypeAwareError::from(format!(
            "type-aware path {} is not project-relative",
            path.display()
        )));
    }
    Ok(relative.to_path_buf())
}

/// Build the sorted project-relative `scope_files` list for production runs.
///
/// Never silently truncates or drops an in-scope file: if any reachable file
/// resolves outside `root` or the list exceeds [`MAX_SCOPE_FILES`], returns
/// `None` (unscoped, conservative) together with a warning.
pub(super) fn build_scope_files(
    root: &Path,
    results: &AnalysisResults,
    production: bool,
) -> (Option<Vec<String>>, Vec<String>) {
    if !production {
        return (None, Vec::new());
    }
    let mut files = BTreeSet::new();
    for path in &results.semantic_reachable_files {
        let Ok(relative) = protocol_path(root, path) else {
            return (
                None,
                vec![format!(
                    "Production semantic uncertainty scoping was skipped because reachable file {} is outside the project root; all project files remain in scope.",
                    path.display()
                )],
            );
        };
        files.insert(relative.to_string_lossy().replace('\\', "/"));
    }
    if files.len() > MAX_SCOPE_FILES {
        return (
            None,
            vec![format!(
                "Production semantic uncertainty scoping was skipped because {} reachable files exceed the {MAX_SCOPE_FILES} file protocol limit; all project files remain in scope.",
                files.len()
            )],
        );
    }
    (Some(files.into_iter().collect()), Vec::new())
}

/// Guard `request.scope_files` against the transport's 8 MiB request limit.
///
/// Never silently truncates `scope_files`: if including the complete scope list
/// pushes the serialized payload over `MAX_REQUEST_BYTES`, clears `scope_files`
/// to `None` (unscoped, conservative) and appends a warning.
pub(super) fn guard_scope_files_request_size(
    request: &mut SemanticRequest,
    transport: &SemanticRequestTransport<'_>,
    warnings: &mut Vec<String>,
) -> Result<(), TypeAwareError> {
    if request.scope_files.is_none() {
        return Ok(());
    }
    let byte_len = transport.serialized_byte_len(request)?;
    guard_scope_files_within_limit(request, byte_len, MAX_REQUEST_BYTES, warnings);
    Ok(())
}

fn guard_scope_files_within_limit(
    request: &mut SemanticRequest,
    byte_len: usize,
    max_bytes: usize,
    warnings: &mut Vec<String>,
) {
    if request.scope_files.is_some() && byte_len > max_bytes {
        request.scope_files = None;
        warnings.push(format!(
            "Production semantic uncertainty scoping was skipped because the request ({byte_len} bytes) exceeded the {max_bytes} byte limit; all project files remain in scope."
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::type_aware::client::{EVIDENCE_LIMIT, OPERATION, PROTOCOL_VERSION};

    fn project_root() -> PathBuf {
        std::env::temp_dir().join("fallow-scope-files-root")
    }

    fn base_request(scope_files: Option<Vec<String>>) -> SemanticRequest {
        SemanticRequest {
            protocol_version: PROTOCOL_VERSION,
            operation: OPERATION,
            root: project_root().to_string_lossy().into_owned(),
            projects: vec!["tsconfig.json".to_string()],
            evidence_limit: EVIDENCE_LIMIT,
            scope_files,
            queries: Vec::new(),
        }
    }

    #[test]
    fn non_production_run_leaves_scope_files_unscoped() {
        let root = project_root();
        let mut results = AnalysisResults::default();
        results
            .semantic_reachable_files
            .insert(root.join("src/a.ts"));

        let (scope_files, warnings) = build_scope_files(&root, &results, false);
        assert!(scope_files.is_none());
        assert!(warnings.is_empty());
    }

    #[test]
    fn production_run_collects_sorted_project_relative_scope_files() {
        let root = project_root();
        let mut results = AnalysisResults::default();
        results
            .semantic_reachable_files
            .insert(root.join("src/b.ts"));
        results
            .semantic_reachable_files
            .insert(root.join("src/a.ts"));

        let (scope_files, warnings) = build_scope_files(&root, &results, true);
        assert_eq!(
            scope_files,
            Some(vec!["src/a.ts".to_string(), "src/b.ts".to_string()])
        );
        assert!(warnings.is_empty());
    }

    #[test]
    fn outside_root_reachable_file_falls_back_to_unscoped_without_dropping() {
        let root = project_root();
        let mut results = AnalysisResults::default();
        results
            .semantic_reachable_files
            .insert(root.join("src/a.ts"));
        results
            .semantic_reachable_files
            .insert(std::env::temp_dir().join("external-pkg/src/ext.ts"));

        let (scope_files, warnings) = build_scope_files(&root, &results, true);
        assert!(scope_files.is_none());
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("outside the project root"));
    }

    #[test]
    fn over_limit_request_falls_back_to_unscoped_without_truncating() {
        let mut request = base_request(Some(vec!["src/a.ts".to_string(), "src/b.ts".to_string()]));
        let byte_len = serde_json::to_vec(&request).expect("serialize").len();

        let mut ok_warnings = Vec::new();
        guard_scope_files_within_limit(&mut request, byte_len, byte_len, &mut ok_warnings);
        assert_eq!(
            request.scope_files,
            Some(vec!["src/a.ts".to_string(), "src/b.ts".to_string()])
        );
        assert!(ok_warnings.is_empty());

        let mut cap_warnings = Vec::new();
        guard_scope_files_within_limit(&mut request, byte_len, byte_len - 1, &mut cap_warnings);
        assert!(request.scope_files.is_none());
        assert_eq!(cap_warnings.len(), 1);
        assert!(cap_warnings[0].contains("exceeded the"));
    }
}
