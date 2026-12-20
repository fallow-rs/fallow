//! Declaration file and ambient TypeScript script entry-point seeding.
//!
//! The graph seeds every declaration file (`.d.ts`, `.d.mts`, `.d.cts`) as an
//! entry point, because TypeScript reads ambient declarations through the
//! tsconfig file set and not through imports. That is right for a script-style
//! declaration file or one with a `declare global` or `declare module` block,
//! which adds to the global scope. A module declaration file without such a
//! block adds nothing to the global scope: it matters only when something
//! points to it.
//!
//! A `.ts` or `.tsx` script file (no top-level import or export) that holds
//! only ambient or global type declarations (for example `declare module "..."`,
//! `declare const`, or `interface Window`) has the same global effect when a
//! tsconfig includes it or a `/// <reference path="..." />` directive names it.
//!
//! [`find_declaration_seeding`] returns both overrides of the path-based
//! default:
//!
//! - `unseeded_declarations`: orphan module declaration files that nothing
//!   points to, so the graph does not seed them;
//! - `seeded_ambient_scripts`: tsconfig-covered or referenced ambient-only
//!   `.ts` and `.tsx` scripts, so the graph seeds them as entry points.
//!
//! A declaration file stays seeded when any of these holds:
//!
//! - it is a script file, or it has a top-level `declare global` or
//!   string-named `declare module` block, or it did not parse cleanly;
//! - a sibling with the same stem exists (`foo.js` or `foo.ts` next to
//!   `foo.d.ts`, or the asset `styles.css` next to `styles.css.d.ts`);
//! - a package.json in its directory chain names it through `types`,
//!   `typings`, `typesVersions` or an `exports` `types` condition;
//! - a `/// <reference path="..." />` directive points to it;
//! - a tsconfig or jsconfig in its directory chain covers it through `files`,
//!   or through `include` (the default `include` is everything below the
//!   config) without an `exclude` match, or through `compilerOptions.typeRoots`.
//!
//! A reachable import of an orphan still makes it reachable through the graph.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use fallow_config::PathMatcher;
use globset::GlobBuilder;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::extract::ModuleInfo;
use crate::graph::{DeclarationSeeding, is_declaration_file_path};

use super::{DiscoveredFile, FileId};

/// Extensions of a JS or TS module that a same-stem declaration file types.
const SIBLING_MODULE_EXTENSIONS: &[&str] = &["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"];

/// The suffixes of a declaration file name.
const DECLARATION_SUFFIXES: &[&str] = &[".d.ts", ".d.mts", ".d.cts"];

/// The `exclude` TypeScript applies when a config sets none.
const DEFAULT_TSCONFIG_EXCLUDE: &[&str] = &["node_modules", "bower_components", "jspm_packages"];

/// Compute the declaration and ambient-script entry-point overrides for `files`.
///
/// `root` bounds the directory-chain lookups for package.json and tsconfig
/// files. When no file is a candidate for either override, this returns
/// immediately without touching the filesystem.
#[must_use]
pub fn find_declaration_seeding(
    root: &Path,
    files: &[DiscoveredFile],
    modules: &[ModuleInfo],
) -> DeclarationSeeding {
    let module_by_id: FxHashMap<FileId, &ModuleInfo> = modules
        .iter()
        .map(|module| (module.file_id, module))
        .collect();

    let mut orphan_candidates: Vec<&DiscoveredFile> = Vec::new();
    let mut ambient_script_candidates: Vec<&DiscoveredFile> = Vec::new();
    for file in files {
        let Some(module) = module_by_id.get(&file.id) else {
            continue;
        };
        if is_declaration_file_path(&file.path) {
            if is_plain_module_declaration(module) {
                orphan_candidates.push(file);
            }
        } else if is_ambient_script_ts_path(&file.path) && is_clean_ambient_script(module) {
            ambient_script_candidates.push(file);
        }
    }

    if orphan_candidates.is_empty() && ambient_script_candidates.is_empty() {
        return DeclarationSeeding::default();
    }

    let referenced = triple_slash_reference_targets(files, &module_by_id);
    let mut lookups = DirectoryChainLookups::new(root);

    let unseeded_declarations = orphan_candidates
        .into_iter()
        .filter(|file| !referenced.contains_key(&normalize_lexically(&file.path)))
        .filter(|file| !has_same_stem_sibling(&file.path))
        .filter(|file| {
            !lookups.named_by_package_json(root, &file.path)
                && !lookups.covered_by_tsconfig(root, &file.path)
        })
        .map(|file| file.id)
        .collect();

    let seeded_ambient_scripts = ambient_script_candidates
        .into_iter()
        .filter(|file| {
            let normalized = normalize_lexically(&file.path);
            let referenced_as_script = referenced.get(&normalized).is_some_and(|referrers| {
                referrers.iter().any(|referrer| {
                    lookups.reference_allows_ambient_script(root, referrer, &file.path)
                })
            });
            referenced_as_script || lookups.source_covered_by_tsconfig_as_script(root, &file.path)
        })
        .map(|file| file.id)
        .collect();

    DeclarationSeeding {
        unseeded_declarations,
        seeded_ambient_scripts,
    }
}

/// A cleanly parsed module file without global declarations.
fn is_plain_module_declaration(module: &ModuleInfo) -> bool {
    !module.declaration_scope.has_global_declarations()
        && module.parse_error_count == 0
        && !module.parse_panicked()
}

/// A non-declaration TypeScript path that TypeScript can read as a global
/// script (`.ts` or `.tsx`). `.mts` and `.cts` are always module files.
fn is_ambient_script_ts_path(path: &Path) -> bool {
    !is_declaration_file_path(path)
        && path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| matches!(ext, "ts" | "tsx"))
}

/// A cleanly parsed script file that holds only ambient or global type
/// declarations and no runtime statements.
fn is_clean_ambient_script(module: &ModuleInfo) -> bool {
    module.declaration_scope.is_ambient_script()
        && module.parse_error_count == 0
        && !module.parse_panicked()
        && !module.parse_nesting_too_deep()
}

/// Extensions TypeScript tries in order for an extensionless
/// `/// <reference path="..." />` directive.
const REFERENCE_PATH_EXTENSIONS: &[&str] = &[".ts", ".tsx", ".d.ts"];

/// Map each resolved target of a leading `/// <reference path="..." />`
/// directive to the files that reference it.
///
/// An exact path wins when it exists; otherwise TypeScript tries `.ts`,
/// `.tsx`, and `.d.ts` in order and resolves to the first existing file.
fn triple_slash_reference_targets(
    files: &[DiscoveredFile],
    module_by_id: &FxHashMap<FileId, &ModuleInfo>,
) -> FxHashMap<PathBuf, Vec<PathBuf>> {
    let discovered_paths: FxHashSet<PathBuf> = files
        .iter()
        .map(|file| normalize_lexically(&file.path))
        .collect();
    let mut targets: FxHashMap<PathBuf, Vec<PathBuf>> = FxHashMap::default();
    for file in files {
        let Some(module) = module_by_id.get(&file.id) else {
            continue;
        };
        let Some(dir) = file.path.parent() else {
            continue;
        };
        for reference in &module.triple_slash_reference_paths {
            let base = normalize_lexically(&dir.join(reference));
            let resolved = resolve_reference_path(&base, &discovered_paths);
            targets.entry(resolved).or_default().push(file.path.clone());
        }
    }
    targets
}

fn resolve_reference_path(base: &Path, discovered_paths: &FxHashSet<PathBuf>) -> PathBuf {
    if discovered_paths.contains(base) || base.is_file() {
        return base.to_path_buf();
    }
    for extension in REFERENCE_PATH_EXTENSIONS {
        let mut with_ext = base.as_os_str().to_os_string();
        with_ext.push(extension);
        let candidate = PathBuf::from(with_ext);
        if discovered_paths.contains(&candidate) || candidate.is_file() {
            return candidate;
        }
    }
    base.to_path_buf()
}

/// The file name of a declaration file without its declaration suffix.
fn declaration_stem(path: &Path) -> Option<&str> {
    let name = path.file_name()?.to_str()?;
    DECLARATION_SUFFIXES
        .iter()
        .find_map(|suffix| name.strip_suffix(suffix))
        .filter(|stem| !stem.is_empty())
}

/// Whether a JS or TS module, or an asset, with the same stem sits next to the
/// declaration file.
fn has_same_stem_sibling(path: &Path) -> bool {
    let (Some(dir), Some(stem)) = (path.parent(), declaration_stem(path)) else {
        return false;
    };
    dir.join(stem).is_file()
        || SIBLING_MODULE_EXTENSIONS
            .iter()
            .any(|extension| dir.join(format!("{stem}.{extension}")).is_file())
}

/// Per-directory caches for the package.json and tsconfig lookups, shared by
/// every candidate of one run.
struct DirectoryChainLookups {
    package_type_targets: FxHashMap<PathBuf, Vec<PathTarget>>,
    /// Per-directory `"type": "module"` check: `None` when no `package.json`
    /// sits in that directory, `Some(true)` for ESM, `Some(false)` otherwise.
    package_is_esm: FxHashMap<PathBuf, Option<bool>>,
    tsconfig_scopes: FxHashMap<PathBuf, Vec<TsconfigScope>>,
    /// The parsed tsconfig files of the run. The configs of many folders
    /// often extend one base config, which is then parsed once.
    tsconfig_sources: TsconfigSources,
}

/// A parse cache of tsconfig files for [`fallow_config::MergedTsconfig`].
/// Each read is a project read in the read scope of `root`.
struct TsconfigSources {
    root: PathBuf,
    parsed: std::cell::RefCell<FxHashMap<PathBuf, Option<Arc<serde_json::Value>>>>,
}

impl TsconfigSources {
    fn load(&self, path: &Path) -> Option<Arc<serde_json::Value>> {
        if let Some(source) = self.parsed.borrow().get(path) {
            return source.clone();
        }
        let source = super::project_read::read_project_file(&self.root, path)
            .and_then(|content| {
                fallow_config::jsonc::parse_to_value(content.trim_start_matches('\u{FEFF}')).ok()
            })
            .map(Arc::new);
        self.parsed
            .borrow_mut()
            .insert(path.to_path_buf(), source.clone());
        source
    }
}

impl DirectoryChainLookups {
    fn new(root: &Path) -> Self {
        Self {
            package_type_targets: FxHashMap::default(),
            package_is_esm: FxHashMap::default(),
            tsconfig_scopes: FxHashMap::default(),
            tsconfig_sources: TsconfigSources {
                root: root.to_path_buf(),
                parsed: std::cell::RefCell::default(),
            },
        }
    }

    fn named_by_package_json(&mut self, root: &Path, path: &Path) -> bool {
        directory_chain(root, path).any(|dir| {
            self.package_type_targets
                .entry(dir.to_path_buf())
                .or_insert_with(|| package_type_targets(dir))
                .iter()
                .any(|target| target.matches(path))
        })
    }

    fn covered_by_tsconfig(&mut self, root: &Path, path: &Path) -> bool {
        let sources = &self.tsconfig_sources;
        directory_chain(root, path).any(|dir| {
            self.tsconfig_scopes
                .entry(dir.to_path_buf())
                .or_insert_with(|| directory_tsconfig_scopes(dir, sources))
                .iter()
                .any(|scope| scope.covers_declaration(path))
        })
    }

    fn nearest_package_is_esm(&mut self, root: &Path, path: &Path) -> bool {
        for dir in directory_chain(root, path) {
            let entry = *self
                .package_is_esm
                .entry(dir.to_path_buf())
                .or_insert_with(|| directory_package_is_esm(root, dir));
            if let Some(is_esm) = entry {
                return is_esm;
            }
        }
        false
    }

    fn source_covered_by_tsconfig_as_script(&mut self, root: &Path, path: &Path) -> bool {
        let is_esm = self.nearest_package_is_esm(root, path);
        let sources = &self.tsconfig_sources;
        directory_chain(root, path).any(|dir| {
            self.tsconfig_scopes
                .entry(dir.to_path_buf())
                .or_insert_with(|| directory_tsconfig_scopes(dir, sources))
                .iter()
                .any(|scope| scope.covers_source_as_script(path, is_esm))
        })
    }

    /// Whether a `/// <reference path="..." />` in `referrer` loads `target`
    /// as a global script rather than as an isolated module.
    fn reference_allows_ambient_script(
        &mut self,
        root: &Path,
        referrer: &Path,
        target: &Path,
    ) -> bool {
        let is_esm = self.nearest_package_is_esm(root, target);
        let sources = &self.tsconfig_sources;
        let mut saw_covering_config = false;
        for dir in directory_chain(root, referrer) {
            let scopes = self
                .tsconfig_scopes
                .entry(dir.to_path_buf())
                .or_insert_with(|| directory_tsconfig_scopes(dir, sources));
            for scope in scopes {
                if scope.script_mode == ScriptDetectionMode::Unreadable
                    || !scope.covers_declaration(referrer)
                {
                    continue;
                }
                saw_covering_config = true;
                if scope.script_mode.allows_ambient_script(is_esm) {
                    return true;
                }
            }
        }
        !saw_covering_config
    }
}

/// Whether `dir/package.json` exists and sets `"type": "module"`.
fn directory_package_is_esm(root: &Path, dir: &Path) -> Option<bool> {
    let manifest_path = dir.join("package.json");
    if !manifest_path.is_file() {
        return None;
    }
    let content = super::project_read::read_project_file(root, &manifest_path)?;
    let manifest = serde_json::from_str::<serde_json::Value>(&content).ok()?;
    Some(manifest.get("type").and_then(serde_json::Value::as_str) == Some("module"))
}

/// The ancestors of `path`, from its directory up to and including `root`.
fn directory_chain<'a>(root: &'a Path, path: &'a Path) -> impl Iterator<Item = &'a Path> {
    path.ancestors()
        .skip(1)
        .take_while(move |dir| dir.starts_with(root))
}

/// A path a package.json or tsconfig field names: one exact file, or a glob.
enum PathTarget {
    Exact(PathBuf),
    Glob(PathMatcher),
}

impl PathTarget {
    fn matches(&self, path: &Path) -> bool {
        match self {
            Self::Exact(target) => target == path,
            Self::Glob(matcher) => matcher.is_match(slash_path(path)),
        }
    }
}

/// The declaration targets the package.json in `dir` names. A package.json
/// that exists but does not parse names everything, so it never hides a file.
fn package_type_targets(dir: &Path) -> Vec<PathTarget> {
    let Ok(content) = fallow_config::PackageJson::read_source(&dir.join("package.json")) else {
        return Vec::new();
    };
    let Ok(manifest) = serde_json::from_str::<serde_json::Value>(&content) else {
        return glob_target(dir, "**").into_iter().collect();
    };

    let mut raw_targets: Vec<&str> = ["types", "typings"]
        .iter()
        .filter_map(|field| manifest.get(field).and_then(serde_json::Value::as_str))
        .collect();
    if let Some(versions) = manifest.get("typesVersions") {
        collect_strings(versions, &mut raw_targets);
    }
    if let Some(exports) = manifest.get("exports") {
        collect_export_type_targets(exports, false, &mut raw_targets);
    }

    raw_targets
        .into_iter()
        .flat_map(|raw| package_target(dir, raw))
        .collect()
}

/// Every string inside `value`, at any depth.
fn collect_strings<'a>(value: &'a serde_json::Value, out: &mut Vec<&'a str>) {
    match value {
        serde_json::Value::String(text) => out.push(text),
        serde_json::Value::Array(items) => items.iter().for_each(|item| collect_strings(item, out)),
        serde_json::Value::Object(map) => map.values().for_each(|item| collect_strings(item, out)),
        _ => {}
    }
}

/// The `exports` strings below a `types` condition (`types`, `types@<range>`),
/// plus every `exports` string with a declaration suffix.
fn collect_export_type_targets<'a>(
    value: &'a serde_json::Value,
    under_types: bool,
    out: &mut Vec<&'a str>,
) {
    match value {
        serde_json::Value::String(text) => {
            if under_types || DECLARATION_SUFFIXES.iter().any(|s| text.ends_with(s)) {
                out.push(text);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_export_type_targets(item, under_types, out);
            }
        }
        serde_json::Value::Object(map) => {
            for (key, item) in map {
                let is_types_condition = key == "types" || key.starts_with("types@");
                collect_export_type_targets(item, under_types || is_types_condition, out);
            }
        }
        _ => {}
    }
}

/// One package.json target: a `*` pattern matches across directories, the way
/// a subpath pattern substitutes any string; an exact path also names the
/// `.d.ts` file TypeScript tries when the path has no declaration suffix.
fn package_target(dir: &Path, raw: &str) -> Vec<PathTarget> {
    if raw.contains('*') {
        return glob_target(dir, raw).into_iter().collect();
    }
    let target = normalize_lexically(&dir.join(raw));
    let mut with_suffix = target.clone().into_os_string();
    with_suffix.push(".d.ts");
    vec![
        PathTarget::Exact(target),
        PathTarget::Exact(PathBuf::from(with_suffix)),
    ]
}

/// The file set of one tsconfig, after its `extends` chain.
/// How a tsconfig classifies a `.ts` or `.tsx` file without top-level `import`
/// or `export` syntax.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ScriptDetectionMode {
    /// Fallback for an unreadable or malformed config: keeps `.d.ts` files
    /// conservatively, but never affirmatively seeds `.ts` or `.tsx` scripts.
    Unreadable,
    /// `moduleDetection: "force"`: every non-declaration file is a module.
    ForcedModule,
    /// `moduleDetection: "auto"` (default) with a Node ESM `module` setting
    /// (`node16`, `node18`, `node20`, `nodenext`): script only outside
    /// `"type": "module"` packages.
    NodeAuto,
    /// `moduleDetection: "legacy"`, or `auto` with a non-Node-ESM `module`
    /// setting: files without import or export syntax are global scripts.
    Script,
}

impl ScriptDetectionMode {
    fn from_merged(merged: &fallow_config::MergedTsconfig) -> Self {
        let module_detection = merged.compiler_option_str("moduleDetection");
        if module_detection.is_some_and(|v| v.eq_ignore_ascii_case("force")) {
            return Self::ForcedModule;
        }
        if module_detection.is_some_and(|v| v.eq_ignore_ascii_case("legacy")) {
            return Self::Script;
        }
        let is_node_module = merged.compiler_option_str("module").is_some_and(|value| {
            value.eq_ignore_ascii_case("node16")
                || value.eq_ignore_ascii_case("node18")
                || value.eq_ignore_ascii_case("node20")
                || value.eq_ignore_ascii_case("nodenext")
        });
        if is_node_module {
            Self::NodeAuto
        } else {
            Self::Script
        }
    }

    const fn allows_ambient_script(self, package_is_esm: bool) -> bool {
        match self {
            Self::Unreadable | Self::ForcedModule => false,
            Self::NodeAuto => !package_is_esm,
            Self::Script => true,
        }
    }
}

struct TsconfigScope {
    files: Vec<PathBuf>,
    include: Vec<PathMatcher>,
    exclude: Vec<PathMatcher>,
    type_roots: Vec<PathBuf>,
    script_mode: ScriptDetectionMode,
}

impl TsconfigScope {
    /// A scope that covers every declaration file, for a config that does not
    /// parse. Non-declaration `.ts`/`.tsx` scripts are not seeded by this
    /// fallback.
    fn everything_declarations_only(dir: &Path) -> Self {
        Self {
            files: Vec::new(),
            include: pattern_matchers(dir, "**/*"),
            exclude: Vec::new(),
            type_roots: Vec::new(),
            script_mode: ScriptDetectionMode::Unreadable,
        }
    }

    fn covers_declaration(&self, path: &Path) -> bool {
        self.type_roots
            .iter()
            .any(|type_root| path.starts_with(type_root))
            || self.covers_file_set(path)
    }

    fn covers_file_set(&self, path: &Path) -> bool {
        if self.files.iter().any(|file| file == path) {
            return true;
        }
        let text = slash_path(path);
        self.include.iter().any(|glob| glob.is_match(&text))
            && !self.exclude.iter().any(|glob| glob.is_match(&text))
    }

    fn covers_source_as_script(&self, path: &Path, package_is_esm: bool) -> bool {
        self.script_mode.allows_ambient_script(package_is_esm) && self.covers_file_set(path)
    }
}

/// The scopes of every `tsconfig.json`, `tsconfig.*.json` and `jsconfig.json`
/// in `dir`.
fn directory_tsconfig_scopes(dir: &Path, sources: &TsconfigSources) -> Vec<TsconfigScope> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut configs: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(is_tsconfig_name)
        })
        .filter(|path| path.is_file())
        .collect();
    configs.sort_unstable();
    configs
        .iter()
        .map(|config| load_tsconfig_scope(config, sources))
        .collect()
}

fn is_tsconfig_name(name: &str) -> bool {
    name == "jsconfig.json"
        || name
            .strip_prefix("tsconfig")
            .and_then(|rest| rest.strip_suffix("json"))
            .is_some_and(|middle| {
                middle == "." || (middle.starts_with('.') && middle.ends_with('.'))
            })
}

/// The `files`, `include`, `exclude` and `typeRoots` fields of a config
/// after its `extends` chain. Each field keeps the directory of the
/// config that set it, as TypeScript resolves them.
struct RawScope {
    files: Option<Vec<PathBuf>>,
    include: Option<Vec<fallow_config::TsconfigPattern>>,
    exclude: Option<Vec<fallow_config::TsconfigPattern>>,
    type_roots: Option<Vec<PathBuf>>,
    script_mode: ScriptDetectionMode,
}

fn load_tsconfig_scope(config: &Path, sources: &TsconfigSources) -> TsconfigScope {
    let dir = config.parent().unwrap_or(config);
    let Some(raw) = load_raw_scope(config, sources) else {
        return TsconfigScope::everything_declarations_only(dir);
    };

    let include = match (&raw.include, &raw.files) {
        (Some(patterns), _) => patterns
            .iter()
            .flat_map(|pattern| pattern_matchers(&pattern.base, &pattern.pattern))
            .collect(),
        (None, Some(_)) => Vec::new(),
        (None, None) => pattern_matchers(dir, "**/*"),
    };
    let exclude = match &raw.exclude {
        Some(patterns) => patterns
            .iter()
            .flat_map(|pattern| pattern_matchers(&pattern.base, &pattern.pattern))
            .collect(),
        None => DEFAULT_TSCONFIG_EXCLUDE
            .iter()
            .flat_map(|pattern| pattern_matchers(dir, pattern))
            .collect(),
    };
    TsconfigScope {
        files: raw.files.unwrap_or_default(),
        include,
        exclude,
        type_roots: raw.type_roots.unwrap_or_default(),
        script_mode: raw.script_mode,
    }
}

/// Read the merged file set of one config. `None` when the config or a
/// config that it extends exists but does not parse, so the caller can keep
/// every file.
fn load_raw_scope(config: &Path, sources: &TsconfigSources) -> Option<RawScope> {
    let merged =
        fallow_config::MergedTsconfig::read_with_loader(config, &|path| sources.load(path))?;
    if merged.has_malformed_parent() {
        return None;
    }
    let files = merged
        .file_set(fallow_config::TsconfigFileSet::Files)
        .and_then(|value| {
            let files = value.strings()?;
            Some(
                files
                    .into_iter()
                    .filter_map(|file| merged.resolve_path(file, value.origin()))
                    .collect(),
            )
        });
    let script_mode = ScriptDetectionMode::from_merged(&merged);
    Some(RawScope {
        files,
        include: merged.file_set_patterns(fallow_config::TsconfigFileSet::Include),
        exclude: merged.file_set_patterns(fallow_config::TsconfigFileSet::Exclude),
        type_roots: merged.path_list_option("typeRoots"),
        script_mode,
    })
}

/// Matchers for one tsconfig `include` or `exclude` pattern, relative to
/// `base`. A pattern whose last segment has no wildcard also matches the
/// directory subtree it names (`src` matches `src/**/*`), as TypeScript reads
/// a segment without a file extension as a directory.
fn pattern_matchers(base: &Path, pattern: &str) -> Vec<PathMatcher> {
    let last_segment = pattern
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or("");
    let mut patterns = vec![pattern.trim_end_matches('/').to_string()];
    if !last_segment.contains(['*', '?']) {
        patterns.push(format!("{}/**/*", pattern.trim_end_matches('/')));
    }
    patterns
        .iter()
        .filter_map(|pattern| relative_glob(base, pattern, true))
        .collect()
}

/// A package.json glob target. Its `*` crosses directories, the way a subpath
/// pattern substitutes any string.
fn glob_target(base: &Path, pattern: &str) -> Option<PathTarget> {
    relative_glob(base, pattern, false).map(PathTarget::Glob)
}

/// Compile `pattern` relative to `base` into a matcher over absolute,
/// forward-slash paths. Leading `.` and `..` segments resolve against `base`
/// before the glob is built, and the literal base is escaped. With
/// `literal_separator`, `*` stops at `/` and only `**` crosses directories.
fn relative_glob(base: &Path, pattern: &str, literal_separator: bool) -> Option<PathMatcher> {
    let mut literal = normalize_lexically(base);
    let mut rest: Vec<&str> = Vec::new();
    for segment in pattern.split('/').filter(|segment| !segment.is_empty()) {
        if !rest.is_empty() || segment.contains(['*', '?', '[', '{']) {
            rest.push(segment);
            continue;
        }
        match segment {
            "." => {}
            ".." => {
                literal.pop();
            }
            _ => literal.push(segment),
        }
    }
    let mut glob = globset::escape(&slash_path(&literal));
    for segment in rest {
        glob.push('/');
        glob.push_str(segment);
    }
    GlobBuilder::new(&glob)
        .literal_separator(literal_separator)
        .build()
        .ok()
        .and_then(|glob| fallow_config::try_compile_matcher(&glob).ok())
}

/// A path spelled with forward slashes, the form the globs match.
fn slash_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Resolve `.` and `..` components without touching the file system.
fn normalize_lexically(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

#[cfg(test)]
mod tests {
    use super::*;

    use fallow_types::extract::DeclarationScope;

    fn module(id: u32, has_global_declarations: bool, references: &[&str]) -> ModuleInfo {
        ModuleInfo {
            declaration_scope: if has_global_declarations {
                DeclarationScope::Global
            } else {
                DeclarationScope::Module
            },
            triple_slash_reference_paths: references.iter().map(|r| (*r).to_string()).collect(),
            ..ModuleInfo::empty(FileId(id))
        }
    }

    fn ambient_script_module(id: u32) -> ModuleInfo {
        ModuleInfo {
            declaration_scope: DeclarationScope::AmbientScript,
            ..ModuleInfo::empty(FileId(id))
        }
    }

    fn write(root: &Path, relative: &str, content: &str) -> DiscoveredFile {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
        std::fs::write(&path, content).expect("write file");
        DiscoveredFile {
            id: FileId(0),
            path,
            size_bytes: 1,
        }
    }

    /// Analyze one declaration file (id 0) next to the given extra files and
    /// modules; return whether it is an orphan.
    fn is_orphan(root: &Path, declaration: &str, module_info: ModuleInfo) -> bool {
        is_orphan_with(root, declaration, module_info, &[])
    }

    fn is_orphan_with(
        root: &Path,
        declaration: &str,
        module_info: ModuleInfo,
        others: &[(DiscoveredFile, ModuleInfo)],
    ) -> bool {
        let mut files = vec![DiscoveredFile {
            id: FileId(0),
            path: root.join(declaration),
            size_bytes: 1,
        }];
        let mut modules = vec![module_info];
        for (file, info) in others {
            files.push(file.clone());
            modules.push(info.clone());
        }
        find_declaration_seeding(root, &files, &modules)
            .unseeded_declarations
            .contains(&FileId(0))
    }

    fn is_seeded_ambient(
        root: &Path,
        relative: &str,
        module_info: ModuleInfo,
        others: &[(DiscoveredFile, ModuleInfo)],
    ) -> bool {
        let mut files = vec![DiscoveredFile {
            id: FileId(0),
            path: root.join(relative),
            size_bytes: 1,
        }];
        let mut modules = vec![module_info];
        for (file, info) in others {
            files.push(file.clone());
            modules.push(info.clone());
        }
        // Another test can hold a listing scope open. Each call here is one
        // analysis, so it reads the files that the test wrote before it.
        let _scope = crate::discover::project_read::ListingScope::open();
        find_declaration_seeding(root, &files, &modules)
            .seeded_ambient_scripts
            .contains(&FileId(0))
    }

    fn project() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("temp dir");
        write(dir.path(), "types/orphan.d.ts", "export interface A {}\n");
        dir
    }

    #[test]
    fn module_declaration_without_a_consumer_is_an_orphan() {
        let dir = project();
        assert!(is_orphan(
            dir.path(),
            "types/orphan.d.ts",
            module(0, false, &[])
        ));
    }

    #[test]
    fn global_declarations_and_parse_errors_keep_the_file() {
        let dir = project();
        assert!(!is_orphan(
            dir.path(),
            "types/orphan.d.ts",
            module(0, true, &[])
        ));
        let broken = ModuleInfo {
            parse_error_count: 1,
            ..module(0, false, &[])
        };
        assert!(!is_orphan(dir.path(), "types/orphan.d.ts", broken));
    }

    #[test]
    fn same_stem_module_or_asset_sibling_keeps_the_file() {
        for sibling in ["types/orphan.js", "types/orphan.ts", "types/orphan.mjs"] {
            let dir = project();
            write(dir.path(), sibling, "export {};\n");
            assert!(
                !is_orphan(dir.path(), "types/orphan.d.ts", module(0, false, &[])),
                "{sibling} must keep the declaration file"
            );
        }
        let dir = tempfile::tempdir().expect("temp dir");
        write(dir.path(), "src/styles.css", "a {}\n");
        write(
            dir.path(),
            "src/styles.css.d.ts",
            "export const a: string;\n",
        );
        assert!(!is_orphan(
            dir.path(),
            "src/styles.css.d.ts",
            module(0, false, &[])
        ));
    }

    #[test]
    fn package_json_type_fields_keep_the_file() {
        for manifest in [
            r#"{"types": "types/orphan.d.ts"}"#,
            r#"{"typings": "./types/orphan"}"#,
            r#"{"typesVersions": {"*": {"*": ["types/*"]}}}"#,
            r#"{"exports": {".": {"types": "./types/orphan.d.ts", "default": "./index.js"}}}"#,
            r#"{"exports": {"./*": {"types@>=5": "./types/*.d.ts"}}}"#,
            r#"{"exports": {".": {"import": {"types": "./types/orphan.d.ts"}}}}"#,
        ] {
            let dir = project();
            write(dir.path(), "package.json", manifest);
            assert!(
                !is_orphan(dir.path(), "types/orphan.d.ts", module(0, false, &[])),
                "{manifest} must keep the declaration file"
            );
        }
    }

    #[test]
    fn package_json_without_a_type_field_for_the_file_keeps_nothing() {
        let dir = project();
        write(
            dir.path(),
            "package.json",
            r#"{"types": "types/other.d.ts", "exports": {".": {"default": "./types/orphan.js"}}}"#,
        );
        assert!(is_orphan(
            dir.path(),
            "types/orphan.d.ts",
            module(0, false, &[])
        ));
    }

    #[test]
    fn triple_slash_reference_keeps_the_file() {
        for reference in ["../types/orphan.d.ts", "../types/orphan"] {
            let dir = project();
            let referrer = write(dir.path(), "src/index.ts", "export {};\n");
            let referrer = DiscoveredFile {
                id: FileId(1),
                ..referrer
            };
            assert!(
                !is_orphan_with(
                    dir.path(),
                    "types/orphan.d.ts",
                    module(0, false, &[]),
                    &[(referrer, module(1, false, &[reference]))],
                ),
                "{reference} must keep the declaration file"
            );
        }
    }

    /// A tsconfig that links out of the project is not read, so it does not
    /// narrow the files that the declaration file can belong to.
    #[test]
    #[cfg(unix)]
    fn a_tsconfig_that_links_out_of_the_project_is_not_read() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("project");
        let outside = dir.path().join("elsewhere");
        std::fs::create_dir_all(&root).expect("create root");
        write(&outside, "tsconfig.json", r#"{"include": ["src"]}"#);
        std::os::unix::fs::symlink(outside.join("tsconfig.json"), root.join("tsconfig.json"))
            .expect("link");
        assert!(!is_orphan(
            &root,
            "types/orphan.d.ts",
            module(0, false, &[])
        ));
    }

    #[test]
    fn tsconfig_without_include_or_files_covers_its_subtree() {
        let dir = project();
        write(dir.path(), "tsconfig.json", r#"{"compilerOptions": {}}"#);
        assert!(!is_orphan(
            dir.path(),
            "types/orphan.d.ts",
            module(0, false, &[])
        ));
    }

    #[test]
    fn tsconfig_include_files_and_type_roots_cover_the_file() {
        for config in [
            r#"{"include": ["types"]}"#,
            r#"{"include": ["types/**/*.d.ts"]}"#,
            r#"{"include": ["./types/*"]}"#,
            r#"{"files": ["types/orphan.d.ts"]}"#,
            r#"{"files": ["types/orphan.d.ts"], "exclude": ["types"]}"#,
            r#"{"include": ["src"], "compilerOptions": {"typeRoots": ["./types"]}}"#,
            "{ // comment\n \"include\": [\"types\",],\n}",
            "{ not json",
        ] {
            let dir = project();
            write(dir.path(), "tsconfig.json", config);
            assert!(
                !is_orphan(dir.path(), "types/orphan.d.ts", module(0, false, &[])),
                "{config} must keep the declaration file"
            );
        }
    }

    #[test]
    fn tsconfig_that_does_not_cover_the_file_keeps_nothing() {
        for config in [
            r#"{"include": ["src"]}"#,
            r#"{"include": ["types/*.ts"], "exclude": ["types/orphan.d.ts"]}"#,
            r#"{"include": ["types"], "exclude": ["types"]}"#,
            r#"{"files": [], "references": [{"path": "./src"}]}"#,
            r#"{"include": ["**/*"], "exclude": ["types/**"]}"#,
        ] {
            let dir = project();
            write(dir.path(), "tsconfig.json", config);
            assert!(
                is_orphan(dir.path(), "types/orphan.d.ts", module(0, false, &[])),
                "{config} must not keep the declaration file"
            );
        }
    }

    #[test]
    fn tsconfig_variant_and_local_extends_are_read() {
        let dir = project();
        write(dir.path(), "tsconfig.json", r#"{"files": []}"#);
        write(
            dir.path(),
            "tsconfig.types.json",
            r#"{"extends": "./configs/base"}"#,
        );
        write(
            dir.path(),
            "configs/base.json",
            r#"{"include": ["../types"]}"#,
        );
        assert!(!is_orphan(
            dir.path(),
            "types/orphan.d.ts",
            module(0, false, &[])
        ));
    }

    #[test]
    fn package_extends_adds_no_file_set() {
        let dir = project();
        write(
            dir.path(),
            "tsconfig.json",
            r#"{"extends": "@tsconfig/strictest/tsconfig.json", "include": ["src"]}"#,
        );
        assert!(is_orphan(
            dir.path(),
            "types/orphan.d.ts",
            module(0, false, &[])
        ));
    }

    #[test]
    fn every_extends_shape_gives_the_file_set_and_type_roots() {
        for shape in fallow_config::TsconfigExtendsShape::ALL {
            let dir = tempfile::tempdir().expect("temp dir");
            let root = dir.path();
            shape.write(root);
            for declaration in ["types/a.d.ts", "src/b.d.ts", "other/c.d.ts"] {
                write(root, declaration, "export interface A {}\n");
            }
            // A parent that does not parse keeps every file, so a broken
            // chain never reports a file as unused.
            let other_is_orphan = shape != fallow_config::TsconfigExtendsShape::MalformedParent;
            assert!(
                !is_orphan(root, "types/a.d.ts", module(0, false, &[])),
                "{}: typeRoots",
                shape.name()
            );
            assert!(
                !is_orphan(root, "src/b.d.ts", module(0, false, &[])),
                "{}: include",
                shape.name()
            );
            assert_eq!(
                is_orphan(root, "other/c.d.ts", module(0, false, &[])),
                other_is_orphan,
                "{}: outside the file set",
                shape.name()
            );
        }
    }

    #[test]
    fn nested_tsconfig_in_the_directory_chain_counts() {
        let dir = project();
        write(dir.path(), "tsconfig.json", r#"{"include": ["src"]}"#);
        write(dir.path(), "types/tsconfig.json", "{}");
        assert!(!is_orphan(
            dir.path(),
            "types/orphan.d.ts",
            module(0, false, &[])
        ));
    }

    #[test]
    fn declaration_stem_strips_every_declaration_suffix() {
        assert_eq!(declaration_stem(Path::new("a/b.d.ts")), Some("b"));
        assert_eq!(declaration_stem(Path::new("a/b.d.mts")), Some("b"));
        assert_eq!(declaration_stem(Path::new("a/b.css.d.cts")), Some("b.css"));
        assert_eq!(declaration_stem(Path::new("a/.d.ts")), None);
    }

    #[test]
    fn ambient_ts_script_is_seeded_only_when_covered_by_tsconfig_or_reference() {
        let dir = tempfile::tempdir().expect("temp dir");
        write(
            dir.path(),
            "src/types.ts",
            "declare module \"pkg\" { export const x: number; }\n",
        );
        assert!(!is_seeded_ambient(
            dir.path(),
            "src/types.ts",
            ambient_script_module(0),
            &[],
        ));

        write(dir.path(), "tsconfig.json", r#"{"include": ["src"]}"#);
        assert!(is_seeded_ambient(
            dir.path(),
            "src/types.ts",
            ambient_script_module(0),
            &[],
        ));

        write(
            dir.path(),
            "tsconfig.json",
            r#"{"include": ["src"], "exclude": ["src/types.ts"]}"#,
        );
        assert!(!is_seeded_ambient(
            dir.path(),
            "src/types.ts",
            ambient_script_module(0),
            &[],
        ));

        // typeRoots alone does not load non-declaration `.ts` scripts.
        write(
            dir.path(),
            "tsconfig.json",
            r#"{"include": ["app"], "compilerOptions": {"typeRoots": ["./src"]}}"#,
        );
        assert!(!is_seeded_ambient(
            dir.path(),
            "src/types.ts",
            ambient_script_module(0),
            &[],
        ));

        // Leading triple-slash reference path (with or without extension) seeds it.
        let referrer = DiscoveredFile {
            id: FileId(1),
            ..write(dir.path(), "app/index.ts", "export {};\n")
        };
        for target in ["../src/types.ts", "../src/types"] {
            assert!(
                is_seeded_ambient(
                    dir.path(),
                    "src/types.ts",
                    ambient_script_module(0),
                    &[(referrer.clone(), module(1, false, &[target]))],
                ),
                "{target} must seed src/types.ts"
            );
        }

        // Malformed tsconfig fallback does not affirmatively seed `.ts` scripts.
        write(dir.path(), "tsconfig.json", "{ not json");
        assert!(!is_seeded_ambient(
            dir.path(),
            "src/types.ts",
            ambient_script_module(0),
            &[],
        ));

        // Parse errors and `.mts` paths stay unseeded even when tsconfig covers them.
        write(dir.path(), "tsconfig.json", r#"{"include": ["src"]}"#);
        let broken = ModuleInfo {
            parse_error_count: 1,
            ..ambient_script_module(0)
        };
        assert!(!is_seeded_ambient(dir.path(), "src/types.ts", broken, &[]));
        write(
            dir.path(),
            "src/types.mts",
            "declare module \"pkg\" { export const x: number; }\n",
        );
        assert!(!is_seeded_ambient(
            dir.path(),
            "src/types.mts",
            ambient_script_module(0),
            &[],
        ));
    }

    #[test]
    fn ambient_ts_script_respects_module_detection_and_node_esm_mode() {
        let dir = tempfile::tempdir().expect("temp dir");
        write(
            dir.path(),
            "src/types.ts",
            "interface Local { id: string }\n",
        );
        let referrer = DiscoveredFile {
            id: FileId(1),
            ..write(dir.path(), "app/index.ts", "export {};\n")
        };

        // `moduleDetection: "force"` treats `.ts` files as modules for both
        // tsconfig include and `/// <reference path>` directives.
        write(
            dir.path(),
            "tsconfig.json",
            r#"{"include": ["src", "app"], "compilerOptions": {"moduleDetection": "force"}}"#,
        );
        assert!(!is_seeded_ambient(
            dir.path(),
            "src/types.ts",
            ambient_script_module(0),
            &[],
        ));
        assert!(!is_seeded_ambient(
            dir.path(),
            "src/types.ts",
            ambient_script_module(0),
            &[(referrer.clone(), module(1, false, &["../src/types"]))],
        ));

        // `module: "NodeNext"` under `"type": "module"` treats `.ts` as a
        // module unless `moduleDetection` is `"legacy"`.
        write(dir.path(), "package.json", r#"{"type": "module"}"#);
        write(
            dir.path(),
            "tsconfig.json",
            r#"{"include": ["src", "app"], "compilerOptions": {"module": "NodeNext"}}"#,
        );
        assert!(!is_seeded_ambient(
            dir.path(),
            "src/types.ts",
            ambient_script_module(0),
            &[],
        ));
        assert!(!is_seeded_ambient(
            dir.path(),
            "src/types.ts",
            ambient_script_module(0),
            &[(referrer, module(1, false, &["../src/types"]))],
        ));
        write(
            dir.path(),
            "tsconfig.json",
            r#"{"include": ["src"], "compilerOptions": {"module": "NodeNext", "moduleDetection": "legacy"}}"#,
        );
        assert!(is_seeded_ambient(
            dir.path(),
            "src/types.ts",
            ambient_script_module(0),
            &[],
        ));
        write(dir.path(), "package.json", r#"{"type": "commonjs"}"#);
        write(
            dir.path(),
            "tsconfig.json",
            r#"{"include": ["src"], "compilerOptions": {"module": "NodeNext"}}"#,
        );
        assert!(is_seeded_ambient(
            dir.path(),
            "src/types.ts",
            ambient_script_module(0),
            &[],
        ));
    }
}
