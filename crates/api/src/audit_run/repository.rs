//! Run an audit against the changes in a Git checkout.

use std::path::{Path, PathBuf};

use rustc_hash::FxHashSet;

use fallow_config::{AuditGate, AuditWorsened};
use fallow_engine::changed_files::{self, ChangedFilesError};
use fallow_engine::repo_refs::{ResolvedAuditBase, short_head_sha, short_merge_base};

use super::{AuditBackend, AuditRun, AuditRunInput};

/// Inputs of a repository audit. The caller resolves the base with the
/// precedence rules of its host.
pub struct RepositoryAudit<'a> {
    /// Project directory in the checkout to inspect.
    pub root: &'a Path,
    /// Base ref and inherited refs for this comparison.
    pub base: &'a ResolvedAuditBase,
    /// Limit the diff to this absolute file or directory.
    pub scope: Option<&'a Path>,
    /// An output file inside the checkout must not count as a change.
    pub walkthrough_file: Option<&'a Path>,
    /// Directory for base snapshots.
    pub cache_dir: &'a Path,
    /// Select the findings that can fail the audit.
    pub gate: AuditGate,
    /// Choose how to classify findings that get worse.
    pub worsened: AuditWorsened,
    /// Count warnings as failures.
    pub fail_on_warnings: bool,
    /// Include findings in tests in the gate.
    pub gate_test_files: bool,
    /// Compare file lengths with the base revision.
    pub compare_line_counts: bool,
}

/// The commits that identify the two sides of the comparison.
pub struct AuditShas {
    /// Abbreviated merge base, if Git can resolve it.
    pub base_sha: Option<String>,
    /// Abbreviated HEAD, if Git can resolve it.
    pub head_sha: Option<String>,
}

/// The run is absent when the scope contains no changed file.
pub struct RepositoryOutcome<A> {
    /// Analysis results for the changed files.
    pub run: Option<AuditRun<A>>,
    /// Commit IDs for the report, including an empty comparison.
    pub shas: AuditShas,
}

impl RepositoryAudit<'_> {
    /// Resolve scope before opening sessions. Collect the two commit IDs in
    /// parallel with the analyses, including for a report with no findings.
    ///
    /// # Errors
    ///
    /// A failed diff stops the audit. It must never widen its scope to the
    /// full project. Backend errors pass through to the host.
    pub fn execute<B: AuditBackend>(
        self,
        prepare: impl FnOnce() -> Result<B, B::Error>,
        diff_error: impl FnOnce(ChangedFilesError) -> B::Error,
    ) -> Result<RepositoryOutcome<B::Analyses>, B::Error> {
        let root = self.root;
        let base_ref = self.base.git_ref.as_str();
        let mut files = changed_files::changed_files(root, base_ref).map_err(diff_error)?;
        if let Some(output) = self
            .walkthrough_file
            .and_then(|path| dunce::canonicalize(path).ok())
        {
            files.remove(&output);
        }
        if let Some(scope) = self.scope {
            files.retain(|file| dunce::simplified(file).starts_with(scope));
        }
        std::thread::scope(|scope| {
            let base = scope.spawn(|| short_merge_base(root, base_ref));
            let head = scope.spawn(|| short_head_sha(root));
            let run = self.run_with_files(files, prepare);
            let shas = AuditShas {
                base_sha: base.join().unwrap_or(None),
                head_sha: head.join().unwrap_or(None),
            };
            Ok(RepositoryOutcome { run: run?, shas })
        })
    }

    /// The typed host records the diff in its analysis context before it
    /// validates the baseline inputs. Use that file set without a second diff.
    pub(crate) fn run_with_files<B: AuditBackend>(
        self,
        files: FxHashSet<PathBuf>,
        prepare: impl FnOnce() -> Result<B, B::Error>,
    ) -> Result<Option<AuditRun<B::Analyses>>, B::Error> {
        if files.is_empty() {
            return Ok(None);
        }
        super::run(
            &prepare()?,
            AuditRunInput {
                root: self.root,
                gate: self.gate,
                worsened: self.worsened,
                fail_on_warnings: self.fail_on_warnings,
                gate_test_files: self.gate_test_files,
                base_ref: &self.base.git_ref,
                cache_dir: Some(self.cache_dir),
                changed_files: files,
                inherited_base_refs: &self.base.inherited_refs,
                compare_line_counts: self.compare_line_counts,
            },
        )
    }
}
