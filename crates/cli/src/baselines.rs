//! `fallow baselines prune`: remove the entries of the configured baselines
//! that match no current finding.
//!
//! One whole-project run feeds all three formats. The prune rules live in
//! `fallow_engine::baseline` and keep exactly the entries that `--baseline`
//! matches, so a pruned file hides the same findings and has no stale entry.
//! Prune never adds an entry, so it needs no growth gate. A file saved in another
//! mode than the run is refused, because the run cannot see its findings.

#![expect(
    clippy::print_stderr,
    reason = "the human report goes to stderr like the other baseline notes"
)]

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use fallow_config::OutputFormat;
use fallow_engine::baseline::{
    BaselineKind, BaselinePrune, BaselinePruneRefusal, PrunedEntry, TightenedEntry,
};
use fallow_output::BaselineMode;

use crate::combined::{CombinedOptions, CombinedResults, collect_combined_results};
use fallow_engine::shell_quote::shell_quote;

use crate::exit_codes::{exit_gate_failed, exit_invalid_input};
use crate::report;

/// The most removed keys that the human report lists for one file.
const HUMAN_REMOVED_KEY_LIMIT: usize = 10;

/// The baseline files that the prune reads, resolved against the root.
pub struct BaselineTargets {
    pub dead_code: Option<PathBuf>,
    pub health: Option<PathBuf>,
    pub dupes: Option<PathBuf>,
}

impl BaselineTargets {
    fn iter(&self) -> impl Iterator<Item = (BaselineKind, &Path)> {
        [
            (BaselineKind::DeadCode, self.dead_code.as_deref()),
            (BaselineKind::Health, self.health.as_deref()),
            (BaselineKind::Dupes, self.dupes.as_deref()),
        ]
        .into_iter()
        .filter_map(|(kind, path)| path.map(|path| (kind, path)))
    }
}

/// The files to prune: each flag wins over the config key of that kind, and
/// `--only` restricts the selection to the named kinds when non-empty.
pub fn prune_targets(
    root: &Path,
    keys: crate::config_baselines::BaselineConfigKeys<'_>,
    [dead_code, health, dupes]: [&Option<PathBuf>; 3],
    only: &[BaselineKind],
) -> BaselineTargets {
    let selected = |kind| only.is_empty() || only.contains(&kind);
    let target = |flag: &Option<PathBuf>, kind| {
        if !selected(kind) {
            return None;
        }
        flag.as_deref().map_or_else(
            || crate::config_baselines::configured_baseline(root, kind, keys),
            |flag| crate::resolve_audit_baseline_path(root, Some(flag), None),
        )
    };
    BaselineTargets {
        dead_code: target(dead_code, BaselineKind::DeadCode),
        health: target(health, BaselineKind::Health),
        dupes: target(dupes, BaselineKind::Dupes),
    }
}

/// Explicit CLI flags to preserve verbatim when rendering a rerun prune
/// command (without `--check`) from `--check` output.
pub struct PruneReplayFlags<'a> {
    pub root: Option<&'a Path>,
    pub config: Option<&'a Path>,
    pub allow_remote_extends: bool,
    pub no_production: bool,
    pub type_aware: Option<bool>,
    pub type_aware_projects: &'a [PathBuf],
    pub type_aware_require: Option<String>,
    pub dead_code_baseline: Option<&'a Path>,
    pub health_baseline: Option<&'a Path>,
    pub dupes_baseline: Option<&'a Path>,
    pub coverage: Option<&'a Path>,
    pub coverage_root: Option<&'a Path>,
}

/// The first flag or environment variable that would narrow the prune run.
pub fn narrowing_flag(cli: &crate::cli_args::Cli) -> Option<&'static str> {
    [
        (cli.changed_since.is_some(), "--changed-since"),
        (cli.workspace.is_some(), "--workspace"),
        (cli.changed_workspaces.is_some(), "--changed-workspaces"),
        (cli.diff_file.is_some(), "--diff-file"),
        (cli.diff_stdin, "--diff-stdin"),
        (
            std::env::var_os("FALLOW_DIFF_FILE").is_some_and(|value| !value.is_empty()),
            "FALLOW_DIFF_FILE",
        ),
    ]
    .into_iter()
    .find_map(|(present, flag)| present.then_some(flag))
}

pub struct BaselinesPruneOptions<'a> {
    pub root: &'a Path,
    pub config_path: &'a Option<PathBuf>,
    pub output: OutputFormat,
    pub json_style: crate::json_style::JsonStyle,
    pub no_cache: bool,
    pub threads: usize,
    pub quiet: bool,
    pub allow_remote_extends: bool,
    pub check: bool,
    pub only: Vec<BaselineKind>,
    pub targets: BaselineTargets,
    pub replay: PruneReplayFlags<'a>,
    /// The `--type-aware-require` flag of this command. The run uses it with
    /// the `--type-aware` and `--type-aware-project` flags in `replay`.
    pub type_aware_require: Option<fallow_config::TypeAwareRequire>,
    pub production: crate::cli_production::ProductionModes,
    /// The run of the command line. The analyses read their configs from it.
    pub run: &'a fallow_engine::resolved_run::ResolvedRun,
    /// The mode flags this command received, so the run uses them and a printed
    /// prune command repeats them. A mode from the config needs no flag.
    pub mode_flags: BaselineMode,
    pub coverage: Option<&'a Path>,
    pub coverage_root: Option<&'a Path>,
    pub regression_opts: crate::regression::RegressionOpts<'a>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    Pruned,
    WouldPrune,
    Unchanged,
    Refused,
    Error,
}

impl Status {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Pruned => "pruned",
            Self::WouldPrune => "would-prune",
            Self::Unchanged => "unchanged",
            Self::Refused => "refused",
            Self::Error => "error",
        }
    }
}

struct FileOutcome {
    kind: BaselineKind,
    path: PathBuf,
    status: Status,
    entries_before: usize,
    entries_after: usize,
    removed: Vec<PrunedEntry>,
    tightened: Vec<TightenedEntry>,
    content: Option<String>,
    reason: Option<String>,
    reason_code: Option<&'static str>,
    /// The mismatch of a `scope-mismatch` refusal, which has its own remedy.
    mismatch: Option<ScopeMismatch>,
    /// The type-aware modes of a dead-code file and of the run.
    type_aware: TypeAwareModes,
}

/// Whether the file and the run use type-aware analysis. Only a dead-code file
/// records the mode, so both are `false` for the other kinds.
#[derive(Default)]
struct TypeAwareModes {
    saved: bool,
    run: bool,
    /// The `--type-aware-project` flags of this command, for a printed command.
    project_flags: String,
}

impl TypeAwareModes {
    fn of(
        kind: BaselineKind,
        content: Option<&str>,
        results: &CombinedResults,
        opts: &BaselinesPruneOptions<'_>,
    ) -> Self {
        use fallow_types::semantic::SemanticAnalysisMode;
        if kind != BaselineKind::DeadCode {
            return Self::default();
        }
        // A version 4 file keeps the identity in its `dead_code` section.
        let saved = content
            .and_then(|content| serde_json::from_str::<serde_json::Value>(content).ok())
            .is_some_and(|value| {
                value["analysis_identity"]["mode"] == "type-aware"
                    || value["dead_code"]["analysis_identity"]["mode"] == "type-aware"
            });
        let run = results
            .check
            .as_ref()
            .and_then(|check| check.type_aware_meta.as_ref())
            .and_then(|meta| meta.identity.as_ref())
            .is_some_and(|identity| identity.mode == SemanticAnalysisMode::TypeAware);
        let mut project_flags = String::new();
        for project in opts.replay.type_aware_projects {
            append_path(&mut project_flags, "--type-aware-project", project);
        }
        Self {
            saved,
            run,
            project_flags,
        }
    }

    /// The flags that give a printed command a type-aware mode. `None` leaves
    /// the mode to the config.
    fn flags(&self, type_aware: Option<bool>) -> String {
        match type_aware {
            Some(true) => format!(" --type-aware{}", self.project_flags),
            Some(false) => " --no-type-aware".to_owned(),
            None => String::new(),
        }
    }
}

/// How the mode of a refused file differs from the run.
#[derive(Clone, Copy)]
struct ScopeMismatch {
    saved_only: BaselineMode,
    run_only: BaselineMode,
    run: BaselineMode,
}

impl ScopeMismatch {
    /// The mode of the file, which a prune must use to judge it.
    const fn saved(self) -> BaselineMode {
        self.run.minus(self.run_only).union(self.saved_only)
    }

    /// The mode the file must record before this run can prune it.
    const fn resave(self) -> BaselineMode {
        self.run.union(self.saved_only)
    }
}

/// Why one file could not be pruned.
enum PruneFailure {
    Refused(BaselinePruneRefusal),
    MissingAnalysis(&'static str),
    Unreadable(String),
}

pub fn run_baselines_prune(opts: &BaselinesPruneOptions<'_>) -> ExitCode {
    let filters = saved_issue_filters(opts).unwrap_or_default();
    let results = match collect_combined_results(&combined_options(opts), &filters) {
        Ok(results) => results,
        Err(code) => return code,
    };

    // Several kinds can share one version 4 file. Each prune then starts from
    // the content that the prune before it produced, and the last write holds
    // all changes.
    let mut pending: Vec<(PathBuf, String)> = Vec::new();
    let mut outcomes: Vec<FileOutcome> = opts
        .targets
        .iter()
        .map(|(kind, path)| {
            let content = match pending.iter().find(|(written, _)| written == path) {
                Some((_, content)) => Ok(content.clone()),
                None => fallow_engine::saved_file::read_saved_file(opts.root, path),
            };
            let pruned = match &content {
                Ok(content) => prune_one(kind, content, &results, opts),
                Err(error) => Err(PruneFailure::Unreadable(error.to_string())),
            };
            if let Ok(BaselinePrune {
                content: Some(new), ..
            }) = &pruned
            {
                pending.retain(|(written, _)| written != path);
                pending.push((path.to_path_buf(), new.clone()));
            }
            let mut outcome = outcome_for(
                kind,
                path.to_path_buf(),
                pruned,
                opts.check,
                run_mode(kind, &results, opts),
            );
            outcome.type_aware = TypeAwareModes::of(kind, content.as_deref().ok(), &results, opts);
            outcome
        })
        .collect();
    if !opts.check {
        for outcome in &mut outcomes {
            write_outcome(outcome, opts.root);
        }
    }

    let exit = exit_code(&outcomes, opts.check);
    if matches!(opts.output, OutputFormat::Json) {
        let code = report::emit_report_json(
            &prune_json(&outcomes, opts),
            "baselines prune",
            opts.json_style,
        );
        return if exit == ExitCode::SUCCESS {
            code
        } else {
            exit
        };
    }
    print_human(&outcomes, opts);
    exit
}

/// The issue-type filters of the save that wrote the dead-code file. A filtered
/// save records `issue-type-filter`, and the non-empty categories of the file
/// name its filters. The filters also select the opt-in rules and the
/// type-aware capabilities of a run, so the prune run repeats them and records
/// the same analysis identity as the save.
fn saved_issue_filters(opts: &BaselinesPruneOptions<'_>) -> Option<crate::check::IssueFilters> {
    let path = opts.targets.dead_code.as_deref()?;
    let content = fallow_engine::saved_file::read_saved_file(opts.root, path).ok()?;
    let filtered = fallow_engine::baseline::saved_scope_reasons(&content)
        .iter()
        .any(|reason| reason == fallow_output::ScopeReason::IssueTypeFilter.as_str());
    if !filtered {
        return None;
    }
    crate::check::IssueFilters::for_saved_categories(
        &fallow_engine::baseline::saved_finding_categories(&content),
    )
}

/// A quiet whole-project run of the analyses that the targets need. The
/// production modes come from the flag or the config, and
/// `workspaces.changedSince` stays off, so the run sees every finding that a
/// baseline saved in this mode can hold.
fn combined_options<'a>(opts: &'a BaselinesPruneOptions<'a>) -> CombinedOptions<'a> {
    CombinedOptions {
        root: opts.root,
        config_path: opts.config_path,
        output: opts.output,
        json_style: opts.json_style,
        no_cache: opts.no_cache,
        threads: opts.threads,
        quiet: true,
        allow_remote_extends: opts.allow_remote_extends,
        fail_on_issues: false,
        sarif_file: None,
        changed_since: None,
        no_package_baselines: true,
        churn_file: None,
        baseline: None,
        save_baseline: None,
        dupes_baseline: None,
        health_baseline: None,
        health_baseline_mode: fallow_engine::baseline::HealthBaselineMode::Count,
        health_baseline_mode_explicit: false,
        fail_on_stale_baseline: false,
        production: false,
        production_dead_code: Some(opts.production.dead_code),
        production_health: Some(opts.production.health),
        production_dupes: Some(opts.production.dupes),
        run: opts.run,
        workspace: None,
        changed_workspaces: None,
        group_by: None,
        type_aware: opts.replay.type_aware,
        type_aware_projects: opts.replay.type_aware_projects,
        type_aware_require: opts.type_aware_require,
        explain: false,
        explain_skipped: false,
        performance: false,
        summary: false,
        run_check: opts.targets.dead_code.is_some(),
        run_dupes: opts.targets.dupes.is_some(),
        run_health: opts.targets.health.is_some(),
        architecture: crate::check::ArchitectureSelection::All,
        dupes: crate::dupes::DupesOverrides::default(),
        score: false,
        trend: false,
        trend_from: None,
        save_snapshot: None,
        coverage: opts.coverage,
        coverage_root: opts.coverage_root,
        include_entry_exports: opts.mode_flags.include_entry_exports,
        show_cascade: false,
        fail_on_parse_error: false,
        scope: None,
        regression_opts: crate::regression::RegressionOpts {
            fail_on_regression: false,
            args: crate::regression::RegressionArgs::default(),
            regression_baseline_file: None,
            save_target: crate::regression::SaveRegressionTarget::None,
            scoped: true,
            quiet: true,
            output: opts.output,
            ..opts.regression_opts
        },
    }
}

fn prune_one(
    kind: BaselineKind,
    content: &str,
    results: &CombinedResults,
    opts: &BaselinesPruneOptions<'_>,
) -> Result<BaselinePrune, PruneFailure> {
    let root = opts.root;
    let pruned = match kind {
        BaselineKind::DeadCode => {
            let Some(check) = results.check.as_ref() else {
                return Err(PruneFailure::MissingAnalysis(
                    "the dead-code analysis did not run",
                ));
            };
            let identity = check
                .type_aware_meta
                .as_ref()
                .and_then(|meta| meta.identity.clone())
                .unwrap_or_default();
            if crate::check::type_aware_completeness_incomplete(check) {
                return Err(PruneFailure::MissingAnalysis(
                    "the type-aware analysis was not complete, and `typeAware.require` is `complete`",
                ));
            }
            fallow_engine::baseline::prune_dead_code_baseline(
                content,
                &check.results,
                root,
                &identity,
                BaselineMode {
                    production: check.config.production,
                    include_entry_exports: check.config.include_entry_exports,
                },
            )
        }
        BaselineKind::Dupes => {
            let Some(dupes) = results.dupes.as_ref() else {
                return Err(PruneFailure::MissingAnalysis(
                    "the duplication analysis did not run",
                ));
            };
            let config = &dupes.config.duplicates;
            fallow_engine::baseline::saved_file::check_v4_settings(
                content,
                kind,
                fallow_engine::baseline::upgrade::duplication_mode(config.mode),
                &fallow_engine::baseline::upgrade::duplication_thresholds(config),
            )
            .map_err(PruneFailure::Refused)?;
            fallow_engine::baseline::prune_dupes_baseline(
                content,
                &dupes.report,
                opts.production.dupes,
            )
        }
        BaselineKind::Health => {
            let Some(health) = results.health.as_ref() else {
                return Err(PruneFailure::MissingAnalysis(
                    "the health analysis did not run",
                ));
            };
            // The run uses the health settings of the config.
            let config = fallow_engine::project_config::load_config_file(
                root,
                opts.config_path.as_deref(),
                fallow_engine::project_config::ConfigFileOptions::new(
                    opts.allow_remote_extends,
                    &fallow_config::EnvSnapshot::capture(),
                ),
            )
            .map_err(|_| PruneFailure::MissingAnalysis("the config could not be loaded"))?;
            fallow_engine::baseline::saved_file::check_v4_settings(
                content,
                kind,
                "identity",
                &fallow_engine::baseline::upgrade::health_thresholds(&config.config.health),
            )
            .map_err(PruneFailure::Refused)?;
            let findings: Vec<_> = health
                .report
                .findings
                .iter()
                .map(|finding| finding.violation.clone())
                .collect();
            fallow_engine::baseline::prune_health_baseline(
                content,
                &findings,
                root,
                opts.production.health,
            )
        }
    };
    pruned.map_err(PruneFailure::Refused)
}

/// The mode this run analyzed one baseline kind in.
fn run_mode(
    kind: BaselineKind,
    results: &CombinedResults,
    opts: &BaselinesPruneOptions<'_>,
) -> BaselineMode {
    match kind {
        BaselineKind::DeadCode => results.check.as_ref().map_or_else(
            || BaselineMode {
                production: opts.production.dead_code,
                include_entry_exports: opts.mode_flags.include_entry_exports,
            },
            |check| BaselineMode {
                production: check.config.production,
                include_entry_exports: check.config.include_entry_exports,
            },
        ),
        BaselineKind::Health => BaselineMode {
            production: opts.production.health,
            include_entry_exports: false,
        },
        BaselineKind::Dupes => BaselineMode {
            production: opts.production.dupes,
            include_entry_exports: false,
        },
    }
}

fn outcome_for(
    kind: BaselineKind,
    path: PathBuf,
    pruned: Result<BaselinePrune, PruneFailure>,
    check: bool,
    run: BaselineMode,
) -> FileOutcome {
    match pruned {
        Ok(pruned) => {
            let status = if pruned.removed.is_empty() && pruned.tightened.is_empty() {
                Status::Unchanged
            } else if check {
                Status::WouldPrune
            } else {
                Status::Pruned
            };
            FileOutcome {
                kind,
                path,
                status,
                entries_before: pruned.entries_before,
                entries_after: pruned.entries_after,
                removed: pruned.removed,
                tightened: pruned.tightened,
                content: pruned.content,
                reason: None,
                reason_code: None,
                mismatch: None,
                type_aware: TypeAwareModes::default(),
            }
        }
        Err(failure) => {
            let mismatch = match &failure {
                PruneFailure::Refused(BaselinePruneRefusal::ScopeMismatch {
                    saved_only,
                    run_only,
                }) => Some(ScopeMismatch {
                    saved_only: *saved_only,
                    run_only: *run_only,
                    run,
                }),
                _ => None,
            };
            let (status, reason, reason_code) = match failure {
                PruneFailure::Refused(refusal) => {
                    (Status::Refused, refusal.reason(), Some(refusal.code()))
                }
                PruneFailure::MissingAnalysis(reason) => (Status::Error, reason.to_owned(), None),
                PruneFailure::Unreadable(error) => (
                    Status::Error,
                    format!("cannot read the file ({error})"),
                    None,
                ),
            };
            FileOutcome {
                kind,
                path,
                status,
                entries_before: 0,
                entries_after: 0,
                removed: Vec::new(),
                tightened: Vec::new(),
                content: None,
                reason: Some(reason),
                reason_code,
                mismatch,
                type_aware: TypeAwareModes::default(),
            }
        }
    }
}

/// Write a pruned file through a temporary file in the same directory and a
/// rename, so a reader never sees a half-written baseline.
fn write_outcome(outcome: &mut FileOutcome, root: &Path) {
    if outcome.status != Status::Pruned {
        return;
    }
    let Some(content) = outcome.content.take() else {
        return;
    };
    let written = check_write_inside_root(&outcome.path, root)
        .and_then(|()| write_atomically(&outcome.path, content.as_bytes()));
    if let Err(error) = written {
        outcome.status = Status::Error;
        outcome.reason = Some(format!(
            "failed to write {}: {error}",
            display_path(&outcome.path, root)
        ));
    }
}

/// A baseline path below `root`, such as the value of a config key, must have
/// a parent directory that resolves inside `root`, so the temporary file and
/// the rename stay inside the project. A path outside `root` comes from a CLI
/// flag, and the user chose it, so it is not checked.
fn check_write_inside_root(path: &Path, root: &Path) -> Result<(), String> {
    let normalized = fallow_io::path_guard::lexically_normalized(path);
    let normalized_root = fallow_io::path_guard::lexically_normalized(root);
    if !normalized.starts_with(&normalized_root) {
        return Ok(());
    }
    let parent = normalized
        .parent()
        .ok_or_else(|| "the path has no parent directory".to_owned())?;
    if fallow_io::read_guard::is_inside_root(root, parent) {
        Ok(())
    } else {
        Err("its directory resolves to a location outside the project root".to_owned())
    }
}

fn write_atomically(path: &Path, contents: &[u8]) -> Result<(), String> {
    // A rename would replace the link itself with a regular file. A save
    // refuses a symbolic link too.
    if std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err("the path is a symbolic link".to_owned());
    }
    let file_name = path
        .file_name()
        .ok_or_else(|| "the path has no file name".to_owned())?
        .to_string_lossy();
    let temp = path.with_file_name(format!(
        ".{file_name}.fallow-prune-{}.tmp",
        std::process::id()
    ));
    fallow_engine::write_guard::write_file(
        &temp,
        contents,
        fallow_engine::write_guard::WriteTarget::Path,
    )
    .and_then(|()| {
        std::fs::rename(&temp, path).map_err(fallow_engine::write_guard::WriteFailure::File)
    })
    .map_err(|error| {
        let _ = std::fs::remove_file(&temp);
        error.to_string()
    })
}

fn exit_code(outcomes: &[FileOutcome], check: bool) -> ExitCode {
    if outcomes
        .iter()
        .any(|outcome| matches!(outcome.status, Status::Refused | Status::Error))
    {
        return exit_invalid_input();
    }
    if check
        && outcomes
            .iter()
            .any(|outcome| outcome.status == Status::WouldPrune)
    {
        return exit_gate_failed();
    }
    ExitCode::SUCCESS
}

fn display_path(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn append_path(command: &mut String, flag: &str, path: &Path) {
    let path = path.to_string_lossy();
    command.push(' ');
    command.push_str(flag);
    command.push(if path.starts_with('-') { '=' } else { ' ' });
    command.push_str(&shell_quote(&path));
}

/// The command that saves this file again. It keeps the mode of the run, so
/// the new file records the mode that this prune compared in.
fn save_command(outcome: &FileOutcome, root: &Path, mode: BaselineMode) -> String {
    let mut command = format!(
        "fallow {}{}{}",
        outcome.kind.as_str(),
        mode.flags(),
        outcome
            .type_aware
            .flags(outcome.type_aware.run.then_some(true))
    );
    append_path(
        &mut command,
        "--save-baseline",
        Path::new(&display_path(&outcome.path, root)),
    );
    command
}

/// The command that prunes one refused file in the mode that the file records.
fn prune_in_saved_mode(
    outcome: &FileOutcome,
    root: &Path,
    saved: BaselineMode,
    type_aware: Option<bool>,
) -> String {
    let mut command = format!(
        "fallow baselines prune{}{} --only {}",
        saved.flags(),
        outcome.type_aware.flags(type_aware),
        outcome.kind.as_str()
    );
    append_path(
        &mut command,
        &format!("--{}-baseline", outcome.kind.as_str()),
        Path::new(&display_path(&outcome.path, root)),
    );
    command
}

/// The command that repeats this prune invocation without `--check`, preserving
/// project scope, mode flags, `--only` selectors, explicit baseline paths, and
/// health coverage inputs verbatim.
fn rerun_prune_command(opts: &BaselinesPruneOptions<'_>) -> String {
    use std::fmt::Write as _;

    let replay = &opts.replay;
    let mut command = "fallow baselines prune".to_owned();
    if let Some(root) = replay.root {
        append_path(&mut command, "--root", root);
    }
    if let Some(config) = replay.config {
        append_path(&mut command, "--config", config);
    }
    if replay.allow_remote_extends {
        command.push_str(" --allow-remote-extends");
    }
    command.push_str(opts.mode_flags.flags());
    if replay.no_production {
        command.push_str(" --no-production");
    }
    if let Some(type_aware) = replay.type_aware {
        command.push_str(if type_aware {
            " --type-aware"
        } else {
            " --no-type-aware"
        });
    }
    if let Some(require) = replay.type_aware_require.as_deref() {
        let _ = write!(command, " --type-aware-require {require}");
    }
    for project in replay.type_aware_projects {
        append_path(&mut command, "--type-aware-project", project);
    }
    for kind in &opts.only {
        let _ = write!(command, " --only {}", kind.as_str());
    }
    for (flag, path) in [
        ("--dead-code-baseline", replay.dead_code_baseline),
        ("--health-baseline", replay.health_baseline),
        ("--dupes-baseline", replay.dupes_baseline),
        ("--coverage", replay.coverage),
        ("--coverage-root", replay.coverage_root),
    ] {
        if let Some(path) = path {
            append_path(&mut command, flag, path);
        }
    }
    command
}

/// The remedy of a `scope-mismatch` refusal. The run can prune the file when it
/// adds the mode that the file records. A file without the record of a mode that
/// the run uses must first be saved again, and a person must review that save,
/// because it can record findings that the file did not hold.
fn mismatch_remedy(outcome: &FileOutcome, root: &Path, mismatch: ScopeMismatch) -> MismatchRemedy {
    if mismatch.run_only.is_empty() {
        MismatchRemedy::Prune(prune_in_saved_mode(
            outcome,
            root,
            mismatch.saved(),
            outcome.type_aware.run.then_some(true),
        ))
    } else {
        MismatchRemedy::Save(save_command(outcome, root, mismatch.resave()))
    }
}

/// The prune command for a dead-code file that a run in the other type-aware
/// mode refused. A save in the mode of the run would replace the mode of the
/// file, so the remedy prunes the file in its own mode.
fn type_aware_prune_remedy(
    outcome: &FileOutcome,
    root: &Path,
    mode: BaselineMode,
) -> Option<String> {
    let modes = &outcome.type_aware;
    if outcome.reason_code != Some("incompatible-identity") || modes.saved == modes.run {
        return None;
    }
    Some(prune_in_saved_mode(outcome, root, mode, Some(modes.saved)))
}

enum MismatchRemedy {
    Prune(String),
    Save(String),
}

fn resave_description(mode: BaselineMode) -> String {
    match (mode.production, mode.include_entry_exports) {
        (true, false) => {
            "Save this baseline again in production mode, after a review of its findings".to_owned()
        }
        _ => format!(
            "Save this baseline again with{}, after a review of its findings",
            mode.flags()
        ),
    }
}

fn prune_json(outcomes: &[FileOutcome], opts: &BaselinesPruneOptions<'_>) -> serde_json::Value {
    let root = opts.root;
    let files: Vec<serde_json::Value> = outcomes
        .iter()
        .map(|outcome| {
            let removed: Vec<serde_json::Value> = outcome
                .removed
                .iter()
                .map(|entry| {
                    serde_json::json!({
                        "category": entry.category,
                        "key": entry.key,
                        "count": entry.count,
                    })
                })
                .collect();
            let tightened: Vec<serde_json::Value> = outcome
                .tightened
                .iter()
                .map(|entry| {
                    serde_json::json!({
                        "key": entry.key,
                        "from": entry.from,
                        "to": entry.to,
                        "count": entry.count,
                    })
                })
                .collect();
            let failed = matches!(outcome.status, Status::Refused | Status::Error);
            serde_json::json!({
                "kind": outcome.kind.as_str(),
                "path": display_path(&outcome.path, root),
                "status": outcome.status.as_str(),
                "entries_before": outcome.entries_before,
                "entries_after": outcome.entries_after,
                "removed": removed,
                "tightened": tightened,
                "reason_code": outcome.reason_code,
                "reason": outcome.reason.as_deref().filter(|_| failed),
            })
        })
        .collect();
    serde_json::json!({
        "kind": "baselines-prune",
        "schema_version": 1,
        "check": opts.check,
        "files": files,
        "actions": prune_actions(outcomes, opts),
    })
}

fn prune_actions(
    outcomes: &[FileOutcome],
    opts: &BaselinesPruneOptions<'_>,
) -> Vec<serde_json::Value> {
    let (check, root, mode_flags) = (opts.check, opts.root, opts.mode_flags);
    let mut actions = Vec::new();
    let written: Vec<String> = outcomes
        .iter()
        .filter(|outcome| outcome.status == Status::Pruned)
        .map(|outcome| display_path(&outcome.path, root))
        .collect();
    if !written.is_empty() {
        actions.push(serde_json::json!({
            "type": "stage-baselines",
            "auto_fixable": false,
            "description": "Stage the pruned baseline files and commit them with the change that fixed the findings",
            "paths": written,
            "command": format!(
                "git add -- {}",
                written
                    .iter()
                    .map(|path| shell_quote(path))
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
        }));
    }
    if check
        && outcomes
            .iter()
            .any(|outcome| outcome.status == Status::WouldPrune)
    {
        let has_removed = outcomes
            .iter()
            .any(|outcome| outcome.status == Status::WouldPrune && !outcome.removed.is_empty());
        let has_tightened = outcomes
            .iter()
            .any(|outcome| outcome.status == Status::WouldPrune && !outcome.tightened.is_empty());
        let description = match (has_removed, has_tightened) {
            (true, true) => {
                "Remove stale entries and tighten downgraded severity buckets in the baseline files"
            }
            (false, true) => "Tighten downgraded severity buckets in the baseline files",
            _ => "Remove the baseline entries that match no current finding",
        };
        actions.push(serde_json::json!({
            "type": "prune-baselines",
            "auto_fixable": true,
            "description": description,
            "command": rerun_prune_command(opts),
        }));
    }
    for outcome in outcomes
        .iter()
        .filter(|outcome| outcome.status == Status::Refused)
    {
        if let Some(mismatch) = outcome.mismatch {
            let path = display_path(&outcome.path, root);
            actions.push(match mismatch_remedy(outcome, root, mismatch) {
                MismatchRemedy::Prune(command) => serde_json::json!({
                    "type": "prune-baselines",
                    "auto_fixable": false,
                    "description": "Prune this baseline in the mode that it was saved in",
                    "path": path,
                    "command": command,
                }),
                MismatchRemedy::Save(command) => serde_json::json!({
                    "type": "resave-baseline",
                    "auto_fixable": false,
                    "description": resave_description(mismatch.resave()),
                    "path": path,
                    "command": command,
                }),
            });
            continue;
        }
        if let Some(command) = type_aware_prune_remedy(outcome, root, mode_flags) {
            actions.push(serde_json::json!({
                "type": "prune-baselines",
                "auto_fixable": false,
                "description": "Prune this baseline in the type-aware mode that it was saved in",
                "path": display_path(&outcome.path, root),
                "command": command,
            }));
            continue;
        }
        actions.push(serde_json::json!({
            "type": "resave-baseline",
            "auto_fixable": false,
            "description": "Save this baseline again with the current key form, after a review of its findings",
            "path": display_path(&outcome.path, root),
            "command": save_command(outcome, root, mode_flags),
        }));
    }
    actions
}

/// Print the report. `--quiet` keeps only the skipped and failed files, so a
/// run that exits 2 always says why.
fn print_human(outcomes: &[FileOutcome], opts: &BaselinesPruneOptions<'_>) {
    let (check, root, quiet) = (opts.check, opts.root, opts.quiet);
    for outcome in outcomes {
        if quiet && !matches!(outcome.status, Status::Refused | Status::Error) {
            continue;
        }
        let path = display_path(&outcome.path, root);
        let kind = outcome.kind.as_str();
        match outcome.status {
            Status::Unchanged => eprintln!(
                "{kind} baseline {path}: nothing to prune ({} {})",
                outcome.entries_before,
                entry_noun(outcome.entries_before)
            ),
            Status::Pruned | Status::WouldPrune => {
                print_pruned_outcome(outcome, kind, &path);
            }
            Status::Refused => {
                let remedy = match outcome.mismatch {
                    Some(mismatch) => match mismatch_remedy(outcome, root, mismatch) {
                        MismatchRemedy::Prune(command) => format!("Run: {command}"),
                        MismatchRemedy::Save(command) => {
                            format!("Review the findings, then save it again with: {command}")
                        }
                    },
                    None => type_aware_prune_remedy(outcome, root, opts.mode_flags).map_or_else(
                        || {
                            format!(
                                "Save it again with: {}",
                                save_command(outcome, root, opts.mode_flags)
                            )
                        },
                        |command| format!("Run: {command}"),
                    ),
                };
                eprintln!(
                    "Skipped the {kind} baseline {path}: {}. {remedy}",
                    outcome.reason.as_deref().unwrap_or_default(),
                );
            }
            Status::Error => eprintln!(
                "Error: {kind} baseline {path}: {}. To save it: {}",
                outcome.reason.as_deref().unwrap_or_default(),
                save_command(outcome, root, opts.mode_flags)
            ),
        }
    }
    if check
        && !quiet
        && outcomes
            .iter()
            .any(|outcome| outcome.status == Status::WouldPrune)
    {
        let has_removed = outcomes
            .iter()
            .any(|outcome| outcome.status == Status::WouldPrune && !outcome.removed.is_empty());
        let has_tightened = outcomes
            .iter()
            .any(|outcome| outcome.status == Status::WouldPrune && !outcome.tightened.is_empty());
        let action = match (has_removed, has_tightened) {
            (true, true) => "update",
            (false, true) => "tighten",
            _ => "remove",
        };
        eprintln!(
            "Run `{}` to {action} these entries.",
            rerun_prune_command(opts)
        );
    }
}

fn print_pruned_outcome(outcome: &FileOutcome, kind: &str, path: &str) {
    let removed: usize = outcome.removed.iter().map(|entry| entry.count).sum();
    let tightened: usize = outcome.tightened.iter().map(|entry| entry.count).sum();
    let applied = outcome.status == Status::Pruned;
    match (removed > 0, tightened > 0) {
        (true, false) => {
            let verb = if applied { "Pruned" } else { "Would prune" };
            eprintln!(
                "{verb} {removed} {} from the {kind} baseline {path} ({} -> {})",
                entry_noun(removed),
                outcome.entries_before,
                outcome.entries_after
            );
        }
        (false, true) => {
            let verb = if applied {
                "Tightened"
            } else {
                "Would tighten"
            };
            eprintln!(
                "{verb} {tightened} {} in the {kind} baseline {path} ({} {})",
                entry_noun(tightened),
                outcome.entries_before,
                entry_noun(outcome.entries_before)
            );
        }
        _ => {
            let verb = if applied { "Pruned" } else { "Would prune" };
            let tighten_verb = if applied { "tightened" } else { "tighten" };
            eprintln!(
                "{verb} {removed} {} and {tighten_verb} {tightened} {} in the {kind} baseline {path} ({} -> {})",
                entry_noun(removed),
                entry_noun(tightened),
                outcome.entries_before,
                outcome.entries_after
            );
        }
    }
    print_removed(&outcome.removed);
    print_tightened(&outcome.tightened);
}

fn print_removed(removed: &[PrunedEntry]) {
    for entry in removed.iter().take(HUMAN_REMOVED_KEY_LIMIT) {
        let count = if entry.count > 1 {
            format!(" (x{})", entry.count)
        } else {
            String::new()
        };
        eprintln!(
            "  {}: {}{count}",
            entry.category,
            entry.key.replace('\0', "#")
        );
    }
    if removed.len() > HUMAN_REMOVED_KEY_LIMIT {
        eprintln!(
            "  ... and {} more (use --format json for the full list)",
            removed.len() - HUMAN_REMOVED_KEY_LIMIT
        );
    }
}

fn print_tightened(tightened: &[TightenedEntry]) {
    for entry in tightened.iter().take(HUMAN_REMOVED_KEY_LIMIT) {
        let count = if entry.count > 1 {
            format!(" (x{})", entry.count)
        } else {
            String::new()
        };
        eprintln!(
            "  {}: {} -> {}{count}",
            entry.key.replace('\0', "#"),
            entry.from,
            entry.to
        );
    }
    if tightened.len() > HUMAN_REMOVED_KEY_LIMIT {
        eprintln!(
            "  ... and {} more (use --format json for the full list)",
            tightened.len() - HUMAN_REMOVED_KEY_LIMIT
        );
    }
}

const fn entry_noun(count: usize) -> &'static str {
    if count == 1 { "entry" } else { "entries" }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pruned(path: PathBuf) -> FileOutcome {
        FileOutcome {
            kind: BaselineKind::Dupes,
            path,
            status: Status::Pruned,
            entries_before: 1,
            entries_after: 0,
            removed: Vec::new(),
            tightened: Vec::new(),
            content: Some("{}".to_owned()),
            reason: None,
            reason_code: None,
            mismatch: None,
            type_aware: TypeAwareModes::default(),
        }
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_prune_write_through_a_directory_link_out_of_the_root_is_refused() {
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("dupes.json"), "old").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        std::os::unix::fs::symlink(outside.path(), root.join("baselines")).unwrap();

        let mut outcome = pruned(root.join("baselines/dupes.json"));
        write_outcome(&mut outcome, &root);
        assert_eq!(outcome.status, Status::Error);
        assert_eq!(
            std::fs::read_to_string(outside.path().join("dupes.json")).unwrap(),
            "old"
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_prune_write_inside_the_root_and_a_flag_path_outside_it_succeed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        std::fs::create_dir(root.join("baselines")).unwrap();
        std::fs::write(root.join("baselines/dupes.json"), "old").unwrap();
        let mut outcome = pruned(root.join("baselines/dupes.json"));
        write_outcome(&mut outcome, &root);
        assert_eq!(outcome.status, Status::Pruned);

        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("dupes.json"), "old").unwrap();
        let mut outcome = pruned(outside.path().join("dupes.json"));
        write_outcome(&mut outcome, &root);
        assert_eq!(outcome.status, Status::Pruned);
    }
}
