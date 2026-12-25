use std::path::{Path, PathBuf};

use ls_types::{InitializeParams, Uri};

#[expect(
    clippy::redundant_pub_crate,
    reason = "shared by sibling LSP modules through the private path_utils module"
)]
pub(crate) fn canonicalize_for_lsp(path: &Path) -> PathBuf {
    dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Extract an absolute filesystem path from a `file:` URI.
fn workspace_root_path(uri: &Uri) -> Option<PathBuf> {
    let path = crate::document_state::file_path(uri)?;
    path.is_absolute().then_some(path)
}

/// Select the workspace root path from `initialize` parameters.
///
/// Picks the first `workspaceFolders` entry with an absolute `file://` URI,
/// falling back to a valid `file://` `rootUri`. Non-`file:` URIs, relative
/// paths, and deprecated `rootPath`-only initialization produce warnings
/// without scanning the server working directory.
#[expect(
    clippy::redundant_pub_crate,
    reason = "shared by sibling LSP modules through the private path_utils module"
)]
pub(crate) fn select_workspace_root(params: &InitializeParams) -> (Option<PathBuf>, Vec<String>) {
    let mut warnings = Vec::new();
    if let Some(folders) = params.workspace_folders.as_deref() {
        for folder in folders {
            if let Some(path) = workspace_root_path(&folder.uri) {
                return (Some(path), warnings);
            }
            warnings.push(format!(
                "Ignoring unsupported workspace folder URI `{}`: fallow requires an absolute file:// URI",
                folder.uri.as_str()
            ));
        }
    }
    #[expect(
        deprecated,
        reason = "root_uri remains a fallback for legacy LSP clients"
    )]
    if let Some(root_uri) = params.root_uri.as_ref() {
        if let Some(path) = workspace_root_path(root_uri) {
            return (Some(path), warnings);
        }
        warnings.push(format!(
            "Ignoring unsupported rootUri `{}`: fallow requires an absolute file:// URI",
            root_uri.as_str()
        ));
    }
    #[expect(
        deprecated,
        reason = "root_path is deprecated; warn when a client supplies only rootPath"
    )]
    if params
        .root_path
        .as_deref()
        .is_some_and(|path| !path.trim().is_empty())
    {
        warnings.push(
            "Ignoring deprecated rootPath initialization parameter: fallow requires workspaceFolders or rootUri with a file:// URI"
                .to_string(),
        );
    }
    (None, warnings)
}

/// The analysis root of a workspace folder of the client.
#[expect(
    clippy::redundant_pub_crate,
    reason = "shared by sibling LSP modules through the private path_utils module"
)]
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum FolderRoot {
    /// The folder does not exist (yet).
    Absent,
    /// The folder passed the root validation of the CLI. This is its real
    /// path.
    Valid(PathBuf),
    /// The root validation refused the folder, for example because a link
    /// that git tracks moves it out of its checkout.
    Refused(String),
}

/// Resolve the workspace folder `path` with the root validation of the CLI.
#[expect(
    clippy::redundant_pub_crate,
    reason = "shared by sibling LSP modules through the private path_utils module"
)]
pub(crate) fn resolve_folder(path: &Path) -> FolderRoot {
    if std::fs::symlink_metadata(path).is_err() {
        return FolderRoot::Absent;
    }
    match fallow_engine::validate::validate_root(path) {
        Ok(root) => FolderRoot::Valid(root),
        Err(message) => FolderRoot::Refused(message),
    }
}

/// Why the analysis must skip `root`, when the root now resolves to another
/// path than at initialize. A branch switch can replace the root, or a
/// directory above it, with a link. A root that does not exist is not moved.
#[expect(
    clippy::redundant_pub_crate,
    reason = "shared by sibling LSP modules through the private path_utils module"
)]
pub(crate) fn moved_root_reason(root: &Path) -> Option<String> {
    if std::fs::symlink_metadata(root).is_err() {
        return None;
    }
    match dunce::canonicalize(root) {
        Ok(resolved) if resolved == dunce::simplified(root) => None,
        Ok(resolved) => Some(format!(
            "the workspace root '{}' now resolves to '{}'; fallow skips the analysis, restart the server to analyze the new location",
            root.display(),
            resolved.display()
        )),
        Err(err) => Some(format!(
            "the workspace root '{}' cannot be resolved: {err}; fallow skips the analysis",
            root.display()
        )),
    }
}

/// Why the analysis or an edit must skip the workspace when the logical
/// workspace spelling no longer resolves to the pinned physical root.
#[expect(
    clippy::redundant_pub_crate,
    reason = "shared by sibling LSP modules through the private path_utils module"
)]
pub(crate) fn moved_alias_reason(logical: &Path, expected_physical: &Path) -> Option<String> {
    match dunce::canonicalize(logical) {
        Ok(resolved) if resolved == dunce::simplified(expected_physical) => None,
        Ok(resolved) => Some(format!(
            "the workspace root '{}' now resolves to '{}' instead of '{}'; fallow skips the analysis, restart the server to analyze the new location",
            logical.display(),
            resolved.display(),
            expected_physical.display()
        )),
        Err(err) => Some(format!(
            "the workspace root '{}' cannot be resolved: {err}; fallow skips the analysis, restart the server to analyze the new location",
            logical.display()
        )),
    }
}

#[cfg(test)]
mod spelling_tests {
    use super::*;

    /// On Windows `std::fs::canonicalize` gives a `\\?\` path. The same
    /// directory in that spelling has not moved.
    #[test]
    fn a_root_in_the_verbatim_spelling_has_not_moved() {
        let temp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        assert_eq!(moved_root_reason(&root), None);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn resolve_folder_refuses_a_folder_below_a_link_that_leaves_the_checkout() {
        let temp = tempfile::tempdir().expect("tempdir");
        let repo = temp.path().join("repo");
        std::fs::create_dir_all(&repo).expect("repo dir");
        fallow_engine::git_fixture::fixture_git(&repo, &["init", "-q", "-b", "main"]);
        let outside = temp.path().join("outside");
        std::fs::create_dir_all(outside.join("app")).expect("outside dir");
        std::os::unix::fs::symlink(&outside, repo.join("packages")).expect("link");
        fallow_engine::git_fixture::fixture_git(&repo, &["add", "packages"]);
        fallow_engine::git_fixture::fixture_git(&repo, &["commit", "-q", "-m", "link"]);

        let refused = resolve_folder(&repo.join("packages").join("app"));
        assert!(
            matches!(&refused, FolderRoot::Refused(err) if err.contains("outside the checkout")),
            "got: {refused:?}"
        );
        assert_eq!(
            resolve_folder(&repo),
            FolderRoot::Valid(dunce::canonicalize(&repo).unwrap())
        );
        assert_eq!(
            resolve_folder(&temp.path().join("absent")),
            FolderRoot::Absent
        );
    }

    #[cfg(unix)]
    #[test]
    fn moved_root_reason_reports_a_root_replaced_by_a_link() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = dunce::canonicalize(temp.path()).unwrap().join("project");
        std::fs::create_dir(&root).expect("root");
        let elsewhere = temp.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).expect("other dir");

        assert_eq!(moved_root_reason(&root), None);
        std::fs::remove_dir(&root).expect("remove root");
        assert_eq!(
            moved_root_reason(&root),
            None,
            "an absent root is not moved"
        );
        std::os::unix::fs::symlink(&elsewhere, &root).expect("link root");
        let reason = moved_root_reason(&root).expect("a moved root");
        assert!(reason.contains("now resolves to"), "got: {reason}");
    }

    #[cfg(unix)]
    #[test]
    fn moved_alias_reason_detects_retargeted_symlink() {
        let temp = tempfile::tempdir().expect("tempdir");
        let base = dunce::canonicalize(temp.path()).unwrap();
        let target_a = base.join("a");
        let target_b = base.join("b");
        let link = base.join("link");
        std::fs::create_dir(&target_a).expect("dir a");
        std::fs::create_dir(&target_b).expect("dir b");
        std::os::unix::fs::symlink(&target_a, &link).expect("link to a");

        assert_eq!(moved_alias_reason(&link, &target_a), None);

        std::fs::remove_file(&link).expect("remove link");
        std::os::unix::fs::symlink(&target_b, &link).expect("link to b");
        let reason = moved_alias_reason(&link, &target_a).expect("retargeted link");
        assert!(reason.contains("now resolves to"), "got: {reason}");
        assert!(reason.contains("restart the server"), "got: {reason}");
    }
}

#[cfg(test)]
mod root_selection_tests {
    use super::*;
    use ls_types::WorkspaceFolder;

    fn sample_abs_dir() -> PathBuf {
        if cfg!(windows) {
            PathBuf::from(r"C:\workspace")
        } else {
            PathBuf::from("/workspace")
        }
    }

    #[test]
    fn non_file_workspace_folder_falls_back_to_valid_root_uri_with_warning() {
        let valid_path = sample_abs_dir();
        let valid_uri = Uri::from_file_path(&valid_path).expect("valid file URI");
        #[expect(deprecated, reason = "test exercises root_uri fallback")]
        let params = InitializeParams {
            workspace_folders: Some(vec![WorkspaceFolder {
                uri: "untitled:workspace".parse().expect("untitled URI"),
                name: "untitled".to_string(),
            }]),
            root_uri: Some(valid_uri),
            ..Default::default()
        };

        let (selected, warnings) = select_workspace_root(&params);
        assert_eq!(selected, Some(valid_path));
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("untitled:workspace"));
    }

    #[test]
    fn non_file_root_uri_is_rejected_without_scanning_cwd() {
        #[expect(deprecated, reason = "test exercises root_uri validation")]
        let params = InitializeParams {
            root_uri: Some("untitled:workspace".parse().expect("untitled URI")),
            ..Default::default()
        };

        let (selected, warnings) = select_workspace_root(&params);
        assert_eq!(selected, None);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("untitled:workspace"));
    }

    #[test]
    fn relative_file_uri_is_rejected() {
        #[expect(deprecated, reason = "test exercises root_uri validation")]
        let params = InitializeParams {
            root_uri: Some("file:workspace".parse().expect("relative file URI")),
            ..Default::default()
        };

        let (selected, warnings) = select_workspace_root(&params);
        assert_eq!(selected, None);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("file:workspace"));
    }

    #[test]
    fn deprecated_root_path_only_init_emits_warning_without_selecting_root() {
        #[expect(deprecated, reason = "test exercises deprecated root_path warning")]
        let params = InitializeParams {
            root_path: Some(sample_abs_dir().display().to_string()),
            ..Default::default()
        };

        let (selected, warnings) = select_workspace_root(&params);
        assert_eq!(selected, None);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("rootPath"));
    }

    #[test]
    fn absent_absolute_file_uri_is_preserved_for_pending_root() {
        let missing = sample_abs_dir().join("does-not-exist-yet");
        let uri = Uri::from_file_path(&missing).expect("file URI");
        let params = InitializeParams {
            workspace_folders: Some(vec![WorkspaceFolder {
                uri,
                name: "future".to_string(),
            }]),
            ..Default::default()
        };

        let (selected, warnings) = select_workspace_root(&params);
        assert_eq!(selected, Some(missing));
        assert!(warnings.is_empty());
    }
}
