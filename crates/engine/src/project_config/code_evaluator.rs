//! Engine-owned [`CodeConfigEvaluator`] implementation backed by
//! `fallow-code-mode`, with sound per-process evaluation memoization,
//! pre-discovered workspace hints, and static local-import tracking via
//! `fallow_extract::parse_bounded`.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

use fallow_code_mode::{
    EvalConfigRequest, WorkerError, WorkerErrorKind, WorkerInstallDir, WorkspaceHint,
    evaluate_config_once,
};
use fallow_config::{
    CodeConfigError, CodeConfigErrorKind, CodeConfigErrorLocation, CodeConfigEvaluation,
    CodeConfigEvaluator, CodeConfigRequest, CodeConfigState, CodeEnvInput, CodeFileInput,
    CodeGlobInput, CodeInputs, CodeManifest, CodeRuleMeta, CodeRuntimeInfo, CodeWorkspaceInput,
    Severity, compile_path_glob,
};
use oxc_allocator::Allocator;
use oxc_ast::ast::{Expression, Statement};
use oxc_parser::Parser;
use oxc_span::SourceType;
use rustc_hash::{FxHashMap, FxHashSet};
use sha2::{Digest, Sha256};

const WORKSPACE_MANIFEST_NAMES: [&str; 4] = [
    "package.json",
    "pnpm-workspace.yaml",
    "deno.json",
    "deno.jsonc",
];

const LOCAL_IMPORT_EXTENSIONS: [&str; 6] = ["ts", "mts", "js", "mjs", "cts", "cjs"];

/// Engine evaluator that runs `fallow-code-worker.mjs` through `fallow-code-mode`.
#[derive(Debug, Clone)]
pub struct WorkerEvaluator {
    install_dir: WorkerInstallDir,
    fallback_roots: Vec<PathBuf>,
}

impl WorkerEvaluator {
    pub fn new(install_dir: WorkerInstallDir, fallback_roots: Vec<PathBuf>) -> Self {
        Self {
            install_dir,
            fallback_roots,
        }
    }

    fn worker_cache_dir(&self) -> Option<PathBuf> {
        match &self.install_dir {
            WorkerInstallDir::Cache(dir) => Some(dir.clone()),
            WorkerInstallDir::Ephemeral => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct MemoKey {
    config_path: PathBuf,
    root: PathBuf,
    fallback_roots: Vec<PathBuf>,
}

#[derive(Debug, Clone)]
struct MemoEntry {
    evaluation: CodeConfigEvaluation,
}

fn memo_store() -> &'static Mutex<FxHashMap<MemoKey, MemoEntry>> {
    static STORE: OnceLock<Mutex<FxHashMap<MemoKey, MemoEntry>>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(FxHashMap::default()))
}

impl CodeConfigEvaluator for WorkerEvaluator {
    fn evaluate(
        &self,
        request: &CodeConfigRequest<'_>,
    ) -> Result<CodeConfigEvaluation, Box<CodeConfigError>> {
        let canonical_config =
            dunce::canonicalize(request.path).unwrap_or_else(|_| request.path.to_path_buf());
        let canonical_root =
            dunce::canonicalize(request.root).unwrap_or_else(|_| request.root.to_path_buf());
        let key = MemoKey {
            config_path: canonical_config.clone(),
            root: canonical_root.clone(),
            fallback_roots: self.fallback_roots.clone(),
        };

        // Check sound per-process memo before spawning a worker child.
        if let Some(mut cached) = {
            let guard = memo_store().lock().unwrap_or_else(PoisonError::into_inner);
            guard.get(&key).cloned()
        } && !code_inputs_changed(&canonical_root, &cached.evaluation.state.inputs)
        {
            cached.evaluation.state.worker_cache_dir = self.worker_cache_dir();
            return Ok(cached.evaluation);
        }

        #[cfg(any(test, feature = "testing"))]
        eval_count::record(&canonical_root);

        let workspaces = discover_workspace_hints(&canonical_root);
        let tracked_workspaces: Vec<CodeWorkspaceInput> = workspaces
            .iter()
            .map(|ws| CodeWorkspaceInput {
                name: ws.name.clone(),
                root: ws.root.clone(),
            })
            .collect();
        let manifest_files = collect_workspace_manifest_hashes(&canonical_root);

        let mut worker_req = EvalConfigRequest::new(
            canonical_config.clone(),
            canonical_root.clone(),
            env!("CARGO_PKG_VERSION").to_owned(),
            self.install_dir.clone(),
        );
        worker_req.workspaces = workspaces;
        worker_req.fallback_roots.clone_from(&self.fallback_roots);

        let result = evaluate_config_once(&worker_req).map_err(|err| {
            Box::new(map_worker_error(
                &canonical_config,
                &canonical_root,
                tracked_workspaces.clone(),
                manifest_files.clone(),
                err,
            ))
        })?;

        let mut inputs = convert_inputs(result.inputs);
        inputs.workspaces = tracked_workspaces;
        merge_static_local_modules(&canonical_config, &canonical_root, &mut inputs.modules);
        merge_file_inputs(&mut inputs.files, manifest_files);

        let mut rules: Vec<CodeRuleMeta> = result
            .manifest
            .rules
            .into_iter()
            .map(|r| CodeRuleMeta {
                namespace: r.namespace,
                id: r.id,
                severity: r.severity.as_deref().map(parse_severity),
                files: r.files,
                exclude: r.exclude,
            })
            .collect();
        rules.sort_by(|a, b| a.namespace.cmp(&b.namespace).then_with(|| a.id.cmp(&b.id)));

        let evaluation = CodeConfigEvaluation {
            config: result.config,
            state: CodeConfigState {
                manifest: CodeManifest { rules },
                inputs,
                runtime: CodeRuntimeInfo {
                    name: result.runtime.name,
                    version: result.runtime.version,
                },
                config_path: canonical_config,
                fallback_roots: self.fallback_roots.clone(),
                extends_files: Vec::new(),
                load_hook: result.load_hook,
                worker_cache_dir: self.worker_cache_dir(),
            },
        };

        memo_store()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                key,
                MemoEntry {
                    evaluation: evaluation.clone(),
                },
            );
        Ok(evaluation)
    }
}

/// Returns true when any tracked module, `ctx.fs` file, workspace manifest,
/// `ctx.fs.glob` match list, or `ctx.env.get` variable in `inputs` differs from
/// the current host state.
#[must_use]
pub fn code_inputs_changed(root: &Path, inputs: &CodeInputs) -> bool {
    code_inputs_changed_with_env(root, inputs, |name| std::env::var(name).ok())
}

fn code_inputs_changed_with_env(
    root: &Path,
    inputs: &CodeInputs,
    lookup_env: impl Fn(&str) -> Option<String>,
) -> bool {
    for entry in &inputs.modules {
        if hash_path_like_worker(&entry.path) != entry.sha256 {
            return true;
        }
    }
    for entry in &inputs.files {
        if !hash_path_inside_root(root, &entry.path).matches(entry.sha256.as_deref()) {
            return true;
        }
    }
    for glob in &inputs.globs {
        if evaluate_glob_hash(root, &glob.pattern).as_deref() != Some(glob.sha256.as_str()) {
            return true;
        }
    }
    for env_entry in &inputs.env {
        let current = lookup_env(&env_entry.name).map(|value| sha256_hex(value.as_bytes()));
        if current != env_entry.sha256 {
            return true;
        }
    }
    let current_workspaces: Vec<CodeWorkspaceInput> = discover_workspace_hints(root)
        .into_iter()
        .map(|ws| CodeWorkspaceInput {
            name: ws.name,
            root: ws.root,
        })
        .collect();
    current_workspaces != inputs.workspaces
}

fn discover_workspace_hints(root: &Path) -> Vec<WorkspaceHint> {
    let discovered = fallow_config::discover_workspaces(root);
    let mut hints: Vec<WorkspaceHint> = discovered
        .into_iter()
        .map(|ws| {
            let rel = ws
                .root
                .strip_prefix(root)
                .unwrap_or(&ws.root)
                .to_string_lossy()
                .replace('\\', "/");
            WorkspaceHint {
                name: ws.name,
                root: rel,
            }
        })
        .collect();
    hints.sort_by(|a, b| a.root.cmp(&b.root).then_with(|| a.name.cmp(&b.name)));
    hints
}

fn collect_workspace_manifest_hashes(root: &Path) -> Vec<CodeFileInput> {
    WORKSPACE_MANIFEST_NAMES
        .iter()
        .map(|name| {
            let path = root.join(name);
            let sha256 = hash_path_inside_root(root, &path).into_recorded();
            CodeFileInput { path, sha256 }
        })
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
enum ConfinedFileState {
    Missing,
    Hash(String),
    Invalid,
}

impl ConfinedFileState {
    fn matches(&self, recorded: Option<&str>) -> bool {
        match (self, recorded) {
            (Self::Missing, None) => true,
            (Self::Hash(actual), Some(expected)) => actual == expected,
            _ => false,
        }
    }

    fn into_recorded(self) -> Option<String> {
        match self {
            Self::Hash(hash) => Some(hash),
            Self::Missing | Self::Invalid => None,
        }
    }
}

fn hash_path_inside_root(root: &Path, path: &Path) -> ConfinedFileState {
    if fallow_io::read_guard::leaves_root(root, path) {
        return ConfinedFileState::Invalid;
    }
    if let Err(err) = std::fs::symlink_metadata(path) {
        return if err.kind() == std::io::ErrorKind::NotFound {
            ConfinedFileState::Missing
        } else {
            ConfinedFileState::Invalid
        };
    }
    if !fallow_io::read_guard::is_inside_root(root, path) {
        return ConfinedFileState::Invalid;
    }
    let Ok(meta) = std::fs::metadata(path) else {
        return ConfinedFileState::Invalid;
    };
    if meta.is_dir() {
        return ConfinedFileState::Hash("dir".to_owned());
    }
    let Ok(bytes) = fallow_io::read_guard::read_bytes_inside(
        root,
        path,
        fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
    ) else {
        return ConfinedFileState::Invalid;
    };
    ConfinedFileState::Hash(sha256_hex(&bytes))
}

fn hash_path_like_worker(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.is_dir() {
        return Some("dir".to_owned());
    }
    let bytes = fallow_io::read_guard::read_bytes_bounded(
        path,
        fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
    )
    .ok()?;
    Some(sha256_hex(&bytes))
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// Returns the canonical entry path plus every static relative local import
/// reachable from `entry` inside `root`, for failure-cache invalidation.
#[must_use]
pub fn collect_code_config_watch_paths(entry: &Path, root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    merge_static_local_modules(entry, root, &mut files);
    let mut paths: Vec<PathBuf> = files.into_iter().map(|file| file.path).collect();
    paths.sort();
    paths.dedup();
    paths
}

fn literal_dir_prefix(pattern: &str) -> String {
    let norm = pattern.replace('\\', "/");
    let norm = norm.strip_prefix("./").unwrap_or(&norm);
    let segments: Vec<&str> = norm.split('/').collect();
    let mut literal = Vec::new();
    for seg in segments.iter().take(segments.len().saturating_sub(1)) {
        if seg.is_empty() || *seg == "." || *seg == ".." || seg.contains(['*', '?', '[', '{']) {
            break;
        }
        literal.push(*seg);
    }
    literal.join("/")
}

fn dedupe_walk_roots(patterns: &[&str]) -> Vec<String> {
    let mut prefixes: Vec<String> = patterns.iter().map(|p| literal_dir_prefix(p)).collect();
    prefixes.sort();
    prefixes.dedup();
    if prefixes.iter().any(String::is_empty) {
        return vec![String::new()];
    }
    let mut roots: Vec<String> = Vec::new();
    for prefix in prefixes {
        if !roots
            .iter()
            .any(|existing| prefix == *existing || prefix.starts_with(&format!("{existing}/")))
        {
            roots.push(prefix);
        }
    }
    roots
}

pub fn evaluate_glob_matches(root: &Path, pattern_key: &str) -> Option<Vec<String>> {
    let (include_part, exclude_part) = match pattern_key.split_once('\x01') {
        Some((inc, exc)) => (inc, exc),
        None => (pattern_key, ""),
    };
    let include_patterns: Vec<&str> = include_part.split('\0').filter(|p| !p.is_empty()).collect();
    let include_matchers: Vec<_> = include_patterns
        .iter()
        .map(|p| compile_path_glob(p).ok().map(|g| g.compile_matcher()))
        .collect::<Option<Vec<_>>>()?;
    let exclude_matchers: Vec<_> = exclude_part
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(|p| compile_path_glob(p).ok().map(|g| g.compile_matcher()))
        .collect::<Option<Vec<_>>>()?;
    let mut matches = Vec::new();
    for walk_prefix in dedupe_walk_roots(&include_patterns) {
        if walk_prefix.is_empty() {
            walk_glob_dir(root, "", &include_matchers, &exclude_matchers, &mut matches);
        } else {
            let segs: Vec<&str> = walk_prefix.split('/').collect();
            if let Some(start) = resolve_walk_prefix_dir(root, &segs, &exclude_matchers) {
                walk_glob_dir(
                    &start,
                    &walk_prefix,
                    &include_matchers,
                    &exclude_matchers,
                    &mut matches,
                );
            }
        }
    }
    matches.sort();
    matches.dedup();
    Some(matches)
}

fn evaluate_glob_hash(root: &Path, pattern_key: &str) -> Option<String> {
    let matches = evaluate_glob_matches(root, pattern_key)?;
    Some(sha256_hex(matches.join("\0").as_bytes()))
}

/// Descend a literal glob prefix one segment at a time via `read_dir`,
/// requiring an exact case-sensitive real directory (never a symlink).
fn resolve_walk_prefix_dir(
    root: &Path,
    segs: &[&str],
    exclude_matchers: &[globset::GlobMatcher],
) -> Option<PathBuf> {
    let mut cur_dir = root.to_path_buf();
    let mut acc = String::new();
    for seg in segs {
        if matches!(*seg, "node_modules" | ".git") {
            return None;
        }
        if !acc.is_empty() {
            acc.push('/');
        }
        acc.push_str(seg);
        if exclude_matchers.iter().any(|m| m.is_match(&acc)) {
            return None;
        }
        let entries = std::fs::read_dir(&cur_dir).ok()?;
        let mut found = false;
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if entry.file_name().to_str() == Some(*seg)
                && file_type.is_dir()
                && !file_type.is_symlink()
            {
                found = true;
                break;
            }
        }
        if !found {
            return None;
        }
        cur_dir = cur_dir.join(seg);
    }
    Some(cur_dir)
}

fn walk_glob_dir(
    dir: &Path,
    rel_prefix: &str,
    include_matchers: &[globset::GlobMatcher],
    exclude_matchers: &[globset::GlobMatcher],
    out: &mut Vec<String>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if file_type.is_dir() && matches!(name_str, "node_modules" | ".git") {
            continue;
        }
        let rel = if rel_prefix.is_empty() {
            name_str.to_owned()
        } else {
            format!("{rel_prefix}/{name_str}")
        };
        if exclude_matchers.iter().any(|m| m.is_match(&rel)) {
            continue;
        }
        if file_type.is_dir() {
            walk_glob_dir(&entry.path(), &rel, include_matchers, exclude_matchers, out);
        } else if !file_type.is_dir()
            && !file_type.is_symlink()
            && include_matchers.iter().any(|m| m.is_match(&rel))
        {
            out.push(rel);
        }
    }
}

/// Static closure over literal relative specifiers starting at `entry`, parsed
/// via `fallow_extract::parse_bounded` so module tracking stays complete on
/// runtimes without `module.registerHooks` (Node 22.6-22.14, Bun, Deno).
fn merge_static_local_modules(entry: &Path, root: &Path, target: &mut Vec<CodeFileInput>) {
    let mut visited: FxHashSet<PathBuf> = target.iter().map(|f| f.path.clone()).collect();
    let mut queue = VecDeque::new();
    let entry_canonical = dunce::canonicalize(entry).unwrap_or_else(|_| entry.to_path_buf());
    queue.push_back(entry_canonical.clone());

    let mut discovered = Vec::new();
    let mut seen_walk = FxHashSet::default();
    seen_walk.insert(entry_canonical);

    while let Some(current) = queue.pop_front() {
        if !visited.contains(&current) {
            visited.insert(current.clone());
            discovered.push(CodeFileInput {
                sha256: hash_path_like_worker(&current),
                path: current.clone(),
            });
        }
        let Ok(source) = fallow_io::read_guard::read_to_string_bounded(
            &current,
            fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
        ) else {
            continue;
        };
        let Some(parent) = current.parent() else {
            continue;
        };
        for specifier in extract_relative_specifiers(&current, &source) {
            if let Some(resolved) = resolve_local_module(parent, &specifier) {
                let canonical = dunce::canonicalize(&resolved).unwrap_or(resolved);
                if is_tracked_local_path(&canonical, root) && seen_walk.insert(canonical.clone()) {
                    queue.push_back(canonical);
                }
            } else {
                record_missing_local_candidates(
                    parent,
                    &specifier,
                    root,
                    &mut visited,
                    &mut discovered,
                );
            }
        }
    }
    merge_file_inputs(target, discovered);
}

fn is_tracked_local_path(path: &Path, root: &Path) -> bool {
    path.starts_with(root) && !path.components().any(|c| c.as_os_str() == "node_modules")
}

fn record_missing_local_candidates(
    parent: &Path,
    specifier: &str,
    root: &Path,
    visited: &mut FxHashSet<PathBuf>,
    discovered: &mut Vec<CodeFileInput>,
) {
    for candidate in unresolved_local_module_candidates(parent, specifier) {
        if is_tracked_local_path(&candidate, root) && visited.insert(candidate.clone()) {
            discovered.push(CodeFileInput {
                path: candidate,
                sha256: None,
            });
        }
    }
}

pub fn extract_relative_specifiers(path: &Path, source: &str) -> Vec<String> {
    let source_type = SourceType::from_path(path).unwrap_or_else(|_| SourceType::ts());
    fallow_extract::parse_bounded(source, || {
        let allocator = Allocator::default();
        let ret = Parser::new(&allocator, source, source_type).parse();
        let mut specs = Vec::new();
        for stmt in &ret.program.body {
            match stmt {
                Statement::ImportDeclaration(decl) => {
                    if let Some(s) = decl.source.value.as_str()
                        && s.starts_with('.')
                    {
                        specs.push(s.to_owned());
                    }
                }
                Statement::ExportFromDeclaration(decl) => {
                    if let Some(s) = decl.source.value.as_str()
                        && s.starts_with('.')
                    {
                        specs.push(s.to_owned());
                    }
                }
                Statement::ExportAllDeclaration(decl) => {
                    if let Some(s) = decl.source.value.as_str()
                        && s.starts_with('.')
                    {
                        specs.push(s.to_owned());
                    }
                }
                Statement::ExpressionStatement(expr_stmt) => {
                    collect_dynamic_import_specifiers(&expr_stmt.expression, &mut specs);
                }
                _ => {}
            }
        }
        specs
    })
    .unwrap_or_default()
}

fn collect_dynamic_import_specifiers(expr: &Expression<'_>, specs: &mut Vec<String>) {
    match expr {
        Expression::ImportExpression(import_expr) => {
            if let Expression::StringLiteral(lit) = &import_expr.source
                && let Some(s) = lit.value.as_str()
                && s.starts_with('.')
            {
                specs.push(s.to_owned());
            }
        }
        Expression::AwaitExpression(await_expr) => {
            collect_dynamic_import_specifiers(&await_expr.argument, specs);
        }
        _ => {}
    }
}

fn resolve_local_module(base_dir: &Path, specifier: &str) -> Option<PathBuf> {
    let direct = base_dir.join(specifier);
    if direct.is_file() {
        return Some(direct);
    }
    for ext in LOCAL_IMPORT_EXTENSIONS {
        let with_ext = base_dir.join(format!("{specifier}.{ext}"));
        if with_ext.is_file() {
            return Some(with_ext);
        }
    }
    None
}

fn unresolved_local_module_candidates(base_dir: &Path, specifier: &str) -> Vec<PathBuf> {
    let clean = specifier.split(['?', '#']).next().unwrap_or(specifier);
    let normalized = normalize_lexical_module_path(&base_dir.join(clean));
    if normalized.extension().is_some() {
        return vec![normalized];
    }
    LOCAL_IMPORT_EXTENSIONS
        .iter()
        .map(|ext| normalized.with_extension(ext))
        .collect()
}

fn normalize_lexical_module_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn merge_file_inputs(target: &mut Vec<CodeFileInput>, extra: Vec<CodeFileInput>) {
    let mut map: FxHashMap<PathBuf, Option<String>> = target
        .drain(..)
        .map(|entry| (entry.path, entry.sha256))
        .collect();
    for entry in extra {
        map.entry(entry.path).or_insert(entry.sha256);
    }
    let mut sorted: Vec<CodeFileInput> = map
        .into_iter()
        .map(|(path, sha256)| CodeFileInput { path, sha256 })
        .collect();
    sorted.sort_by(|a, b| a.path.cmp(&b.path));
    *target = sorted;
}

fn convert_inputs(inputs: fallow_code_mode::WorkerInputs) -> CodeInputs {
    CodeInputs {
        modules: inputs
            .modules
            .into_iter()
            .map(|f| CodeFileInput {
                path: f.path,
                sha256: f.sha256,
            })
            .collect(),
        files: inputs
            .files
            .into_iter()
            .map(|f| CodeFileInput {
                path: f.path,
                sha256: f.sha256,
            })
            .collect(),
        globs: inputs
            .globs
            .into_iter()
            .map(|g| CodeGlobInput {
                pattern: g.pattern,
                sha256: g.sha256,
            })
            .collect(),
        env: inputs
            .env
            .into_iter()
            .map(|e| CodeEnvInput {
                name: e.name,
                sha256: e.sha256,
            })
            .collect(),
        workspaces: Vec::new(),
        bare_imports: inputs.bare_imports,
    }
}

fn parse_severity(raw: &str) -> Severity {
    match raw {
        "warn" => Severity::Warn,
        "off" => Severity::Off,
        _ => Severity::Error,
    }
}

fn map_worker_error(
    config_path: &Path,
    canonical_root: &Path,
    tracked_workspaces: Vec<CodeWorkspaceInput>,
    manifest_files: Vec<CodeFileInput>,
    err: WorkerError,
) -> CodeConfigError {
    let kind = match err.kind {
        WorkerErrorKind::RuntimeNotFound => CodeConfigErrorKind::RuntimeNotFound,
        WorkerErrorKind::RuntimeTooOld => CodeConfigErrorKind::RuntimeTooOld,
        WorkerErrorKind::EvalFailed => CodeConfigErrorKind::EvalFailed,
        WorkerErrorKind::InvalidExport => CodeConfigErrorKind::InvalidExport,
        WorkerErrorKind::Timeout | WorkerErrorKind::Cancelled => CodeConfigErrorKind::Timeout,
        WorkerErrorKind::Protocol => CodeConfigErrorKind::Protocol,
        WorkerErrorKind::RuleFailed => CodeConfigErrorKind::RuleFailed,
    };
    let inputs = err.inputs.map(|raw| {
        let mut inputs = convert_inputs(*raw);
        inputs.workspaces = tracked_workspaces;
        merge_static_local_modules(config_path, canonical_root, &mut inputs.modules);
        merge_file_inputs(&mut inputs.files, manifest_files);
        Box::new(inputs)
    });
    CodeConfigError {
        kind,
        path: config_path.to_path_buf(),
        message: err.message,
        hint: err.hint,
        location: err.location.map(|loc| CodeConfigErrorLocation {
            path: loc.path,
            line: loc.line,
            col: loc.col,
        }),
        stderr_tail: err.stderr_tail,
        inputs,
    }
}

/// Worker spawn counter keyed by canonical project root, for tests asserting
/// zero spawns on JSON projects and single spawn on `fallow audit --base`.
#[cfg(any(test, feature = "testing"))]
pub mod eval_count {
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, PoisonError};

    use rustc_hash::FxHashMap;

    static SPAWNS: Mutex<Option<FxHashMap<PathBuf, usize>>> = Mutex::new(None);

    pub(super) fn record(root: &Path) {
        let canonical = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        let mut map = SPAWNS.lock().unwrap_or_else(PoisonError::into_inner);
        *map.get_or_insert_with(FxHashMap::default)
            .entry(canonical)
            .or_default() += 1;
    }

    /// Number of code-config worker spawns for `root` in this process.
    #[must_use]
    pub fn worker_spawns(root: &Path) -> usize {
        let canonical = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        SPAWNS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .and_then(|map| map.get(&canonical).copied())
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_inputs_changed_detects_env_transitions() {
        let root = Path::new(".");
        let tracked = CodeInputs {
            env: vec![CodeEnvInput {
                name: "MY_MODE".to_owned(),
                sha256: Some(sha256_hex(b"strict")),
            }],
            ..CodeInputs::default()
        };
        assert!(!code_inputs_changed_with_env(root, &tracked, |name| {
            (name == "MY_MODE").then(|| "strict".to_owned())
        }));
        assert!(code_inputs_changed_with_env(root, &tracked, |name| {
            (name == "MY_MODE").then(|| "relaxed".to_owned())
        }));
        assert!(code_inputs_changed_with_env(root, &tracked, |_| None));
    }

    #[test]
    fn unsupported_glob_pattern_invalidates_cached_inputs() {
        let dir = tempfile::tempdir().expect("tempdir");
        let empty_hash = sha256_hex(b"");
        let tracked = CodeInputs {
            globs: vec![CodeGlobInput {
                pattern: "src/[!z-a]*.ts".to_owned(),
                sha256: empty_hash,
            }],
            ..CodeInputs::default()
        };
        assert!(
            evaluate_glob_hash(dir.path(), "src/[!z-a]*.ts").is_none(),
            "glob patterns rejected by globset must return None instead of hashing empty matches"
        );
        assert!(code_inputs_changed_with_env(dir.path(), &tracked, |_| None));
    }

    #[test]
    fn inputs_files_rejects_outside_root_while_inputs_modules_allows_shared_helpers() {
        let project = tempfile::tempdir().expect("project");
        let outside = tempfile::tempdir().expect("outside");
        let shared_mod = outside.path().join("shared-helper.ts");
        let outside_file = outside.path().join("secret.txt");
        std::fs::write(&shared_mod, "export const x = 1;\n").expect("write mod");
        std::fs::write(&outside_file, "secret\n").expect("write file");

        let shared_mod_hash = sha256_hex(b"export const x = 1;\n");
        let outside_file_hash = sha256_hex(b"secret\n");

        // Monorepo shared module outside root stays valid when unchanged.
        let mod_inputs = CodeInputs {
            modules: vec![CodeFileInput {
                path: shared_mod,
                sha256: Some(shared_mod_hash),
            }],
            ..CodeInputs::default()
        };
        assert!(!code_inputs_changed_with_env(
            project.path(),
            &mod_inputs,
            |_| None
        ));

        // ctx.fs file outside root must never hash as unchanged (fail closed),
        // whether recorded with a digest or as previously missing.
        let file_inputs = CodeInputs {
            files: vec![CodeFileInput {
                path: outside_file.clone(),
                sha256: Some(outside_file_hash),
            }],
            ..CodeInputs::default()
        };
        assert!(code_inputs_changed_with_env(
            project.path(),
            &file_inputs,
            |_| None
        ));

        let missing_to_outside = CodeInputs {
            files: vec![CodeFileInput {
                path: outside_file,
                sha256: None,
            }],
            ..CodeInputs::default()
        };
        assert!(code_inputs_changed_with_env(
            project.path(),
            &missing_to_outside,
            |_| None
        ));

        // A genuinely missing file inside root still matches `None`.
        let missing_inside = CodeInputs {
            files: vec![CodeFileInput {
                path: project.path().join("absent.json"),
                sha256: None,
            }],
            ..CodeInputs::default()
        };
        assert!(!code_inputs_changed_with_env(
            project.path(),
            &missing_inside,
            |_| None
        ));
    }
}
