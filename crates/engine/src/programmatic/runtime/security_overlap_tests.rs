//! Two `newly-reachable` gates that overlap in one process, as in the MCP
//! server and the Node.js bindings.

use std::process::Command;
use std::sync::Barrier;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

const PRESET: &str = "node_modules/preset/base.json";

/// A host that holds each base run open until the other gate has a base run.
struct MeetingHost<'a> {
    inner: &'a ProgrammaticAnalysisContext,
    meet: &'a Barrier,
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

fn commit(root: &Path, message: &str) {
    for args in [
        &["add", "."][..],
        &[
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            message,
        ],
    ] {
        let output = Command::new("git")
            .current_dir(root)
            .args(args)
            .output()
            .expect("run git");
        assert!(output.status.success(), "{output:?}");
    }
}

/// A repository whose head reaches an HTML sink. The base reaches it too when
/// `reachable_in_base` is true. The analysis reads an installed preset.
fn project(reachable_in_base: bool) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    let init = Command::new("git")
        .current_dir(root)
        .args(["init", "-q"])
        .status()
        .expect("run git");
    assert!(init.success());
    let reaches = "import { Markup } from './component';\nexport const render = Markup;\n";
    write(root, ".gitignore", "node_modules\n.fallow\n");
    write(
        root,
        "package.json",
        r#"{"name":"app","private":true,"main":"src/index.ts","dependencies":{"react":"19.0.0"}}"#,
    );
    write(root, "tsconfig.json", r#"{"extends":"preset/base.json"}"#);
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
fn gate(root: &Path, meet: &Barrier) -> (u8, usize) {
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
#[test]
fn overlapping_gates_keep_separate_base_cache_entries() {
    let [passes, fails] = [true, false].map(project);
    let together = Barrier::new(2);
    let first = std::thread::scope(|scope| {
        let other = scope.spawn(|| gate(fails.path(), &together));
        (gate(passes.path(), &together), other.join().expect("gate"))
    });
    assert_eq!(first, ((0, 1), (8, 1)));

    write(
        fails.path(),
        PRESET,
        r#"{"compilerOptions":{"jsx":"preserve"}}"#,
    );

    let alone = Barrier::new(1);
    assert_eq!(gate(passes.path(), &alone), (0, 0), "a stored base");
    assert_eq!(gate(fails.path(), &alone), (8, 1), "a stale base");
    assert_eq!(gate(fails.path(), &alone), (8, 0), "a stored base");
}
