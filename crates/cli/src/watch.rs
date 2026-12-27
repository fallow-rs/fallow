#[path = "watch_baseline.rs"]
mod baseline;
#[path = "watch_core.rs"]
mod core;

use self::core::{Effect, Input, Refresh, Session, WatchCore};
use crate::report::ReportContextFlags;
use fallow_config::ResolvedConfigFlags;
use fallow_engine::programmatic::{
    AnalysisSession, DeadCodeRetention, SessionDeadCode, run_dead_code,
};
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use crate::report::colorize::Colorize;
use fallow_config::OutputFormat;
use ignore::Match;
use notify::{RecommendedWatcher, Watcher};
use rustc_hash::FxHashSet;

use fallow_engine::resolved_run::{ResolvedRun, Runnable};

use crate::exit_codes::{exit_gate_failed, exit_invalid_input};
use crate::report;

/// ANSI escape: clear screen + scrollback + move cursor home.
const CLEAR_SCREEN: &str = "\x1B[2J\x1B[3J\x1B[H";
const DEBOUNCE_WINDOW: Duration = Duration::from_millis(500);
const ROOT_POLL_INTERVAL: Duration = Duration::from_secs(1);
const REATTACH_ERROR_INTERVAL: Duration = Duration::from_secs(5);

fallow_types::flag_set! {
    /// Flags for [`WatchOptions`].
    pub(crate) struct WatchFlags {
        QUIET,
        CLEAR_SCREEN,
        EXPLAIN,
        /// Keep the export and member findings of unused files (`--show-cascade`).
        SHOW_CASCADE,
    }
}

pub struct WatchOptions<'a> {
    pub root: &'a Path,
    pub config_path: &'a Option<PathBuf>,
    pub output: OutputFormat,
    pub json_style: crate::json_style::JsonStyle,
    /// Flags for this request.
    pub(crate) flags: WatchFlags,
    /// Resolve the run of the command line, with the side effects of the
    /// config load. The first analysis and each config reload call it.
    pub resolve: &'a dyn Fn() -> Result<ResolvedRun, ExitCode>,
    pub type_aware: Option<bool>,
    pub type_aware_projects: &'a [PathBuf],
    pub type_aware_require: Option<fallow_config::TypeAwareRequire>,
    pub baseline: Option<&'a Path>,
    pub no_baseline: bool,
}

/// The resolved run of a watch cycle, and the dead-code config of the run
/// with the settings of the command.
struct WatchConfig {
    run: ResolvedRun,
    session: Option<Box<AnalysisSession>>,
    config: fallow_config::ResolvedConfig,
    baseline: Option<fallow_engine::baseline::EffectiveBaseline>,
}

impl WatchConfig {
    fn event_filter(&self) -> WatchFilter {
        let mut filter = WatchFilter::new(&self.config);
        filter.bin_scripts = fallow_engine::discover::declared_bin_script_paths(&self.config)
            .into_iter()
            .collect();
        if let Some(path) = self.run.config_file().value() {
            insert_selected_path(&mut filter.selected_configs, path);
        }
        if let Some(baseline) = &self.baseline {
            insert_selected_path(&mut filter.selected_configs, &baseline.path);
        }
        filter
    }

    /// The dead-code analysis of the run. The watch run selects only that
    /// analysis, so the run always executes it.
    fn runnable(&self) -> Result<Runnable<'_>, ExitCode> {
        crate::cli_production::dead_code_runnable(&self.run, self.run.settings().output)
    }
}

/// Add each path that a file event can report for the selected file: its own
/// spelling, the entry in its physical parent, and the symlink target.
fn insert_selected_path(selected: &mut FxHashSet<PathBuf>, path: &Path) {
    // Resolve relative paths (such as `--baseline saved.json`) against the
    // current directory so `parent()` is never empty when registering watch
    // directories.
    let resolved = if path.is_relative() {
        std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
    } else {
        path.to_path_buf()
    };
    selected.insert(resolved.clone());
    selected.extend(path_in_canonical_parent(&resolved));
    if let Ok(target) = dunce::canonicalize(&resolved) {
        selected.insert(target);
    } else if let Some(parent) = non_empty_parent(&resolved)
        && let Ok(link) = std::fs::read_link(&resolved)
    {
        selected.extend(path_in_canonical_parent(&parent.join(link)));
    }
}

/// Return the parent directory of `path`, mapping an empty parent (for a bare
/// relative filename like `saved.json`) to `.`.
fn non_empty_parent(path: &Path) -> Option<&Path> {
    let parent = path.parent()?;
    if parent.as_os_str().is_empty() {
        Some(Path::new("."))
    } else {
        Some(parent)
    }
}

/// Directory watchers report the physical parent and the name of the entry,
/// even if the entry is a symlink or an editor has temporarily removed it.
fn path_in_canonical_parent(path: &Path) -> Option<PathBuf> {
    Some(
        dunce::canonicalize(non_empty_parent(path)?)
            .ok()?
            .join(path.file_name()?),
    )
}

fn is_relevant_source(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| fallow_engine::discover::SOURCE_EXTENSIONS.contains(&ext))
}

fn is_relevant_config(path: &Path) -> bool {
    fallow_config::is_session_input_file(path)
}

fn has_disallowed_hidden_dir(relative: &Path) -> bool {
    relative.parent().is_some_and(|parent| {
        parent.components().any(|component| {
            let name = component.as_os_str();
            name.to_string_lossy().starts_with('.')
                && !fallow_engine::discover::is_allowed_hidden_dir(name)
        })
    })
}

fn build_production_glob_set(user_patterns: &[String]) -> Option<globset::GlobSet> {
    let mut builder = globset::GlobSetBuilder::new();
    let user_patterns = user_patterns.iter().map(String::as_str);
    for pattern in fallow_engine::discover::PRODUCTION_EXCLUDE_PATTERNS
        .iter()
        .copied()
        .chain(user_patterns)
    {
        if let Ok(glob) = globset::GlobBuilder::new(pattern)
            .literal_separator(true)
            .build()
        {
            builder.add(glob);
        }
    }
    builder.build().ok()
}

#[derive(Clone)]
struct WatchFilter {
    root: PathBuf,
    selected_configs: FxHashSet<PathBuf>,
    /// Declared extensionless package `bin` targets. A change to one can add
    /// it to discovery or remove it, so the filter admits it by path.
    bin_scripts: FxHashSet<PathBuf>,
    markdown: fallow_config::MarkdownSources,
    ignore_patterns: fallow_config::IgnorePatternSet,
    ignore_workspaces: fallow_config::BoundIgnoreWorkspacesSnapshot,
    production_excludes: Option<globset::GlobSet>,
    gitignores: Vec<ignore::gitignore::Gitignore>,
    global_gitignore: ignore::gitignore::Gitignore,
}

impl WatchFilter {
    fn new(config: &fallow_config::ResolvedConfig) -> Self {
        Self::new_with_global_gitignore(config, fallow_config::checked_global_gitignore())
    }

    fn new_with_global_gitignore(
        config: &fallow_config::ResolvedConfig,
        global_gitignore: ignore::gitignore::Gitignore,
    ) -> Self {
        let ignore_workspaces = fallow_config::refresh_ignore_workspaces_snapshot(config);
        let gitignores = build_project_gitignores(config, &ignore_workspaces);
        let mut selected_configs = FxHashSet::default();
        let canonical_root =
            dunce::canonicalize(&config.root).unwrap_or_else(|_| config.root.clone());
        for relative in fallow_config::pnpm_workspace_include_paths(&config.root) {
            let joined = config.root.join(&relative);
            selected_configs.insert(joined.clone());
            selected_configs.insert(canonical_root.join(&relative));
            selected_configs.extend(path_in_canonical_parent(&joined));
            if let Ok(target) = dunce::canonicalize(&joined) {
                selected_configs.insert(target);
            }
        }
        Self {
            root: config.root.clone(),
            selected_configs,
            bin_scripts: FxHashSet::default(),
            markdown: config.markdown_sources.clone(),
            ignore_patterns: config.ignore_patterns.clone(),
            ignore_workspaces,
            production_excludes: config
                .production()
                .then(|| build_production_glob_set(&config.production_ignore))
                .flatten(),
            gitignores,
            global_gitignore,
        }
    }

    fn external_config_dirs(&self) -> FxHashSet<PathBuf> {
        let canonical_root = dunce::canonicalize(&self.root).unwrap_or_else(|_| self.root.clone());
        self.selected_configs
            .iter()
            .filter_map(|path| non_empty_parent(path))
            .map(|parent| dunce::canonicalize(parent).unwrap_or_else(|_| parent.to_owned()))
            .filter(|parent| {
                !parent.starts_with(&self.root) && !parent.starts_with(&canonical_root)
            })
            .collect()
    }

    fn allows(&self, path: &Path) -> bool {
        if self.selected_configs.contains(path) {
            return true;
        }
        let Ok(relative) = path.strip_prefix(&self.root) else {
            return false;
        };
        // Discovery reads `.git/info/exclude`, so a change to it changes the
        // result, although the file is in a hidden directory.
        if relative == Path::new(GIT_EXCLUDE) {
            return true;
        }
        // Default external plugins under `.fallow/plugins/` are loaded directly
        // by config resolution even when `.fallow/` is in `.gitignore`.
        if relative.starts_with(Path::new(".fallow/plugins"))
            && fallow_config::is_default_external_plugin_file(path)
        {
            return true;
        }
        // A `!` entry in `ignorePatterns` can add a file in a hidden directory
        // to discovery (issue #2452), so a change to it must trigger a rerun.
        if has_disallowed_hidden_dir(relative) && !self.ignore_patterns.is_lifted(relative) {
            return false;
        }
        if !is_workspace_membership_manifest(relative)
            && self.ignore_workspaces.is_ignored_relative(relative)
        {
            return false;
        }
        if self.ignore_patterns.is_match(relative) {
            return false;
        }
        if self
            .production_excludes
            .as_ref()
            .is_some_and(|excludes| excludes.is_match(relative))
        {
            return false;
        }
        let is_dir = path.is_dir();
        match self.project_gitignore_match(path, is_dir) {
            Some(true) => return false,
            Some(false) => {}
            None => {
                if matches!(
                    self.global_gitignore.matched(path, is_dir),
                    Match::Ignore(_)
                ) {
                    return false;
                }
            }
        }
        is_relevant_source(path)
            || is_relevant_config(path)
            || self.bin_scripts.contains(path)
            || self.markdown.rule(path).is_some()
    }

    fn project_gitignore_match(&self, path: &Path, is_dir: bool) -> Option<bool> {
        let mut ignored = None;
        for gitignore in &self.gitignores {
            // `ignore` strips the matcher root as a byte prefix and panics on a
            // path outside that root. Strip the root by path component here, so
            // `pkg` does not match `pkg-extra` and other subtrees are skipped.
            let Ok(relative) = path.strip_prefix(gitignore.path()) else {
                continue;
            };
            match gitignore.matched_path_or_any_parents(relative, is_dir) {
                Match::Ignore(_) => ignored = Some(true),
                Match::Whitelist(_) => ignored = Some(false),
                Match::None => {}
            }
        }
        ignored
    }
}

#[doc(hidden)]
pub struct WatchFilterBenchmarkGlobalGitignore(ignore::gitignore::Gitignore);

/// Build a deterministic global matcher outside the timed watch-filter
/// benchmark. This is not a supported API.
#[doc(hidden)]
pub fn create_benchmark_global_gitignore() -> WatchFilterBenchmarkGlobalGitignore {
    WatchFilterBenchmarkGlobalGitignore(ignore::gitignore::Gitignore::empty())
}

/// Benchmark hook for project gitignore discovery and watch-filter
/// initialization. This is not a supported API.
#[doc(hidden)]
pub fn benchmark_filter_initialization(
    config: &fallow_config::ResolvedConfig,
    global_gitignore: &WatchFilterBenchmarkGlobalGitignore,
) -> (usize, usize) {
    let filter = WatchFilter::new_with_global_gitignore(config, global_gitignore.0.clone());
    let pattern_count = filter
        .gitignores
        .iter()
        .map(|gitignore| gitignore.len())
        .sum();
    (filter.gitignores.len(), pattern_count)
}

fn is_workspace_membership_manifest(relative: &Path) -> bool {
    matches!(
        relative.file_name().and_then(|name| name.to_str()),
        Some("package.json" | "deno.json" | "deno.jsonc" | "pnpm-workspace.yaml")
    )
}

fn build_project_gitignores(
    config: &fallow_config::ResolvedConfig,
    ignore_workspaces: &fallow_config::BoundIgnoreWorkspacesSnapshot,
) -> Vec<ignore::gitignore::Gitignore> {
    let root = &config.root;
    let mut gitignores = Vec::new();

    let git_exclude = root.join(GIT_EXCLUDE);
    if let Some(gitignore) = build_gitignore(root, &git_exclude, root) {
        gitignores.push(gitignore);
    }

    for path in discover_project_gitignores(root, &config.ignore_patterns, ignore_workspaces) {
        if let Some(base) = path.parent()
            && let Some(gitignore) = build_gitignore(base, &path, root)
        {
            gitignores.push(gitignore);
        }
    }

    gitignores
}

fn build_gitignore(base: &Path, path: &Path, root: &Path) -> Option<ignore::gitignore::Gitignore> {
    if !fallow_config::readable_ignore_file(path, root) {
        return None;
    }
    let mut builder = ignore::gitignore::GitignoreBuilder::new(base);
    let _ = builder.add(path);
    builder.build().ok()
}

fn discover_project_gitignores(
    root: &Path,
    ignore_patterns: &fallow_config::IgnorePatternSet,
    ignore_workspaces: &fallow_config::BoundIgnoreWorkspacesSnapshot,
) -> Vec<PathBuf> {
    let root = root.to_path_buf();
    let ignore_patterns = ignore_patterns.clone();
    let ignore_workspaces = ignore_workspaces.clone();
    let filter_root = root.clone();
    let sources = fallow_config::IgnoreFileSources {
        git_ignore: false,
        git_exclude: false,
        git_global: false,
    };
    let walk_builder = fallow_config::checked_walk_builder(
        &root,
        sources,
        fallow_config::WalkKind::Serial,
        move |entry| {
            let relative = entry
                .path()
                .strip_prefix(&filter_root)
                .unwrap_or_else(|_| entry.path());
            let is_dir = entry.file_type().is_some_and(|ft| ft.is_dir());
            if is_dir && ignore_workspaces.is_prunable_relative(relative) {
                return false;
            }
            if !is_dir && ignore_workspaces.is_ignored_relative(relative) {
                return false;
            }
            !has_disallowed_hidden_dir(relative) && !ignore_patterns.is_match(relative)
        },
    );

    let mut paths = Vec::new();
    for entry in walk_builder.build().flatten() {
        if entry
            .file_type()
            .is_some_and(|file_type| !file_type.is_dir())
            && entry.file_name() == ".gitignore"
        {
            paths.push(entry.into_path());
        }
    }
    paths.sort_unstable();
    paths
}

/// The git exclude file, relative to the root.
const GIT_EXCLUDE: &str = ".git/info/exclude";

fn filter_event_paths(event: notify::Event, filter: &WatchFilter) -> Vec<PathBuf> {
    // The watcher sends a rescan event without paths after the kernel queue
    // overflowed and dropped events. Any file can have changed, so report
    // the root.
    if event.need_rescan() {
        return vec![filter.root.clone()];
    }
    if let notify::EventKind::Access(access) = event.kind
        && !matches!(
            access,
            notify::event::AccessKind::Close(notify::event::AccessMode::Write)
        )
    {
        return Vec::new();
    }
    let mut seen = FxHashSet::default();
    let mut paths = Vec::new();
    for path in event.paths {
        if !filter.allows(&path) {
            continue;
        }
        if seen.insert(path.clone()) {
            paths.push(path);
        }
    }
    paths
}

fn display_changed_paths(paths: Vec<PathBuf>, root: &Path) -> Vec<String> {
    let mut seen = FxHashSet::default();
    let mut display_paths = Vec::with_capacity(paths.len());
    for path in paths {
        let relative = path.strip_prefix(root).unwrap_or(&path);
        let display = if relative.as_os_str().is_empty() {
            ".".to_owned()
        } else {
            relative.display().to_string()
        };
        if seen.insert(display.clone()) {
            display_paths.push(display);
        }
    }
    display_paths
}

fn print_waiting(opts: &WatchOptions<'_>) {
    if opts.flags.contains(WatchFlags::QUIET) {
        return;
    }
    errln!(
        "\n{}",
        "Watching for changes... (press Ctrl+C to stop)".dimmed()
    );
}

fn prepare_session(
    watch: &mut WatchConfig,
    mode: Session,
) -> Result<Box<AnalysisSession>, ExitCode> {
    if mode == Session::Reuse
        && let Some(mut session) = watch.session.take()
    {
        session.refresh_discovery();
        return Ok(session);
    }
    crate::cli_production::open_session(watch.runnable()?, &watch.config)
        .map(Box::new)
        .map_err(|error| {
            errln!("Analysis error: {error}");
            exit_invalid_input()
        })
}

fn analyze_and_report(watch: &mut WatchConfig, opts: &WatchOptions<'_>, mode: Session) -> ExitCode {
    let start = Instant::now();
    let session: &AnalysisSession = match prepare_session(watch, mode) {
        Ok(session) => watch.session.insert(session),
        Err(code) => return code,
    };
    let config = &watch.config;
    let mut analysis = match run_dead_code(SessionDeadCode {
        session,
        retention: DeadCodeRetention::findings(config.type_aware.enabled),
    }) {
        Ok(analysis) => analysis,
        Err(e) => {
            errln!("Analysis error: {e}");
            return exit_invalid_input();
        }
    };
    session.flush_parse_cache();
    let type_aware = match refine_watch_type_aware(
        config,
        session,
        &mut analysis.results,
        analysis.graph.as_ref(),
    ) {
        Ok(meta) => meta,
        Err(code) => return code,
    };
    let mut results = analysis.results;
    let baseline_ctx = baseline::WatchBaselineContext {
        config,
        config_path: opts.config_path.as_deref(),
        type_aware: type_aware.as_ref(),
        quiet: opts.flags.contains(WatchFlags::QUIET),
    };
    let loaded_baseline = match baseline::apply_optional_watch_baseline(
        &mut results,
        watch.baseline.as_ref(),
        &baseline_ctx,
    ) {
        Ok(loaded) => loaded,
        Err(code) => return code,
    };
    let baseline_matched = loaded_baseline
        .as_ref()
        .map(|loaded| (loaded.staleness.entries, loaded.staleness.matched));
    // Note find-state for telemetry (issue #1650 follow-up): watch emits a
    // `code_quality_review` workflow event at process exit, so each analysis
    // cycle records its find-state (the accumulator is sticky across cycles).
    crate::run_facts::observe(|facts| facts.note_result_count(results.total_findings()));
    let elapsed = start.elapsed();
    let ctx = report::ReportContext {
        package_baselines: &[],
        root: &config.root,
        rules: &config.rules,
        workspace_diagnostics: &watch_workspace_diagnostics(session, config),
        elapsed,
        flags: fallow_types::flag_set!(ReportContextFlags {
            QUIET: opts.flags.contains(WatchFlags::QUIET),
            EXPLAIN: opts.flags.contains(WatchFlags::EXPLAIN),
            SUMMARY_HEADING: true,
            SHOW_EXPLAIN_TIP: true,
            CONFIG_FIXABLE: crate::fix::is_config_fixable(&config.root, opts.config_path.as_ref()),
            PRODUCTION: config.production(),
            INCLUDE_FRAGMENTS: true,
        }),
        type_aware: type_aware.as_ref(),
        type_aware_scope: None,
        group_by: None,
        top: None,
        baseline_matched,
        baseline_staleness: loaded_baseline.as_ref().map(|loaded| loaded.to_envelope(0)),
        finding_id_query: None,
        // `watch` is the interactive loop; it arms no CI gate.
        gate_outcomes: None,
        failed_parse_files: 0,
        json_style: opts.json_style,
        architecture_layout: report::ArchitectureLayout::Embedded,
    };
    let report_code = report::print_results(&results, &ctx, config.output, None);
    if report_code != ExitCode::SUCCESS {
        errln!("Warning: report output failed");
    }
    watch_type_aware_exit_code(config, type_aware.as_ref())
}

fn refine_watch_type_aware(
    config: &fallow_config::ResolvedConfig,
    session: &AnalysisSession,
    results: &mut fallow_types::results::AnalysisResults,
    graph: Option<&fallow_engine::module_graph::RetainedModuleGraph>,
) -> Result<Option<fallow_types::envelope::TypeAwareMeta>, ExitCode> {
    if !config.type_aware.enabled {
        return Ok(None);
    }
    let projects: Vec<PathBuf> = config
        .type_aware
        .projects
        .iter()
        .map(PathBuf::from)
        .collect();
    let entry_points = graph.map_or_else(Vec::new, |graph| {
        fallow_engine::programmatic::public_api_entry_paths_for_graph(
            graph,
            config,
            session.workspaces(),
        )
    });
    match fallow_type_aware::refine_type_aware_results_with_config(
        config,
        results,
        &projects,
        &entry_points,
        fallow_config::any_symbol_use_rule_active(&config.rules),
        config.rules.private_type_leaks != fallow_config::Severity::Off,
        false,
    ) {
        Ok(outcome) => Ok(outcome.map(|outcome| outcome.type_aware.meta)),
        Err(error) => {
            if config.type_aware.require == fallow_config::TypeAwareRequire::Complete {
                errln!("Type-aware analysis failed: {error}");
                return Err(exit_invalid_input());
            }
            let message = crate::type_aware_degrade::degraded_message(
                &config.root,
                &error.to_string(),
                false,
            );
            errln!("Warning: {message}");
            Ok(Some(crate::type_aware_degrade::degraded_meta(
                message,
                config.type_aware.require,
            )))
        }
    }
}

/// The `workspace_diagnostics[]` of a watch frame: the same list as a
/// one-shot `dead-code` run. Watch has no rule filter, so it reports
/// dependency findings.
fn watch_workspace_diagnostics(
    session: &AnalysisSession,
    config: &fallow_config::ResolvedConfig,
) -> Vec<fallow_config::WorkspaceDiagnostic> {
    fallow_types::workspace::merge_workspace_diagnostics(
        session.current_workspace_diagnostics(),
        fallow_engine::dead_code::config_pattern_diagnostics(config, true),
    )
}

/// Exit 1 when the watch cycle required complete semantic analysis and did not
/// get it, mirroring the standalone commands' completeness gate.
///
/// Split out of `analyze_and_report` so that function stays inside the
/// `too_many_lines` budget after gaining a `ReportContext` member.
fn watch_type_aware_exit_code(
    config: &fallow_config::ResolvedConfig,
    type_aware: Option<&fallow_types::envelope::TypeAwareMeta>,
) -> ExitCode {
    if !crate::gates::report_only()
        && config.type_aware.require == fallow_config::TypeAwareRequire::Complete
        && type_aware
            .and_then(|meta| meta.identity.as_ref())
            .is_some_and(|identity| {
                identity.completeness != fallow_types::semantic::SemanticCompleteness::Complete
            })
    {
        exit_gate_failed()
    } else {
        ExitCode::SUCCESS
    }
}

pub fn run_watch(opts: &WatchOptions<'_>) -> ExitCode {
    let _ = crate::signal::install_handlers();
    let _graceful = crate::signal::GracefulModeGuard::new();

    let mut config = match load_watch_config(opts) {
        Ok(config) => config,
        Err(code) => return code,
    };
    if let Err(code) = run_initial_watch_analysis(&mut config, opts) {
        return code;
    }

    let mut state = match WatchLoopState::new(opts, config) {
        Ok(state) => state,
        Err(code) => return code,
    };
    run_watch_loop(opts, &mut state)
}

fn run_initial_watch_analysis(
    config: &mut WatchConfig,
    opts: &WatchOptions<'_>,
) -> Result<(), ExitCode> {
    let initial_status = analyze_and_report(config, opts, Session::Fresh);
    if initial_status != ExitCode::SUCCESS {
        return Err(initial_status);
    }
    print_waiting(opts);
    Ok(())
}

struct WatchLoopState {
    config: WatchConfig,
    filter: Arc<Mutex<WatchFilter>>,
    watcher: Option<ProjectWatcher>,
    tx: mpsc::Sender<WatchEvent>,
    rx: mpsc::Receiver<WatchEvent>,
    core: WatchCore,
    next_root_check: Instant,
    last_reattach_error: Option<Instant>,
    /// The real path of the root at the start of the watch.
    canonical_root: PathBuf,
}

impl WatchLoopState {
    fn new(opts: &WatchOptions<'_>, config: WatchConfig) -> Result<Self, ExitCode> {
        let canonical_root = match dunce::canonicalize(opts.root) {
            Ok(root) => root,
            Err(e) => {
                errln!(
                    "Failed to resolve watch root '{}': {e}",
                    opts.root.display()
                );
                return Err(exit_invalid_input());
            }
        };
        let (tx, rx) = mpsc::channel();
        let initial = config.event_filter();
        let dirs = initial.external_config_dirs();
        let filter = Arc::new(Mutex::new(initial));
        let watcher = match create_watcher(opts.root, Arc::clone(&filter), tx.clone(), dirs) {
            Ok(watcher) => Some(watcher),
            Err(e) => {
                errln!("Failed to create file watcher: {e}");
                return Err(exit_invalid_input());
            }
        };

        Ok(Self {
            config,
            filter,
            watcher,
            tx,
            rx,
            core: WatchCore::default(),
            next_root_check: Instant::now() + ROOT_POLL_INTERVAL,
            last_reattach_error: None,
            canonical_root,
        })
    }
}

fn run_watch_loop(opts: &WatchOptions<'_>, state: &mut WatchLoopState) -> ExitCode {
    use mpsc::RecvTimeoutError;
    loop {
        if crate::signal::is_shutting_down() {
            errln!("Watch stopped.");
            return ExitCode::SUCCESS;
        }

        match state.rx.recv_timeout(Duration::from_millis(200)) {
            Ok(Ok(paths)) => state.handle(opts, Instant::now(), Input::Paths(paths)),
            Ok(Err(e)) => errln!("Watch error: {e:?}"),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                errln!("Channel error: notify sender disconnected");
                return exit_invalid_input();
            }
        }

        let now = Instant::now();
        if now >= state.next_root_check || state.core.ready(now) {
            state.next_root_check = now + ROOT_POLL_INTERVAL;
            if let Err(code) = state.check_root(opts, now) {
                return code;
            }
        }
    }
}

impl WatchLoopState {
    fn check_root(&mut self, opts: &WatchOptions<'_>, now: Instant) -> Result<(), ExitCode> {
        let input = match require_unmoved_root(opts.root, &self.canonical_root)? {
            RootPresence::Absent => Input::Absent,
            RootPresence::Present => Input::Present {
                sources_changed: self.core.ready(now) && self.config_inputs_changed(),
            },
        };
        self.handle(opts, now, input);
        Ok(())
    }

    fn config_inputs_changed(&self) -> bool {
        // A rescan reports the root. Both the root and a selected config can
        // have a source extension, and a symlink can change without a byte edit.
        if self.core.contains(&self.canonical_root) || self.config.run.sources_changed() {
            return true;
        }
        let filter = self
            .filter
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        filter
            .selected_configs
            .iter()
            .any(|path| self.core.contains(path))
    }

    fn handle(&mut self, opts: &WatchOptions<'_>, now: Instant, input: Input) {
        let mut effects = std::collections::VecDeque::from(self.core.step(now, input));
        while let Some(effect) = effects.pop_front() {
            match effect {
                Effect::Detach => {
                    self.watcher.take();
                    self.config.session = None;
                    if !opts.flags.contains(WatchFlags::QUIET) {
                        errln!("Watch root disappeared; waiting for it to reappear...");
                    }
                }
                Effect::Changed(paths) => print_changes(opts, paths),
                Effect::Refresh => {
                    let result = self.refresh(opts, now);
                    effects.extend(self.core.step(now, Input::Refreshed(result)));
                }
                Effect::Analyze(session) => {
                    if analyze_and_report(&mut self.config, opts, session) != ExitCode::SUCCESS {
                        errln!("Watch analysis failed; continuing to watch for changes");
                    }
                    print_waiting(opts);
                }
            }
        }
    }

    fn refresh(&mut self, opts: &WatchOptions<'_>, now: Instant) -> Refresh {
        let candidate = load_watch_config(opts)
            .inspect_err(|_| {
                errln!("Warning: failed to reload config, using previous configuration");
            })
            .ok();
        // Keep the active config until every directory of the new filter is watched.
        if let Err(err) = refresh_watcher(
            opts.root,
            candidate.as_ref().unwrap_or(&self.config),
            &self.filter,
            &self.tx,
            &mut self.watcher,
        ) {
            if !self.core.detached {
                errln!("Failed to update watched config directories: {err}");
            } else if self
                .last_reattach_error
                .is_none_or(|last| now.duration_since(last) >= REATTACH_ERROR_INTERVAL)
            {
                if !opts.flags.contains(WatchFlags::QUIET) {
                    errln!("Failed to re-attach watch root: {err}");
                }
                self.last_reattach_error = Some(now);
            }
            return Refresh::Failed;
        }
        self.last_reattach_error = None;
        if self.core.detached && !opts.flags.contains(WatchFlags::QUIET) {
            errln!("Watch root re-attached; running analysis...");
        }
        if let Some(config) = candidate {
            self.config = config;
            Refresh::Installed
        } else {
            Refresh::PreviousConfig
        }
    }
}

fn print_changes(opts: &WatchOptions<'_>, paths: Vec<PathBuf>) {
    if opts.flags.contains(WatchFlags::CLEAR_SCREEN) && std::io::stderr().is_terminal() {
        errprint!("{CLEAR_SCREEN}");
    }
    for path in display_changed_paths(paths, opts.root) {
        errln!("{} {path}", "Changed:".dimmed());
    }
    errln!();
}

/// Resolve the run of the watch command, and apply the `--show-cascade` and
/// type-aware settings to its dead-code config.
fn load_watch_config(opts: &WatchOptions<'_>) -> Result<WatchConfig, ExitCode> {
    let run = (opts.resolve)()?;
    let Some(runnable) =
        crate::cli_production::runnable(&run, fallow_config::PlannedAnalysis::DeadCode)
    else {
        return Err(crate::error::emit_input_error(
            "the run skips the dead-code analysis",
            opts.output,
        ));
    };
    let mut config = runnable.config().clone();
    if opts.flags.contains(WatchFlags::SHOW_CASCADE) {
        config.runtime = config.runtime.with(ResolvedConfigFlags::SHOW_CASCADE);
    }
    crate::check::apply_type_aware_overrides_from(
        Some(&run),
        opts.output,
        &crate::check::TypeAwareRequest {
            enabled: opts.type_aware,
            config_override: None,
            projects: opts.type_aware_projects,
            require: opts.type_aware_require,
            finding_filters_active: false,
        },
        &mut config,
    )?;
    let baseline = baseline::resolve_watch_baseline(
        opts.root,
        &run.config().baselines,
        opts.baseline,
        opts.no_baseline,
        opts.output,
    )?;
    Ok(WatchConfig {
        run,
        config,
        session: None,
        baseline,
    })
}

/// Whether the watch root exists.
#[derive(Debug, PartialEq, Eq)]
enum RootPresence {
    Present,
    Absent,
}

/// Check that the root still resolves to its real path at the start of the
/// watch. A branch switch can replace the root, or a directory above it,
/// with a link. The watch would then analyze the link target and write its
/// cache there, so the watch stops instead.
///
/// # Errors
///
/// Prints the reason and returns the exit code for invalid input when the
/// root resolves to another path.
fn require_unmoved_root(root: &Path, canonical_root: &Path) -> Result<RootPresence, ExitCode> {
    if root.metadata().is_err() {
        return Ok(RootPresence::Absent);
    }
    match dunce::canonicalize(root) {
        Ok(resolved) if resolved == canonical_root => Ok(RootPresence::Present),
        Ok(resolved) => {
            errln!(
                "Watch root '{}' now resolves to '{}' instead of '{}'; stopping the watch",
                root.display(),
                resolved.display(),
                canonical_root.display()
            );
            Err(exit_invalid_input())
        }
        Err(e) => {
            errln!(
                "Failed to resolve watch root '{}': {e}; stopping the watch",
                root.display()
            );
            Err(exit_invalid_input())
        }
    }
}

type WatchEvent = Result<Vec<PathBuf>, notify::Error>;

struct ProjectWatcher {
    _watcher: RecommendedWatcher,
    config_dirs: FxHashSet<PathBuf>,
}

/// Settings of the project watcher.
///
/// The recursive watch does not follow directory links, the same as source
/// discovery. A followed link can put a tree outside the project under watch,
/// give the project files a second path, or make the setup walk loop. The
/// target of a link inside the project is still watched under its real path.
fn watcher_config() -> notify::Config {
    notify::Config::default().with_follow_symlinks(false)
}

fn create_watcher(
    root: &Path,
    filter: Arc<Mutex<WatchFilter>>,
    tx: std::sync::mpsc::Sender<WatchEvent>,
    config_dirs: FxHashSet<PathBuf>,
) -> notify::Result<ProjectWatcher> {
    let handler = move |event: notify::Result<notify::Event>| {
        let event = match event {
            Ok(event) => event,
            Err(err) => {
                let _ = tx.send(Err(err));
                return;
            }
        };
        let Ok(filter) = filter.lock() else {
            return;
        };
        let paths = filter_event_paths(event, &filter);
        if !paths.is_empty() {
            let _ = tx.send(Ok(paths));
        }
    };
    let mut watcher = RecommendedWatcher::new(handler, watcher_config())?;
    watcher.watch(root, notify::RecursiveMode::Recursive)?;
    for parent in &config_dirs {
        watcher.watch(parent, notify::RecursiveMode::NonRecursive)?;
    }
    Ok(ProjectWatcher {
        _watcher: watcher,
        config_dirs,
    })
}

fn refresh_watcher(
    root: &Path,
    config: &WatchConfig,
    filter: &Arc<Mutex<WatchFilter>>,
    tx: &mpsc::Sender<WatchEvent>,
    watcher: &mut Option<ProjectWatcher>,
) -> notify::Result<()> {
    let rebuilt = config.event_filter();
    let dirs = rebuilt.external_config_dirs();
    // A replaced symlink can move the config into a different directory.
    // Attach there before releasing the previous watcher.
    if watcher
        .as_ref()
        .is_none_or(|active| active.config_dirs != dirs)
    {
        *watcher = Some(create_watcher(root, Arc::clone(filter), tx.clone(), dirs)?);
    }
    *filter
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = rebuilt;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use fallow_config::FallowConfig;
    use fallow_config::ResolvedConfigFlags;
    use notify::event::EventKind;

    #[test]
    fn relevant_source_ts_extensions() {
        assert!(is_relevant_source(Path::new("src/index.ts")));
        assert!(is_relevant_source(Path::new("app.tsx")));
        assert!(is_relevant_source(Path::new("lib/utils.mts")));
        assert!(is_relevant_source(Path::new("lib/utils.cts")));
    }

    #[test]
    fn not_relevant_source() {
        assert!(!is_relevant_source(Path::new("README.md")));
        assert!(!is_relevant_source(Path::new("image.png")));
        assert!(!is_relevant_source(Path::new("data.json")));
        assert!(!is_relevant_source(Path::new("script.py")));
        assert!(!is_relevant_source(Path::new("Cargo.toml")));
        assert!(!is_relevant_source(Path::new("no_extension")));
    }

    #[test]
    fn disallowed_hidden_dirs_match_discovery_filter() {
        assert!(has_disallowed_hidden_dir(Path::new(".fallow/.gitignore")));
        assert!(has_disallowed_hidden_dir(Path::new(".cache/file.ts")));
        assert!(!has_disallowed_hidden_dir(Path::new(".storybook/main.ts")));
        assert!(!has_disallowed_hidden_dir(Path::new("src/.generated.ts")));
    }

    fn make_event(paths: &[&Path]) -> notify::Event {
        let mut event = notify::Event::new(EventKind::Any);
        for path in paths {
            event = event.add_path((*path).to_path_buf());
        }
        event
    }

    #[test]
    fn watch_filter_rejects_non_source() {
        let root = PathBuf::from("/project");
        let config = make_config(&root, OutputFormat::Human, 1, false);
        let filter = WatchFilter::new(&config);
        let event = make_event(&[
            Path::new("/project/src/index.ts"),
            Path::new("/project/README.md"),
            Path::new("/project/image.png"),
        ]);
        let paths = filter_event_paths(event, &filter);
        assert_eq!(display_changed_paths(paths, &root), vec!["src/index.ts"]);
    }

    #[test]
    fn watch_filter_admits_only_declared_markdown() {
        let root = PathBuf::from("/project");
        let mut config = make_config(&root, OutputFormat::Human, 1, false);
        config.set_markdown_sources(vec![fallow_config::MarkdownRule {
            root: root.clone(),
            plugin: "pages",
            matcher: fallow_config::try_compile_matcher(
                &fallow_config::compile_path_glob("docs/**/*.md").unwrap(),
            )
            .unwrap(),
            dialect: fallow_types::discover::MarkdownDialect::Mdx,
        }]);
        let filter = WatchFilter::new(&config);
        let event = make_event(&[&root.join("docs/start.md"), &root.join("README.md")]);
        assert_eq!(
            filter_event_paths(event, &filter),
            vec![root.join("docs/start.md")]
        );
    }

    #[test]
    fn watch_filter_admits_a_declared_extensionless_bin_script() {
        let dir = tempfile::tempdir().expect("temp project");
        let root = dir.path().to_path_buf();
        std::fs::write(
            root.join("package.json"),
            r#"{ "name": "cli", "bin": { "cli": "./bin/cli" } }"#,
        )
        .expect("write package.json");
        let config = make_config(&root, OutputFormat::Human, 1, false);
        let mut filter = WatchFilter::new(&config);
        filter.bin_scripts = fallow_engine::discover::declared_bin_script_paths(&config)
            .into_iter()
            .collect();
        // The script does not exist yet: its creation must trigger a rerun.
        let event = make_event(&[&root.join("bin/cli"), &root.join("LICENSE")]);
        let paths = filter_event_paths(event, &filter);
        assert_eq!(display_changed_paths(paths, &root), vec!["bin/cli"]);
    }

    #[test]
    fn watch_filter_includes_config() {
        let root = PathBuf::from("/project");
        let config = make_config(&root, OutputFormat::Human, 1, false);
        let filter = WatchFilter::new(&config);
        let event = make_event(&[
            Path::new("/project/package.json"),
            Path::new("/project/.fallowrc.json"),
        ]);
        let paths = display_changed_paths(filter_event_paths(event, &filter), &root);
        assert_eq!(paths.len(), 2);
        assert!(paths.contains(&"package.json".to_string()));
        assert!(paths.contains(&".fallowrc.json".to_string()));
    }

    #[test]
    fn watch_filter_deduplicates() {
        let root = PathBuf::from("/project");
        let config = make_config(&root, OutputFormat::Human, 1, false);
        let filter = WatchFilter::new(&config);
        let event = make_event(&[
            Path::new("/project/src/index.ts"),
            Path::new("/project/src/index.ts"),
            Path::new("/project/src/index.ts"),
        ]);
        let paths = display_changed_paths(filter_event_paths(event, &filter), &root);
        assert_eq!(paths, vec!["src/index.ts"]);
    }

    #[test]
    fn watch_filter_rejects_default_ignored_paths() {
        let root = PathBuf::from("/project");
        let config = make_config(&root, OutputFormat::Human, 1, false);
        let filter = WatchFilter::new(&config);
        let event = make_event(&[
            Path::new("/project/node_modules/foo/index.ts"),
            Path::new("/project/dist/index.ts"),
            Path::new("/project/.git/config"),
            Path::new("/project/build/index.ts"),
            Path::new("/project/src/vendor.min.js"),
        ]);
        let paths = filter_event_paths(event, &filter);
        assert!(paths.is_empty());
    }

    #[test]
    fn watch_filter_allows_root_gitignore_but_rejects_internal_gitignore() {
        let root = PathBuf::from("/project");
        let config = make_config(&root, OutputFormat::Human, 1, false);
        let filter = WatchFilter::new(&config);
        let event = make_event(&[
            Path::new("/project/.gitignore"),
            Path::new("/project/.fallow/.gitignore"),
        ]);
        let paths = display_changed_paths(filter_event_paths(event, &filter), &root);
        assert_eq!(paths, vec![".gitignore"]);
    }

    /// Discovery reads every `.gitignore` below the root and
    /// `.git/info/exclude`, so a change to one of them changes the result.
    #[test]
    fn watch_filter_allows_every_ignore_file_that_discovery_reads() {
        let root = PathBuf::from("/project");
        let config = make_config(&root, OutputFormat::Human, 1, false);
        let filter = WatchFilter::new(&config);
        let event = make_event(&[
            Path::new("/project/packages/web/.gitignore"),
            Path::new("/project/.git/info/exclude"),
        ]);
        let paths = display_changed_paths(filter_event_paths(event, &filter), &root);
        assert_eq!(paths, vec!["packages/web/.gitignore", ".git/info/exclude"]);
    }

    /// A kernel queue overflow drops events, and the watcher then sends one
    /// rescan event without paths. The loop must analyze again, or the output
    /// stays old until the next change.
    #[test]
    fn watch_filter_turns_a_rescan_event_into_a_rerun() {
        let root = PathBuf::from("/project");
        let config = make_config(&root, OutputFormat::Human, 1, false);
        let filter = WatchFilter::new(&config);
        let event = notify::Event::new(EventKind::Other).set_flag(notify::event::Flag::Rescan);
        let paths = display_changed_paths(filter_event_paths(event, &filter), &root);
        assert_eq!(paths, vec!["."]);
    }

    #[test]
    fn watch_filter_rejects_user_ignore_patterns() {
        let root = PathBuf::from("/project");
        let config = make_config_with_ignores(
            &root,
            OutputFormat::Human,
            1,
            false,
            vec!["src/generated/**".to_string()],
        );
        let filter = WatchFilter::new(&config);
        let event = make_event(&[Path::new("/project/src/generated/client.ts")]);
        let paths = filter_event_paths(event, &filter);
        assert!(paths.is_empty());
    }

    #[test]
    fn watch_filter_rejects_gitignored_paths() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join(".gitignore"), "ignored/**\n").expect("write gitignore");
        let config = make_config(dir.path(), OutputFormat::Human, 1, false);
        let filter = WatchFilter::new(&config);
        let event = make_event(&[&dir.path().join("ignored/file.ts")]);
        let paths = filter_event_paths(event, &filter);
        assert!(paths.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn watch_filter_skips_ignore_files_that_never_end() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().to_path_buf();
        std::fs::write(root.join(".gitignore"), "ignored/**\n").expect("write gitignore");
        std::fs::create_dir_all(root.join("generated")).expect("create generated dir");
        std::os::unix::fs::symlink("/dev/zero", root.join("generated/.ignore"))
            .expect("link .ignore to /dev/zero");
        std::fs::create_dir_all(root.join("packages/web")).expect("create package dir");
        let status = std::process::Command::new("mkfifo")
            .arg(root.join("packages/web/.gitignore"))
            .status()
            .expect("run mkfifo");
        assert!(status.success());
        let config = make_config(&root, OutputFormat::Human, 1, false);

        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let filter = WatchFilter::new(&config);
            let _ = sender.send(filter.gitignores.len());
        });
        let gitignores = receiver
            .recv_timeout(std::time::Duration::from_secs(3))
            .expect("the watch filter must build although ignore files never end");
        assert_eq!(gitignores, 1, "only the regular root .gitignore is read");
    }

    #[test]
    fn watch_filter_project_whitelist_overrides_parent_ignore() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(dir.path().join("packages/web/generated"))
            .expect("create package dir");
        std::fs::write(dir.path().join(".gitignore"), "packages/web/generated/**\n")
            .expect("write root gitignore");
        std::fs::write(
            dir.path().join("packages/web/.gitignore"),
            "!generated/client.ts\n",
        )
        .expect("write nested gitignore");
        let config = make_config(dir.path(), OutputFormat::Human, 1, false);
        let filter = WatchFilter::new(&config);
        let event = make_event(&[&dir.path().join("packages/web/generated/client.ts")]);
        let paths = display_changed_paths(filter_event_paths(event, &filter), dir.path());
        assert_eq!(paths, vec!["packages/web/generated/client.ts"]);
    }

    #[test]
    fn watch_filter_handles_paths_outside_disjoint_nested_gitignores() {
        let dir = tempfile::tempdir().expect("tempdir");
        for package in ["a", "b"] {
            std::fs::create_dir_all(dir.path().join(format!("packages/{package}/src")))
                .expect("create package dir");
            std::fs::write(
                dir.path().join(format!("packages/{package}/.gitignore")),
                "generated/\n",
            )
            .expect("write nested gitignore");
        }
        let config = make_config(dir.path(), OutputFormat::Human, 1, false);
        let filter = WatchFilter::new(&config);
        let event = make_event(&[
            &dir.path().join("packages/a/src/index.ts"),
            &dir.path().join("packages/b/generated/client.ts"),
            &dir.path().join("src/main.ts"),
        ]);
        let paths = display_changed_paths(filter_event_paths(event, &filter), dir.path());
        assert_eq!(paths, vec!["packages/a/src/index.ts", "src/main.ts"]);
    }

    #[test]
    fn watch_filter_does_not_apply_nested_gitignore_to_sibling_with_shared_prefix() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(dir.path().join("packages/pkg")).expect("create pkg dir");
        std::fs::create_dir_all(dir.path().join("packages/pkg-extra/generated"))
            .expect("create pkg-extra dir");
        std::fs::write(dir.path().join("packages/pkg/.gitignore"), "generated/\n")
            .expect("write nested gitignore");
        let config = make_config(dir.path(), OutputFormat::Human, 1, false);
        let filter = WatchFilter::new(&config);
        let event = make_event(&[
            &dir.path().join("packages/pkg/generated/client.ts"),
            &dir.path().join("packages/pkg-extra/generated/client.ts"),
        ]);
        let paths = display_changed_paths(filter_event_paths(event, &filter), dir.path());
        assert_eq!(paths, vec!["packages/pkg-extra/generated/client.ts"]);
    }

    #[test]
    fn watch_filter_rejects_ignored_config_files() {
        let root = PathBuf::from("/project");
        let config = make_config_with_ignores(
            &root,
            OutputFormat::Human,
            1,
            false,
            vec!["package.json".to_string()],
        );
        let filter = WatchFilter::new(&config);
        let event = make_event(&[Path::new("/project/package.json")]);
        let paths = filter_event_paths(event, &filter);
        assert!(paths.is_empty());
    }

    #[test]
    fn watch_filter_applies_production_ignore_only_in_production_mode() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().to_path_buf();
        let mut config = make_config(&root, OutputFormat::Human, 1, true);
        config.production_ignore = vec!["scripts/**".to_string()];
        let seed = root.join("scripts/seed.ts");
        let index = root.join("src/index.ts");

        let default_filter =
            WatchFilter::new_with_global_gitignore(&config, ignore::gitignore::Gitignore::empty());
        assert!(
            default_filter.allows(&seed),
            "the default run watches scripts/"
        );

        config.runtime = config.runtime.with(ResolvedConfigFlags::PRODUCTION);
        let production_filter =
            WatchFilter::new_with_global_gitignore(&config, ignore::gitignore::Gitignore::empty());
        assert!(
            !production_filter.allows(&seed),
            "production mode drops scripts/"
        );
        assert!(production_filter.allows(&index));
    }

    #[test]
    fn root_lifecycle_detaches_and_reattaches() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().join("project");
        std::fs::create_dir(&root).expect("create root");
        let resolve = resolver(&root, &[], &[]);
        let opts = make_watch_options(&root, &resolve);
        let mut state = WatchLoopState::new(&opts, load_watch_config(&opts).unwrap()).unwrap();
        let now = Instant::now();
        state.handle(&opts, now, Input::Paths(vec![root.join("index.ts")]));
        std::fs::remove_dir(&root).expect("remove root");
        state.check_root(&opts, now + DEBOUNCE_WINDOW).unwrap();
        assert!(state.core.detached);
        assert!(state.watcher.is_none());

        std::fs::create_dir(&root).expect("recreate root");
        state.check_root(&opts, now + ROOT_POLL_INTERVAL).unwrap();
        assert!(!state.core.detached);
        assert!(state.watcher.is_some());
        assert!(state.config.session.is_some());
    }

    /// A branch switch can remove the watch root and then put a link to
    /// another directory in its place. The watch must stop, and must not
    /// load the config of the link target or attach to it again.
    #[cfg(unix)]
    #[test]
    fn root_lifecycle_stops_when_the_root_becomes_a_link_to_another_directory() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().join("project");
        std::fs::create_dir(&root).expect("create root");
        let elsewhere = temp.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).expect("create other dir");
        let resolve = resolver(&root, &[], &[]);
        let opts = make_watch_options(&root, &resolve);
        let mut state = WatchLoopState::new(&opts, load_watch_config(&opts).unwrap()).unwrap();
        std::fs::remove_dir(&root).expect("remove root");
        state
            .check_root(&opts, Instant::now())
            .expect("the root is absent");
        assert!(state.core.detached);
        std::os::unix::fs::symlink(&elsewhere, &root).expect("link root");
        let outcome = state.check_root(&opts, Instant::now());

        assert_eq!(outcome, Err(exit_invalid_input()), "the watch stops");
        assert!(
            state.watcher.is_none(),
            "the watch does not attach to the target"
        );
        assert_eq!(
            state.config.config.root, state.canonical_root,
            "the watch does not load the config of the link target"
        );
    }

    #[cfg(unix)]
    #[test]
    fn require_unmoved_root_refuses_a_root_below_a_replaced_parent() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().join("repo").join("packages").join("app");
        std::fs::create_dir_all(&root).expect("create root");
        let canonical_root = dunce::canonicalize(&root).expect("canonical root");
        let elsewhere = temp.path().join("elsewhere");
        std::fs::create_dir_all(elsewhere.join("app")).expect("create other dir");

        assert_eq!(
            require_unmoved_root(&root, &canonical_root),
            Ok(RootPresence::Present)
        );
        std::fs::remove_dir_all(temp.path().join("repo").join("packages")).expect("remove");
        std::os::unix::fs::symlink(&elsewhere, temp.path().join("repo").join("packages"))
            .expect("link parent");
        assert!(require_unmoved_root(&root, &canonical_root).is_err());
        std::fs::remove_file(temp.path().join("repo").join("packages")).expect("unlink");
        assert_eq!(
            require_unmoved_root(&root, &canonical_root),
            Ok(RootPresence::Absent)
        );
    }

    fn make_config(
        root: &Path,
        output: OutputFormat,
        threads: usize,
        quiet: bool,
    ) -> fallow_config::ResolvedConfig {
        make_config_with_ignores(root, output, threads, quiet, Vec::new())
    }

    fn make_config_with_ignores(
        root: &Path,
        output: OutputFormat,
        threads: usize,
        quiet: bool,
        ignore_patterns: Vec<String>,
    ) -> fallow_config::ResolvedConfig {
        FallowConfig {
            shared_state_allowlist: Vec::new(),
            schema: None,
            minimum_version: None,
            extends: vec![],
            entry: vec![],
            support_entry: vec![],
            ignore_patterns,
            ignore_workspaces: vec![],
            ignore_findings: vec![],
            framework: vec![],
            workspaces: None,
            ignore_dependencies: vec![],
            ignore_binaries: vec![],
            ignore_command_entries: vec![],
            ignore_unresolved_imports: vec![],
            ignore_exports: vec![],
            ignore_catalog_references: vec![],
            ignore_dependency_overrides: vec![],
            ignore_exports_used_in_file: fallow_config::IgnoreExportsUsedInFileConfig::default(),
            keep_export_tags: fallow_config::KeepExportTags::default(),
            used_class_members: vec![],
            ignore_decorators: vec![],
            unused_component_props: fallow_config::UnusedComponentPropsConfig::default(),
            circular_dependencies: fallow_config::CircularDependenciesConfig::default(),
            effect: fallow_config::EffectConfig::default(),
            test_only_exports: fallow_config::TestOnlyExportsConfig::default(),
            low_signal_tests: fallow_config::LowSignalTestsConfig::default(),
            duplication: fallow_config::DuplicationConfig::default(),
            similar_code: fallow_config::SimilarCodeConfig::default(),
            mutation: fallow_config::MutationConfig::default(),
            health: fallow_config::HealthConfig::default(),
            type_aware: fallow_config::TypeAwareConfig::default(),
            rules: fallow_config::RulesConfig::default(),
            boundaries: fallow_config::BoundaryConfig::default(),
            production: false.into(),
            plugins: vec![],
            rule_packs: vec![],
            banned_dependencies: fallow_config::BannedDependenciesConfig::default(),
            dynamically_loaded: vec![],
            contract_consumers: vec![],
            markup_extensions: vec![],
            overrides: vec![],
            audit: fallow_config::AuditConfig::default(),
            baselines: fallow_config::BaselinesConfig::default(),
            codeowners: None,
            public_packages: vec![],
            flags: fallow_config::FlagsConfig::default(),
            security: fallow_config::SecurityConfig::default(),
            fix: fallow_config::FixConfig::default(),
            resolve: fallow_config::ResolveConfig::default(),
            sealed: false,
            include_entry_exports: false,
            show_cascade: false,
            auto_imports: false,
            credit_merged_namespaces: false,
            fail_on_parse_error: false,
            cache: fallow_config::CacheConfig::default(),
            paths: fallow_config::ConfigPaths::default(),
            outside_keys: fallow_config::OutsideKeys::default(),
            production_sources: fallow_config::ProductionSources::default(),
            code: None,
        }
        .resolve(root.to_path_buf(), output, threads, false, quiet, None)
    }

    /// A project with `config` as its `.fallowrc.json`.
    fn watch_project(config: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("project");
        std::fs::create_dir(dir.path().join(".git")).expect("git marker");
        std::fs::write(dir.path().join("package.json"), "{}").expect("package.json");
        std::fs::write(dir.path().join(".fallowrc.json"), config).expect("config");
        dir
    }

    /// The resolve step of `fallow watch` with `args` on `root`, through the
    /// translator of the CLI, with the variables `env`.
    fn resolver(
        root: &Path,
        args: &[&str],
        env: &[(&str, &str)],
    ) -> impl Fn() -> Result<ResolvedRun, ExitCode> + use<> {
        resolver_with_cwd(root, args, env, None)
    }

    fn resolver_with_cwd(
        root: &Path,
        args: &[&str],
        env: &[(&str, &str)],
        cwd: Option<&Path>,
    ) -> impl Fn() -> Result<ResolvedRun, ExitCode> + use<> {
        use clap::Parser as _;
        let root_arg = root.display().to_string();
        let mut argv = vec!["fallow", "watch", "--root", root_arg.as_str()];
        argv.extend_from_slice(args);
        let cli = crate::cli_args::Cli::try_parse_from(argv).expect("argv parses");
        let env = fallow_config::EnvSnapshot::from_pairs(env, cwd);
        let inputs =
            crate::run_inputs::command_run_inputs(&cli, env).expect("watch resolves a run");
        move || fallow_engine::resolved_run::resolve_run(&inputs).map_err(|_| exit_invalid_input())
    }

    fn make_watch_options<'a>(
        root: &'a Path,
        resolve: &'a dyn Fn() -> Result<ResolvedRun, ExitCode>,
    ) -> WatchOptions<'a> {
        WatchOptions {
            root,
            config_path: &None,
            output: OutputFormat::Json,
            json_style: crate::json_style::JsonStyle::Compact,
            flags: WatchFlags::QUIET,
            resolve,
            type_aware: None,
            type_aware_projects: &[],
            type_aware_require: None,
            baseline: None,
            no_baseline: false,
        }
    }

    #[test]
    fn watch_accepts_workspace_manifests_and_selected_config() {
        let dir = watch_project("{}");
        let root = dunce::canonicalize(dir.path()).unwrap();
        let manifest = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
            .join("../../tests/fixtures/pnpm-nested-workspace-members/pnpm-workspace.yaml");
        std::fs::copy(manifest, root.join("pnpm-workspace.yaml")).unwrap();
        let custom = root.join("ci/settings.json");
        std::fs::create_dir(root.join("ci")).unwrap();
        std::fs::write(&custom, "{}").unwrap();
        let spelled = root.join("ci/../ci/settings.json");
        let resolve = resolver(&root, &["--config", spelled.to_str().unwrap()], &[]);
        let opts = make_watch_options(&root, &resolve);
        let filter = load_watch_config(&opts).unwrap().event_filter();
        for path in [
            "pnpm-workspace.yaml",
            "deno.json",
            "deno.jsonc",
            "ci/settings.json",
        ] {
            assert!(filter.allows(&root.join(path)), "{path}");
        }
        assert!(!filter.allows(&root.join("other/settings.json")));
        let opened = notify::Event::new(EventKind::Access(notify::event::AccessKind::Open(
            notify::event::AccessMode::Read,
        )))
        .add_path(custom);
        assert!(filter_event_paths(opened, &filter).is_empty());
    }

    #[test]
    fn watch_external_selected_config_receives_atomic_replacement() {
        let project = watch_project("{}");
        let root = dunce::canonicalize(project.path()).unwrap();
        let shared = tempfile::tempdir().unwrap();
        let parent = dunce::canonicalize(shared.path()).unwrap();
        let path = parent.join("settings.json");
        std::fs::write(&path, "{}").unwrap();
        let resolve = resolver(&root, &["--config", path.to_str().unwrap()], &[]);
        let selected = Some(path.clone());
        let mut opts = make_watch_options(&root, &resolve);
        opts.config_path = &selected;
        let mut state = WatchLoopState::new(&opts, load_watch_config(&opts).unwrap()).unwrap();
        let replacement = parent.join("next.json");
        std::fs::write(&replacement, r#"{"production":true}"#).unwrap();
        std::fs::rename(replacement, &path).unwrap();
        assert_config_event(&state, &path);
        state.refresh(&opts, Instant::now());
        assert!(state.config.config.production());
    }

    #[test]
    fn watch_external_selected_config_recovers_missing_cwd_relative_file() {
        let project = watch_project("{}");
        let root = dunce::canonicalize(project.path()).unwrap();
        let shared = tempfile::tempdir().unwrap();
        let cwd = dunce::canonicalize(shared.path()).unwrap();
        let path = cwd.join("settings.json");
        std::fs::write(&path, "{}").unwrap();
        let resolve = resolver_with_cwd(&root, &["--config", "settings.json"], &[], Some(&cwd));
        let selected = Some(PathBuf::from("settings.json"));
        let mut opts = make_watch_options(&root, &resolve);
        opts.config_path = &selected;
        let config = load_watch_config(&opts).unwrap();
        std::fs::remove_file(&path).unwrap();
        let state = WatchLoopState::new(&opts, config).unwrap();
        std::fs::write(&path, "{}").unwrap();
        assert_config_event(&state, &path);
    }

    #[cfg(unix)]
    #[test]
    fn watch_external_selected_config_tracks_retargeted_symlink() {
        let project = watch_project("{}");
        let root = dunce::canonicalize(project.path()).unwrap();
        let shared = tempfile::tempdir().unwrap();
        let parent = dunce::canonicalize(shared.path()).unwrap();
        let first = parent.join("first/settings.json");
        let second = parent.join("second/settings.json");
        for path in [&first, &second] {
            std::fs::create_dir(path.parent().unwrap()).unwrap();
        }
        std::fs::write(&first, "{}").unwrap();
        std::fs::write(&second, r#"{"production":true}"#).unwrap();
        let links = tempfile::tempdir().unwrap();
        let physical = dunce::canonicalize(links.path()).unwrap().join("settings");
        let nested = links.path().join("nested");
        std::fs::create_dir(&physical).unwrap();
        std::fs::create_dir(&nested).unwrap();
        let alias = parent.join("configs");
        std::os::unix::fs::symlink(nested, &alias).unwrap();
        let selected = alias.join("../settings/settings.json");
        std::os::unix::fs::symlink(&first, &selected).unwrap();
        let resolve = resolver(&root, &["--config", selected.to_str().unwrap()], &[]);
        let opts = make_watch_options(&root, &resolve);
        let mut state = WatchLoopState::new(&opts, load_watch_config(&opts).unwrap()).unwrap();

        let next_link = root.join("next-link");
        std::os::unix::fs::symlink(&second, &next_link).unwrap();
        std::fs::rename(next_link, &selected).unwrap();
        assert_config_event(&state, &physical.join("settings.json"));
        reanalyze(&mut state, &opts, selected);
        assert!(state.config.config.production());

        let replacement = second.with_extension("tmp");
        std::fs::write(&replacement, "{}").unwrap();
        std::fs::rename(replacement, &second).unwrap();
        assert_config_event(&state, &second);
    }

    #[cfg(unix)]
    #[test]
    fn watch_external_selected_config_recovers_dangling_symlink_target() {
        let project = watch_project("{}");
        let root = dunce::canonicalize(project.path()).unwrap();
        let shared = tempfile::tempdir().unwrap();
        let target = dunce::canonicalize(shared.path())
            .unwrap()
            .join("settings.json");
        std::fs::write(&target, "{}").unwrap();
        let selected = root.join("settings.json");
        std::os::unix::fs::symlink(&target, &selected).unwrap();
        let resolve = resolver(&root, &["--config", selected.to_str().unwrap()], &[]);
        let opts = make_watch_options(&root, &resolve);
        let config = load_watch_config(&opts).unwrap();
        std::fs::remove_file(&target).unwrap();
        let state = WatchLoopState::new(&opts, config).unwrap();

        std::fs::write(&target, r#"{"production":true}"#).unwrap();
        assert_config_event(&state, &target);
    }

    fn assert_config_event(state: &WatchLoopState, path: &Path) {
        let parent = path.parent().unwrap();
        assert!(
            state.watcher.as_ref().unwrap().config_dirs.contains(parent),
            "missing directory subscription for {path:?}",
        );
        let event = notify::Event::new(notify::EventKind::Any).add_path(path.to_owned());
        let paths = filter_event_paths(event, &state.filter.lock().unwrap());
        assert_eq!(paths, [path]);
        assert!(
            !state
                .filter
                .lock()
                .unwrap()
                .allows(&parent.join("unselected.ts"))
        );
    }

    #[test]
    fn reload_config_successfully_replaces_previous_config() {
        let dir = watch_project(r#"{"production":false}"#);
        let resolve = resolver(dir.path(), &[], &[]);
        let opts = make_watch_options(dir.path(), &resolve);
        let mut state = WatchLoopState::new(&opts, load_watch_config(&opts).unwrap()).unwrap();
        assert!(!state.config.config.production());

        std::fs::write(dir.path().join(".fallowrc.json"), r#"{"production":true}"#)
            .expect("config");
        state.refresh(&opts, Instant::now());
        assert!(state.config.config.production());
    }

    #[test]
    fn reload_config_applies_include_entry_exports_override() {
        let dir = watch_project("{}");
        let resolve = resolver(dir.path(), &["--include-entry-exports"], &[]);
        let opts = make_watch_options(dir.path(), &resolve);
        let mut state = WatchLoopState::new(&opts, load_watch_config(&opts).unwrap()).unwrap();
        std::fs::write(dir.path().join(".fallowrc.json"), r#"{"production":false}"#)
            .expect("config");
        state.refresh(&opts, Instant::now());
        assert!(
            state.config.config.include_entry_exports(),
            "CLI flag should OR into reloaded config"
        );
    }

    #[test]
    fn the_watch_config_load_lets_no_production_beat_the_config() {
        let dir = watch_project(r#"{"production":true}"#);
        let resolve = resolver(dir.path(), &["--no-production"], &[]);
        let watch = load_watch_config(&make_watch_options(dir.path(), &resolve)).expect("config");
        assert!(!watch.config.production());
    }

    #[test]
    fn the_watch_config_load_lets_an_off_env_value_beat_the_config() {
        let dir = watch_project(r#"{"production":true}"#);
        let resolve = resolver(dir.path(), &[], &[("FALLOW_PRODUCTION", "false")]);
        let watch = load_watch_config(&make_watch_options(dir.path(), &resolve)).expect("config");
        assert!(!watch.config.production());
    }

    fn reanalyze(state: &mut WatchLoopState, opts: &WatchOptions<'_>, path: PathBuf) {
        let now = Instant::now();
        state.handle(opts, now, Input::Paths(vec![path]));
        state
            .check_root(opts, now + DEBOUNCE_WINDOW)
            .expect("the root did not move");
    }

    #[test]
    fn source_batches_share_a_session_and_rediscover_files() {
        let project = watch_project("{}");
        let root = project.path();
        let resolve = resolver(root, &[], &[]);
        let opts = make_watch_options(root, &resolve);
        let mut state = WatchLoopState::new(&opts, load_watch_config(&opts).unwrap()).unwrap();
        for name in ["first.ts", "second.ts"] {
            let path = root.join(name);
            std::fs::write(&path, "export const value = 1;").unwrap();
            reanalyze(&mut state, &opts, path);
        }
        let session = state.config.session.unwrap();
        assert_eq!(session.files().len(), 2);
        let counts = session.parse_counts();
        assert_eq!(
            counts.modules_parsed + counts.disk_cache_hits + counts.modules_reused,
            3
        );
    }

    #[test]
    fn failed_refresh_keeps_the_active_config_and_filter() {
        let project = watch_project("{}");
        let root = project.path();
        let resolve = resolver(root, &[], &[]);
        let opts = make_watch_options(root, &resolve);
        let mut state = WatchLoopState::new(&opts, load_watch_config(&opts).unwrap()).unwrap();

        let shared = tempfile::tempdir().unwrap();
        let path = shared.path().join("settings.json");
        std::fs::write(&path, r#"{"production":true}"#).unwrap();
        let external = resolver(root, &["--config", path.to_str().unwrap()], &[]);
        let reload = || {
            let run = external()?;
            std::fs::remove_file(&path).unwrap();
            std::fs::remove_dir(shared.path()).unwrap();
            Ok(run)
        };
        reanalyze(
            &mut state,
            &make_watch_options(root, &reload),
            root.join(".fallowrc.json"),
        );
        assert!(
            !state
                .filter
                .lock()
                .unwrap()
                .selected_configs
                .contains(&path)
        );
        assert!(!state.config.config.production());
    }

    #[test]
    fn reanalysis_after_a_config_change_applies_the_new_ignore_patterns_to_the_filter() {
        let dir = watch_project("{}");
        let resolve = resolver(dir.path(), &[], &[]);
        let opts = make_watch_options(dir.path(), &resolve);
        let mut state = WatchLoopState::new(&opts, load_watch_config(&opts).unwrap()).unwrap();
        let generated = state.config.config.root.join("src/generated/client.ts");
        assert!(state.filter.lock().expect("filter").allows(&generated));

        let config_path = dir.path().join(".fallowrc.json");
        std::fs::write(&config_path, r#"{"ignorePatterns":["src/generated/**"]}"#).expect("config");
        reanalyze(&mut state, &opts, config_path);
        assert!(
            !state.filter.lock().expect("filter").allows(&generated),
            "the watch filter must follow the reloaded ignorePatterns"
        );
    }

    #[test]
    fn reload_config_failure_keeps_previous_config() {
        let dir = watch_project(r#"{"production":true}"#);
        let resolve = resolver(dir.path(), &[], &[]);
        let opts = make_watch_options(dir.path(), &resolve);
        let mut state = WatchLoopState::new(&opts, load_watch_config(&opts).unwrap()).unwrap();
        let fail = || Err(exit_invalid_input());
        state.refresh(&make_watch_options(dir.path(), &fail), Instant::now());
        assert!(state.config.config.production());
    }

    #[test]
    fn watch_filter_admits_ignored_manifest_and_keeps_nested_kept_gitignore() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        let legacy = root.join("packages/legacy");
        let kept = legacy.join("kept");
        for (dir, name) in [(&legacy, "@app/legacy"), (&kept, "@app/kept")] {
            std::fs::create_dir_all(dir.join("src")).expect("create src");
            std::fs::write(dir.join("package.json"), format!(r#"{{"name":"{name}"}}"#))
                .expect("workspace manifest");
        }
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"root","private":true,"workspaces":["packages/legacy","packages/legacy/kept"]}"#,
        )
        .expect("write root package.json");
        std::fs::write(kept.join(".gitignore"), "generated.ts\n").expect("write kept .gitignore");
        std::fs::write(kept.join("src/generated.ts"), "export const g = 1;\n")
            .expect("write generated.ts");
        let config = fallow_config::FallowConfig {
            ignore_workspaces: vec!["@app/legacy".to_owned()],
            ..Default::default()
        }
        .resolve(root.to_path_buf(), OutputFormat::Human, 1, true, true, None);
        let filter =
            WatchFilter::new_with_global_gitignore(&config, ignore::gitignore::Gitignore::empty());
        assert!(filter.allows(&root.join("packages/legacy/package.json")));
        assert!(!filter.allows(&root.join("packages/legacy/src/index.ts")));
        assert!(!filter.allows(&root.join("packages/legacy/kept/src/generated.ts")));
    }

    #[test]
    fn bare_relative_baseline_path_never_yields_empty_external_dir() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().to_path_buf();
        let config = make_config(&root, OutputFormat::Human, 1, false);
        let mut filter = WatchFilter::new(&config);
        insert_selected_path(&mut filter.selected_configs, Path::new("saved.json"));
        let dirs = filter.external_config_dirs();
        assert!(
            dirs.iter().all(|dir| !dir.as_os_str().is_empty()),
            "external watch dirs must never contain an empty path: {dirs:?}"
        );
        let cwd = std::env::current_dir().expect("cwd");
        let canonical_cwd = dunce::canonicalize(&cwd).unwrap_or(cwd);
        assert!(
            filter.allows(&canonical_cwd.join("saved.json")),
            "filter must admit events for the bare relative baseline file"
        );
    }
}

#[cfg(test)]
#[path = "watch_config_tests.rs"]
mod config_tests;

#[cfg(all(test, unix))]
#[path = "watch_link_tests.rs"]
mod link_tests;
