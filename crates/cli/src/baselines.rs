//! `fallow config baselines prune`: remove the entries of the configured baselines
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

use crate::combined::CombinedFlags;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use fallow_config::OutputFormat;
use fallow_engine::baseline::{
    BaselineKind, BaselinePrune, BaselinePruneRefusal, PrunedEntry, TightenedEntry,
};
use fallow_output::{
    BaselineMode, BaselinePruneAction, BaselinePruneActionType, BaselinePruneFile,
    BaselinePruneStatus as Status, BaselineRemovedEntry, BaselineTightenedEntry,
    BaselinesPruneOutput,
};

use crate::combined::{CombinedOptions, CombinedResults, collect_combined_results};
use fallow_engine::shell_quote::shell_quote;

use crate::report;
use fallow_output::exit_code::{EXIT_GATE_FAILED, EXIT_INVALID_INPUT, EXIT_OK};

/// The most removed keys that the human report lists for one file.
const HUMAN_REMOVED_KEY_LIMIT: usize = 10;

/// The baseline files that the prune reads, resolved against the root.
pub struct BaselineTargets {
    pub dead_code: Option<PathBuf>,
    pub health: Option<PathBuf>,
    pub duplication: Option<PathBuf>,
}

impl BaselineTargets {
    fn iter(&self) -> impl Iterator<Item = (BaselineKind, &Path)> {
        [
            (BaselineKind::DeadCode, self.dead_code.as_deref()),
            (BaselineKind::Health, self.health.as_deref()),
            (BaselineKind::Duplication, self.duplication.as_deref()),
        ]
        .into_iter()
        .filter_map(|(kind, path)| path.map(|path| (kind, path)))
    }
}

/// The files to prune: each flag wins over the config key of that kind, and
/// `--only-analyses` restricts the selection to the named kinds when non-empty.
pub fn prune_targets(
    root: &Path,
    keys: crate::config_baselines::BaselineConfigKeys<'_>,
    [dead_code, health, duplication]: [&Option<PathBuf>; 3],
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
        duplication: target(duplication, BaselineKind::Duplication),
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
    pub duplication_baseline: Option<&'a Path>,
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

fallow_types::flag_set! {
    /// Flags for [`BaselinesPruneOptions`].
    pub(crate) struct BaselinesPruneFlags {
        NO_CACHE,
        QUIET,
        ALLOW_REMOTE_EXTENDS,
        CHECK,
    }
}

pub struct BaselinesPruneOptions<'a> {
    pub root: &'a Path,
    pub config_path: &'a Option<PathBuf>,
    pub output: OutputFormat,
    pub json_style: crate::json_style::JsonStyle,
    /// Flags for this request.
    pub(crate) flags: BaselinesPruneFlags,
    pub threads: usize,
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
        let saved = content
            .and_then(|content| serde_json::from_str::<serde_json::Value>(content).ok())
            .is_some_and(|value| value["dead_code"]["analysis_identity"]["mode"] == "type-aware");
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
            Some(true) => {
                let external_code = if fallow_type_aware::external_code_permitted() {
                    " --type-aware-run-external-code"
                } else {
                    ""
                };
                format!(" --type-aware{external_code}{}", self.project_flags)
            }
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
    let filters = saved_finding_filters(opts).unwrap_or_default();
    let options = combined_options(opts);
    let reads_type_aware = options.flags.contains(CombinedFlags::RUN_CHECK)
        || options.flags.contains(CombinedFlags::RUN_HEALTH);
    if let Err(message) = crate::check::validate_external_code_reader(reads_type_aware) {
        return crate::error::emit_input_error(&message, opts.output);
    }
    let results = match collect_combined_results(&options, &filters) {
        Ok(results) => results,
        Err(code) => return code,
    };

    let mut staged = std::collections::BTreeMap::new();
    let mut outcomes: Vec<FileOutcome> = opts
        .targets
        .iter()
        .map(|(kind, path)| {
            let key = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            let content = staged.get(&key).cloned().map_or_else(
                || fallow_engine::saved_file::read_saved_file(opts.root, path),
                Ok,
            );
            let pruned = match &content {
                Ok(content) => prune_one(kind, content, &results, opts),
                Err(error) => Err(PruneFailure::Unreadable(error.to_string())),
            };
            let mut outcome = outcome_for(
                kind,
                path.to_path_buf(),
                pruned,
                opts.flags.contains(BaselinesPruneFlags::CHECK),
                run_mode(kind, &results, opts),
            );
            outcome.reason = outcome.reason.map(|reason| {
                fallow_engine::baseline::BaselineFile::with_migration_path(
                    &reason,
                    path,
                    opts.root,
                    opts.config_path.as_deref(),
                )
            });
            outcome.type_aware = TypeAwareModes::of(kind, content.as_deref().ok(), &results, opts);
            if let Some(content) = &outcome.content {
                staged.insert(key, content.clone());
            }
            outcome
        })
        .collect();
    if !opts.flags.contains(BaselinesPruneFlags::CHECK) {
        let mut failures = std::collections::BTreeMap::new();
        for outcome in outcomes.iter_mut().rev() {
            let key = dunce::canonicalize(&outcome.path).unwrap_or_else(|_| outcome.path.clone());
            if outcome.status != Status::Pruned {
                continue;
            }
            if staged.remove(&key).is_some() {
                write_outcome(outcome, opts.root);
                if outcome.status == Status::Error {
                    failures.insert(key, outcome.reason.clone());
                }
            } else if let Some(reason) = failures.get(&key) {
                outcome.status = Status::Error;
                outcome.reason.clone_from(reason);
            }
        }
    }

    let exit = exit_code(&outcomes, opts.flags.contains(BaselinesPruneFlags::CHECK));
    if matches!(opts.output, OutputFormat::Json) {
        let report = prune_report(&outcomes, opts);
        return report::emit_kind_json(&report, "baselines-prune", opts.json_style, exit);
    }
    print_human(&outcomes, opts);
    ExitCode::from(exit)
}

/// The rule filters of the save that wrote the dead-code file. A filtered
/// save records `rule-filter`, and the non-empty categories of the file
/// name its filters. The filters also select the opt-in rules and the
/// type-aware capabilities of a run, so the prune run repeats them and records
/// the same analysis identity as the save.
fn saved_finding_filters(opts: &BaselinesPruneOptions<'_>) -> Option<crate::check::FindingFilters> {
    let path = opts.targets.dead_code.as_deref()?;
    let content = fallow_engine::saved_file::read_saved_file(opts.root, path).ok()?;
    let filtered = fallow_engine::baseline::saved_scope_reasons(&content)
        .iter()
        .any(|reason| reason == fallow_output::ScopeReason::RuleFilter.as_str());
    if !filtered {
        return None;
    }
    crate::check::FindingFilters::for_saved_categories(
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
        flags: fallow_types::flag_set!(CombinedFlags {
            NO_CACHE: opts.flags.contains(BaselinesPruneFlags::NO_CACHE),
            QUIET: true,
            ALLOW_REMOTE_EXTENDS: opts
                .flags
                .contains(BaselinesPruneFlags::ALLOW_REMOTE_EXTENDS),
            NO_PACKAGE_BASELINES: true,
            RUN_CHECK: opts.targets.dead_code.is_some(),
            RUN_DUPLICATION: opts.targets.duplication.is_some(),
            RUN_HEALTH: opts.targets.health.is_some(),
            INCLUDE_ENTRY_EXPORTS: opts.mode_flags.include_entry_exports,
        }),
        threads: opts.threads,
        sarif_file: None,
        changed_since: None,
        baseline: None,
        save_baseline: None,
        duplication_baseline: None,
        health_baseline: None,
        health_baseline_mode: fallow_engine::baseline::HealthBaselineMode::Identity,
        production_dead_code: Some(opts.production.dead_code),
        production_health: Some(opts.production.health),
        production_duplication: Some(opts.production.duplication),
        run: opts.run,
        workspace: None,
        changed_workspaces: None,
        group_by: None,
        type_aware: opts.replay.type_aware,
        type_aware_projects: opts.replay.type_aware_projects,
        type_aware_require: opts.type_aware_require,
        architecture: crate::check::ArchitectureSelection::All,
        coverage: opts.coverage,
        coverage_root: opts.coverage_root,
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
                    production: check.config.production(),
                    include_entry_exports: check.config.include_entry_exports(),
                },
            )
        }
        BaselineKind::Duplication => {
            let Some(duplication) = results.duplication.as_ref() else {
                return Err(PruneFailure::MissingAnalysis(
                    "the duplication analysis did not run",
                ));
            };
            fallow_engine::baseline::prune_duplication_baseline(
                content,
                &duplication.report,
                &fallow_engine::baseline::BaselineSettings::duplication(
                    &duplication.config.duplication,
                    opts.production.duplication,
                ),
            )
        }
        BaselineKind::Health => {
            let Some(health) = results.health.as_ref() else {
                return Err(PruneFailure::MissingAnalysis(
                    "the health analysis did not run",
                ));
            };
            let findings: Vec<_> = health
                .report
                .findings
                .iter()
                .map(|finding| finding.with_measured_crap(finding.audit_measured_crap))
                .collect();
            fallow_engine::baseline::prune_health_baseline(
                content,
                &findings,
                root,
                &fallow_engine::baseline::BaselineSettings::health(
                    &health.config.health,
                    fallow_engine::health::HealthThresholdOverrides::default(),
                    opts.production.health,
                    &health
                        .type_aware_meta
                        .as_ref()
                        .and_then(|meta| meta.identity.clone())
                        .unwrap_or_default(),
                ),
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
                production: check.config.production(),
                include_entry_exports: check.config.include_entry_exports(),
            },
        ),
        BaselineKind::Health => BaselineMode {
            production: opts.production.health,
            include_entry_exports: false,
        },
        BaselineKind::Duplication => BaselineMode {
            production: opts.production.duplication,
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
            let status = if pruned.content.is_none() {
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

fn exit_code(outcomes: &[FileOutcome], check: bool) -> u8 {
    if outcomes
        .iter()
        .any(|outcome| matches!(outcome.status, Status::Refused | Status::Error))
    {
        return EXIT_INVALID_INPUT;
    }
    if !crate::gates::report_only()
        && check
        && outcomes
            .iter()
            .any(|outcome| outcome.status == Status::WouldPrune)
    {
        return EXIT_GATE_FAILED;
    }
    EXIT_OK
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
        "fallow config baselines prune{}{} --only-analyses {}",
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
/// project scope, mode flags, `--only-analyses` selectors, explicit baseline paths, and
/// health coverage inputs verbatim.
fn rerun_prune_command(opts: &BaselinesPruneOptions<'_>) -> String {
    use std::fmt::Write as _;

    let replay = &opts.replay;
    let mut command = "fallow config baselines prune".to_owned();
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
    if fallow_type_aware::external_code_permitted() {
        command.push_str(" --type-aware-run-external-code");
    }
    for project in replay.type_aware_projects {
        append_path(&mut command, "--type-aware-project", project);
    }
    for kind in &opts.only {
        let _ = write!(command, " --only-analyses {}", kind.as_str());
    }
    for (flag, path) in [
        ("--dead-code-baseline", replay.dead_code_baseline),
        ("--health-baseline", replay.health_baseline),
        ("--duplication-baseline", replay.duplication_baseline),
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

fn prune_report(
    outcomes: &[FileOutcome],
    opts: &BaselinesPruneOptions<'_>,
) -> BaselinesPruneOutput {
    let files = outcomes
        .iter()
        .map(|outcome| {
            let failed = matches!(outcome.status, Status::Refused | Status::Error);
            BaselinePruneFile {
                kind: outcome.kind.as_str(),
                path: display_path(&outcome.path, opts.root),
                status: outcome.status,
                entries_before: outcome.entries_before,
                entries_after: outcome.entries_after,
                removed: outcome
                    .removed
                    .iter()
                    .map(|entry| BaselineRemovedEntry {
                        category: entry.category.clone(),
                        key: entry.key.clone(),
                        count: entry.count,
                    })
                    .collect(),
                tightened: outcome
                    .tightened
                    .iter()
                    .map(|entry| BaselineTightenedEntry {
                        key: entry.key.clone(),
                        from: entry.from.clone(),
                        to: entry.to.clone(),
                        count: entry.count,
                    })
                    .collect(),
                reason_code: outcome.reason_code,
                reason: outcome.reason.clone().filter(|_| failed),
            }
        })
        .collect();
    BaselinesPruneOutput {
        check: opts.flags.contains(BaselinesPruneFlags::CHECK),
        files,
        actions: prune_actions(outcomes, opts),
    }
}

/// An action for one baseline file, which a person must review first.
fn file_action(
    action_type: BaselinePruneActionType,
    description: impl Into<String>,
    path: String,
    command: String,
) -> BaselinePruneAction {
    BaselinePruneAction {
        action_type,
        auto_fixable: false,
        description: description.into(),
        path: Some(path),
        paths: None,
        command,
    }
}

fn prune_actions(
    outcomes: &[FileOutcome],
    opts: &BaselinesPruneOptions<'_>,
) -> Vec<BaselinePruneAction> {
    let check = opts.flags.contains(BaselinesPruneFlags::CHECK);
    let root = opts.root;
    let mode_flags = opts.mode_flags;
    let mut actions = Vec::new();
    let written: Vec<String> = outcomes
        .iter()
        .filter(|outcome| outcome.status == Status::Pruned)
        .map(|outcome| display_path(&outcome.path, root))
        .collect();
    if !written.is_empty() {
        let command = format!(
            "git add -- {}",
            written
                .iter()
                .map(|path| shell_quote(path))
                .collect::<Vec<_>>()
                .join(" ")
        );
        actions.push(BaselinePruneAction {
            action_type: BaselinePruneActionType::StageBaselines,
            auto_fixable: false,
            description: "Stage the pruned baseline files and commit them with the change that fixed the findings".to_owned(),
            path: None,
            paths: Some(written),
            command,
        });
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
            (false, false) => "Lower saved complexity anchors to the current values",
            _ => "Remove the baseline entries that match no current finding",
        };
        actions.push(BaselinePruneAction {
            action_type: BaselinePruneActionType::PruneBaselines,
            auto_fixable: true,
            description: description.to_owned(),
            path: None,
            paths: None,
            command: rerun_prune_command(opts),
        });
    }
    for outcome in outcomes
        .iter()
        .filter(|outcome| outcome.status == Status::Refused)
    {
        if let Some(mismatch) = outcome.mismatch {
            let path = display_path(&outcome.path, root);
            actions.push(match mismatch_remedy(outcome, root, mismatch) {
                MismatchRemedy::Prune(command) => file_action(
                    BaselinePruneActionType::PruneBaselines,
                    "Prune this baseline in the mode that it was saved in",
                    path,
                    command,
                ),
                MismatchRemedy::Save(command) => file_action(
                    BaselinePruneActionType::ResaveBaseline,
                    resave_description(mismatch.resave()),
                    path,
                    command,
                ),
            });
            continue;
        }
        if let Some(command) = type_aware_prune_remedy(outcome, root, mode_flags) {
            actions.push(file_action(
                BaselinePruneActionType::PruneBaselines,
                "Prune this baseline in the type-aware mode that it was saved in",
                display_path(&outcome.path, root),
                command,
            ));
            continue;
        }
        let description = if outcome.reason_code == Some("settings-mismatch") {
            "Restore the saved settings to prune, or review the findings and save this baseline with the current settings"
        } else {
            "Save this baseline again with the current key form, after a review of its findings"
        };
        actions.push(file_action(
            BaselinePruneActionType::ResaveBaseline,
            description,
            display_path(&outcome.path, root),
            save_command(outcome, root, mode_flags),
        ));
    }
    actions
}

/// Print the report. `--quiet` keeps only the skipped and failed files, so a
/// run that exits 2 always says why.
fn print_human(outcomes: &[FileOutcome], opts: &BaselinesPruneOptions<'_>) {
    let (check, root, quiet) = (
        opts.flags.contains(BaselinesPruneFlags::CHECK),
        opts.root,
        opts.flags.contains(BaselinesPruneFlags::QUIET),
    );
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
                    reason_clause(outcome),
                );
            }
            Status::Error => eprintln!(
                "Error: {kind} baseline {path}: {}. To save it: {}",
                reason_clause(outcome),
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
            (true, true) | (false, false) => "update",
            (false, true) => "tighten",
            _ => "remove",
        };
        eprintln!(
            "Run `{}` to {action} these entries.",
            rerun_prune_command(opts)
        );
    }
}

/// The reason of `outcome` without its final period, because the message that
/// prints it adds one.
fn reason_clause(outcome: &FileOutcome) -> &str {
    let reason = outcome.reason.as_deref().unwrap_or_default();
    reason.strip_suffix('.').unwrap_or(reason)
}

fn print_pruned_outcome(outcome: &FileOutcome, kind: &str, path: &str) {
    let removed: usize = outcome.removed.iter().map(|entry| entry.count).sum();
    let tightened: usize = outcome.tightened.iter().map(|entry| entry.count).sum();
    let applied = outcome.status == Status::Pruned;
    match (removed > 0, tightened > 0) {
        (false, false) => {
            let verb = if applied { "Lowered" } else { "Would lower" };
            eprintln!("{verb} complexity anchors in the {kind} baseline {path}");
        }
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
            kind: BaselineKind::Duplication,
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
        std::fs::write(outside.path().join("duplication.json"), "old").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        std::os::unix::fs::symlink(outside.path(), root.join("baselines")).unwrap();

        let mut outcome = pruned(root.join("baselines/duplication.json"));
        write_outcome(&mut outcome, &root);
        assert_eq!(outcome.status, Status::Error);
        assert_eq!(
            std::fs::read_to_string(outside.path().join("duplication.json")).unwrap(),
            "old"
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_prune_write_inside_the_root_and_a_flag_path_outside_it_succeed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        std::fs::create_dir(root.join("baselines")).unwrap();
        std::fs::write(root.join("baselines/duplication.json"), "old").unwrap();
        let mut outcome = pruned(root.join("baselines/duplication.json"));
        write_outcome(&mut outcome, &root);
        assert_eq!(outcome.status, Status::Pruned);

        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("duplication.json"), "old").unwrap();
        let mut outcome = pruned(outside.path().join("duplication.json"));
        write_outcome(&mut outcome, &root);
        assert_eq!(outcome.status, Status::Pruned);
    }
}
