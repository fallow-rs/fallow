//! Repository facts that the report of a combined run or of
//! `fallow dead-code` reads, computed on a helper thread while the analyses
//! run.
//!
//! Each fact costs one or more `git` processes. The report needs them after
//! the analyses, on the thread that renders the report, so in series they
//! added about 40 ms to a bare run on a large repository. The helper thread
//! starts the same calls when the run starts. A reader takes the value of the
//! helper thread, waits for it when the helper thread is still busy with it,
//! or computes the value itself when no run started the helper thread.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// The facts of one root. Each value is the result of the same function that
/// the reader calls without probes.
struct Probes {
    root: PathBuf,
    workspace_patterns: Vec<String>,
    is_git_repo: OnceLock<bool>,
    workspace_ref: OnceLock<Option<String>>,
    short_head: OnceLock<Option<String>>,
}

static ACTIVE: Mutex<Option<Arc<Probes>>> = Mutex::new(None);

/// What the run will read. Only these facts start a `git` process.
pub struct ProbeRequest<'a> {
    pub root: &'a Path,
    /// The JSON report builds next steps: the workspace ref, the git check
    /// and the project identity of the impact store.
    pub next_steps: bool,
    /// The run records an impact entry: the short HEAD SHA.
    pub head: bool,
}

/// The probes of a running combined or `fallow dead-code` run. Dropping the scope ends them, so a
/// later run in the same process computes its own facts.
pub struct ProbeScope(Option<Arc<Probes>>);

impl Drop for ProbeScope {
    fn drop(&mut self) {
        if let Ok(mut active) = ACTIVE.lock()
            && let Some(own) = &self.0
            && active
                .as_ref()
                .is_some_and(|probes| Arc::ptr_eq(probes, own))
        {
            *active = None;
        }
    }
}

/// Start the probes of `request` on a helper thread.
pub fn begin(request: &ProbeRequest<'_>) -> ProbeScope {
    if !request.next_steps && !request.head {
        return ProbeScope(None);
    }
    let probes = Arc::new(Probes {
        root: request.root.to_path_buf(),
        workspace_patterns: crate::output_runtime::workspace_patterns(),
        is_git_repo: OnceLock::new(),
        workspace_ref: OnceLock::new(),
        short_head: OnceLock::new(),
    });
    if let Ok(mut active) = ACTIVE.lock() {
        *active = Some(Arc::clone(&probes));
    }
    let (next_steps, head) = (request.next_steps, request.head);
    let scope = ProbeScope(Some(Arc::clone(&probes)));
    // A run that ends first does not wait for the thread. When no thread can
    // start, each reader computes its value itself.
    let _ = std::thread::Builder::new()
        .name("fallow-report-probes".to_owned())
        .spawn(move || {
            if head {
                probes
                    .short_head
                    .get_or_init(|| compute_short_head(&probes.root));
            }
            if next_steps {
                // In CI the report does not load the impact store.
                if !fallow_engine::ci_env::is_ci() {
                    crate::impact::impact_identity::warm_project_identity(&probes.root);
                }
                probes
                    .is_git_repo
                    .get_or_init(|| fallow_engine::churn::is_git_repo(&probes.root));
                probes.workspace_ref.get_or_init(|| {
                    compute_workspace_ref(&probes.root, &probes.workspace_patterns)
                });
            }
        });
    scope
}

fn active_for(root: &Path) -> Option<Arc<Probes>> {
    let active = ACTIVE.lock().ok()?;
    active
        .as_ref()
        .filter(|probes| probes.root == root)
        .map(Arc::clone)
}

fn compute_short_head(root: &Path) -> Option<String> {
    fallow_engine::repo_refs::short_head_sha(root)
}

fn compute_workspace_ref(root: &Path, patterns: &[String]) -> Option<String> {
    fallow_engine::repo_refs::default_workspace_ref(root, patterns)
}

/// Whether `root` is in a git repository.
pub fn is_git_repo(root: &Path) -> bool {
    match active_for(root) {
        Some(probes) => *probes
            .is_git_repo
            .get_or_init(|| fallow_engine::churn::is_git_repo(root)),
        None => fallow_engine::churn::is_git_repo(root),
    }
}

/// The default ref for `--changed-workspaces` of `root`.
pub fn workspace_ref(root: &Path) -> Option<String> {
    match active_for(root) {
        Some(probes) => probes
            .workspace_ref
            .get_or_init(|| compute_workspace_ref(root, &probes.workspace_patterns))
            .clone(),
        None => compute_workspace_ref(root, &crate::output_runtime::workspace_patterns()),
    }
}

/// The short SHA of HEAD of `root`.
pub(super) fn short_head(root: &Path) -> Option<String> {
    match active_for(root) {
        Some(probes) => probes
            .short_head
            .get_or_init(|| compute_short_head(root))
            .clone(),
        None => compute_short_head(root),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readers_get_the_values_of_the_direct_calls() {
        let root = std::env::current_dir().expect("current dir");
        let scope = begin(&ProbeRequest {
            root: &root,
            next_steps: true,
            head: true,
        });
        let patterns = active_for(&root)
            .expect("active probes")
            .workspace_patterns
            .clone();
        let expected = (
            fallow_engine::churn::is_git_repo(&root),
            compute_workspace_ref(&root, &patterns),
            compute_short_head(&root),
        );
        assert_eq!(
            (is_git_repo(&root), workspace_ref(&root), short_head(&root)),
            expected
        );
        drop(scope);
        assert!(active_for(&root).is_none(), "the scope ends the probes");
    }

    #[test]
    fn a_request_for_nothing_starts_no_probes() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().to_path_buf();
        let _scope = begin(&ProbeRequest {
            root: &root,
            next_steps: false,
            head: false,
        });
        assert!(active_for(&root).is_none());
    }
}
