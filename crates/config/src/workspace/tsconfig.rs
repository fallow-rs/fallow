use std::path::{Component, Path, PathBuf};

use rustc_hash::FxHashSet;

#[path = "tsconfig_merged.rs"]
mod merged;

use merged::ExtendsWalk;
pub use merged::{
    MergedTsconfig, SourceLoader, TsconfigExtendsFinding, TsconfigFileSet, TsconfigPaths,
    TsconfigPattern, TsconfigValue,
};
#[cfg(any(test, feature = "testing"))]
#[path = "tsconfig_shapes.rs"]
mod shapes;
#[cfg(any(test, feature = "testing"))]
pub use shapes::TsconfigExtendsShape;

const MAX_EXTENDS_DEPTH: usize = 16;
/// The most distinct config files that the `extends` walk of one root config
/// reads. A walk over this limit fails closed, so an untrusted repository can
/// not make the walk read an unbounded number of files.
const MAX_EXTENDS_READS: usize = 256;
/// The most `extends` entries that the walk of one root config follows,
/// after it drops repeated specifiers of one array. A walk over this limit
/// fails closed.
const MAX_EXTENDS_ENTRIES: usize = 4096;
/// The read and entry limits of one project, as a multiple of the limits of
/// one root config. Without it, many hostile root configs would each spend a
/// full budget.
const PROJECT_BUDGET_ROOTS: usize = 16;
const DECLARATION_OUTPUT_SUFFIXES: &[&str] = &[".d.ts", ".d.mts", ".d.cts"];

#[derive(Debug, Clone, Default)]
struct CompilerOptions {
    root_dir: Option<PathBuf>,
    out_dir: Option<PathBuf>,
    declaration_dir: Option<PathBuf>,
    no_emit: Option<bool>,
    emit_declaration_only: Option<bool>,
    /// The folder of the leaf config. TypeScript 6 uses it as the default
    /// `rootDir`.
    config_dir: Option<PathBuf>,
}

/// How a mapping treats a config without an explicit `rootDir`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RootDirDefault {
    /// Skip the config. A package entry keeps its other fallbacks.
    Skip,
    /// Use the folder of the config, as TypeScript 6 does. The config then
    /// maps an existing source file, but does not claim the output.
    ConfigDir,
}

/// Outcome for a package entry that may point into a configured TypeScript output directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TsconfigOutputResolution {
    /// No supported config declares this entry as an output.
    Unconfigured,
    /// A config declares the output path, but the configs map it to two or
    /// more source files.
    ConfiguredButUnresolved,
    /// A config declares the output path, but no config maps it to an
    /// existing source file. A `noEmit` config maps nothing. Another build
    /// tool can own the output, so a caller may try its own source mapping.
    ConfiguredWithoutSource,
    /// The configured output maps to one source file inside the project.
    Resolved(PathBuf),
}

/// Static package output mappings read from a package's TypeScript configs.
#[derive(Debug, Clone, Default)]
pub struct TsconfigOutputMap {
    root: Option<PathBuf>,
    display_root: Option<PathBuf>,
    configs: Vec<CompilerOptions>,
}

impl TsconfigOutputMap {
    /// Read root-level tsconfig files once, resolving static relative and package `extends` paths.
    #[must_use]
    pub fn from_project(root: &Path) -> Self {
        let display_root = root.to_path_buf();
        let Some(canonical_root) = fallow_io::canonical_cache::canonicalize_dir(root).ok() else {
            return Self::default();
        };
        let Some(config_paths) = tsconfig_paths(&canonical_root) else {
            return Self::default();
        };
        // The root configs share one walk, so they share its memo and the
        // budget of the project.
        let mut walk = ExtendsWalk::with_real_package_paths();
        let configs = config_paths
            .iter()
            .filter_map(|path| CompilerOptions::from_merged(&walk.read(path, None)?))
            .collect();
        Self {
            root: Some(canonical_root),
            display_root: Some(display_root),
            configs,
        }
    }

    /// Resolve an absolute output path, such as the target of a relative import,
    /// to its source file.
    ///
    /// The path does not need to exist on disk. A path outside the project root
    /// of this map is [`TsconfigOutputResolution::Unconfigured`].
    #[must_use]
    pub fn resolve_source_for_output_path(
        &self,
        output_path: &Path,
        source_extensions: &[&str],
    ) -> TsconfigOutputResolution {
        let Some(output_path) = normalize_path(output_path) else {
            return TsconfigOutputResolution::Unconfigured;
        };
        let relative = [self.display_root.as_deref(), self.root.as_deref()]
            .into_iter()
            .flatten()
            .find_map(|root| output_path.strip_prefix(root).ok());
        let Some(entry) = relative.and_then(Path::to_str) else {
            return TsconfigOutputResolution::Unconfigured;
        };
        self.resolve_source(entry, source_extensions, RootDirDefault::ConfigDir)
    }

    /// Resolve a generated entry while preserving whether the output was configured.
    #[must_use]
    pub fn resolve_source_for_entry(
        &self,
        entry: &str,
        source_extensions: &[&str],
    ) -> TsconfigOutputResolution {
        self.resolve_source(entry, source_extensions, RootDirDefault::Skip)
    }

    /// Whether `entry` carries an emitted JavaScript or declaration suffix that
    /// a `tsconfig` `outDir` or `declarationDir` mapping can resolve to source.
    #[must_use]
    pub fn entry_has_output_suffix(entry: &str) -> bool {
        let path = Path::new(entry);
        let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
            return false;
        };
        if DECLARATION_OUTPUT_SUFFIXES
            .iter()
            .any(|suffix| file_name.ends_with(suffix))
        {
            return true;
        }
        matches!(
            path.extension().and_then(|ext| ext.to_str()),
            Some("js" | "jsx" | "mjs" | "cjs")
        )
    }

    fn resolve_source(
        &self,
        entry: &str,
        source_extensions: &[&str],
        root_dir_default: RootDirDefault,
    ) -> TsconfigOutputResolution {
        if !Self::entry_has_output_suffix(entry) {
            return TsconfigOutputResolution::Unconfigured;
        }
        let Some(root) = self.root.as_deref() else {
            return TsconfigOutputResolution::Unconfigured;
        };
        let Some(output) = OutputEntry::new(root, entry) else {
            return TsconfigOutputResolution::Unconfigured;
        };
        let mut sources = SourceCandidates::default();
        for options in &self.configs {
            sources.add_config(options, &output, root, source_extensions, root_dir_default);
        }
        sources.resolution(root, self.display_root.as_deref())
    }
}

/// An output path inside the project root, such as `dist/index.js`.
struct OutputEntry {
    path: PathBuf,
    is_declaration: bool,
}

impl OutputEntry {
    /// `None` for an absolute entry, an entry that leaves the root, or an
    /// entry without a UTF-8 file name.
    fn new(root: &Path, entry: &str) -> Option<Self> {
        let entry_path = Path::new(entry);
        if entry_path.is_absolute()
            || entry_path
                .components()
                .any(|component| matches!(component, Component::ParentDir))
        {
            return None;
        }
        let path = normalize_path(&root.join(entry_path))?;
        let file_name = path.file_name()?.to_str()?;
        let is_declaration = DECLARATION_OUTPUT_SUFFIXES
            .iter()
            .any(|suffix| file_name.ends_with(suffix));
        Some(Self {
            path,
            is_declaration,
        })
    }
}

impl CompilerOptions {
    /// The folder where this config emits `output`.
    fn output_dir(&self, output: &OutputEntry) -> Option<&Path> {
        if output.is_declaration {
            self.declaration_dir.as_deref().or(self.out_dir.as_deref())
        } else {
            self.out_dir.as_deref()
        }
    }

    /// Whether this config emits `output` itself. With `emitDeclarationOnly`,
    /// another tool (swc, Babel, a bundler) can emit the JavaScript into
    /// `outDir` with the same layout. A source file with the same stem then
    /// maps, but the config does not claim the output, so the callers keep
    /// their other fallbacks.
    fn claims_output(&self, output: &OutputEntry) -> bool {
        output.is_declaration || !self.emit_declaration_only.unwrap_or(false)
    }
}

/// The source files that the configs map one output path to.
///
/// Candidates of a config with an explicit `rootDir` win over the candidates
/// of a config folder default, so an inferred `rootDir` can not make an
/// explicit mapping ambiguous.
#[derive(Default)]
struct SourceCandidates {
    explicit: FxHashSet<PathBuf>,
    inferred: FxHashSet<PathBuf>,
    /// A config with an explicit `rootDir` claims the output path.
    configured: bool,
}

impl SourceCandidates {
    fn add_config(
        &mut self,
        options: &CompilerOptions,
        output: &OutputEntry,
        root: &Path,
        source_extensions: &[&str],
        root_dir_default: RootDirDefault,
    ) {
        let Some(output_dir) = options.output_dir(output) else {
            return;
        };
        let Some((source_stem, family_extensions)) =
            source_suffix_for_output(&output.path, output_dir)
        else {
            return;
        };
        let (root_dir, target) = match (options.root_dir.as_deref(), root_dir_default) {
            (Some(root_dir), _) => {
                self.configured |= options.claims_output(output);
                (root_dir, &mut self.explicit)
            }
            (None, RootDirDefault::ConfigDir) => match options.config_dir.as_deref() {
                Some(config_dir) => (config_dir, &mut self.inferred),
                None => return,
            },
            (None, RootDirDefault::Skip) => return,
        };
        if options.no_emit.unwrap_or(false) {
            return;
        }
        let sources = family_extensions
            .iter()
            .filter(|extension| source_extensions.contains(extension))
            .filter_map(|extension| existing_source(root, root_dir, &source_stem, extension));
        target.extend(sources);
    }

    fn resolution(self, root: &Path, display_root: Option<&Path>) -> TsconfigOutputResolution {
        let configured = self.configured;
        let candidates = if self.explicit.is_empty() {
            self.inferred
        } else {
            self.explicit
        };
        if candidates.is_empty() && configured {
            return TsconfigOutputResolution::ConfiguredWithoutSource;
        }
        if candidates.len() != 1 {
            return if configured {
                TsconfigOutputResolution::ConfiguredButUnresolved
            } else {
                TsconfigOutputResolution::Unconfigured
            };
        }
        candidates
            .into_iter()
            .next()
            .and_then(|source| Some(display_root?.join(source.strip_prefix(root).ok()?)))
            .map_or(
                TsconfigOutputResolution::ConfiguredButUnresolved,
                TsconfigOutputResolution::Resolved,
            )
    }
}

/// The canonical source file `root_dir/source_stem.extension` when it exists
/// inside `root`.
fn existing_source(
    root: &Path,
    root_dir: &Path,
    source_stem: &Path,
    extension: &str,
) -> Option<PathBuf> {
    let candidate = root_dir.join(append_extension(source_stem, extension)?);
    let meta = std::fs::symlink_metadata(&candidate).ok()?;
    let canonical = fallow_io::canonical_cache::canonicalize_with_meta(&candidate, &meta).ok()?;
    if !canonical.starts_with(root) {
        return None;
    }
    let is_file = if meta.file_type().is_symlink() {
        canonical.is_file()
    } else {
        meta.is_file()
    };
    is_file.then_some(canonical)
}

fn is_tsconfig_file_name(name: &str) -> bool {
    name.starts_with("tsconfig")
        && Path::new(name).extension().is_some_and(|extension| {
            extension.eq_ignore_ascii_case("json") || extension.eq_ignore_ascii_case("jsonc")
        })
}

fn tsconfig_paths(root: &Path) -> Option<Vec<PathBuf>> {
    let mut configs = std::fs::read_dir(root)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let file_name = entry.file_name();
            if !file_name.to_str().is_some_and(is_tsconfig_file_name) {
                return None;
            }
            let path = entry.path();
            path.is_file().then_some(path)
        })
        .collect::<Vec<_>>();
    configs.sort();
    Some(configs)
}

impl CompilerOptions {
    /// The output options of a merged config. `None` when the chain is not
    /// complete, or when an output option does not have the type that
    /// TypeScript needs, so an unclear config maps no output.
    fn from_merged(merged: &MergedTsconfig) -> Option<Self> {
        if !merged.is_complete() {
            return None;
        }
        Some(Self {
            root_dir: strict_path_option(merged, "rootDir").ok()?,
            out_dir: strict_path_option(merged, "outDir").ok()?,
            declaration_dir: strict_path_option(merged, "declarationDir").ok()?,
            no_emit: strict_bool_option(merged, "noEmit").ok()?,
            emit_declaration_only: strict_bool_option(merged, "emitDeclarationOnly").ok()?,
            config_dir: Some(merged.config_dir().to_path_buf()),
        })
    }
}

/// An output option whose value TypeScript does not accept.
struct InvalidOption;

/// `Ok(None)` when no config sets the option.
fn strict_path_option(
    merged: &MergedTsconfig,
    name: &str,
) -> Result<Option<PathBuf>, InvalidOption> {
    let Some(option) = merged.compiler_option(name) else {
        return Ok(None);
    };
    option
        .as_str()
        .and_then(|value| merged.resolve_path(value, option.origin()))
        .map(Some)
        .ok_or(InvalidOption)
}

/// `Ok(None)` when no config sets the option.
fn strict_bool_option(merged: &MergedTsconfig, name: &str) -> Result<Option<bool>, InvalidOption> {
    let Some(option) = merged.compiler_option(name) else {
        return Ok(None);
    };
    option.value().as_bool().map(Some).ok_or(InvalidOption)
}

/// Find the configs in the `extends` chain of `config_path` that exist but fail
/// to parse. `value` is the already parsed content of `config_path`.
///
/// Returns `(path, parser message)` pairs in walk order. A target that does not
/// resolve to a file is skipped, because this walk reports syntax only. The
/// walk follows string and array `extends` with the same lookup that
/// [`TsconfigOutputMap`] uses, and stops at [`MAX_EXTENDS_DEPTH`].
pub(super) fn malformed_extends_parents(
    config_path: &Path,
    value: &serde_json::Value,
) -> Vec<(PathBuf, String)> {
    let mut malformed = Vec::new();
    let mut visited = FxHashSet::default();
    visited.insert(config_path.to_path_buf());
    let mut frontier = extends_parents(config_path, value)
        .into_iter()
        .map(|parent| (parent, 1))
        .collect::<Vec<_>>();
    while let Some((path, depth)) = frontier.pop() {
        if depth > MAX_EXTENDS_DEPTH || !visited.insert(path.clone()) {
            continue;
        }
        let Ok(content) = fallow_io::read_guard::read_to_string_bounded(
            &path,
            fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
        ) else {
            continue;
        };
        match crate::jsonc::parse_to_value::<serde_json::Value>(
            content.trim_start_matches('\u{FEFF}'),
        ) {
            Ok(parent_value) => frontier.extend(
                extends_parents(&path, &parent_value)
                    .into_iter()
                    .map(|parent| (parent, depth + 1)),
            ),
            Err(error) => malformed.push((path, error.to_string())),
        }
    }
    malformed
}

/// The files that `config_path` pulls in, transitively: the tsconfig files
/// through `extends` (one string or an array) and `references[].path`, and the
/// package manifests that select the config of an `extends`.
///
/// The result excludes `config_path` and is in walk order. A target that does
/// not resolve to a file, or a file that does not parse, ends the walk on that
/// branch. The walk stops after 16 levels, the same limit as the `extends`
/// walk of [`TsconfigOutputMap`].
#[must_use]
pub fn tsconfig_linked_files(config_path: &Path) -> Vec<PathBuf> {
    let mut visited = FxHashSet::default();
    visited.insert(config_path.to_path_buf());
    let mut linked = Vec::new();
    let mut frontier = vec![(config_path.to_path_buf(), 0)];
    while let Some((path, depth)) = frontier.pop() {
        if depth >= MAX_EXTENDS_DEPTH {
            continue;
        }
        let Some(value) = read_tsconfig_value(&path) else {
            continue;
        };
        for manifest in extends_manifests(&path, &value) {
            if visited.insert(manifest.clone()) {
                linked.push(manifest);
            }
        }
        let targets = extends_parents(&path, &value)
            .into_iter()
            .chain(directory_extends_files(&path, &value))
            .chain(reference_targets(&path, &value));
        for target in targets {
            if visited.insert(target.clone()) {
                linked.push(target.clone());
                frontier.push((target, depth + 1));
            }
        }
    }
    linked
}

/// The config files that `references[].path` names. A reference path is a
/// config file or a directory that holds a `tsconfig.json`.
fn reference_targets(config_path: &Path, value: &serde_json::Value) -> Vec<PathBuf> {
    let (Some(config_dir), Some(references)) = (
        config_path.parent(),
        value
            .get("references")
            .and_then(serde_json::Value::as_array),
    ) else {
        return Vec::new();
    };
    references
        .iter()
        .filter_map(|reference| reference.get("path")?.as_str())
        .filter_map(|target| {
            let target = normalize_path(&config_dir.join(target))?;
            if target.is_file() {
                return Some(target);
            }
            let directory_config = target.join("tsconfig.json");
            directory_config.is_file().then_some(directory_config)
        })
        .collect()
}

/// The resolved parent configs of one tsconfig: `extends` is one string or,
/// since TypeScript 5.0, an array of strings.
fn extends_parents(config_path: &Path, value: &serde_json::Value) -> Vec<PathBuf> {
    extends_specifiers(value)
        .into_iter()
        .filter_map(|target| resolve_extends_path(config_path, target))
        .collect()
}

fn extends_specifiers(value: &serde_json::Value) -> Vec<&str> {
    match value.get("extends") {
        Some(serde_json::Value::String(target)) => vec![target.as_str()],
        Some(serde_json::Value::Array(items)) => {
            items.iter().filter_map(serde_json::Value::as_str).collect()
        }
        _ => Vec::new(),
    }
}

/// True when `oxc_resolver` finds an `extends` specifier with a package lookup
/// or in the `imports` field.
fn needs_manifest(specifier: &str) -> bool {
    !specifier.is_empty() && !specifier.starts_with('.') && !is_local_extends(specifier)
}

/// The existing manifests that the lookup of each package in `extends` can
/// read. Their fields select the config, so an edit of one can change the
/// result:
///
/// - the nearest `package.json` of the config, which can name the package
///   itself or hold the `imports` field;
/// - the `package.json` of each installed copy, and of each directory on the
///   way to a subpath.
fn extends_manifests(config_path: &Path, value: &serde_json::Value) -> Vec<PathBuf> {
    let Some(config_dir) = config_path.parent() else {
        return Vec::new();
    };
    let specifiers: Vec<&str> = extends_specifiers(value)
        .into_iter()
        .filter(|specifier| needs_manifest(specifier))
        .collect();
    if specifiers.is_empty() {
        return Vec::new();
    }
    let mut manifests = Vec::new();
    for dir in fallow_io::audit_snapshot::lookup_ancestors(config_dir) {
        manifests.push(dir.join("package.json"));
        for (package, subpath) in specifiers
            .iter()
            .filter_map(|specifier| package_extends_parts(specifier))
        {
            let mut package_dir = dir.join("node_modules").join(package);
            manifests.push(package_dir.join("package.json"));
            for step in subpath.iter().flat_map(|subpath| subpath.split('/')) {
                package_dir.push(step);
                manifests.push(package_dir.join("package.json"));
            }
        }
    }
    manifests.retain(|manifest| manifest.is_file());
    manifests
}

/// The files of the directory that an `extends` of `"."` or `".."` names.
/// TypeScript prefers the `tsconfig` field of the manifest, and
/// `oxc_resolver` always reads `tsconfig.json`. So the cache key needs both.
fn directory_extends_files(config_path: &Path, value: &serde_json::Value) -> Vec<PathBuf> {
    let Some(config_dir) = config_path.parent() else {
        return Vec::new();
    };
    extends_specifiers(value)
        .into_iter()
        .filter(|specifier| is_directory_extends(specifier))
        .filter_map(|specifier| normalize_path(&config_dir.join(specifier)))
        .flat_map(|dir| [dir.join("package.json"), dir.join("tsconfig.json")])
        .filter(|path| path.is_file())
        .collect()
}

fn read_tsconfig_value(config_path: &Path) -> Option<serde_json::Value> {
    let content = fallow_io::read_guard::read_to_string_bounded(
        config_path,
        fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
    )
    .ok()?;
    crate::jsonc::parse_to_value(content.trim_start_matches('\u{FEFF}')).ok()
}

/// True when an `extends` specifier names a file path and not a package.
fn is_local_extends(extends: &str) -> bool {
    Path::new(extends).is_absolute()
        || extends.starts_with("./")
        || extends.starts_with("../")
        || is_directory_extends(extends)
}

/// True for the two `extends` specifiers that TypeScript resolves only as a
/// directory: `"."` and `".."`.
fn is_directory_extends(extends: &str) -> bool {
    matches!(extends, "." | "..")
}

fn resolve_extends_path(config_path: &Path, extends: &str) -> Option<PathBuf> {
    let target = find_extends_path(config_path, extends);
    if fallow_io::installed_reads::is_recording() {
        record_installed_lookup(config_path, extends, target.as_deref());
    }
    target
}

/// Record how an installed preset resolved, for the owner of a cached result.
/// A specifier with a file path is recorded only for a config that is
/// installed itself. Each other config with such a specifier is a file of the
/// project.
fn record_installed_lookup(config_path: &Path, extends: &str, target: Option<&Path>) {
    use fallow_io::audit_snapshot::snapshot_root;
    use fallow_io::installed_reads::{is_installed_path, record_lookup};

    if Path::new(extends).is_absolute()
        || (is_local_extends(extends) && !is_installed_path(config_path))
    {
        return;
    }
    let Some(config_dir) = config_path.parent() else {
        return;
    };
    let resolved = target.and_then(|target| dunce::canonicalize(target).ok());
    if snapshot_root(config_dir).is_none() {
        // A reader can open the real path of the preset. When that path does
        // not show the `node_modules` directory, this read records the file.
        if let (Some(target), Some(real)) = (target, &resolved)
            && !is_installed_path(real)
        {
            let _ = fallow_io::read_guard::read_to_string_bounded(
                target,
                fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
            );
        }
        record_lookup(config_dir, extends, resolved.as_deref());
        return;
    }
    // The snapshot holds the target itself, so it comes from the base commit.
    if resolved
        .as_deref()
        .is_some_and(|target| snapshot_root(target).is_some())
    {
        return;
    }
    // The snapshot has no link to a package that only the head has. So the
    // record has the result of the checkout, which a later run can compare.
    if let Some(dir) = fallow_io::snapshot_checkout::path_in_checkout(config_dir) {
        let target = installed_extends_target(&dir, extends);
        record_lookup(&dir, extends, target.as_deref());
    }
}

/// The resolved file that the `extends` specifier `specifier` of a config in
/// `config_dir` gives now. The owner of a cached result compares it with the
/// recorded lookup.
#[must_use]
pub fn installed_extends_target(config_dir: &Path, specifier: &str) -> Option<PathBuf> {
    find_extends_path(&config_dir.join("tsconfig.json"), specifier)
        .and_then(|target| dunce::canonicalize(target).ok())
}

fn find_extends_path(config_path: &Path, extends: &str) -> Option<PathBuf> {
    let path = Path::new(extends);
    let config_dir = config_path.parent()?;
    if !is_local_extends(extends) {
        return resolve_package_extends(config_dir, extends);
    }
    let path = normalize_path(&config_dir.join(path))?;
    if is_directory_extends(extends) {
        return directory_tsconfig(&crate::project_scope_base(config_dir), &path);
    }
    if path.is_file() {
        return Some(path);
    }
    let directory_config = path.join("tsconfig.json");
    if directory_config.is_file() {
        return Some(directory_config);
    }
    let file_name = path.file_name()?.to_string_lossy();
    if !file_name.ends_with(".json") && !file_name.ends_with(".jsonc") {
        let json = append_path_suffix(&path, ".json")?;
        if json.is_file() {
            return Some(json);
        }
        let jsonc = append_path_suffix(&path, ".jsonc")?;
        if jsonc.is_file() {
            return Some(jsonc);
        }
    }
    None
}

fn resolve_package_extends(config_dir: &Path, extends: &str) -> Option<PathBuf> {
    let (package_name, subpath) = package_extends_parts(extends)?;
    let scope = crate::project_scope_base(config_dir);
    let mut directory = config_dir.to_path_buf();

    for _ in 0..MAX_EXTENDS_DEPTH {
        let package_root = directory.join("node_modules").join(&package_name);
        if package_root.is_dir() {
            let package_root = base_package_dir(&scope, package_root);
            if let Some(subpath) = subpath.as_deref() {
                return package_subpath_tsconfig(&scope, &package_root, subpath);
            }
            return package_root_tsconfig(&scope, &package_root);
        }
        if !directory.pop() {
            break;
        }
    }
    None
}

/// The directory to read an installed package from. In an audit base snapshot,
/// a link to a workspace package of the checkout gives the directory of that
/// package in the snapshot. Then a config that the head renamed or removed
/// still resolves at the base.
fn base_package_dir(scope: &Path, package_root: PathBuf) -> PathBuf {
    if fallow_io::audit_snapshot::snapshot_root(scope).is_none() {
        return package_root;
    }
    let Ok(target) = dunce::canonicalize(&package_root) else {
        return package_root;
    };
    if target.starts_with(scope) {
        return package_root;
    }
    match fallow_io::snapshot_checkout::checkout_path(scope, &target) {
        Some(fallow_io::snapshot_checkout::CheckoutPath::BaseVersion(base)) => base,
        _ => package_root,
    }
}

fn package_subpath_tsconfig(scope: &Path, package_root: &Path, subpath: &str) -> Option<PathBuf> {
    let package_json_path = package_root.join("package.json");
    // The manifest read is bounded, and a manifest that resolves outside the
    // project scope base `scope` is not read, as for other installed
    // manifests.
    if package_json_path.is_file()
        && let Ok(package_json) =
            crate::PackageJson::read_source_in_scope(scope, &package_json_path)
    {
        let package_json: serde_json::Value = serde_json::from_str(&package_json).ok()?;
        if let Some(exports) = package_json.get("exports") {
            let serde_json::Value::Object(exports) = exports else {
                return None;
            };
            let target = exported_subpath_target(exports, &format!("./{subpath}"))?;
            return resolve_exported_config_file(package_root, &target);
        }
    }
    resolve_config_file(package_root, &format!("./{subpath}"))
}

/// Find the string target of an `exports` key: the exact key first, then the
/// `*` pattern with the longest prefix, as Node.js matches them.
fn exported_subpath_target(
    exports: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Option<String> {
    if let Some(target) = exports.get(key) {
        return target.as_str().map(str::to_string);
    }
    let (_, target, matched) = exports
        .iter()
        .filter_map(|(pattern, target)| {
            let (prefix, suffix) = pattern.split_once('*')?;
            if suffix.contains('*') || key.len() < prefix.len() + suffix.len() {
                return None;
            }
            let matched = key.strip_prefix(prefix)?.strip_suffix(suffix)?;
            Some((prefix.len(), target, matched))
        })
        .max_by_key(|(prefix_len, _, _)| *prefix_len)?;
    Some(target.as_str()?.replace('*', matched))
}

fn package_extends_parts(extends: &str) -> Option<(PathBuf, Option<String>)> {
    let parts = extends.split('/').collect::<Vec<_>>();
    let package_parts = if parts.first()?.starts_with('@') {
        2
    } else {
        1
    };
    if parts.len() < package_parts || parts.iter().any(|part| part.is_empty() || *part == "..") {
        return None;
    }
    let package = parts[..package_parts].join("/");
    let subpath = (parts.len() > package_parts).then(|| parts[package_parts..].join("/"));
    Some((PathBuf::from(package), subpath))
}

fn package_root_tsconfig(scope: &Path, package_root: &Path) -> Option<PathBuf> {
    let package_json_path = package_root.join("package.json");
    // The manifest read is bounded, and a manifest that resolves outside the
    // project scope base `scope` is not read, as for other installed
    // manifests.
    if package_json_path.is_file()
        && let Ok(package_json) =
            crate::PackageJson::read_source_in_scope(scope, &package_json_path)
    {
        let package_json: serde_json::Value = serde_json::from_str(&package_json).ok()?;
        if let Some(exports) = package_json.get("exports") {
            let target = match exports {
                serde_json::Value::String(target) => Some(target.as_str()),
                serde_json::Value::Object(map) => map.get(".").and_then(serde_json::Value::as_str),
                _ => None,
            }?;
            return resolve_exported_config_file(package_root, target);
        }
        if let Some(tsconfig) = package_json.get("tsconfig") {
            return resolve_package_tsconfig_field(package_root, tsconfig.as_str()?);
        }
    }
    let conventional = package_root.join("tsconfig.json");
    conventional.is_file().then_some(conventional)
}

/// The config of a directory that an `extends` of `"."` or `".."` names: the
/// `tsconfig` field of its `package.json`, then its `tsconfig.json`.
fn directory_tsconfig(scope: &Path, directory: &Path) -> Option<PathBuf> {
    let from_field = || {
        let source =
            crate::PackageJson::read_source_in_scope(scope, &directory.join("package.json"))
                .ok()?;
        let manifest: serde_json::Value = serde_json::from_str(&source).ok()?;
        let target = normalize_path(&directory.join(manifest.get("tsconfig")?.as_str()?))?;
        let with_suffix = append_path_suffix(&target, ".json");
        std::iter::once(target)
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "json")
            })
            .chain(with_suffix)
            .find(|path| path.is_file())
    };
    from_field().or_else(|| {
        let conventional = directory.join("tsconfig.json");
        conventional.is_file().then_some(conventional)
    })
}

fn resolve_package_tsconfig_field(package_root: &Path, target: &str) -> Option<PathBuf> {
    if target.starts_with("./") {
        return resolve_config_file(package_root, target);
    }
    if target.is_empty()
        || target.starts_with('/')
        || target.contains('*')
        || Path::new(target)
            .components()
            .any(|component| matches!(component, Component::ParentDir))
    {
        return None;
    }
    resolve_config_file(package_root, &format!("./{target}"))
}

fn resolve_exported_config_file(root: &Path, target: &str) -> Option<PathBuf> {
    let path = resolve_config_target(root, target)?;
    (path.extension()? == "json" && path.is_file()).then_some(path)
}

fn resolve_config_file(root: &Path, target: &str) -> Option<PathBuf> {
    let path = resolve_config_target(root, target)?;
    if path
        .extension()
        .is_some_and(|extension| extension == "json")
        && path.is_file()
    {
        return Some(path);
    }
    let candidate = append_path_suffix(&path, ".json")?;
    candidate.is_file().then_some(candidate)
}

fn resolve_config_target(root: &Path, target: &str) -> Option<PathBuf> {
    if !target.starts_with("./") || target.contains('*') {
        return None;
    }
    let relative = Path::new(target);
    relative.file_name()?;
    if relative
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return None;
    }
    normalize_path(&root.join(relative))
}

fn source_suffix_for_output(
    entry: &Path,
    out_dir: &Path,
) -> Option<(PathBuf, &'static [&'static str])> {
    let relative = entry.strip_prefix(out_dir).ok()?;
    let file_name = relative.file_name()?.to_str()?;
    output_source_stem(relative, file_name)
}

fn output_source_stem(path: &Path, file_name: &str) -> Option<(PathBuf, &'static [&'static str])> {
    if let Some(suffix) = DECLARATION_OUTPUT_SUFFIXES
        .iter()
        .find(|suffix| file_name.ends_with(**suffix))
    {
        let stem = file_name.strip_suffix(suffix)?;
        let extensions = match *suffix {
            ".d.ts" => &["ts", "tsx", "js", "jsx"][..],
            ".d.mts" => &["mts", "mjs"][..],
            ".d.cts" => &["cts", "cjs"][..],
            _ => return None,
        };
        return Some((path.parent()?.join(stem), extensions));
    }

    let extension = path.extension()?.to_str()?;
    let stem = file_name.strip_suffix(&format!(".{extension}"))?;
    let extensions = match extension {
        "js" => &["ts", "tsx", "js", "jsx"][..],
        "jsx" => &["tsx", "jsx"][..],
        "mjs" => &["mts", "mjs"][..],
        "cjs" => &["cts", "cjs"][..],
        _ => return None,
    };
    Some((path.parent()?.join(stem), extensions))
}

fn append_extension(stem: &Path, extension: &str) -> Option<PathBuf> {
    let file_name = stem.file_name()?.to_str()?;
    Some(stem.parent()?.join(format!("{file_name}.{extension}")))
}

fn append_path_suffix(path: &Path, suffix: &str) -> Option<PathBuf> {
    let file_name = path.file_name()?.to_str()?;
    Some(path.parent()?.join(format!("{file_name}{suffix}")))
}

fn normalize_path(path: &Path) -> Option<PathBuf> {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => normalized.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    return None;
                }
            }
            Component::Normal(part) => normalized.push(part),
        }
    }
    Some(normalized)
}

#[cfg(test)]
#[path = "tsconfig_tests.rs"]
mod tests;
