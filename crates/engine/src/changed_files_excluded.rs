//! Allowlisted untracked CI artifact paths excluded from changed-file discovery.
//!
//! Consecutive GitHub Action invocations in one checkout leave earlier output
//! artifacts on disk. Excluding only the exact regular files recorded in a
//! per-job manifest keeps repeat `fallow audit` runs from counting earlier
//! Action outputs as changed files while preserving untracked user source and
//! every tracked git change.

use std::ffi::OsStr;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use rustc_hash::FxHashSet;

const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const MAX_MANIFEST_ENTRIES: usize = 4096;

/// Closed allowlist of artifact filenames written by the bundled GitHub Action.
const CI_ACTION_ARTIFACT_FILENAMES: &[&str] = &[
    "fallow-results.json",
    "fallow-results-scoped.json",
    "fallow-results.sarif",
    "fallow-stderr.log",
    "fallow-changed-files.json",
    "fallow-pr.diff",
    "fallow-pr-comment.md",
    "fallow-pr-comment-envelope.json",
    "fallow-pr-decision.json",
    "fallow-pr-details.json",
    "fallow-comment-stderr.log",
    "fallow-pr-comment-plan.json",
    "fallow-check-run-render-stderr.log",
    "fallow-check-run.json",
    "fallow-check-run-stderr.log",
    "fallow-check-run-decision.json",
    "fallow-review.json",
    "fallow-review-stderr.log",
    "fallow-review-post.json",
    "fallow-review-post-stderr.log",
    "fallow-mutation.json",
    "fallow-mutation-tasks.json",
    "fallow-mutation-status.json",
    "fallow-mutation-section.md",
    "fallow-mutation-stderr.log",
];

static EXCLUDED_UNTRACKED_PATHS: OnceLock<FxHashSet<PathBuf>> = OnceLock::new();

/// Install exact untracked artifact paths to exclude from changed-file queries
/// for this process.
#[expect(
    clippy::implicit_hasher,
    reason = "fallow standardizes on FxHashSet across the workspace"
)]
pub fn set_excluded_untracked_paths(paths: FxHashSet<PathBuf>) {
    if !paths.is_empty() {
        let _ = EXCLUDED_UNTRACKED_PATHS.set(paths);
    }
}

/// True only for a regular non-symlink file on disk.
#[expect(
    clippy::filetype_is_file,
    reason = "must reject symlinks, directories, FIFOs, and device nodes"
)]
fn is_regular_non_symlink_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_file())
}

/// Load allowlisted regular-file artifact paths from a newline-delimited
/// manifest written by the bundled CI Action.
///
/// Refuses symlinked or non-regular manifest files, caps bytes and entries read,
/// requires absolute paths, and accepts only regular non-symlink files whose
/// raw and canonical basenames are in the closed Action artifact allowlist.
#[must_use]
pub fn load_excluded_untracked_paths(manifest_path: &Path) -> FxHashSet<PathBuf> {
    if !is_regular_non_symlink_file(manifest_path) {
        return FxHashSet::default();
    }
    let Ok(file) = File::open(manifest_path) else {
        return FxHashSet::default();
    };
    let mut bytes = Vec::new();
    if file
        .take(MAX_MANIFEST_BYTES)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return FxHashSet::default();
    }
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return FxHashSet::default();
    };

    let mut excluded = FxHashSet::default();
    for raw_line in text.lines().take(MAX_MANIFEST_ENTRIES) {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.is_empty() || line.contains('\0') {
            continue;
        }
        let path = Path::new(line);
        if !path.is_absolute()
            || !has_allowed_artifact_filename(path)
            || !is_regular_non_symlink_file(path)
        {
            continue;
        }
        let Ok(canonical) = dunce::canonicalize(path) else {
            continue;
        };
        if has_allowed_artifact_filename(&canonical) {
            excluded.insert(canonical);
        }
    }
    excluded
}

/// Remove process-excluded untracked artifact paths from `paths`.
pub(super) fn filter_excluded_untracked(paths: &mut FxHashSet<PathBuf>) {
    if let Some(excluded) = EXCLUDED_UNTRACKED_PATHS.get() {
        retain_non_excluded_untracked(paths, excluded);
    }
}

fn retain_non_excluded_untracked(paths: &mut FxHashSet<PathBuf>, excluded: &FxHashSet<PathBuf>) {
    if excluded.is_empty() {
        return;
    }
    paths.retain(|path| !is_excluded_untracked_path(path, excluded));
}

fn is_excluded_untracked_path(path: &Path, excluded: &FxHashSet<PathBuf>) -> bool {
    if !has_allowed_artifact_filename(path) || !is_regular_non_symlink_file(path) {
        return false;
    }
    if excluded.contains(path) {
        return true;
    }
    dunce::canonicalize(path).is_ok_and(|canonical| excluded.contains(&canonical))
}

fn has_allowed_artifact_filename(path: &Path) -> bool {
    path.file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|name| CI_ACTION_ARTIFACT_FILENAMES.contains(&name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_allowlisted_regular_files_and_rejects_non_allowlisted_or_relative_paths() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dunce::canonicalize(dir.path()).expect("canonical tempdir");
        let results = root.join("fallow-results.json");
        let scoped = root.join("reports/step1/fallow-results-scoped.json");
        let source = root.join("src/new.ts");
        let user_json = root.join("reports/step1/user-note.json");
        std::fs::create_dir_all(scoped.parent().expect("parent")).expect("mkdir scoped");
        std::fs::create_dir_all(source.parent().expect("parent")).expect("mkdir src");
        std::fs::write(&results, "{}").expect("write results");
        std::fs::write(&scoped, "{}").expect("write scoped");
        std::fs::write(&source, "export const x = 1;").expect("write source");
        std::fs::write(&user_json, "{}").expect("write user json");

        let manifest = root.join("manifest.list");
        let content = format!(
            "{}\n{}\n{}\n{}\nfallow-stderr.log\n",
            results.display(),
            scoped.display(),
            source.display(),
            user_json.display(),
        );
        std::fs::write(&manifest, content).expect("write manifest");

        let excluded = load_excluded_untracked_paths(&manifest);
        assert!(excluded.contains(&results));
        assert!(excluded.contains(&scoped));
        assert!(!excluded.contains(&source));
        assert!(!excluded.contains(&user_json));
        assert_eq!(excluded.len(), 2);

        let mut untracked: FxHashSet<PathBuf> = [
            results.clone(),
            scoped.clone(),
            source.clone(),
            user_json.clone(),
        ]
        .into_iter()
        .collect();
        retain_non_excluded_untracked(&mut untracked, &excluded);
        assert!(!untracked.contains(&results));
        assert!(!untracked.contains(&scoped));
        assert!(untracked.contains(&source));
        assert!(untracked.contains(&user_json));
    }

    #[cfg(unix)]
    #[test]
    fn refuses_symlinked_manifest_and_symlinked_entries() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().expect("tempdir");
        let root = dunce::canonicalize(dir.path()).expect("canonical tempdir");
        let real_results = root.join("fallow-results.json");
        let source = root.join("src.ts");
        std::fs::write(&real_results, "{}").expect("write results");
        std::fs::write(&source, "export const a = 1;").expect("write source");

        let symlink_entry = root.join("fallow-stderr.log");
        symlink(&source, &symlink_entry).expect("symlink entry");

        let manifest = root.join("manifest.list");
        std::fs::write(
            &manifest,
            format!("{}\n{}\n", real_results.display(), symlink_entry.display()),
        )
        .expect("write manifest");

        let excluded = load_excluded_untracked_paths(&manifest);
        assert!(excluded.contains(&real_results));
        assert!(!excluded.contains(&symlink_entry));
        assert!(!excluded.contains(&source));

        let manifest_link = root.join("manifest-link.list");
        symlink(&manifest, &manifest_link).expect("symlink manifest");
        assert!(load_excluded_untracked_paths(&manifest_link).is_empty());

        // An untracked symlink pointing to a recorded artifact must stay in untracked.
        let manual_dir = root.join("manual");
        std::fs::create_dir_all(&manual_dir).expect("mkdir manual");
        let symlink_to_recorded = manual_dir.join("fallow-results.json");
        symlink(&real_results, &symlink_to_recorded).expect("symlink to recorded");
        let mut untracked: FxHashSet<PathBuf> = [real_results.clone(), symlink_to_recorded.clone()]
            .into_iter()
            .collect();
        retain_non_excluded_untracked(&mut untracked, &excluded);
        assert!(!untracked.contains(&real_results));
        assert!(untracked.contains(&symlink_to_recorded));
    }
}
