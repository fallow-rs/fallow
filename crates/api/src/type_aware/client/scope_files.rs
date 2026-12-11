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

/// Encode a project-relative path into a lossless UTF-8 wire string using
/// forward-slash separators without rewriting literal backslashes in Unix path
/// components.
fn wire_scope_path(relative: &Path) -> Option<String> {
    let mut segments = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(segment) => segments.push(segment.to_str()?),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if segments.is_empty() {
        return None;
    }
    Some(segments.join("/"))
}

/// Resolve a reachable path to a project-relative path while verifying physical
/// containment inside `canonical_root` when the root exists on disk.
fn resolve_physical_scope_path(
    root: &Path,
    canonical_root: Option<&Path>,
    path: &Path,
) -> Result<PathBuf, ()> {
    let candidate = if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    };
    if let Some(canonical_root) = canonical_root {
        match dunce::canonicalize(&candidate) {
            Ok(canonical_path) => {
                let relative = canonical_path
                    .strip_prefix(canonical_root)
                    .map_err(|_| ())?;
                return Ok(relative.to_path_buf());
            }
            Err(_) => {
                if std::fs::symlink_metadata(&candidate)
                    .is_ok_and(|meta| meta.file_type().is_symlink())
                {
                    return Err(());
                }
                for ancestor in candidate.ancestors().skip(1) {
                    if let Ok(canonical_ancestor) = dunce::canonicalize(ancestor) {
                        if canonical_ancestor.strip_prefix(canonical_root).is_err() {
                            return Err(());
                        }
                        break;
                    }
                }
            }
        }
    }
    protocol_path(root, path).map_err(|_| ())
}

/// Build the sorted project-relative `scope_files` list for production runs.
///
/// Never silently truncates or drops an in-scope file: if any reachable file
/// resolves outside `root`, cannot be encoded losslessly as UTF-8, or exceeds
/// [`MAX_SCOPE_FILES`], returns `None` (unscoped, conservative) together with
/// a warning.
pub(super) fn build_scope_files(
    root: &Path,
    results: &AnalysisResults,
    production: bool,
) -> (Option<Vec<String>>, Vec<String>) {
    if !production {
        return (None, Vec::new());
    }
    let canonical_root = dunce::canonicalize(root).ok();
    let mut files = BTreeSet::new();
    for path in &results.semantic_reachable_files {
        let Ok(relative) = resolve_physical_scope_path(root, canonical_root.as_deref(), path)
        else {
            return (
                None,
                vec![format!(
                    "Production semantic uncertainty scoping was skipped because reachable file {} is outside the project root; all project files remain in scope.",
                    path.display()
                )],
            );
        };
        let Some(encoded) = wire_scope_path(&relative) else {
            return (
                None,
                vec![format!(
                    "Production semantic uncertainty scoping was skipped because reachable file {} cannot be encoded as a project-relative UTF-8 path; all project files remain in scope.",
                    path.display()
                )],
            );
        };
        files.insert(encoded);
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
    use crate::type_aware::transport::{TypeAwareFileChanges, TypeAwareSession};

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

    #[cfg(unix)]
    #[test]
    fn in_root_symlink_escaping_root_falls_back_to_unscoped_with_warning() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("project");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(root.join("src")).expect("create project src");
        std::fs::create_dir_all(&outside).expect("create outside dir");
        std::fs::write(root.join("src/a.ts"), "export const a = 1;\n").expect("write a");
        let outside_file = outside.join("ext.ts");
        std::fs::write(&outside_file, "export const ext = 2;\n").expect("write ext");
        let link = root.join("src/link.ts");
        std::os::unix::fs::symlink(&outside_file, &link).expect("symlink");

        let mut results = AnalysisResults::default();
        results
            .semantic_reachable_files
            .insert(root.join("src/a.ts"));
        results.semantic_reachable_files.insert(link);

        let (scope_files, warnings) = build_scope_files(&root, &results, true);
        assert!(scope_files.is_none());
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("outside the project root"));
    }

    #[cfg(unix)]
    #[test]
    fn unix_backslashes_stay_distinct_and_non_utf8_falls_back_with_warning() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let root = project_root();
        let mut results = AnalysisResults::default();
        results
            .semantic_reachable_files
            .insert(root.join("src").join(r"a\b.ts"));
        results
            .semantic_reachable_files
            .insert(root.join("src/a/b.ts"));
        results
            .semantic_reachable_files
            .insert(root.join(r"..\loader.ts"));

        let (scope_files, warnings) = build_scope_files(&root, &results, true);
        assert_eq!(
            scope_files,
            Some(vec![
                r"..\loader.ts".to_string(),
                "src/a/b.ts".to_string(),
                r"src/a\b.ts".to_string(),
            ])
        );
        assert!(warnings.is_empty());

        let mut non_utf8_results = AnalysisResults::default();
        let bad_name = OsStr::from_bytes(b"bad-\xff.ts");
        non_utf8_results
            .semantic_reachable_files
            .insert(root.join("src").join(bad_name));
        let (fallback_scope, fallback_warnings) = build_scope_files(&root, &non_utf8_results, true);
        assert!(fallback_scope.is_none());
        assert_eq!(fallback_warnings.len(), 1);
        assert!(fallback_warnings[0].contains("UTF-8"));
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

    #[test]
    fn session_request_byte_len_accounts_for_invalidate_all_restart_envelope() {
        let request = base_request(Some(vec!["src/a.ts".to_string()]));
        let estimated = TypeAwareSession::serialized_request_byte_len(&request, None)
            .expect("estimate session byte len");
        let invalidate_all = TypeAwareFileChanges {
            invalidate_all: true,
            ..TypeAwareFileChanges::default()
        };
        let retry_only =
            TypeAwareSession::serialized_request_byte_len(&request, Some(&invalidate_all))
                .expect("estimate retry byte len");
        assert_eq!(estimated, retry_only);

        let raw_request_len = serde_json::to_vec(&request).expect("raw").len();
        assert!(
            estimated >= raw_request_len + 39,
            "session estimate ({estimated}) must include envelope and invalidate_all retry overhead over raw ({raw_request_len})"
        );
    }
}
