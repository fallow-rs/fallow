//! Low-thread and concurrency harness for CLI analysis commands.
//!
//! Guards three historical hang and determinism defect classes:
//! - Issues #5668 and #5756: `audit --base` with `production.deadCode: true`
//!   starts the test-side scan and parallel head/base passes on a 1-thread or
//!   2-thread Rayon pool.
//! - PR #8215: a Mocha config larger than ~15 KB with two distinct glob sets
//!   parses on a scoped stack thread while holding a Rayon worker, which
//!   deadlocked `--threads 1` when `PrefixGlobIndex::build` queued work back
//!   on the same pool.
//! - Concurrent-audit smoke coverage: multiple `audit --base` processes run in
//!   parallel on the same repository at `--threads 1` and `--threads 2` and
//!   must agree byte-for-byte. The macOS pipe-inheritance race (#6461) is
//!   guarded directly by `crates/process/src/inherited_fds.rs`.

use std::fmt::Write as _;
use std::path::Path;

use tempfile::TempDir;

use crate::common::{
    CommandOutput, DEFAULT_COMMAND_TIMEOUT, canonical_report, commit_all, fallow_command, git,
    output_bounded_with_timeout, parse_analysis,
};

fn write(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

/// Build a shared 15-line function block so duplication reports a cross-package
/// clone group under `rayon::join`.
fn duplicated_block(fn_name: &str) -> String {
    format!(
        "export function {fn_name}(items: number[]): number {{\n\
         \x20 let sum = 0;\n\
         \x20 let factor = 1;\n\
         \x20 for (const item of items) {{\n\
         \x20   if (item > 10) {{\n\
         \x20     sum += item * factor;\n\
         \x20     factor += 1;\n\
         \x20   }} else if (item > 0) {{\n\
         \x20     sum += item + factor;\n\
         \x20   }} else {{\n\
         \x20     sum -= item;\n\
         \x20   }}\n\
         \x20 }}\n\
         \x20 return sum + factor;\n\
         }}\n"
    )
}

/// Build a Mocha config larger than the ~15 KB inline stack parse limit so
/// `fallow_extract` parses it on a scoped thread while holding a pool worker.
///
/// The `spec` array must contain two patterns that differ in both literal
/// directory and suffix (`test/**/*.spec.ts` and `spec/**/*.test.ts`). One
/// glob set does not fan out on the Rayon pool, so a single spec cannot catch
/// the `#8215` pool deadlock.
fn large_mocha_config() -> String {
    let mut text = String::with_capacity(20 * 1024);
    for i in 0..320 {
        writeln!(
            &mut text,
            "// padding line {i:03}: keeps the Mocha config above the inline stack threshold"
        )
        .unwrap();
    }
    text.push_str("module.exports = { spec: ['test/**/*.spec.ts', 'spec/**/*.test.ts'] };\n");
    assert!(
        text.len() > 18 * 1024,
        "Mocha config must exceed the ~15 KB inline parse threshold"
    );
    text
}

/// Create a two-workspace git repo with `production.deadCode: true`, an
/// inherited tsconfig alias, a >18 KB Mocha config with two glob sets, a
/// test-imported production export, a cross-workspace clone group, and a
/// branch commit introducing a new unused export.
fn build_low_thread_workspace_repo() -> TempDir {
    let dir = TempDir::new().unwrap();
    let root = dir.path();

    write(
        root,
        "package.json",
        r#"{
  "name": "thread-harness",
  "private": true,
  "version": "1.0.0",
  "workspaces": ["packages/*"],
  "devDependencies": { "mocha": "^10.0.0", "vitest": "^3.0.0" }
}"#,
    );
    write(
        root,
        ".fallowrc.json",
        r#"{"production":{"deadCode":true}}"#,
    );
    write(
        root,
        "tsconfig.base.json",
        r#"{
  "compilerOptions": {
    "baseUrl": ".",
    "paths": {
      "@harness/lib": ["packages/lib/src/api.ts"]
    }
  }
}"#,
    );

    write(
        root,
        "packages/lib/package.json",
        r#"{"name":"@harness/lib","private":true}"#,
    );
    write(
        root,
        "packages/lib/tsconfig.json",
        r#"{"extends":"../../tsconfig.base.json"}"#,
    );
    write(
        root,
        "packages/lib/src/api.ts",
        "import { computeLib } from './dup';\n\
         export function usedByApp(values: number[]): number { return computeLib(values); }\n\
         export function usedOnlyByTests(value: number): number { return value * 2; }\n\
         export const inheritedDead = 'inherited';\n",
    );
    write(
        root,
        "packages/lib/src/dup.ts",
        &duplicated_block("computeLib"),
    );

    write(
        root,
        "packages/app/package.json",
        r#"{
  "name": "@harness/app",
  "private": true,
  "main": "src/index.ts",
  "devDependencies": { "mocha": "^10.0.0", "vitest": "^3.0.0" }
}"#,
    );
    write(
        root,
        "packages/app/tsconfig.json",
        r#"{"extends":"../../tsconfig.base.json"}"#,
    );
    write(root, "packages/app/.mocharc.js", &large_mocha_config());
    write(
        root,
        "packages/app/src/dup.ts",
        &duplicated_block("computeApp"),
    );
    write(
        root,
        "packages/app/src/feature.ts",
        "export const featureLive = (n: number) => n + 1;\n",
    );
    write(
        root,
        "packages/app/src/index.ts",
        "import { usedByApp } from '@harness/lib';\n\
         import { computeApp } from './dup';\n\
         import { featureLive } from './feature';\n\
         export function runApp(values: number[]): number {\n\
           return usedByApp(values) + computeApp(values) + featureLive(values.length);\n\
         }\n",
    );
    write(
        root,
        "packages/app/test/app.spec.ts",
        "import { usedOnlyByTests } from '@harness/lib';\n\
         console.log(usedOnlyByTests(21));\n",
    );

    git(root, &["init", "-b", "main"]);
    commit_all(root, "base");

    git(root, &["checkout", "-b", "head"]);
    write(
        root,
        "package.json",
        r#"{
  "name": "thread-harness",
  "private": true,
  "version": "1.0.1",
  "workspaces": ["packages/*"],
  "devDependencies": { "mocha": "^10.0.0", "vitest": "^3.0.0" }
}"#,
    );
    write(
        root,
        "packages/app/src/feature.ts",
        "export const featureLive = (n: number) => n + 2;\n\
         export const introducedDead = 'introduced';\n",
    );
    write(
        root,
        "packages/lib/src/api.ts",
        "import { computeLib } from './dup';\n\
         export function usedByApp(values: number[]): number { return computeLib(values) + 1; }\n\
         export function usedOnlyByTests(value: number): number { return value * 2; }\n\
         export const inheritedDead = 'inherited';\n",
    );
    commit_all(root, "introduce dead export and update workspace");

    dir
}

fn run_bounded(root: &Path, args: &[&str], cache_dir: Option<&Path>) -> CommandOutput {
    let mut cmd = fallow_command();
    if let Some(cache) = cache_dir {
        cmd.env("FALLOW_CACHE_DIR", cache);
    }
    cmd.arg("--root").arg(root).args(args);
    CommandOutput::from_process(output_bounded_with_timeout(
        &mut cmd,
        DEFAULT_COMMAND_TIMEOUT,
    ))
}

/// Run one command across every `thread_counts` entry, verify identical exit
/// code and canonical JSON across all of them, and return the first output.
fn run_and_compare_thread_counts(
    root: &Path,
    label: &str,
    base_args: &[&str],
    thread_counts: &[Option<&str>],
) -> CommandOutput {
    let mut runs = Vec::with_capacity(thread_counts.len());
    for &threads in thread_counts {
        let mut args = base_args.to_vec();
        if let Some(count) = threads {
            args.extend(["--threads", count]);
        }
        args.extend(["--no-cache", "--format", "json", "--quiet"]);
        let output = run_bounded(root, &args, None);
        assert!(
            output.code == 0 || output.code == 1,
            "{label} (threads={threads:?}) failed: code={} stderr={}",
            output.code,
            output.stderr
        );
        runs.push((threads, output));
    }

    let (first_threads, first) = runs.remove(0);
    let first_canon = canonical_report(&first);
    for (threads, output) in runs {
        assert_eq!(
            first.code, output.code,
            "{label} exit code mismatch: threads={first_threads:?} vs threads={threads:?}"
        );
        assert_eq!(
            first_canon,
            canonical_report(&output),
            "{label} canonical JSON mismatch: threads={first_threads:?} vs threads={threads:?}"
        );
    }
    first
}

#[test]
fn low_thread_runs_finish_and_match_across_thread_counts() {
    let repo = build_low_thread_workspace_repo();
    let root = repo.path();

    let audit_t1 = run_and_compare_thread_counts(
        root,
        "audit --base",
        &["audit", "--base", "main"],
        &[Some("1"), Some("2"), None],
    );
    let audit_json = parse_analysis(&audit_t1);
    assert!(
        audit_json.to_string().contains("introducedDead"),
        "audit must report the introduced unused export: {audit_json:#}"
    );

    let dc_t1 = run_and_compare_thread_counts(
        root,
        "dead-code",
        &["dead-code"],
        &[Some("1"), Some("2"), None],
    );
    let dc_json = parse_analysis(&dc_t1);
    assert!(
        dc_json["unresolved_imports"].as_array().unwrap().is_empty(),
        "inherited tsconfig alias @harness/lib must resolve: {dc_json:#}"
    );
    let unused_exports = dc_json["unused_exports"].as_array().unwrap();
    for expected in ["introducedDead", "inheritedDead", "usedOnlyByTests"] {
        assert!(
            unused_exports
                .iter()
                .any(|item| item["export_name"] == expected),
            "expected unused export `{expected}` in production dead-code output: {dc_json:#}"
        );
    }
    let test_only = unused_exports
        .iter()
        .find(|item| item["export_name"] == "usedOnlyByTests")
        .unwrap();
    assert!(
        test_only["test_importers"]["files"]
            .as_array()
            .is_some_and(|files| !files.is_empty()),
        "production test-side scan must attach test_importers to usedOnlyByTests: {test_only:#}"
    );

    let combined_t1 = run_and_compare_thread_counts(root, "combined", &[], &[Some("1"), Some("2")]);
    let combined_json = parse_analysis(&combined_t1);
    assert!(
        !combined_json["duplication"]["clone_groups"]
            .as_array()
            .unwrap()
            .is_empty(),
        "combined run must report the cross-workspace clone group: {combined_json:#}"
    );
}

#[test]
fn concurrent_low_thread_audits_finish_with_identical_results() {
    let repo = build_low_thread_workspace_repo();
    let root = repo.path();

    let thread_counts = ["1", "2", "1", "2"];
    let results: Vec<(i32, String)> = std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(thread_counts.len());
        for &threads in &thread_counts {
            handles.push(scope.spawn(move || {
                let cache = TempDir::new().unwrap();
                let output = run_bounded(
                    root,
                    &[
                        "audit",
                        "--base",
                        "main",
                        "--threads",
                        threads,
                        "--no-cache",
                        "--format",
                        "json",
                        "--quiet",
                    ],
                    Some(cache.path()),
                );
                assert!(
                    output.code == 0 || output.code == 1,
                    "concurrent audit --threads {threads} failed: code={} stderr={}",
                    output.code,
                    output.stderr
                );
                let parsed = parse_analysis(&output);
                assert!(
                    parsed.to_string().contains("introducedDead"),
                    "concurrent audit --threads {threads} missed introducedDead: {parsed:#}"
                );
                (output.code, canonical_report(&output))
            }));
        }
        handles
            .into_iter()
            .map(|handle| handle.join().expect("audit worker thread panicked"))
            .collect()
    });

    let (first_code, first_report) = &results[0];
    for (idx, (code, report)) in results.iter().enumerate().skip(1) {
        assert_eq!(
            code, first_code,
            "concurrent audit #{idx} exit code differed"
        );
        assert_eq!(
            report, first_report,
            "concurrent audit #{idx} canonical JSON differed"
        );
    }
}
