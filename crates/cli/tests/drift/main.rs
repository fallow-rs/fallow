#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a failed fixture step must abort the case with its message"
)]

//! Differential drift harness.
//!
//! Generates small projects, runs them through the CLI, the MCP server and
//! `fallow_engine` in-process, and checks the invariants that
//! `docs/development/drift-contract.md` marks as checked by the harness.
//!
//! - `FALLOW_DRIFT_CASES`: cases per invariant (default [`DEFAULT_CASES`]).
//! - `FALLOW_DRIFT_SEED`: a number, or `random`. The default is a fixed seed.
//!
//! The harness needs the `fallow-mcp` and `fallow-lsp` binaries next to the
//! `fallow` binary: run `cargo build -p fallow-mcp -p fallow-lsp` before
//! `cargo test -p fallow-cli --test drift`.

mod clone_controls;
mod clones;
#[path = "../common/mod.rs"]
mod common;
mod controls;
mod in_memory_audit;
mod invariants;
mod keys;
mod lsp;
mod model;
mod public_names;
mod surfaces;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use proptest::test_runner::{
    Config, FileFailurePersistence, RngSeed, TestCaseError, TestError, TestRunner,
};
use serde_json::Value;
use tempfile::TempDir;

use crate::clones::{
    base_clone_groups, case_min_lines, clone_holds_added_line, clone_line_counts, clone_spans,
    clone_texts,
};
use crate::invariants::{Verdict, VerdictRuns};
use crate::keys::{
    AuditKeys, FindingKey, IdentifiedFinding, KeySet, audit_keys, combined_keys,
    dead_code_finding_ids, security_finding_ids,
};
use crate::model::{Materialized, ProjectModel, SELECTED_WORKSPACE, project_strategy};
use crate::surfaces::{
    Analysis, McpPath, McpServer, Scope, api_audit, api_audit_with_health,
    api_dead_code_envelope_with_baseline, api_envelope, api_finding_id_query, api_security,
    architecture_envelopes, architecture_keys, cli_analysis_envelope, cli_audit,
    cli_audit_skipping, cli_combined, cli_envelope, cli_finding_id_query, cli_human_verdict_code,
    cli_keys, cli_save_baseline, cli_security, cli_verdict_envelope, mcp_audit, mcp_audit_skipping,
    mcp_bin, mcp_envelope, mcp_finding_id_query, mcp_security, mcp_supports, run_cli,
    run_cli_format,
};

/// Cases per invariant when `FALLOW_DRIFT_CASES` is unset. Small, so the
/// blocking PR job stays within a few minutes.
const DEFAULT_CASES: u32 = 6;
/// The fixed seed of the blocking PR job.
const DEFAULT_SEED: u64 = 0x00fa_1107_d21f;
/// Shrink steps before the harness reports the smallest case found so far.
const MAX_SHRINK_ITERS: u32 = 96;
/// The base commit of every generated project, as seen from its head commit.
const BASE_REF: &str = "HEAD~1";
/// Failing seeds land here and replay first on the next run.
static REGRESSIONS: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    let dir = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
    format!("{dir}/tests/drift/drift.proptest-regressions")
});

fn case_count() -> u32 {
    std::env::var("FALLOW_DRIFT_CASES").map_or(DEFAULT_CASES, |value| {
        // Zero cases would pass every invariant without a run.
        match value.parse::<u32>() {
            Ok(0) | Err(_) => {
                panic!("FALLOW_DRIFT_CASES must be a positive number, got {value:?}")
            }
            Ok(cases) => cases,
        }
    })
}

fn seed() -> u64 {
    match std::env::var("FALLOW_DRIFT_SEED").as_deref() {
        Err(_) => DEFAULT_SEED,
        Ok("random") => std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(DEFAULT_SEED, |elapsed| elapsed.as_nanos() as u64),
        Ok(value) => value.parse().unwrap_or_else(|_| {
            panic!("FALLOW_DRIFT_SEED must be a number or `random`, got {value:?}")
        }),
    }
}

/// Run `check` over generated projects and panic with the shrunk case on failure.
fn run_invariant(name: &str, check: impl Fn(&ProjectModel) -> Verdict) {
    mcp_bin();
    let cases = case_count();
    let seed = seed();
    let config = Config {
        cases,
        max_shrink_iters: MAX_SHRINK_ITERS,
        rng_seed: RngSeed::Fixed(seed),
        failure_persistence: Some(Box::new(FileFailurePersistence::Direct(
            REGRESSIONS.as_str(),
        ))),
        ..Config::default()
    };
    let mut runner = TestRunner::new(config);
    let outcome = runner.run(&project_strategy(), |model| {
        check(&model).map_err(TestCaseError::fail)
    });
    match outcome {
        Ok(()) => {}
        Err(TestError::Fail(reason, model)) => panic!(
            "{name} failed (FALLOW_DRIFT_SEED={seed}, FALLOW_DRIFT_CASES={cases}).\n\
             Shrunk case:\n{reason}\n\nModel: {model:#?}"
        ),
        Err(TestError::Abort(reason)) => {
            panic!("{name} aborted (FALLOW_DRIFT_SEED={seed}): {reason}")
        }
    }
}

/// One materialized project in its own temporary directory.
struct Project {
    _dir: TempDir,
    root: PathBuf,
    scratch: PathBuf,
    files: Materialized,
    uses_git: bool,
}

impl Project {
    fn new(model: &ProjectModel, suppressions: bool) -> Self {
        Self::from_files(model.materialize(suppressions))
    }

    /// Materialize only the head commit files without initializing a git
    /// repository. Used by invariants that never read git history.
    fn new_without_git(model: &ProjectModel, suppressions: bool) -> Self {
        Self::from_head_files(model.materialize(suppressions))
    }

    /// A project from rendered files, initialized as a two-commit git repo,
    /// for a fixed case that needs git history or a custom config file.
    fn from_files(files: Materialized) -> Self {
        Self::materialize_dir(files, true)
    }

    /// A project from rendered head files without git initialization.
    fn from_head_files(files: Materialized) -> Self {
        Self::materialize_dir(files, false)
    }

    fn materialize_dir(files: Materialized, uses_git: bool) -> Self {
        let dir = tempfile::tempdir().expect("create case dir");
        let base = dunce::canonicalize(dir.path()).expect("canonicalize case dir");
        let root = base.join("project");
        let scratch = base.join("scratch");
        std::fs::create_dir_all(&root).expect("create project dir");
        std::fs::create_dir_all(&scratch).expect("create scratch dir");
        if uses_git {
            model::write_repository(&root, &files);
        } else {
            // An empty `.git` directory stops upward `.gitignore` and
            // repository discovery without spawning git.
            std::fs::create_dir(root.join(".git")).expect("create .git boundary marker");
            model::write_files(&root, &files.head);
        }
        Self {
            _dir: dir,
            root,
            scratch,
            files,
            uses_git,
        }
    }

    /// The files that changed between the base and the head commit, as git
    /// reports them for `--changed-since`, relative to the project root.
    fn changed_files(&self) -> Vec<String> {
        assert!(
            self.uses_git,
            "changed_files requires a git-initialized Project"
        );
        model::git(
            &self.root,
            &["diff", "--name-only", &format!("{BASE_REF}...HEAD")],
        )
        .lines()
        .map(str::to_string)
        .collect()
    }

    /// The renames between the base and the head commit, as git detects them
    /// for `fallow audit`: the same `diff --name-status --find-renames` over
    /// the committed range, so the default similarity threshold applies. A
    /// model rename with an edit that drops the similarity below the
    /// threshold is a delete plus an add here, as it is for audit.
    fn git_renames(&self) -> Vec<(String, String)> {
        assert!(
            self.uses_git,
            "git_renames requires a git-initialized Project"
        );
        let output = model::git(
            &self.root,
            &[
                "diff",
                "--name-status",
                "-z",
                "--find-renames",
                "--end-of-options",
                &format!("{BASE_REF}...HEAD"),
            ],
        );
        let mut fields = output.split('\0').filter(|field| !field.is_empty());
        let mut renames = Vec::new();
        while let Some(status) = fields.next() {
            let Some(first) = fields.next() else {
                break;
            };
            if status.starts_with('R') || status.starts_with('C') {
                let Some(second) = fields.next() else {
                    break;
                };
                if status.starts_with('R') {
                    renames.push((first.to_string(), second.to_string()));
                }
            }
        }
        renames
    }

    /// The added line ranges of each head file, inclusive, from the same
    /// zero-context diff against the base commit that audit reads for the
    /// clone-group demotion.
    fn added_lines(&self) -> BTreeMap<String, Vec<(u64, u64)>> {
        let diff = model::git(
            &self.root,
            &[
                "diff",
                "--relative",
                "--unified=0",
                "--end-of-options",
                BASE_REF,
            ],
        );
        let mut added: BTreeMap<String, Vec<(u64, u64)>> = BTreeMap::new();
        let mut file: Option<String> = None;
        for line in diff.lines() {
            if let Some(path) = line.strip_prefix("+++ ") {
                file = path.strip_prefix("b/").map(str::to_string);
                continue;
            }
            let (Some(path), Some(hunk)) = (&file, line.strip_prefix("@@ ")) else {
                continue;
            };
            let Some(new_side) = hunk.split(' ').find_map(|field| field.strip_prefix('+')) else {
                continue;
            };
            let (start, count) = new_side.split_once(',').unwrap_or((new_side, "1"));
            let (Ok(start), Ok(count)) = (start.parse::<u64>(), count.parse::<u64>()) else {
                continue;
            };
            if count > 0 {
                added
                    .entry(path.clone())
                    .or_default()
                    .push((start, start + count - 1));
            }
        }
        added
    }

    /// Prefix a failure with the files of the case, so the report stands alone.
    fn explain(&self, verdict: Verdict) -> Verdict {
        verdict.map_err(|err| {
            format!(
                "{err}\n\nProject (head commit):\n{}",
                model::describe(&self.files)
            )
        })
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        if !self.uses_git {
            return;
        }
        common::remove_audit_caches_owned_by(&self.root);
    }
}

thread_local! {
    static SERVER: RefCell<Option<McpServer>> = const { RefCell::new(None) };
    static TYPED_SERVER: RefCell<Option<McpServer>> = const { RefCell::new(None) };
}

/// Run `f` with this test thread's MCP server, and start it on first use.
fn with_server<T>(f: impl FnOnce(&mut McpServer) -> T) -> T {
    SERVER.with(|cell| {
        let mut slot = cell.borrow_mut();
        let server = slot.get_or_insert_with(McpServer::start);
        f(server)
    })
}

/// Run `f` with this test thread's typed-only MCP server (see
/// [`McpServer::start_typed_only`]), and start it on first use.
fn with_typed_server<T>(f: impl FnOnce(&mut McpServer) -> T) -> T {
    TYPED_SERVER.with(|cell| {
        let mut slot = cell.borrow_mut();
        let server = slot.get_or_insert_with(McpServer::start_typed_only);
        f(server)
    })
}

/// Every surface for one analysis under one scope, labelled for a diff.
fn all_surfaces(analysis: Analysis, project: &Project, scope: &Scope) -> Vec<(String, KeySet)> {
    surface_keys(analysis, &surface_envelopes(analysis, project, scope))
}

/// The envelope of every surface for one analysis under one scope, labelled
/// for a diff. The CLI comes first.
fn surface_envelopes(analysis: Analysis, project: &Project, scope: &Scope) -> Vec<(String, Value)> {
    let root = &project.root;
    let mut results = vec![
        (
            "CLI".to_string(),
            cli_analysis_envelope(analysis, root, scope, None),
        ),
        (
            "fallow_engine".to_string(),
            api_envelope(analysis, root, scope),
        ),
    ];
    if mcp_supports(analysis, scope) {
        for path in [McpPath::Typed, McpPath::CliFallback] {
            let envelope = with_server(|server| {
                mcp_envelope(server, path, analysis, root, scope, &project.scratch)
            });
            results.push((format!("MCP {path:?}"), envelope));
        }
    }
    results
}

/// The finding keys of each labelled envelope.
fn surface_keys(analysis: Analysis, envelopes: &[(String, Value)]) -> Vec<(String, KeySet)> {
    envelopes
        .iter()
        .map(|(label, envelope)| (label.clone(), analysis.keys(envelope)))
        .collect()
}

/// The dead-code or architecture findings with their ids for each surface.
fn surface_ids(envelopes: &[(String, Value)]) -> Vec<(String, Vec<IdentifiedFinding>)> {
    envelopes
        .iter()
        .map(|(label, envelope)| (label.clone(), dead_code_finding_ids(envelope)))
        .collect()
}

/// I10 on one set of envelopes. Each run has an id on every finding
/// and no duplicate id, and every surface reports the ids of the first one.
fn ids_sound_and_equal(context: &str, results: &[(String, Vec<IdentifiedFinding>)]) -> Verdict {
    for (label, findings) in results {
        invariants::i10_ids_present_and_unique(&format!("{context}, {label}"), findings)?;
    }
    invariants::i10_ids_agree(&format!("{context}: finding ids differ"), results)
}

#[test]
fn a_failed_fixture_git_command_reports_the_missing_directory() {
    let dir = tempfile::tempdir().expect("create case dir");
    let root = dir.path().join("project");
    std::fs::create_dir_all(&root).expect("create project dir");
    model::git(&root, &["init", "-q", "-b", "main"]);
    std::fs::remove_dir_all(root.join(".git/objects")).expect("remove objects dir");
    std::fs::write(root.join("a.ts"), "export const a = 1;\n").expect("write file");

    let message = std::panic::catch_unwind(|| model::git(&root, &["add", "-A"]))
        .expect_err("git add without an object directory fails");
    let message = message
        .downcast_ref::<String>()
        .expect("the panic message is a string");
    assert!(
        message.contains(".git=present .git/objects=missing"),
        "{message}"
    );
}

#[test]
#[ignore = "needs the fallow-mcp binary; run with: cargo build -p fallow-mcp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn i1_dead_code_output_is_independent_of_thread_count() {
    run_invariant("I1", |model| {
        let project = Project::new_without_git(model, true);
        let single = run_cli(
            &project.root,
            &["dead-code".into(), "--threads".into(), "1".into()],
        );
        let dead_code = run_cli(&project.root, &["dead-code".to_string()]);
        cli_envelope(&dead_code);
        project.explain(invariants::i1_reports_identical(&single, &dead_code))
    });
}

#[test]
#[ignore = "needs the fallow-mcp binary; run with: cargo build -p fallow-mcp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn i14_architecture_and_dead_code_have_distinct_rules() {
    run_invariant("I14", |model| {
        let project = Project::new_without_git(model, true);
        for grouped in [false, true] {
            let group_by: &[&str] = if grouped {
                &["--group-by", "directory"]
            } else {
                &[]
            };
            let mut architecture_args = vec!["architecture".to_string()];
            architecture_args.extend(group_by.iter().map(|arg| (*arg).to_string()));
            let architecture = run_cli(&project.root, &architecture_args);
            let mut dead_args = vec!["dead-code".to_owned()];
            dead_args.extend(group_by.iter().map(|arg| (*arg).to_string()));
            let dead_code = run_cli(&project.root, &dead_args);
            cli_envelope(&dead_code);
            project.explain(invariants::i14_separate_reports(
                &architecture,
                &dead_code,
                grouped,
            ))?;
        }
        Ok(())
    });
}

#[test]
#[ignore = "needs the fallow-mcp binary; run with: cargo build -p fallow-mcp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn i2_finding_sets_agree_across_surfaces() {
    run_invariant("I2/I10", |model| {
        let project = Project::new_without_git(model, true);
        for analysis in Analysis::ALL {
            let envelopes = surface_envelopes(analysis, &project, &Scope::default());
            let results = surface_keys(analysis, &envelopes);
            project.explain(invariants::surfaces_agree(
                &format!("{analysis:?} finding sets differ"),
                &results,
            ))?;
            if analysis == Analysis::DeadCode {
                project.explain(ids_sound_and_equal("dead-code", &surface_ids(&envelopes)))?;
            }
        }
        Ok(())
    });
}

/// I2 for `fallow architecture`: the CLI, `fallow_engine::programmatic::run_architecture` and
/// both paths of the MCP `check_architecture` tool report the same findings
/// with the same finding ids, all under `kind: "architecture"`.
#[test]
#[ignore = "needs the fallow-mcp binary; run with: cargo build -p fallow-mcp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn i2_architecture_finding_sets_agree_across_surfaces() {
    run_invariant("I2", |model| {
        let project = Project::new_without_git(model, true);
        let empty_baseline = write_empty_dead_code_baseline(&project.scratch);
        let envelopes = with_server(|server| {
            architecture_envelopes(server, &project.root, &empty_baseline, None)
        });
        project.explain(invariants::surfaces_agree(
            "architecture finding sets differ",
            &architecture_keys(&envelopes),
        ))?;
        project.explain(ids_sound_and_equal(
            "architecture",
            &surface_ids(&envelopes),
        ))
    });
}

/// Write a dead-code baseline with no entries into `scratch`. The baseline JSON
/// is produced once per test process from an empty project whose temporary
/// directory is dropped immediately, avoiding both repeated CLI spawns and a
/// leaked static `TempDir`.
fn write_empty_dead_code_baseline(scratch: &std::path::Path) -> PathBuf {
    static BASELINE_JSON: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let contents = BASELINE_JSON.get_or_init(|| {
        let dir = tempfile::tempdir().expect("create empty baseline dir");
        let empty = dir.path().join("empty-project");
        let target = dir.path().join("empty-dead-code-baseline.json");
        std::fs::create_dir_all(&empty).expect("create empty project");
        std::fs::create_dir(empty.join(".git")).expect("create .git boundary marker");
        std::fs::write(empty.join("package.json"), r#"{"name":"empty"}"#)
            .expect("write empty manifest");
        cli_save_baseline(Analysis::DeadCode, &empty, &target);
        std::fs::read_to_string(&target).expect("read empty dead-code baseline")
    });
    let target = scratch.join("empty-dead-code-baseline.json");
    std::fs::write(&target, contents).expect("write empty dead-code baseline");
    target
}

/// The group fields that a `--group` selector and a `--trend-from` baseline
/// decide: the kept keys, the echoed selector, and the trend status per group.
fn grouped_health_view(envelope: &Value) -> Value {
    let groups: Vec<Value> = envelope["groups"]
        .as_array()
        .map(|groups| {
            groups
                .iter()
                .map(|group| {
                    serde_json::json!({
                        "key": group["key"],
                        "trend_status": group["trend_status"],
                        "severity_critical_count": group["severity_critical_count"],
                        "hotspot_count": group["hotspot_count"],
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    serde_json::json!({
        "group_filter": envelope["group_filter"],
        "groups": groups,
        "group_request": envelope["request_outcomes"]["group-filter"]["scope_size"],
    })
}

/// `--group` and `--trend-from` on `health --group-by directory` give the same
/// groups, selector echo and group trend status through the CLI and through
/// the MCP `check_health` tool (`group`, `trend_from`).
#[test]
#[ignore = "needs the fallow-mcp binary; run with: cargo build -p fallow-mcp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn i13_group_selector_and_trend_baseline_agree_across_surfaces() {
    run_invariant("I13", |model| {
        let project = Project::new_without_git(model, true);
        let root = &project.root;
        let snapshot = project.scratch.join("group-baseline.json");
        let _ = std::fs::remove_file(&snapshot);
        let saved = cli_envelope(&run_cli(
            root,
            &[
                "health".to_string(),
                "--group-by".to_string(),
                "directory".to_string(),
                "--score".to_string(),
                "--save-snapshot".to_string(),
                snapshot.display().to_string(),
            ],
        ));
        let Some(first) = saved["groups"]
            .as_array()
            .and_then(|groups| groups.first())
            .and_then(|group| group["key"].as_str())
            .map(str::to_owned)
        else {
            return Ok(());
        };
        let selector = format!("{first},!does-not-exist");
        let cli = cli_envelope(&run_cli(
            root,
            &[
                "health".to_string(),
                "--group-by".to_string(),
                "directory".to_string(),
                "--group".to_string(),
                selector.clone(),
                "--trend-from".to_string(),
                snapshot.display().to_string(),
            ],
        ));
        let mcp = with_server(|server| {
            server.call_tool(
                "analyze",
                &serde_json::json!({
                    "kind":"health",
                    "root": root.display().to_string(),
                    "no_cache": true,
                    "group_by": "directory",
                    "group": selector,
                    "trend_from": snapshot.display().to_string(),
                }),
            )
        });
        let (cli_view, mcp_view) = (grouped_health_view(&cli), grouped_health_view(&mcp));
        if cli_view != mcp_view {
            return project.explain(Err(format!(
                "grouped health selection differs\nCLI: {cli_view:#}\nMCP: {mcp_view:#}"
            )));
        }
        if cli_view["groups"]
            .as_array()
            .is_none_or(|groups| groups.len() != 1 || groups[0]["trend_status"] != "compared")
        {
            return project.explain(Err(format!(
                "the selector must keep one compared group: {cli_view:#}"
            )));
        }
        Ok(())
    });
}

/// A well-formed id that no generated project reports.
const UNKNOWN_FINDING_ID: &str = "dc1:unused-export:0000000000000000";

#[test]
#[ignore = "needs the fallow-mcp binary; run with: cargo build -p fallow-mcp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn i11_finding_id_queries_agree_across_surfaces() {
    run_invariant("I11", |model| {
        let project = Project::new_without_git(model, true);
        let root = &project.root;
        let full = cli_envelope(&run_cli(root, &["dead-code".to_string()]));
        // Every other id, so the query drops findings as well as keeps them.
        let expected: Vec<String> = invariants::reported_finding_ids(&full)
            .into_iter()
            .step_by(2)
            .collect();
        let mut requested = expected.clone();
        requested.push(UNKNOWN_FINDING_ID.to_string());

        let query = |server: &mut McpServer, path| {
            mcp_finding_id_query(server, path, root, &requested, &project.scratch)
        };
        let runs = [
            (
                "CLI".to_string(),
                cli_finding_id_query(root, &requested, None),
            ),
            (
                "fallow_engine".to_string(),
                api_finding_id_query(root, &requested),
            ),
            (
                "MCP Typed".to_string(),
                with_typed_server(|server| query(server, McpPath::Typed)),
            ),
        ];
        project.explain(invariants::i11_finding_id_query_agrees(&runs, &expected))?;

        // Even an empty baseline makes the query inconclusive. Give the CLI
        // and the MCP fallback the same file to compare the complete verdict.
        let baseline_runs = [
            (
                "CLI with baseline".to_string(),
                cli_finding_id_query(root, &requested, Some(&project.scratch)),
            ),
            (
                "MCP CliFallback".to_string(),
                with_server(|server| query(server, McpPath::CliFallback)),
            ),
        ];
        project.explain(invariants::i11_finding_id_query_agrees(
            &baseline_runs,
            &expected,
        ))
    });
}

/// The workspace package that holds the first import of the package cycle
/// control.
const CYCLE_WORKSPACE: &str = "@drift/a";

/// Positive control of I10 for `package_cycles`. The generator imports only
/// inside one package, so it never makes a package cycle. This fixed project
/// has one: `@drift/a` imports `@drift/b` and `@drift/b` imports `@drift/a`.
/// Every surface must report the cycle with the same `dc1:package-cycle:` id,
/// without a scope and with `--workspace @drift/a`, and the scoped run keeps
/// the id of the unscoped run.
#[test]
#[ignore = "needs the fallow-mcp binary; run with: cargo build -p fallow-mcp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn i10_control_covers_package_cycles() {
    mcp_bin();
    let project = Project::from_head_files(package_cycle_files());
    let empty_baseline = write_empty_dead_code_baseline(&project.scratch);
    let mut unscoped_ids = Vec::new();
    for workspace in [None, Some(CYCLE_WORKSPACE)] {
        let context = format!("package cycle control with workspace {workspace:?}");
        let envelopes = with_server(|server| {
            architecture_envelopes(server, &project.root, &empty_baseline, workspace)
        });
        let ids = surface_ids(&envelopes);
        project
            .explain(ids_sound_and_equal(&context, &ids))
            .unwrap_or_else(|err| panic!("{err}"));
        let cycle = ids[0]
            .1
            .iter()
            .find(|(key, _)| key.kind == "package_cycles");
        assert!(
            cycle.is_some_and(|(key, id)| {
                key.symbol == "@drift/a -> @drift/b"
                    && id
                        .as_deref()
                        .is_some_and(|id| id.starts_with("dc1:package-cycle:"))
            }),
            "{context}: no package cycle with a dc1:package-cycle id: {:?}",
            ids[0].1
        );
        if workspace.is_none() {
            unscoped_ids = ids[0].1.clone();
        } else {
            project
                .explain(invariants::ids_kept(
                    &context,
                    "scoped run",
                    &ids[0].1,
                    "unscoped run",
                    &unscoped_ids,
                ))
                .unwrap_or_else(|err| panic!("{err}"));
        }
    }
}

/// Two workspace packages that import each other, plus an unused export, so
/// the run has a package cycle and one other finding.
fn package_cycle_files() -> Materialized {
    let manifest = |name: &str, other: &str| {
        format!(
            r#"{{"name":"{name}","type":"module","exports":{{"./*":"./src/*.ts"}},"dependencies":{{"{other}":"workspace:*"}}}}"#
        )
    };
    let files: BTreeMap<String, String> = [
        (
            "package.json",
            r#"{"name":"drift-cycle","private":true,"workspaces":["packages/*"]}"#.to_string(),
        ),
        ("packages/a/package.json", manifest("@drift/a", "@drift/b")),
        ("packages/b/package.json", manifest("@drift/b", "@drift/a")),
        (
            "packages/a/src/x.ts",
            "import { y } from \"@drift/b/y\";\nexport const x = () => y();\n".to_string(),
        ),
        (
            "packages/a/src/w.ts",
            "export const w = () => \"w\";\nexport const unusedW = 1;\n".to_string(),
        ),
        (
            "packages/b/src/y.ts",
            "export const y = () => \"y\";\n".to_string(),
        ),
        (
            "packages/b/src/z.ts",
            "import { w } from \"@drift/a/w\";\nexport const z = () => w();\n".to_string(),
        ),
    ]
    .into_iter()
    .map(|(path, content)| (path.to_string(), content))
    .collect();
    Materialized {
        base: files.clone(),
        head: files,
        renames: Vec::new(),
    }
}

/// Positive control of I10. The fixed project has dead-code findings, so the
/// id checks see real ids. Without this control, a generator that makes no
/// dead-code finding passes I10 without a real check.
#[test]
fn i10_control_sees_an_id_on_every_finding() {
    let project = Project::new_without_git(&fixed_model(false), true);
    let scope = Scope::default();
    let results = vec![
        (
            "CLI".to_string(),
            dead_code_finding_ids(&cli_analysis_envelope(
                Analysis::DeadCode,
                &project.root,
                &scope,
                None,
            )),
        ),
        (
            "fallow_engine".to_string(),
            dead_code_finding_ids(&api_envelope(Analysis::DeadCode, &project.root, &scope)),
        ),
    ];
    assert!(
        results[0].1.len() > 1,
        "the fixed project has too few dead-code findings: {:?}",
        results[0].1
    );
    project
        .explain(ids_sound_and_equal("fixed project", &results))
        .unwrap_or_else(|err| panic!("{err}"));
}

/// A project with security candidates: a config that turns both security
/// rules on, and four sinks in two files. Two of the sinks are on one line,
/// so the id must tell them apart by column.
fn security_files() -> Materialized {
    let files: BTreeMap<String, String> = [
        (
            "package.json",
            r#"{"name":"drift-security","main":"src/index.ts"}"#,
        ),
        (
            ".fallowrc.json",
            r#"{"rules":{"security-sinks":"warn","server-leaks":"warn"}}"#,
        ),
        (
            "src/index.ts",
            "import { evaluate, twice } from \"./sink\";\nimport { build } from \"./build\";\nexport const run = (a: string, b: string) => [evaluate(a), twice(a, b), build(b)];\n",
        ),
        (
            "src/sink.ts",
            "export const evaluate = (input: string): unknown => eval(input);\nexport const twice = (a: string, b: string): unknown => [eval(a), eval(b)];\n",
        ),
        (
            "src/build.ts",
            "export const build = (body: string): unknown => new Function(body);\n",
        ),
    ]
    .into_iter()
    .map(|(path, content)| (path.to_string(), content.to_string()))
    .collect();
    Materialized {
        base: files.clone(),
        head: files,
        renames: Vec::new(),
    }
}

/// I12 on the security project: each run has a well-formed, unique id on
/// every security finding, and every surface reports the ids of the CLI.
fn security_ids_agree(project: &Project, with_mcp: bool) {
    let root = &project.root;
    let mut results = vec![
        ("CLI".to_string(), security_finding_ids(&cli_security(root))),
        (
            "fallow_engine".to_string(),
            security_finding_ids(&api_security(root)),
        ),
    ];
    if with_mcp {
        let envelope = with_server(|server| mcp_security(server, root));
        results.push(("MCP".to_string(), security_finding_ids(&envelope)));
    }
    assert!(
        results[0].1.len() >= 3,
        "the security project has too few security findings: {:?}",
        results[0].1
    );
    let verdict = results
        .iter()
        .try_for_each(|(label, findings)| {
            invariants::i12_security_ids_present_and_unique(&format!("security, {label}"), findings)
        })
        .and_then(|()| invariants::i10_ids_agree("security: finding ids differ", &results));
    project
        .explain(verdict)
        .unwrap_or_else(|err| panic!("{err}"));
}

/// I12 on the CLI and `fallow_engine`, without the MCP binary.
#[test]
fn i12_control_security_ids_agree_on_cli_and_api() {
    security_ids_agree(&Project::from_head_files(security_files()), false);
}

/// I12: every security finding has the same `finding_id` on the CLI, MCP and
/// `fallow_engine`.
#[test]
#[ignore = "needs the fallow-mcp binary; run with: cargo build -p fallow-mcp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn i12_security_ids_agree_across_surfaces() {
    mcp_bin();
    security_ids_agree(&Project::from_head_files(security_files()), true);
}

#[test]
#[ignore = "needs the fallow-mcp binary; run with: cargo build -p fallow-mcp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn i4_audit_splits_the_changed_head_findings() {
    run_invariant("I4", |model| {
        let project = Project::new(model, true);
        let audit = audit_keys(&cli_audit(&project.root));
        project.explain(invariants::i4_audit_attribution(
            &expected_audit_split(&project),
            &audit,
        ))
    });
}

#[test]
#[ignore = "needs the fallow-mcp binary; run with: cargo build -p fallow-mcp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn i5_audit_agrees_across_surfaces() {
    run_invariant("I5", |model| {
        let project = Project::new(model, true);
        let results = vec![
            ("CLI".to_string(), audit_keys(&cli_audit(&project.root))),
            (
                "MCP Typed".to_string(),
                audit_keys(&with_typed_server(|server| {
                    mcp_audit(server, &project.root)
                })),
            ),
            (
                "fallow_engine".to_string(),
                audit_keys(&api_audit(&project.root)),
            ),
        ];
        project.explain(invariants::i5_audit_surfaces_agree(&results))
    });
}

/// I2 and I5 under a config that turns on type-aware analysis. The generator
/// writes no config file, so without this case no surface reads
/// `typeAware.enabled` or `audit.typeAware`.
///
/// The harness has no type-aware companion, so the CLI degrades: it records
/// `_meta.type_aware` with `executed: false` and keeps the syntactic findings.
/// `fallow_engine` refuses the config with a stable code, and each MCP tool falls
/// back to the CLI. The MCP envelope then carries the `_meta.type_aware` of
/// the CLI. A typed run would carry none.
#[test]
#[ignore = "needs the fallow-mcp binary; run with: cargo build -p fallow-mcp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn type_aware_config_agrees_across_surfaces() {
    for config in [
        r#"{ "typeAware": { "enabled": true } }"#,
        r#"{ "audit": { "typeAware": true } }"#,
    ] {
        let project = audit_config_project(config);
        let root = &project.root;

        let cli = cli_audit(root);
        let mcp = with_server(|server| mcp_audit(server, root));
        assert_type_aware_meta_agrees(&format!("audit, {config}"), &cli, &mcp);
        project
            .explain(invariants::i5_audit_surfaces_agree(&[
                ("CLI".to_string(), audit_keys(&cli)),
                ("MCP".to_string(), audit_keys(&mcp)),
            ]))
            .unwrap_or_else(|err| panic!("{err}"));
        assert_api_refuses(
            config,
            fallow_engine::programmatic::run_audit(&fallow_engine::programmatic::AuditOptions {
                analysis: api_analysis(root),
                base: Some(surfaces::AUDIT_BASE_REF.to_string()),
                ..fallow_engine::programmatic::AuditOptions::default()
            })
            .map(drop),
        );

        if !config.contains("enabled") {
            continue;
        }
        assert_trace_export_agrees(config, root);
        for (analysis, tool) in [
            (Analysis::DeadCode, "dead-code"),
            (Analysis::Health, "health"),
        ] {
            let cli = cli_analysis_envelope(analysis, root, &Scope::default(), None);
            let mcp = with_server(|server| {
                server.call_tool(
                    "analyze",
                    &serde_json::json!({"kind":tool,"root": root.display().to_string(), "no_cache": true}),
                )
            });
            assert_type_aware_meta_agrees(&format!("{tool}, {config}"), &cli, &mcp);
            project
                .explain(invariants::surfaces_agree(
                    &format!("{tool} finding sets differ under {config}"),
                    &[
                        ("CLI".to_string(), analysis.keys(&cli)),
                        ("MCP".to_string(), analysis.keys(&mcp)),
                    ],
                ))
                .unwrap_or_else(|err| panic!("{err}"));
        }
        assert_api_refuses(
            config,
            fallow_engine::programmatic::run_dead_code(
                &fallow_engine::programmatic::DeadCodeOptions {
                    analysis: api_analysis(root),
                    ..fallow_engine::programmatic::DeadCodeOptions::default()
                },
            )
            .map(drop),
        );
        assert_api_refuses(
            config,
            fallow_engine::programmatic::run_health(
                &fallow_engine::programmatic::ComplexityOptions {
                    analysis: api_analysis(root),
                    ..fallow_engine::programmatic::ComplexityOptions::default()
                },
            )
            .map(drop),
        );
    }
}

/// The initialization options of the VS Code extension with type-aware
/// analysis on or off (`createInitializationOptions` in
/// `editors/vscode/src/client.ts`).
fn editor_options(type_aware: bool) -> Value {
    serde_json::json!({
        "typeAware": {"enabled": type_aware, "projects": [], "require": "best-effort"},
    })
}

/// Check I15 on `project`: the LSP session with `type_aware` against the
/// bare CLI run with `cli_args`. Returns the counts of the LSP.
fn lsp_counts_agree(
    context: &str,
    project: &Project,
    type_aware: bool,
    cli_args: &[&str],
) -> Result<BTreeMap<String, u64>, String> {
    lsp_counts_agree_with_options(context, project, &editor_options(type_aware), cli_args)
}

/// Check I15 on `project` with explicit LSP `initializationOptions` against
/// the bare CLI run with `cli_args`. Returns the counts of the LSP.
fn lsp_counts_agree_with_options(
    context: &str,
    project: &Project,
    options: &Value,
    cli_args: &[&str],
) -> Result<BTreeMap<String, u64>, String> {
    let mut args = vec!["--skip-analyses".to_string(), "health".to_string()];
    args.extend(cli_args.iter().map(ToString::to_string));
    let cli = cli_envelope(&run_cli(&project.root, &args));
    let params = lsp::lsp_analysis_complete(&project.root, &project.scratch, options);
    let counts = lsp::lsp_category_counts(&params);
    invariants::i15_lsp_counts_agree(context, &counts, lsp::cli_category_counts(&cli, &counts))?;
    Ok(counts)
}

#[test]
#[ignore = "needs the fallow-lsp binary; run with: cargo build -p fallow-mcp -p fallow-lsp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn i15_lsp_counts_agree_with_the_cli() {
    lsp::lsp_bin();
    run_invariant("I15", |model| {
        let project = Project::new_without_git(model, true);
        project.explain(lsp_counts_agree("generated project", &project, false, &[]).map(drop))
    });
}

/// One exported function whose signature names a private interface: a
/// private type leak, which only a type-aware run reports by default.
fn private_type_leak_project(config: Option<&str>) -> Project {
    let mut files = BTreeMap::new();
    files.insert(
        "package.json".to_string(),
        r#"{"name":"leak","private":true,"main":"src/index.ts"}"#.to_string(),
    );
    files.insert(
        "src/index.ts".to_string(),
        "interface Options { flag: boolean }\nexport function make(options: Options): boolean {\n  return options.flag;\n}\n".to_string(),
    );
    if let Some(config) = config {
        files.insert(".fallowrc.json".to_string(), config.to_string());
    }
    Project::from_head_files(Materialized {
        base: files.clone(),
        head: files,
        renames: Vec::new(),
    })
}

/// A type-aware run turns the opt-in `private-type-leak` rule on unless the
/// config sets it. A surface that skips the default reports no leaks, and the
/// VS Code status bar then counts fewer findings than the sidebar (#5321).
/// The harness has no type-aware companion; both surfaces keep the
/// syntactic candidates.
#[test]
#[ignore = "needs the fallow-lsp binary; run with: cargo build -p fallow-mcp -p fallow-lsp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn i15_control_type_aware_private_type_leaks_agree() {
    let config_on = r#"{ "typeAware": { "enabled": true } }"#;
    let explicit_off =
        r#"{ "typeAware": { "enabled": true }, "rules": { "private-type-leak": "off" } }"#;
    struct LeakCase {
        context: &'static str,
        config: Option<&'static str>,
        editor_type_aware: bool,
        cli_args: &'static [&'static str],
        leaks: u64,
    }
    let cases = [
        LeakCase {
            context: "typeAware.enabled in the config",
            config: Some(config_on),
            editor_type_aware: false,
            cli_args: &[],
            leaks: 1,
        },
        LeakCase {
            context: "the fallow.typeAware.enabled setting",
            config: None,
            editor_type_aware: true,
            cli_args: &["--type-aware"],
            leaks: 1,
        },
        LeakCase {
            context: "an explicit rule off",
            config: Some(explicit_off),
            editor_type_aware: true,
            cli_args: &["--type-aware"],
            leaks: 0,
        },
        LeakCase {
            context: "no type-aware analysis",
            config: None,
            editor_type_aware: false,
            cli_args: &[],
            leaks: 0,
        },
    ];
    for case in cases {
        let project = private_type_leak_project(case.config);
        let counts = lsp_counts_agree(
            case.context,
            &project,
            case.editor_type_aware,
            case.cli_args,
        )
        .unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(counts["privateTypeLeaks"], case.leaks, "{}", case.context);
    }
}

/// The files of `tests/fixtures/<name>`, as repository paths.
fn fixture_files(name: &str) -> BTreeMap<String, String> {
    let manifest_dir = std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets it");
    let root = PathBuf::from(manifest_dir)
        .join("../../tests/fixtures")
        .join(name);
    let mut files = BTreeMap::new();
    let mut stack = vec![root.clone()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("read fixture dir").flatten() {
            let path = entry.path();
            if path.is_dir() {
                if entry.file_name() != ".fallow" {
                    stack.push(path);
                }
                continue;
            }
            let relative = path
                .strip_prefix(&root)
                .expect("fixture file under the fixture root")
                .to_string_lossy()
                .replace('\\', "/");
            files.insert(
                relative,
                std::fs::read_to_string(&path).expect("read fixture file"),
            );
        }
    }
    files
}

/// The CLI total counts a thin wrapper only at `error` severity. The status
/// bar must count the same findings, or `"thin-wrapper": "error"` gives the
/// editor and the CLI different totals.
#[test]
#[ignore = "needs the fallow-lsp binary; run with: cargo build -p fallow-mcp -p fallow-lsp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn i15_control_enforced_component_health_agrees() {
    for (severity, enforced) in [("error", 1), ("warn", 0)] {
        let mut files = fixture_files("thin-wrapper");
        files.insert(
            ".fallowrc.json".to_string(),
            format!(r#"{{ "rules": {{ "thin-wrapper": "{severity}" }} }}"#),
        );
        let project = Project::from_head_files(Materialized {
            base: files.clone(),
            head: files,
            renames: Vec::new(),
        });
        let context = format!("thin-wrapper at {severity}");
        let counts =
            lsp_counts_agree(&context, &project, false, &[]).unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(counts["enforcedThinWrappers"], enforced, "{context}");
    }
}

/// With type-aware analysis on, `fallow dead-code --trace` adds semantic
/// evidence, or fails when no companion is installed. The MCP `trace_export`
/// tool must give the same answer: the typed trace refuses, and the tool runs
/// the CLI.
fn assert_trace_export_agrees(config: &str, root: &std::path::Path) {
    let dead_code = cli_analysis_envelope(Analysis::DeadCode, root, &Scope::default(), None);
    let target = &dead_code["unused_exports"][0];
    let (file, export) = (
        target["path"].as_str().expect("an unused export to trace"),
        target["export_name"].as_str().expect("an export name"),
    );
    let output = run_cli(
        root,
        &[
            "dead-code".to_string(),
            "--trace".to_string(),
            format!("{file}:{export}"),
        ],
    );
    let cli = crate::common::parse_json(&output);
    let mcp = with_server(|server| {
        server.call_tool_allowing_error(
            "inspect",
            &serde_json::json!({
                "kind":"export",
                "root": root.display().to_string(),
                "file": file,
                "export_name": export,
                "no_cache": true,
            }),
        )
    });
    assert_eq!(
        mcp["error"], cli["error"],
        "inspect export, {config}: CLI {cli}, MCP {mcp}"
    );
    if cli["error"] == true {
        assert_eq!(mcp["message"], cli["message"], "inspect export, {config}");
    } else {
        assert_eq!(
            mcp.get("semantic").is_some(),
            cli.get("semantic").is_some(),
            "inspect export, {config}: CLI {cli}, MCP {mcp}"
        );
    }
    assert_api_refuses(
        config,
        fallow_engine::programmatic::run_trace_export(
            &fallow_engine::programmatic::TraceExportOptions {
                analysis: api_analysis(root),
                file: file.to_string(),
                export_name: export.to_string(),
            },
        )
        .map(drop),
    );
}

fn api_analysis(root: &std::path::Path) -> fallow_engine::programmatic::AnalysisOptions {
    fallow_engine::programmatic::AnalysisOptions {
        root: Some(root.to_path_buf()),
        no_cache: true,
        ..fallow_engine::programmatic::AnalysisOptions::default()
    }
}

#[track_caller]
fn assert_api_refuses(config: &str, result: Result<(), fallow_output::ProgrammaticError>) {
    let err = result.expect_err("fallow_engine must refuse config type-aware analysis");
    assert_eq!(
        err.code.as_deref(),
        Some(fallow_engine::programmatic::run::TYPE_AWARE_CONFIG_UNSUPPORTED),
        "{config}: {err:?}"
    );
}

/// The CLI records `_meta.type_aware` for a type-aware run, and the MCP
/// envelope must record the same state. The warnings hold absolute paths, so
/// the check compares the run state only.
#[track_caller]
fn assert_type_aware_meta_agrees(context: &str, cli: &Value, mcp: &Value) {
    let state = |envelope: &Value| {
        envelope
            .pointer("/_meta/type_aware")
            .map(|meta| (meta["executed"].clone(), meta["warning_count"].clone()))
    };
    assert!(
        state(cli).is_some(),
        "{context}: the CLI did not run type-aware analysis: {cli}"
    );
    assert_eq!(state(mcp), state(cli), "{context}: MCP envelope: {mcp}");
}

#[test]
#[ignore = "needs the fallow-mcp binary; run with: cargo build -p fallow-mcp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn i9_work_counters_do_not_depend_on_threads() {
    let args = |command: &str, threads: &str| -> Vec<String> {
        [command, "--performance", "--threads", threads]
            .map(String::from)
            .to_vec()
    };
    run_invariant("I9", |model| {
        let project = Project::new_without_git(model, true);
        let one = run_cli(&project.root, &args("dead-code", "1"));
        let many = run_cli(&project.root, &args("dead-code", "4"));
        project.explain(invariants::i9_work_counters_agree(&[
            ("dead-code --threads 1", &one),
            ("dead-code --threads 4", &many),
        ]))?;
        let ids = |output| dead_code_finding_ids(&cli_envelope(output));
        project.explain(ids_sound_and_equal(
            "thread count",
            &[
                ("dead-code --threads 1".to_string(), ids(&one)),
                ("dead-code --threads 4".to_string(), ids(&many)),
            ],
        ))
    });
}

/// A location rule of one I8 scope: `(exempt_kinds, in_scope)`. Each active
/// narrowing dimension (for example `--workspace` and `--changed-since`) has
/// its own rule, so a multi-file finding such as a clone group satisfies a
/// combined scope when one instance touches each dimension.
type ScopeRule = (&'static [&'static str], Box<dyn Fn(&str) -> bool>);

/// Check one set of scopes across all analyses and surfaces.
fn check_scopes(project: &Project, scopes: impl Fn() -> Vec<(Scope, Vec<ScopeRule>)>) -> Verdict {
    for analysis in Analysis::WITH_ARCHITECTURE {
        let unscoped_envelope =
            cli_analysis_envelope(analysis, &project.root, &Scope::default(), None);
        let unscoped = analysis.keys(&unscoped_envelope);
        for (scope, rules) in scopes() {
            let context = format!("{analysis:?} with {scope:?}");
            let envelopes = surface_envelopes(analysis, project, &scope);
            let results = surface_keys(analysis, &envelopes);
            project.explain(invariants::surfaces_agree(&context, &results))?;
            if analysis.has_finding_ids() {
                let ids = surface_ids(&envelopes);
                project.explain(ids_sound_and_equal(&context, &ids))?;
                if !rules.is_empty() {
                    project.explain(invariants::ids_kept(
                        &context,
                        "scoped run",
                        &ids[0].1,
                        "unscoped run",
                        &dead_code_finding_ids(&unscoped_envelope),
                    ))?;
                }
            }
            if !rules.is_empty() {
                let scoped = &results[0].1;
                project.explain(invariants::i8_narrows(&context, scoped, &unscoped))?;
                for (exempt, in_scope) in rules {
                    project.explain(invariants::i8_inside_scope(
                        &context, scoped, exempt, in_scope,
                    ))?;
                }
            }
        }
    }
    Ok(())
}

/// Write `git diff HEAD~1` of `project` to a patch file in `project.scratch`.
fn write_case_diff_file(project: &Project) -> PathBuf {
    let diff = model::git(&project.root, &["diff", BASE_REF, "HEAD"]);
    let path = project.scratch.join("case.diff");
    std::fs::write(&path, diff).expect("write case diff file");
    path
}

#[test]
#[ignore = "needs the fallow-mcp binary; run with: cargo build -p fallow-mcp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn i8_changed_and_workspace_scopes_agree_across_surfaces() {
    run_invariant("I8 (changed/workspace)", |model| {
        let project = Project::new(model, true);
        let changed = project.changed_files();
        let diff_file = write_case_diff_file(&project);
        check_scopes(&project, || {
            let changed_for_since = changed.clone();
            let changed_for_diff = changed.clone();
            let mut list: Vec<(Scope, Vec<ScopeRule>)> = vec![
                (
                    Scope {
                        changed_since: Some(BASE_REF.to_string()),
                        ..Scope::default()
                    },
                    vec![(
                        invariants::CHANGED_SINCE_UNFILTERED_KINDS,
                        Box::new(move |path: &str| {
                            changed_for_since.iter().any(|file| file == path)
                        }),
                    )],
                ),
                (
                    Scope {
                        diff_file: Some(diff_file.clone()),
                        ..Scope::default()
                    },
                    vec![(
                        invariants::CHANGED_SINCE_UNFILTERED_KINDS,
                        Box::new(move |path: &str| {
                            changed_for_diff.iter().any(|file| file == path)
                        }),
                    )],
                ),
            ];
            if model.has_workspaces() {
                let changed_for_combined = changed.clone();
                // The generator never modifies the root `package.json`, so an
                // empty `touched_workspaces` matches `resolve_changed_workspaces`
                // returning an empty scope and rejecting every finding.
                let touched_workspaces: Vec<&'static str> = ["packages/a/", "packages/b/"]
                    .into_iter()
                    .filter(|prefix| changed.iter().any(|file| file.starts_with(prefix)))
                    .collect();
                list.push((
                    Scope {
                        workspace: Some(SELECTED_WORKSPACE.to_string()),
                        changed_since: Some(BASE_REF.to_string()),
                        ..Scope::default()
                    },
                    vec![
                        (&[], Box::new(|path: &str| path.starts_with("packages/a/"))),
                        (
                            invariants::CHANGED_SINCE_UNFILTERED_KINDS,
                            Box::new(move |path: &str| {
                                changed_for_combined.iter().any(|file| file == path)
                            }),
                        ),
                    ],
                ));
                list.push((
                    Scope {
                        changed_workspaces: Some(BASE_REF.to_string()),
                        ..Scope::default()
                    },
                    vec![(
                        &[],
                        Box::new(move |path: &str| {
                            touched_workspaces
                                .iter()
                                .any(|prefix| path.starts_with(prefix))
                        }),
                    )],
                ));
            }
            list
        })
    });
}

#[test]
#[ignore = "needs the fallow-mcp binary; run with: cargo build -p fallow-mcp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn i8_static_scopes_agree_across_surfaces() {
    run_invariant("I8 (static)", |model| {
        let project = Project::new_without_git(model, true);
        check_scopes(&project, || {
            let mut list: Vec<(Scope, Vec<ScopeRule>)> = vec![(
                Scope {
                    production: true,
                    ..Scope::default()
                },
                Vec::new(),
            )];
            if model.has_workspaces() {
                list.push((
                    Scope {
                        workspace: Some(SELECTED_WORKSPACE.to_string()),
                        ..Scope::default()
                    },
                    vec![(&[], Box::new(|path: &str| path.starts_with("packages/a/")))],
                ));
                list.push((
                    Scope {
                        workspace: Some(SELECTED_WORKSPACE.to_string()),
                        production: true,
                        ..Scope::default()
                    },
                    vec![(&[], Box::new(|path: &str| path.starts_with("packages/a/")))],
                ));
            }
            list
        })
    });
}

/// Positive control of I8. A fixed workspace project holds one clone group
/// with an instance in `pkg-a` and an instance in `pkg-b`. With
/// `--workspace pkg-a`, every surface keeps that group whole. Without this
/// control, a generator that never puts a clone across two packages passes I8
/// without a real check.
#[test]
#[ignore = "needs the fallow-mcp binary; run with: cargo build -p fallow-mcp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn i8_control_keeps_a_clone_group_across_workspaces() {
    use crate::model::{ExportSpec, FileSpec};
    mcp_bin();
    let file = |second_package: bool| FileSpec {
        second_package,
        entry_imported: true,
        suppress_file: false,
        exports: vec![ExportSpec {
            is_type: false,
            suppressed: false,
        }],
        imports: Vec::new(),
    };
    let model = ProjectModel {
        workspaces: true,
        files: vec![file(false), file(true)],
        deps: Vec::new(),
        duplicate: Some((0, 1, false)),
        complex: None,
        changes: Vec::new(),
        baseline_mask: vec![true],
    };
    let project = Project::new_without_git(&model, true);
    let scope = Scope {
        workspace: Some(SELECTED_WORKSPACE.to_string()),
        ..Scope::default()
    };
    let results = all_surfaces(Analysis::Duplication, &project, &scope);
    project
        .explain(invariants::surfaces_agree(
            "Duplication with --workspace",
            &results,
        ))
        .unwrap_or_else(|err| panic!("{err}"));
    let across = results[0].1.iter().any(|key| {
        key.kind == keys::DUPLICATION_KIND
            && key.path.contains("packages/a/")
            && key.path.contains("packages/b/")
    });
    assert!(
        across,
        "`--workspace {SELECTED_WORKSPACE}` must keep the clone group across both packages:\n{}",
        keys::render(&results[0].1)
    );
}

/// Positive control of I4 and I5. On a fixed project, the expected split and
/// every audit surface see a finding that moved with a renamed file and the
/// dependency findings of a changed manifest. Without this control, a
/// generator that never renames a file with a finding, or never touches a
/// manifest, passes I4 and I5 without a real check.
#[test]
#[ignore = "needs the fallow-mcp binary; run with: cargo build -p fallow-mcp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn audit_controls_see_renames_and_manifests() {
    let project = Project::new(&audit_control_model(true), true);
    assert_eq!(
        project.git_renames(),
        vec![("src/f0.ts".to_string(), "src/r0.ts".to_string())],
        "git must detect the rename of the control project"
    );
    let expected = expected_audit_split(&project);
    for (split, keys, kind, path, symbol) in [
        (
            "inherited",
            &expected.inherited,
            "unused_exports",
            "src/r0.ts",
            "e0x0",
        ),
        (
            "inherited",
            &expected.inherited,
            "unused_dependencies",
            "package.json",
            "dep-0",
        ),
        (
            "introduced",
            &expected.introduced,
            "unused_dependencies",
            "package.json",
            "dep-added",
        ),
    ] {
        assert!(
            keys.iter()
                .any(|key| key.kind == kind && key.path == path && key.symbol == symbol),
            "the expected split has no {split} {kind} {path} {symbol}\n{}",
            keys::render(keys)
        );
    }
    let cli = audit_keys(&cli_audit(&project.root));
    project
        .explain(invariants::i4_audit_attribution(&expected, &cli))
        .unwrap_or_else(|err| panic!("{err}"));
    let results = vec![
        ("CLI".to_string(), cli),
        (
            "MCP Typed".to_string(),
            audit_keys(&with_typed_server(|server| {
                mcp_audit(server, &project.root)
            })),
        ),
        (
            "fallow_engine".to_string(),
            audit_keys(&api_audit(&project.root)),
        ),
    ];
    project
        .explain(invariants::i5_audit_surfaces_agree(&results))
        .unwrap_or_else(|err| panic!("{err}"));

    let unchanged = Project::new(&audit_control_model(false), true);
    let is_dependency = |key: &FindingKey| key.kind == "unused_dependencies";
    assert!(
        cli_keys(Analysis::DeadCode, &unchanged.root, &Scope::default(), None)
            .iter()
            .any(is_dependency),
        "the control project has no unused dependency"
    );
    let results = vec![
        ("CLI".to_string(), audit_keys(&cli_audit(&unchanged.root))),
        (
            "MCP Typed".to_string(),
            audit_keys(&with_typed_server(|server| {
                mcp_audit(server, &unchanged.root)
            })),
        ),
        (
            "fallow_engine".to_string(),
            audit_keys(&api_audit(&unchanged.root)),
        ),
    ];
    for (surface, audit) in &results {
        let reported: KeySet = audit
            .introduced
            .union(&audit.inherited)
            .filter(|key| is_dependency(key))
            .cloned()
            .collect();
        assert!(
            reported.is_empty(),
            "{surface} audit reported dependency findings of a manifest that did not change\n{}",
            keys::render(&reported)
        );
    }
    unchanged
        .explain(invariants::i5_audit_surfaces_agree(&results))
        .unwrap_or_else(|err| panic!("{err}"));
}

/// I5 checks the skipped analyses, summary and finding keys in each audit.
/// The typed MCP route must honor both the config and `skip_analyses`.
#[test]
#[ignore = "needs the fallow-mcp binary; run with: cargo build -p fallow-mcp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn i5_audit_sub_analysis_keys_agree_across_surfaces() {
    let audit_keys_off = r#"{ "audit": { "deadCode": false, "duplication": false } }"#;
    let duplication_off = r#"{ "duplication": { "enabled": false } }"#;
    let cases: [(&str, &[&str], &[&str]); 3] = [
        (audit_keys_off, &[], &["dead_code", "duplication"]),
        (duplication_off, &[], &["duplication"]),
        (duplication_off, &["health"], &["duplication", "complexity"]),
    ];
    for (config, skip, skipped) in cases {
        let project = audit_config_project(config);
        let root = &project.root;
        let mcp = with_typed_server(|server| {
            if skip.is_empty() {
                mcp_audit(server, root)
            } else {
                mcp_audit_skipping(server, root, skip)
            }
        });
        let health = skip.contains(&"health").then_some(false);
        let envelopes = vec![
            ("CLI".to_string(), cli_audit_skipping(root, skip)),
            ("MCP Typed".to_string(), mcp),
            (
                "fallow_engine".to_string(),
                api_audit_with_health(root, health),
            ),
        ];
        project
            .explain(invariants::i5_audit_skips_agree(&envelopes, skipped))
            .unwrap_or_else(|err| panic!("{config} with skip {skip:?}: {err}"));
        let results: Vec<(String, AuditKeys)> = envelopes
            .iter()
            .map(|(surface, envelope)| (surface.clone(), audit_keys(envelope)))
            .collect();
        project
            .explain(invariants::i5_audit_surfaces_agree(&results))
            .unwrap_or_else(|err| panic!("{config} with skip {skip:?}: {err}"));
    }
}

/// I5 under an `audit` config section. The generator writes no config file,
/// so without this case no surface reads `audit.gate`, `audit.css`,
/// `audit.cssDeep` or an `audit` baseline key.
///
/// - Gate and styling keys: every surface takes its typed or CLI path and
///   reports the gate of the config.
/// - Baseline key: the CLI, MCP (both paths) and `fallow_engine` all apply the
///   configured `baselines.dead_code` and report the same split.
#[test]
#[ignore = "needs the fallow-mcp binary; run with: cargo build -p fallow-mcp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn i5_audit_config_section_agrees_across_surfaces() {
    let project =
        audit_config_project(r#"{ "audit": { "gate": "all", "css": false, "cssDeep": false } }"#);
    let envelopes = vec![
        ("CLI".to_string(), cli_audit(&project.root)),
        (
            "MCP Typed".to_string(),
            with_typed_server(|server| mcp_audit(server, &project.root)),
        ),
        ("fallow_engine".to_string(), api_audit(&project.root)),
    ];
    for (surface, envelope) in &envelopes {
        assert_eq!(
            envelope["attribution"]["gate"], "all",
            "{surface} audit ignored `audit.gate`: {envelope}"
        );
    }
    let results: Vec<(String, AuditKeys)> = envelopes
        .iter()
        .map(|(surface, envelope)| (surface.clone(), audit_keys(envelope)))
        .collect();
    project
        .explain(invariants::i5_audit_surfaces_agree(&results))
        .unwrap_or_else(|err| panic!("{err}"));

    let unbaselined = audit_config_project("{}");
    let baseline = unbaselined.scratch.join("dead-code-baseline.json");
    cli_save_baseline(Analysis::DeadCode, &unbaselined.root, &baseline);
    // The baseline file is part of the project: a config path key must
    // resolve inside the project scope base.
    let baseline = std::fs::read_to_string(&baseline).expect("read the saved baseline");
    let project = audit_config_project_with_file(
        r#"{ "baselines": { "dead_code": "dead-code-baseline.json" } }"#,
        ("dead-code-baseline.json", &baseline),
    );
    let cli = audit_keys(&cli_audit(&project.root));
    assert_ne!(
        cli,
        audit_keys(&cli_audit(&unbaselined.root)),
        "the `baselines.dead_code` baseline changed no CLI audit finding"
    );
    let results = vec![
        ("CLI".to_string(), cli),
        (
            "MCP CliFallback".to_string(),
            audit_keys(&with_server(|server| {
                surfaces::mcp_audit_with_args(
                    server,
                    &project.root,
                    &serde_json::json!({ "explain_skipped": true }),
                )
            })),
        ),
        (
            "MCP Typed".to_string(),
            audit_keys(&with_typed_server(|server| {
                mcp_audit(server, &project.root)
            })),
        ),
        (
            "fallow_engine".to_string(),
            audit_keys(&api_audit(&project.root)),
        ),
    ];
    project
        .explain(invariants::i5_audit_surfaces_agree(&results))
        .unwrap_or_else(|err| panic!("{err}"));
}

/// Two stale suppressions in one file are two findings. The base has a stale
/// `unused-export` suppression. The head deletes the importer, so the file is
/// unused, and its `unused-type` suppression is stale too. That one is
/// introduced.
#[test]
#[ignore = "needs the fallow-mcp binary; run with: cargo build -p fallow-mcp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn audit_controls_see_each_stale_suppression() {
    use crate::model::{ChangeSpec, ExportSpec, FileSpec};
    let suppressed = |is_type: bool| ExportSpec {
        is_type,
        suppressed: true,
    };
    let model = ProjectModel {
        workspaces: false,
        files: vec![
            FileSpec {
                second_package: false,
                entry_imported: true,
                suppress_file: false,
                exports: Vec::new(),
                imports: vec![(1, 0)],
            },
            FileSpec {
                second_package: false,
                entry_imported: false,
                suppress_file: false,
                exports: vec![suppressed(false), suppressed(true)],
                imports: Vec::new(),
            },
        ],
        deps: Vec::new(),
        duplicate: None,
        complex: None,
        changes: vec![ChangeSpec::Edit(1), ChangeSpec::Delete(0)],
        baseline_mask: vec![false],
    };
    let project = Project::new(&model, true);
    let expected = expected_audit_split(&project);
    assert!(
        expected
            .introduced
            .iter()
            .any(|key| key.kind == "stale_suppressions"),
        "the new stale suppression must be introduced\n{}",
        keys::render(&expected.introduced)
    );
    let cli = audit_keys(&cli_audit(&project.root));
    project
        .explain(invariants::i4_audit_attribution(&expected, &cli))
        .unwrap_or_else(|err| panic!("stale suppression control: {err}"));
}

/// `audit` reports the circular dependencies of `fallow architecture`. The
/// head edits a file of a cycle that the base has, so that cycle is inherited.
/// The head also closes a second cycle, so that one is introduced and fails
/// the audit. No generated change adds an import, so the generated projects do
/// not cover a cycle that the head closes.
#[test]
fn audit_controls_split_circular_dependencies() {
    use crate::model::{ChangeSpec, ExportSpec, FileSpec};
    let importer_of = |file: usize| FileSpec {
        second_package: false,
        entry_imported: false,
        suppress_file: false,
        exports: vec![ExportSpec {
            is_type: false,
            suppressed: false,
        }],
        imports: vec![(file, 0)],
    };
    let mut files = ProjectModel {
        workspaces: false,
        files: [1, 0, 3, 2].map(importer_of).to_vec(),
        deps: Vec::new(),
        duplicate: None,
        complex: None,
        changes: vec![ChangeSpec::Edit(0)],
        baseline_mask: vec![false],
    }
    .materialize(true);
    files.base.insert(
        "src/f3.ts".to_string(),
        "export const e3x0 = 30;\n".to_string(),
    );
    let project = Project::from_files(files);
    let expected = expected_audit_split(&project);
    let cycles = |keys: &KeySet| -> Vec<String> {
        keys.iter()
            .filter(|key| key.kind == "circular_dependencies")
            .map(|key| key.path.clone())
            .collect()
    };
    assert_eq!(cycles(&expected.inherited), ["src/f0.ts -> src/f1.ts"]);
    assert_eq!(cycles(&expected.introduced), ["src/f2.ts -> src/f3.ts"]);
    let cli = audit_keys(&cli_audit(&project.root));
    project
        .explain(invariants::i4_audit_attribution(&expected, &cli))
        .unwrap_or_else(|err| panic!("circular dependency control: {err}"));
    assert_eq!(cli.verdict, "fail", "an introduced cycle fails the audit");
}

/// The [`audit_control_model`] project with `config` as `.fallowrc.json` on
/// the base and the head commit.
fn audit_config_project(config: &str) -> Project {
    audit_config_project_with_file(config, (".fallowrc.json", config))
}

/// [`audit_config_project`] with one more file `(path, content)` in the
/// base and in the head commit.
fn audit_config_project_with_file(config: &str, extra: (&str, &str)) -> Project {
    let mut files = audit_control_model(true).materialize(true);
    for side in [&mut files.base, &mut files.head] {
        side.insert(".fallowrc.json".to_string(), config.to_string());
        side.insert(extra.0.to_string(), extra.1.to_string());
    }
    Project::from_files(files)
}

/// One file with two unused exports, entry-imported, and one unused
/// dependency. The head commit renames the file and, with
/// `change_manifest`, adds the unused `dep-added` to the manifest.
fn audit_control_model(change_manifest: bool) -> ProjectModel {
    use crate::model::{ChangeSpec, DepSpec, ExportSpec, FileSpec};
    let export = ExportSpec {
        is_type: false,
        suppressed: false,
    };
    let mut changes = vec![ChangeSpec::Rename(0)];
    if change_manifest {
        changes.push(ChangeSpec::AddDependency);
    }
    ProjectModel {
        workspaces: false,
        files: vec![FileSpec {
            second_package: false,
            entry_imported: true,
            suppress_file: false,
            exports: vec![export.clone(), export],
            imports: Vec::new(),
        }],
        deps: vec![DepSpec {
            used_by: None,
            dev: false,
        }],
        duplicate: None,
        complex: None,
        changes,
        baseline_mask: vec![true],
    }
}

/// The finding kinds that the `new-only` audit keeps outside the changed files.
const KEPT_OUTSIDE_CHANGED_FILES: [&str; 2] = ["unused_files", "unused_exports"];

/// The dead-code kinds of the model whose finding can move with its code to
/// another file (the movable rules of `fallow_engine::audit::audit_moved`).
const MOVABLE_KINDS: [&str; 2] = ["unused_exports", "unused_types"];

/// The split that I4 expects, built without the audit code: the head
/// findings of the standalone commands in scope, each one introduced when no
/// finding with the same identity exists at the base commit.
///
/// - In scope: a key with a path in a changed file. A dependency finding has
///   its manifest as its path, so it is in scope only when the manifest
///   changed. A key over several files (a clone group) is in scope when one
///   of them changed. Outside the changed files, an unused file or an unused
///   export is in scope only when the base does not have it. The default
///   `new-only` gate counts unused code that a change creates there, and
///   leaves out unused code that was already there.
/// - The standalone commands are `dead-code`, `architecture`, `duplication`
///   and `health`: `audit` runs these four.
/// - Identity: the kind, the paths, and the symbol, without line numbers. The
///   base paths follow the renames of the head commit first. The renames come
///   from git, not from the model: a rename counts only when git detects it.
/// - A clone group with a new identity is inherited when no instance holds an
///   added line: the change did not write the duplicated text (#2164).
/// - Findings with one identity are numbered in line order, as the audit
///   numbers equal keys. The first N head occurrences are inherited, where N
///   is the base count of that identity. Two stale suppressions of one kind in
///   one file share an identity, so a count and not a set decides.
/// - Moved code (#4670): see [`inherit_moved_dead_code`].
fn expected_audit_split(project: &Project) -> AuditKeys {
    let changed = changed_paths(&project.files);
    let base_root = project.scratch.join("base");
    for (path, content) in &project.files.base {
        let target = base_root.join(path);
        std::fs::create_dir_all(target.parent().expect("base file has a parent"))
            .expect("create base dir");
        std::fs::write(&target, content).expect("write base file");
    }
    let git_renames = project.git_renames();
    let renames: BTreeMap<&str, &str> = git_renames
        .iter()
        .map(|(old, new)| (old.as_str(), new.as_str()))
        .collect();
    let added = project.added_lines();
    let unscoped = Scope::default();
    let mut base_counts: BTreeMap<Identity, usize> = BTreeMap::new();
    let commit_keys = |root: &Path| -> Vec<FindingKey> {
        Analysis::WITH_ARCHITECTURE
            .into_iter()
            .flat_map(|analysis| cli_keys(analysis, root, &unscoped, None))
            .collect()
    };
    let base_keys = commit_keys(&base_root);
    for key in &base_keys {
        *base_counts
            .entry(identity(key, &renames, &project.files.base))
            .or_default() += 1;
    }
    // The edit rule of the audit, on the same diff that the audit reads.
    let base_clones = base_clone_groups(&base_keys);
    let renamed: Vec<fallow_engine::changed_files::RenamedFile> = git_renames
        .iter()
        .map(|(old, new)| fallow_engine::changed_files::RenamedFile {
            from: project.root.join(old),
            to: project.root.join(new),
        })
        .collect();
    let diff = fallow_output::DiffIndex::from_unified_diff(
        &fallow_engine::changed_files::try_get_changed_diff(&project.root, BASE_REF)
            .expect("read the diff of the case"),
    );
    let change = fallow_engine::audit::audit_run::CloneChange {
        root: &project.root,
        diff: &diff,
        renames: &renamed,
    };
    let min_lines = case_min_lines(&project.files.head);
    let mut head_keys = commit_keys(&project.root);
    head_keys.sort_by_key(|key| key.line);
    let mut head_seen: BTreeMap<Identity, usize> = BTreeMap::new();
    let mut expected = AuditKeys::default();
    let head_findings: BTreeSet<(String, String, String)> =
        head_keys.iter().map(finding_triple).collect();
    for key in head_keys {
        let key_identity = identity(&key, &BTreeMap::new(), &project.files.head);
        let seen = head_seen.entry(key_identity.clone()).or_default();
        let occurrence = *seen;
        *seen += 1;
        let in_changed_file = key.path.split(" -> ").any(|path| changed.contains(path));
        if !in_changed_file && !KEPT_OUTSIDE_CHANGED_FILES.contains(&key.kind.as_str()) {
            continue;
        }
        let in_base = occurrence < base_counts.get(&key_identity).copied().unwrap_or(0);
        if !in_changed_file && in_base {
            continue;
        }
        let untouched_clone =
            key.kind == keys::DUPLICATION_KIND && !clone_holds_added_line(&key.symbol, &added);
        let edited_clone = key.kind == keys::DUPLICATION_KIND
            && clone_spans(&key.symbol).is_some_and(|spans| {
                fallow_engine::audit::audit_run::edits_base_clone(
                    &spans,
                    &change,
                    &base_clones,
                    min_lines,
                )
            });
        if untouched_clone || edited_clone || in_base {
            expected.inherited.insert(key);
        } else {
            expected.introduced.insert(key);
        }
    }
    inherit_moved_dead_code(
        &mut expected,
        &base_keys,
        &head_findings,
        &project.files,
        &added,
    );
    expected
}

fn finding_triple(key: &FindingKey) -> (String, String, String) {
    (key.kind.clone(), key.path.clone(), key.symbol.clone())
}

/// Move each introduced finding of moved code to the inherited split, by the
/// rule of the audit: the finding has a movable kind, the base has the same
/// kind and symbol under another path that the change touched or deleted, no
/// head finding has that base finding, and the change wrote a line with the
/// symbol in the head file. Each base finding matches one head finding.
fn inherit_moved_dead_code(
    expected: &mut AuditKeys,
    base_keys: &[FindingKey],
    head_findings: &BTreeSet<(String, String, String)>,
    files: &Materialized,
    added: &BTreeMap<String, Vec<(u64, u64)>>,
) {
    let mut left_behind: Vec<(String, String, String)> = base_keys
        .iter()
        .filter(|key| MOVABLE_KINDS.contains(&key.kind.as_str()))
        .filter(|key| files.head.get(&key.path) != files.base.get(&key.path))
        .map(finding_triple)
        .filter(|triple| !head_findings.contains(triple))
        .collect();
    left_behind.sort();
    let mut introduced: Vec<FindingKey> = expected
        .introduced
        .iter()
        .filter(|key| MOVABLE_KINDS.contains(&key.kind.as_str()))
        .cloned()
        .collect();
    introduced.sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
    for key in introduced {
        let Some(position) = left_behind.iter().position(|(kind, path, symbol)| {
            *kind == key.kind && *symbol == key.symbol && *path != key.path
        }) else {
            continue;
        };
        if added_line_names(files, added, &key.path, &key.symbol) {
            left_behind.remove(position);
            expected.introduced.remove(&key);
            expected.inherited.insert(key);
        }
    }
}

/// Whether the change added a line with `symbol` to the head file `path`.
fn added_line_names(
    files: &Materialized,
    added: &BTreeMap<String, Vec<(u64, u64)>>,
    path: &str,
    symbol: &str,
) -> bool {
    let (Some(source), Some(hunks)) = (files.head.get(path), added.get(path)) else {
        return false;
    };
    source.lines().zip(1_u64..).any(|(line, number)| {
        line.contains(symbol)
            && hunks
                .iter()
                .any(|&(first, last)| first <= number && number <= last)
    })
}

/// Head paths whose content differs from the base commit, and new head paths
/// (renamed or added files).
fn changed_paths(files: &Materialized) -> BTreeSet<String> {
    files
        .head
        .iter()
        .filter(|(path, content)| files.base.get(*path) != Some(*content))
        .map(|(path, _)| path.clone())
        .collect()
}

/// Line-independent identity of a finding: kind, sorted paths after renames,
/// and symbol. A clone group has line ranges in its symbol, so its identity
/// holds the sorted line counts and the text of its instances instead. The
/// audit key of a clone group holds its size and a hash of its text too, so a
/// clone that grows with added lines, or whose text an edit changes, is a new
/// clone group.
type Identity = (String, Vec<String>, String);

fn identity(
    key: &FindingKey,
    renames: &BTreeMap<&str, &str>,
    contents: &BTreeMap<String, String>,
) -> Identity {
    let mut paths: Vec<String> = key
        .path
        .split(" -> ")
        .map(|path| renames.get(path).copied().unwrap_or(path).to_string())
        .collect();
    paths.sort();
    let symbol = if key.kind == keys::DUPLICATION_KIND {
        format!(
            "{}#{}",
            clone_line_counts(&key.symbol),
            clone_texts(&key.symbol, contents)
        )
    } else {
        key.symbol.clone()
    };
    (key.kind.clone(), paths, symbol)
}

#[test]
#[ignore = "needs the fallow-mcp binary; run with: cargo build -p fallow-mcp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn i6_suppressions_and_baselines_never_add_findings() {
    run_invariant("I6", |model| {
        let with = Project::new_without_git(model, true);
        let without = Project::new_without_git(model, false);
        let unscoped = Scope::default();
        for analysis in Analysis::WITH_ARCHITECTURE {
            let context = format!("{analysis:?}");
            let with_envelope = cli_analysis_envelope(analysis, &with.root, &unscoped, None);
            let without_envelope = cli_analysis_envelope(analysis, &without.root, &unscoped, None);
            with.explain(invariants::i6_suppression_never_adds(
                &context,
                &analysis.keys(&with_envelope),
                &analysis.keys(&without_envelope),
            ))?;
            if analysis.has_finding_ids() {
                with.explain(invariants::ids_kept(
                    &context,
                    "with suppression comments",
                    &dead_code_finding_ids(&with_envelope),
                    "with plain comments",
                    &dead_code_finding_ids(&without_envelope),
                ))?;
            }
            check_baseline_monotonic(analysis, &without, &without_envelope, &model.baseline_mask)?;
        }
        let combined =
            |project: &Project| combined_keys(&cli_envelope(&run_cli(&project.root, &[]))).all();
        with.explain(invariants::i6_suppression_never_adds(
            "combined",
            &combined(&with),
            &combined(&without),
        ))
    });
}

fn check_baseline_monotonic(
    analysis: Analysis,
    project: &Project,
    none: &Value,
    mask: &[bool],
) -> Verdict {
    let (full, partial) = save_baselines(analysis, project, mask);
    let unscoped = Scope::default();
    let context = format!("{analysis:?} baseline");
    let with_partial = cli_analysis_envelope(analysis, &project.root, &unscoped, Some(&partial));
    let with_full = cli_analysis_envelope(analysis, &project.root, &unscoped, Some(&full));
    project.explain(invariants::i6_baseline_never_adds(
        &context,
        &analysis.keys(none),
        &analysis.keys(&with_partial),
        &analysis.keys(&with_full),
    ))?;
    if analysis.has_finding_ids() {
        let partial_ids = dead_code_finding_ids(&with_partial);
        project.explain(invariants::ids_kept(
            &context,
            "partial baseline",
            &partial_ids,
            "no baseline",
            &dead_code_finding_ids(none),
        ))?;
        project.explain(invariants::ids_kept(
            &context,
            "full baseline",
            &dead_code_finding_ids(&with_full),
            "partial baseline",
            &partial_ids,
        ))?;
        if analysis == Analysis::Architecture {
            // `fallow_engine::programmatic` takes a baseline path for dead
            // code only.
            return Ok(());
        }
        // `fallow_engine` reads a dead-code baseline with the same engine
        // function, so the partial baseline hides the same findings there,
        // and the findings that stay keep the same ids.
        project.explain(ids_sound_and_equal(
            &format!("{context}: CLI and fallow_engine"),
            &[
                ("CLI with the partial baseline".to_string(), partial_ids),
                (
                    "fallow_engine with the partial baseline".to_string(),
                    dead_code_finding_ids(&api_dead_code_envelope_with_baseline(
                        &project.root,
                        &partial,
                    )),
                ),
            ],
        ))?;
    }
    Ok(())
}

/// Save a full baseline of `analysis` and a partial copy that keeps the
/// entries `mask` selects. Returns (full, partial).
fn save_baselines(analysis: Analysis, project: &Project, mask: &[bool]) -> (PathBuf, PathBuf) {
    let full = project
        .scratch
        .join(format!("{}-full.json", analysis.cli_command()));
    let partial = project
        .scratch
        .join(format!("{}-partial.json", analysis.cli_command()));
    cli_save_baseline(analysis, &project.root, &full);
    let saved: Value =
        serde_json::from_str(&std::fs::read_to_string(&full).expect("read saved baseline"))
            .expect("parse saved baseline");
    std::fs::write(
        &partial,
        surfaces::subset_baseline(&saved, mask).to_string(),
    )
    .expect("write partial baseline");
    surfaces::check_baseline(&partial);
    (full, partial)
}

#[test]
#[ignore = "needs the fallow-mcp binary; run with: cargo build -p fallow-mcp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn i3_combined_sections_equal_standalone_commands() {
    run_invariant("I3", |model| {
        let project = Project::new_without_git(model, true);
        project.explain(combined_sections_agree(&project, None))?;
        let partial = Analysis::ALL
            .map(|analysis| save_baselines(analysis, &project, &model.baseline_mask).1);
        project.explain(combined_sections_agree(&project, Some(&partial)))
    });
}

/// Compare each section of bare `fallow` with its standalone command, both
/// with the same baseline of each analysis. Without baselines, also compare
/// `fallow_engine::programmatic::run_combined` against bare `fallow`.
fn combined_sections_agree(project: &Project, baselines: Option<&[PathBuf; 3]>) -> Verdict {
    let cli_envelope = cli_combined(&project.root, baselines);
    let sections = combined_keys(&cli_envelope);
    let unscoped = Scope::default();
    // The normalized envelope holds the architecture findings in the
    // dead-code section.
    let (architecture, dead_code): (KeySet, KeySet) = sections
        .dead_code
        .iter()
        .cloned()
        .partition(|key| fallow_output::ARCHITECTURE_RESULT_KEYS.contains(&key.kind.as_str()));
    let mut rows: Vec<(String, KeySet, KeySet)> = Analysis::ALL
        .into_iter()
        .zip([
            dead_code,
            sections.duplication.clone(),
            sections.health.clone(),
        ])
        .enumerate()
        .map(|(index, (analysis, section))| {
            let baseline = baselines.map(|paths| paths[index].as_path());
            (
                analysis.cli_command().to_string(),
                section,
                cli_keys(analysis, &project.root, &unscoped, baseline),
            )
        })
        .collect();
    rows.push((
        "architecture".to_string(),
        architecture,
        cli_keys(
            Analysis::Architecture,
            &project.root,
            &unscoped,
            baselines.map(|[dead_code, ..]| dead_code.as_path()),
        ),
    ));
    invariants::i3_sections_equal_standalone(
        if baselines.is_some() {
            "with partial baselines"
        } else {
            "without baselines"
        },
        &rows,
    )?;
    if baselines.is_none() {
        let api = combined_keys(&surfaces::api_combined(&project.root));
        for (label, cli_keys, api_keys) in [
            ("combined dead-code", &sections.dead_code, &api.dead_code),
            (
                "combined duplication",
                &sections.duplication,
                &api.duplication,
            ),
            ("combined health", &sections.health, &api.health),
        ] {
            invariants::keys_equal(
                &format!("CLI {label}"),
                cli_keys,
                &format!("fallow_engine {label}"),
                api_keys,
            )?;
        }
    }
    Ok(())
}

/// Positive control of I3 and I7. On the fixed project, full baselines empty
/// every section of bare `fallow`, and the bare JSON run states a failing
/// verdict that the human run of the same project exits on. Without this
/// control, a run that ignores the combined baseline flags, or a stated
/// verdict that never fails, passes I3 and I7 without a real check.
#[test]
fn combined_controls_see_baselines_and_verdicts() {
    let project = Project::new_without_git(&fixed_model(false), true);
    let full = Analysis::ALL.map(|analysis| save_baselines(analysis, &project, &[true]).0);
    let without = combined_keys(&cli_combined(&project.root, None));
    let with = combined_keys(&cli_combined(&project.root, Some(&full)));
    for (analysis, without, with) in [
        (Analysis::DeadCode, &without.dead_code, &with.dead_code),
        (
            Analysis::Duplication,
            &without.duplication,
            &with.duplication,
        ),
        (Analysis::Health, &without.health, &with.health),
    ] {
        assert!(
            !without.is_empty() && with.is_empty(),
            "a full {analysis:?} baseline must empty the bare `fallow` section\n{}",
            invariants::diff("no baseline", without, "full baseline", with)
        );
    }
    project
        .explain(combined_sections_agree(&project, Some(&full)))
        .unwrap_or_else(|err| panic!("{err}"));

    let json = run_cli(&project.root, &[]);
    let stated =
        invariants::stated_verdict(&cli_envelope(&json)).expect("bare `fallow` states a verdict");
    assert!(
        stated.enforced_failure && json.code == 1,
        "the bare JSON run exits on its default gate: {stated:?}, exit {}",
        json.code
    );
    let human = run_cli_format(&project.root, &[], "human");
    assert_eq!(
        human.code, 1,
        "the human run fails on the same project\n{}",
        human.stderr
    );

    let advisory = run_cli(&project.root, &["--report-only".to_string()]);
    let stated = invariants::stated_verdict(&cli_envelope(&advisory)).expect("report-only verdict");
    assert!(stated.failed && !stated.enforced_failure && advisory.code == 0);
}

/// The gate that a command of the I7 comparison arms beyond its default rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Arm {
    /// Only the default exit rule of the command.
    Default,
    /// `--fail-on-regression` against a regression baseline of the case.
    Regression,
}

/// Which parallel I7 shard owns a [`VerdictCommand`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VerdictShard {
    /// Standalone analysis commands that need no git history; their CLI JSON
    /// envelopes are reused by [`mcp_verdicts_agree`].
    Standalone,
    /// Combined, security (unscoped) and regression-gate commands that need no
    /// git history.
    CombinedAndRegression,
    /// Commands that read git history (`audit --base` and `security --gate`).
    GitGates,
}

/// One command of the I7 comparison.
struct VerdictCommand {
    args: &'static [&'static str],
    /// Also compare the `--group-by directory` envelope.
    grouped: bool,
    arm: Arm,
    shard: VerdictShard,
}

const VERDICT_COMMANDS: &[VerdictCommand] = &[
    VerdictCommand {
        args: &["dead-code"],
        grouped: true,
        arm: Arm::Default,
        shard: VerdictShard::Standalone,
    },
    VerdictCommand {
        args: &["architecture"],
        grouped: true,
        arm: Arm::Default,
        shard: VerdictShard::Standalone,
    },
    VerdictCommand {
        args: &["duplication"],
        grouped: true,
        arm: Arm::Default,
        shard: VerdictShard::Standalone,
    },
    VerdictCommand {
        args: &["health"],
        grouped: true,
        arm: Arm::Default,
        shard: VerdictShard::Standalone,
    },
    VerdictCommand {
        args: &["security"],
        grouped: false,
        arm: Arm::Default,
        shard: VerdictShard::CombinedAndRegression,
    },
    VerdictCommand {
        args: &["audit", "--base", BASE_REF],
        grouped: false,
        arm: Arm::Default,
        shard: VerdictShard::GitGates,
    },
    VerdictCommand {
        args: &[],
        grouped: true,
        arm: Arm::Default,
        shard: VerdictShard::CombinedAndRegression,
    },
    VerdictCommand {
        args: &["--report-only"],
        grouped: true,
        arm: Arm::Default,
        shard: VerdictShard::CombinedAndRegression,
    },
    VerdictCommand {
        args: &["--fail-on-findings"],
        grouped: true,
        arm: Arm::Default,
        shard: VerdictShard::CombinedAndRegression,
    },
    VerdictCommand {
        args: &[
            "security",
            "--candidates",
            "--gate",
            "new",
            "--changed-since",
            BASE_REF,
        ],
        grouped: false,
        arm: Arm::Default,
        shard: VerdictShard::GitGates,
    },
    VerdictCommand {
        args: &["dead-code"],
        grouped: false,
        arm: Arm::Regression,
        shard: VerdictShard::CombinedAndRegression,
    },
    VerdictCommand {
        args: &[],
        grouped: false,
        arm: Arm::Regression,
        shard: VerdictShard::CombinedAndRegression,
    },
];

/// Every command row that states a verdict has an I7 case, so a new analysis
/// command cannot skip the JSON-versus-human verdict comparison.
#[test]
fn every_verdict_command_row_has_an_i7_case() {
    for row in fallow_types::command_surfaces::COMMAND_ENVELOPES {
        let covered = VERDICT_COMMANDS
            .iter()
            .any(|command| command.args.first() == Some(&row.command));
        assert_eq!(
            covered,
            row.verdict,
            "`fallow {}`: COMMAND_ENVELOPES says verdict={} but VERDICT_COMMANDS {} it",
            row.command,
            row.verdict,
            if covered { "lists" } else { "lacks" }
        );
    }
}

/// Compare the standalone gates and the MCP subprocess verdicts without Git.
#[test]
#[ignore = "needs the fallow-mcp binary; run with: cargo build -p fallow-mcp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn i7_standalone_and_mcp_verdicts_agree() {
    run_invariant("I7 (standalone/MCP)", |model| {
        let project = Project::new_without_git(model, true);
        for command in VERDICT_COMMANDS
            .iter()
            .filter(|command| command.shard == VerdictShard::Standalone)
        {
            let runs = verdict_runs(&project, command, &[]);
            project.explain(invariants::i7_verdicts_agree(&runs))?;
        }
        project.explain(mcp_verdicts_agree(&project))
    });
}

/// Second parallel I7 shard: combined, unscoped security and regression-gate
/// verdicts without initializing git.
#[test]
#[ignore = "needs the fallow-mcp binary; run with: cargo build -p fallow-mcp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn i7_combined_and_regression_verdicts_agree() {
    run_invariant("I7 (combined/regression)", |model| {
        let project = Project::new_without_git(model, true);
        // The first mask bit keeps the counts of the head commit, so the
        // regression gate passes, or sets them to zero, so a finding fails it.
        let keep_counts = model.baseline_mask.first().copied().unwrap_or(true);
        let regression = regression_args(&project, keep_counts);
        for command in VERDICT_COMMANDS
            .iter()
            .filter(|command| command.shard == VerdictShard::CombinedAndRegression)
        {
            let extra = match command.arm {
                Arm::Default => &[][..],
                Arm::Regression => &*regression,
            };
            project.explain(invariants::i7_verdicts_agree(&verdict_runs(
                &project, command, extra,
            )))?;
        }
        Ok(())
    });
}

/// Third parallel I7 shard: git-backed verdicts (`audit --base` and
/// `security --gate new --changed-since`).
#[test]
#[ignore = "needs the fallow-mcp binary; run with: cargo build -p fallow-mcp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn i7_git_gate_verdicts_agree() {
    run_invariant("I7 (git gates)", |model| {
        let project = Project::new(model, true);
        for command in VERDICT_COMMANDS
            .iter()
            .filter(|command| command.shard == VerdictShard::GitGates)
        {
            project.explain(invariants::i7_verdicts_agree(&verdict_runs(
                &project,
                command,
                &[],
            )))?;
        }
        Ok(())
    });
}

/// The flags that arm the regression gate against a regression baseline of
/// `project`. With `keep_counts`, the baseline holds the counts of the head
/// commit. Without it, every count is zero, so any finding fails the gate.
fn regression_args(project: &Project, keep_counts: bool) -> Vec<String> {
    let path = project.scratch.join(if keep_counts {
        "regression-kept.json"
    } else {
        "regression-zero.json"
    });
    if !path.is_file() {
        surfaces::cli_save_regression_baseline(&project.root, &path);
        if !keep_counts {
            let text = std::fs::read_to_string(&path).expect("read regression baseline");
            let mut saved: Value = serde_json::from_str(&text).expect("regression baseline JSON");
            // The counts sit in `dead_code`. Other members, such as the analysis
            // identity, must keep their values.
            let counts = saved["dead_code"]
                .as_object_mut()
                .expect("the regression baseline holds dead-code counts");
            for count in counts.values_mut() {
                if count.is_u64() {
                    *count = Value::from(0);
                }
            }
            std::fs::write(&path, saved.to_string()).expect("write regression baseline");
        }
    }
    vec![
        "--fail-on-regression".to_string(),
        "--regression-baseline".to_string(),
        path.display().to_string(),
    ]
}

/// Run one command with `extra` flags in JSON (and grouped JSON) and in the
/// human format.
fn verdict_runs(
    project: &Project,
    command: &VerdictCommand,
    extra: &[String],
) -> VerdictRuns<'static> {
    let mut args: Vec<String> = command.args.iter().map(ToString::to_string).collect();
    args.extend_from_slice(extra);
    let json = run_cli(&project.root, &args);
    let mut machine = vec![("JSON".to_string(), cli_verdict_envelope(&json), json.code)];
    if command.grouped {
        let mut grouped = args.clone();
        grouped.extend(["--group-by".to_string(), "directory".to_string()]);
        let output = run_cli(&project.root, &grouped);
        machine.push((
            "grouped JSON".to_string(),
            cli_verdict_envelope(&output),
            output.code,
        ));
    }
    VerdictRuns {
        command: command
            .args
            .first()
            .copied()
            .filter(|arg| !arg.starts_with('-'))
            .unwrap_or("fallow"),
        machine,
        human_code: cli_human_verdict_code(&project.root, &args),
    }
}

/// The baseline that selects the subprocess route also adds a gate.
/// Give both commands the same file to compare all gate outcomes.
fn mcp_verdicts_agree(project: &Project) -> Verdict {
    let unscoped = Scope::default();
    let mut problems = Vec::new();
    for analysis in Analysis::ALL {
        let file = surfaces::fallback_baseline(analysis, &project.scratch, false);
        let cli = cli_analysis_envelope(analysis, &project.root, &unscoped, Some(&file));
        let mcp = with_server(|server| {
            mcp_envelope(
                server,
                McpPath::CliFallback,
                analysis,
                &project.root,
                &unscoped,
                &project.scratch,
            )
        });
        let (cli_verdict, mcp_verdict) = (
            invariants::stated_verdict(&cli),
            invariants::stated_verdict(&mcp),
        );
        if cli_verdict != mcp_verdict || cli["gate_outcomes"] != mcp["gate_outcomes"] {
            problems.push(format!(
                "{analysis:?}: CLI states {cli_verdict:?} ({}), MCP CliFallback states \
                 {mcp_verdict:?} ({})",
                cli["gate_outcomes"], mcp["gate_outcomes"]
            ));
        }
    }
    if problems.is_empty() {
        return Ok(());
    }
    Err(format!("MCP verdicts differ:\n{}", problems.join("\n")))
}

/// Positive control of I7 for the armed gates. On fixed projects, each gate
/// that a machine run enforces fails: `--fail-on-regression` against a
/// baseline with zero counts, `--fail-on-stale-baseline` against a baseline
/// with entries that suppression comments removed, and `security --gate new`
/// on a head commit that adds a sink. Bare `fallow --format json` exits 1 on
/// the first two, and `security --gate` exits 8. Without this control, a
/// harness that expects exit 0 from every bare machine run, or exit 1 from
/// every failed gate, passes I7 on the generated cases.
#[test]
#[ignore = "needs the fallow-mcp binary; run with: cargo build -p fallow-mcp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn i7_controls_see_every_armed_gate_fail() {
    let project = Project::new_without_git(&fixed_model(false), true);
    let regression = regression_args(&project, false);
    for command in VERDICT_COMMANDS
        .iter()
        .filter(|command| command.arm == Arm::Regression)
    {
        assert_armed_gate_fails(&project, command, &regression, "regression", 1);
    }

    // The same marked findings, once as plain comments and once suppressed:
    // a baseline of the plain copy has entries that the suppressed copy
    // does not match.
    let plain = Project::new_without_git(&fixed_model(true), false);
    let (baseline, _) = save_baselines(Analysis::DeadCode, &plain, &[true]);
    let suppressed = Project::new_without_git(&fixed_model(true), true);
    let stale = [
        "--baseline".to_string(),
        baseline.display().to_string(),
        "--fail-on-stale-baseline".to_string(),
    ];
    for command in VERDICT_COMMANDS
        .iter()
        .filter(|command| command.arm == Arm::Default && matches!(command.args, ["dead-code"] | []))
    {
        assert_armed_gate_fails(&suppressed, command, &stale, "stale-baseline", 1);
    }

    let mut files = fixed_model(false).materialize(true);
    files.head.insert(
        "src/sink.ts".to_string(),
        "import { exec } from \"node:child_process\";\nexport function run(command: string): void {\n  exec(command);\n}\n"
            .to_string(),
    );
    let sink = Project::from_files(files);
    let security = VERDICT_COMMANDS
        .iter()
        .find(|command| command.args.first() == Some(&"security") && command.args.len() > 1)
        .expect("I7 runs `security --gate`");
    assert_armed_gate_fails(&sink, security, &[], "security", 8);
}

/// Positive control of I7 for the `complexity-*` rules. On the fixed project,
/// `health` reports complexity findings. With the rules at `error`, the
/// enforced `health-findings` gate fails and the machine run exits 1. With the
/// rules at `warn`, the same findings stay in the report, the gate passes and
/// the run exits 0. The generator writes no config file, so without this
/// control no case reaches a `warn` complexity rule.
#[test]
#[ignore = "needs the fallow-mcp binary; run with: cargo build -p fallow-mcp && cargo test -p fallow-cli --test drift -- --include-ignored"]
fn i7_controls_see_complexity_rules_decide_the_health_gate() {
    let health = VERDICT_COMMANDS
        .iter()
        .find(|command| command.args == ["health"])
        .expect("I7 runs `health`");
    for (rule, status, code) in [("error", "fail", 1), ("warn", "pass", 0)] {
        let mut files = fixed_model(false).materialize(true);
        let config = format!(
            r#"{{ "rules": {{ "high-cyclomatic-complexity": "{rule}", "high-cognitive-complexity": "{rule}", "high-crap-score": "{rule}" }} }}"#
        );
        files
            .base
            .insert(".fallowrc.json".to_string(), config.clone());
        files.head.insert(".fallowrc.json".to_string(), config);
        let project = Project::from_head_files(files);
        let runs = verdict_runs(&project, health, &[]);
        project
            .explain(invariants::i7_verdicts_agree(&runs))
            .unwrap_or_else(|err| panic!("{err}"));
        let (_, envelope, exit) = &runs.machine[0];
        let outcome = &envelope["gate_outcomes"]["health-findings"];
        assert!(
            envelope["findings"]
                .as_array()
                .is_some_and(|items| !items.is_empty()),
            "rules {rule}: `health` reports no complexity finding: {envelope}"
        );
        assert!(
            outcome["status"] == status && outcome["enforced"] == true && *exit == code,
            "rules {rule}: `health` must give `health-findings` {status} with exit {code}, \
             got exit {exit}: {}",
            envelope["gate_outcomes"]
        );
    }
}

/// Run `command` with `extra` flags, check I7 on it, and require that the
/// enforced gate `gate` fails and that the machine run exits with `code`.
fn assert_armed_gate_fails(
    project: &Project,
    command: &VerdictCommand,
    extra: &[String],
    gate: &str,
    code: i32,
) {
    let runs = verdict_runs(project, command, extra);
    project
        .explain(invariants::i7_verdicts_agree(&runs))
        .unwrap_or_else(|err| panic!("{err}"));
    let (_, envelope, exit) = &runs.machine[0];
    let outcome = &envelope["gate_outcomes"][gate];
    assert!(
        outcome["status"] == "fail" && outcome["enforced"] == true && *exit == code,
        "{:?} {extra:?} must fail the enforced `{gate}` gate with exit {code}, got exit {exit}: {}",
        command.args,
        envelope["gate_outcomes"]
    );
}

/// Run every [`VERDICT_COMMANDS`] entry on `project` and assert I7 holds.
fn check_all_verdict_commands(project: &Project, context: &str) {
    let regression = regression_args(project, false);
    for command in VERDICT_COMMANDS {
        let extra = match command.arm {
            Arm::Default => &[][..],
            Arm::Regression => &*regression,
        };
        project
            .explain(invariants::i7_verdicts_agree(&verdict_runs(
                project, command, extra,
            )))
            .unwrap_or_else(|err| panic!("{context}: {err}"));
    }
}

/// The fixed project model. `suppressed` marks one unused export, one unused
/// file, both sites of the clone group and the complex function for a
/// suppression comment.
fn fixed_model(suppressed: bool) -> ProjectModel {
    use crate::model::{ChangeSpec, DepSpec, ExportSpec, FileSpec, MarkedBlock};
    let file = |exports: usize, imports: Vec<(usize, usize)>| FileSpec {
        second_package: false,
        entry_imported: true,
        suppress_file: false,
        exports: (0..exports)
            .map(|index| ExportSpec {
                is_type: index % 2 == 1,
                suppressed: false,
            })
            .collect(),
        imports,
    };
    let mut first = file(2, vec![(1, 0)]);
    // `e0x0`: an unused value export.
    first.exports[0].suppressed = suppressed;
    // Nothing imports this file, so it is an unused file.
    let orphan = FileSpec {
        entry_imported: false,
        suppress_file: suppressed,
        ..file(0, vec![])
    };
    ProjectModel {
        workspaces: false,
        files: vec![first, file(2, vec![]), file(1, vec![]), orphan],
        deps: vec![DepSpec {
            used_by: None,
            dev: false,
        }],
        duplicate: Some((1, 2, suppressed)),
        complex: Some(MarkedBlock {
            file: 0,
            suppressed,
        }),
        changes: vec![ChangeSpec::Add],
        baseline_mask: vec![true, false],
    }
}
