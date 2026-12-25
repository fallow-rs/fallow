use std::path::{Path, PathBuf};

use rustc_hash::{FxHashMap, FxHashSet};

use fallow_config::{PackageJson, ResolvedConfig, WorkspaceInfo};
use fallow_types::discover::{DiscoveredFile, FileId};
use fallow_types::extract::{ImportLoadKind, SemanticFact};

use crate::extract::{ImportInfo, ImportedName, parse_from_content};
use crate::plugins::AggregatedPluginResult;
use crate::resolve::{
    ResolveAllImportsInput, ResolveResult, ResolvedImport, ResolvedModule, ResolvedProject,
    ResolverSession, extract_package_name, extract_package_name_from_node_modules_path,
    is_bare_specifier, resolve_all_imports_with_session,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExternalStylePackageUse {
    BuildTime,
    Runtime,
}

impl ExternalStylePackageUse {
    const fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::Runtime, _) | (_, Self::Runtime) => Self::Runtime,
            (Self::BuildTime, Self::BuildTime) => Self::BuildTime,
        }
    }

    const fn through_edge(self, edge: Self) -> Self {
        match edge {
            Self::BuildTime => Self::BuildTime,
            Self::Runtime => self,
        }
    }
}

fn record_style_package(
    packages: &mut FxHashMap<String, ExternalStylePackageUse>,
    name: String,
    kind: ExternalStylePackageUse,
) {
    packages
        .entry(name)
        .and_modify(|existing| *existing = existing.merge(kind))
        .or_insert(kind);
}

fn build_time_span_starts(module: &ResolvedModule) -> FxHashSet<u32> {
    module
        .semantic_facts
        .iter()
        .filter_map(|fact| match fact {
            SemanticFact::ImportLoadKindOverride(override_fact)
                if override_fact.kind == ImportLoadKind::BuildTime =>
            {
                Some(override_fact.span_start)
            }
            _ => None,
        })
        .collect()
}

/// The packages behind the external stylesheets that a module imports.
#[derive(Default)]
struct ExternalStylePackages {
    /// Each package whose files the build reads, also through nested imports.
    used: FxHashMap<String, ExternalStylePackageUse>,
    /// One record for each import that names its package. A package that no
    /// manifest declares is an `unlisted-dependency` at these imports only.
    named: Vec<(String, ResolvedImport)>,
}

/// The package that `source` names, when `path` is a file of that package. A
/// Sass load path or an alias can lead to a file in `node_modules` under
/// another name. Such an import names no package.
fn named_package(source: &str, path: &Path) -> Option<String> {
    let specifier = source.strip_prefix('~').unwrap_or(source);
    if !is_bare_specifier(specifier) {
        return None;
    }
    let owner = extract_package_name_from_node_modules_path(path)?;
    (extract_package_name(specifier) == owner).then_some(owner)
}

fn collect_external_style_packages(
    module: &ResolvedModule,
    scanner: &mut ExternalStylePackageScanner<'_>,
    static_dir_mappings: &[(PathBuf, String)],
    build_time_spans: &mut Option<FxHashSet<u32>>,
) -> ExternalStylePackages {
    let mut packages = ExternalStylePackages::default();
    for import in module.all_resolved_imports() {
        let ResolveResult::ExternalFile(path) = &import.target else {
            continue;
        };
        if !is_trackable_external_style_path(path)
            || is_storybook_static_dir_external_style(&module.path, path, static_dir_mappings)
        {
            continue;
        }
        let spans = build_time_spans.get_or_insert_with(|| build_time_span_starts(module));
        let edge_kind = if spans.contains(&import.info.span.start) {
            ExternalStylePackageUse::BuildTime
        } else {
            ExternalStylePackageUse::Runtime
        };
        if !import.info.span.is_empty()
            && let Some(name) = named_package(&import.info.source, path)
        {
            let mut record = synthetic_package_import(name.clone(), edge_kind);
            record.info.source.clone_from(&import.info.source);
            record.info.span = import.info.span;
            packages.named.push((name, record));
        }
        for (package_name, child_kind) in scanner.scan(path) {
            record_style_package(
                &mut packages.used,
                package_name,
                child_kind.through_edge(edge_kind),
            );
        }
    }
    packages
}

fn collect_existing_package_uses(
    module: &ResolvedModule,
    build_time_spans: &FxHashSet<u32>,
) -> FxHashMap<String, ExternalStylePackageUse> {
    let mut existing_packages = FxHashMap::default();
    for import in module.all_resolved_imports() {
        let (name, kind) = match &import.target {
            ResolveResult::BuildTimeNpmPackage(name) => (name, ExternalStylePackageUse::BuildTime),
            ResolveResult::NpmPackage(name) | ResolveResult::CommonJsNpmPackage(name) => {
                let kind = if build_time_spans.contains(&import.info.span.start) {
                    ExternalStylePackageUse::BuildTime
                } else {
                    ExternalStylePackageUse::Runtime
                };
                (name, kind)
            }
            _ => continue,
        };
        record_style_package(&mut existing_packages, name.clone(), kind);
    }
    existing_packages
}

fn package_use_already_covered(
    existing_packages: &FxHashMap<String, ExternalStylePackageUse>,
    package_name: &str,
    kind: ExternalStylePackageUse,
) -> bool {
    existing_packages
        .get(package_name)
        .is_some_and(|&existing_kind| {
            existing_kind == ExternalStylePackageUse::Runtime
                || kind == ExternalStylePackageUse::BuildTime
        })
}

pub fn augment_external_style_package_usage(
    project: &mut ResolvedProject,
    config: &ResolvedConfig,
    workspaces: &[WorkspaceInfo],
    plugin_result: &AggregatedPluginResult,
) {
    let mut scanner = ExternalStylePackageScanner::new(config, workspaces, plugin_result);
    let dependency_scopes = collect_declared_dependency_scopes(config, workspaces);
    let workspace_names: FxHashSet<&str> = workspaces.iter().map(|ws| ws.name.as_str()).collect();

    for module in &mut project.modules {
        let mut build_time_spans = None;
        let packages = collect_external_style_packages(
            module,
            &mut scanner,
            &plugin_result.static_dir_mappings,
            &mut build_time_spans,
        );
        // Most modules import no external stylesheet. The scope lookup below
        // tests the module path against each workspace root.
        if packages.used.is_empty() {
            continue;
        }

        let spans = build_time_spans.get_or_insert_with(|| build_time_span_starts(module));
        let declared_packages = declared_packages_for_module(&module.path, &dependency_scopes);
        let is_declared =
            |name: &str| declared_packages.is_some_and(|declared| declared.contains(name));
        let existing_packages = collect_existing_package_uses(module, spans);
        module.resolved_imports.extend(
            packages
                .named
                .into_iter()
                .filter(|(name, _)| !is_declared(name) && !workspace_names.contains(name.as_str()))
                .map(|(_, record)| record),
        );
        for (package_name, kind) in packages.used {
            if !is_declared(&package_name)
                || package_use_already_covered(&existing_packages, &package_name, kind)
            {
                continue;
            }
            module
                .resolved_imports
                .push(synthetic_package_import(package_name, kind));
        }
    }
    project.tsconfig_errors.append(&mut scanner.tsconfig_errors);
    project.tsconfig_errors.sort_unstable();
    project.tsconfig_errors.dedup();
    project
        .tsconfig_reads
        .append(&mut scanner.session.tsconfig_reads());
}

struct DeclaredDependencyScope {
    root: PathBuf,
    package_names: FxHashSet<String>,
}

fn collect_declared_dependency_scopes(
    config: &ResolvedConfig,
    workspaces: &[WorkspaceInfo],
) -> Vec<DeclaredDependencyScope> {
    let mut scopes = Vec::new();
    if let Some(scope) = declared_dependency_scope(&config.root) {
        scopes.push(scope);
    }
    for workspace in workspaces {
        if let Some(scope) = declared_dependency_scope(&workspace.root) {
            scopes.push(scope);
        }
    }
    scopes.sort_by(|left, right| {
        right
            .root
            .components()
            .count()
            .cmp(&left.root.components().count())
    });
    scopes
}

fn declared_dependency_scope(root: &Path) -> Option<DeclaredDependencyScope> {
    let package_json = PackageJson::load(&root.join("package.json")).ok()?;
    let mut package_names: FxHashSet<String> =
        package_json.all_dependency_names().into_iter().collect();
    if let Some(name) = package_json.name {
        package_names.insert(name);
    }

    Some(DeclaredDependencyScope {
        root: root.to_path_buf(),
        package_names,
    })
}

fn declared_packages_for_module<'a>(
    module_path: &Path,
    scopes: &'a [DeclaredDependencyScope],
) -> Option<&'a FxHashSet<String>> {
    scopes
        .iter()
        .find(|scope| module_path.starts_with(&scope.root))
        .map(|scope| &scope.package_names)
}

fn synthetic_package_import(package_name: String, kind: ExternalStylePackageUse) -> ResolvedImport {
    let target = match kind {
        ExternalStylePackageUse::BuildTime => {
            ResolveResult::BuildTimeNpmPackage(package_name.clone())
        }
        ExternalStylePackageUse::Runtime => ResolveResult::NpmPackage(package_name.clone()),
    };
    ResolvedImport {
        info: ImportInfo::new(package_name, ImportedName::SideEffect, String::new()),
        target,
    }
}

fn is_trackable_external_style_path(path: &Path) -> bool {
    extract_package_name_from_node_modules_path(path).is_some()
        && path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| matches!(ext, "css" | "scss" | "sass" | "less"))
}

fn is_storybook_preview_html(path: &Path) -> bool {
    matches!(
        path.file_name().and_then(|name| name.to_str()),
        Some("preview-head.html" | "preview-body.html")
    ) && path
        .parent()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        == Some(".storybook")
}

fn is_storybook_static_dir_external_style(
    module_path: &Path,
    external_path: &Path,
    static_dir_mappings: &[(PathBuf, String)],
) -> bool {
    if static_dir_mappings.is_empty() || !is_storybook_preview_html(module_path) {
        return false;
    }
    let external =
        dunce::canonicalize(external_path).unwrap_or_else(|_| external_path.to_path_buf());
    static_dir_mappings.iter().any(|(from_dir, _)| {
        let from_dir = dunce::canonicalize(from_dir).unwrap_or_else(|_| from_dir.clone());
        external.starts_with(from_dir)
    })
}

/// The project-level [`ResolveAllImportsInput`] fields shared by every
/// per-stylesheet resolution: workspaces, active plugins, aliases, include
/// paths, root, and conditions. `modules` / `files` default to empty and are
/// overridden per call via functional-update syntax. The same value also seeds
/// the reused [`ResolverSession`], so the session's project context always
/// matches the per-call inputs.
fn base_resolve_input<'a>(
    config: &'a ResolvedConfig,
    workspaces: &'a [WorkspaceInfo],
    plugin_result: &'a AggregatedPluginResult,
) -> ResolveAllImportsInput<'a> {
    ResolveAllImportsInput {
        modules: &[],
        files: &[],
        workspaces,
        active_plugins: &plugin_result.active_plugins,
        path_aliases: &plugin_result.path_aliases,
        scoped_path_aliases: &plugin_result.scoped_path_aliases,
        wildcard_aliases: &[],
        auto_imports: &[],
        jsx_import_sources: &[],
        scss_include_paths: &plugin_result.scss_include_paths,
        style_load_paths: &plugin_result.style_load_paths,
        static_dir_mappings: &plugin_result.static_dir_mappings,
        framework_static_dir_mappings: &plugin_result.static_dir_mappings,
        root: &config.root,
        extra_conditions: &config.resolve.conditions,
        discovered_symlinks: &fallow_types::discover::DiscoveredSymlinks::Unknown,
        record_cache_probes: false,
    }
}

struct ExternalStylePackageScanner<'a> {
    config: &'a ResolvedConfig,
    workspaces: &'a [WorkspaceInfo],
    plugin_result: &'a AggregatedPluginResult,
    /// Resolver state built once for the project, reused for every per-stylesheet
    /// resolution. The scanner resolves each node_modules stylesheet individually
    /// (recursing through `@import` / `@use` chains), so rebuilding the resolver,
    /// package manifests, and workspace canonicalization per file (the old
    /// `resolve_all_imports` path) was redundant work proportional to the number
    /// of external stylesheets.
    session: ResolverSession,
    memo: FxHashMap<PathBuf, FxHashMap<String, ExternalStylePackageUse>>,
    visiting: FxHashSet<PathBuf>,
    /// The tsconfig errors of every per-stylesheet resolution.
    tsconfig_errors: Vec<String>,
}

impl<'a> ExternalStylePackageScanner<'a> {
    fn new(
        config: &'a ResolvedConfig,
        workspaces: &'a [WorkspaceInfo],
        plugin_result: &'a AggregatedPluginResult,
    ) -> Self {
        let session = ResolverSession::new(&base_resolve_input(config, workspaces, plugin_result));
        Self {
            config,
            workspaces,
            plugin_result,
            session,
            memo: FxHashMap::default(),
            visiting: FxHashSet::default(),
            tsconfig_errors: Vec::new(),
        }
    }

    fn scan(&mut self, path: &Path) -> FxHashMap<String, ExternalStylePackageUse> {
        let canonical = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if let Some(cached) = self.memo.get(&canonical) {
            return cached.clone();
        }
        if !self.visiting.insert(canonical.clone()) {
            return FxHashMap::default();
        }

        let mut packages = FxHashMap::default();
        if let Some(owner) = extract_package_name_from_node_modules_path(&canonical) {
            record_style_package(&mut packages, owner, ExternalStylePackageUse::Runtime);
        }

        if is_trackable_external_style_path(&canonical)
            && let Ok(source) = fallow_io::read_guard::read_to_string_bounded(
                &canonical,
                fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
            )
        {
            self.scan_style_imports(&canonical, &source, &mut packages);
        }

        self.visiting.remove(&canonical);
        self.memo.insert(canonical.clone(), packages.clone());
        packages
    }

    /// Parse `source` for `canonical` and fold every resolvable import's owning
    /// package (recursing through trackable style children) into `packages`.
    fn scan_style_imports(
        &mut self,
        canonical: &Path,
        source: &str,
        packages: &mut FxHashMap<String, ExternalStylePackageUse>,
    ) {
        let file = DiscoveredFile {
            id: FileId(0),
            path: canonical.to_path_buf(),
            size_bytes: source.len() as u64,
        };
        let module = parse_from_content(FileId(0), canonical, source);
        let mut resolved = resolve_all_imports_with_session(
            &ResolveAllImportsInput {
                modules: &[module],
                files: &[file],
                ..base_resolve_input(self.config, self.workspaces, self.plugin_result)
            },
            &self.session,
        );
        self.tsconfig_errors.append(&mut resolved.tsconfig_errors);

        let Some(resolved_module) = resolved.modules.first() else {
            return;
        };
        let build_time_spans = build_time_span_starts(resolved_module);
        for import in resolved_module.all_resolved_imports() {
            let edge_kind = if build_time_spans.contains(&import.info.span.start) {
                ExternalStylePackageUse::BuildTime
            } else {
                ExternalStylePackageUse::Runtime
            };
            self.scan_import_target(canonical, import, edge_kind, packages);
        }
    }

    /// Resolve one import's target into owning package names, recursing through
    /// trackable external style children.
    fn scan_import_target(
        &mut self,
        canonical: &Path,
        import: &ResolvedImport,
        edge_kind: ExternalStylePackageUse,
        packages: &mut FxHashMap<String, ExternalStylePackageUse>,
    ) {
        match &import.target {
            ResolveResult::BuildTimeNpmPackage(name) => {
                record_style_package(packages, name.clone(), ExternalStylePackageUse::BuildTime);
            }
            ResolveResult::NpmPackage(name) | ResolveResult::CommonJsNpmPackage(name) => {
                record_style_package(packages, name.clone(), edge_kind);
            }
            ResolveResult::ExternalFile(child) => {
                self.absorb_style_child(child, edge_kind, packages);
            }
            ResolveResult::Unresolvable(_) => {
                let child = resolve_external_relative_style_import(canonical, &import.info.source)
                    .or_else(|| {
                        resolve_root_relative_style_import(&self.config.root, &import.info.source)
                    });
                if let Some(child) = child {
                    self.absorb_style_child(&child, edge_kind, packages);
                }
            }
            ResolveResult::InternalModule(_)
            | ResolveResult::CommonJsInternalModule(_)
            | ResolveResult::SyntheticAutoImport(_)
            | ResolveResult::InternalPackageModule { .. }
            | ResolveResult::CommonJsInternalPackageModule { .. } => {}
        }
    }

    /// Record `child`'s owning package and recurse into it when it is a
    /// trackable external style file.
    fn absorb_style_child(
        &mut self,
        child: &Path,
        edge_kind: ExternalStylePackageUse,
        packages: &mut FxHashMap<String, ExternalStylePackageUse>,
    ) {
        if let Some(owner) = extract_package_name_from_node_modules_path(child) {
            record_style_package(packages, owner, edge_kind);
        }
        if is_trackable_external_style_path(child) {
            for (pkg, child_kind) in self.scan(child) {
                record_style_package(packages, pkg, child_kind.through_edge(edge_kind));
            }
        }
    }
}

fn resolve_external_relative_style_import(from_file: &Path, specifier: &str) -> Option<PathBuf> {
    if !specifier.starts_with('.') {
        return None;
    }

    let candidate = from_file.parent()?.join(specifier);
    resolve_sass_style_candidate(&candidate)
}

fn resolve_root_relative_style_import(root: &Path, specifier: &str) -> Option<PathBuf> {
    let relative = specifier.strip_prefix('/')?;
    let candidate = root.join(relative);
    resolve_sass_style_candidate(&candidate)
}

fn resolve_sass_style_candidate(candidate: &Path) -> Option<PathBuf> {
    if candidate.extension().is_some() {
        return canonical_file(candidate).or_else(|| resolve_sass_partial_candidate(candidate));
    }

    for ext in ["css", "scss", "sass"] {
        let candidate = candidate.with_extension(ext);
        if let Some(path) = canonical_file(&candidate) {
            return Some(path);
        }
    }

    if let Some(path) = resolve_sass_partial_candidate(candidate) {
        return Some(path);
    }

    for ext in ["scss", "sass", "css"] {
        for index_name in ["_index", "index"] {
            let candidate = candidate.join(index_name).with_extension(ext);
            if let Some(path) = canonical_file(&candidate) {
                return Some(path);
            }
        }
    }

    canonical_file(candidate)
}

fn resolve_sass_partial_candidate(candidate: &Path) -> Option<PathBuf> {
    let file_name = candidate.file_name()?.to_str()?;
    if file_name.starts_with('_') {
        return None;
    }

    let partial = candidate.with_file_name(format!("_{file_name}"));
    if let Some(path) = canonical_file(&partial) {
        return Some(path);
    }

    if partial.extension().is_some() {
        return None;
    }

    for ext in ["scss", "sass", "css"] {
        let partial = partial.with_extension(ext);
        if let Some(path) = canonical_file(&partial) {
            return Some(path);
        }
    }

    None
}

fn canonical_file(candidate: &Path) -> Option<PathBuf> {
    if candidate.is_file() {
        return Some(dunce::canonicalize(candidate).unwrap_or_else(|_| candidate.to_path_buf()));
    }

    None
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use super::resolve_external_relative_style_import;

    #[test]
    fn external_relative_style_import_resolves_partial() {
        let dir = tempdir().expect("temp dir");
        let entry = dir.path().join("node_modules/@pkg/theme/_index.scss");
        let partial = dir.path().join("node_modules/@pkg/theme/core/_tokens.scss");
        fs::create_dir_all(partial.parent().expect("partial parent")).expect("create dirs");
        fs::write(&entry, "").expect("write entry");
        fs::write(&partial, "").expect("write partial");

        let resolved = resolve_external_relative_style_import(&entry, "./core/tokens")
            .expect("partial should resolve");

        assert_eq!(
            resolved,
            dunce::canonicalize(partial).expect("canonical partial")
        );
    }

    #[test]
    fn external_relative_style_import_resolves_index() {
        let dir = tempdir().expect("temp dir");
        let entry = dir.path().join("node_modules/@pkg/theme/_index.scss");
        let index = dir.path().join("node_modules/@pkg/theme/core/_index.scss");
        fs::create_dir_all(index.parent().expect("index parent")).expect("create dirs");
        fs::write(&entry, "").expect("write entry");
        fs::write(&index, "").expect("write index");

        let resolved =
            resolve_external_relative_style_import(&entry, "./core").expect("index should resolve");

        assert_eq!(
            resolved,
            dunce::canonicalize(index).expect("canonical index")
        );
    }

    #[test]
    fn external_relative_style_import_skips_non_relative_specifier() {
        let dir = tempdir().expect("temp dir");
        let entry = dir.path().join("node_modules/@pkg/theme/_index.scss");
        fs::create_dir_all(entry.parent().expect("entry parent")).expect("create dirs");
        fs::write(&entry, "").expect("write entry");

        assert!(resolve_external_relative_style_import(&entry, "@angular/material").is_none());
    }

    #[test]
    #[cfg_attr(miri, ignore = "the filesystem is blocked by Miri isolation")]
    fn synthetic_empty_span_style_import_is_not_treated_as_named_package() {
        use fallow_config::{FallowConfig, OutputFormat};
        use fallow_graph::resolve::{ResolveResult, ResolvedImport, ResolvedModule};
        use fallow_types::discover::FileId;
        use fallow_types::extract::{ImportInfo, ImportedName};

        use super::{ExternalStylePackageScanner, collect_external_style_packages};
        use crate::plugins::AggregatedPluginResult;

        let dir = tempdir().expect("temp dir");
        let css = dir.path().join("node_modules/tailwindcss/index.css");
        fs::create_dir_all(css.parent().expect("css parent")).expect("create dirs");
        fs::write(&css, "@layer theme, base;").expect("write css");

        let config = FallowConfig::default().resolve(
            dir.path().to_path_buf(),
            OutputFormat::Human,
            1,
            true,
            false,
            None,
        );
        let plugin_result = AggregatedPluginResult::default();
        let module = ResolvedModule {
            file_id: FileId(0),
            path: dir.path().join("app/assets/main.css"),
            resolved_imports: vec![ResolvedImport {
                info: ImportInfo::new(
                    "tailwindcss".to_string(),
                    ImportedName::SideEffect,
                    String::new(),
                ),
                target: ResolveResult::ExternalFile(css),
            }],
            ..Default::default()
        };

        let mut scanner = ExternalStylePackageScanner::new(&config, &[], &plugin_result);
        let mut build_time_spans = None;
        let packages =
            collect_external_style_packages(&module, &mut scanner, &[], &mut build_time_spans);
        assert!(packages.named.is_empty());
    }
}
