//! The config sources that the loader merges for one side of a change.
//!
//! The chain starts at the Fallow config file that the loader finds from the
//! analysis root and follows each relative `extends` entry, the same way the
//! loader does. The
//! loader merges objects key by key, and an array or a scalar of a later
//! source replaces the value of an earlier source. Thus the value of a key
//! comes from the last source in merge order that sets it.
//!
//! The detector cannot read every source at the base: an `npm:` package, an
//! `https://` URL, a file outside the repository, or a file that git does not
//! track. Such a source is opaque. A key that no source after the last opaque
//! source sets has an unknown value, and the detector does not compare it.

use std::path::{Path, PathBuf};

use fallow_io::path_guard::lexically_normalized;

use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Map, Value};

/// The loader stops at the same depth.
const MAX_EXTENDS_DEPTH: usize = 10;

/// The result of one file read on one side of the change.
pub enum ConfigRead {
    /// The text of the file.
    Content(String),
    /// The side has no file at the path.
    Missing,
    /// The side cannot read the file, for example a base path outside the
    /// repository.
    Unreadable,
}

/// Callback that evaluates an executable code config into a JSON object map.
pub type CodeConfigEvalFn<'a> = &'a mut dyn FnMut(&Path, &str) -> Option<Map<String, Value>>;

/// Tracked base-revision tree entries under a root directory, separating
/// regular file blobs from non-regular entries (`120000` symlinks, `160000` submodules).
pub(super) struct BaseTreeIndex {
    pub regular_files: Vec<PathBuf>,
    pub non_regular_files: FxHashSet<PathBuf>,
}

impl BaseTreeIndex {
    fn is_non_regular(&self, abs_path: &Path) -> bool {
        if self.non_regular_files.contains(abs_path) {
            return true;
        }
        dunce::canonicalize(abs_path).is_ok_and(|canon| self.non_regular_files.contains(&canon))
    }
}

/// Callback that lists tracked base-revision entries under a root directory.
pub(super) type BaseFileListFn<'a> = &'a dyn Fn(&Path) -> Option<BaseTreeIndex>;

/// List tracked entries in `commit` under `root`, separating regular file blobs
/// (`100644`/`100755`) from symlinks (`120000`) and submodules (`160000`).
/// Returns `None` when `git ls-tree` fails or `root` is outside `git_root`.
pub(super) fn list_base_tree_files(
    git_root: &Path,
    commit: &str,
    root: &Path,
) -> Option<BaseTreeIndex> {
    let canon_git = dunce::canonicalize(git_root).unwrap_or_else(|_| git_root.to_path_buf());
    let rel_root = root
        .strip_prefix(git_root)
        .map(Path::to_path_buf)
        .or_else(|_| {
            let canon_root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
            canon_root.strip_prefix(&canon_git).map(Path::to_path_buf)
        })
        .ok()?;
    let mut command = crate::changed_files::git_command_in(git_root);
    command
        .args(["ls-tree", "-r", "-z", commit])
        .stderr(std::process::Stdio::null());
    if !rel_root.as_os_str().is_empty() {
        command.arg("--").arg(&rel_root);
    }
    let output = command.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let mut regular_files = Vec::new();
    let mut non_regular_files = FxHashSet::default();
    for entry in output.stdout.split(|&b| b == 0) {
        if entry.is_empty() {
            continue;
        }
        let line = String::from_utf8_lossy(entry);
        let Some((header, rel)) = line.split_once('\t') else {
            continue;
        };
        let mut parts = header.split_whitespace();
        let mode = parts.next();
        let kind = parts.next();
        if matches!(mode, Some("100644" | "100755")) && kind == Some("blob") {
            regular_files.push(git_root.join(rel));
        } else if matches!(mode, Some("120000" | "160000")) {
            non_regular_files.insert(git_root.join(rel));
            if canon_git != git_root {
                non_regular_files.insert(canon_git.join(rel));
            }
        }
    }
    Some(BaseTreeIndex {
        regular_files,
        non_regular_files,
    })
}

/// Parameters for resolving head and base config chains in `detect_config_changes`.
pub(super) struct ChainResolveInput<'a> {
    pub root: &'a Path,
    pub stop: &'a Path,
    pub config_file: Option<&'a Path>,
    pub head_code: Option<&'a fallow_config::CodeConfigState>,
    pub changed_files: &'a FxHashSet<PathBuf>,
    pub list_base_files: Option<BaseFileListFn<'a>>,
}

/// Failure details when resolving the head or base config chain.
pub(super) struct ChainResolveError {
    pub side: &'static str,
    pub head: Option<ConfigChain>,
    pub file: PathBuf,
}

/// The config sources of one side, in merge order.
///
/// The merge order keeps only the last copy of a source. A later copy of the
/// same file answers every lookup that an earlier copy can answer, and a later
/// opaque source hides every key that an earlier opaque source hides. Thus a
/// repeated or diamond `extends` graph stays small.
#[derive(Clone)]
pub struct ConfigChain {
    /// Sources in merge order, as indices into `values`. `None` is an opaque
    /// source.
    order: Vec<Option<usize>>,
    /// The path and the value, without `extends`, of each local source.
    values: Vec<(PathBuf, Map<String, Value>)>,
    index: FxHashMap<PathBuf, usize>,
    /// The merge order that each resolved source adds, for a reuse.
    resolved: FxHashMap<usize, Vec<Option<usize>>>,
    /// The sources that resolve now, to stop a cycle.
    active: FxHashSet<usize>,
    /// The text of each local file that the chain read, by absolute path.
    texts: FxHashMap<PathBuf, String>,
    /// The root config file, `None` when the side has no config file.
    root: Option<PathBuf>,
    /// A label of each opaque source in the order of resolution: the
    /// `extends` entry of a package or a URL, else the absolute path. The
    /// order is kept, because a later source wins the merge.
    opaque: Vec<String>,
}

/// The value of one key across the chain.
pub enum Lookup<'a> {
    /// An opaque source can set the key.
    Unknown,
    /// No source sets the key, so the default applies.
    Unset,
    /// The last source that sets the key.
    Set {
        /// The value of the key.
        value: &'a Value,
        /// The file of the source.
        abs: &'a Path,
    },
}

impl ConfigChain {
    fn empty() -> Self {
        Self {
            order: Vec::new(),
            values: Vec::new(),
            index: FxHashMap::default(),
            resolved: FxHashMap::default(),
            active: FxHashSet::default(),
            texts: FxHashMap::default(),
            root: None,
            opaque: Vec::new(),
        }
    }

    /// Resolve the chain of the config file that the loader finds: the first
    /// name in priority order, in `root` and then in each parent directory up
    /// to `stop`.
    ///
    /// # Errors
    ///
    /// The path of that file when it does not parse or cannot be read, so
    /// that no comparison uses a wrong value.
    #[cfg(test)]
    pub fn resolve(
        root: &Path,
        stop: &Path,
        read: &mut dyn FnMut(&Path) -> ConfigRead,
    ) -> Result<Self, PathBuf> {
        Self::resolve_with_code(root, stop, false, read, &mut |_, _| None)
    }

    /// Resolve the config chain, optionally evaluating executable code configs
    /// (`fallow.config.{ts,mts,js,mjs}`) via `eval_code`.
    ///
    /// # Errors
    ///
    /// Returns the offending config path when a config cannot be read, parsed,
    /// or evaluated.
    pub fn resolve_with_code(
        root: &Path,
        stop: &Path,
        allow_code: bool,
        read: &mut dyn FnMut(&Path) -> ConfigRead,
        eval_code: CodeConfigEvalFn<'_>,
    ) -> Result<Self, PathBuf> {
        let names = if allow_code {
            fallow_config::CONFIG_FILE_NAMES
        } else {
            fallow_config::STATIC_CONFIG_FILE_NAMES
        };
        let mut dir = Some(root);
        while let Some(current) = dir {
            for name in names {
                let abs = current.join(name);
                match read(&abs) {
                    ConfigRead::Content(text) => {
                        return Self::from_root_with_code(abs, text, read, eval_code);
                    }
                    ConfigRead::Missing => {}
                    ConfigRead::Unreadable => return Err(abs),
                }
            }
            dir = (current != stop && current.starts_with(stop))
                .then(|| current.parent())
                .flatten();
        }
        Ok(Self::empty())
    }

    /// Resolve the chain of a config file that the run names explicitly
    /// (`--config`). A side without the file has no config file.
    ///
    /// # Errors
    ///
    /// Returns the path of the file when it cannot be read or parsed.
    pub fn resolve_file(
        abs: &Path,
        read: &mut dyn FnMut(&Path) -> ConfigRead,
    ) -> Result<Self, PathBuf> {
        Self::resolve_file_with_code(abs, read, &mut |_, _| None)
    }

    /// Resolve an explicit config file, evaluating code configs through `eval_code`.
    ///
    /// # Errors
    ///
    /// Returns the path of the file when it cannot be read, parsed, or evaluated.
    pub fn resolve_file_with_code(
        abs: &Path,
        read: &mut dyn FnMut(&Path) -> ConfigRead,
        eval_code: CodeConfigEvalFn<'_>,
    ) -> Result<Self, PathBuf> {
        match read(abs) {
            ConfigRead::Content(text) => {
                Self::from_root_with_code(abs.to_path_buf(), text, read, eval_code)
            }
            ConfigRead::Missing => Ok(Self::empty()),
            ConfigRead::Unreadable => Err(abs.to_path_buf()),
        }
    }

    fn from_root_with_code(
        abs: PathBuf,
        text: String,
        read: &mut dyn FnMut(&Path) -> ConfigRead,
        eval_code: CodeConfigEvalFn<'_>,
    ) -> Result<Self, PathBuf> {
        let mut chain = Self::empty();
        let value = if fallow_config::is_code_config_path(&abs) {
            eval_code(&abs, &text)
        } else {
            parse_object(&text)
        };
        let Some(value) = value else {
            return Err(abs);
        };
        chain.texts.insert(abs.clone(), text);
        chain.root = Some(abs.clone());
        chain.order = chain.file_order(abs.clone(), value, read, 0).ok_or(abs)?;
        Ok(chain)
    }

    /// A chain of one config text at `abs`. Every `extends` entry is opaque.
    #[cfg(test)]
    pub fn from_text(abs: &Path, text: &str) -> Option<Self> {
        let mut value = parse_object(text)?;
        let extends = take_extends(&mut value)?;
        let mut chain = Self::empty();
        if !extends.is_empty() {
            chain.order.push(None);
            chain.opaque = extends;
        }
        chain.order.push(Some(0));
        chain.values.push((abs.to_path_buf(), value));
        chain.texts.insert(abs.to_path_buf(), text.to_owned());
        chain.root = Some(abs.to_path_buf());
        Some(chain)
    }

    /// The merge order of one file: its `extends` targets, then the file.
    /// Returns `None` when the `extends` entry has a type that the loader
    /// rejects.
    fn file_order(
        &mut self,
        abs: PathBuf,
        mut value: Map<String, Value>,
        read: &mut dyn FnMut(&Path) -> ConfigRead,
        depth: usize,
    ) -> Option<Vec<Option<usize>>> {
        let extends = take_extends(&mut value)?;
        let dir = abs.parent().map_or_default(Path::to_path_buf);
        let id = self.values.len();
        self.values.push((abs.clone(), value));
        self.index.insert(abs, id);
        self.active.insert(id);
        let mut order = Vec::new();
        for entry in extends {
            for source in self.entry_order(&dir, &entry, read, depth + 1) {
                push_last(&mut order, source);
            }
        }
        push_last(&mut order, Some(id));
        self.active.remove(&id);
        self.resolved.insert(id, order.clone());
        Some(order)
    }

    /// The merge order of one `extends` target. A target that the side cannot
    /// read or parse is opaque, never an empty config. The loader rejects a
    /// cycle, so a cycle is opaque too.
    fn entry_order(
        &mut self,
        dir: &Path,
        entry: &str,
        read: &mut dyn FnMut(&Path) -> ConfigRead,
        depth: usize,
    ) -> Vec<Option<usize>> {
        let local = is_relative_entry(entry)
            .then(|| lexically_normalized(&dir.join(entry)))
            .filter(|_| depth < MAX_EXTENDS_DEPTH);
        let Some(abs) = local else {
            return self.opaque(entry.to_owned());
        };
        if let Some(id) = self.index.get(&abs).copied() {
            if self.active.contains(&id) {
                return self.opaque(abs.display().to_string());
            }
            if let Some(order) = self.resolved.get(&id) {
                return order.clone();
            }
            return self.opaque(abs.display().to_string());
        }
        let text = match read(&abs) {
            ConfigRead::Content(text) => text,
            ConfigRead::Missing | ConfigRead::Unreadable => {
                return self.opaque(abs.display().to_string());
            }
        };
        let Some(value) = parse_object(&text) else {
            return self.opaque(abs.display().to_string());
        };
        match self.file_order(abs.clone(), value, read, depth) {
            Some(order) => {
                self.texts.insert(abs, text);
                order
            }
            None => self.opaque(abs.display().to_string()),
        }
    }

    /// The merge order of an opaque source, with its label recorded.
    fn opaque(&mut self, label: String) -> Vec<Option<usize>> {
        self.opaque.push(label);
        vec![None]
    }

    /// The value of the key that `get` reads from one source object.
    pub fn lookup<'a>(
        &'a self,
        get: impl Fn(&'a Map<String, Value>) -> Option<&'a Value>,
    ) -> Lookup<'a> {
        for source in self.order.iter().rev() {
            let Some((abs, value)) = source.and_then(|id| self.values.get(id)) else {
                return Lookup::Unknown;
            };
            if let Some(found) = get(value) {
                return Lookup::Set { value: found, abs };
            }
        }
        Lookup::Unset
    }

    /// Every local file of the chain, as absolute paths.
    pub fn files(&self) -> impl Iterator<Item = &Path> {
        self.texts.keys().map(PathBuf::as_path)
    }

    /// The text of a local file of the chain.
    pub fn text(&self, abs: &Path) -> Option<&str> {
        self.texts.get(abs).map(String::as_str)
    }

    /// The root config file of the side.
    pub fn root(&self) -> Option<&Path> {
        self.root.as_deref()
    }

    /// The labels of the opaque sources, in the order of resolution.
    pub fn opaque_entries(&self) -> &[String] {
        &self.opaque
    }

    /// The path and the value, without `extends`, of each readable source,
    /// in merge order.
    pub fn local_sources(&self) -> impl DoubleEndedIterator<Item = (&Path, &Map<String, Value>)> {
        self.order
            .iter()
            .flatten()
            .filter_map(|id| self.values.get(*id))
            .map(|(abs, value)| (abs.as_path(), value))
    }

    /// Every source in merge order, with `None` for an opaque source.
    pub fn ordered_sources(&self) -> impl Iterator<Item = Option<(&Path, &Map<String, Value>)>> {
        self.order.iter().map(|source| {
            source
                .and_then(|id| self.values.get(id))
                .map(|(abs, value)| (abs.as_path(), value))
        })
    }
}

/// The path of `abs` with every component below the git root as written. A
/// symlink in the head tree must not move the base read to another file, so
/// only the part of the path up to the git root resolves. A path outside the
/// git root resolves in full.
pub fn literal_path(abs: &Path, git_root: &Path) -> PathBuf {
    let abs = lexically_normalized(abs);
    // The shallowest ancestor wins: a symlink below the git root that points
    // back to it must stay a literal component.
    let ancestors: Vec<&Path> = abs.ancestors().collect();
    for ancestor in ancestors.into_iter().rev() {
        if dunce::canonicalize(ancestor).is_ok_and(|canonical| canonical == git_root)
            && let Ok(rest) = abs.strip_prefix(ancestor)
        {
            return git_root.join(rest);
        }
    }
    dunce::canonicalize(&abs).unwrap_or(abs)
}

/// Append `source` and drop its earlier copy.
fn push_last(order: &mut Vec<Option<usize>>, source: Option<usize>) {
    order.retain(|existing| *existing != source);
    order.push(source);
}

/// A path entry that the loader resolves from the directory of the file.
fn is_relative_entry(entry: &str) -> bool {
    let lower = entry.to_ascii_lowercase();
    !entry.is_empty()
        && !lower.starts_with("npm:")
        && !lower.starts_with("https://")
        && !lower.starts_with("http://")
        && !fallow_types::path_util::is_absolute_path_any_platform(Path::new(entry))
}

/// The `extends` entries of a source, removed from it. Returns `None` for a
/// type that the loader rejects.
fn take_extends(value: &mut Map<String, Value>) -> Option<Vec<String>> {
    match value.remove("extends") {
        None => Some(Vec::new()),
        Some(Value::String(entry)) => Some(vec![entry]),
        Some(Value::Array(entries)) => entries
            .into_iter()
            .map(|entry| match entry {
                Value::String(entry) => Some(entry),
                _ => None,
            })
            .collect(),
        Some(_) => None,
    }
}

/// Parse a config text as JSONC, else as TOML. The text decides the format,
/// not the file name, so a rename from `.fallowrc.json` to `fallow.toml`
/// still parses the base text. An empty or comment-only text is an empty
/// config.
pub fn parse_object(text: &str) -> Option<Map<String, Value>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let value = match fallow_config::jsonc::parse_to_value::<Option<Value>>(text) {
        Ok(Some(value)) => value,
        Ok(None) => return Some(Map::new()),
        Err(_) => fallow_config::toml_input::from_str(text).ok()?,
    };
    match value {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

fn canonical_set(paths: &FxHashSet<PathBuf>) -> FxHashSet<PathBuf> {
    paths
        .iter()
        .map(|p| dunce::canonicalize(p).unwrap_or_else(|_| p.clone()))
        .collect()
}

/// Whether any path in `changed` matches a glob pattern recorded in `globs`.
#[must_use]
#[expect(clippy::implicit_hasher, reason = "internal engine API uses FxHashSet")]
pub fn any_glob_touched(
    globs: &[fallow_config::CodeGlobInput],
    root: &Path,
    changed: &FxHashSet<PathBuf>,
) -> bool {
    let canonical_root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    for glob in globs {
        let include_part = glob
            .pattern
            .split_once('\x01')
            .map_or(glob.pattern.as_str(), |(inc, _)| inc);
        let matchers: Vec<_> = include_part
            .split('\0')
            .filter(|p| !p.is_empty())
            .filter_map(|p| {
                fallow_config::compile_path_glob(p)
                    .ok()
                    .map(|g| g.compile_matcher())
            })
            .collect();
        for changed_path in changed {
            if let Ok(rel) = changed_path
                .strip_prefix(&canonical_root)
                .or_else(|_| changed_path.strip_prefix(root))
            {
                let rel_posix = rel.to_string_lossy().replace('\\', "/");
                if matchers.iter().any(|m| m.is_match(&rel_posix)) {
                    return true;
                }
            }
        }
    }
    false
}

enum StageResult {
    Staged(PathBuf, String),
    AlreadyStaged,
    Failed,
}

fn stage_base_file(
    base_anchor: &Path,
    temp_root: &Path,
    abs_path: &Path,
    read_base: &mut dyn FnMut(&Path) -> Option<String>,
    staged: &mut FxHashSet<PathBuf>,
) -> StageResult {
    let canonical_anchor =
        dunce::canonicalize(base_anchor).unwrap_or_else(|_| base_anchor.to_path_buf());
    let Ok(rel) = abs_path
        .strip_prefix(base_anchor)
        .or_else(|_| abs_path.strip_prefix(&canonical_anchor))
    else {
        return StageResult::Failed;
    };
    let dest = temp_root.join(rel);
    if staged.contains(&dest) {
        return StageResult::AlreadyStaged;
    }
    let Some(text) = read_base(abs_path) else {
        return StageResult::Failed;
    };
    if let Some(parent) = dest.parent()
        && std::fs::create_dir_all(parent).is_err()
    {
        return StageResult::Failed;
    }
    if std::fs::write(&dest, &text).is_err() {
        return StageResult::Failed;
    }
    staged.insert(dest.clone());
    StageResult::Staged(dest, text)
}

/// Recursively stages relative local imports discovered in base JS/TS modules
/// (for example a helper that was renamed or deleted on head).
fn stage_base_static_imports(
    base_anchor: &Path,
    temp_root: &Path,
    entry_abs: &Path,
    entry_text: &str,
    read_base: &mut dyn FnMut(&Path) -> Option<String>,
    staged: &mut FxHashSet<PathBuf>,
) {
    let mut queue = std::collections::VecDeque::new();
    queue.push_back((entry_abs.to_path_buf(), entry_text.to_owned()));
    let mut visited = FxHashSet::default();
    visited.insert(entry_abs.to_path_buf());
    while let Some((current_abs, source)) = queue.pop_front() {
        let Some(parent_dir) = current_abs.parent() else {
            continue;
        };
        for spec in crate::project_config::extract_relative_specifiers(&current_abs, &source) {
            if !spec.starts_with("./") && !spec.starts_with("../") {
                continue;
            }
            for candidate in resolve_base_relative_candidates(parent_dir, &spec) {
                if !visited.insert(candidate.clone()) {
                    continue;
                }
                if let StageResult::Staged(_dest, text) =
                    stage_base_file(base_anchor, temp_root, &candidate, read_base, staged)
                {
                    queue.push_back((candidate, text));
                    break;
                }
            }
        }
    }
}

fn resolve_base_relative_candidates(parent_dir: &Path, specifier: &str) -> Vec<PathBuf> {
    let clean = specifier.split(['?', '#']).next().unwrap_or(specifier);
    let joined = parent_dir.join(clean);
    let normalized = normalize_lexical_path(&joined);
    if normalized.extension().is_some() {
        return vec![normalized];
    }
    let mut candidates = Vec::new();
    for ext in ["ts", "mts", "js", "mjs", "json"] {
        candidates.push(normalized.with_extension(ext));
    }
    for ext in ["ts", "mts", "js", "mjs"] {
        candidates.push(normalized.join(format!("index.{ext}")));
    }
    candidates
}

fn normalize_lexical_path(path: &Path) -> PathBuf {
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

fn stage_base_workspace_manifests(
    anchor: &Path,
    temp_root: &Path,
    root: &Path,
    stop: &Path,
    read_base: &mut dyn FnMut(&Path) -> Option<String>,
    staged: &mut FxHashSet<PathBuf>,
) {
    for dir in [root, stop] {
        for manifest in [
            "package.json",
            "pnpm-workspace.yaml",
            "deno.json",
            "deno.jsonc",
        ] {
            let _ = stage_base_file(anchor, temp_root, &dir.join(manifest), read_base, staged);
        }
    }
    for ws in crate::discover::discover_workspace_packages(root) {
        let _ = stage_base_file(
            anchor,
            temp_root,
            &ws.root.join("package.json"),
            read_base,
            staged,
        );
    }
}

enum BaseCodeEval {
    Resolved(PathBuf, Map<String, Value>),
    Unresolved(PathBuf),
    NotApplicable,
}

struct BaseStagingTarget<'a> {
    root: &'a Path,
    anchor: &'a Path,
    temp_root: &'a Path,
}

fn compile_glob_matchers(part: &str) -> Option<Vec<globset::GlobMatcher>> {
    part.split('\0')
        .filter(|p| !p.is_empty())
        .map(|pat| {
            fallow_config::compile_path_glob(pat)
                .ok()
                .map(|g| g.compile_matcher())
        })
        .collect()
}

fn glob_rel_path(abs_file: &Path, root: &Path, canonical_root: &Path) -> Option<String> {
    let rel = abs_file
        .strip_prefix(root)
        .or_else(|_| abs_file.strip_prefix(canonical_root))
        .ok()?;
    let skipped = rel
        .components()
        .any(|c| matches!(c.as_os_str().to_str(), Some("node_modules" | ".git")));
    (!skipped).then(|| rel.to_string_lossy().replace('\\', "/"))
}

fn stage_base_glob_matches(
    globs: &[fallow_config::CodeGlobInput],
    target: &BaseStagingTarget<'_>,
    base_files: &[PathBuf],
    read_base: &mut dyn FnMut(&Path) -> Option<String>,
    staged: &mut FxHashSet<PathBuf>,
) -> bool {
    let canonical_root =
        dunce::canonicalize(target.root).unwrap_or_else(|_| target.root.to_path_buf());
    for glob in globs {
        let (include_part, exclude_part) = glob
            .pattern
            .split_once('\x01')
            .unwrap_or((glob.pattern.as_str(), ""));
        let Some(include_matchers) = compile_glob_matchers(include_part) else {
            return false;
        };
        let Some(exclude_matchers) = compile_glob_matchers(exclude_part) else {
            return false;
        };
        for abs_file in base_files {
            let Some(rel_posix) = glob_rel_path(abs_file, target.root, &canonical_root) else {
                continue;
            };
            if exclude_matchers.iter().any(|m| m.is_match(&rel_posix)) {
                continue;
            }
            if include_matchers.iter().any(|m| m.is_match(&rel_posix))
                && matches!(
                    stage_base_file(target.anchor, target.temp_root, abs_file, read_base, staged),
                    StageResult::Failed
                )
            {
                return false;
            }
        }
    }
    true
}

fn evaluate_base_code_config(
    input: &ChainResolveInput<'_>,
    head_code_text: Option<&(PathBuf, String)>,
    head_code_value: Option<&Map<String, Value>>,
    read_base: &mut dyn FnMut(&Path) -> Option<String>,
) -> BaseCodeEval {
    let Some(head_code) = input.head_code else {
        return BaseCodeEval::NotApplicable;
    };
    if let Some((head_path, head_text)) = head_code_text
        && let Some(base_text) = read_base(head_path)
    {
        let changed = canonical_set(input.changed_files);
        let any_input_changed = head_code
            .inputs
            .modules
            .iter()
            .chain(head_code.inputs.files.iter())
            .any(|f| {
                let abs = dunce::canonicalize(&f.path).unwrap_or_else(|_| f.path.clone());
                changed.contains(&abs) || input.changed_files.contains(&f.path)
            })
            || any_glob_touched(&head_code.inputs.globs, input.root, &changed);
        if base_text == *head_text && !any_input_changed {
            return match head_code_value {
                Some(map) => BaseCodeEval::Resolved(head_path.clone(), map.clone()),
                None => BaseCodeEval::Unresolved(head_path.clone()),
            };
        }
        return replay_base_code_config_in_tempdir(
            input,
            Some(head_code),
            head_path,
            &base_text,
            read_base,
        );
    }
    // Renamed or alternate base code config file: locate it in base and replay
    // with the same static-import, manifest, and glob reconstruction.
    if let Some((base_path, base_text)) = find_base_code_config(input, read_base) {
        return replay_base_code_config_in_tempdir(input, None, &base_path, &base_text, read_base);
    }
    BaseCodeEval::NotApplicable
}

fn find_base_code_config(
    input: &ChainResolveInput<'_>,
    read_base: &mut dyn FnMut(&Path) -> Option<String>,
) -> Option<(PathBuf, String)> {
    if let Some(explicit) = input.config_file {
        if is_code_config_path(explicit)
            && let Some(text) = read_base(explicit)
        {
            return Some((explicit.to_path_buf(), text));
        }
        return None;
    }
    let mut dir = Some(input.root);
    while let Some(current) = dir {
        for name in fallow_config::CONFIG_FILE_NAMES {
            let candidate = current.join(name);
            if let Some(text) = read_base(&candidate) {
                return is_code_config_path(&candidate).then_some((candidate, text));
            }
        }
        if current == input.stop {
            break;
        }
        dir = current.parent();
    }
    None
}

pub fn is_code_config_path(path: &Path) -> bool {
    matches!(
        path.extension().and_then(std::ffi::OsStr::to_str),
        Some("ts" | "mts" | "js" | "mjs")
    )
}

fn replay_base_code_config_in_tempdir(
    input: &ChainResolveInput<'_>,
    head_code: Option<&fallow_config::CodeConfigState>,
    head_path: &Path,
    base_text: &str,
    read_base: &mut dyn FnMut(&Path) -> Option<String>,
) -> BaseCodeEval {
    let Ok(temp) = tempfile::tempdir() else {
        return BaseCodeEval::Unresolved(head_path.to_path_buf());
    };
    let anchor = if head_path.starts_with(input.stop) {
        input.stop
    } else {
        input.root
    };
    let target = BaseStagingTarget {
        root: input.root,
        anchor,
        temp_root: temp.path(),
    };
    let mut staged = FxHashSet::default();
    let Ok(rel_config) = head_path.strip_prefix(anchor).or_else(|_| {
        let ca = dunce::canonicalize(anchor).unwrap_or_else(|_| anchor.to_path_buf());
        head_path.strip_prefix(ca)
    }) else {
        return BaseCodeEval::Unresolved(head_path.to_path_buf());
    };
    let staged_config = temp.path().join(rel_config);
    if let Some(parent) = staged_config.parent()
        && std::fs::create_dir_all(parent).is_err()
    {
        return BaseCodeEval::Unresolved(head_path.to_path_buf());
    }
    if std::fs::write(&staged_config, base_text).is_err() {
        return BaseCodeEval::Unresolved(head_path.to_path_buf());
    }
    staged.insert(staged_config.clone());

    stage_base_static_imports(
        anchor,
        temp.path(),
        head_path,
        base_text,
        read_base,
        &mut staged,
    );
    let mut cached_base_tree: Option<BaseTreeIndex> = None;
    let mut attempted_files: FxHashSet<PathBuf> = FxHashSet::default();
    attempted_files.insert(head_path.to_path_buf());
    if let Some(head_code) = head_code
        && !stage_head_explicit_inputs(
            input,
            &target,
            head_code,
            head_path,
            &mut cached_base_tree,
            &mut attempted_files,
            read_base,
            &mut staged,
        )
    {
        return BaseCodeEval::Unresolved(head_path.to_path_buf());
    }
    stage_base_workspace_manifests(
        anchor,
        temp.path(),
        input.root,
        input.stop,
        read_base,
        &mut staged,
    );
    let mut staged_glob_patterns: FxHashSet<String> = FxHashSet::default();
    if let Some(head_code) = head_code
        && !head_code.inputs.globs.is_empty()
    {
        if cached_base_tree.is_none() {
            cached_base_tree = input.list_base_files.and_then(|list| list(input.root));
        }
        let Some(base_tree) = &cached_base_tree else {
            return BaseCodeEval::Unresolved(head_path.to_path_buf());
        };
        if !stage_base_glob_matches(
            &head_code.inputs.globs,
            &target,
            &base_tree.regular_files,
            read_base,
            &mut staged,
        ) {
            return BaseCodeEval::Unresolved(head_path.to_path_buf());
        }
        for glob in &head_code.inputs.globs {
            staged_glob_patterns.insert(glob.pattern.clone());
        }
    }
    eval_staged_base_code_config(
        input,
        &target,
        head_path,
        &staged_config,
        cached_base_tree,
        &mut staged_glob_patterns,
        &mut attempted_files,
        read_base,
        &mut staged,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal helper splitting head explicit input staging"
)]
fn stage_head_explicit_inputs(
    input: &ChainResolveInput<'_>,
    target: &BaseStagingTarget<'_>,
    head_code: &fallow_config::CodeConfigState,
    head_path: &Path,
    cached_base_tree: &mut Option<BaseTreeIndex>,
    attempted_files: &mut FxHashSet<PathBuf>,
    read_base: &mut dyn FnMut(&Path) -> Option<String>,
    staged: &mut FxHashSet<PathBuf>,
) -> bool {
    let explicit_files: Vec<&PathBuf> = head_code
        .inputs
        .modules
        .iter()
        .chain(head_code.inputs.files.iter())
        .map(|file| &file.path)
        .filter(|path| path.as_path() != head_path)
        .collect();
    if !explicit_files.is_empty() && cached_base_tree.is_none() {
        *cached_base_tree = input.list_base_files.and_then(|list| list(input.root));
    }
    for path in explicit_files {
        attempted_files.insert(path.clone());
        if cached_base_tree
            .as_ref()
            .is_some_and(|tree| tree.is_non_regular(path))
        {
            return false;
        }
        let _ = stage_base_file(target.anchor, target.temp_root, path, read_base, staged);
    }
    true
}

const MAX_BASE_GLOB_ROUNDS: usize = 4;

fn map_temp_input_to_anchor(
    temp_root: &Path,
    canonical_temp: &Path,
    anchor: &Path,
    path: &Path,
) -> Option<PathBuf> {
    let rel = path
        .strip_prefix(temp_root)
        .or_else(|_| path.strip_prefix(canonical_temp))
        .ok()?;
    Some(anchor.join(rel))
}

fn collect_unattempted_discovered_files(
    inputs: &fallow_config::CodeInputs,
    target: &BaseStagingTarget<'_>,
    canonical_temp: &Path,
    attempted_files: &FxHashSet<PathBuf>,
) -> Vec<PathBuf> {
    inputs
        .files
        .iter()
        .chain(inputs.modules.iter())
        .filter_map(|entry| {
            map_temp_input_to_anchor(target.temp_root, canonical_temp, target.anchor, &entry.path)
        })
        .filter(|base_abs| !attempted_files.contains(base_abs))
        .collect()
}

fn stage_discovered_base_files(
    discovered_files: Vec<PathBuf>,
    target: &BaseStagingTarget<'_>,
    base_tree: Option<&BaseTreeIndex>,
    attempted_files: &mut FxHashSet<PathBuf>,
    read_base: &mut dyn FnMut(&Path) -> Option<String>,
    staged: &mut FxHashSet<PathBuf>,
) -> Result<bool, ()> {
    let mut staged_any = false;
    for base_abs in discovered_files {
        if !attempted_files.insert(base_abs.clone()) {
            continue;
        }
        if base_tree.is_some_and(|tree| tree.is_non_regular(&base_abs)) {
            return Err(());
        }
        if matches!(
            stage_base_file(
                target.anchor,
                target.temp_root,
                &base_abs,
                read_base,
                staged
            ),
            StageResult::Staged(..)
        ) {
            staged_any = true;
        }
    }
    Ok(staged_any)
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal helper splitting one base-replay discovery round"
)]
fn stage_round_discoveries(
    input: &ChainResolveInput<'_>,
    target: &BaseStagingTarget<'_>,
    missing_globs: Vec<fallow_config::CodeGlobInput>,
    discovered_files: Vec<PathBuf>,
    cached_base_tree: &mut Option<BaseTreeIndex>,
    staged_glob_patterns: &mut FxHashSet<String>,
    attempted_files: &mut FxHashSet<PathBuf>,
    read_base: &mut dyn FnMut(&Path) -> Option<String>,
    staged: &mut FxHashSet<PathBuf>,
) -> Result<bool, ()> {
    if cached_base_tree.is_none() {
        *cached_base_tree = input.list_base_files.and_then(|list| list(input.root));
    }
    let staged_any_file = stage_discovered_base_files(
        discovered_files,
        target,
        cached_base_tree.as_ref(),
        attempted_files,
        read_base,
        staged,
    )?;
    if missing_globs.is_empty() {
        return Ok(staged_any_file);
    }
    let Some(base_tree) = cached_base_tree.as_ref() else {
        return Err(());
    };
    if !stage_base_glob_matches(
        &missing_globs,
        target,
        &base_tree.regular_files,
        read_base,
        staged,
    ) {
        return Err(());
    }
    for glob in missing_globs {
        staged_glob_patterns.insert(glob.pattern);
    }
    Ok(true)
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal helper splitting base code replay stages"
)]
fn eval_staged_base_code_config(
    input: &ChainResolveInput<'_>,
    target: &BaseStagingTarget<'_>,
    head_path: &Path,
    staged_config: &Path,
    mut cached_base_tree: Option<BaseTreeIndex>,
    staged_glob_patterns: &mut FxHashSet<String>,
    attempted_files: &mut FxHashSet<PathBuf>,
    read_base: &mut dyn FnMut(&Path) -> Option<String>,
    staged: &mut FxHashSet<PathBuf>,
) -> BaseCodeEval {
    let rel_root = input
        .root
        .strip_prefix(target.anchor)
        .or_else(|_| {
            let ca =
                dunce::canonicalize(target.anchor).unwrap_or_else(|_| target.anchor.to_path_buf());
            input.root.strip_prefix(ca)
        })
        .unwrap_or_else(|_| Path::new(""));
    let staged_root = target.temp_root.join(rel_root);
    let _ = std::fs::create_dir_all(&staged_root);
    let canonical_temp =
        dunce::canonicalize(target.temp_root).unwrap_or_else(|_| target.temp_root.to_path_buf());

    let eval = crate::project_config::WorkerEvaluator::new(
        fallow_code_mode::WorkerInstallDir::Ephemeral,
        vec![input.root.to_path_buf(), input.stop.to_path_buf()],
    );
    let req = fallow_config::CodeConfigRequest {
        path: staged_config,
        root: &staged_root,
    };
    for round in 0..=MAX_BASE_GLOB_ROUNDS {
        let Ok(evaluated) = fallow_config::CodeConfigEvaluator::evaluate(&eval, &req) else {
            return BaseCodeEval::Unresolved(head_path.to_path_buf());
        };
        let missing_globs: Vec<fallow_config::CodeGlobInput> = evaluated
            .state
            .inputs
            .globs
            .iter()
            .filter(|g| !staged_glob_patterns.contains(&g.pattern))
            .cloned()
            .collect();
        let discovered_files = collect_unattempted_discovered_files(
            &evaluated.state.inputs,
            target,
            &canonical_temp,
            attempted_files,
        );
        if missing_globs.is_empty() && discovered_files.is_empty() {
            return resolved_or_unresolved(head_path, &evaluated.config);
        }
        if round == MAX_BASE_GLOB_ROUNDS {
            return BaseCodeEval::Unresolved(head_path.to_path_buf());
        }
        let Ok(made_progress) = stage_round_discoveries(
            input,
            target,
            missing_globs,
            discovered_files,
            &mut cached_base_tree,
            staged_glob_patterns,
            attempted_files,
            read_base,
            staged,
        ) else {
            return BaseCodeEval::Unresolved(head_path.to_path_buf());
        };
        if !made_progress {
            return resolved_or_unresolved(head_path, &evaluated.config);
        }
    }
    BaseCodeEval::Unresolved(head_path.to_path_buf())
}

fn resolved_or_unresolved(head_path: &Path, config: &Value) -> BaseCodeEval {
    match config.as_object() {
        Some(obj) => BaseCodeEval::Resolved(head_path.to_path_buf(), obj.clone()),
        None => BaseCodeEval::Unresolved(head_path.to_path_buf()),
    }
}

/// Evaluates a standalone base code config text in a temp dir using `head_root`
/// as a fallback root. Returns `None` when the config depends on `ctx.fs.glob`
/// inputs that cannot be reconstructed without base tree listing.
fn evaluate_base_code_text(
    abs: &Path,
    base_text: &str,
    head_root: &Path,
) -> Option<Map<String, Value>> {
    let temp = tempfile::tempdir().ok()?;
    let file_name = abs.file_name()?;
    let staged = temp.path().join(file_name);
    std::fs::write(&staged, base_text).ok()?;
    let eval = crate::project_config::WorkerEvaluator::new(
        fallow_code_mode::WorkerInstallDir::Ephemeral,
        vec![head_root.to_path_buf()],
    );
    let evaluated = fallow_config::CodeConfigEvaluator::evaluate(
        &eval,
        &fallow_config::CodeConfigRequest {
            path: &staged,
            root: temp.path(),
        },
    )
    .ok()?;
    if !evaluated.state.inputs.globs.is_empty() {
        return None;
    }
    Some(evaluated.config.as_object()?.clone())
}

/// Whether any module, file, or glob read during head code config evaluation
/// is in `changed_files`.
#[must_use]
#[expect(clippy::implicit_hasher, reason = "internal engine API uses FxHashSet")]
pub fn head_code_touched_by(
    head_code: Option<&fallow_config::CodeConfigState>,
    root: &Path,
    changed_files: &FxHashSet<PathBuf>,
) -> bool {
    head_code.is_some_and(|code| {
        let changed = canonical_set(changed_files);
        code.inputs
            .modules
            .iter()
            .chain(code.inputs.files.iter())
            .any(|file| {
                let abs = dunce::canonicalize(&file.path).unwrap_or_else(|_| file.path.clone());
                changed.contains(&abs) || changed_files.contains(&file.path)
            })
            || any_glob_touched(&code.inputs.globs, root, &changed)
    })
}

/// Probe whether the winning config (in `CONFIG_FILE_NAMES` priority order,
/// walking `root` up to `stop`) is a code config file
/// (`fallow.config.{ts,mts,js,mjs}`). Returns `Some((abs_path, Some(text)))`
/// when readable, `Some((abs_path, None))` when unreadable, and `None` when a
/// static config wins first or no config exists.
fn probe_winning_code_config(
    root: &Path,
    stop: &Path,
    read: &mut dyn FnMut(&Path) -> ConfigRead,
) -> Option<(PathBuf, Option<String>)> {
    let mut dir = Some(root);
    while let Some(current) = dir {
        for name in fallow_config::CONFIG_FILE_NAMES {
            let abs = current.join(name);
            match read(&abs) {
                ConfigRead::Missing => {}
                ConfigRead::Content(text) => {
                    return fallow_config::is_code_config_path(&abs).then_some((abs, Some(text)));
                }
                ConfigRead::Unreadable => {
                    return fallow_config::is_code_config_path(&abs).then_some((abs, None));
                }
            }
        }
        dir = (current != stop && current.starts_with(stop))
            .then(|| current.parent())
            .flatten();
    }
    None
}

/// Return the base code-config path when `!allow_code` and the change deletes,
/// edits, or shadows a winning base code config (or cannot read either side).
/// An identical, untouched code config on both sides returns `None` so default
/// runs without code-config trust do not fail closed on unrelated edits.
fn changed_base_code_config(
    input: &ChainResolveInput<'_>,
    read_head: &mut dyn FnMut(&Path) -> ConfigRead,
    read_base_text: &mut dyn FnMut(&Path) -> ConfigRead,
) -> Option<PathBuf> {
    if let Some(file) = input.config_file {
        if !fallow_config::is_code_config_path(file) {
            return None;
        }
        return match read_base_text(file) {
            ConfigRead::Missing => None,
            ConfigRead::Unreadable => Some(file.to_path_buf()),
            ConfigRead::Content(base_text) => match read_head(file) {
                ConfigRead::Content(head_text) if head_text == base_text => None,
                _ => Some(file.to_path_buf()),
            },
        };
    }
    let (base_path, base_text) = probe_winning_code_config(input.root, input.stop, read_base_text)?;
    let head_probe = probe_winning_code_config(input.root, input.stop, read_head);
    let unchanged = matches!(
        (&base_text, &head_probe),
        (Some(bt), Some((hp, Some(ht)))) if *hp == base_path && bt == ht
    );
    (!unchanged).then_some(base_path)
}

/// Resolves head and base [`ConfigChain`]s, evaluating code configs when the
/// head run already trusted and loaded a code config.
pub(super) fn resolve_head_and_base_chains(
    input: &ChainResolveInput<'_>,
    read_head: &mut dyn FnMut(&Path) -> ConfigRead,
    read_base_text: &mut dyn FnMut(&Path) -> ConfigRead,
) -> Result<(ConfigChain, ConfigChain), Box<ChainResolveError>> {
    let allow_code = input.head_code.is_some();
    let head_evaluator = crate::project_config::WorkerEvaluator::new(
        fallow_code_mode::WorkerInstallDir::Ephemeral,
        Vec::new(),
    );
    let mut head_code_value: Option<Map<String, Value>> = None;
    let mut head_code_text: Option<(PathBuf, String)> = None;
    let mut eval_head = |abs: &Path, text: &str| {
        if !allow_code {
            return None;
        }
        let evaluated = fallow_config::CodeConfigEvaluator::evaluate(
            &head_evaluator,
            &fallow_config::CodeConfigRequest {
                path: abs,
                root: input.root,
            },
        )
        .ok()?;
        let map = evaluated.config.as_object()?.clone();
        head_code_value = Some(map.clone());
        head_code_text = Some((abs.to_path_buf(), text.to_owned()));
        Some(map)
    };
    let head = match input.config_file {
        Some(file) => ConfigChain::resolve_file_with_code(file, read_head, &mut eval_head),
        None => ConfigChain::resolve_with_code(
            input.root,
            input.stop,
            allow_code,
            read_head,
            &mut eval_head,
        ),
    }
    .map_err(|file| {
        Box::new(ChainResolveError {
            side: "head",
            head: None,
            file,
        })
    })?;

    if !allow_code && let Some(file) = changed_base_code_config(input, read_head, read_base_text) {
        return Err(Box::new(ChainResolveError {
            side: "base",
            head: Some(head),
            file,
        }));
    }

    let base_snapshot = evaluate_base_code_config(
        input,
        head_code_text.as_ref(),
        head_code_value.as_ref(),
        &mut |abs| match read_base_text(abs) {
            ConfigRead::Content(text) => Some(text),
            ConfigRead::Missing | ConfigRead::Unreadable => None,
        },
    );
    let mut eval_base = |abs: &Path, text: &str| {
        if !allow_code {
            return None;
        }
        match &base_snapshot {
            BaseCodeEval::Resolved(path, map) if path == abs => return Some(map.clone()),
            BaseCodeEval::Unresolved(path) if path == abs => return None,
            _ => {}
        }
        evaluate_base_code_text(abs, text, input.root)
    };
    let base = match input.config_file {
        Some(file) => ConfigChain::resolve_file_with_code(file, read_base_text, &mut eval_base),
        None => ConfigChain::resolve_with_code(
            input.root,
            input.stop,
            allow_code,
            read_base_text,
            &mut eval_base,
        ),
    }
    .map_err(|file| {
        Box::new(ChainResolveError {
            side: "base",
            head: Some(head.clone()),
            file,
        })
    })?;
    Ok((head, base))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reader(files: &[(&str, &str)]) -> impl FnMut(&Path) -> ConfigRead + use<> {
        let files: FxHashMap<PathBuf, String> = files
            .iter()
            .map(|(path, text)| (PathBuf::from(path), (*text).to_owned()))
            .collect();
        move |abs: &Path| match files.get(abs) {
            Some(text) => ConfigRead::Content(text.clone()),
            None => ConfigRead::Missing,
        }
    }

    fn rule<'a>(chain: &'a ConfigChain, key: &str) -> Option<&'a str> {
        match chain.lookup(|map| map.get("rules")?.get(key)) {
            Lookup::Set { value, .. } => value.as_str(),
            Lookup::Unset => Some("unset"),
            Lookup::Unknown => None,
        }
    }

    #[test]
    fn a_later_source_wins_and_a_relative_entry_resolves_from_its_file() {
        let mut read = reader(&[
            (
                "/r/.fallowrc.json",
                r#"{"extends": ["./cfg/a.json", "./cfg/b.json"], "rules": {"x": "error"}}"#,
            ),
            (
                "/r/cfg/a.json",
                r#"{"extends": "../shared.json", "rules": {"y": "warn"}}"#,
            ),
            ("/r/cfg/b.json", r#"{"rules": {"y": "off"}}"#),
            ("/r/shared.json", r#"{"rules": {"z": "error"}}"#),
        ]);
        let chain =
            ConfigChain::resolve(Path::new("/r"), Path::new("/r"), &mut read).expect("chain");
        assert_eq!(rule(&chain, "x"), Some("error"));
        assert_eq!(rule(&chain, "y"), Some("off"));
        assert_eq!(rule(&chain, "z"), Some("error"));
        assert_eq!(rule(&chain, "w"), Some("unset"));
        assert_eq!(chain.files().count(), 4);
    }

    #[test]
    fn a_package_url_or_missing_target_hides_only_what_it_can_set() {
        for entry in [
            "npm:@acme/config",
            "https://example.com/c.json",
            "./missing.json",
            "/abs.json",
        ] {
            let root = format!(r#"{{"extends": "{entry}", "rules": {{"x": "error"}}}}"#);
            let mut read = reader(&[("/r/.fallowrc.json", &root)]);
            let chain =
                ConfigChain::resolve(Path::new("/r"), Path::new("/r"), &mut read).expect("chain");
            assert_eq!(rule(&chain, "x"), Some("error"), "{entry}");
            assert_eq!(rule(&chain, "y"), None, "{entry}");
        }
    }

    #[test]
    fn a_repeated_extends_graph_stays_small() {
        let mut files = vec![(
            "/r/.fallowrc.json".to_owned(),
            r#"{"extends": ["./c0.json", "./c0.json", "./c0.json"]}"#.to_owned(),
        )];
        for level in 0..8 {
            let next = format!("./c{}.json", level + 1);
            files.push((
                format!("/r/c{level}.json"),
                format!(r#"{{"extends": ["{next}", "{next}", "{next}"], "rules": {{"r{level}": "warn"}}}}"#),
            ));
        }
        files.push((
            "/r/c8.json".to_owned(),
            r#"{"rules": {"x": "error"}}"#.to_owned(),
        ));
        let borrowed: Vec<(&str, &str)> = files
            .iter()
            .map(|(p, t)| (p.as_str(), t.as_str()))
            .collect();
        let mut read = reader(&borrowed);
        let chain =
            ConfigChain::resolve(Path::new("/r"), Path::new("/r"), &mut read).expect("chain");
        assert_eq!(chain.order.len(), 10);
        assert_eq!(rule(&chain, "x"), Some("error"));
        assert_eq!(rule(&chain, "r0"), Some("warn"));
    }

    #[test]
    fn a_reused_source_applies_again_at_its_later_place() {
        let mut read = reader(&[
            (
                "/r/.fallowrc.json",
                r#"{"extends": ["./a.json", "./b.json", "./a.json"]}"#,
            ),
            ("/r/a.json", r#"{"rules": {"x": "error"}}"#),
            ("/r/b.json", r#"{"rules": {"x": "off"}}"#),
        ]);
        let chain =
            ConfigChain::resolve(Path::new("/r"), Path::new("/r"), &mut read).expect("chain");
        assert_eq!(rule(&chain, "x"), Some("error"));
    }

    #[test]
    fn the_config_of_a_parent_directory_up_to_the_repository_root_counts() {
        let mut read = reader(&[("/repo/.fallowrc.json", r#"{"rules": {"x": "error"}}"#)]);
        let chain = ConfigChain::resolve(
            Path::new("/repo/packages/app"),
            Path::new("/repo"),
            &mut read,
        )
        .expect("chain");
        assert_eq!(rule(&chain, "x"), Some("error"));
        let mut read = reader(&[("/.fallowrc.json", r#"{"rules": {"x": "error"}}"#)]);
        let chain = ConfigChain::resolve(Path::new("/repo/app"), Path::new("/repo"), &mut read)
            .expect("chain");
        assert_eq!(rule(&chain, "x"), Some("unset"));
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_back_to_the_git_root_stays_literal() {
        let tmp = tempfile::TempDir::new().expect("temp dir");
        let git_root = dunce::canonicalize(tmp.path()).expect("canonical");
        std::os::unix::fs::symlink(".", git_root.join("cfg")).expect("symlink");
        assert_eq!(
            literal_path(&git_root.join("cfg/ci.json"), &git_root),
            git_root.join("cfg/ci.json")
        );
    }

    #[test]
    fn a_cycle_is_opaque() {
        let mut read = reader(&[
            ("/r/.fallowrc.json", r#"{"extends": "./a.json"}"#),
            ("/r/a.json", r#"{"extends": "./.fallowrc.json"}"#),
        ]);
        let chain =
            ConfigChain::resolve(Path::new("/r"), Path::new("/r"), &mut read).expect("chain");
        assert_eq!(rule(&chain, "x"), None);
    }

    #[test]
    fn the_first_config_name_wins_and_no_config_is_empty() {
        let mut read = reader(&[
            ("/r/fallow.toml", "[rules]\nx = \"off\"\n"),
            ("/r/.fallowrc.json", r#"{"rules": {"x": "error"}}"#),
        ]);
        let chain =
            ConfigChain::resolve(Path::new("/r"), Path::new("/r"), &mut read).expect("chain");
        assert_eq!(rule(&chain, "x"), Some("error"));
        let mut empty = reader(&[]);
        let chain =
            ConfigChain::resolve(Path::new("/r"), Path::new("/r"), &mut empty).expect("chain");
        assert_eq!(rule(&chain, "x"), Some("unset"));
        assert!(chain.root().is_none());
    }

    #[test]
    fn a_root_that_does_not_parse_gives_no_chain() {
        let mut read = reader(&[("/r/.fallowrc.json", "{ not json")]);
        assert!(ConfigChain::resolve(Path::new("/r"), Path::new("/r"), &mut read).is_err());
        let mut read = reader(&[("/r/.fallowrc.json", r#"{"extends": 3}"#)]);
        assert!(ConfigChain::resolve(Path::new("/r"), Path::new("/r"), &mut read).is_err());
    }

    #[test]
    fn winning_base_code_config_fails_closed_without_head_code_opt_in() {
        let changed = FxHashSet::default();
        let input = ChainResolveInput {
            root: Path::new("/r"),
            stop: Path::new("/r"),
            config_file: None,
            head_code: None,
            changed_files: &changed,
            list_base_files: None,
        };
        let mut read_head = reader(&[]);
        let mut read_base = reader(&[(
            "/r/fallow.config.ts",
            "export default { audit: { failOnWeakening: true } };",
        )]);
        let Err(err) = resolve_head_and_base_chains(&input, &mut read_head, &mut read_base) else {
            panic!("expected base code config to fail closed");
        };
        assert_eq!(err.side, "base");
        assert_eq!(err.file, PathBuf::from("/r/fallow.config.ts"));

        // Static config shadowing a dormant code config at base does not fail closed.
        let mut read_head = reader(&[("/r/.fallowrc.json", "{}")]);
        let mut read_base = reader(&[
            ("/r/.fallowrc.json", "{}"),
            (
                "/r/fallow.config.ts",
                "throw new Error('must not execute');",
            ),
        ]);
        assert!(resolve_head_and_base_chains(&input, &mut read_head, &mut read_base).is_ok());

        // An unchanged untrusted code config on both sides does not fail closed.
        let same = [(
            "/r/fallow.config.ts",
            "export default { audit: { failOnWeakening: true } };",
        )];
        let mut read_head = reader(&same);
        let mut read_base = reader(&same);
        assert!(resolve_head_and_base_chains(&input, &mut read_head, &mut read_base).is_ok());

        // Editing an untrusted code config fails closed without executing it.
        let mut read_head = reader(&[("/r/fallow.config.ts", "export default {};")]);
        let mut read_base = reader(&same);
        assert!(resolve_head_and_base_chains(&input, &mut read_head, &mut read_base).is_err());
    }
}
