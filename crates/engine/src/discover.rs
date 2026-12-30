//! Discovery helpers and types exposed through the engine boundary.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Instant;

use fallow_config::{
    IgnoreWorkspacesMatcher, PackageJson, ResolvedConfig, WorkspaceDiagnostic, WorkspaceInfo,
    discover_workspaces, find_undeclared_workspaces_with_workspace_ignores,
};
pub use fallow_types::discover::{DiscoveredFile, EntryPoint, EntryPointSource, FileId};

/// Discovery vocabulary shared with the analysis backend: file extensions,
/// production-exclusion globs, and the hidden directories traversal allows.
pub use crate::core_backend::{
    ALLOWED_HIDDEN_DIRS, PRODUCTION_EXCLUDE_PATTERNS, SOURCE_EXTENSIONS,
};
use rayon::prelude::*;
use rustc_hash::FxHashSet;

use crate::{EngineError, EngineResult, plugins::PluginRegistry};

const UNDECLARED_WORKSPACE_WARNING_PREVIEW: usize = 5;

const SCRIPT_SCOPE_DENYLIST: &[&str] = &[
    ".angular",
    ".astro",
    ".cache",
    ".contentlayer",
    ".docusaurus",
    ".expo",
    ".fallow",
    ".git",
    ".hg",
    ".husky",
    ".idea",
    ".jj",
    ".netlify",
    ".next",
    ".nuxt",
    ".nx",
    ".output",
    ".parcel-cache",
    ".pnpm",
    ".pnpm-store",
    ".react-router",
    ".rollup.cache",
    ".sst",
    ".svelte-kit",
    ".svn",
    ".swc",
    ".tanstack",
    ".turbo",
    ".velite",
    ".vercel",
    ".vinxi",
    ".vite",
    ".vscode",
    ".wrangler",
    ".wxt",
    ".yalc",
    ".yarn",
];

const ENV_WRAPPERS: &[&str] = &["cross-env", "dotenv", "env"];
const NODE_RUNNERS: &[&str] = &["node", "ts-node", "tsx", "babel-node", "bun"];
const SCRIPT_MULTIPLEXERS: &[&str] = &[
    "concurrently",
    "npm-run-all",
    "npm-run-all2",
    "run-s",
    "run-p",
    "run-s2",
    "run-p2",
];
const BUN_RUNTIME_FLAGS: &[&str] = &["--bun", "--watch", "--hot", "--smol", "--no-clear-screen"];

/// Discover workspace packages from the manifests only, through the engine
/// boundary.
///
/// This reads no config, so it ignores the `workspaces.patterns` config key.
/// A caller that has a resolved config uses
/// [`discover_workspace_packages_with_patterns`] with
/// `config.workspace_patterns`. Session-backed flows should prefer
/// [`AnalysisSession::workspaces`](crate::session::AnalysisSession::workspaces)
/// so discovery is reused with the rest of the analysis context.
///
/// The remaining callers run before any config exists (`fallow init`), or on
/// paths that load no config today (`fallow coverage setup`, the base worktree
/// context, and the `scope-workspaces` next step). A config load on these paths
/// would add trust checks and warnings to commands that do not report them.
#[must_use]
pub fn discover_workspace_packages(root: &Path) -> Vec<WorkspaceInfo> {
    discover_workspaces(root)
}

/// Like [`discover_workspace_packages`], with the `workspaces.patterns` of the
/// resolved config added to the manifest patterns.
#[must_use]
pub fn discover_workspace_packages_with_patterns(
    root: &Path,
    workspace_patterns: &[String],
) -> Vec<WorkspaceInfo> {
    fallow_config::discover_workspaces_with_patterns(root, workspace_patterns)
}

/// Like [`discover_workspace_packages_with_patterns`], also excluding
/// workspaces matched by `ignore_workspaces`.
#[must_use]
pub fn discover_workspace_packages_with_ignores(
    root: &Path,
    workspace_patterns: &[String],
    ignore_workspaces: &IgnoreWorkspacesMatcher,
) -> Vec<WorkspaceInfo> {
    fallow_config::discover_workspaces_for_patterns_and_ignores(
        root,
        workspace_patterns,
        ignore_workspaces,
    )
}

/// Discover workspace packages and diagnostics through the engine boundary,
/// applying the resolved config's `ignorePatterns`, `workspaces.patterns`, and
/// `ignoreWorkspaces`.
///
/// This is for CLI/API surfaces that need to render workspace diagnostics but
/// do not otherwise need a full [`AnalysisSession`](crate::session::AnalysisSession).
///
/// # Errors
///
/// Returns an engine error when workspace manifest loading fails.
pub fn discover_workspace_packages_for_config(
    root: &Path,
    config: &ResolvedConfig,
) -> EngineResult<(Vec<WorkspaceInfo>, Vec<WorkspaceDiagnostic>)> {
    fallow_config::discover_workspaces_with_config(
        root,
        &config.ignore_patterns,
        &config.workspace_patterns,
        &config.ignore_workspaces,
    )
    .map_err(|err| EngineError::new(err.to_string()))
}

/// How a [`HiddenDirScope`] matches a hidden directory during the walk.
///
/// Mirrors `fallow_core::discover::HiddenDirMatch`; the two are kept in step
/// by the conversion in `core_backend`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HiddenDirMatch {
    /// Match by directory NAME at any depth beneath the scope root.
    AnyDepth,
    /// Match the exact root-relative directory PATH (issue #461).
    ExactPath,
}

/// Package-scoped hidden directories that source discovery should traverse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HiddenDirScope {
    root: PathBuf,
    dirs: Vec<String>,
    match_mode: HiddenDirMatch,
}

impl HiddenDirScope {
    #[must_use]
    const fn new(root: PathBuf, dirs: Vec<String>) -> Self {
        Self {
            root,
            dirs,
            match_mode: HiddenDirMatch::AnyDepth,
        }
    }

    #[must_use]
    const fn new_exact_paths(root: PathBuf, dirs: Vec<String>) -> Self {
        Self {
            root,
            dirs,
            match_mode: HiddenDirMatch::ExactPath,
        }
    }

    #[must_use]
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    #[must_use]
    pub(crate) fn dirs(&self) -> &[String] {
        &self.dirs
    }

    #[must_use]
    pub(crate) const fn match_mode(&self) -> HiddenDirMatch {
        self.match_mode
    }
}

/// Reusable engine discovery prelude for one resolved project.
#[derive(Debug, Clone)]
pub struct AnalysisDiscovery {
    files: Vec<DiscoveredFile>,
    workspaces: Vec<WorkspaceInfo>,
    root_pkg: Option<PackageJson>,
    config_candidates: Vec<PathBuf>,
    source_diagnostics: Vec<WorkspaceDiagnostic>,
    symlinks: fallow_types::discover::DiscoveredSymlinks,
    production_excluded: Option<crate::core_backend::ProductionExcludedSources>,
    discover_ms: f64,
    workspaces_ms: f64,
}

/// Non-production discovery reconstructed from a production walk's kept and
/// excluded files without walking the filesystem a second time.
#[derive(Debug)]
pub(crate) struct FullDiscoveryFromProduction {
    /// Full non-production discovery (production plus excluded files, config
    /// candidates, symlinks, workspaces, and root manifest).
    pub(crate) discovery: AnalysisDiscovery,
    /// Maps each production `FileId` (`old_id.0 as usize`) to its `FileId` in
    /// `discovery.files()`.
    pub(crate) prod_to_full: Vec<FileId>,
    /// Excluded source files only, assigned dense `FileId(0..len)` for parsing
    /// and parse-cache updates.
    pub(crate) extra_files: Vec<DiscoveredFile>,
    /// Maps each dense `extra_files` index to its `FileId` in `discovery.files()`.
    pub(crate) extra_to_full: Vec<FileId>,
}

impl AnalysisDiscovery {
    fn from_parts(
        sources: crate::core_backend::DiscoveredSources,
        workspaces: Vec<WorkspaceInfo>,
        root_pkg: Option<PackageJson>,
        discover_ms: f64,
        workspaces_ms: f64,
    ) -> Self {
        Self {
            files: sources.files,
            workspaces,
            root_pkg,
            config_candidates: sources.config_candidates,
            source_diagnostics: sources.diagnostics,
            symlinks: sources.symlinks,
            production_excluded: sources.production_excluded,
            discover_ms,
            workspaces_ms,
        }
    }

    /// Reconstruct the full non-production discovery from a production walk's
    /// kept files and captured production-excluded entries.
    ///
    /// Returns `None` when this discovery did not capture production-excluded
    /// entries.
    pub(crate) fn to_non_production_discovery(
        &self,
        scan_config: &ResolvedConfig,
    ) -> Option<FullDiscoveryFromProduction> {
        let excluded = self.production_excluded.as_ref()?;
        let mut excluded_kept = crate::core_backend::filter_production_excluded_sources(
            scan_config,
            excluded.raw_files.clone(),
        );
        excluded_kept.sort_unstable_by(|a, b| fallow_types::cmp_paths(&a.0, &b.0));

        let prod_files = &self.files;
        let total_len = prod_files.len() + excluded_kept.len();
        let mut full_files = Vec::with_capacity(total_len);
        let mut prod_to_full = vec![FileId(0); prod_files.len()];
        let mut extra_files = Vec::with_capacity(excluded_kept.len());
        let mut extra_to_full = Vec::with_capacity(excluded_kept.len());

        let mut p = 0;
        let mut e = 0;
        while p < prod_files.len() || e < excluded_kept.len() {
            let take_prod = match (prod_files.get(p), excluded_kept.get(e)) {
                (Some(pf), Some((ep, _))) => {
                    fallow_types::cmp_paths(&pf.path, ep) != std::cmp::Ordering::Greater
                }
                (Some(_), None) => true,
                (None, Some(_)) => false,
                (None, None) => break,
            };
            let full_id = FileId(full_files.len() as u32);
            if take_prod {
                let pf = &prod_files[p];
                prod_to_full[pf.id.0 as usize] = full_id;
                full_files.push(DiscoveredFile {
                    id: full_id,
                    path: pf.path.clone(),
                    size_bytes: pf.size_bytes,
                });
                p += 1;
            } else {
                let (path, size_bytes) = excluded_kept[e].clone();
                let dense_id = FileId(extra_files.len() as u32);
                extra_files.push(DiscoveredFile {
                    id: dense_id,
                    path: path.clone(),
                    size_bytes,
                });
                extra_to_full.push(full_id);
                full_files.push(DiscoveredFile {
                    id: full_id,
                    path,
                    size_bytes,
                });
                e += 1;
            }
        }

        let mut config_candidates =
            Vec::with_capacity(self.config_candidates.len() + excluded.config_candidates.len());
        config_candidates.extend(self.config_candidates.iter().cloned());
        config_candidates.extend(excluded.config_candidates.iter().cloned());
        config_candidates.sort_unstable();

        let mut symlinks = self.symlinks.clone();
        symlinks.merge(excluded.symlinks.clone());
        symlinks.sort();

        Some(FullDiscoveryFromProduction {
            discovery: Self {
                files: full_files,
                workspaces: self.workspaces.clone(),
                root_pkg: self.root_pkg.clone(),
                config_candidates,
                source_diagnostics: Vec::new(),
                symlinks,
                production_excluded: None,
                discover_ms: 0.0,
                workspaces_ms: 0.0,
            },
            prod_to_full,
            extra_files,
            extra_to_full,
        })
    }

    /// Discovered source files, indexed by stable `FileId` for this session.
    #[must_use]
    pub(crate) fn files(&self) -> &[DiscoveredFile] {
        &self.files
    }

    /// Discovered workspace packages for this session.
    #[must_use]
    pub(crate) fn workspaces(&self) -> &[WorkspaceInfo] {
        &self.workspaces
    }

    pub(crate) fn root_pkg(&self) -> Option<&PackageJson> {
        self.root_pkg.as_ref()
    }

    pub(crate) fn config_candidates(&self) -> &[PathBuf] {
        &self.config_candidates
    }

    /// Source-discovery diagnostics this session's OWN walk produced. Held by
    /// value because a concurrent walk on the same root replaces the process
    /// registry's source-discovery set (issue #2366).
    pub(crate) fn source_diagnostics(&self) -> &[WorkspaceDiagnostic] {
        &self.source_diagnostics
    }

    pub(crate) const fn symlinks(&self) -> &fallow_types::discover::DiscoveredSymlinks {
        &self.symlinks
    }

    pub(crate) fn discover_ms(&self) -> f64 {
        self.discover_ms
    }

    pub(crate) fn workspaces_ms(&self) -> f64 {
        self.workspaces_ms
    }

    /// Consume this discovery prelude and return its source file registry.
    #[must_use]
    pub(crate) fn into_files(self) -> Vec<DiscoveredFile> {
        self.files
    }

    /// Consume this discovery prelude and return its files and symlink facts.
    #[must_use]
    pub(crate) fn into_files_and_symlinks(
        self,
    ) -> (
        Vec<DiscoveredFile>,
        fallow_types::discover::DiscoveredSymlinks,
    ) {
        (self.files, self.symlinks)
    }
}

/// Run engine-owned workspace and source discovery for a resolved project.
#[must_use]
pub(crate) fn prepare_analysis_discovery(config: &ResolvedConfig) -> AnalysisDiscovery {
    let read_scopes = crate::core_backend::begin_analysis_read_scopes();
    let workspaces_start = Instant::now();
    let workspaces = fallow_config::discover_workspaces_for_patterns_and_ignores(
        &config.root,
        &config.workspace_patterns,
        &config.ignore_workspaces,
    );
    let workspaces_ms = workspaces_start.elapsed().as_secs_f64() * 1000.0;
    if !workspaces.is_empty() {
        tracing::info!(count = workspaces.len(), "workspaces discovered");
    }
    warn_undeclared_workspaces(config, &workspaces);

    let root_pkg = fallow_config::load_dir_package_json(&config.root);
    let hidden_dir_scopes =
        collect_hidden_dir_scopes(config, root_pkg.as_ref(), &workspaces, &read_scopes);
    let bin_scripts = collect_bin_scripts(config, root_pkg.as_ref(), &workspaces);

    let discover_start = Instant::now();
    let sources =
        discover_files_config_candidates_and_diagnostics(config, &hidden_dir_scopes, &bin_scripts);
    let discover_ms = discover_start.elapsed().as_secs_f64() * 1000.0;

    AnalysisDiscovery::from_parts(sources, workspaces, root_pkg, discover_ms, workspaces_ms)
}

/// The discovery of a new session: `walked` when the project config has
/// preloaded workspaces, else a new walk. `walked` must come from the same
/// decided config and the same preloaded workspaces.
pub(crate) fn session_discovery(
    project_config: &crate::project_config::ProjectConfig,
    walked: Option<AnalysisDiscovery>,
) -> AnalysisDiscovery {
    match (walked, project_config.workspace_discovery_ms) {
        (Some(walked), Some(_)) => walked,
        (_, Some(workspace_discovery_ms)) => prepare_analysis_discovery_with_workspaces(
            &project_config.config,
            &project_config.workspaces,
            workspace_discovery_ms,
        ),
        (_, None) => prepare_analysis_discovery(&project_config.config),
    }
}

/// Run source discovery with workspace metadata already resolved by config load.
///
/// This is the normal [`AnalysisSession`](crate::session::AnalysisSession) path:
/// config loading already expanded workspace globs and collected diagnostics, so
/// source discovery can reuse that set instead of walking workspace manifests a
/// second time.
#[must_use]
pub(crate) fn prepare_analysis_discovery_with_workspaces(
    config: &ResolvedConfig,
    workspaces: &[WorkspaceInfo],
    workspaces_ms: f64,
) -> AnalysisDiscovery {
    let read_scopes = crate::core_backend::begin_analysis_read_scopes();
    if !workspaces.is_empty() {
        tracing::info!(count = workspaces.len(), "workspaces discovered");
    }

    let root_pkg = fallow_config::load_dir_package_json(&config.root);
    let hidden_dir_scopes =
        collect_hidden_dir_scopes(config, root_pkg.as_ref(), workspaces, &read_scopes);
    let bin_scripts = collect_bin_scripts(config, root_pkg.as_ref(), workspaces);

    let discover_start = Instant::now();
    let sources =
        discover_files_config_candidates_and_diagnostics(config, &hidden_dir_scopes, &bin_scripts);
    let discover_ms = discover_start.elapsed().as_secs_f64() * 1000.0;

    AnalysisDiscovery::from_parts(
        sources,
        workspaces.to_vec(),
        root_pkg,
        discover_ms,
        workspaces_ms,
    )
}

fn format_undeclared_workspace_warning(
    root: &Path,
    undeclared: &[WorkspaceDiagnostic],
) -> Option<String> {
    if undeclared.is_empty() {
        return None;
    }

    let preview = undeclared
        .iter()
        .take(UNDECLARED_WORKSPACE_WARNING_PREVIEW)
        .map(|diagnostic| {
            diagnostic
                .path
                .strip_prefix(root)
                .unwrap_or(&diagnostic.path)
                .display()
                .to_string()
                .replace('\\', "/")
        })
        .collect::<Vec<_>>();
    let remaining = undeclared
        .len()
        .saturating_sub(UNDECLARED_WORKSPACE_WARNING_PREVIEW);
    let tail = if remaining > 0 {
        format!(" (and {remaining} more)")
    } else {
        String::new()
    };
    let noun = if undeclared.len() == 1 {
        "directory with package.json is"
    } else {
        "directories with package.json are"
    };
    let guidance = if undeclared.len() == 1 {
        "Add that path to package.json workspaces or pnpm-workspace.yaml if it should be analyzed as a workspace."
    } else {
        "Add those paths to package.json workspaces or pnpm-workspace.yaml if they should be analyzed as workspaces."
    };

    Some(format!(
        "{} {} not declared as {}: {}{}. {}",
        undeclared.len(),
        noun,
        if undeclared.len() == 1 {
            "a workspace"
        } else {
            "workspaces"
        },
        preview.join(", "),
        tail,
        guidance
    ))
}

fn warn_undeclared_workspaces(config: &ResolvedConfig, workspaces: &[WorkspaceInfo]) {
    let root = config.root.as_path();
    let undeclared = find_undeclared_workspaces_with_workspace_ignores(
        root,
        workspaces,
        &config.ignore_patterns,
        &config.ignore_workspaces,
    );
    if undeclared.is_empty() {
        return;
    }

    let existing = fallow_config::workspace_diagnostics_for(config);
    let already_flagged: FxHashSet<PathBuf> = existing
        .iter()
        .map(|diagnostic| {
            dunce::canonicalize(&diagnostic.path).unwrap_or_else(|_| diagnostic.path.clone())
        })
        .collect();
    let mut undeclared: Vec<_> = undeclared
        .into_iter()
        .filter(|diagnostic| {
            let canonical =
                dunce::canonicalize(&diagnostic.path).unwrap_or_else(|_| diagnostic.path.clone());
            !already_flagged.contains(&canonical)
        })
        .collect();
    if undeclared.is_empty() {
        return;
    }
    fallow_config::sort_undeclared_workspaces(&mut undeclared);

    fallow_config::append_workspace_diagnostics(config, undeclared.clone());

    if !config.quiet()
        && let Some(message) = format_undeclared_workspace_warning(root, &undeclared)
    {
        tracing::warn!("{message}");
    }
}

/// Check if a hidden directory name is on the discovery allowlist.
#[must_use]
pub fn is_allowed_hidden_dir(name: &OsStr) -> bool {
    ALLOWED_HIDDEN_DIRS
        .iter()
        .any(|&dir| OsStr::new(dir) == name)
}

fn push_plugin_hidden_dir_scope(
    scopes: &mut Vec<HiddenDirScope>,
    registry: &PluginRegistry,
    pkg: &PackageJson,
    root: &Path,
) {
    let dirs = registry.discovery_hidden_dirs(pkg, root);
    if !dirs.is_empty() {
        scopes.push(HiddenDirScope::new(root.to_path_buf(), dirs));
    }
}

/// Collect plugin, script and package entry hidden directory scopes.
///
/// The caller opens `_read_scopes` before it reads `root_pkg`. A manifest
/// read that comes before the scopes can use the directory of another
/// analysis and reject the manifest.
#[must_use]
fn collect_hidden_dir_scopes(
    config: &ResolvedConfig,
    root_pkg: Option<&PackageJson>,
    workspaces: &[WorkspaceInfo],
    _read_scopes: &crate::core_backend::AnalysisReadScopes,
) -> Vec<HiddenDirScope> {
    let _span = tracing::info_span!("collect_hidden_dir_scopes").entered();
    let registry = PluginRegistry::new(config.external_plugins.clone());
    let mut scopes = Vec::new();

    if let Some(pkg) = root_pkg {
        push_plugin_hidden_dir_scope(&mut scopes, &registry, pkg, &config.root);
        push_script_hidden_dir_scope(&mut scopes, pkg, &config.root, config);
    }

    // Each workspace reads its own manifest and plugin configs, so the
    // workspaces run in parallel. The collect keeps the workspace order.
    let trace = crate::run_beside::TraceContext::current();
    let workspace_scopes: Vec<Vec<HiddenDirScope>> = workspaces
        .par_iter()
        .map(|ws| {
            trace.run(|| {
                let mut ws_scopes = Vec::new();
                if let Some(pkg) = fallow_config::load_dir_package_json(&ws.root) {
                    push_plugin_hidden_dir_scope(&mut ws_scopes, &registry, &pkg, &ws.root);
                    push_script_hidden_dir_scope(&mut ws_scopes, &pkg, &ws.root, config);
                }
                ws_scopes
            })
        })
        .collect();
    scopes.extend(workspace_scopes.into_iter().flatten());
    scopes
}

fn push_script_hidden_dir_scope(
    scopes: &mut Vec<HiddenDirScope>,
    pkg: &PackageJson,
    root: &Path,
    config: &ResolvedConfig,
) {
    if let Some(scope) = build_package_path_scope(pkg, root, config) {
        scopes.push(scope);
    }
}

/// Build the exact-path scope for the hidden directories that a package
/// names: the paths in `package.json#scripts` and the targets of its package
/// entry fields (`main`, `bin`, `exports` and the other fields of
/// `PackageJson::entry_points`).
///
/// A package entry is an entry point, so the walker must reach its file. The
/// file is otherwise never parsed, and each module that it imports is
/// reported as unused. `SCRIPT_SCOPE_DENYLIST` applies to both sources, so an
/// entry under a build output directory such as `.output/` stays unwalked.
fn build_package_path_scope(
    pkg: &PackageJson,
    root: &Path,
    config: &ResolvedConfig,
) -> Option<HiddenDirScope> {
    let mut seen = FxHashSet::default();
    let mut dirs: Vec<String> = Vec::new();
    let mut admit = |path: &str, source: &str| {
        for hidden in extract_hidden_dir_paths(path) {
            if hidden_dir_path_is_denied(&hidden) {
                continue;
            }
            if seen.insert(hidden.clone()) {
                tracing::debug!(
                    dir = %hidden,
                    source = %source,
                    package_root = %root.display(),
                    "inferred hidden_dir_scope from package.json"
                );
                dirs.push(hidden);
            }
        }
    };

    if let Some(scripts) = pkg.run_commands() {
        for (script_name, script_value) in scripts.iter() {
            for cmd in parse_script_value(script_value) {
                for path in cmd.config_args.iter().chain(cmd.file_args.iter()) {
                    admit(path, script_name);
                }
            }
        }
    }
    // The ignore patterns take root-relative paths, and a workspace entry is
    // relative to the workspace.
    let package_prefix = root
        .strip_prefix(&config.root)
        .unwrap_or_else(|_| Path::new(""));
    for entry in pkg.entry_points() {
        let Some(dir_path) = entry_dir_path(&entry) else {
            continue;
        };
        // The walk never reaches an ignored entry file, so its hidden
        // parents stay closed. A `.vite/build/main.js` entry thus does not
        // open the rest of `.vite/`.
        if config
            .ignore_patterns
            .is_match(package_prefix.join(&dir_path))
        {
            continue;
        }
        admit(&format!("{dir_path}/_"), "package entry");
    }

    if dirs.is_empty() {
        None
    } else {
        Some(HiddenDirScope::new_exact_paths(root.to_path_buf(), dirs))
    }
}

/// The part of a package entry path that names concrete directories.
///
/// The path stops before the first component with a `*` wildcard, because an
/// exact-path scope cannot match a pattern: `./src/*/.tools/x.js` gives
/// `src`. A final component stays in the path, because an entry such as
/// `./.tools` can name a directory that resolves to `.tools/index.js`.
/// Returns `None` for an absolute path, or when no concrete component
/// remains.
fn entry_dir_path(entry: &str) -> Option<String> {
    if entry.starts_with(['/', '\\']) || Path::new(entry).is_absolute() {
        return None;
    }
    let mut out = String::new();
    for component in entry.split(['/', '\\']) {
        if component.contains('*') {
            break;
        }
        if component.is_empty() || component == "." {
            continue;
        }
        if !out.is_empty() {
            out.push('/');
        }
        out.push_str(component);
    }
    (!out.is_empty()).then_some(out)
}

/// Whether the last component of a root-relative hidden directory path is on
/// [`SCRIPT_SCOPE_DENYLIST`].
///
/// The denylist names directories, so it is matched against the directory's
/// own name rather than the path that reaches it.
fn hidden_dir_path_is_denied(path: &str) -> bool {
    Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| SCRIPT_SCOPE_DENYLIST.contains(&name))
}

#[derive(Debug, PartialEq, Eq)]
struct ScriptCommand {
    config_args: Vec<String>,
    file_args: Vec<String>,
}

fn parse_script_value(script: &str) -> Vec<ScriptCommand> {
    let mut commands = Vec::new();

    for segment in split_shell_operators(script) {
        let segment = segment.trim();
        if segment.is_empty() {
            continue;
        }
        if let Some(cmd) = parse_command_segment(segment) {
            commands.push(cmd);
        }
    }

    commands
}

fn parse_command_segment(segment: &str) -> Option<ScriptCommand> {
    let tokens: Vec<&str> = segment
        .split_whitespace()
        .map(strip_surrounding_quotes)
        .collect();
    if tokens.is_empty() {
        return None;
    }

    let idx = skip_initial_wrappers(&tokens, 0)?;
    let idx = advance_past_package_manager(&tokens, idx)?;
    let binary = tokens[idx];

    if SCRIPT_MULTIPLEXERS.contains(&binary) {
        return Some(ScriptCommand {
            config_args: Vec::new(),
            file_args: Vec::new(),
        });
    }

    let is_node_runner = NODE_RUNNERS.contains(&binary);
    let (file_args, config_args) = extract_args_for_binary(&tokens, idx + 1, is_node_runner);

    Some(ScriptCommand {
        config_args,
        file_args,
    })
}

fn split_shell_operators(script: &str) -> Vec<&str> {
    let mut segments = Vec::new();
    let mut start = 0;
    let bytes = script.as_bytes();
    let len = bytes.len();
    let mut index = 0;
    let mut in_single_quote = false;
    let mut in_double_quote = false;

    while index < len {
        let byte = bytes[index];

        if byte == b'\'' && !in_double_quote {
            in_single_quote = !in_single_quote;
            index += 1;
            continue;
        }
        if byte == b'"' && !in_single_quote {
            in_double_quote = !in_double_quote;
            index += 1;
            continue;
        }

        if in_single_quote || in_double_quote {
            index += 1;
            continue;
        }

        if let Some(op_len) = shell_operator_len(bytes, index) {
            segments.push(&script[start..index]);
            index += op_len;
            start = index;
            continue;
        }

        index += 1;
    }

    if start < len {
        segments.push(&script[start..]);
    }

    segments
}

fn shell_operator_len(bytes: &[u8], index: usize) -> Option<usize> {
    let byte = bytes[index];
    let next = bytes.get(index + 1).copied();

    if matches!((byte, next), (b'&', Some(b'&')) | (b'|', Some(b'|'))) {
        return Some(2);
    }

    if byte == b';' {
        return Some(1);
    }
    if byte == b'|' && next != Some(b'|') {
        return Some(1);
    }
    if byte == b'&' && next != Some(b'&') {
        return Some(1);
    }

    None
}

fn strip_surrounding_quotes(token: &str) -> &str {
    if token.len() >= 2 {
        let first = token.as_bytes()[0];
        let last = token.as_bytes()[token.len() - 1];
        if (first == b'\'' || first == b'"') && first == last {
            return &token[1..token.len() - 1];
        }
    }
    token
}

fn skip_initial_wrappers(tokens: &[&str], mut index: usize) -> Option<usize> {
    while index < tokens.len() && is_env_assignment(tokens[index]) {
        index += 1;
    }
    if index >= tokens.len() {
        return None;
    }

    while index < tokens.len() && ENV_WRAPPERS.contains(&tokens[index]) {
        index += 1;
        while index < tokens.len() && is_env_assignment(tokens[index]) {
            index += 1;
        }
        if index < tokens.len() && tokens[index] == "--" {
            index += 1;
        }
    }
    if index >= tokens.len() {
        return None;
    }

    Some(index)
}

fn advance_past_package_manager(tokens: &[&str], mut index: usize) -> Option<usize> {
    let token = tokens[index];
    if matches!(token, "npx" | "pnpx" | "bunx") {
        index += 1;
        while index < tokens.len() && tokens[index].starts_with('-') {
            let flag = tokens[index];
            index += 1;
            if matches!(flag, "--package" | "-p") && index < tokens.len() {
                index += 1;
            }
        }
    } else if token == "bun" {
        index += 1;
        let mut saw_runtime_flag = false;
        while index < tokens.len() && BUN_RUNTIME_FLAGS.contains(&tokens[index]) {
            index += 1;
            saw_runtime_flag = true;
        }
        if index >= tokens.len() {
            return None;
        }
        let subcmd = tokens[index];
        if subcmd == "exec" || subcmd == "x" {
            index += 1;
        } else if matches!(subcmd, "run" | "run-script") || !saw_runtime_flag {
            return None;
        }
    } else if matches!(token, "yarn" | "pnpm" | "npm") {
        if index + 1 < tokens.len() {
            let subcmd = tokens[index + 1];
            if subcmd == "exec" || subcmd == "dlx" {
                index += 2;
            } else {
                return None;
            }
        } else {
            return None;
        }
    }
    if index >= tokens.len() {
        return None;
    }

    Some(index)
}

fn extract_args_for_binary(
    tokens: &[&str],
    mut index: usize,
    is_node_runner: bool,
) -> (Vec<String>, Vec<String>) {
    let mut file_args = Vec::new();
    let mut config_args = Vec::new();

    while index < tokens.len() {
        let token = tokens[index];

        if is_node_runner
            && matches!(
                token,
                "-e" | "--eval" | "-p" | "--print" | "-r" | "--require"
            )
        {
            index += 2;
            continue;
        }

        if let Some(config) = extract_config_arg(token, tokens.get(index + 1).copied()) {
            config_args.push(config);
            if token.contains('=') || token.starts_with("--config=") || token.starts_with("-c=") {
                index += 1;
            } else {
                index += 2;
            }
            continue;
        }

        if token.starts_with('-') {
            index += 1;
            continue;
        }

        if looks_like_file_path(token) {
            file_args.push(token.to_string());
        }
        index += 1;
    }

    (file_args, config_args)
}

fn extract_config_arg(token: &str, next: Option<&str>) -> Option<String> {
    if let Some(value) = token.strip_prefix("--config=")
        && !value.is_empty()
    {
        return Some(value.to_string());
    }
    if let Some(value) = token.strip_prefix("-c=")
        && !value.is_empty()
    {
        return Some(value.to_string());
    }
    if matches!(token, "--config" | "-c")
        && let Some(next_token) = next
        && !next_token.starts_with('-')
    {
        return Some(next_token.to_string());
    }
    None
}

fn is_env_assignment(token: &str) -> bool {
    token.find('=').is_some_and(|eq_pos| {
        let name = &token[..eq_pos];
        !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    })
}

fn looks_like_file_path(token: &str) -> bool {
    if !could_be_file_path(token) {
        return false;
    }

    const EXTENSIONS: &[&str] = &[
        ".js", ".ts", ".mjs", ".cjs", ".mts", ".cts", ".jsx", ".tsx", ".json", ".yaml", ".yml",
        ".toml",
    ];
    if EXTENSIONS.iter().any(|ext| token.ends_with(ext)) {
        return true;
    }
    token.starts_with("./")
        || token.starts_with("../")
        || (token.contains('/') && !token.starts_with('@') && !token.contains("://"))
}

fn could_be_file_path(token: &str) -> bool {
    if token.contains("${{") || (token.contains("}}") && !token.contains("{{")) {
        return false;
    }

    if token.contains('\\') {
        return false;
    }

    if let Some(open) = token.find('[') {
        let after_open = &token[open + 1..];
        let close_offset = after_open.find(']');
        if !matches!(close_offset, Some(offset) if offset > 0) {
            return false;
        }
    }

    true
}

/// Extract the root-relative path of every hidden (dot-prefixed) directory
/// component on a relative path.
///
/// Each hidden directory on the path gets its own entry, because the walker
/// filters one component at a time and every hidden level has to be admitted
/// for the next one to be reached: `.foo/.bar/x.js` yields `[".foo",
/// ".foo/.bar"]`. A hidden directory under a visible parent keeps that parent
/// in its entry, so `tools/.bar/x.js` admits nothing named `.bar` anywhere
/// else in the tree (issue #461).
///
/// Mirrors `fallow_core::discover::extract_hidden_dir_paths`.
fn extract_hidden_dir_paths(path: &str) -> Vec<String> {
    let path = Path::new(path);
    if path.is_absolute() {
        return Vec::new();
    }

    let mut hidden = Vec::new();
    let components = path.components().collect::<Vec<_>>();
    if components.iter().any(|component| {
        matches!(
            component,
            std::path::Component::ParentDir | std::path::Component::RootDir
        )
    }) {
        return Vec::new();
    }

    let mut prefix = PathBuf::new();
    for (index, component) in components.iter().enumerate() {
        let std::path::Component::Normal(value) = component else {
            continue;
        };
        if index == components.len().saturating_sub(1) {
            continue;
        }
        prefix.push(value);
        let value = value.to_string_lossy();
        if !value.starts_with('.') || value == "." || value == ".." {
            continue;
        }
        hidden.push(prefix.to_string_lossy().into_owned());
    }

    hidden
}

/// Discover source files and config candidates outside the source set in one traversal.
#[must_use]
pub fn discover_files_and_config_candidates(
    config: &ResolvedConfig,
    additional_hidden_dir_scopes: &[HiddenDirScope],
) -> (Vec<DiscoveredFile>, Vec<PathBuf>) {
    crate::core_backend::discover_files_and_config_candidates(config, additional_hidden_dir_scopes)
}

/// The same traversal, keeping the source-discovery diagnostics it produced.
#[must_use]
fn discover_files_config_candidates_and_diagnostics(
    config: &ResolvedConfig,
    additional_hidden_dir_scopes: &[HiddenDirScope],
    bin_scripts: &crate::core_backend::BinScripts,
) -> crate::core_backend::DiscoveredSources {
    crate::core_backend::discover_files_config_candidates_and_diagnostics(
        config,
        additional_hidden_dir_scopes,
        bin_scripts,
    )
}

/// The extensionless `bin` scripts of the root package and of each workspace
/// package, which the discovery walk admits as JavaScript.
fn collect_bin_scripts(
    config: &ResolvedConfig,
    root_pkg: Option<&PackageJson>,
    workspaces: &[WorkspaceInfo],
) -> crate::core_backend::BinScripts {
    let mut scripts = crate::core_backend::BinScripts::default();
    if let Some(pkg) = root_pkg {
        scripts.add_package(&config.root, &config.root, pkg);
    }
    for ws in workspaces {
        if let Some(pkg) = fallow_config::load_dir_package_json(&ws.root) {
            scripts.add_package(&config.root, &ws.root, &pkg);
        }
    }
    scripts
}

/// The declared extensionless `bin` targets of the root package and of each
/// workspace package, as absolute paths, whether the files exist or not. A
/// change to one of these files can change the discovered source files.
#[must_use]
pub fn declared_bin_script_paths(config: &ResolvedConfig) -> Vec<PathBuf> {
    let _read_scopes = crate::core_backend::begin_analysis_read_scopes();
    let root_pkg = fallow_config::load_dir_package_json(&config.root);
    let workspaces = fallow_config::discover_workspaces_for_patterns_and_ignores(
        &config.root,
        &config.workspace_patterns,
        &config.ignore_workspaces,
    );
    collect_bin_scripts(config, root_pkg.as_ref(), &workspaces)
        .declared_paths()
        .iter()
        .map(|relative| config.root.join(relative))
        .collect()
}

/// Discover the configured and inferred entry points of the root package and
/// of each workspace package.
#[must_use]
pub(crate) fn discover_entry_points(
    config: &ResolvedConfig,
    files: &[DiscoveredFile],
    workspaces: &[WorkspaceInfo],
) -> Vec<EntryPoint> {
    crate::core_backend::discover_entry_points(config, files, workspaces)
}

/// Discover entry points from plugin results.
#[must_use]
pub(crate) fn discover_plugin_entry_points(
    plugin_result: &crate::plugins::AggregatedPluginResult,
    config: &ResolvedConfig,
    files: &[DiscoveredFile],
    workspaces: &[WorkspaceInfo],
) -> Vec<EntryPoint> {
    crate::core_backend::discover_plugin_entry_points(
        plugin_result.backend(),
        config,
        files,
        workspaces,
    )
}

#[cfg(test)]
mod tests {
    use fallow_config::PackageJson;

    use super::{
        ALLOWED_HIDDEN_DIRS, collect_hidden_dir_scopes, extract_hidden_dir_paths,
        is_allowed_hidden_dir,
    };

    /// The project root is a link that the user changes while another analysis
    /// in the process holds its canonical directory pass open.
    #[cfg(unix)]
    #[test]
    fn declared_bins_follow_a_root_link_changed_during_another_analysis() {
        let dir = tempfile::tempdir().expect("tempdir");
        for name in ["a", "b"] {
            let package = dir.path().join(name);
            std::fs::create_dir(&package).expect("package dir");
            let manifest = format!(r#"{{"name":"{name}","bin":"bin/{name}"}}"#);
            std::fs::write(package.join("package.json"), manifest).expect("manifest");
        }
        let link = dir.path().join("current");
        std::os::unix::fs::symlink("a", &link).expect("link to a");
        let config = fallow_config::FallowConfig::default().resolve(
            link.clone(),
            fallow_config::OutputFormat::Json,
            1,
            true,
            true,
            None,
        );

        let _other_analysis = fallow_io::canonical_cache::begin_canonical_dir_pass();
        fallow_io::canonical_cache::canonicalize_dir(&link).expect("canonical root");
        std::fs::remove_file(&link).expect("remove link");
        std::os::unix::fs::symlink("b", &link).expect("link to b");

        let declared = super::declared_bin_script_paths(&config);
        assert!(
            declared.iter().any(|path| path.ends_with("bin/b")),
            "{declared:?}"
        );
    }

    fn hidden_dir_scopes(
        config: &fallow_config::ResolvedConfig,
        pkg: &PackageJson,
    ) -> Vec<super::HiddenDirScope> {
        let read_scopes = crate::core_backend::begin_analysis_read_scopes();
        collect_hidden_dir_scopes(config, Some(pkg), &[], &read_scopes)
    }

    #[test]
    fn hidden_dir_allowlist_is_engine_owned() {
        for dir in ALLOWED_HIDDEN_DIRS {
            assert!(is_allowed_hidden_dir(std::ffi::OsStr::new(dir)));
        }
        assert!(!is_allowed_hidden_dir(std::ffi::OsStr::new(".git")));
    }

    #[test]
    fn plugin_hidden_dir_scopes_are_engine_owned() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = fallow_config::FallowConfig::default().resolve(
            dir.path().to_path_buf(),
            fallow_config::OutputFormat::Human,
            1,
            true,
            true,
            None,
        );
        let pkg: PackageJson = serde_json::from_value(serde_json::json!({
            "devDependencies": {
                "@react-router/dev": "^7.0.0"
            }
        }))
        .expect("valid package fixture");

        let scopes = hidden_dir_scopes(&config, &pkg);

        assert_eq!(scopes.len(), 1);
        assert_eq!(scopes[0].root(), dir.path());
        assert_eq!(scopes[0].dirs(), [".client", ".server"]);
    }

    #[test]
    fn script_hidden_dir_scopes_are_engine_owned() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = fallow_config::FallowConfig::default().resolve(
            dir.path().to_path_buf(),
            fallow_config::OutputFormat::Human,
            1,
            true,
            true,
            None,
        );
        let pkg: PackageJson = serde_json::from_value(serde_json::json!({
            "scripts": {
                "lint": "eslint -c .config/eslint.config.js",
                "build": "tsx ./.scripts/build.ts",
                "cache": "tsx .nx/cache/build.ts",
                "pnpm": "node node_modules/.pnpm/tool/bin.js"
            }
        }))
        .expect("valid package fixture");

        let scopes = hidden_dir_scopes(&config, &pkg);

        assert_eq!(scopes.len(), 1);
        assert_eq!(scopes[0].root(), dir.path());
        let mut dirs = scopes[0].dirs().to_vec();
        dirs.sort();
        assert_eq!(dirs, [".config", ".scripts"]);
    }

    #[test]
    fn package_entry_hidden_dir_scopes_are_exact_paths() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = fallow_config::FallowConfig::default().resolve(
            dir.path().to_path_buf(),
            fallow_config::OutputFormat::Human,
            1,
            true,
            true,
            None,
        );
        let pkg: PackageJson = serde_json::from_value(serde_json::json!({
            "main": ".lib/index.js",
            "bin": { "x": ".tools/x.js" },
            "exports": {
                "./a": "./.dist/.esm/a.js",
                "./*": "./src/*/.glob/x.js"
            },
            "types": "./.typings",
            "module": ".output/server/index.mjs",
            "source": ".cfg/build/main.js",
            "typings": "/abs/.root/x.d.ts"
        }))
        .expect("valid package fixture");

        let scopes = hidden_dir_scopes(&config, &pkg);

        assert_eq!(scopes.len(), 1);
        assert_eq!(scopes[0].match_mode(), super::HiddenDirMatch::ExactPath);
        let mut dirs: Vec<String> = scopes[0]
            .dirs()
            .iter()
            .map(|d| d.replace('\\', "/"))
            .collect();
        dirs.sort();
        assert_eq!(dirs, [".dist", ".dist/.esm", ".lib", ".tools", ".typings"]);
    }

    #[test]
    fn package_entry_in_hidden_dir_is_discovered() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::create_dir_all(root.join(".tools")).expect("create .tools");
        std::fs::create_dir_all(root.join(".lib")).expect("create .lib");
        std::fs::write(
            root.join("package.json"),
            r#"{ "name": "h", "private": true, "bin": { "x": ".tools/x.js" }, "main": "./.lib" }"#,
        )
        .expect("write package.json");
        std::fs::write(root.join(".tools/x.js"), "require('../impl.js');").expect("write x.js");
        std::fs::write(root.join(".lib/index.js"), "module.exports = 1;").expect("write index.js");
        std::fs::write(root.join("impl.js"), "module.exports = 1;").expect("write impl.js");
        let config = fallow_config::FallowConfig::default().resolve(
            root.to_path_buf(),
            fallow_config::OutputFormat::Human,
            1,
            true,
            true,
            None,
        );

        let discovery = super::prepare_analysis_discovery(&config);

        let mut files: Vec<String> = discovery
            .files()
            .iter()
            .map(|file| {
                file.path
                    .strip_prefix(root)
                    .expect("file under root")
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        files.sort();
        assert_eq!(files, [".lib/index.js", ".tools/x.js", "impl.js"]);
    }

    #[test]
    fn hidden_dir_path_extraction_rejects_escape_paths() {
        assert_eq!(
            extract_hidden_dir_paths(".foo/.bar/x.js"),
            vec![
                ".foo".to_string(),
                format!(".foo{}.bar", std::path::MAIN_SEPARATOR)
            ]
        );
        assert!(extract_hidden_dir_paths("../../.config/eslint.config.js").is_empty());
        assert!(extract_hidden_dir_paths(".env").is_empty());
    }
}

#[cfg(test)]
mod workspace_warning_tests {
    use super::{format_undeclared_workspace_warning, warn_undeclared_workspaces};
    use fallow_config::{WorkspaceDiagnostic, WorkspaceDiagnosticKind};
    use std::path::{Path, PathBuf};

    fn diag(root: &Path, relative: &str) -> WorkspaceDiagnostic {
        WorkspaceDiagnostic::new(
            root,
            root.join(relative),
            WorkspaceDiagnosticKind::UndeclaredWorkspace,
        )
    }

    #[test]
    fn undeclared_workspace_warning_is_singular_for_one_path() {
        let root = Path::new("/repo");
        let warning = format_undeclared_workspace_warning(root, &[diag(root, "packages/api")])
            .expect("warning should be rendered");

        assert_eq!(
            warning,
            "1 directory with package.json is not declared as a workspace: packages/api. Add that path to package.json workspaces or pnpm-workspace.yaml if it should be analyzed as a workspace."
        );
    }

    #[test]
    fn undeclared_workspace_warning_summarizes_many_paths() {
        let root = PathBuf::from("/repo");
        let diagnostics = [
            "examples/a",
            "examples/b",
            "examples/c",
            "examples/d",
            "examples/e",
            "examples/f",
        ]
        .into_iter()
        .map(|path| diag(&root, path))
        .collect::<Vec<_>>();

        let warning = format_undeclared_workspace_warning(&root, &diagnostics)
            .expect("warning should be rendered");

        assert_eq!(
            warning,
            "6 directories with package.json are not declared as workspaces: examples/a, examples/b, examples/c, examples/d, examples/e (and 1 more). Add those paths to package.json workspaces or pnpm-workspace.yaml if they should be analyzed as workspaces."
        );
    }

    #[test]
    fn warn_undeclared_workspaces_suppresses_paths_already_flagged_as_malformed() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let pkg_good = dir.path().join("packages").join("good");
        let pkg_bad = dir.path().join("packages").join("bad");
        std::fs::create_dir_all(&pkg_good).unwrap();
        std::fs::create_dir_all(&pkg_bad).unwrap();
        std::fs::write(
            dir.path().join("package.json"),
            r#"{"workspaces": ["packages/*"]}"#,
        )
        .unwrap();
        std::fs::write(pkg_good.join("package.json"), r#"{"name": "good"}"#).unwrap();
        std::fs::write(pkg_bad.join("package.json"), r"{,").unwrap();

        let (workspaces, diagnostics) = fallow_config::discover_workspaces_with_diagnostics(
            dir.path(),
            &fallow_config::IgnorePatternSet::empty(),
        )
        .expect("root package.json is valid");
        assert_eq!(workspaces.len(), 1, "only the valid workspace discovers");
        let config = fallow_config::FallowConfig::default().resolve(
            dir.path().to_path_buf(),
            fallow_config::OutputFormat::Human,
            1,
            true,
            false,
            None,
        );
        fallow_config::stash_workspace_diagnostics(&config, diagnostics);

        warn_undeclared_workspaces(&config, &workspaces);

        let diagnostics = fallow_config::workspace_diagnostics_for(&config);
        let mut malformed = 0;
        let mut undeclared_for_bad = 0;
        for diag in &diagnostics {
            if matches!(
                diag.kind,
                WorkspaceDiagnosticKind::MalformedPackageJson { .. }
            ) && diag.path.ends_with("bad")
            {
                malformed += 1;
            }
            if matches!(diag.kind, WorkspaceDiagnosticKind::UndeclaredWorkspace)
                && diag.path.ends_with("bad")
            {
                undeclared_for_bad += 1;
            }
        }
        assert_eq!(
            malformed, 1,
            "expected one MalformedPackageJson for packages/bad: {diagnostics:?}"
        );
        assert_eq!(
            undeclared_for_bad, 0,
            "warn_undeclared_workspaces must NOT re-flag a path that already \
             carries MalformedPackageJson; got duplicates: {diagnostics:?}"
        );
    }
}
