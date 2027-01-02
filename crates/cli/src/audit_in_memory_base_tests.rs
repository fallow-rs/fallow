use crate::audit::AuditFlags;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use fallow_config::{AuditGate, AuditWorsened, OutputFormat};
use fallow_engine::audit::audit_run::{
    AuditAnalyses, AuditBackend, AuditKeySnapshot, AuditRunInput, BaseReuseOptions,
    InMemoryBaseOutcome, base_focus_files, cleared_complexity, remap_focus_files,
};
use rustc_hash::FxHashSet;

use super::{AuditBaseSnapshotCacheKey, HeadAnalyses, InMemoryBaseResult};
use crate::audit::{
    AuditAnalysisSelection, AuditArtifacts, AuditOptions, AuditTypeAwareOptions, FailOnFindings,
    WeakeningGate, base_run::BaseRunInputs, runs,
};

fn run_head_with_in_memory_base(
    backend: &AuditArtifacts<'_>,
    input: &AuditRunInput<'_>,
) -> InMemoryBaseResult<HeadAnalyses, AuditBaseSnapshotCacheKey, std::process::ExitCode> {
    fallow_engine::thread_pool::in_audit_pool(|| {
        super::run_head_with_in_memory_base(backend, input)
    })
}

fn run_git(root: &Path, args: &[&str]) {
    let status = fallow_engine::changed_files::git_command_in(root)
        .args(["-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"])
        .args(args)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .expect("git command should spawn");
    assert!(
        status.success(),
        "git {args:?} failed in {}",
        root.display()
    );
}

fn init_sample_repo() -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::TempDir::new().expect("temp dir should be created");
    let root = dunce::canonicalize(tmp.path()).expect("temp dir should canonicalize");
    run_git(&root, &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(root.join("src")).expect("src dir should be created");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"sample","main":"src/index.ts"}"#,
    )
    .expect("package.json should write");
    std::fs::write(
        root.join("src/styles.css"),
        ".used-cls { color: red; }\n.doc-cls { color: blue; }\n.unused-cls { color: green; }\n",
    )
    .expect("styles.css should write");
    std::fs::write(root.join("README.md"), "Uses `doc-cls` class.\n")
        .expect("README.md should write");
    std::fs::write(
        root.join("src/helper.ts"),
        "export function usedFn(x: number): number { return x + 1; }\n\
         export function sharedFn(x: number): number { return x * 2; }\n\
         export function oldUnused(): number { return 42; }\n",
    )
    .expect("helper.ts should write");
    std::fs::write(
        root.join("src/index.ts"),
        "import { usedFn, sharedFn } from './helper';\n\
         export const view = '<div class=\"used-cls\">' + usedFn(1) + sharedFn(2) + '</div>';\n",
    )
    .expect("index.ts should write");
    run_git(&root, &["add", "."]);
    run_git(&root, &["commit", "-q", "-m", "initial"]);
    (tmp, root)
}

#[expect(
    clippy::ref_option,
    reason = "AuditOptions.config_path takes &Option<PathBuf>"
)]
fn test_audit_options<'a>(
    root: &'a Path,
    config_path: &'a Option<PathBuf>,
    cache_dir: &'a Path,
) -> AuditOptions<'a> {
    AuditOptions {
        root,
        config_path,
        cache_dir,
        output: OutputFormat::Json,
        json_style: crate::json_style::JsonStyle::default(),
        flags: fallow_types::flag_set!(AuditFlags {
            NO_CACHE: true,
            QUIET: true,
            CSS: true,
            CSS_DEEP: true,
        }),
        threads: 2,
        changed_since: None,
        production_dead_code: None,
        production_health: None,
        production_duplication: None,
        workspace: None,
        changed_workspaces: None,
        group_by: None,
        dead_code_baseline: None,
        health_baseline: None,
        duplication_baseline: None,
        health_baseline_mode: fallow_engine::baseline::HealthBaselineMode::default(),
        max_crap: None,
        coverage: None,
        coverage_root: None,
        gate: AuditGate::NewOnly,
        worsened: AuditWorsened::Warn,
        fail_on_findings: FailOnFindings::Off,
        fail_on_weakening: WeakeningGate::default(),
        analyses: AuditAnalysisSelection::ALL,
        runtime_coverage: None,
        min_invocations_hot: 100,
        mutation_report: None,
        max_decisions: 4,
        mark_viewed: &[],
        walkthrough_file: None,
        critical_entries: &[],
        config_approvals: &[],
        scope: None,
    }
}

fn run_worktree_snapshot(
    backend: &AuditArtifacts<'_>,
    root: &Path,
    base_ref: &str,
    changed_files: &FxHashSet<PathBuf>,
) -> AuditKeySnapshot {
    let focus = base_focus_files(changed_files, &[]);
    let options = backend.opts.engine_options();
    let backend = backend.prepared(&options, (FxHashSet::default(), None), base_ref, &[]);
    let checkout = backend
        .create_base_checkout(base_ref, None)
        .expect("base worktree should be created");
    let base_root = dunce::canonicalize(checkout.path()).expect("base root should canonicalize");
    let remapped_focus =
        remap_focus_files(&focus, root, &base_root).expect("remapped focus should succeed");
    let base_analyses = backend
        .run_base(&base_root, Some(&remapped_focus))
        .expect("worktree base analysis should succeed");
    AuditKeySnapshot::from_base_view(&base_analyses.view(), Some(&remapped_focus))
}

fn assert_snapshots_equal(in_memory: &AuditKeySnapshot, worktree: &AuditKeySnapshot) {
    assert_eq!(in_memory.dead_code, worktree.dead_code);
    assert_eq!(in_memory.unscoped_dead_code, worktree.unscoped_dead_code);
    assert_eq!(in_memory.suppression_lines, worktree.suppression_lines);
    assert_eq!(in_memory.duplication, worktree.duplication);
    assert_eq!(in_memory.dupe_groups, worktree.dupe_groups);
    assert_eq!(
        in_memory.accepted_dupe_groups,
        worktree.accepted_dupe_groups
    );
    assert_eq!(in_memory.health, worktree.health);
    assert_eq!(in_memory.styling, worktree.styling);
    assert_eq!(in_memory.branching, worktree.branching);
    assert_eq!(in_memory.split_facts, worktree.split_facts);
    assert_eq!(in_memory.public_api, worktree.public_api);
}

fn line_count_reuse(compare_line_counts: bool) -> BaseReuseOptions {
    BaseReuseOptions {
        compare_line_counts,
        ..BaseReuseOptions::default()
    }
}

fn run_in_memory_check(
    opts: &AuditOptions<'_>,
    root: &Path,
    cache_dir: &Path,
    base_ref: &str,
    changed_files: &FxHashSet<PathBuf>,
    compare_line_counts: bool,
) -> (
    Option<
        InMemoryBaseOutcome<
            crate::audit::HeadAnalyses,
            crate::audit::cache::AuditBaseSnapshotCacheKey,
        >,
    >,
    AuditKeySnapshot,
) {
    let head = runs::options_run(opts).expect("resolved run should load");
    let backend = AuditArtifacts {
        opts,
        head: &head,
        host_root: root,
        type_aware: AuditTypeAwareOptions::default(),
        base_ref,
        base_run: OnceLock::new(),
    };
    let input = AuditRunInput {
        root,
        gate: AuditGate::NewOnly,
        worsened: AuditWorsened::Warn,
        fail_on_findings: false,
        gate_test_files: false,
        base_ref,
        cache_dir: Some(cache_dir),
        changed_files: changed_files.clone(),
        unscoped_changed_files: None,
        inherited_base_refs: &[],
        base_reuse: line_count_reuse(compare_line_counts),
    };
    let outcome = run_head_with_in_memory_base(&backend, &input).expect("run should not error");
    let worktree = run_worktree_snapshot(&backend, root, base_ref, changed_files);
    (outcome, worktree)
}

#[test]
fn in_memory_base_keeps_inspected_sources_and_cache_key_on_the_same_commit() {
    let (_tmp, root) = init_sample_repo();
    let source = root.join("src/helper.ts");
    let original = std::fs::read_to_string(&source).expect("read original helper");
    let base_sha = crate::base_worktree::git_rev_parse(&root, "HEAD").expect("initial commit");
    run_git(&root, &["branch", "base"]);
    std::fs::write(&source, "export const replacement = 2;\n").expect("replace helper");
    run_git(&root, &["commit", "-qam", "replace helper"]);

    let cache_dir = root.join(".fallow");
    let mut opts = test_audit_options(&root, &None, &cache_dir);
    opts.flags = opts.flags.without(AuditFlags::NO_CACHE);
    let head = runs::options_run(&opts).expect("resolve head");
    let backend = AuditArtifacts {
        opts: &opts,
        head: &head,
        host_root: &root,
        type_aware: AuditTypeAwareOptions::default(),
        base_ref: "base",
        base_run: OnceLock::new(),
    };
    let input = AuditRunInput {
        root: &root,
        gate: opts.gate,
        worsened: opts.worsened,
        fail_on_findings: false,
        gate_test_files: false,
        base_ref: backend.base_ref,
        cache_dir: Some(&cache_dir),
        changed_files: std::iter::once(source.clone()).collect(),
        unscoped_changed_files: None,
        inherited_base_refs: &[],
        base_reuse: BaseReuseOptions::default(),
    };

    let git = super::inspect_base_git_inputs(&backend, &input).expect("inspect base");
    run_git(&root, &["branch", "-f", "base", "HEAD"]);
    let super::PreparedBaseGit::NeedBase(need) =
        super::prepare_base_git_inputs(&backend, &input.changed_files, git).expect("prepare base")
    else {
        panic!("expected an uncached base");
    };
    let super::InMemoryBaseFiles::Eligible { sources, .. } = need.inspected else {
        panic!("expected a modified source");
    };
    assert_eq!(sources[&source], original);
    assert_eq!(need.cache_key.expect("cache enabled").base_sha, base_sha);
}

#[test]
fn in_memory_base_matches_worktree_base_snapshot_on_modified_sources_and_markdown() {
    let (_tmp, root) = init_sample_repo();
    let clone_body = "export function computeReport(items: number[]): number {\n\
        let total = 0;\n\
        for (const item of items) {\n\
            const scaled = item * 3 + 7;\n\
            const clamped = scaled > 100 ? 100 : scaled;\n\
            total += clamped;\n\
        }\n\
        return total;\n\
    }\n";
    std::fs::write(
        root.join("src/dup_a.ts"),
        format!("{clone_body}export const dupOld = 0;\n"),
    )
    .expect("dup_a should write");
    std::fs::write(root.join("src/dup_b.ts"), clone_body).expect("dup_b should write");
    std::fs::write(
        root.join("src/index.ts"),
        "import { usedFn, sharedFn } from './helper';\n\
         import { computeReport } from './dup_a';\n\
         import { computeReport as computeCopy } from './dup_b';\n\
         export const view = '<div class=\"used-cls\">' + usedFn(1) + sharedFn(2) + computeReport([1]) + computeCopy([2]) + '</div>';\n",
    )
    .expect("index.ts should write");
    run_git(&root, &["add", "."]);
    run_git(&root, &["commit", "-q", "-m", "add clone group"]);

    std::fs::write(
        root.join("src/index.ts"),
        "import { usedFn } from './helper';\n\
         import { computeReport } from './dup_a';\n\
         import { computeReport as computeCopy } from './dup_b';\n\
         export const view = '<div class=\"used-cls\">' + usedFn(1) + computeReport([1]) + computeCopy([2]) + '</div>';\n",
    )
    .expect("index.ts edit should write");
    std::fs::write(
        root.join("src/dup_a.ts"),
        format!("{clone_body}export const dupExtra = 1;\n"),
    )
    .expect("dup_a edit should write");
    std::fs::write(root.join("README.md"), "No class mentioned here.\n")
        .expect("README.md edit should write");
    std::fs::write(root.join("CHANGELOG.md"), "Added `unused-cls` note.\n")
        .expect("CHANGELOG.md should write");
    run_git(&root, &["add", "."]);
    run_git(&root, &["commit", "-q", "-m", "modify source and docs"]);

    let changed_files: FxHashSet<PathBuf> = [
        root.join("src/index.ts"),
        root.join("src/dup_a.ts"),
        root.join("README.md"),
        root.join("CHANGELOG.md"),
    ]
    .into_iter()
    .collect();
    let config_path = None;
    let cache_dir = root.join(".fallow-cache");
    let mut opts = test_audit_options(&root, &config_path, &cache_dir);
    opts.flags = opts.flags.without(AuditFlags::NO_CACHE);
    opts.flags = opts.flags.with(AuditFlags::BRIEF);
    let (outcome, worktree_snapshot) =
        run_in_memory_check(&opts, &root, &cache_dir, "HEAD~1", &changed_files, false);
    let Some(InMemoryBaseOutcome::Computed {
        snapshot: in_memory_snapshot,
        ..
    }) = outcome
    else {
        panic!("expected Computed outcome");
    };

    assert!(!worktree_snapshot.dead_code.is_empty());
    assert!(worktree_snapshot.unscoped_dead_code.len() > worktree_snapshot.dead_code.len());
    assert!(!worktree_snapshot.duplication.is_empty());
    assert!(!worktree_snapshot.dupe_groups.is_empty());
    assert!(!worktree_snapshot.styling.is_empty());
    assert!(!worktree_snapshot.public_api.is_empty());
    assert_snapshots_equal(&in_memory_snapshot, &worktree_snapshot);
}

#[test]
fn in_memory_base_uses_base_size_and_bom_for_max_file_lines() {
    let (_tmp, root) = init_sample_repo();
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"health":{"maxFileLines":2}}"#,
    )
    .expect("config should write");
    std::fs::write(
        root.join("src/index.ts"),
        "import { usedFn } from './helper';\nexport const view = usedFn(1);\n",
    )
    .expect("base index.ts should write");
    std::fs::write(
        root.join("src/bom.ts"),
        "\u{FEFF}export const bomA = 1;\nexport const bomB = 2;\n",
    )
    .expect("base bom.ts should write");
    run_git(&root, &["add", "."]);
    run_git(&root, &["commit", "-q", "-m", "two-line base files"]);

    std::fs::write(
        root.join("src/index.ts"),
        "import { usedFn } from './helper';\nimport { bomA, bomB } from './bom';\nexport const view = usedFn(1) + bomA + bomB;\n",
    )
    .expect("three-line head index.ts should write");
    std::fs::write(
        root.join("src/bom.ts"),
        "\u{FEFF}export const bomA = 1;\nexport const bomB = 2;\nexport const bomC = 3;\n",
    )
    .expect("three-line head bom.ts should write");
    run_git(&root, &["add", "."]);
    run_git(&root, &["commit", "-q", "-m", "grow files to three lines"]);

    let changed_files: FxHashSet<PathBuf> = [root.join("src/index.ts"), root.join("src/bom.ts")]
        .into_iter()
        .collect();
    let config_path = None;
    let cache_dir = root.join(".fallow-cache");
    let mut opts = test_audit_options(&root, &config_path, &cache_dir);
    opts.flags = opts.flags.without(AuditFlags::NO_CACHE);
    let (outcome, worktree_snapshot) =
        run_in_memory_check(&opts, &root, &cache_dir, "HEAD~1", &changed_files, true);
    let Some(InMemoryBaseOutcome::Computed {
        snapshot: in_memory_snapshot,
        ..
    }) = outcome
    else {
        panic!("expected Computed outcome");
    };
    assert!(
        worktree_snapshot
            .health
            .keys()
            .all(|k| !k.contains("src/index.ts") && !k.contains("src/bom.ts")),
        "two-line base files must not exceed maxFileLines=2"
    );
    assert_snapshots_equal(&in_memory_snapshot, &worktree_snapshot);
}

#[test]
fn in_memory_base_falls_back_when_base_file_is_minified_generated_js() {
    let (_tmp, root) = init_sample_repo();
    let long_line = format!("export const bundle = '{}';\n", "a".repeat(1_050_000));
    std::fs::write(root.join("src/bundle.js"), long_line).expect("minified base should write");
    run_git(&root, &["add", "."]);
    run_git(&root, &["commit", "-q", "-m", "minified base js"]);

    std::fs::write(root.join("src/bundle.js"), "export const bundle = 'ok';\n")
        .expect("short head js should write");
    run_git(&root, &["add", "."]);
    run_git(&root, &["commit", "-q", "-m", "replace minified js"]);

    let changed_files: FxHashSet<PathBuf> = std::iter::once(root.join("src/bundle.js")).collect();
    let config_path = None;
    let cache_dir = root.join(".fallow-cache");
    let opts = test_audit_options(&root, &config_path, &cache_dir);
    let head = runs::options_run(&opts).expect("resolved run should load");
    let backend = AuditArtifacts {
        opts: &opts,
        head: &head,
        host_root: &root,
        type_aware: AuditTypeAwareOptions::default(),
        base_ref: "HEAD~1",
        base_run: OnceLock::new(),
    };
    let input = AuditRunInput {
        root: &root,
        gate: AuditGate::NewOnly,
        worsened: AuditWorsened::Warn,
        fail_on_findings: false,
        gate_test_files: false,
        base_ref: "HEAD~1",
        cache_dir: Some(&cache_dir),
        changed_files,
        unscoped_changed_files: None,
        inherited_base_refs: &[],
        base_reuse: BaseReuseOptions::default(),
    };
    let outcome = run_head_with_in_memory_base(&backend, &input).expect("should not error");
    assert!(matches!(
        outcome,
        Some(InMemoryBaseOutcome::Fallback { .. })
    ));
}

#[test]
fn in_memory_base_falls_back_on_storybook_config_edit() {
    let (_tmp, root) = init_sample_repo();
    std::fs::create_dir_all(root.join(".storybook")).expect(".storybook dir should be created");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"sample","main":"src/index.ts","devDependencies":{"@storybook/react":"8.0.0"}}"#,
    )
    .expect("package.json should write");
    std::fs::write(
        root.join(".storybook/main.ts"),
        "export default { stories: ['../src/**/*.stories.ts'] };\n",
    )
    .expect("storybook main should write");
    std::fs::write(
        root.join("src/button.stories.ts"),
        "export default { title: 'Button' };\n",
    )
    .expect("story should write");
    run_git(&root, &["add", "."]);
    run_git(&root, &["commit", "-q", "-m", "add storybook config"]);

    std::fs::write(
        root.join(".storybook/main.ts"),
        "export default { stories: [] };\n",
    )
    .expect("storybook edit should write");
    run_git(&root, &["add", "."]);
    run_git(
        &root,
        &["commit", "-q", "-m", "remove storybook stories glob"],
    );

    let changed_files: FxHashSet<PathBuf> =
        std::iter::once(root.join(".storybook/main.ts")).collect();
    let config_path = None;
    let cache_dir = root.join(".fallow-cache");
    let opts = test_audit_options(&root, &config_path, &cache_dir);
    let head = runs::options_run(&opts).expect("resolved run should load");
    let backend = AuditArtifacts {
        opts: &opts,
        head: &head,
        host_root: &root,
        type_aware: AuditTypeAwareOptions::default(),
        base_ref: "HEAD~1",
        base_run: OnceLock::new(),
    };
    let input = AuditRunInput {
        root: &root,
        gate: AuditGate::NewOnly,
        worsened: AuditWorsened::Warn,
        fail_on_findings: false,
        gate_test_files: false,
        base_ref: "HEAD~1",
        cache_dir: Some(&cache_dir),
        changed_files,
        unscoped_changed_files: None,
        inherited_base_refs: &[],
        base_reuse: BaseReuseOptions::default(),
    };
    let outcome = run_head_with_in_memory_base(&backend, &input).expect("should not error");
    assert!(matches!(
        outcome,
        Some(InMemoryBaseOutcome::Fallback { .. })
    ));
}

#[cfg(unix)]
#[test]
fn in_memory_base_falls_back_on_symlink_alias_and_base_symlink_mode() {
    use std::os::unix::fs::symlink;

    // Unchanged symlink alias alongside an edit to its target must fall back.
    let (_tmp, root) = init_sample_repo();
    symlink(root.join("src/helper.ts"), root.join("src/alias.ts"))
        .expect("symlink alias should create");
    run_git(&root, &["add", "."]);
    run_git(&root, &["commit", "-q", "-m", "add symlink alias"]);

    std::fs::write(
        root.join("src/helper.ts"),
        "export function usedFn(x: number): number { return x + 9; }\n\
         export function sharedFn(x: number): number { return x * 2; }\n",
    )
    .expect("helper edit should write");
    run_git(&root, &["add", "."]);
    run_git(&root, &["commit", "-q", "-m", "edit symlink target"]);

    let changed_files: FxHashSet<PathBuf> = std::iter::once(root.join("src/helper.ts")).collect();
    let config_path = None;
    let cache_dir = root.join(".fallow-cache");
    let opts = test_audit_options(&root, &config_path, &cache_dir);
    let head = runs::options_run(&opts).expect("resolved run should load");
    let backend = AuditArtifacts {
        opts: &opts,
        head: &head,
        host_root: &root,
        type_aware: AuditTypeAwareOptions::default(),
        base_ref: "HEAD~1",
        base_run: OnceLock::new(),
    };
    let input = AuditRunInput {
        root: &root,
        gate: AuditGate::NewOnly,
        worsened: AuditWorsened::Warn,
        fail_on_findings: false,
        gate_test_files: false,
        base_ref: "HEAD~1",
        cache_dir: Some(&cache_dir),
        changed_files,
        unscoped_changed_files: None,
        inherited_base_refs: &[],
        base_reuse: BaseReuseOptions::default(),
    };
    let outcome = run_head_with_in_memory_base(&backend, &input).expect("should not error");
    assert!(matches!(
        outcome,
        Some(InMemoryBaseOutcome::Fallback { .. })
    ));

    // Replacing a base symlink (mode 120000) with a regular file declines pre-HEAD.
    std::fs::remove_file(root.join("src/alias.ts")).expect("symlink should remove");
    std::fs::write(root.join("src/alias.ts"), "export const regular = 1;\n")
        .expect("regular file should write");
    run_git(&root, &["add", "."]);
    run_git(&root, &["commit", "-q", "-m", "replace symlink with file"]);

    let changed_files: FxHashSet<PathBuf> = std::iter::once(root.join("src/alias.ts")).collect();
    let input = AuditRunInput {
        root: &root,
        gate: AuditGate::NewOnly,
        worsened: AuditWorsened::Warn,
        fail_on_findings: false,
        gate_test_files: false,
        base_ref: "HEAD~1",
        cache_dir: Some(&cache_dir),
        changed_files,
        unscoped_changed_files: None,
        inherited_base_refs: &[],
        base_reuse: BaseReuseOptions::default(),
    };
    assert!(
        run_head_with_in_memory_base(&backend, &input)
            .expect("should not error")
            .is_none()
    );
}

#[test]
fn in_memory_base_falls_back_on_deleted_or_added_imported_doc() {
    let (_tmp, root) = init_sample_repo();
    std::fs::write(root.join("src/guide.md"), "# Guide\n").expect("guide.md should write");
    std::fs::write(
        root.join("src/index.ts"),
        "import guide from './guide.md';\nexport const view = String(guide);\n",
    )
    .expect("index.ts should write");
    run_git(&root, &["add", "."]);
    run_git(&root, &["commit", "-q", "-m", "import guide.md"]);

    // Deleting an imported doc declines pre-HEAD.
    std::fs::remove_file(root.join("src/guide.md")).expect("guide.md should remove");
    std::fs::write(
        root.join("src/index.ts"),
        "import guide from './guide.md';\nexport const view = String(guide) + '!';\n",
    )
    .expect("index.ts edit should write");
    run_git(&root, &["add", "-A"]);
    run_git(&root, &["commit", "-q", "-m", "delete imported guide.md"]);

    let changed_files: FxHashSet<PathBuf> = [root.join("src/guide.md"), root.join("src/index.ts")]
        .into_iter()
        .collect();
    let config_path = None;
    let cache_dir = root.join(".fallow-cache");
    let opts = test_audit_options(&root, &config_path, &cache_dir);
    let head = runs::options_run(&opts).expect("resolved run should load");
    let backend = AuditArtifacts {
        opts: &opts,
        head: &head,
        host_root: &root,
        type_aware: AuditTypeAwareOptions::default(),
        base_ref: "HEAD~1",
        base_run: OnceLock::new(),
    };
    let input = AuditRunInput {
        root: &root,
        gate: AuditGate::NewOnly,
        worsened: AuditWorsened::Warn,
        fail_on_findings: false,
        gate_test_files: false,
        base_ref: "HEAD~1",
        cache_dir: Some(&cache_dir),
        changed_files,
        unscoped_changed_files: None,
        inherited_base_refs: &[],
        base_reuse: BaseReuseOptions::default(),
    };
    assert!(
        run_head_with_in_memory_base(&backend, &input)
            .expect("should not error")
            .is_none()
    );

    // Re-adding an imported doc falls back after checking module imports.
    std::fs::write(root.join("src/guide.md"), "# Guide v2\n").expect("guide.md should re-add");
    std::fs::write(
        root.join("src/index.ts"),
        "import guide from './guide.md';\nexport const view = String(guide) + '?';\n",
    )
    .expect("index.ts edit should write");
    run_git(&root, &["add", "."]);
    run_git(&root, &["commit", "-q", "-m", "re-add imported guide.md"]);

    let changed_files: FxHashSet<PathBuf> = [root.join("src/guide.md"), root.join("src/index.ts")]
        .into_iter()
        .collect();
    let input = AuditRunInput {
        root: &root,
        gate: AuditGate::NewOnly,
        worsened: AuditWorsened::Warn,
        fail_on_findings: false,
        gate_test_files: false,
        base_ref: "HEAD~1",
        cache_dir: Some(&cache_dir),
        changed_files,
        unscoped_changed_files: None,
        inherited_base_refs: &[],
        base_reuse: BaseReuseOptions::default(),
    };
    let outcome = run_head_with_in_memory_base(&backend, &input).expect("should not error");
    assert!(matches!(
        outcome,
        Some(InMemoryBaseOutcome::Fallback { .. })
    ));
}

#[test]
fn in_memory_base_replay_full_excludes_added_markdown_and_respects_filters() {
    let (_tmp, root) = init_sample_repo();
    std::fs::create_dir_all(root.join("ignored")).expect("ignored dir should create");
    std::fs::create_dir_all(root.join("docs")).expect("docs dir should create");
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"ignorePatterns":["ignored/**"]}"#,
    )
    .expect("config should write");
    std::fs::write(
        root.join("src/styles.css"),
        ".used-cls { color: red; }\n.legacy-cls { color: blue; }\n.ignored-md-cls { color: green; }\n.markdown-ext-cls { color: purple; }\n",
    )
    .expect("styles.css should write");
    std::fs::write(root.join("ignored/doc.md"), "Mentions `ignored-md-cls`.\n")
        .expect("ignored doc should write");
    std::fs::write(
        root.join("notes.markdown"),
        "Mentions `markdown-ext-cls`.\n",
    )
    .expect("notes.markdown should write");
    run_git(&root, &["add", "."]);
    run_git(&root, &["commit", "-q", "-m", "setup css replay full"]);

    std::fs::write(root.join("docs/usage.md"), "Mentions `legacy-cls`.\n")
        .expect("added docs/usage.md should write");
    std::fs::write(root.join("ignored/doc.md"), "Updated ignored doc.\n")
        .expect("ignored doc edit should write");
    std::fs::write(root.join("notes.markdown"), "Updated notes.\n")
        .expect("notes.markdown edit should write");
    std::fs::write(
        root.join("src/index.ts"),
        "import { usedFn } from './helper';\nexport const view = '<div class=\"used-cls\">' + usedFn(2) + '</div>';\n",
    )
    .expect("index.ts edit should write");
    run_git(&root, &["add", "."]);
    run_git(&root, &["commit", "-q", "-m", "add doc and edit sources"]);

    let changed_files: FxHashSet<PathBuf> = [
        root.join("docs/usage.md"),
        root.join("ignored/doc.md"),
        root.join("notes.markdown"),
        root.join("src/index.ts"),
    ]
    .into_iter()
    .collect();
    let config_path = None;
    let cache_dir = root.join(".fallow-cache");
    let mut opts = test_audit_options(&root, &config_path, &cache_dir);
    opts.flags = opts.flags.without(AuditFlags::NO_CACHE);
    // `css_deep = false` exercises the ReplayFull branch.
    opts.flags = opts.flags.without(AuditFlags::CSS_DEEP);
    let (outcome, worktree_snapshot) =
        run_in_memory_check(&opts, &root, &cache_dir, "HEAD~1", &changed_files, false);
    let Some(InMemoryBaseOutcome::Computed {
        snapshot: in_memory_snapshot,
        ..
    }) = outcome
    else {
        panic!("expected Computed outcome");
    };
    assert_snapshots_equal(&in_memory_snapshot, &worktree_snapshot);
}

#[test]
fn in_memory_base_replay_fast_keeps_unchanged_content_changed_tsx() {
    let (_tmp, root) = init_sample_repo();
    std::fs::write(
        root.join("src/styles.css"),
        ".used-cls { color: red; }\n.card-cls { color: blue; }\n",
    )
    .expect("styles.css should write");
    std::fs::write(
        root.join("src/Card.tsx"),
        "export const Card = () => '<div class=\"card-cls\">ok</div>';\n",
    )
    .expect("Card.tsx should write");
    std::fs::write(
        root.join("src/index.ts"),
        "import { usedFn } from './helper';\nimport { Card } from './Card';\nexport const view = '<div class=\"used-cls\">' + usedFn(1) + Card() + '</div>';\n",
    )
    .expect("index.ts should write");
    run_git(&root, &["add", "."]);
    run_git(&root, &["commit", "-q", "-m", "add Card.tsx"]);

    std::fs::write(
        root.join("src/index.ts"),
        "import { usedFn } from './helper';\nimport { Card } from './Card';\nexport const view = '<div class=\"used-cls\">' + usedFn(2) + Card() + '</div>';\n",
    )
    .expect("index.ts edit should write");
    run_git(&root, &["add", "."]);
    run_git(&root, &["commit", "-q", "-m", "modify index.ts"]);

    // Include Card.tsx in changed_files with unchanged content (same as a chmod-only
    // or reverted working-tree edit) so Capture excludes it from unchanged state.
    let changed_files: FxHashSet<PathBuf> = [root.join("src/index.ts"), root.join("src/Card.tsx")]
        .into_iter()
        .collect();
    let config_path = None;
    let cache_dir = root.join(".fallow-cache");
    let mut opts = test_audit_options(&root, &config_path, &cache_dir);
    opts.flags = opts.flags.without(AuditFlags::NO_CACHE);
    let (outcome, worktree_snapshot) =
        run_in_memory_check(&opts, &root, &cache_dir, "HEAD~1", &changed_files, false);
    let Some(InMemoryBaseOutcome::Computed {
        snapshot: in_memory_snapshot,
        ..
    }) = outcome
    else {
        panic!("expected Computed outcome");
    };
    assert_snapshots_equal(&in_memory_snapshot, &worktree_snapshot);
}

#[test]
fn in_memory_base_declines_diverged_base_and_disallowed_modes_before_head() {
    let (_tmp, root) = init_sample_repo();
    run_git(&root, &["checkout", "-q", "-b", "feature"]);
    std::fs::write(
        root.join("src/index.ts"),
        "import { usedFn } from './helper';\nexport const view = String(usedFn(2));\n",
    )
    .expect("feature edit should write");
    run_git(&root, &["add", "."]);
    run_git(&root, &["commit", "-q", "-m", "feature edit"]);

    // Advance `main` with a commit not in `feature` so `main` is no longer an
    // ancestor of HEAD.
    run_git(&root, &["checkout", "-q", "main"]);
    std::fs::write(
        root.join("src/helper.ts"),
        "export function usedFn(x: number): number { return x + 10; }\n\
         export function sharedFn(x: number): number { return x * 2; }\n\
         export function mainOnlyUnused(): number { return 99; }\n",
    )
    .expect("main edit should write");
    run_git(&root, &["add", "."]);
    run_git(&root, &["commit", "-q", "-m", "main diverged"]);
    run_git(&root, &["checkout", "-q", "feature"]);

    let changed_files: FxHashSet<PathBuf> = std::iter::once(root.join("src/index.ts")).collect();
    let config_path = None;
    let cache_dir = root.join(".fallow-cache");
    let opts = test_audit_options(&root, &config_path, &cache_dir);
    let head = runs::options_run(&opts).expect("resolved run should load");
    let backend = AuditArtifacts {
        opts: &opts,
        head: &head,
        host_root: &root,
        type_aware: AuditTypeAwareOptions::default(),
        base_ref: "main",
        base_run: OnceLock::new(),
    };
    let input = AuditRunInput {
        root: &root,
        gate: AuditGate::NewOnly,
        worsened: AuditWorsened::Warn,
        fail_on_findings: false,
        gate_test_files: false,
        base_ref: "main",
        cache_dir: Some(&cache_dir),
        changed_files,
        unscoped_changed_files: None,
        inherited_base_refs: &[],
        base_reuse: BaseReuseOptions::default(),
    };
    assert!(
        run_head_with_in_memory_base(&backend, &input)
            .expect("diverged base check should not error")
            .is_none(),
        "diverged base_ref must decline before HEAD so base worktree runs in parallel"
    );

    // Health off without brief also declines before HEAD.
    let mut no_health_opts = test_audit_options(&root, &config_path, &cache_dir);
    no_health_opts.analyses.flags = no_health_opts
        .analyses
        .flags
        .without(crate::audit::AuditAnalysisSelectionFlags::HEALTH);
    let no_health_backend = AuditArtifacts {
        opts: &no_health_opts,
        head: &head,
        host_root: &root,
        type_aware: AuditTypeAwareOptions::default(),
        base_ref: "HEAD~1",
        base_run: OnceLock::new(),
    };
    let no_health_input = AuditRunInput {
        base_ref: "HEAD~1",
        ..input
    };
    assert!(
        run_head_with_in_memory_base(&no_health_backend, &no_health_input)
            .expect("should not error")
            .is_none()
    );
}

#[test]
fn in_memory_base_declines_scoped_non_source_and_ignore_exports_used_in_file() {
    let (_tmp, root) = init_sample_repo();
    let config_path = None;
    let cache_dir = root.join(".fallow-cache");
    let mut opts = test_audit_options(&root, &config_path, &cache_dir);
    let head = runs::options_run(&opts).expect("resolved run should load");

    let backend = AuditArtifacts {
        opts: &opts,
        head: &head,
        host_root: &root,
        type_aware: AuditTypeAwareOptions::default(),
        base_ref: "HEAD",
        base_run: OnceLock::new(),
    };
    let pkg_changed: FxHashSet<PathBuf> = std::iter::once(root.join("package.json")).collect();
    let input = AuditRunInput {
        root: &root,
        gate: AuditGate::NewOnly,
        worsened: AuditWorsened::Warn,
        fail_on_findings: false,
        gate_test_files: false,
        base_ref: "HEAD",
        cache_dir: Some(&cache_dir),
        changed_files: pkg_changed,
        unscoped_changed_files: None,
        inherited_base_refs: &[],
        base_reuse: BaseReuseOptions::default(),
    };
    assert!(
        run_head_with_in_memory_base(&backend, &input)
            .expect("should not error")
            .is_none()
    );

    opts.scope = Some(root.join("src/index.ts"));
    let scoped_backend = AuditArtifacts {
        opts: &opts,
        head: &head,
        host_root: &root,
        type_aware: AuditTypeAwareOptions::default(),
        base_ref: "HEAD",
        base_run: OnceLock::new(),
    };
    let src_changed: FxHashSet<PathBuf> = std::iter::once(root.join("src/index.ts")).collect();
    let scoped_input = AuditRunInput {
        root: &root,
        gate: AuditGate::NewOnly,
        worsened: AuditWorsened::Warn,
        fail_on_findings: false,
        gate_test_files: false,
        base_ref: "HEAD",
        cache_dir: Some(&cache_dir),
        changed_files: src_changed,
        unscoped_changed_files: None,
        inherited_base_refs: &[],
        base_reuse: BaseReuseOptions::default(),
    };
    assert!(
        run_head_with_in_memory_base(&scoped_backend, &scoped_input)
            .expect("should not error")
            .is_none()
    );

    // Non-default `ignoreExportsUsedInFile` declines before HEAD.
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"ignoreExportsUsedInFile":true}"#,
    )
    .expect("config should write");
    opts.scope = None;
    let ignore_head = runs::options_run(&opts).expect("resolved run should load");
    let ignore_backend = AuditArtifacts {
        opts: &opts,
        head: &ignore_head,
        host_root: &root,
        type_aware: AuditTypeAwareOptions::default(),
        base_ref: "HEAD",
        base_run: OnceLock::new(),
    };
    assert!(
        run_head_with_in_memory_base(&ignore_backend, &scoped_input)
            .expect("should not error")
            .is_none()
    );
    let _ = BaseRunInputs::resolve(&opts);
}

#[test]
fn no_cache_audit_without_head_styling_findings_matches_worktree_audit() {
    let (_tmp, root) = init_sample_repo();

    // Edit only a TS file so HEAD has zero styling findings even with default
    // `--css-deep`, while the base stylesheet has an unreferenced class.
    std::fs::write(
        root.join("src/helper.ts"),
        "export function usedFn(x: number): number { return x + 2; }\n\
         export function sharedFn(x: number): number { return x * 2; }\n\
         export function oldUnused(): number { return 42; }\n\
         export const extraUnused = 1;\n",
    )
    .expect("helper.ts should write");

    let cache_dir = root.join(".fallow");
    let config_path = None;
    let mut opts = test_audit_options(&root, &config_path, &cache_dir);
    opts.flags = opts.flags.with(AuditFlags::CSS_DEEP);
    opts.flags = opts.flags.with(AuditFlags::NO_CACHE);

    let head = runs::options_run(&opts).expect("resolved run should load");
    let backend = AuditArtifacts {
        opts: &opts,
        head: &head,
        host_root: &root,
        type_aware: AuditTypeAwareOptions::default(),
        base_ref: "HEAD",
        base_run: OnceLock::new(),
    };
    let changed_files: FxHashSet<PathBuf> = std::iter::once(root.join("src/helper.ts")).collect();
    let input = AuditRunInput {
        root: &root,
        gate: AuditGate::NewOnly,
        worsened: AuditWorsened::Warn,
        fail_on_findings: false,
        gate_test_files: false,
        base_ref: "HEAD",
        cache_dir: None,
        changed_files: changed_files.clone(),
        unscoped_changed_files: None,
        inherited_base_refs: &[],
        base_reuse: BaseReuseOptions::default(),
    };
    let outcome = run_head_with_in_memory_base(&backend, &input)
        .expect("in-memory base should succeed")
        .expect("in-memory base should run");
    let InMemoryBaseOutcome::Computed {
        analyses, snapshot, ..
    } = outcome
    else {
        panic!("expected Computed in-memory outcome");
    };
    assert!(
        analyses
            .health
            .as_ref()
            .expect("head health present")
            .report
            .styling_findings
            .is_empty(),
        "HEAD should have no styling findings when only a TS file changed"
    );
    assert!(
        snapshot.styling.is_empty(),
        "no-cache base pass should skip CSS when HEAD has no styling findings"
    );
    let worktree = run_worktree_snapshot(&backend, &root, "HEAD", &changed_files);
    assert_eq!(snapshot.dead_code, worktree.dead_code);
    assert_eq!(snapshot.health, worktree.health);
    assert_eq!(snapshot.duplication, worktree.duplication);
}

fn assert_no_cache_in_memory_matches_worktree_attribution(
    root: &Path,
    changed_files: &FxHashSet<PathBuf>,
    compare_line_counts: bool,
) -> (
    crate::audit::HeadAnalyses,
    AuditKeySnapshot,
    AuditKeySnapshot,
) {
    let cache_dir = root.join(".fallow");
    let config_path = None;
    let mut opts = test_audit_options(root, &config_path, &cache_dir);
    opts.flags = opts.flags.with(AuditFlags::CSS_DEEP);
    opts.flags = opts.flags.with(AuditFlags::NO_CACHE);

    let head = runs::options_run(&opts).expect("resolved run should load");
    let backend = AuditArtifacts {
        opts: &opts,
        head: &head,
        host_root: root,
        type_aware: AuditTypeAwareOptions::default(),
        base_ref: "HEAD",
        base_run: OnceLock::new(),
    };
    let input = AuditRunInput {
        root,
        gate: AuditGate::NewOnly,
        worsened: AuditWorsened::Warn,
        fail_on_findings: false,
        gate_test_files: false,
        base_ref: "HEAD",
        cache_dir: None,
        changed_files: changed_files.clone(),
        unscoped_changed_files: None,
        inherited_base_refs: &[],
        base_reuse: line_count_reuse(compare_line_counts),
    };
    let InMemoryBaseOutcome::Computed {
        mut analyses,
        snapshot: in_memory_snapshot,
        ..
    } = run_head_with_in_memory_base(&backend, &input)
        .expect("in-memory base should succeed")
        .expect("in-memory base should run")
    else {
        panic!("expected Computed in-memory outcome");
    };
    let worktree_snapshot = run_worktree_snapshot(&backend, root, "HEAD", changed_files);
    let mut worktree_analyses = super::run_audit_head_analyses_with_delta(
        &opts,
        super::HeadPass::new(&opts, &head, changed_files),
        AuditTypeAwareOptions::default(),
        Some("HEAD"),
        None,
    )
    .expect("second head run should succeed");
    let attr_in_memory = fallow_engine::audit::audit_run::attribute(
        &mut analyses,
        fallow_engine::audit::audit_run::AuditAttributionInput {
            root,
            gate: AuditGate::NewOnly,
            worsened: AuditWorsened::Warn,
            fail_on_findings: false,
            gate_test_files: false,
            base_ref: "HEAD",
            base: fallow_engine::audit::audit_run::AuditBase {
                snapshot: Some(in_memory_snapshot.clone()),
                skipped: false,
                inherited: Vec::new(),
            },
            renames: &[],
            changed_files,
            unscoped_changed_files: None,
            shared_diff: super::shared_diff(),
            finding_diff: None,
        },
    );
    let attr_worktree = fallow_engine::audit::audit_run::attribute(
        &mut worktree_analyses,
        fallow_engine::audit::audit_run::AuditAttributionInput {
            root,
            gate: AuditGate::NewOnly,
            worsened: AuditWorsened::Warn,
            fail_on_findings: false,
            gate_test_files: false,
            base_ref: "HEAD",
            base: fallow_engine::audit::audit_run::AuditBase {
                snapshot: Some(worktree_snapshot.clone()),
                skipped: false,
                inherited: Vec::new(),
            },
            renames: &[],
            changed_files,
            unscoped_changed_files: None,
            shared_diff: super::shared_diff(),
            finding_diff: None,
        },
    );
    assert_eq!(attr_in_memory.verdict, attr_worktree.verdict);
    assert_eq!(
        serde_json::to_value(&attr_in_memory.summary).expect("serialize summary"),
        serde_json::to_value(&attr_worktree.summary).expect("serialize summary"),
    );
    assert_eq!(
        serde_json::to_value(&attr_in_memory.attribution).expect("serialize attribution"),
        serde_json::to_value(&attr_worktree.attribution).expect("serialize attribution"),
    );
    (analyses, in_memory_snapshot, worktree_snapshot)
}

#[test]
fn no_cache_pruned_in_memory_base_matches_worktree_attribution() {
    let (_tmp, root) = init_sample_repo();
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"health":{"maxCyclomatic":3,"maxCognitive":3,"maxFileLines":4}}"#,
    )
    .expect("config should write");
    std::fs::write(
        root.join("src/unchanged.ts"),
        "export class UnchangedBox {\n\
           usedMethod() { return 1; }\n\
           unusedMember() { return 2; }\n\
         }\n\
         export function makeBox() { return new UnchangedBox().usedMethod(); }\n",
    )
    .expect("unchanged.ts should write");
    std::fs::write(
        root.join("src/helper.ts"),
        "export function usedFn(x: number): number {\n\
           if (x > 10) { return 1; }\n\
           if (x > 5) { return 2; }\n\
           if (x > 2) { return 3; }\n\
           return 0;\n\
         }\n\
         export function clearedFn(x: number): number {\n\
           if (x > 10) { return 1; }\n\
           if (x > 5) { return 2; }\n\
           if (x > 2) { return 3; }\n\
           return 0;\n\
         }\n\
         export function oldUnused(): number { return 42; }\n",
    )
    .expect("helper.ts should write");
    std::fs::write(
        root.join("src/index.ts"),
        "import { usedFn, clearedFn } from './helper';\n\
         import { makeBox } from './unchanged';\n\
         export const view = '<div class=\"used-cls\">' + usedFn(1) + clearedFn(1) + makeBox() + '</div>';\n",
    )
    .expect("index.ts should write");
    run_git(&root, &["add", "."]);
    run_git(
        &root,
        &[
            "commit",
            "-q",
            "-m",
            "base with complexity and unchanged class",
        ],
    );

    // Simplify `clearedFn`, keep `usedFn` complex, and add one new unused export.
    std::fs::write(
        root.join("src/helper.ts"),
        "export function usedFn(x: number): number {\n\
           if (x > 10) { return 1; }\n\
           if (x > 5) { return 2; }\n\
           if (x > 2) { return 3; }\n\
           return 0;\n\
         }\n\
         export function clearedFn(x: number): number { return x; }\n\
         export function oldUnused(): number { return 42; }\n\
         export const introducedUnused = 7;\n",
    )
    .expect("helper.ts edit should write");

    let changed_files: FxHashSet<PathBuf> = std::iter::once(root.join("src/helper.ts")).collect();
    let (analyses, in_memory_snapshot, worktree_snapshot) =
        assert_no_cache_in_memory_matches_worktree_attribution(&root, &changed_files, true);

    assert!(in_memory_snapshot.styling.is_empty());
    assert!(
        in_memory_snapshot
            .health
            .keys()
            .all(|k| k.contains("src/helper.ts")),
        "uncached base health should scope to focus files"
    );
    assert!(
        worktree_snapshot
            .health
            .keys()
            .any(|k| k.contains("src/unchanged.ts")),
        "fixture should have an unchanged file over maxFileLines"
    );

    let head_split = analyses
        .health
        .as_ref()
        .expect("head health present")
        .split_facts_by_file
        .clone();
    let cleared_in_memory = cleared_complexity(Some(&in_memory_snapshot), &head_split, &root);
    let cleared_worktree = cleared_complexity(Some(&worktree_snapshot), &head_split, &root);
    assert_eq!(cleared_in_memory, cleared_worktree);
    assert!(
        cleared_in_memory
            .as_ref()
            .is_some_and(|report| report.functions.iter().any(|f| f.name == "clearedFn")),
        "clearedFn should appear in cleared complexity"
    );
}

#[test]
fn no_cache_in_memory_base_preserves_namespace_escape_hiding_only_types() {
    let (_tmp, root) = init_sample_repo();
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"rules":{"namespace-escape":"error"}}"#,
    )
    .expect("config should write");
    std::fs::write(
        root.join("src/types.ts"),
        "export interface HiddenType { id: string }\nexport const liveValue = 1;\n",
    )
    .expect("types.ts should write");
    std::fs::write(
        root.join("src/index.ts"),
        "import * as TypesNs from './types';\n\
         import { usedFn } from './helper';\n\
         export const view = Object.keys(TypesNs).length + usedFn(1);\n",
    )
    .expect("index.ts should write");
    run_git(&root, &["add", "."]);
    run_git(&root, &["commit", "-q", "-m", "base namespace escape"]);

    // Edit `index.ts` while keeping the same namespace escape that hides only
    // `HiddenType` (`liveValue` is used via whole-object escape, zero unused
    // types on HEAD).
    std::fs::write(
        root.join("src/index.ts"),
        "import * as TypesNs from './types';\n\
         import { usedFn } from './helper';\n\
         export const view = Object.keys(TypesNs).length + usedFn(2);\n",
    )
    .expect("index.ts edit should write");

    let changed_files: FxHashSet<PathBuf> = std::iter::once(root.join("src/index.ts")).collect();
    let (analyses, _, _) =
        assert_no_cache_in_memory_matches_worktree_attribution(&root, &changed_files, false);
    let head_check = analyses.check.as_ref().expect("head check present");
    assert!(
        !head_check.results.namespace_escapes.is_empty(),
        "fixture must report the namespace escape on HEAD"
    );
    assert!(
        head_check.results.unused_types.is_empty(),
        "fixture must have no unused_types findings on HEAD"
    );
}

fn write_files(root: &Path, files: &[(&str, &str)]) {
    for (relative, contents) in files {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().expect("file should have a parent"))
            .expect("parent dir should be created");
        std::fs::write(path, contents).expect("file should write");
    }
}

fn commit_files(root: &Path, files: &[(&str, &str)]) {
    write_files(root, files);
    run_git(root, &["add", "."]);
    run_git(root, &["commit", "-q", "-m", "add files"]);
}

/// Edit one committed file and compare the in-memory snapshot with the
/// worktree snapshot. `head_only` is a key that only the head run reports, so
/// a base pass that reads the head text of the edited file fails.
fn assert_edit_reads_base_text(root: &Path, edited: &str, head_text: &str, head_only: &str) {
    write_files(root, &[(edited, head_text)]);
    let changed_files: FxHashSet<PathBuf> = std::iter::once(root.join(edited)).collect();
    let (analyses, in_memory, worktree) =
        assert_no_cache_in_memory_matches_worktree_attribution(root, &changed_files, false);
    let head = AuditKeySnapshot::from_base_view(&analyses.view(), None);
    let has_key = |snapshot: &AuditKeySnapshot| {
        snapshot
            .unscoped_dead_code
            .iter()
            .chain(snapshot.dead_code.iter())
            .any(|key| key.contains(head_only))
    };
    assert!(has_key(&head), "the head run must report {head_only}");
    assert!(!has_key(&worktree), "the base must not report {head_only}");
    assert_eq!(in_memory.dead_code, worktree.dead_code);
    assert_eq!(in_memory.unscoped_dead_code, worktree.unscoped_dead_code);
}

#[test]
fn in_memory_base_reads_the_base_text_of_a_declaration_file() {
    let (_tmp, root) = init_sample_repo();
    commit_files(
        &root,
        &[
            (
                "package.json",
                r#"{"name":"sample","main":"src/index.ts","dependencies":{"lib":"1"}}"#,
            ),
            (
                ".fallowrc.json",
                r#"{"rules":{"unused-class-member":"error"}}"#,
            ),
            (
                "src/index.ts",
                "import { Box } from './box';\nconst box = new Box();\nconsole.log(box.used());\n",
            ),
            (
                "src/box.ts",
                "import type { Contract } from 'lib';\n\
                 export class Box implements Contract { used() { return 2; } legacy() { return 1; } }\n",
            ),
            (
                "src/lib.d.ts",
                "declare module 'lib' { export interface Contract { used(): number; legacy(): number } }\n",
            ),
        ],
    );
    assert_edit_reads_base_text(
        &root,
        "src/lib.d.ts",
        "declare module 'lib' { export interface Contract { used(): number } }\n",
        "legacy",
    );
}

#[test]
fn in_memory_base_reads_the_base_text_of_a_build_script() {
    let (_tmp, root) = init_sample_repo();
    let build = |option: &str| {
        format!(
            "import * as esbuild from 'esbuild';\n\
             await esbuild.build({{ entryPoints: ['src/index.ts'], bundle: true, {option}outdir: 'dist' }});\n"
        )
    };
    commit_files(
        &root,
        &[
            (
                "package.json",
                r#"{"name":"sample","private":true,"workspaces":["packages/*"]}"#,
            ),
            (
                "packages/consumer/package.json",
                r#"{"name":"consumer","version":"1.0.0","main":"src/index.ts","scripts":{"build":"node build.mjs"},"dependencies":{"lodash-es":"4.17.21","shared":"1.0.0"},"devDependencies":{"esbuild":"0.25.0"}}"#,
            ),
            ("packages/consumer/build.mjs", &build("")),
            (
                "packages/consumer/src/index.ts",
                "import { value } from 'shared';\nconsole.log(value);\n",
            ),
            (
                "packages/shared/package.json",
                r#"{"name":"shared","version":"1.0.0","private":true,"main":"src/index.ts","dependencies":{"lodash-es":"4.17.21"}}"#,
            ),
            (
                "packages/shared/src/index.ts",
                "import { chunk } from 'lodash-es';\nexport const value = chunk([1]);\n",
            ),
        ],
    );
    assert_edit_reads_base_text(
        &root,
        "packages/consumer/build.mjs",
        &build("packages: 'external', "),
        "lodash-es",
    );
}

/// The eligibility of an edit to `src/index.ts`, before the head run.
/// `audit.typeAware` comes from the config, as in the command dispatch.
fn pre_head_eligible(
    root: &Path,
    env: &[(&str, &str)],
    type_aware: AuditTypeAwareOptions<'_>,
) -> bool {
    let cache_dir = root.join(".fallow");
    let config_path = None;
    let opts = test_audit_options(root, &config_path, &cache_dir);
    let head = crate::audit::base_run::tests::head_run(root, env);
    let backend = AuditArtifacts {
        opts: &opts,
        head: &head,
        host_root: root,
        type_aware: AuditTypeAwareOptions {
            config_default: head.config().audit.type_aware,
            ..type_aware
        },
        base_ref: "HEAD",
        base_run: OnceLock::new(),
    };
    let input = AuditRunInput {
        root,
        gate: AuditGate::NewOnly,
        worsened: AuditWorsened::Warn,
        fail_on_findings: false,
        gate_test_files: false,
        base_ref: "HEAD",
        cache_dir: None,
        changed_files: std::iter::once(root.join("src/index.ts")).collect(),
        unscoped_changed_files: None,
        inherited_base_refs: &[],
        base_reuse: BaseReuseOptions::default(),
    };
    super::is_pre_head_eligible(&backend, &input)
}

#[test]
fn type_aware_precedence_decides_the_in_memory_base_before_head() {
    let flag = |enabled| AuditTypeAwareOptions {
        enabled: Some(enabled),
        ..AuditTypeAwareOptions::default()
    };
    let unset = AuditTypeAwareOptions::default;
    let env_on: &[(&str, &str)] = &[("FALLOW_TYPE_AWARE", "1")];
    let env_off: &[(&str, &str)] = &[("FALLOW_TYPE_AWARE", "0")];
    let audit_on = r#"{"audit":{"typeAware":true}}"#;
    let audit_off = r#"{"audit":{"typeAware":false},"typeAware":{"enabled":true}}"#;
    let section_on = r#"{"typeAware":{"enabled":true}}"#;
    for (name, config, env, type_aware, eligible) in [
        ("nothing set", "{}", &[][..], unset(), true),
        ("section", section_on, &[][..], unset(), false),
        ("audit over section, on", audit_on, &[][..], unset(), false),
        ("audit over section, off", audit_off, &[][..], unset(), true),
        ("variable over config, on", "{}", env_on, unset(), false),
        (
            "variable over config, off",
            audit_on,
            env_off,
            unset(),
            true,
        ),
        ("flag over variable, on", "{}", env_off, flag(true), false),
        (
            "flag over variable, off",
            section_on,
            env_on,
            flag(false),
            true,
        ),
    ] {
        let (_tmp, root) = init_sample_repo();
        write_files(&root, &[(".fallowrc.json", config)]);
        assert_eq!(
            pre_head_eligible(&root, env, type_aware),
            eligible,
            "case: {name}"
        );
    }
}

#[test]
fn contract_consumers_decline_the_in_memory_base_before_head() {
    let (_tmp, root) = init_sample_repo();
    let unset = AuditTypeAwareOptions::default;
    assert!(pre_head_eligible(&root, &[], unset()));
    write_files(
        &root,
        &[
            (
                "openapi.json",
                r#"{"openapi":"3.0.3","info":{"title":"t","version":"1"},"paths":{}}"#,
            ),
            (
                ".fallowrc.json",
                r#"{"contractConsumers":[{"spec":"openapi.json","handlers":["src/helper.ts"],"clients":["src/index.ts"]}]}"#,
            ),
        ],
    );
    assert!(!pre_head_eligible(&root, &[], unset()));
}

#[test]
fn a_markdown_edit_reuses_the_head_only_without_css_or_a_stylesheet() {
    let (_tmp, root) = init_sample_repo();
    let cache_dir = root.join(".fallow");
    let config_path = None;
    let reuses_head = |css: bool| {
        let mut opts = test_audit_options(&root, &config_path, &cache_dir);
        if !css {
            opts.flags = opts.flags.without(AuditFlags::CSS);
        }
        let head = runs::options_run(&opts).expect("resolved run should load");
        let backend = AuditArtifacts {
            opts: &opts,
            head: &head,
            host_root: &root,
            type_aware: AuditTypeAwareOptions::default(),
            base_ref: "HEAD",
            base_run: OnceLock::new(),
        };
        let changed: FxHashSet<PathBuf> = std::iter::once(root.join("README.md")).collect();
        let options = opts.engine_options();
        let base_reuse = backend
            .prepared(&options, (changed.clone(), None), "HEAD", &[])
            .base_reuse;
        let input = AuditRunInput {
            root: &root,
            gate: AuditGate::NewOnly,
            worsened: AuditWorsened::Warn,
            fail_on_findings: false,
            gate_test_files: false,
            base_ref: "HEAD",
            cache_dir: None,
            changed_files: changed,
            unscoped_changed_files: None,
            inherited_base_refs: &[],
            base_reuse,
        };
        let git = super::inspect_base_git_inputs(&backend, &input).expect("inspect base");
        matches!(git.inspected, super::InMemoryBaseFiles::ReuseHead)
    };
    assert!(reuses_head(true), "equal text keeps the head run");
    write_files(&root, &[("README.md", "gone\n")]);
    assert!(!reuses_head(true));
    assert!(reuses_head(false));
    std::fs::remove_file(root.join("src/styles.css")).expect("styles.css should be removed");
    assert!(reuses_head(true), "no stylesheet keeps the head run");
}

#[test]
fn no_cache_in_memory_base_keeps_findings_that_a_baseline_hides() {
    let (_tmp, root) = init_sample_repo();
    commit_files(
        &root,
        &[
            (
                "src/types.ts",
                "export type Hidden = string;\nexport const live = 1;\n",
            ),
            (
                "src/index.ts",
                "import { live } from './types';\nconsole.log(live);\n",
            ),
        ],
    );
    write_files(
        &root,
        &[(
            "src/types.ts",
            "export type Hidden = string;\nexport const live = 2;\n",
        )],
    );
    let changed_files: FxHashSet<PathBuf> = std::iter::once(root.join("src/types.ts")).collect();
    let cache_dir = root.join(".fallow");
    let config_path = None;
    let baseline_path = root.join("baseline.json");
    let mut opts = test_audit_options(&root, &config_path, &cache_dir);
    let head = runs::options_run(&opts).expect("resolved run should load");
    let plain = super::run_audit_head_analyses_with_delta(
        &opts,
        super::HeadPass::new(&opts, &head, &changed_files),
        AuditTypeAwareOptions::default(),
        Some("HEAD"),
        None,
    )
    .expect("head run should succeed");
    let results = &plain.check.as_ref().expect("head check present").results;
    assert!(!results.unused_types.is_empty());
    let baseline = fallow_engine::baseline::BaselineData::from_results_with_identity(
        results,
        &root,
        fallow_types::semantic::SemanticAnalysisIdentity::syntactic(),
    );
    std::fs::write(
        &baseline_path,
        serde_json::json!({"version": 4, "dead_code": baseline}).to_string(),
    )
    .expect("baseline should write");

    opts.dead_code_baseline = Some(&baseline_path);
    let (outcome, worktree) =
        run_in_memory_check(&opts, &root, &cache_dir, "HEAD", &changed_files, false);
    let Some(InMemoryBaseOutcome::Computed {
        analyses, snapshot, ..
    }) = outcome
    else {
        panic!("expected Computed outcome");
    };
    let head_check = analyses.check.as_ref().expect("head check present");
    assert!(
        head_check.results.unused_types.is_empty(),
        "the baseline must hide the unused type"
    );
    assert!(
        worktree.dead_code.iter().any(|key| key.contains("Hidden")),
        "the base must report the unused type"
    );
    assert_eq!(snapshot.dead_code, worktree.dead_code);
}
