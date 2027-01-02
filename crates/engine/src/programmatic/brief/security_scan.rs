//! The brief-local security scan of `fallow audit --brief` and
//! `fallow audit --brief`. It reads the base and the head text of each changed file
//! and gives `security-check-removed` signals: removed security steps in CI
//! files, and security sink substitution in non-test source files.

use std::path::{Path, PathBuf};

use crate::audit::audit_run::{BaseFileReader, BaseRead};
use fallow_io::read_guard;
use rustc_hash::FxHashSet;

use super::weakening;
use crate::repo_refs::git_toplevel;

/// What the security scan looks for in one changed file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum SecurityScan {
    /// A CI workflow file: removed security steps.
    CiSteps,
    /// A non-test source file: security sinks swapped for another sink of the
    /// same class, or moved out of the static sink view.
    SinkSubstitution,
}

/// Pick the security scan of one changed file and the path that its signals
/// carry: repository-relative for CI files, root-relative for source files.
fn security_scan_for(root: &Path, git_root: &Path, abs: &Path) -> Option<(SecurityScan, String)> {
    let git_relative = abs.strip_prefix(git_root).ok()?;
    let git_rel = git_relative.to_string_lossy().replace('\\', "/");
    if weakening::is_ci_file(&git_rel) {
        return Some((SecurityScan::CiSteps, git_rel));
    }
    let root_rel = abs
        .strip_prefix(root)
        .ok()?
        .to_string_lossy()
        .replace('\\', "/");
    (crate::sink_substitution::is_sink_source_path(&root_rel)
        && !crate::test_paths::is_test_code_path_str(root, &root_rel))
    .then_some((SecurityScan::SinkSubstitution, root_rel))
}

/// The signals of one security scan, and whether the scan read every file
/// that it selected.
pub struct SecurityScanResult {
    /// Security changes found in the diff.
    pub signals: Vec<weakening::WeakeningSignal>,
    /// Signal `file` values emitted relative to `git_root` (CI workflow files)
    /// rather than analysis `root` (source files for sink substitution).
    pub git_root_files: FxHashSet<String>,
    /// Git repository root used to resolve `git_root_files`, when git was
    /// available.
    pub git_root: Option<PathBuf>,
    /// `false` when git was not available, a base read failed, or a selected
    /// head file could not be read, so some selected files were not compared.
    pub complete: bool,
}

/// Scan the changed CI files for removed security steps, and the changed
/// non-test source files for security sink substitution: read each file's
/// base content at the merge base of `base_ref` and `HEAD` (the commit that
/// the changed-file list starts from), and compare it with the head content
/// on disk. A renamed file reads its base content from its old path. A file
/// deleted at head or absent at base scans against `""`. A head file that
/// resolves outside the repository, is not a regular file or is too large
/// marks the result incomplete and continues scanning remaining files. A
/// base-reader error stops the scan for the remaining files (the batch pipe is
/// no longer trustworthy) and marks the result incomplete.
#[expect(
    clippy::implicit_hasher,
    reason = "The engine passes FxHash collections from the audit graph."
)]
pub fn compute_security_step_signals(
    root: &Path,
    base_ref: &str,
    changed_files: &FxHashSet<PathBuf>,
) -> SecurityScanResult {
    let Some(git_root) = git_toplevel(root) else {
        return SecurityScanResult {
            signals: Vec::new(),
            git_root_files: FxHashSet::default(),
            git_root: None,
            complete: false,
        };
    };
    let mut files: Vec<(SecurityScan, String, &PathBuf)> = changed_files
        .iter()
        .filter_map(|abs| {
            let (scan, rel_str) = security_scan_for(root, &git_root, abs)?;
            Some((scan, rel_str, abs))
        })
        .collect();
    if files.is_empty() {
        return SecurityScanResult {
            signals: Vec::new(),
            git_root_files: FxHashSet::default(),
            git_root: Some(git_root),
            complete: true,
        };
    }
    files.sort();
    let renames = crate::audit::audit_run::renamed_files(root, base_ref);
    let base_rev =
        crate::repo_refs::short_merge_base(root, base_ref).unwrap_or_else(|| base_ref.to_owned());
    let Some(mut reader) = BaseFileReader::spawn(root) else {
        return SecurityScanResult {
            signals: Vec::new(),
            git_root_files: FxHashSet::default(),
            git_root: Some(git_root),
            complete: false,
        };
    };

    let mut signals = Vec::new();
    let mut git_root_files = FxHashSet::default();
    let mut complete = true;
    for (scan, rel_str, abs) in files {
        // The old path of a rename is not a deletion: its text lives on at
        // the new path, which reads its base text from the old path.
        if renames.iter().any(|rename| rename.from == *abs) {
            continue;
        }
        let base_abs = renames
            .iter()
            .find(|rename| rename.to == *abs)
            .map_or(abs.as_path(), |rename| rename.from.as_path());
        let Ok(relative) = base_abs.strip_prefix(&git_root) else {
            complete = false;
            continue;
        };
        let head =
            match read_guard::read_bytes_inside(&git_root, abs, read_guard::DEFAULT_MAX_READ_BYTES)
            {
                Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
                Err(refusal) if refusal.is_not_found() => String::new(),
                Err(_) => {
                    complete = false;
                    continue;
                }
            };
        let base = match reader.read(&base_rev, relative) {
            BaseRead::Content(base) => base,
            BaseRead::Missing => String::new(),
            BaseRead::Error => {
                return SecurityScanResult {
                    signals,
                    git_root_files,
                    git_root: Some(git_root),
                    complete: false,
                };
            }
        };
        let evidence = match scan {
            SecurityScan::CiSteps => weakening::detect_removed_security_steps(&base, &head),
            SecurityScan::SinkSubstitution => {
                crate::sink_substitution::detect_sink_substitutions(abs, &base, &head)
            }
        };
        if scan == SecurityScan::CiSteps && !evidence.is_empty() {
            git_root_files.insert(rel_str.clone());
        }
        signals.extend(
            evidence
                .into_iter()
                .map(|evidence| weakening::WeakeningSignal {
                    kind: weakening::WeakeningKind::SecurityCheckRemoved,
                    file: rel_str.clone(),
                    evidence,
                }),
        );
    }
    SecurityScanResult {
        signals,
        git_root_files,
        git_root: Some(git_root),
        complete,
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn run_git(dir: &Path, args: &[&str]) {
        let status = crate::changed_files::git_command_in(dir)
            .args(args)
            .env("GIT_AUTHOR_NAME", "test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .status()
            .expect("git");
        assert!(status.success(), "git {args:?} failed");
    }

    #[test]
    fn unreadable_ci_workflow_symlink_marks_scan_incomplete() {
        let outside = tempfile::tempdir().expect("outside");
        let secret = outside.path().join("outside.yml");
        std::fs::write(&secret, "steps:\n  - run: echo ok\n").expect("write outside");

        let repo = tempfile::tempdir().expect("repo");
        let dir = dunce::canonicalize(repo.path()).expect("canon");
        std::fs::create_dir_all(dir.join(".github/workflows")).expect("workflows dir");
        let ci = dir.join(".github/workflows/ci.yml");
        std::fs::write(&ci, "steps:\n  - run: npm audit\n").expect("write ci");
        run_git(&dir, &["init", "-b", "main"]);
        run_git(&dir, &["add", "-A"]);
        run_git(
            &dir,
            &[
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--no-verify",
                "-m",
                "base",
            ],
        );

        std::fs::remove_file(&ci).expect("remove ci");
        std::os::unix::fs::symlink(&secret, &ci).expect("symlink");

        let changed: FxHashSet<PathBuf> = std::iter::once(ci).collect();
        let result = compute_security_step_signals(&dir, "HEAD", &changed);
        assert!(!result.complete);
        assert_eq!(result.git_root.as_deref(), Some(dir.as_path()));
    }
}
