use std::path::Path;

pub(super) use fallow_engine::fix_plan::{
    EncodingError, EncodingMetadata, bytes_with_optional_bom, classify_source,
};

/// Read a source file, validate it is within the project root, strip an
/// optional UTF-8 BOM, detect line endings, and reject mixed CRLF/LF
/// content.
///
/// Returns:
/// - `Ok(Some((content_post_bom, metadata)))` on success.
/// - `Ok(None)` when the path is outside the project root, resolves into a
///   `.git` or `node_modules` directory below it, or is unreadable
///   (existing skip-with-warn semantics preserved).
/// - `Err(EncodingError::MixedLineEndings { .. })` when the file mixes CRLF
///   and bare-LF line endings or has a bare CR line ending; the caller translates this into a per-file
///   skip with a clear remediation message.
pub(super) fn read_source(
    root: &Path,
    path: &Path,
) -> Result<Option<(String, EncodingMetadata)>, EncodingError> {
    let Ok(canonical_root) = std::fs::canonicalize(root) else {
        tracing::warn!(root = %root.display(), "Skipping fix because project root cannot be resolved");
        return Ok(None);
    };
    let Ok(canonical_path) = std::fs::canonicalize(path) else {
        return Ok(None);
    };
    if !canonical_path.starts_with(&canonical_root) {
        tracing::warn!(path = %path.display(), "Skipping fix for path outside project root");
        return Ok(None);
    }
    if fallow_types::path_guard::is_protected_link_target(&canonical_root, &canonical_path) {
        tracing::warn!(
            path = %path.display(),
            "Skipping fix for path that resolves into a .git or node_modules directory"
        );
        return Ok(None);
    }
    let Ok(raw) = std::fs::read_to_string(canonical_path) else {
        return Ok(None);
    };
    classify_source(&raw).map(|(content, metadata)| Some((content, metadata)))
}

#[cfg(test)]
pub(super) use fallow_config::atomic_write;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_overwrites_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.ts");
        std::fs::write(&path, "old content").unwrap();
        atomic_write(&path, b"new content").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new content");
    }

    #[test]
    fn atomic_write_no_leftover_temp_on_success() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.ts");
        atomic_write(&path, b"data").unwrap();
        let entries: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].file_name(), "test.ts");
    }

    #[test]
    fn atomic_write_to_nonexistent_dir_fails() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nonexistent_dir").join("file.ts");
        let result = atomic_write(&path, b"content");
        assert!(result.is_err());
    }

    #[test]
    fn read_source_returns_none_for_path_outside_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir_all(&root).unwrap();
        let outside = dir.path().join("outside.ts");
        std::fs::write(&outside, "content").unwrap();

        let result = read_source(&root, &outside).unwrap();
        assert!(result.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn read_source_returns_none_for_symlink_target_outside_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let outside = dir.path().join("outside.ts");
        let link = root.join("link.ts");
        std::fs::write(&outside, "private content").unwrap();
        std::os::unix::fs::symlink(&outside, &link).unwrap();

        let result = read_source(&root, &link).unwrap();
        assert!(result.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn read_source_returns_none_for_symlink_target_in_the_git_dir() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        let link = root.join("head.ts");
        std::os::unix::fs::symlink(root.join(".git/HEAD"), &link).unwrap();

        let result = read_source(&root, &link).unwrap();
        assert!(result.is_none());
    }

    /// A worktree of a bare repository lies inside the common Git directory.
    /// Its own files stay readable, and a link into the Git directory is
    /// still refused.
    #[cfg(unix)]
    #[test]
    fn read_source_reads_a_file_of_a_worktree_inside_a_bare_repository() {
        let dir = tempfile::tempdir().unwrap();
        let bare = dir.path().join("proj.git");
        let linked = bare.join("worktrees/main");
        std::fs::create_dir_all(&linked).unwrap();
        std::fs::create_dir_all(bare.join("hooks")).unwrap();
        std::fs::write(linked.join("commondir"), "../..\n").unwrap();
        let root = bare.join("main");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join(".git"), format!("gitdir: {}\n", linked.display())).unwrap();
        let file = root.join("src/a.ts");
        std::fs::write(&file, "export const a = 1;\n").unwrap();
        std::fs::write(bare.join("hooks/pre-commit"), "keep").unwrap();
        let link = root.join("src/hook.ts");
        std::os::unix::fs::symlink(bare.join("hooks/pre-commit"), &link).unwrap();

        assert!(read_source(&root, &file).unwrap().is_some());
        assert!(read_source(&root, &link).unwrap().is_none());
    }

    #[test]
    fn read_source_returns_none_for_nonexistent_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let missing = root.join("missing.ts");

        let result = read_source(root, &missing).unwrap();
        assert!(result.is_none());
    }

    #[test]
    fn read_source_detects_lf_line_ending() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let file = root.join("lf.ts");
        std::fs::write(&file, "line1\nline2\n").unwrap();

        let (content, meta) = read_source(root, &file).unwrap().unwrap();
        assert_eq!(meta.line_ending, "\n");
        assert!(!meta.had_bom);
        assert_eq!(content, "line1\nline2\n");
    }

    #[test]
    fn read_source_detects_crlf_line_ending() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let file = root.join("crlf.ts");
        std::fs::write(&file, "line1\r\nline2\r\n").unwrap();

        let (content, meta) = read_source(root, &file).unwrap().unwrap();
        assert_eq!(meta.line_ending, "\r\n");
        assert!(!meta.had_bom);
        assert_eq!(content, "line1\r\nline2\r\n");
    }

    #[test]
    fn read_source_empty_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let file = root.join("empty.ts");
        std::fs::write(&file, "").unwrap();

        let (content, meta) = read_source(root, &file).unwrap().unwrap();
        assert_eq!(content, "");
        assert_eq!(meta.line_ending, "\n");
        assert!(!meta.had_bom);
    }

    #[test]
    fn read_source_strips_utf8_bom_and_flags_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let file = root.join("bom.ts");
        std::fs::write(&file, "\u{FEFF}export const x = 1;\nexport const y = 2;\n").unwrap();

        let (content, meta) = read_source(root, &file).unwrap().unwrap();
        assert!(meta.had_bom, "BOM presence must be flagged on metadata");
        assert!(
            !content.starts_with('\u{FEFF}'),
            "returned content must have the BOM stripped",
        );
        assert_eq!(content, "export const x = 1;\nexport const y = 2;\n");
        assert_eq!(meta.line_ending, "\n");
    }

    #[test]
    fn read_source_detects_mixed_crlf_lf_and_returns_err() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let file = root.join("mixed.ts");
        std::fs::write(
            &file,
            "export const a = 1;\r\nexport const b = 2;\nexport const c = 3;\r\n",
        )
        .unwrap();

        let err = read_source(root, &file).unwrap_err();
        match err {
            EncodingError::MixedLineEndings {
                crlf_count,
                lf_only_count,
                lone_cr_count,
            } => {
                assert_eq!(crlf_count, 2, "two CRLF lines");
                assert_eq!(lf_only_count, 1, "one bare-LF line");
                assert_eq!(lone_cr_count, 0, "no bare CR");
            }
        }
    }

    #[test]
    fn read_source_mixed_with_bom_is_still_mixed_after_strip() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let file = root.join("bom-mixed.ts");
        std::fs::write(&file, "\u{FEFF}a\r\nb\nc\r\n").unwrap();

        let err = read_source(root, &file).unwrap_err();
        assert!(matches!(err, EncodingError::MixedLineEndings { .. }));
    }

    /// The fixers split lines on `\n` only. A bare CR does not end a line for
    /// them, but it ends a line for the parser, so the edit offsets would be
    /// wrong. The file is refused like a mixed CRLF and LF file.
    #[test]
    fn classify_source_refuses_a_bare_carriage_return_line_ending() {
        for raw in [
            "export const a = 1;\rexport const b = 2;\r",
            "export const a = 1;\nexport const b = 2;\rexport const c = 3;\n",
            "export const a = 1;\r\nexport const b = 2;\rexport const c = 3;\r\n",
        ] {
            let err = classify_source(raw).unwrap_err();
            assert!(
                matches!(
                    err,
                    EncodingError::MixedLineEndings {
                        lone_cr_count: 1..,
                        ..
                    }
                ),
                "{raw:?} must be refused, got {err:?}",
            );
        }
    }

    #[test]
    fn classify_source_single_line_no_newline_defaults_to_lf() {
        let (_, meta) = classify_source("single line").unwrap();
        assert_eq!(meta.line_ending, "\n");
        assert!(!meta.had_bom);
    }
}
