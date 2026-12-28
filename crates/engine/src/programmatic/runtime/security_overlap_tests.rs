//! Two `newly-reachable` gates that overlap in one process, as in the MCP
//! server and the Node.js bindings.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Duration;

use super::*;

const PRESET: &str = "node_modules/preset/base.json";

/// The longest wait for the other gate. A gate that fails never arrives, and
/// the test must then fail and not hang.
const MEETING_LIMIT: Duration = Duration::from_mins(2);

/// A barrier that panics when the other gates do not arrive in time.
struct Meeting {
    gates: usize,
    /// The number of arrivals in all rounds.
    arrivals: Mutex<usize>,
    arrived: Condvar,
}

impl Meeting {
    fn of(gates: usize) -> Self {
        Self {
            gates,
            arrivals: Mutex::new(0),
            arrived: Condvar::new(),
        }
    }

    fn wait(&self) {
        let result = {
            let mut arrivals = self.arrivals.lock().unwrap_or_else(PoisonError::into_inner);
            let round_end = (*arrivals / self.gates + 1) * self.gates;
            *arrivals += 1;
            self.arrived.notify_all();
            self.arrived
                .wait_timeout_while(arrivals, MEETING_LIMIT, |arrivals| *arrivals < round_end)
                .unwrap_or_else(PoisonError::into_inner)
                .1
        };
        assert!(!result.timed_out(), "the other gate did not arrive");
    }
}

/// A host that holds each base run open until the other gate has a base run.
struct MeetingHost<'a> {
    inner: &'a ProgrammaticAnalysisContext,
    meet: &'a Meeting,
    base_runs: &'a AtomicUsize,
}

impl SecurityHost for MeetingHost<'_> {
    fn changed_files(
        &self,
        files: &[DiscoveredFile],
    ) -> ProgrammaticResult<Option<FxHashSet<PathBuf>>> {
        self.inner.changed_files(files)
    }

    fn workspace_scope(
        &self,
        root: &Path,
        config: &fallow_config::ResolvedConfig,
        base: bool,
    ) -> ProgrammaticResult<Option<WorkspaceScope>> {
        if base {
            // The base analysis is complete, and its record is not stored yet.
            self.meet.wait();
        }
        self.inner.workspace_scope(root, config, base)
    }

    fn request_outcomes(&self) -> Option<RequestOutcomes> {
        SecurityHost::request_outcomes(self.inner)
    }

    fn resolve_base(
        &self,
        head: &ResolvedRun,
        base_side: crate::resolved_run::BaseSide,
    ) -> ProgrammaticResult<ResolvedRun> {
        self.base_runs.fetch_add(1, Ordering::SeqCst);
        self.meet.wait();
        self.inner.resolve_base(head, base_side)
    }

    fn checkout(
        &self,
        root: &Path,
        base_ref: &str,
        sha: &str,
        patterns: &[String],
    ) -> Option<Box<dyn SecurityCheckout>> {
        self.inner.checkout(root, base_ref, sha, patterns)
    }
}

fn write(root: &Path, path: &str, content: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    std::fs::write(path, content).expect("write");
}

fn git(root: &Path, args: &[&str]) {
    let output = crate::git_fixture::fixture_git_command(root)
        .args(args)
        .output()
        .expect("run git");
    assert!(output.status.success(), "{output:?}");
}

fn commit(root: &Path, message: &str) {
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", message]);
}

/// A repository whose head reaches an HTML sink. The base reaches it too when
/// `reachable_in_base` is true. The analysis reads an installed preset.
fn project(reachable_in_base: bool) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    git(root, &["init", "-q"]);
    let reaches = "import { Markup } from './component';\nexport const render = Markup;\n";
    write(root, ".gitignore", "node_modules\n.fallow\n");
    write(
        root,
        "package.json",
        r#"{
            "name": "app", "private": true, "main": "src/index.ts",
            "dependencies": {"react": "19.0.0"},
            "scripts": {"build": "tsc -p tsconfig.build.json", "types": "tsc -p tsconfig.types.json"}
        }"#,
    );
    // A large config moves the preset lookup to a separate parser thread.
    let config = r#"{"extends":"preset/base.json"}"#;
    write(root, "tsconfig.json", &format!("{config:<16384}"));
    // The script stage resolves the two smaller configs in parallel.
    write(root, "tsconfig.build.json", config);
    write(root, "tsconfig.types.json", config);
    write(root, PRESET, r#"{"compilerOptions":{"jsx":"react-jsx"}}"#);
    write(
        root,
        "src/component.tsx",
        "export const Markup = (props: { html: string }) => (\n  <div dangerouslySetInnerHTML={{ __html: props.html }} />\n);\n",
    );
    write(
        root,
        "src/index.ts",
        if reachable_in_base {
            reaches
        } else {
            "export const render = () => 'ok';\n"
        },
    );
    commit(root, "base");
    write(root, "src/index.ts", reaches);
    write(root, "src/change.ts", "export const marker = 1;\n");
    commit(root, "head");
    dir
}

/// Run the gate. Return its exit code and the number of base runs.
fn gate(root: &Path, meet: &Meeting) -> (u8, usize) {
    let options = SecurityOptions {
        analysis: AnalysisOptions {
            root: Some(root.to_path_buf()),
            changed_since: Some("HEAD~1".to_owned()),
            threads: Some(2),
            ..AnalysisOptions::default()
        },
        flags: SecurityFlags::CANDIDATES,
        gate: Some(SecurityGateMode::NewlyReachable),
        ..SecurityOptions::default()
    };
    let context = resolve_programmatic_analysis_context(&options.analysis).expect("context");
    let base_runs = AtomicUsize::new(0);
    let host = MeetingHost {
        inner: &context,
        meet,
        base_runs: &base_runs,
    };
    let run = context
        .install(|| {
            let inputs = run::run_inputs(
                &options.analysis,
                &run::ProgrammaticEntry::Security,
                run::RouteSettings::default(),
            );
            let resolved = crate::resolved_run::resolve_run(&inputs)
                .map_err(|error| run::programmatic_error(&error))?;
            PreparedSecurity {
                options: &options,
                run: &resolved,
                changed_since: context.changed_since(),
                diff: context.diff_index(),
                host: &host,
            }
            .execute()
        })
        .expect("security report");
    (run.exit_code, base_runs.into_inner())
}

/// Each base cache entry names the installed files of its own project only. So
/// a change in one project does not make the entry of the other one stale.
/// `run_both` runs its two gates at the same time.
fn assert_separate_base_cache_entries(
    run_both: impl FnOnce(&(dyn Fn(&Path) -> (u8, usize) + Sync), [&Path; 2]) -> [(u8, usize); 2],
) {
    let [passes, fails] = [true, false].map(project);
    let together = Meeting::of(2);
    let first = run_both(&|root| gate(root, &together), [passes.path(), fails.path()]);
    assert_eq!(first, [(0, 1), (8, 1)]);

    write(
        fails.path(),
        PRESET,
        r#"{"compilerOptions":{"jsx":"preserve"}}"#,
    );

    let alone = Meeting::of(1);
    assert_eq!(gate(passes.path(), &alone), (0, 0), "a stored base");
    assert_eq!(gate(fails.path(), &alone), (8, 1), "a stale base");
    assert_eq!(gate(fails.path(), &alone), (8, 0), "a stored base");
}

#[test]
fn overlapping_gates_keep_separate_base_cache_entries() {
    assert_separate_base_cache_entries(|gate, [passes, fails]| {
        std::thread::scope(|scope| {
            let other = scope.spawn(|| gate(fails));
            [gate(passes), other.join().expect("gate")]
        })
    });
}

/// A host can start both gates on the workers of one pool of its own. Each
/// gate then builds its pool on a thread of the same outer pool.
#[test]
fn overlapping_gates_in_one_outer_pool_keep_separate_base_cache_entries() {
    let outer = crate::thread_pool::worker_pool_builder(2)
        .build()
        .expect("outer pool");
    assert_separate_base_cache_entries(|gate, [passes, fails]| {
        outer
            .install(|| rayon::join(|| gate(passes), || gate(fails)))
            .into()
    });
}
