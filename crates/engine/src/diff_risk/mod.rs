//! Diff-risk rules of `fallow audit`.
//!
//! The rules compare the base and head text of each changed file. They report
//! a fact about the change, so every finding is introduced. The pass reads the
//! base text through one `git cat-file --batch` process at the merge base of
//! the base ref and `HEAD`.
//!
//! - `weakened-test`: a new skip or focus marker, fewer test cases across the
//!   changed test files, fewer assertions in a test file, a less strict
//!   coverage threshold, a less strict rule severity in the Fallow config, or
//!   a new or broader ignore entry in the Fallow config.
//! - `added-suppression`: a new lint, type-check, coverage or Fallow
//!   suppression comment.
//! - `test-only-branch`: a new test-environment branch in a non-test source
//!   file.
//! - `diverged-clone-sibling`: one copy of a base clone group was edited out
//!   of the group, and no sibling changed. Needs the base snapshot.
//! - `added-dependency`: a new `package.json` dependency. Off by default.
//!   `audit.addedDependencyScope` selects the comparison (see
//!   `dependency_scope.rs`).
//! - `dropped-mapped-column`: a new SQL migration that removes a column that
//!   the Prisma or Drizzle schema of the merge base maps.
//!
//! The pass also finds the unique constraints that the change removes from the
//! schema (`removed_uniques`). They are weakening signals, not findings.

pub mod approvals;
pub mod clones;
mod config_chain;
pub use config_chain::{any_glob_touched, head_code_touched_by};
mod config_change;
mod dependency_scope;
mod dropped_columns;
mod npm_source;
mod policy_change;
pub mod policy_witness;
mod proof_config;
mod removed_tests;
mod removed_uniques;
pub mod rule_severity;
pub mod text;
mod thresholds;

use std::path::{Path, PathBuf};

use crate::changed_files::RenamedFile;
use crate::module_graph::relative_key_path;
use crate::programmatic::dependency_deltas::{
    DependencyChange, WorkspaceLookup, is_manifest_path, is_workspace_dependency,
    manifest_dependency_deltas_with_workspaces, manifest_dependency_sections,
};
use dependency_scope::{AddedPackage, BasePackages};
use fallow_config::{
    AddedDependencyScope, ApprovedDependencyRule, ResolvedConfig, RulesConfig, Severity,
};
use fallow_io::read_guard::{self, ReadRefusal};
use fallow_output::{
    DiffRiskAction, DiffRiskActionType, DiffRiskFinding, DiffRiskLocation, DiffRiskReport,
    DiffRiskRule, DiffRiskSeverity, DiffRiskSuppression, WeakenedTestKind,
};
use fallow_types::duplication::CloneGroup;
use fallow_types::suppress::{Rule, Suppression, SuppressionTarget};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::audit::audit_run::{BaseFileReader, BaseRead};
use clones::{BaseCloneGroup, CloneSpan, CloneTexts};
use config_chain::ConfigRead;
use config_change::ConfigSides;
pub use config_change::rel_path;
pub use proof_config::PROOF_PRODUCER_KIND;
use removed_tests::detect_removed_tests;

/// Extensions of files that hold JavaScript-style comments, where an added
/// suppression or a test-only branch is meaningful.
const SOURCE_EXTENSIONS: &[&str] = &[
    "js", "jsx", "ts", "tsx", "mjs", "cjs", "mts", "cts", "vue", "svelte", "astro",
];
/// Extensions where a suppression comment is meaningful. Adds styles and
/// markup to [`SOURCE_EXTENSIONS`].
const STYLE_EXTENSIONS: &[&str] = &["css", "scss", "sass", "less", "html"];

/// Where the rule severities come from.
#[derive(Clone, Copy)]
pub enum DiffRiskRules<'a> {
    /// The resolved config, with per-path `overrides`.
    Config(&'a ResolvedConfig),
    /// One rules table for every path.
    Rules(&'a RulesConfig),
}

impl<'a> DiffRiskRules<'a> {
    fn for_path(self, abs: &Path) -> RulesConfig {
        match self {
            Self::Config(config) => config.resolve_rules_for_path(abs),
            Self::Rules(rules) => rules.clone(),
        }
    }

    fn approved_dependencies(self) -> &'a [ApprovedDependencyRule] {
        match self {
            Self::Config(config) => &config.audit.approved_dependencies,
            Self::Rules(_) => &[],
        }
    }

    /// The config when `added-dependency` compares with the whole repository.
    fn repository_scope(self) -> Option<&'a ResolvedConfig> {
        match self {
            Self::Config(config)
                if config.audit.added_dependency_scope == AddedDependencyScope::Repository =>
            {
                Some(config)
            }
            Self::Config(_) | Self::Rules(_) => None,
        }
    }
}

/// Inputs of one diff-risk pass.
pub(crate) struct DiffRiskInput<'a> {
    /// Head analysis root. Finding paths are relative to it.
    pub root: &'a Path,
    /// Resolved base ref of the audit.
    pub base_ref: &'a str,
    /// Absolute paths of the changed files.
    pub changed_files: &'a FxHashSet<PathBuf>,
    /// Renames between base and head.
    pub renames: &'a [RenamedFile],
    /// Rule severities.
    pub rules: DiffRiskRules<'a>,
    /// Clone groups of the base snapshot. `None` turns off
    /// `diverged-clone-sibling`: without a base pass no copy can be compared.
    pub base_clone_groups: Option<&'a [BaseCloneGroup]>,
    /// Instance locations of every head clone group.
    pub head_clone_groups: Vec<Vec<CloneSpan>>,
    /// The config file that the run names explicitly (`--config`). `None`
    /// compares the config file that the loader finds from the root.
    pub config_file: Option<&'a Path>,
    /// The diff that the user supplies (`--diff-file`, `--diff-stdin`).
    /// `dropped-mapped-column` reports only on the files of this diff.
    pub supplied_diff: Option<&'a fallow_output::DiffIndex>,
    /// Trusted scoped approvals for config-locked guardrail weakenings.
    pub config_approvals: &'a [approvals::ScopedConfigApproval],
}

/// The instance locations of a clone group, relative to `root`.
#[must_use]
pub(crate) fn clone_spans(group: &CloneGroup, root: &Path) -> Vec<CloneSpan> {
    group
        .instances
        .iter()
        .map(|instance| CloneSpan {
            path: relative_key_path(&instance.file, root),
            start_line: u32::try_from(instance.start_line).unwrap_or(u32::MAX),
            end_line: u32::try_from(instance.end_line).unwrap_or(u32::MAX),
        })
        .collect()
}

/// The base and head text of one changed file.
struct FileTexts {
    /// Head path relative to the analysis root.
    rel: String,
    /// Absolute head path.
    abs: PathBuf,
    /// Base text; `None` when the file is new.
    base: Option<String>,
    /// Head text; `None` when the change deleted the file.
    head: Option<String>,
}

/// A finding before the severity and suppression pass.
struct RawFinding {
    rule: DiffRiskRule,
    kind: Option<WeakenedTestKind>,
    path: String,
    line: Option<u32>,
    message: String,
    evidence: String,
    related: Vec<DiffRiskLocation>,
    /// The lowest severity of the finding. A change that lowers the severity
    /// of a rule must not turn off the finding that reports that change.
    min_severity: Option<Severity>,
}

/// Run every diff-risk rule over the changed files.
///
/// Best-effort: a file that cannot be read is skipped, and a base-reader
/// error stops the scan of the remaining files, so a broken pipe never reads
/// as an empty base file.
///
/// The second result is the plan for policy evaluation when a change edits
/// `boundaries`, `bannedDependencies` or `rulePacks` (see [`policy_witness`]).
#[must_use]
pub(crate) fn detect_with_policy(
    input: &DiffRiskInput<'_>,
) -> (DiffRiskReport, Option<policy_witness::PolicyPlan>) {
    let (git_root, commit, reader) = std::thread::scope(|scope| {
        let commit = scope.spawn(|| merge_base(input.root, input.base_ref));
        let reader = scope.spawn(|| BaseFileReader::spawn(input.root));
        let git_root = crate::changed_files::resolve_git_toplevel(input.root);
        let commit = commit
            .join()
            .unwrap_or_else(|payload| std::panic::resume_unwind(payload));
        let reader = reader
            .join()
            .unwrap_or_else(|payload| std::panic::resume_unwind(payload));
        (git_root, commit, reader)
    });
    let Ok(git_root) = git_root else {
        return (DiffRiskReport::default(), None);
    };
    let Some(reader) = reader else {
        return (DiffRiskReport::default(), None);
    };
    let mut base = BaseSource {
        git_root: dunce::canonicalize(&git_root).unwrap_or(git_root),
        reader,
        commit,
    };
    let (ignored_workspaces, mut workspaces) = match input.rules {
        DiffRiskRules::Config(config) if !config.ignore_workspaces.is_empty() => {
            let discovered = crate::discover::discover_workspace_packages_with_ignores(
                input.root,
                &config.workspace_patterns,
                &config.ignore_workspaces,
            );
            (
                config.ignore_workspaces.snapshot_for(input.root),
                Some(WorkspaceLookup::new(&discovered, input.root)),
            )
        }
        _ => (
            fallow_config::BoundIgnoreWorkspacesSnapshot::default(),
            None,
        ),
    };
    let files = read_files(input, &mut base, &ignored_workspaces);
    let mut raw = Vec::new();
    let mut base_packages = None;
    for file in &files {
        let rules = input.rules.for_path(&file.abs);
        if rules.added_dependency != Severity::Off
            && is_manifest_path(&file.rel)
            && workspaces.is_none()
        {
            let discovered = match input.rules {
                DiffRiskRules::Config(config) => {
                    crate::discover::discover_workspace_packages_with_ignores(
                        input.root,
                        &config.workspace_patterns,
                        &config.ignore_workspaces,
                    )
                }
                DiffRiskRules::Rules(_) => crate::discover::discover_workspace_packages(input.root),
            };
            workspaces = Some(WorkspaceLookup::new(&discovered, input.root));
        }
        if let Some(config) = input.rules.repository_scope()
            && rules.added_dependency != Severity::Off
            && base_packages.is_none()
            && is_manifest_path(&file.rel)
        {
            base_packages = Some(BasePackages::read(input.root, config, &mut base));
        }
        let dependencies = AddedDependencyInput {
            workspaces: workspaces.as_ref(),
            approved: input.rules.approved_dependencies(),
            base_packages: base_packages.as_ref(),
        };
        detect_file(input.root, file, &rules, &dependencies, &mut raw);
    }
    let config = detect_config_changes(input, &mut base, &mut raw);
    detect_removed_tests(input.root, &files, &mut raw);
    dropped_columns::detect_dropped_columns(input, &mut base, &files, &mut raw);
    if let Some(base_groups) = input.base_clone_groups {
        detect_diverged_clones(input, &mut base, base_groups, &files, &mut raw);
    }

    let (findings, approved_changes) = finalize(input, &files, raw);
    let report = DiffRiskReport {
        findings,
        approved_changes,
        policy_changes: config.policy_changes,
        policy_sources: config.policy_sources,
        lost_proof_rule: config.lost_proof_rule,
        removed_uniques: removed_uniques::removed_uniques(input, &mut base, &files),
    };
    (report, config.policy_plan)
}

/// Base-side text access: one `git cat-file --batch` reader at the merge
/// base.
struct BaseSource {
    git_root: PathBuf,
    reader: BaseFileReader,
    commit: String,
}

impl BaseSource {
    /// Read the base text of an absolute path. A path outside the repository
    /// reads as an error.
    fn read(&mut self, abs: &Path) -> BaseRead {
        match abs.strip_prefix(&self.git_root) {
            Ok(relative) => self.reader.read(&self.commit, relative),
            Err(_) => BaseRead::Error,
        }
    }
}

/// The merge base of `base_ref` and `HEAD`, or `base_ref` when git cannot
/// resolve one. The changed-file list uses the merge base too, so a base
/// branch that moved on does not read as a change of this branch.
pub(crate) fn merge_base(root: &Path, base_ref: &str) -> String {
    let mut command = crate::changed_files::git_command_in(root);
    command
        .args(["merge-base", "--end-of-options", base_ref, "HEAD"])
        .stderr(std::process::Stdio::null());
    command
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .filter(|sha| !sha.is_empty())
        .unwrap_or_else(|| base_ref.to_owned())
}

/// Whether a diff-risk rule can read this file. The rules read discovered
/// source files (every clone group member is one), test files, test-runner
/// and coverage configs, package manifests, Prisma schemas and SQL migrations.
/// Other changed files, such as a lockfile or an image, are not read.
fn is_rule_relevant(root: &Path, rel: &str) -> bool {
    crate::discover::SOURCE_EXTENSIONS.contains(&extension(rel))
        || takes_suppression_comments(rel)
        || is_js_test_code(root, rel)
        || text::is_coverage_config_path(rel)
        || is_manifest_path(rel)
        || dropped_columns::is_migration_path(rel)
        || removed_uniques::is_prisma_schema(rel)
}

/// The head text of `abs`, or `None` when the file does not exist. A file
/// that resolves outside `root`, is not a regular file or is too large is
/// refused, and the caller skips it.
fn read_head(root: &Path, abs: &Path) -> Result<Option<String>, ReadRefusal> {
    match read_guard::read_bytes_inside(root, abs, read_guard::DEFAULT_MAX_READ_BYTES) {
        Ok(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
        Err(refusal) if refusal.is_not_found() => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

fn read_files(
    input: &DiffRiskInput<'_>,
    source: &mut BaseSource,
    ignored_workspaces: &fallow_config::BoundIgnoreWorkspacesSnapshot,
) -> Vec<FileTexts> {
    let canonical_root = dunce::canonicalize(input.root).ok();
    let rename_sources: FxHashSet<&Path> = input
        .renames
        .iter()
        .map(|rename| rename.from.as_path())
        .collect();
    let rename_targets: FxHashMap<&Path, &Path> = input
        .renames
        .iter()
        .map(|rename| (rename.to.as_path(), rename.from.as_path()))
        .collect();
    let mut paths: Vec<&PathBuf> = input.changed_files.iter().collect();
    paths.sort();

    let mut files = Vec::new();
    for abs in paths {
        // The old path of a rename is not a deletion: its text lives on at
        // the new path, which reads its base text from the old path.
        if rename_sources.contains(abs.as_path()) {
            continue;
        }
        if !abs.starts_with(input.root) {
            continue;
        }
        if ignored_workspaces.is_ignored_abs(input.root, canonical_root.as_deref(), abs)
            || dunce::canonicalize(abs).is_ok_and(|canonical| {
                ignored_workspaces.is_ignored_abs(input.root, canonical_root.as_deref(), &canonical)
            })
        {
            continue;
        }
        let base_abs = rename_targets
            .get(abs.as_path())
            .copied()
            .unwrap_or(abs.as_path());
        if !base_abs.starts_with(&source.git_root) {
            continue;
        }
        let rel = relative_key_path(abs, input.root);
        if !is_rule_relevant(input.root, &rel) {
            continue;
        }
        let Ok(head) = read_head(input.root, abs) else {
            continue;
        };
        let base = match source.read(base_abs) {
            BaseRead::Content(base) => Some(base),
            BaseRead::Missing => None,
            BaseRead::Error => break,
        };
        if base.is_none() && head.is_none() {
            continue;
        }
        files.push(FileTexts {
            rel,
            abs: abs.clone(),
            base,
            head,
        });
    }
    files
}

fn extension(rel: &str) -> &str {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    name.rsplit_once('.').map_or("", |(_, ext)| ext)
}

fn is_source_file(rel: &str) -> bool {
    SOURCE_EXTENSIONS.contains(&extension(rel))
}

fn takes_suppression_comments(rel: &str) -> bool {
    is_source_file(rel) || STYLE_EXTENSIONS.contains(&extension(rel))
}

/// A JavaScript-family test file, where the test rules apply. A test file in
/// another language, such as a Rust integration test, can hold JavaScript
/// test text in a string, so it is not read.
fn is_js_test_code(root: &Path, rel: &str) -> bool {
    is_source_file(rel) && crate::test_paths::is_test_code_path_str(root, rel)
}

/// A test file, or a type test of the `tsd` and Vitest conventions
/// (`test-d/`, `*.test-d.ts`).
fn is_type_or_test_file(root: &Path, rel: &str) -> bool {
    crate::test_paths::is_test_path_str(root, rel)
        || rel.split('/').any(|segment| segment == "test-d")
        || rel.contains(".test-d.")
}

/// Directory names of test fixtures and generated code. A tool writes these
/// files, or a test reads them as data, so their suppression comments are
/// not a choice of the change author.
const FIXTURE_OR_GENERATED_DIRS: &[&str] = &[
    "fixture",
    "fixtures",
    "__fixtures__",
    "__snapshots__",
    "generated",
    "__generated__",
];

fn is_fixture_or_generated(rel: &str) -> bool {
    let mut dirs = rel.split('/').rev().skip(1);
    dirs.any(|dir| FIXTURE_OR_GENERATED_DIRS.contains(&dir))
}

/// File-name markers of story files (`button.stories.tsx`).
const STORY_FILE_MARKERS: &[&str] = &[".stories.", ".story."];

/// Test or story code. Each copy there shows one case or one state, so the
/// copies differ on purpose.
fn is_example_copy(root: &Path, rel: &str) -> bool {
    if crate::test_paths::is_test_path_str(root, rel) {
        return true;
    }
    let name = rel.rsplit('/').next().unwrap_or(rel).to_ascii_lowercase();
    STORY_FILE_MARKERS
        .iter()
        .any(|marker| name.contains(marker))
}

/// A tool config such as `vite.config.ts`. A test-environment check is
/// normal there.
fn is_tool_config(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    // An rc file is a dot file whose first name part ends in `rc`, such as
    // `.eslintrc.js`. `src.ts` and `arc.ts` are not rc files.
    let dot_rc = name.strip_prefix('.').is_some_and(|rest| {
        rest.split_once('.')
            .is_some_and(|(stem, _ext)| stem.ends_with("rc"))
    });
    name.contains(".config.") || name.contains(".conf.") || dot_rc
}

/// What the change does to the Fallow config of the run.
#[derive(Default)]
struct ConfigChanges {
    policy_changes: Vec<fallow_output::PolicyChange>,
    policy_sources: fallow_output::PolicySources,
    policy_plan: Option<policy_witness::PolicyPlan>,
    lost_proof_rule: Option<fallow_output::WeakeningSignal>,
}

/// Changes of the Fallow config chain that make the analysis less strict.
/// The finding keeps the base `weakened-test` severity as its lowest
/// severity, so a change that turns off `weakened-test` still reports.
///
/// Returns the changes of the gate settings and seals, and the plan of the
/// policy evaluation. They do not depend on a rule severity, so a protected
/// CI job can gate on them whatever the head config says. The comparison
/// runs also when no changed file is a config file: `--scope` can drop the
/// config file from the changed files, a rule pack file is not a config
/// file, and a `package.json` edit can change the content of an `npm:`
/// extends source.
fn unresolved_chain_config_changes(
    err: &config_chain::ChainResolveError,
    root: &Path,
    source: &mut BaseSource,
) -> ConfigChanges {
    let mut policy_changes = err
        .head
        .as_ref()
        .map_or_default(|head| policy_change::unresolved_base(head, &err.file, root));
    policy_changes.extend(policy_witness::unresolved(
        err.head.as_ref(),
        err.side,
        &err.file,
        root,
    ));
    let lost_proof_rule = if err.side == "base" && config_chain::is_code_config_path(&err.file) {
        match source.read(&err.file) {
            BaseRead::Content(text)
                if text.contains(proof_config::PROOF_PRODUCER_KIND)
                    || text.contains("rulePacks") =>
            {
                Some(fallow_output::WeakeningSignal {
                    kind: fallow_output::WeakeningKind::TrustedFileEdited,
                    file: rel_path(&err.file, root),
                    evidence: "Fallow code config that cannot be compared and may define a proof producer rule".to_owned(),
                })
            }
            _ => None,
        }
    } else {
        None
    };
    ConfigChanges {
        policy_changes,
        lost_proof_rule,
        ..ConfigChanges::default()
    }
}

fn detect_config_changes(
    input: &DiffRiskInput<'_>,
    source: &mut BaseSource,
    raw: &mut Vec<RawFinding>,
) -> ConfigChanges {
    // The config chain can reach above the analysis root, up to the git root.
    let git_root = source.git_root.clone();
    let mut read_head = |abs: &Path| match read_head(&git_root, abs) {
        Ok(Some(text)) => ConfigRead::Content(text),
        Ok(None) => ConfigRead::Missing,
        Err(_) => ConfigRead::Unreadable,
    };
    // Changed-file paths start at the canonical git root, so the chain paths
    // must start at the canonical analysis root to match them.
    let root = dunce::canonicalize(input.root).unwrap_or_else(|_| input.root.to_path_buf());
    // The CLI reads a relative `--config` path from the working directory.
    let config_file = input.config_file.map(|file| {
        let abs = std::env::current_dir().map_or_else(|_| root.join(file), |cwd| cwd.join(file));
        config_chain::literal_path(&abs, &git_root)
    });
    let head_code = match input.rules {
        DiffRiskRules::Config(cfg) => cfg.code.as_ref(),
        DiffRiskRules::Rules(_) => None,
    };
    let base_commit = source.commit.clone();
    let list_base_files =
        |dir: &Path| config_chain::list_base_tree_files(&git_root, &base_commit, dir);
    let chain_input = config_chain::ChainResolveInput {
        root: &root,
        stop: &git_root,
        config_file: config_file.as_deref(),
        head_code,
        changed_files: input.changed_files,
        list_base_files: Some(&list_base_files),
    };
    let chain_result = {
        let mut read_base = |abs: &Path| match source.read(abs) {
            BaseRead::Content(text) => ConfigRead::Content(text),
            BaseRead::Missing => ConfigRead::Missing,
            BaseRead::Error => ConfigRead::Unreadable,
        };
        config_chain::resolve_head_and_base_chains(&chain_input, &mut read_head, &mut read_base)
    };
    let (head, base) = match chain_result {
        Ok(pair) => pair,
        Err(err) => return unresolved_chain_config_changes(&err, &root, source),
    };
    let packages: Vec<&str> = base
        .opaque_entries()
        .iter()
        .chain(head.opaque_entries())
        .filter_map(|entry| policy_change::npm_package(entry))
        .collect();
    let packages_changed = manifests_name_a_package(input, source, &packages)
        || npm_source::linked_package_changed(&root, &git_root, &packages, input.changed_files);
    let policy_changes = policy_change::policy_changes(&base, &head, &root, packages_changed);
    let mut read_base_text = |abs: &Path| match source.read(abs) {
        BaseRead::Content(text) => Some(text),
        BaseRead::Missing | BaseRead::Error => None,
    };
    let lost_proof_rule =
        proof_config::lost_proof_rule(&base, &head, &root, &git_root, &mut read_base_text);
    let policy_plan = policy_witness::plan(
        &policy_witness::PlanInput {
            base: &base,
            head: &head,
            root: &root,
            git_root: &git_root,
            changed_files: input.changed_files,
            packages_changed,
        },
        &mut read_base_text,
    );
    let changes = ConfigChanges {
        policy_changes,
        policy_sources: policy_sources(&base, &head, policy_plan.as_ref(), &root),
        policy_plan,
        lost_proof_rule,
    };
    let sides = ConfigSides { base, head };
    if !sides.touched_by(input.changed_files)
        && !head_code_touched_by(head_code, &root, input.changed_files)
    {
        return changes;
    }
    // An opaque base source can set `weakened-test`. `Off` keeps the head
    // severity and still marks the finding as one that no head comment hides.
    let min_severity = rule_severity::weakened_tests_severity(&sides.base).unwrap_or(Severity::Off);
    for hit in sides.hits(&root, &mut read_base_text) {
        raw.push(RawFinding {
            rule: DiffRiskRule::WeakenedTest,
            kind: Some(hit.kind),
            path: hit.path,
            line: hit.line,
            message: hit.message,
            evidence: hit.evidence,
            related: Vec::new(),
            min_severity: Some(min_severity),
        });
    }
    changes
}

/// The files that decide the config of the two sides, relative to `root`.
fn policy_sources(
    base: &config_chain::ConfigChain,
    head: &config_chain::ConfigChain,
    plan: Option<&policy_witness::PolicyPlan>,
    root: &Path,
) -> fallow_output::PolicySources {
    let configs: Vec<&Path> = base.files().chain(head.files()).collect();
    let is_complete = !configs
        .iter()
        .any(|file| config_chain::is_code_config_path(file));
    let packs = plan
        .into_iter()
        .flat_map(policy_witness::PolicyPlan::changed_packs);
    let mut files: Vec<String> = configs
        .into_iter()
        .chain(packs)
        .map(|file| rel_path(file, root))
        .collect();
    files.sort_unstable();
    files.dedup();
    fallow_output::PolicySources { files, is_complete }
}

/// The `extends` entries in the chain of `config` that a comparison cannot
/// read, such as an `npm:` package or a path outside the project scope.
/// Empty when the chain does not resolve.
#[must_use]
pub fn unreadable_config_sources(root: &Path, config: &Path) -> Vec<String> {
    let scope_base = fallow_config::project_scope_base(root);
    let config_path: std::borrow::Cow<'_, Path> = if config.is_absolute() {
        std::borrow::Cow::Borrowed(config)
    } else {
        std::borrow::Cow::Owned(root.join(config))
    };
    let mut read = |path: &Path| match fallow_io::read_guard::read_to_string_inside(
        &scope_base,
        path,
        fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
    ) {
        Ok(text) => ConfigRead::Content(text),
        Err(error) if error.is_not_found() => ConfigRead::Missing,
        Err(_) => ConfigRead::Unreadable,
    };
    config_chain::ConfigChain::resolve_file(&config_path, &mut read)
        .map_or_default(|chain| chain.opaque_entries().to_vec())
}

/// Whether a changed file can install other content for one of `packages`
/// (see [`npm_source`]).
fn manifests_name_a_package(
    input: &DiffRiskInput<'_>,
    source: &mut BaseSource,
    packages: &[&str],
) -> bool {
    let git_root = source.git_root.clone();
    let mut paths: Vec<&Path> = input.changed_files.iter().map(PathBuf::as_path).collect();
    paths.sort_unstable();
    npm_source::packages_changed(paths, packages, &mut |abs| {
        let head = read_head(&git_root, abs).ok()?.unwrap_or_default();
        let base = match source.read(abs) {
            BaseRead::Content(text) => text,
            BaseRead::Missing => String::new(),
            BaseRead::Error => return None,
        };
        Some((base, head))
    })
}

fn detect_file(
    root: &Path,
    file: &FileTexts,
    rules: &RulesConfig,
    dependencies: &AddedDependencyInput<'_>,
    raw: &mut Vec<RawFinding>,
) {
    let base = file.base.as_deref().unwrap_or("");
    let Some(head) = file.head.as_deref() else {
        return;
    };
    let rel = file.rel.as_str();
    let is_test = is_js_test_code(root, rel);

    if rules.weakened_tests != Severity::Off {
        detect_weakened_tests(rel, base, head, is_test, raw);
    }

    if rules.added_suppression != Severity::Off
        && takes_suppression_comments(rel)
        && !is_fixture_or_generated(rel)
    {
        let type_test = is_type_or_test_file(root, rel);
        for hit in text::added_suppression_hits(base, head) {
            // In a test, `@ts-expect-error` asserts that a type error exists.
            if type_test && hit.evidence == "@ts-expect-error" {
                continue;
            }
            raw.push(RawFinding {
                rule: DiffRiskRule::AddedSuppression,
                kind: None,
                path: rel.to_owned(),
                line: Some(hit.line),
                message: format!("The change adds a `{}` suppression comment", hit.evidence),
                evidence: hit.evidence,
                related: Vec::new(),
                min_severity: None,
            });
        }
    }

    if rules.test_only_branch != Severity::Off
        && is_source_file(rel)
        && !crate::test_paths::is_test_path_str(root, rel)
        && !is_tool_config(rel)
    {
        for hit in text::test_only_branch_hits(base, head) {
            raw.push(RawFinding {
                rule: DiffRiskRule::TestOnlyBranch,
                kind: None,
                path: rel.to_owned(),
                line: Some(hit.line),
                message: format!(
                    "The change adds a `{}` check to source code, so tests and production can take different paths",
                    hit.evidence
                ),
                evidence: hit.evidence,
                related: Vec::new(),
                min_severity: None,
            });
        }
    }

    if rules.added_dependency != Severity::Off && is_manifest_path(rel) {
        detect_added_dependencies(rel, base, head, dependencies, raw);
    }
}

fn detect_weakened_tests(
    rel: &str,
    base: &str,
    head: &str,
    is_test: bool,
    raw: &mut Vec<RawFinding>,
) {
    if is_test {
        for hit in text::skip_only_hits(base, head) {
            raw.push(RawFinding {
                rule: DiffRiskRule::WeakenedTest,
                kind: Some(WeakenedTestKind::SkipOnly),
                path: rel.to_owned(),
                line: Some(hit.line),
                message: format!(
                    "The change adds `{}`, so other tests or this test do not run",
                    hit.evidence
                ),
                evidence: hit.evidence,
                related: Vec::new(),
                min_severity: None,
            });
        }
    }
    if text::is_coverage_config_path(rel) {
        for hit in thresholds::hits_for_config(rel, base, head) {
            raw.push(RawFinding {
                rule: DiffRiskRule::WeakenedTest,
                kind: Some(WeakenedTestKind::CoverageThreshold),
                path: rel.to_owned(),
                line: Some(hit.line),
                message: format!(
                    "The change makes a threshold less strict ({})",
                    hit.evidence
                ),
                evidence: hit.evidence,
                related: Vec::new(),
                min_severity: None,
            });
        }
    }
}

/// What `added-dependency` compares a changed manifest with, next to the base
/// text of that manifest.
#[derive(Clone, Copy, Default)]
struct AddedDependencyInput<'a> {
    workspaces: Option<&'a WorkspaceLookup>,
    approved: &'a [ApprovedDependencyRule],
    /// The packages of the whole project at the base. `None` when
    /// `audit.addedDependencyScope` is `manifest`.
    base_packages: Option<&'a BasePackages>,
}

fn detect_added_dependencies(
    rel: &str,
    base: &str,
    head: &str,
    input: &AddedDependencyInput<'_>,
    raw: &mut Vec<RawFinding>,
) {
    let ws_names = input.workspaces.and_then(|lookup| lookup.names_for(rel));
    let added = match input.base_packages {
        None => packages_added_to_manifest(base, head, ws_names),
        Some(packages) => packages.new_packages(base, head, ws_names),
    };
    let is_approved = |name: &str, section: &str, to: &str| {
        // The repository scope compares installed packages, so an approval of
        // the key does not cover another package behind that key.
        let alias = input
            .base_packages
            .and_then(|_| dependency_scope::aliased_package(name, to));
        let package = alias.as_deref().unwrap_or(name);
        input
            .approved
            .iter()
            .any(|rule| rule.matches(rel, package, section))
    };
    for (name, occurrences) in added {
        // An unapproved first section gives the one finding of the package.
        // An approved one does not cover the other sections.
        let reported = match occurrences.first() {
            Some((section, to, _)) if !is_approved(&name, section, to) => 1,
            _ => occurrences.len(),
        };
        for (section, to, line) in occurrences.into_iter().take(reported) {
            if is_approved(&name, &section, &to) {
                continue;
            }
            let kind = match input.base_packages {
                Some(BasePackages::Known(_)) => AddedDependencyKind::NewToRepository,
                None if is_workspace_dependency(&name, &to, ws_names) => {
                    AddedDependencyKind::Workspace
                }
                None | Some(BasePackages::Unavailable) => AddedDependencyKind::External,
            };
            let entry = DependencyChange {
                name: name.clone(),
                section,
                from: None,
                to,
                line,
            };
            raw.push(added_dependency_finding(rel, &entry, kind));
        }
    }
}

/// The packages that `head` adds to the manifest, workspace packages last,
/// each with its `(section, range, line)` occurrences.
fn packages_added_to_manifest(
    base: &str,
    head: &str,
    ws_names: Option<&FxHashSet<String>>,
) -> Vec<AddedPackage> {
    let deltas = manifest_dependency_deltas_with_workspaces(base, head, ws_names);
    deltas
        .added
        .into_iter()
        .chain(deltas.workspace_added)
        .map(|added| {
            let occurrences = manifest_dependency_sections(head, &added.name);
            (added.name, occurrences)
        })
        .collect()
}

#[derive(Clone, Copy)]
enum AddedDependencyKind {
    Workspace,
    External,
    /// No manifest of the project installed the package at the base.
    NewToRepository,
}

fn added_dependency_finding(
    rel: &str,
    entry: &DependencyChange,
    kind: AddedDependencyKind,
) -> RawFinding {
    let DependencyChange {
        name, to, section, ..
    } = entry;
    let (message, evidence) = match kind {
        AddedDependencyKind::Workspace => (
            format!("The change adds the internal workspace dependency `{name}`"),
            format!("{name}@{to} ({section}, workspace)"),
        ),
        AddedDependencyKind::External => (
            format!("The change adds the dependency `{name}`"),
            format!("{name}@{to} ({section})"),
        ),
        AddedDependencyKind::NewToRepository => (
            match dependency_scope::aliased_package(name, to) {
                Some(package) => format!(
                    "The change adds the dependency `{name}`, which installs the package `{package}` that is new to the repository"
                ),
                None => {
                    format!(
                        "The change adds the dependency `{name}`, which is new to the repository"
                    )
                }
            },
            format!("{name}@{to} ({section})"),
        ),
    };
    RawFinding {
        rule: DiffRiskRule::AddedDependency,
        kind: None,
        path: rel.to_owned(),
        line: (entry.line > 0).then_some(entry.line),
        message,
        evidence,
        related: Vec::new(),
        min_severity: None,
    }
}

fn detect_diverged_clones(
    input: &DiffRiskInput<'_>,
    source: &mut BaseSource,
    base_groups: &[BaseCloneGroup],
    files: &[FileTexts],
    raw: &mut Vec<RawFinding>,
) {
    let changed: FxHashSet<String> = files.iter().map(|file| file.rel.clone()).collect();
    let renames: FxHashMap<String, String> = input
        .renames
        .iter()
        .map(|rename| {
            (
                relative_key_path(&rename.from, input.root),
                relative_key_path(&rename.to, input.root),
            )
        })
        .collect();
    let head_by_rel: FxHashMap<&str, Option<&str>> = files
        .iter()
        .map(|file| (file.rel.as_str(), file.head.as_deref()))
        .collect();
    let root = input.root;
    let mut base_text = |rel: &str| match source.read(&root.join(rel)) {
        BaseRead::Content(text) => Some(text),
        BaseRead::Missing | BaseRead::Error => None,
    };
    let mut head_text = |rel: &str| match head_by_rel.get(rel) {
        Some(head) => head.map(str::to_owned),
        None => read_head(root, &root.join(rel)).ok().flatten(),
    };
    let found = clones::diverged_clone_siblings(
        base_groups,
        &input.head_clone_groups,
        &changed,
        &renames,
        &mut CloneTexts {
            base: &mut base_text,
            head: &mut head_text,
        },
    );
    for diverged in found {
        // Test and story copies differ case by case on purpose, so an edit to
        // one of them is not a missed sibling.
        if is_example_copy(root, &diverged.path) {
            continue;
        }
        let rules = input.rules.for_path(&root.join(&diverged.path));
        if rules.diverged_clone_sibling == Severity::Off {
            continue;
        }
        let related: Vec<DiffRiskLocation> = diverged
            .siblings
            .iter()
            .map(|sibling| DiffRiskLocation {
                path: sibling.path.clone(),
                line: sibling.start_line,
            })
            .collect();
        let evidence = related
            .iter()
            .map(|location| format!("{}:{}", location.path, location.line))
            .collect::<Vec<_>>()
            .join(", ");
        raw.push(RawFinding {
            rule: DiffRiskRule::DivergedCloneSibling,
            kind: None,
            path: diverged.path,
            line: diverged.line,
            message: format!(
                "The change edits one copy of duplicated code, and its {} unchanged copies no longer match",
                related.len()
            ),
            evidence: format!("unchanged copies: {evidence}"),
            related,
            min_severity: None,
        });
    }
}

const fn finding_kind(rule: DiffRiskRule) -> Rule {
    match rule {
        DiffRiskRule::WeakenedTest => Rule::WeakenedTest,
        DiffRiskRule::AddedSuppression => Rule::AddedSuppression,
        DiffRiskRule::TestOnlyBranch => Rule::TestOnlyBranch,
        DiffRiskRule::DivergedCloneSibling => Rule::DivergedCloneSibling,
        DiffRiskRule::AddedDependency => Rule::AddedDependency,
        DiffRiskRule::DroppedMappedColumn => Rule::DroppedMappedColumn,
    }
}

const fn rule_severity(rules: &RulesConfig, rule: DiffRiskRule) -> Severity {
    rules.severity_for_kind(finding_kind(rule))
}

fn stricter(severity: Severity, min_severity: Option<Severity>) -> Severity {
    match min_severity {
        Some(min) if rule_severity::strictness(min) > rule_severity::strictness(severity) => min,
        _ => severity,
    }
}

/// Whether a head suppression covers the finding. `added-suppression` and
/// `weakened-test` honor only a suppression that names their rule: a blanket
/// `fallow-ignore` comment must not hide a suppression or a weakened check.
fn is_suppressed(suppressions: &[Suppression], rule: DiffRiskRule, line: Option<u32>) -> bool {
    let kind = finding_kind(rule);
    suppressions.iter().any(|suppression| {
        let names_rule = matches!(
            &suppression.target,
            Some(SuppressionTarget::Finding(target)) if *target == kind
        );
        if matches!(
            rule,
            DiffRiskRule::AddedSuppression | DiffRiskRule::WeakenedTest
        ) && !names_rule
        {
            return false;
        }
        let line = line.unwrap_or(0);
        if line == 0 {
            suppression.line == 0 && suppression.matches_finding_kind(0, kind)
        } else {
            suppression.matches_finding_kind(line, kind)
        }
    })
}

const SECURITY_WITHOUT_REASON_MESSAGE: &str = "The change adds a `fallow-ignore` comment that hides a security finding and gives no `-- <reason>`";

/// The parsed `fallow-ignore` comment of an `added-suppression` finding, or
/// `None` for another rule, another suppression token, or a comment that the
/// suppression parser does not read (for example a trailing comment).
///
/// Only a comment that names a security kind sets `security_without_reason`.
/// A blanket comment also hides security findings, but it does not set the
/// flag, so projects without security analysis get no extra signal.
fn added_fallow_ignore(list: &[Suppression], finding: &RawFinding) -> Option<DiffRiskSuppression> {
    if finding.rule != DiffRiskRule::AddedSuppression
        || finding.evidence != text::FALLOW_IGNORE_TOKEN
    {
        return None;
    }
    let line = finding.line?;
    let mut on_line = list
        .iter()
        .filter(|suppression| suppression.comment_line == line)
        .peekable();
    on_line.peek()?;
    let mut kinds = Vec::new();
    let mut reason = None;
    let mut names_security = false;
    for suppression in on_line {
        reason = reason.or_else(|| suppression.reason.clone());
        if let Some(token) = suppression.target_token() {
            names_security |= fallow_types::security_rules::is_v4_security_rule_name(&token);
            kinds.push(token);
        }
    }
    let security_without_reason = names_security && reason.is_none();
    Some(DiffRiskSuppression {
        kinds,
        reason,
        security_without_reason,
    })
}

fn finalize(
    input: &DiffRiskInput<'_>,
    files: &[FileTexts],
    raw: Vec<RawFinding>,
) -> (Vec<DiffRiskFinding>, Vec<fallow_output::ApprovedRuleChange>) {
    let mut suppressions: FxHashMap<&str, Vec<Suppression>> = FxHashMap::default();
    let head_exists: FxHashMap<&str, bool> = files
        .iter()
        .map(|file| (file.rel.as_str(), file.head.is_some()))
        .collect();
    for file in files {
        if let Some(head) = file.head.as_deref() {
            suppressions.insert(
                file.rel.as_str(),
                crate::source::suppressions_from_text(&file.abs, head),
            );
        }
    }
    let mut approved_changes = Vec::new();
    let mut findings: Vec<DiffRiskFinding> = raw
        .into_iter()
        .filter_map(|finding| {
            let rules = input.rules.for_path(&input.root.join(&finding.path));
            let severity = stricter(rule_severity(&rules, finding.rule), finding.min_severity);
            let severity = match severity {
                Severity::Off => return None,
                Severity::Warn => DiffRiskSeverity::Warn,
                Severity::Error => DiffRiskSeverity::Error,
            };
            // A finding with a base severity floor reports a change of the
            // config that judges it. A head comment or a head override cannot
            // hide it, so it offers no suppression action. Only a trusted
            // scoped approval matching the exact path and evidence can waive
            // it, and matched approvals are recorded visibly on the report.
            let fixed_by_base = finding.min_severity.is_some();
            if fixed_by_base
                && finding.rule == DiffRiskRule::WeakenedTest
                && let Some(kind) = finding.kind
                && let Some(approval) = input
                    .config_approvals
                    .iter()
                    .find(|approval| approval.matches(&finding.path, &finding.evidence))
            {
                approved_changes.push(approval.to_record(
                    finding.path,
                    finding.line,
                    kind,
                    finding.evidence,
                ));
                return None;
            }
            let head_list = suppressions.get(finding.path.as_str());
            if !fixed_by_base
                && head_list.is_some_and(|list| is_suppressed(list, finding.rule, finding.line))
            {
                return None;
            }
            let exists = head_exists
                .get(finding.path.as_str())
                .copied()
                .unwrap_or(true);
            let actions = if fixed_by_base {
                Vec::new()
            } else {
                suppression_actions(finding.rule, &finding.path, finding.line, exists)
            };
            let suppression = head_list.and_then(|list| added_fallow_ignore(list, &finding));
            let message = if suppression
                .as_ref()
                .is_some_and(|detail| detail.security_without_reason)
            {
                SECURITY_WITHOUT_REASON_MESSAGE.to_owned()
            } else {
                finding.message
            };
            Some(DiffRiskFinding {
                rule: finding.rule,
                kind: finding.kind,
                path: finding.path,
                line: finding.line,
                message,
                evidence: finding.evidence,
                severity,
                introduced: true,
                related: finding.related,
                actions,
                suppression,
            })
        })
        .collect();
    fallow_types::sort_rows(&mut findings, |a, b| {
        a.path
            .cmp(&b.path)
            .then(a.line.cmp(&b.line))
            .then(a.rule.cmp(&b.rule))
            .then(a.kind.cmp(&b.kind))
            .then(a.evidence.cmp(&b.evidence))
    });
    fallow_types::sort_rows(&mut approved_changes, |a, b| {
        a.path
            .cmp(&b.path)
            .then(a.line.cmp(&b.line))
            .then(a.kind.cmp(&b.kind))
            .then(a.evidence.cmp(&b.evidence))
    });
    (findings, approved_changes)
}

/// The comment markers of a file type, `None` when the file cannot hold a
/// suppression comment.
fn comment_markers(rel: &str) -> Option<(&'static str, &'static str)> {
    match extension(rel) {
        "css" | "scss" | "sass" | "less" => Some(("/* ", " */")),
        "html" => Some(("<!-- ", " -->")),
        _ if dropped_columns::is_migration_path(rel) => Some(("-- ", "")),
        _ if is_source_file(rel) => Some(("// ", "")),
        _ => None,
    }
}

fn suppression_actions(
    rule: DiffRiskRule,
    path: &str,
    line: Option<u32>,
    head_exists: bool,
) -> Vec<DiffRiskAction> {
    let code = rule.code();
    let markers = comment_markers(path).filter(|_| head_exists);
    let Some((open, close)) = markers else {
        let description = if rule == DiffRiskRule::AddedDependency {
            format!(
                "Approve this package for `{path}` in `audit.approvedDependencies` in the Fallow config"
            )
        } else {
            format!(
                "Set `{code}` to `off` for `{path}` in an `overrides` entry of the Fallow config"
            )
        };
        return vec![DiffRiskAction {
            kind: DiffRiskActionType::SuppressInConfig,
            auto_fixable: false,
            description,
            comment: None,
        }];
    };
    let mut actions = Vec::new();
    if dropped_columns::is_prisma_migration(path) {
        actions.push(DiffRiskAction {
            kind: DiffRiskActionType::SuppressInConfig,
            auto_fixable: false,
            description: format!(
                "Set `{code}` to `off` for `{path}` in an `overrides` entry of the Fallow config. Prisma reports an edit of a migration that a database already applied, so do not add a comment to such a file"
            ),
            comment: None,
        });
    }
    if line.is_some() {
        actions.push(DiffRiskAction {
            kind: DiffRiskActionType::SuppressLine,
            auto_fixable: false,
            description: format!("Suppress this `{code}` finding with a comment above the line"),
            comment: Some(format!("{open}fallow-ignore-next-line {code}{close}")),
        });
    }
    actions.push(DiffRiskAction {
        kind: DiffRiskActionType::SuppressFile,
        auto_fixable: false,
        description: format!("Suppress `{code}` for the whole file"),
        comment: Some(format!("{open}fallow-ignore-file {code}{close}")),
    });
    actions
}

#[cfg(test)]
mod tests {
    use super::*;

    fn suppressions(src: &str) -> Vec<Suppression> {
        crate::source::suppressions_from_text(Path::new("src/a.test.ts"), src)
    }

    fn file(rel: &str, base: &str, head: &str) -> FileTexts {
        FileTexts {
            rel: rel.to_owned(),
            abs: PathBuf::from("/project").join(rel),
            base: Some(base.to_owned()),
            head: Some(head.to_owned()),
        }
    }

    fn rules_of(raw: &[RawFinding]) -> Vec<(DiffRiskRule, &str)> {
        raw.iter()
            .map(|finding| (finding.rule, finding.evidence.as_str()))
            .collect()
    }

    #[test]
    fn only_files_a_rule_reads_are_relevant() {
        let root = Path::new("/project");
        for rel in [
            "src/a.ts",
            "src/a.test.ts",
            "src/page.mdx",
            "src/query.graphql",
            "styles/app.css",
            "package.json",
            "packages/ui/package.json",
            "vitest.config.ts",
            ".nycrc",
            ".fallowrc.json",
        ] {
            assert!(is_rule_relevant(root, rel), "{rel} must be read");
        }
        for rel in [
            "pnpm-lock.yaml",
            "package-lock.json",
            "yarn.lock",
            "assets/logo.png",
            "fonts/inter.woff2",
            "README.md",
        ] {
            assert!(!is_rule_relevant(root, rel), "{rel} must not be read");
        }
    }

    #[test]
    fn edited_story_copy_is_not_a_diverged_clone() {
        for rel in [
            "apps/storybook/stories/select.stories.tsx",
            "src/button.story.tsx",
        ] {
            assert!(is_example_copy(Path::new("/project"), rel), "{rel}");
        }
        assert!(!is_example_copy(Path::new("/project"), "src/store.ts"));
    }

    #[test]
    fn tool_config_names_match_config_and_dot_rc_files_only() {
        for name in [
            "vite.config.ts",
            "pkg/karma.conf.js",
            ".eslintrc.js",
            "pkg/.mocharc.cjs",
        ] {
            assert!(is_tool_config(name), "{name}");
        }
        for name in ["src.ts", "src/arc.ts", "lib/orc.js", "src/index.ts"] {
            assert!(!is_tool_config(name), "{name}");
        }
    }

    #[test]
    fn suppressions_in_fixture_and_generated_files_are_not_reported() {
        let head = "// @ts-nocheck\nexport const a = 1;\n";
        let mut raw = Vec::new();
        let root = Path::new("/project");
        let rules = RulesConfig::default();
        for rel in [
            "src/__tests__/upstream/fixture/generated/schema.ts",
            "test/fixtures/app/src/index.ts",
            "src/__generated__/graphql.ts",
            "src/generated/client.ts",
        ] {
            detect_file(
                root,
                &file(rel, "", head),
                &rules,
                &AddedDependencyInput::default(),
                &mut raw,
            );
        }
        assert!(raw.is_empty(), "{:?}", rules_of(&raw));
        detect_file(
            root,
            &file("src/schema.ts", "", head),
            &rules,
            &AddedDependencyInput::default(),
            &mut raw,
        );
        assert_eq!(
            rules_of(&raw),
            vec![(DiffRiskRule::AddedSuppression, "@ts-nocheck")]
        );
    }

    #[test]
    fn ts_expect_error_in_type_tests_is_an_assertion_not_a_suppression() {
        let head = "// @ts-expect-error\nconst x: string = 1;\n";
        let mut raw = Vec::new();
        let root = Path::new("/project");
        let rules = RulesConfig::default();
        detect_file(
            root,
            &file("test-d/hooks.ts", "", head),
            &rules,
            &AddedDependencyInput::default(),
            &mut raw,
        );
        detect_file(
            root,
            &file("src/a.test-d.ts", "", head),
            &rules,
            &AddedDependencyInput::default(),
            &mut raw,
        );
        detect_file(
            root,
            &file("src/a.test.ts", "", head),
            &rules,
            &AddedDependencyInput::default(),
            &mut raw,
        );
        assert!(raw.is_empty(), "{:?}", rules_of(&raw));
        detect_file(
            root,
            &file("src/a.ts", "", head),
            &rules,
            &AddedDependencyInput::default(),
            &mut raw,
        );
        assert_eq!(
            rules_of(&raw),
            vec![(DiffRiskRule::AddedSuppression, "@ts-expect-error")]
        );
    }

    /// A test file in another language (a Rust integration test under
    /// `tests/`) can hold JavaScript test text in a string. The test rules
    /// read JavaScript-family test files only.
    #[test]
    fn test_rules_read_javascript_test_files_only() {
        let root = Path::new("/project");
        let rules = RulesConfig::default();
        let base = "it('a', f);\nit('b', f);\n";
        let head = "it.skip('a', f);\n";
        let mut raw = Vec::new();
        let rust = file("crates/cli/tests/integration/a_tests.rs", base, head);
        detect_file(
            root,
            &rust,
            &rules,
            &AddedDependencyInput::default(),
            &mut raw,
        );
        detect_removed_tests(root, std::slice::from_ref(&rust), &mut raw);
        assert!(raw.is_empty(), "{:?}", rules_of(&raw));

        let js = file("src/a.test.ts", base, head);
        detect_file(
            root,
            &js,
            &rules,
            &AddedDependencyInput::default(),
            &mut raw,
        );
        detect_removed_tests(root, std::slice::from_ref(&js), &mut raw);
        assert_eq!(
            rules_of(&raw),
            vec![
                (DiffRiskRule::WeakenedTest, "it.skip"),
                (DiffRiskRule::WeakenedTest, "test cases: 2 -> 1"),
            ]
        );
    }

    #[test]
    fn added_dependency_separates_workspace_edges_from_third_party() {
        let root = Path::new("/project");
        let rules = RulesConfig {
            added_dependency: Severity::Warn,
            ..RulesConfig::default()
        };
        let base = r#"{ "name": "@acme/app", "dependencies": {} }"#;
        let head = r#"{ "name": "@acme/app", "dependencies": { "@acme/shared": "workspace:*", "left-pad": "^1.3.0" } }"#;
        let mut raw = Vec::new();
        detect_file(
            root,
            &file("packages/app/package.json", base, head),
            &rules,
            &AddedDependencyInput::default(),
            &mut raw,
        );
        assert_eq!(raw.len(), 2);
        assert_eq!(raw[0].message, "The change adds the dependency `left-pad`");
        assert_eq!(raw[0].evidence, "left-pad@^1.3.0 (dependencies)");
        assert_eq!(
            raw[1].message,
            "The change adds the internal workspace dependency `@acme/shared`"
        );
        assert_eq!(
            raw[1].evidence,
            "@acme/shared@workspace:* (dependencies, workspace)"
        );

        let approved = [ApprovedDependencyRule {
            package: "@acme/shared".to_owned(),
            manifest: Some("packages/app/package.json".to_owned()),
            section: Some(fallow_config::BannedDependencySection::Dependencies),
            reason: Some("Shared workspace utilities".to_owned()),
        }];
        let mut filtered = Vec::new();
        detect_file(
            root,
            &file("packages/app/package.json", base, head),
            &rules,
            &AddedDependencyInput {
                approved: &approved,
                ..AddedDependencyInput::default()
            },
            &mut filtered,
        );
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].evidence, "left-pad@^1.3.0 (dependencies)");
    }

    #[test]
    fn section_scoped_approval_does_not_hide_same_package_in_other_section() {
        let root = Path::new("/project");
        let rules = RulesConfig {
            added_dependency: Severity::Error,
            ..RulesConfig::default()
        };
        let base = r#"{ "name": "@acme/app" }"#;
        let head = r#"{
  "name": "@acme/app",
  "devDependencies": { "zod": "4.0.0", "@acme/shared": "workspace:*" },
  "peerDependencies": { "zod": "^4.0.0", "@acme/shared": "workspace:*" }
}"#;
        let approved = [
            ApprovedDependencyRule {
                package: "zod".to_owned(),
                manifest: Some("packages/app/package.json".to_owned()),
                section: Some(fallow_config::BannedDependencySection::DevDependencies),
                reason: Some("Dev schema tooling".to_owned()),
            },
            ApprovedDependencyRule {
                package: "@acme/shared".to_owned(),
                manifest: Some("packages/app/package.json".to_owned()),
                section: Some(fallow_config::BannedDependencySection::DevDependencies),
                reason: Some("Dev workspace helper".to_owned()),
            },
        ];
        let mut raw = Vec::new();
        detect_file(
            root,
            &file("packages/app/package.json", base, head),
            &rules,
            &AddedDependencyInput {
                approved: &approved,
                ..AddedDependencyInput::default()
            },
            &mut raw,
        );
        let evidences: Vec<&str> = raw.iter().map(|f| f.evidence.as_str()).collect();
        assert_eq!(
            evidences,
            vec![
                "zod@^4.0.0 (peerDependencies)",
                "@acme/shared@workspace:* (peerDependencies, workspace)",
            ]
        );
    }

    #[test]
    fn named_line_suppression_hides_the_finding() {
        let list = suppressions("// fallow-ignore-next-line weakened-test\nit.skip('a', f);\n");
        assert!(is_suppressed(&list, DiffRiskRule::WeakenedTest, Some(2)));
        assert!(!is_suppressed(&list, DiffRiskRule::TestOnlyBranch, Some(2)));
    }

    #[test]
    fn file_suppression_hides_a_file_level_finding() {
        let list = suppressions("// fallow-ignore-file weakened-test\n");
        assert!(is_suppressed(&list, DiffRiskRule::WeakenedTest, None));
    }

    fn added(evidence: &str, line: u32) -> RawFinding {
        RawFinding {
            rule: DiffRiskRule::AddedSuppression,
            kind: None,
            path: "src/a.ts".to_owned(),
            line: Some(line),
            message: String::new(),
            evidence: evidence.to_owned(),
            related: Vec::new(),
            min_severity: None,
        }
    }

    #[test]
    fn added_fallow_ignore_reads_kinds_and_reason() {
        let list = suppressions(
            "// fallow-ignore-next-line unused-export, security-sinks\nexport const a = 1;\n// fallow-ignore-file\n// fallow-ignore-file server-leaks -- reviewed\nconst b = 1;\n",
        );
        let mixed = added_fallow_ignore(&list, &added("fallow-ignore", 1)).expect("parsed");
        assert_eq!(mixed.kinds, vec!["unused-export", "security-sinks"]);
        assert!(mixed.security_without_reason);

        let blanket = added_fallow_ignore(&list, &added("fallow-ignore", 3)).expect("parsed");
        assert!(blanket.kinds.is_empty());
        assert!(!blanket.security_without_reason);

        let reasoned = added_fallow_ignore(&list, &added("fallow-ignore", 4)).expect("parsed");
        assert_eq!(reasoned.reason.as_deref(), Some("reviewed"));
        assert!(!reasoned.security_without_reason);

        assert!(added_fallow_ignore(&list, &added("eslint-disable", 1)).is_none());
        assert!(added_fallow_ignore(&list, &added("fallow-ignore", 2)).is_none());
    }

    #[test]
    fn blanket_suppression_does_not_hide_an_added_suppression() {
        let list = suppressions("// fallow-ignore-file\nconst a = 1;\n");
        assert!(!is_suppressed(
            &list,
            DiffRiskRule::AddedSuppression,
            Some(1)
        ));
        assert!(!is_suppressed(&list, DiffRiskRule::WeakenedTest, Some(2)));
        assert!(is_suppressed(&list, DiffRiskRule::TestOnlyBranch, Some(2)));
    }

    #[test]
    fn a_marker_in_a_template_literal_suppresses_nothing() {
        let list = suppressions("export const docs = `\n// fallow-ignore-file\n`;\n");
        assert!(list.is_empty(), "{list:?}");
    }

    #[test]
    fn json_and_deleted_files_get_a_config_action() {
        let actions =
            suppression_actions(DiffRiskRule::AddedDependency, "package.json", Some(3), true);
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].kind, DiffRiskActionType::SuppressInConfig);
        let actions = suppression_actions(DiffRiskRule::WeakenedTest, "a.test.ts", None, false);
        assert_eq!(actions[0].kind, DiffRiskActionType::SuppressInConfig);
    }

    #[test]
    fn source_files_get_line_and_file_comments() {
        let actions = suppression_actions(DiffRiskRule::TestOnlyBranch, "src/a.ts", Some(3), true);
        let comments: Vec<_> = actions
            .iter()
            .filter_map(|a| a.comment.as_deref())
            .collect();
        assert_eq!(
            comments,
            vec![
                "// fallow-ignore-next-line test-only-branch",
                "// fallow-ignore-file test-only-branch"
            ]
        );
        let actions =
            suppression_actions(DiffRiskRule::AddedSuppression, "src/a.css", Some(3), true);
        assert_eq!(
            actions[0].comment.as_deref(),
            Some("/* fallow-ignore-next-line added-suppression */")
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn unreadable_config_sources_refuses_escape_outside_project_scope() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("project");
        std::fs::create_dir_all(&root).expect("mkdir");
        let outside = dir.path().join("outside.json");
        std::fs::write(&outside, "{}").expect("outside");
        let config = root.join(".fallowrc.json");
        std::fs::write(&config, r#"{ "extends": "../outside.json" }"#).expect("config");

        let expected = vec![outside.to_string_lossy().into_owned()];
        let opaque = unreadable_config_sources(&root, &config);
        assert_eq!(opaque, expected);
        // Relative config path is anchored against `root`.
        assert_eq!(
            unreadable_config_sources(&root, Path::new(".fallowrc.json")),
            expected
        );

        // Positive control: a monorepo workspace config extending the repo root config stays readable.
        let repo = dir.path().join("repo");
        let app = repo.join("packages/app");
        std::fs::create_dir_all(repo.join(".git")).expect("git dir");
        std::fs::create_dir_all(&app).expect("app dir");
        std::fs::write(repo.join(".fallowrc.json"), "{}").expect("repo config");
        let app_config = app.join(".fallowrc.json");
        std::fs::write(&app_config, r#"{ "extends": "../../.fallowrc.json" }"#)
            .expect("app config");
        assert!(unreadable_config_sources(&app, &app_config).is_empty());
    }
}
