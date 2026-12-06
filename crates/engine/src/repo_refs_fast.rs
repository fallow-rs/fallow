//! Fast files-backend lookup for `refs/remotes/origin/{HEAD,main,master}` when
//! the git common directory is already known.
//!
//! Falls back to [`crate::repo_refs::detect_remote_default_ref`] whenever the
//! repository uses reftable, symlinked refs, or ambiguous ref layouts.

use std::io::ErrorKind;
use std::path::Path;

use fallow_types::read_guard::read_to_string_bounded;

const MAX_LOOSE_REF_BYTES: u64 = 1024;
const MAX_PACKED_REFS_BYTES: u64 = 1024 * 1024;

enum LooseRefLookup {
    Found(String),
    Missing,
    Fallback,
}

/// Resolve the remote default branch (`origin/<branch>`, `origin/main`, or
/// `origin/master`) using an already-resolved git `common_dir`.
#[must_use]
pub fn default_workspace_ref_with_common_dir(root: &Path, common_dir: &Path) -> Option<String> {
    if !is_files_backend(common_dir) {
        return crate::repo_refs::detect_remote_default_ref(root);
    }

    let refs = common_dir.join("refs");
    let origin = refs.join("remotes").join("origin");
    match lookup_loose_origin_head(&origin) {
        LooseRefLookup::Found(resolved) => return Some(resolved),
        LooseRefLookup::Fallback => return crate::repo_refs::detect_remote_default_ref(root),
        LooseRefLookup::Missing => {}
    }

    let packed_path = common_dir.join("packed-refs");
    let no_alt_origin = has_no_alt_origin_namespace(&refs);
    if is_not_found(&origin) && is_not_found(&packed_path) && no_alt_origin {
        return None;
    }

    let packed = read_optional_packed_refs(&packed_path);
    match lookup_origin_default_branch(&origin, packed.as_deref()) {
        LooseRefLookup::Found(candidate) => Some(candidate),
        LooseRefLookup::Missing if packed.is_some() && no_alt_origin => None,
        LooseRefLookup::Missing | LooseRefLookup::Fallback => {
            crate::repo_refs::detect_remote_default_ref(root)
        }
    }
}

fn lookup_loose_origin_head(origin: &Path) -> LooseRefLookup {
    let origin_head = origin.join("HEAD");
    match origin_head.symlink_metadata() {
        Ok(meta) if meta.is_file() => read_to_string_bounded(&origin_head, MAX_LOOSE_REF_BYTES)
            .ok()
            .and_then(|content| parse_loose_origin_head(&content))
            .map_or(LooseRefLookup::Fallback, LooseRefLookup::Found),
        Err(err) if err.kind() == ErrorKind::NotFound => LooseRefLookup::Missing,
        Ok(_) | Err(_) => LooseRefLookup::Fallback,
    }
}

fn has_no_alt_origin_namespace(refs: &Path) -> bool {
    is_not_found(&refs.join("heads").join("origin"))
        && is_not_found(&refs.join("tags").join("origin"))
        && is_not_found(&refs.join("origin"))
}

fn read_optional_packed_refs(packed_path: &Path) -> Option<String> {
    if is_not_found(packed_path) {
        return Some(String::new());
    }
    let meta = packed_path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_PACKED_REFS_BYTES {
        return None;
    }
    read_to_string_bounded(packed_path, MAX_PACKED_REFS_BYTES).ok()
}

fn lookup_origin_default_branch(origin: &Path, packed: Option<&str>) -> LooseRefLookup {
    for (candidate, leaf, full_ref) in [
        ("origin/main", "main", "refs/remotes/origin/main"),
        ("origin/master", "master", "refs/remotes/origin/master"),
    ] {
        match origin.join(leaf).symlink_metadata() {
            Ok(meta) if meta.is_file() && meta.len() > 0 => {
                return LooseRefLookup::Found(candidate.to_owned());
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Ok(_) | Err(_) => return LooseRefLookup::Fallback,
        }
        if packed.is_some_and(|text| packed_refs_contains(text, full_ref)) {
            return LooseRefLookup::Found(candidate.to_owned());
        }
    }
    LooseRefLookup::Missing
}

fn is_files_backend(common_dir: &Path) -> bool {
    !common_dir.join("reftable").is_dir() && common_dir.join("refs").is_dir()
}

fn is_not_found(path: &Path) -> bool {
    path.symlink_metadata()
        .is_err_and(|err| err.kind() == ErrorKind::NotFound)
}

fn parse_loose_origin_head(content: &str) -> Option<String> {
    let trimmed = content.trim_end_matches(['\r', '\n']);
    let branch = trimmed.strip_prefix("ref: refs/remotes/origin/")?;
    is_valid_git_branch_name(branch).then(|| format!("origin/{branch}"))
}

/// Validate a Git branch name against `git check-ref-format` rules.
fn is_valid_git_branch_name(branch: &str) -> bool {
    if branch.is_empty()
        || branch == ".invalid"
        || branch.starts_with('/')
        || branch.ends_with('/')
        || branch.ends_with('.')
        || branch.contains("//")
        || branch.contains("..")
        || branch.contains("@{")
    {
        return false;
    }
    if branch.bytes().any(|b| {
        b <= 0x20 || b == 0x7f || matches!(b, b'~' | b'^' | b':' | b'?' | b'*' | b'[' | b'\\')
    }) {
        return false;
    }
    branch.split('/').all(|part| {
        !part.is_empty() && !part.starts_with('.') && !part.as_bytes().ends_with(b".lock")
    })
}

fn packed_refs_contains(packed: &str, full_ref: &str) -> bool {
    packed.lines().any(|line| {
        if line.is_empty() || line.starts_with('#') || line.starts_with('^') {
            return false;
        }
        line.split_once(' ')
            .is_some_and(|(_, name)| name.trim_end_matches('\r') == full_ref)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_loose_origin_head_accepts_valid_refs_and_rejects_invalid_formats() {
        assert_eq!(
            parse_loose_origin_head("ref: refs/remotes/origin/main\n"),
            Some("origin/main".to_owned())
        );
        assert_eq!(
            parse_loose_origin_head("ref: refs/remotes/origin/release/v2\r\n"),
            Some("origin/release/v2".to_owned())
        );
        // Leading whitespace is rejected by git symbolic-ref.
        assert_eq!(
            parse_loose_origin_head(" ref: refs/remotes/origin/main\n"),
            None
        );
        assert_eq!(
            parse_loose_origin_head("ref: refs/remotes/origin/.invalid\n"),
            None
        );
        assert_eq!(
            parse_loose_origin_head("ref: refs/remotes/origin/foo..bar\n"),
            None
        );
        assert_eq!(
            parse_loose_origin_head("ref: refs/remotes/origin/foo.lock\n"),
            None
        );
        assert_eq!(
            parse_loose_origin_head("ref: refs/remotes/origin/a~1\n"),
            None
        );
        assert_eq!(
            parse_loose_origin_head("ref: refs/remotes/origin/a@{0}\n"),
            None
        );
        assert_eq!(parse_loose_origin_head("ref: refs/heads/main\n"), None);
        assert_eq!(parse_loose_origin_head("deadbeef\n"), None);
    }

    #[test]
    fn packed_refs_contains_matches_exact_full_ref_and_ignores_comments_and_peels() {
        let packed = "# pack-refs with: peeled fully-peeled sorted \n\
                      0123456789abcdef0123456789abcdef01234567 refs/remotes/origin/main\n\
                      ^0123456789abcdef0123456789abcdef01234567\n\
                      89abcdef0123456789abcdef0123456789abcdef refs/remotes/origin/main-backup\n";
        assert!(packed_refs_contains(packed, "refs/remotes/origin/main"));
        assert!(!packed_refs_contains(packed, "refs/remotes/origin/master"));
    }

    #[test]
    fn common_dir_fast_path_handles_missing_loose_and_packed_refs() {
        let dir = tempfile::tempdir().expect("tempdir");
        let common = dir.path().join(".git");
        std::fs::create_dir_all(common.join("refs").join("heads")).expect("mkdir");

        // No origin refs and no packed-refs -> None without spawning git.
        assert_eq!(
            default_workspace_ref_with_common_dir(dir.path(), &common),
            None
        );

        // packed-refs with origin/master.
        std::fs::write(
            common.join("packed-refs"),
            "0123456789abcdef0123456789abcdef01234567 refs/remotes/origin/master\n",
        )
        .expect("write packed-refs");
        assert_eq!(
            default_workspace_ref_with_common_dir(dir.path(), &common),
            Some("origin/master".to_owned())
        );

        // Loose origin/HEAD takes precedence.
        let origin = common.join("refs").join("remotes").join("origin");
        std::fs::create_dir_all(&origin).expect("mkdir origin");
        std::fs::write(origin.join("HEAD"), "ref: refs/remotes/origin/develop\n")
            .expect("write HEAD");
        assert_eq!(
            default_workspace_ref_with_common_dir(dir.path(), &common),
            Some("origin/develop".to_owned())
        );
    }
}
