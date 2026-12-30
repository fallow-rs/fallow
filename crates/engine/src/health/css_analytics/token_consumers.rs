use super::*;
use fallow_types::sort_rows;

/// Input for the location-aware reverse index of Tailwind v4 `@theme` token
/// consumers. The index is descriptive only and sets no summary count.
#[cfg(test)]
pub(super) struct TokenConsumersInput<'a> {
    pub(super) tokens: &'a CssTokenSets,
    pub(super) files: &'a [fallow_types::discover::DiscoveredFile],
    pub(super) config: &'a ResolvedConfig,
    pub(super) ignore_set: &'a globset::GlobSet,
    pub(super) changed_files: Option<&'a rustc_hash::FxHashSet<std::path::PathBuf>>,
    pub(super) ws_roots: Option<&'a crate::workspace_scope::WorkspaceScope>,
}

#[cfg(test)]
pub(super) fn build_token_consumers(
    input: &TokenConsumersInput<'_>,
) -> Vec<fallow_output::TokenConsumers> {
    if !should_build_token_consumers(input) {
        return Vec::new();
    }
    let published = published_css_paths(input.config);
    let plan = ThemeUsageScanPlan::new(input.tokens, input.config, &published, None);
    if !plan.needs_consumer_scan() {
        return Vec::new();
    }
    let utility_located: Vec<(String, std::sync::Arc<str>, u32)> = input
        .files
        .par_iter()
        .fold(Vec::new, |mut located, file| {
            let path = &file.path;
            let extension = path.extension().and_then(|ext| ext.to_str());
            if !ThemeUsageScanPlan::is_target_extension(extension) {
                return located;
            }
            let relative = path.strip_prefix(&input.config.root).unwrap_or(path);
            if input.ignore_set.is_match(relative) {
                return located;
            }
            let rel = relative.to_string_lossy().replace('\\', "/");
            if let Ok(source) = std::fs::read_to_string(path) {
                plan.scan_source(&source, &rel, &mut located);
            }
            located
        })
        .reduce(Vec::new, |mut a, b| {
            a.extend(b);
            a
        });
    let mut summary = fallow_output::CssAnalyticsSummary::default();
    plan.finish(input.tokens, &utility_located, &mut summary).1
}

pub(super) fn build_token_consumers_from_located(
    tokens: &CssTokenSets,
    candidates: Vec<ThemeTokenCandidate>,
    utility_located: &[(String, std::sync::Arc<str>, u32)],
) -> Vec<fallow_output::TokenConsumers> {
    if candidates.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<fallow_output::TokenConsumers> = candidates
        .into_iter()
        .map(|candidate| build_token_consumer(tokens, candidate, utility_located))
        .collect();

    sort_rows(&mut out, |a, b| a.token.cmp(&b.token));
    out
}

#[cfg(test)]
fn should_build_token_consumers(input: &TokenConsumersInput<'_>) -> bool {
    if input.changed_files.is_some() || input.ws_roots.is_some() {
        return false;
    }
    if input.tokens.theme_token_definers.is_empty() || !project_uses_tailwind(&input.config.root) {
        return false;
    }
    !input.tokens.has_opaque_theme_reader
}

fn build_token_consumer(
    tokens: &CssTokenSets,
    candidate: ThemeTokenCandidate,
    utility_located: &[(String, std::sync::Arc<str>, u32)],
) -> fallow_output::TokenConsumers {
    use fallow_output::TOKEN_CONSUMER_SAMPLE_CAP;

    let mut consumers = token_consumer_locations(tokens, &candidate, utility_located);
    let consumer_count = saturate_len(consumers.len());
    consumers.truncate(TOKEN_CONSUMER_SAMPLE_CAP);

    fallow_output::TokenConsumers {
        token: candidate.token,
        namespace: candidate.namespace,
        definition_path: candidate.path,
        definition_line: candidate.line,
        consumer_count,
        consumers,
    }
}

fn token_consumer_locations(
    tokens: &CssTokenSets,
    candidate: &ThemeTokenCandidate,
    utility_located: &[(String, std::sync::Arc<str>, u32)],
) -> Vec<fallow_output::TokenConsumerLocation> {
    let dash_name = format!("-{}", candidate.name);
    let raw = candidate.token.trim_start_matches('-');
    let mut consumers = Vec::new();

    append_exact_token_consumers(
        &mut consumers,
        &tokens.theme_var_reads_located,
        raw,
        fallow_output::ConsumerKind::ThemeVar,
    );
    append_exact_token_consumers(
        &mut consumers,
        &tokens.css_var_reads_located,
        raw,
        fallow_output::ConsumerKind::CssVar,
    );
    append_suffix_token_consumers(
        &mut consumers,
        &tokens.apply_uses_located,
        &dash_name,
        fallow_output::ConsumerKind::Apply,
    );
    append_suffix_token_consumers(
        &mut consumers,
        utility_located,
        &dash_name,
        fallow_output::ConsumerKind::Utility,
    );
    sort_token_consumer_locations(&mut consumers);
    consumers
}

impl CssTokenSets {
    pub(super) fn record_container_style_reads(
        &mut self,
        analytics: &fallow_types::extract::CssAnalytics,
        rel: &str,
    ) {
        for (name, line) in &analytics.container_style_property_reads {
            self.css_var_reads_located.push((
                name.trim_start_matches('-').to_owned(),
                rel.to_owned(),
                *line,
            ));
        }
    }
}

fn append_exact_token_consumers(
    consumers: &mut Vec<fallow_output::TokenConsumerLocation>,
    located: &[(String, String, u32)],
    expected: &str,
    kind: fallow_output::ConsumerKind,
) {
    for (name, path, line) in located {
        if name == expected {
            consumers.push(fallow_output::TokenConsumerLocation {
                path: path.clone(),
                line: *line,
                kind,
            });
        }
    }
}

fn append_suffix_token_consumers<P: AsRef<str>>(
    consumers: &mut Vec<fallow_output::TokenConsumerLocation>,
    located: &[(String, P, u32)],
    suffix: &str,
    kind: fallow_output::ConsumerKind,
) {
    for (token, path, line) in located {
        if token.len() > suffix.len() && token.ends_with(suffix) {
            consumers.push(fallow_output::TokenConsumerLocation {
                path: path.as_ref().to_owned(),
                line: *line,
                kind,
            });
        }
    }
}

fn sort_token_consumer_locations(consumers: &mut [fallow_output::TokenConsumerLocation]) {
    sort_rows(consumers, |a, b| {
        a.path
            .cmp(&b.path)
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| consumer_kind_rank(a.kind).cmp(&consumer_kind_rank(b.kind)))
    });
}

/// A CSS-in-JS token-definition site discovered during the definer pass: the
/// root-relative definition file, the access binding consumers read through, and
/// its flattened leaf tokens.
pub(super) struct CssInJsDefiner {
    pub(super) rel_path: String,
    pub(super) binding: String,
    pub(super) origin: fallow_extract::CssInJsTokenOrigin,
    pub(super) leaves: Vec<fallow_extract::CssInJsToken>,
}

/// The definer-pass result: every `(file, binding)` token-definition site plus the
/// lookups the consumer pass keys on (normalized definer path + binding -> entry
/// index, and the set of normalized definer paths for relative-import resolution).
pub(super) struct CssInJsDefiners {
    pub(super) entries: Vec<CssInJsDefiner>,
    theme_candidates: rustc_hash::FxHashSet<fallow_types::discover::FileId>,
    #[cfg(test)]
    consumer_reads: std::sync::Mutex<Vec<fallow_types::discover::FileId>>,
    pub(super) index: rustc_hash::FxHashMap<(std::path::PathBuf, String), usize>,
    pub(super) by_path: rustc_hash::FxHashMap<std::path::PathBuf, Vec<(usize, String)>>,
    pub(super) paths: rustc_hash::FxHashSet<std::path::PathBuf>,
}

type CssInJsConsumerKey = (usize, String);
type CssInJsConsumerHit = (String, u32, fallow_output::ConsumerKind);
type CssInJsConsumerHits =
    rustc_hash::FxHashMap<CssInJsConsumerKey, rustc_hash::FxHashSet<CssInJsConsumerHit>>;
type CssInJsImportKey = (fallow_types::discover::FileId, String, String, String);
type ResolvedCssInJsImportTargets =
    rustc_hash::FxHashMap<CssInJsImportKey, fallow_types::discover::FileId>;

/// Whether a specifier names a CSS-in-JS token-DEFINITION library. `@vanilla-extract/recipes`
/// is excluded: it exports no token-definition function (`createTheme` family lives
/// in `@vanilla-extract/css`), so it is not a definer-pass pre-filter source.
pub(super) fn is_css_in_js_token_lib(specifier: &str) -> bool {
    matches!(
        specifier,
        "@stylexjs/stylex" | "stylex" | "@vanilla-extract/css" | "@pandacss/dev"
    )
}

/// A cheap source pre-filter: only re-parse a token-lib-importing file as a
/// potential definer if its source mentions a token-definition function, so a
/// StyleX file that only calls `stylex.create` (no `defineVars`) is not parsed.
fn source_mentions_token_definer(source: &str) -> bool {
    source.contains("defineVars")
        || source.contains("createThemeContract")
        || source.contains("createGlobalTheme")
        || source.contains("createTheme")
        || source.contains("defineTokens")
        || source.contains("defineConfig")
}

/// `ThemeConsumerCollector` requires `theme` or `props.theme`. Without a literal
/// `theme`, the identifier must use a Unicode escape or the computed key on
/// `props` must contain a string escape.
fn may_have_escaped_theme_read(source: &str) -> bool {
    memchr::memchr(b'\\', source.as_bytes()).is_some()
        && (source.contains("\\u") || source.contains("props"))
}

pub(super) fn is_theme_provider_source(specifier: &str) -> bool {
    matches!(specifier, "styled-components" | "@emotion/react")
}

fn project_imports_theme_provider(modules: &[fallow_types::extract::ModuleInfo]) -> bool {
    use fallow_types::extract::ImportedName;

    modules.iter().any(|module| {
        module.imports.iter().any(|import| {
            !import.is_type_only
                && is_theme_provider_source(&import.source)
                && matches!(import.imported_name(), ImportedName::Named(name) if name == "ThemeProvider")
        })
    })
}

/// Whether an import specifier is a relative path. The shared graph resolver
/// handles tsconfig aliases and workspace packages first; this light resolver is
/// the zero-FP local fallback for cases where a graph edge was not available.
fn is_relative_specifier(specifier: &str) -> bool {
    specifier.starts_with('.')
}

fn is_panda_generated_specifier(specifier: &str) -> bool {
    specifier
        .split(['/', '\\'])
        .any(|segment| segment == "styled-system")
}

fn is_panda_style_function(name: &str) -> bool {
    matches!(name, "css" | "cva" | "sva" | "recipe" | "styled")
}

/// Lexically normalize a path (resolve `.` / `..` without touching the
/// filesystem), so a consumer-relative join compares equal to a definer's
/// discovered absolute path regardless of `./` / `../` segments.
fn lexical_normalize(path: &std::path::Path) -> std::path::PathBuf {
    let mut out = std::path::PathBuf::new();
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

/// Resolve a relative import specifier from a consuming file to a known definer
/// path (extension + `/index` candidates, lexically normalized). Returns the
/// matched, normalized definer path or `None`. Zero-FP for relative imports: a
/// specifier that resolves to a non-definer path yields `None`, so an unrelated
/// `import { vars } from './other'` is never matched against a design-token `vars`.
fn resolve_relative_specifier(
    consumer_abs: &std::path::Path,
    specifier: &str,
    definer_paths: &rustc_hash::FxHashSet<std::path::PathBuf>,
) -> Option<std::path::PathBuf> {
    const EXTS: &[&str] = &["ts", "tsx", "js", "jsx", "mjs", "cjs", "mts", "cts"];
    let base = lexical_normalize(&consumer_abs.parent()?.join(specifier));
    // 1. Exact (specifier already carried a resolvable filename).
    if definer_paths.contains(&base) {
        return Some(base);
    }
    // 2. `<base>.<ext>` (`./tokens` -> `./tokens.ts`; `./theme.css` -> `./theme.css.ts`).
    for ext in EXTS {
        let mut candidate = base.clone().into_os_string();
        candidate.push(".");
        candidate.push(ext);
        let candidate = std::path::PathBuf::from(candidate);
        if definer_paths.contains(&candidate) {
            return Some(candidate);
        }
    }
    // 3. `<base>/index.<ext>`.
    for ext in EXTS {
        let candidate = base.join(format!("index.{ext}"));
        if definer_paths.contains(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn css_in_js_import_key(
    file_id: fallow_types::discover::FileId,
    import: &fallow_types::extract::ImportInfo,
) -> Option<CssInJsImportKey> {
    let fallow_types::extract::ImportedName::Named(imported_name) = import.imported_name() else {
        return None;
    };
    Some((
        file_id,
        import.source.clone(),
        imported_name.to_owned(),
        import.local_name().to_owned(),
    ))
}

/// Match `fallow_graph::resolve::path_info::is_bare_specifier` so every bare
/// specifier eligible for `apply_specifier_upgrades` (including `#imports`) is
/// kept with all of its cross-module upgrade donors.
fn is_graph_bare_specifier(specifier: &str) -> bool {
    !specifier.starts_with('.')
        && !specifier.starts_with('/')
        && !specifier.contains("://")
        && !specifier.starts_with("data:")
}

fn is_matching_definer_import(
    import: &fallow_types::extract::ImportInfo,
    definer_bindings: &rustc_hash::FxHashSet<&str>,
) -> bool {
    !import.is_type_only
        && matches!(
            import.imported_name(),
            fallow_types::extract::ImportedName::Named(name)
                if definer_bindings.contains(name)
        )
}

fn collect_candidate_bare_specifiers<'a>(
    modules: &'a [fallow_types::extract::ModuleInfo],
    definer_bindings: &rustc_hash::FxHashSet<&str>,
) -> Option<rustc_hash::FxHashSet<&'a str>> {
    let mut has_candidate_import = false;
    let mut wanted_bare: rustc_hash::FxHashSet<&str> = rustc_hash::FxHashSet::default();
    for module in modules {
        for import in &module.imports {
            if is_matching_definer_import(import, definer_bindings) {
                has_candidate_import = true;
                if is_graph_bare_specifier(&import.source) {
                    wanted_bare.insert(import.source.as_str());
                }
            }
        }
    }
    has_candidate_import.then_some(wanted_bare)
}

fn filter_module_for_css_in_js_resolution(
    module: &fallow_types::extract::ModuleInfo,
    definer_bindings: &rustc_hash::FxHashSet<&str>,
    wanted_bare: &rustc_hash::FxHashSet<&str>,
) -> Option<fallow_types::extract::ModuleInfo> {
    use fallow_types::extract::{ModuleInfo, SemanticFact};

    let imports: Vec<_> = module
        .imports
        .iter()
        .filter(|import| {
            is_matching_definer_import(import, definer_bindings)
                || wanted_bare.contains(import.source.as_str())
        })
        .cloned()
        .collect();
    if wanted_bare.is_empty() {
        return (!imports.is_empty()).then(|| ModuleInfo {
            imports,
            ..ModuleInfo::empty(module.file_id)
        });
    }
    let re_exports: Vec<_> = module
        .re_exports
        .iter()
        .filter(|re| wanted_bare.contains(re.source.as_str()))
        .cloned()
        .collect();
    let dynamic_imports: Vec<_> = module
        .dynamic_imports
        .iter()
        .filter(|di| wanted_bare.contains(di.source.as_str()))
        .cloned()
        .collect();
    let require_calls: Vec<_> = module
        .require_calls
        .iter()
        .filter(|req| wanted_bare.contains(req.source.as_str()))
        .cloned()
        .collect();
    let mock_facts: Vec<_> = module
        .semantic_facts
        .iter()
        .filter(|fact| {
            matches!(
                fact,
                SemanticFact::VitestModuleMockOperation(op)
                    if wanted_bare.contains(op.source.as_str())
            )
        })
        .cloned()
        .collect();
    if imports.is_empty()
        && re_exports.is_empty()
        && dynamic_imports.is_empty()
        && require_calls.is_empty()
        && mock_facts.is_empty()
    {
        return None;
    }
    Some(ModuleInfo {
        imports,
        re_exports,
        dynamic_imports,
        require_calls,
        semantic_facts: mock_facts.into(),
        ..ModuleInfo::empty(module.file_id)
    })
}

fn filter_modules_for_css_in_js_resolution(
    modules: &[fallow_types::extract::ModuleInfo],
    definer_bindings: &rustc_hash::FxHashSet<&str>,
) -> Vec<fallow_types::extract::ModuleInfo> {
    let Some(wanted_bare) = collect_candidate_bare_specifiers(modules, definer_bindings) else {
        return Vec::new();
    };
    modules
        .iter()
        .filter_map(|module| {
            filter_module_for_css_in_js_resolution(module, definer_bindings, &wanted_bare)
        })
        .collect()
}

fn resolve_css_in_js_import_targets(
    files: &[fallow_types::discover::DiscoveredFile],
    modules: &[fallow_types::extract::ModuleInfo],
    config: &ResolvedConfig,
    workspaces: Option<&[fallow_config::WorkspaceInfo]>,
    definers: &CssInJsDefiners,
) -> ResolvedCssInJsImportTargets {
    let definer_bindings: rustc_hash::FxHashSet<&str> = definers
        .entries
        .iter()
        .map(|entry| entry.binding.as_str())
        .collect();
    if definer_bindings.is_empty() {
        return ResolvedCssInJsImportTargets::default();
    }

    let candidate_modules = filter_modules_for_css_in_js_resolution(modules, &definer_bindings);
    if candidate_modules.is_empty() {
        return ResolvedCssInJsImportTargets::default();
    }

    let owned_workspaces;
    let workspaces = match workspaces.filter(|_| config.ignore_patterns.user_pattern_count() == 0) {
        Some(ws) => ws,
        None => {
            owned_workspaces = fallow_config::discover_workspaces_for_patterns_and_ignores(
                &config.root,
                &config.workspace_patterns,
                &config.ignore_workspaces,
            );
            &owned_workspaces
        }
    };
    let active_plugins: Vec<String> = Vec::new();
    let path_aliases: Vec<(String, String)> = Vec::new();
    let auto_imports: Vec<fallow_config::AutoImportRule> = Vec::new();
    let scss_include_paths: Vec<std::path::PathBuf> = Vec::new();
    let static_dir_mappings: Vec<(std::path::PathBuf, String)> = Vec::new();
    let input = fallow_graph::resolve::ResolveAllImportsInput {
        modules: &candidate_modules,
        files,
        workspaces,
        active_plugins: &active_plugins,
        path_aliases: &path_aliases,
        scoped_path_aliases: &[],
        wildcard_aliases: &[],
        auto_imports: &auto_imports,
        jsx_import_sources: &[],
        scss_include_paths: &scss_include_paths,
        style_load_paths: &[],
        static_dir_mappings: &static_dir_mappings,
        framework_static_dir_mappings: &static_dir_mappings,
        root: &config.root,
        extra_conditions: &config.resolve.conditions,
        discovered_symlinks: &fallow_types::discover::DiscoveredSymlinks::Unknown,
        record_cache_probes: false,
    };

    let project = fallow_graph::resolve::resolve_all_imports(&input);
    project.log_tsconfig_errors();
    let mut targets = ResolvedCssInJsImportTargets::default();
    for resolved in project.modules {
        for import in resolved.resolved_imports {
            let Some(file_id) = import.target.internal_file_id() else {
                continue;
            };
            let Some(key) = css_in_js_import_key(resolved.file_id, &import.info) else {
                continue;
            };
            targets.insert(key, file_id);
        }
    }
    targets
}

fn resolve_css_in_js_definer_import(
    consumer_file_id: fallow_types::discover::FileId,
    consumer_abs: &std::path::Path,
    import: &fallow_types::extract::ImportInfo,
    definers: &CssInJsDefiners,
    path_by_id: &rustc_hash::FxHashMap<fallow_types::discover::FileId, &std::path::Path>,
    resolved_targets: &ResolvedCssInJsImportTargets,
) -> Option<usize> {
    let fallow_types::extract::ImportedName::Named(imported_name) = import.imported_name() else {
        return None;
    };
    if let Some(key) = css_in_js_import_key(consumer_file_id, import)
        && let Some(target_id) = resolved_targets.get(&key)
        && let Some(target_abs) = path_by_id.get(target_id)
    {
        let resolved = lexical_normalize(target_abs);
        if let Some(&idx) = definers.index.get(&(resolved, imported_name.to_owned())) {
            return Some(idx);
        }
    }
    if !is_relative_specifier(&import.source) {
        return None;
    }
    let resolved = resolve_relative_specifier(consumer_abs, &import.source, &definers.paths)?;
    definers
        .index
        .get(&(resolved, imported_name.to_owned()))
        .copied()
}

fn token_source<'a>(
    path: &std::path::Path,
    overrides: Option<&'a rustc_hash::FxHashMap<std::path::PathBuf, String>>,
) -> Option<std::borrow::Cow<'a, str>> {
    if let Some(text) = overrides.and_then(|map| map.get(path)) {
        return Some(std::borrow::Cow::Borrowed(text));
    }
    std::fs::read_to_string(path)
        .ok()
        .map(std::borrow::Cow::Owned)
}

/// Record possible theme readers while the definition scan has their source.
/// A theme object can reside in any module when the project imports a provider.
pub(super) fn collect_css_in_js_definers(
    modules: &[fallow_types::extract::ModuleInfo],
    path_by_id: &rustc_hash::FxHashMap<fallow_types::discover::FileId, &std::path::Path>,
    config: &ResolvedConfig,
    source_overrides: Option<&rustc_hash::FxHashMap<std::path::PathBuf, String>>,
) -> CssInJsDefiners {
    let mut definers: Vec<CssInJsDefiner> = Vec::new();
    let mut definer_index: rustc_hash::FxHashMap<(std::path::PathBuf, String), usize> =
        rustc_hash::FxHashMap::default();
    let mut definers_by_path: rustc_hash::FxHashMap<std::path::PathBuf, Vec<(usize, String)>> =
        rustc_hash::FxHashMap::default();
    let mut definer_paths: rustc_hash::FxHashSet<std::path::PathBuf> =
        rustc_hash::FxHashSet::default();
    let has_theme_provider = project_imports_theme_provider(modules);

    let per_module: Vec<_> = modules
        .par_iter()
        .filter_map(|module| {
            let imports_token_lib = module
                .imports
                .iter()
                .any(|i| !i.is_type_only && is_css_in_js_token_lib(&i.source));
            if !imports_token_lib && !has_theme_provider {
                return None;
            }
            let abs = path_by_id.get(&module.file_id).copied()?;
            let source = token_source(abs, source_overrides)?;
            let source = source.as_ref();
            let library = imports_token_lib && source_mentions_token_definer(source);
            let literal_theme =
                has_theme_provider && memchr::memmem::find(source.as_bytes(), b"theme").is_some();
            let theme = literal_theme || (has_theme_provider && source.contains("Theme"));
            let defs = match (library, theme) {
                (true, true) => fallow_extract::css_in_js_all_token_defs(source, abs),
                (true, false) => fallow_extract::css_in_js_token_defs(source, abs),
                (false, true) => fallow_extract::css_in_js_theme_token_defs(source, abs),
                (false, false) => Vec::new(),
            };
            let candidate =
                literal_theme || (has_theme_provider && may_have_escaped_theme_read(source));
            (candidate || !defs.is_empty()).then_some((module.file_id, candidate, abs, defs))
        })
        .collect();

    let mut theme_candidates = rustc_hash::FxHashSet::default();
    for (id, candidate, abs, defs) in per_module {
        if candidate {
            theme_candidates.insert(id);
        }
        if defs.is_empty() {
            continue;
        }
        let Some(rel) = relative_to_root(abs, &config.root) else {
            continue;
        };
        let norm = lexical_normalize(abs);
        for def in defs {
            let idx = definers.len();
            definer_index.insert((norm.clone(), def.binding.clone()), idx);
            definers_by_path
                .entry(norm.clone())
                .or_default()
                .push((idx, def.binding.clone()));
            definer_paths.insert(norm.clone());
            definers.push(CssInJsDefiner {
                rel_path: rel.clone(),
                binding: def.binding,
                origin: def.origin,
                leaves: def.tokens,
            });
        }
    }
    CssInJsDefiners {
        entries: definers,
        theme_candidates,
        #[cfg(test)]
        consumer_reads: std::sync::Mutex::default(),
        index: definer_index,
        by_path: definers_by_path,
        paths: definer_paths,
    }
}

/// Scan local bindings, imports and possible theme reads. Credit each
/// consumer location once per definition and leaf path.
fn collect_css_in_js_consumers(
    modules: &[fallow_types::extract::ModuleInfo],
    path_by_id: &rustc_hash::FxHashMap<fallow_types::discover::FileId, &std::path::Path>,
    config: &ResolvedConfig,
    definers: &CssInJsDefiners,
    resolved_targets: &ResolvedCssInJsImportTargets,
    source_overrides: Option<&rustc_hash::FxHashMap<std::path::PathBuf, String>>,
) -> CssInJsConsumerHits {
    let mut hits: CssInJsConsumerHits = rustc_hash::FxHashMap::default();

    let leaf_sets: Vec<rustc_hash::FxHashSet<String>> = definers
        .entries
        .iter()
        .map(|definer| definer.leaves.iter().map(|t| t.path.clone()).collect())
        .collect();
    let indices_for = |origin| {
        definers
            .entries
            .iter()
            .enumerate()
            .filter_map(move |(idx, definer)| (definer.origin == origin).then_some(idx))
    };
    let theme_definer_indices: Vec<_> =
        indices_for(fallow_extract::CssInJsTokenOrigin::Theme).collect();
    let panda_definer_indices: Vec<_> =
        indices_for(fallow_extract::CssInJsTokenOrigin::Panda).collect();
    let stylex_definer_indices = indices_for(fallow_extract::CssInJsTokenOrigin::StyleX).collect();
    let query_definers = DefinerQuerySets {
        leaf_sets: &leaf_sets,
        stylex: &stylex_definer_indices,
        panda: &panda_definer_indices,
    };

    let per_module_hits: Vec<_> = modules
        .par_iter()
        .filter_map(|module| {
            let consumer_abs = path_by_id.get(&module.file_id).copied()?;
            let matches = css_in_js_definer_matches(
                module,
                consumer_abs,
                definers,
                path_by_id,
                resolved_targets,
            );
            let themes = if definers.theme_candidates.contains(&module.file_id) {
                theme_definer_indices.as_slice()
            } else {
                &[]
            };
            if themes.is_empty() && matches.is_empty() && !has_panda_generated_alias(module) {
                return None;
            }
            #[cfg(test)]
            definers
                .consumer_reads
                .lock()
                .expect("consumer reads")
                .push(module.file_id);
            let source = token_source(consumer_abs, source_overrides)?;
            let consumer_rel = relative_to_root(consumer_abs, &config.root)?;
            let token_aliases = module_panda_token_aliases(module);
            let style_aliases = module_panda_style_aliases(module);
            let (queries, attribution) = build_module_consumer_queries(
                &matches,
                &query_definers,
                themes,
                &token_aliases,
                &style_aliases,
            );
            let module_hits: Vec<_> =
                fallow_extract::css_in_js_consumer_scan(&source, consumer_abs, &queries)
                    .into_iter()
                    .map(|(query_pos, hit)| {
                        let (definer_idx, kind) = attribution[query_pos];
                        (
                            definer_idx,
                            hit.token_path,
                            consumer_rel.clone(),
                            hit.line,
                            kind,
                        )
                    })
                    .collect();
            (!module_hits.is_empty()).then_some(module_hits)
        })
        .collect();

    for module_hits in per_module_hits {
        for (definer_idx, token_path, consumer_rel, line, kind) in module_hits {
            hits.entry((definer_idx, token_path))
                .or_default()
                .insert((consumer_rel, line, kind));
        }
    }
    hits
}

fn css_in_js_definer_matches<'a>(
    module: &'a fallow_types::extract::ModuleInfo,
    consumer_abs: &std::path::Path,
    definers: &'a CssInJsDefiners,
    path_by_id: &rustc_hash::FxHashMap<fallow_types::discover::FileId, &std::path::Path>,
    resolved_targets: &ResolvedCssInJsImportTargets,
) -> Vec<(usize, &'a str)> {
    use fallow_types::extract::ImportedName;

    let mut matches: Vec<(usize, &str)> = Vec::new();
    let consumer_norm = lexical_normalize(consumer_abs);
    if let Some(entries) = definers.by_path.get(&consumer_norm) {
        matches.extend(
            entries
                .iter()
                .map(|(idx, binding)| (*idx, binding.as_str())),
        );
    }
    for import in &module.imports {
        if import.is_type_only || !matches!(import.imported_name(), ImportedName::Named(_)) {
            continue;
        }
        if let Some(idx) = resolve_css_in_js_definer_import(
            module.file_id,
            consumer_abs,
            import,
            definers,
            path_by_id,
            resolved_targets,
        ) {
            matches.push((idx, import.local_name()));
        }
    }
    matches
}

fn has_panda_generated_alias(module: &fallow_types::extract::ModuleInfo) -> bool {
    use fallow_types::extract::ImportedName;

    module.imports.iter().any(|import| {
        !import.is_type_only
            && is_panda_generated_specifier(&import.source)
            && matches!(
                import.imported_name(),
                ImportedName::Named(name) if name == "token" || is_panda_style_function(name)
            )
    })
}

/// The local aliases a module imports PandaCSS's generated `token` helper under
/// (from a `styled-system` specifier). Borrows the module's import strings.
fn module_panda_token_aliases(module: &fallow_types::extract::ModuleInfo) -> Vec<&str> {
    use fallow_types::extract::ImportedName;

    module
        .imports
        .iter()
        .filter(|import| {
            !import.is_type_only
                && is_panda_generated_specifier(&import.source)
                && matches!(import.imported_name(), ImportedName::Named(name) if name == "token")
        })
        .map(|import| import.local_name())
        .collect()
}

/// The local aliases a module imports PandaCSS style functions (`css`, `cva`, ...)
/// under from a `styled-system` specifier.
fn module_panda_style_aliases(
    module: &fallow_types::extract::ModuleInfo,
) -> rustc_hash::FxHashSet<String> {
    use fallow_types::extract::ImportedName;

    module
        .imports
        .iter()
        .filter(|import| {
            !import.is_type_only
                && is_panda_generated_specifier(&import.source)
                && matches!(import.imported_name(), ImportedName::Named(name) if is_panda_style_function(name))
        })
        .map(|import| import.local_name().to_owned())
        .collect()
}

type ConsumerQueryPlan<'a> = (
    Vec<fallow_extract::ConsumerQuery<'a>>,
    Vec<(usize, fallow_output::ConsumerKind)>,
);

struct DefinerQuerySets<'a> {
    leaf_sets: &'a [rustc_hash::FxHashSet<String>],
    stylex: &'a rustc_hash::FxHashSet<usize>,
    panda: &'a [usize],
}

/// Build the per-module `ConsumerQuery` list plus a parallel attribution vector
/// mapping each query position to its `(definer index, ConsumerKind)`. The single
/// scan of the consumer source returns `(query_index, hit)` pairs the caller folds
/// back through this attribution, preserving the old per-definer kinds exactly.
fn build_module_consumer_queries<'a>(
    matches: &[(usize, &'a str)],
    definers: &'a DefinerQuerySets<'a>,
    themes: &[usize],
    token_aliases: &[&'a str],
    style_aliases: &'a rustc_hash::FxHashSet<String>,
) -> ConsumerQueryPlan<'a> {
    use fallow_extract::ConsumerQuery;
    use fallow_output::ConsumerKind;

    let mut queries: Vec<ConsumerQuery<'a>> = Vec::new();
    let mut attribution: Vec<(usize, ConsumerKind)> = Vec::new();

    // Named-import member reads (`vars.color.primary`): one query per matched
    // (definer, alias) pair.
    for &(idx, alias) in matches {
        queries.push(ConsumerQuery::MemberBinding {
            alias,
            leaf_paths: &definers.leaf_sets[idx],
        });
        attribution.push((idx, ConsumerKind::JsMember));
        if definers.stylex.contains(&idx) {
            queries.push(ConsumerQuery::StyleXThemeGroup {
                contract_alias: alias,
                leaf_paths: &definers.leaf_sets[idx],
            });
            attribution.push((idx, ConsumerKind::JsCall));
        }
    }

    // PandaCSS generated-token consumers: `token('a.b')` calls and style-object
    // values, scanned against every Panda definer (matching the old pass, which
    // ran once per Panda definer when the module had any Panda alias).
    if !token_aliases.is_empty() || !style_aliases.is_empty() {
        for &idx in definers.panda {
            for &alias in token_aliases {
                queries.push(ConsumerQuery::PandaTokenCall {
                    alias,
                    leaf_paths: &definers.leaf_sets[idx],
                });
                attribution.push((idx, ConsumerKind::JsCall));
            }
            if !style_aliases.is_empty() {
                queries.push(ConsumerQuery::PandaStyleValues {
                    aliases: style_aliases,
                    leaf_paths: &definers.leaf_sets[idx],
                });
                attribution.push((idx, ConsumerKind::JsCall));
            }
        }
    }

    for &idx in themes {
        queries.push(ConsumerQuery::ThemeReads {
            leaf_paths: &definers.leaf_sets[idx],
        });
        attribution.push((idx, ConsumerKind::JsMember));
    }

    (queries, attribution)
}

#[derive(Clone, Copy)]
pub(super) struct CssInJsTokenConsumersInput<'a> {
    pub(super) files: &'a [fallow_types::discover::DiscoveredFile],
    pub(super) modules: &'a [fallow_types::extract::ModuleInfo],
    pub(super) config: &'a ResolvedConfig,
    pub(super) workspaces: Option<&'a [fallow_config::WorkspaceInfo]>,
    pub(super) definers: Option<&'a CssInJsDefiners>,
    pub(super) output_changed_files: Option<&'a rustc_hash::FxHashSet<std::path::PathBuf>>,
    pub(super) source_overrides: Option<&'a rustc_hash::FxHashMap<std::path::PathBuf, String>>,
}

/// Build the CSS-in-JS design-token blast-radius: StyleX `defineVars`,
/// vanilla-extract `createTheme`-family, PandaCSS `defineTokens`, and
/// styled-components / Emotion theme objects. Uses resolved import edges for
/// relative imports, tsconfig aliases, and workspace packages, then falls back to
/// the light relative resolver for zero-FP local cases.
pub(super) fn build_css_in_js_token_consumers(
    input: CssInJsTokenConsumersInput<'_>,
) -> Vec<fallow_output::TokenConsumers> {
    use fallow_output::{TOKEN_CONSUMER_SAMPLE_CAP, TokenConsumerLocation, TokenConsumers};

    let CssInJsTokenConsumersInput {
        files,
        modules,
        config,
        workspaces,
        definers,
        output_changed_files,
        source_overrides,
    } = input;

    let Some(definers) = definers else {
        return Vec::new();
    };
    if definers.entries.is_empty() {
        return Vec::new();
    }
    if let Some(changed) = output_changed_files
        && !definers
            .entries
            .iter()
            .any(|entry| css_output_path_in_changed_scope(&entry.rel_path, config, changed))
    {
        return Vec::new();
    }
    let path_by_id: rustc_hash::FxHashMap<fallow_types::discover::FileId, &std::path::Path> =
        files.iter().map(|f| (f.id, f.path.as_path())).collect();
    let resolved_targets =
        resolve_css_in_js_import_targets(files, modules, config, workspaces, definers);
    let hits = collect_css_in_js_consumers(
        modules,
        &path_by_id,
        config,
        definers,
        &resolved_targets,
        source_overrides,
    );

    let mut out: Vec<TokenConsumers> = Vec::new();
    for (idx, definer) in definers.entries.iter().enumerate() {
        for leaf in &definer.leaves {
            let mut consumers: Vec<TokenConsumerLocation> =
                hits.get(&(idx, leaf.path.clone())).map_or_default(|set| {
                    set.iter()
                        .map(|(path, line, kind)| TokenConsumerLocation {
                            path: path.clone(),
                            line: *line,
                            kind: *kind,
                        })
                        .collect()
                });
            consumers.sort_by(|a, b| a.path.cmp(&b.path).then_with(|| a.line.cmp(&b.line)));
            let consumer_count = saturate_len(consumers.len());
            consumers.truncate(TOKEN_CONSUMER_SAMPLE_CAP);
            out.push(TokenConsumers {
                token: format!("{}.{}", definer.binding, leaf.path),
                namespace: definer.binding.clone(),
                definition_path: definer.rel_path.clone(),
                definition_line: leaf.def_line,
                consumer_count,
                consumers,
            });
        }
    }
    // Deterministic order among the CSS-in-JS entries. The caller
    // (`compute_css_analytics_report`) applies a final sort over the COMBINED
    // Tailwind + CSS-in-JS list, so the emitted `token_consumers` is globally
    // ordered by `(token, definition_path)`.
    sort_rows(&mut out, |a, b| {
        a.token
            .cmp(&b.token)
            .then_with(|| a.definition_path.cmp(&b.definition_path))
    });
    out
}

fn consumer_kind_rank(kind: fallow_output::ConsumerKind) -> u8 {
    use fallow_output::ConsumerKind;
    match kind {
        ConsumerKind::ThemeVar => 0,
        ConsumerKind::CssVar => 1,
        ConsumerKind::Utility => 2,
        ConsumerKind::Apply => 3,
        ConsumerKind::JsMember => 4,
        ConsumerKind::JsCall => 5,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fallow_types::discover::{DiscoveredFile, FileId};

    fn write_discovered(
        root: &std::path::Path,
        id: u32,
        rel: &str,
        content: &str,
    ) -> DiscoveredFile {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent");
        }
        std::fs::write(&path, content).expect("write file");
        DiscoveredFile {
            id: FileId(id),
            path,
            size_bytes: content.len() as u64,
        }
    }

    fn theme_files(root: &std::path::Path) -> (Vec<DiscoveredFile>, u32) {
        let cases = [
            (
                "tokens.ts",
                "import { defineVars } from '@stylexjs/stylex';\n\
                import { ThemeProvider } from 'styled-components';\n\
                export const vars = defineVars({ accent: 'red' });\n\
                export const appTheme = { colors: { brand: 'red' } };",
            ),
            (
                "callback.ts",
                "export const css = ({ theme }) => theme.colors.brand;",
            ),
            (
                "hook.ts",
                "const theme = useTheme();\nexport const x = theme['colors'].brand;",
            ),
            (
                "computed.ts",
                "export const x = props[`theme`].colors['brand'];",
            ),
            ("escaped.ts", r"export const x = th\u0065me.colors.brand;"),
            (
                "key.ts",
                r"export const x = props['th\x65me'].colors.brand;",
            ),
            (
                "alias.ts",
                "import { appTheme as t } from './tokens'; export const x = t.colors.brand;",
            ),
            ("direct.ts", "export const x = useTheme().colors.brand;"),
            (
                "jsx.tsx",
                "export const x = <div css={theme => theme.colors.brand} />;",
            ),
        ];
        let mut files: Vec<_> = (0..)
            .zip(cases)
            .map(|(id, (name, body))| write_discovered(root, id, name, body))
            .collect();
        let first_util = u32::try_from(files.len()).expect("file id");
        files.extend((first_util..).take(200).map(|id| {
            write_discovered(
                root,
                id,
                &format!("util{id}.ts"),
                "export const get = obj => obj.value;",
            )
        }));
        (files, first_util)
    }

    #[test]
    fn theme_scan_skips_unrelated_modules_and_preserves_every_hit() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let (files, first_util) = theme_files(root);
        let modules: Vec<_> = files
            .iter()
            .map(|f| {
                let src = std::fs::read_to_string(&f.path).expect("read source");
                fallow_extract::parse_source_to_module(f.id, &f.path, &src, 0, false)
            })
            .collect();
        let config = fallow_config::FallowConfig::default().resolve(
            root.to_path_buf(),
            fallow_config::OutputFormat::Json,
            1,
            true,
            true,
            None,
        );
        let paths = files.iter().map(|f| (f.id, f.path.as_path())).collect();
        let definers = collect_css_in_js_definers(&modules, &paths, &config, None);
        let scan = |defs: &CssInJsDefiners| {
            collect_css_in_js_consumers(
                &modules,
                &paths,
                &config,
                defs,
                &ResolvedCssInJsImportTargets::default(),
                None,
            )
        };
        let hits = scan(&definers);
        assert_eq!(definers.entries[0].binding, "vars");
        assert_eq!(definers.entries[1].binding, "appTheme");
        let mut locations: Vec<_> = hits[&(1, "colors.brand".to_owned())]
            .iter()
            .map(|(path, line, _)| (path.as_str(), *line))
            .collect();
        locations.sort_unstable();
        assert_eq!(
            locations,
            [
                ("alias.ts", 1),
                ("callback.ts", 1),
                ("computed.ts", 1),
                ("escaped.ts", 1),
                ("hook.ts", 2),
                ("jsx.tsx", 1),
                ("key.ts", 1),
            ]
        );

        let mut exhaustive = definers;
        let reads = exhaustive.consumer_reads.get_mut().expect("consumer reads");
        assert!(reads.iter().all(|id| id.0 < first_util));
        reads.clear();
        exhaustive
            .theme_candidates
            .extend(files.iter().map(|f| f.id));
        assert_eq!(hits, scan(&exhaustive));
        assert_eq!(
            exhaustive
                .consumer_reads
                .get_mut()
                .expect("consumer reads")
                .len(),
            files.len()
        );
    }

    #[test]
    fn unresolvable_bare_alias_import_is_not_upgraded_from_sibling_package() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::write(
            root.join("package.json"),
            r#"{"dependencies":{"@vanilla-extract/css":"1.15.0"}}"#,
        )
        .expect("write package.json");
        std::fs::create_dir_all(root.join("packages/a")).expect("create a");
        std::fs::write(
            root.join("packages/a/tsconfig.json"),
            r#"{"compilerOptions":{"baseUrl":".","paths":{"@/*":["src/*"]}}}"#,
        )
        .expect("write tsconfig a");
        std::fs::create_dir_all(root.join("packages/b")).expect("create b");
        std::fs::write(
            root.join("packages/b/tsconfig.json"),
            r#"{"compilerOptions":{}}"#,
        )
        .expect("write tsconfig b");

        let def = write_discovered(
            root,
            0,
            "packages/a/src/tokens.css.ts",
            "import { createTheme } from '@vanilla-extract/css';\n\
             export const [themeClass, vars] = createTheme({ color: { brand: 'red' } });\n",
        );
        let resolved_consumer = write_discovered(
            root,
            1,
            "packages/a/src/box.css.ts",
            "import { style } from '@vanilla-extract/css';\n\
             import { vars } from '@/tokens.css';\n\
             export const box = style({ color: vars.color.brand });\n",
        );
        let unresolvable_consumer = write_discovered(
            root,
            2,
            "packages/b/src/card.css.ts",
            "import { style } from '@vanilla-extract/css';\n\
             import { vars } from '@/tokens.css';\n\
             export const card = style({ color: vars.color.brand });\n",
        );
        let files = vec![def, resolved_consumer, unresolvable_consumer];
        let modules: Vec<_> = files
            .iter()
            .map(|f| {
                let src = std::fs::read_to_string(&f.path).expect("read");
                fallow_extract::parse_source_to_module(f.id, &f.path, &src, 0, false)
            })
            .collect();
        let config = fallow_config::FallowConfig::default().resolve(
            root.to_path_buf(),
            fallow_config::OutputFormat::Json,
            1,
            true,
            true,
            None,
        );
        let path_by_id: rustc_hash::FxHashMap<FileId, &std::path::Path> =
            files.iter().map(|f| (f.id, f.path.as_path())).collect();
        let definers = collect_css_in_js_definers(&modules, &path_by_id, &config, None);
        let consumers = build_css_in_js_token_consumers(CssInJsTokenConsumersInput {
            files: &files,
            modules: &modules,
            config: &config,
            workspaces: None,
            definers: Some(&definers),
            output_changed_files: None,
            source_overrides: None,
        });
        let brand = consumers
            .iter()
            .find(|c| c.token == "vars.color.brand")
            .expect("brand token present");
        let paths: Vec<&str> = brand.consumers.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(
            paths,
            vec!["packages/a/src/box.css.ts"],
            "package B's unresolvable alias import must not be upgraded from package A"
        );
    }
}
