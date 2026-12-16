//! Repository facts that the report of a combined run or of
//! `fallow dead-code` reads, computed on a helper thread while the analyses
//! run.
//!
//! Each fact costs one or more `git` processes or filesystem lookups. The
//! report needs them after the analyses, on the thread that renders the
//! report. `begin` canonicalizes the root so lookups from `result.config.root`
//! match, and the helper thread runs one `git rev-parse` to answer identity,
//! repository detection, and remote default ref resolution together while
//! preloading the read-only next-step probes in parallel with analysis.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use fallow_engine::changed_files::ChangedFilesError;

#[derive(Clone, Copy)]
struct ImpactSnapshot {
    onboarding_declined: bool,
    has_due_digest: bool,
}

/// The facts of one root. Each value is the result of the same function that
/// the reader calls without probes.
struct Probes {
    raw_root: PathBuf,
    plugin_base: PathBuf,
    root: PathBuf,
    is_git_repo: OnceLock<bool>,
    remote_default_ref: OnceLock<Option<String>>,
    short_head: OnceLock<Option<String>>,
    has_config_file: OnceLock<bool>,
    has_external_plugins: OnceLock<bool>,
    impact_snapshot: OnceLock<Option<ImpactSnapshot>>,
}

static ACTIVE: Mutex<Option<Arc<Probes>>> = Mutex::new(None);

/// Which next-step repository facts the background probe collects.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum NextStepsProbes {
    /// Do not run next-step probes.
    None,
    /// Probe all facts used by dead-code and combined next steps.
    Full,
    /// Probe only facts used by standalone `fallow duplication` next steps
    /// (config file presence, git repo check, and impact identity warming).
    Duplication,
}

/// What the run will read. Only these facts start a `git` process.
pub struct ProbeRequest<'a> {
    pub root: &'a Path,
    pub plugin_base: &'a Path,
    /// Which next-step facts the JSON report reads.
    pub next_steps: NextStepsProbes,
    /// The run records an impact entry: the short HEAD SHA.
    pub head: bool,
    /// Whether this run is read-only with respect to the impact store, so
    /// onboarding and digest eligibility can be snapshotted before rendering.
    pub snapshot_impact: bool,
}

/// The probes of a running combined or `fallow dead-code` run. Dropping the
/// scope ends them, so a later run in the same process computes its own facts.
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

/// Standalone duplication needs no plugin discovery or impact snapshot.
pub fn begin_duplication(root: &Path, suggestions: bool) -> ProbeScope {
    begin(&ProbeRequest {
        root,
        plugin_base: root,
        next_steps: if suggestions {
            NextStepsProbes::Duplication
        } else {
            NextStepsProbes::None
        },
        head: false,
        snapshot_impact: false,
    })
}

/// Start the probes of `request` on a helper thread.
pub fn begin(request: &ProbeRequest<'_>) -> ProbeScope {
    if request.next_steps == NextStepsProbes::None && !request.head {
        return ProbeScope(None);
    }
    let raw_root = request.root.to_path_buf();
    let root = dunce::canonicalize(request.root).unwrap_or_else(|_| raw_root.clone());
    let probes = Arc::new(Probes {
        raw_root,
        plugin_base: request.plugin_base.to_owned(),
        root,
        is_git_repo: OnceLock::new(),
        remote_default_ref: OnceLock::new(),
        short_head: OnceLock::new(),
        has_config_file: OnceLock::new(),
        has_external_plugins: OnceLock::new(),
        impact_snapshot: OnceLock::new(),
    });
    if let Ok(mut active) = ACTIVE.lock() {
        *active = Some(Arc::clone(&probes));
    }
    let (next_steps, head, snapshot_impact) =
        (request.next_steps, request.head, request.snapshot_impact);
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
            if next_steps != NextStepsProbes::None {
                run_next_step_probes(&probes, next_steps, snapshot_impact);
            }
        });
    scope
}

fn run_next_step_probes(probes: &Probes, scope: NextStepsProbes, snapshot_impact: bool) {
    // Run cheap filesystem probes first so they finish well before analysis ends.
    let has_config = fallow_engine::project_config::find_config_file(&probes.root).is_some();
    let _ = probes.has_config_file.set(has_config);
    if scope == NextStepsProbes::Full {
        let has_plugins =
            !fallow_config::discover_external_plugins(&probes.plugin_base, &[]).is_empty();
        let _ = probes.has_external_plugins.set(has_plugins);
    }

    let git_paths = fallow_engine::changed_files::resolve_git_common_dir_and_toplevel(&probes.root);
    let common_dir = git_paths.as_ref().ok().map(|(common, _)| common.clone());
    let is_git = match &git_paths {
        Ok(_) => true,
        Err(ChangedFilesError::NotARepository | ChangedFilesError::GitMissing(_)) => false,
        Err(_) => fallow_engine::churn::is_git_repo(&probes.root),
    };
    let _ = probes.is_git_repo.set(is_git);

    let is_ci = fallow_engine::ci_env::is_ci();
    if !is_ci {
        crate::impact::impact_identity::warm_project_identity_from_git(
            &probes.root,
            &probes.raw_root,
            git_paths,
        );
    }

    // Combined runs write an impact entry before rendering, and tests use a
    // thread-local config directory that this helper thread does not inherit.
    let snapshot = if !cfg!(test) && !is_ci && snapshot_impact {
        let store = crate::impact::load(&probes.root);
        Some(ImpactSnapshot {
            onboarding_declined: store.onboarding_declined,
            has_due_digest: crate::impact::has_due_digest(&store),
        })
    } else {
        None
    };
    let _ = probes.impact_snapshot.set(snapshot);

    if scope == NextStepsProbes::Full
        && crate::output_runtime::has_workspaces_for(&probes.root) != Some(false)
    {
        let remote_ref = if is_git {
            match common_dir.as_deref() {
                Some(dir) => fallow_engine::repo_refs::default_workspace_ref_with_common_dir(
                    &probes.root,
                    dir,
                ),
                None => fallow_engine::repo_refs::detect_remote_default_ref(&probes.root),
            }
        } else {
            None
        };
        let _ = probes.remote_default_ref.set(remote_ref);
    }
}

fn active_for(root: &Path) -> Option<Arc<Probes>> {
    let active = ACTIVE.lock().ok()?;
    active
        .as_ref()
        .filter(|probes| probes.root == root || probes.raw_root == root)
        .map(Arc::clone)
}

fn compute_short_head(root: &Path) -> Option<String> {
    fallow_engine::repo_refs::short_head_sha(root)
}

fn compute_remote_default_ref(root: &Path, is_git: bool) -> Option<String> {
    if !is_git {
        return None;
    }
    fallow_engine::repo_refs::detect_remote_default_ref(root)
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
    let has_workspaces = crate::output_runtime::has_workspaces_for(root).unwrap_or_else(|| {
        let patterns = crate::output_runtime::workspace_patterns();
        !fallow_engine::discover::discover_workspace_packages_with_patterns(root, &patterns)
            .is_empty()
    });
    if !has_workspaces {
        return None;
    }
    match active_for(root) {
        Some(probes) => probes
            .remote_default_ref
            .get_or_init(|| {
                let is_git = *probes
                    .is_git_repo
                    .get_or_init(|| fallow_engine::churn::is_git_repo(root));
                compute_remote_default_ref(root, is_git)
            })
            .clone(),
        None => {
            let is_git = fallow_engine::churn::is_git_repo(root);
            compute_remote_default_ref(root, is_git)
        }
    }
}

/// Whether a fallow config file exists for `root`.
pub fn has_config_file(root: &Path) -> bool {
    match active_for(root) {
        Some(probes) => *probes
            .has_config_file
            .get_or_init(|| fallow_engine::project_config::find_config_file(root).is_some()),
        None => fallow_engine::project_config::find_config_file(root).is_some(),
    }
}

/// Whether the project declares any auto-discovered external plugin.
pub fn has_external_plugins(root: &Path) -> bool {
    match active_for(root) {
        Some(probes) => *probes.has_external_plugins.get_or_init(|| {
            !fallow_config::discover_external_plugins(&probes.plugin_base, &[]).is_empty()
        }),
        None => !fallow_config::discover_external_plugins(root, &[]).is_empty(),
    }
}

/// Whether onboarding has been declined in the impact store for `root`.
pub fn onboarding_declined(root: &Path) -> bool {
    if let Some(probes) = active_for(root)
        && let Some(Some(snapshot)) = probes.impact_snapshot.get()
    {
        return snapshot.onboarding_declined;
    }
    crate::impact::load(root).onboarding_declined
}

/// Whether a periodic impact digest may be due for `root`.
pub fn may_have_due_digest(root: &Path) -> bool {
    if let Some(probes) = active_for(root)
        && let Some(Some(snapshot)) = probes.impact_snapshot.get()
    {
        return snapshot.has_due_digest;
    }
    true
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

    /// Serialize tests that touch process-global `ACTIVE`.
    static TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn readers_get_the_values_of_the_direct_calls() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let root = std::env::current_dir().expect("current dir");
        let scope = begin(&ProbeRequest {
            root: &root,
            plugin_base: &root,
            next_steps: NextStepsProbes::Full,
            head: true,
            snapshot_impact: false,
        });
        let patterns = crate::output_runtime::workspace_patterns();
        let expected = (
            fallow_engine::churn::is_git_repo(&root),
            fallow_engine::repo_refs::default_workspace_ref(&root, &patterns),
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
    fn relative_begin_root_matches_canonical_reader_root() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let canonical = dunce::canonicalize(".").expect("canonical cwd");
        let scope = begin(&ProbeRequest {
            root: Path::new("."),
            plugin_base: Path::new("."),
            next_steps: NextStepsProbes::Full,
            head: false,
            snapshot_impact: true,
        });
        assert!(active_for(&canonical).is_some());
        assert!(active_for(Path::new(".")).is_some());
        drop(scope);
        assert!(active_for(&canonical).is_none());
    }

    #[test]
    fn a_request_for_nothing_starts_no_probes() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().to_path_buf();
        let _scope = begin(&ProbeRequest {
            root: &root,
            plugin_base: &root,
            next_steps: NextStepsProbes::None,
            head: false,
            snapshot_impact: false,
        });
        assert!(active_for(&root).is_none());
    }

    #[test]
    fn duplication_scope_skips_external_plugin_discovery_and_workspace_ref() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dunce::canonicalize(dir.path()).expect("canonical tempdir");
        std::fs::write(root.join("fallow-plugin-invalid.toml"), "[").expect("write invalid plugin");
        let probes = Probes {
            raw_root: root.clone(),
            plugin_base: root.clone(),
            root,
            is_git_repo: OnceLock::new(),
            remote_default_ref: OnceLock::new(),
            short_head: OnceLock::new(),
            has_config_file: OnceLock::new(),
            has_external_plugins: OnceLock::new(),
            impact_snapshot: OnceLock::new(),
        };
        run_next_step_probes(&probes, NextStepsProbes::Duplication, false);
        assert!(probes.has_config_file.get().is_some());
        assert!(probes.is_git_repo.get().is_some());
        assert!(
            probes.has_external_plugins.get().is_none(),
            "duplication scope must not parse external plugin files"
        );
        assert!(
            probes.remote_default_ref.get().is_none(),
            "duplication scope must not compute remote workspace ref"
        );
        assert!(
            probes.impact_snapshot.get().copied().flatten().is_none(),
            "duplication scope must not snapshot impact digest eligibility early"
        );
    }
}
