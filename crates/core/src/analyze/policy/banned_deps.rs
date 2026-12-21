//! Top-level `bannedDependencies` policy evaluator.
//!
//! Scans both `package.json` manifests (root and all discovered workspaces,
//! including inline and catalog-resolved `npm:` aliases) and source code
//! (`import`, `export ... from`, `require()`, `import = require()`, literal
//! `import()`, and `require.resolve()`).

use std::path::{Path, PathBuf};

use fallow_config::{
    BannedDependencySection, BannedDependencyWorkspaceIndex, CompiledBannedDependencies,
    PackageJson, PnpmCatalogData, ResolvedConfig, Severity, parse_package_json_catalog_data,
    parse_pnpm_catalog_data_with_includes,
};
use fallow_types::extract::ModuleInfo;
use fallow_types::results::{PolicyRuleKind, PolicyViolation};
use fallow_types::suppress::BANNED_DEPENDENCIES_PACK;
use rustc_hash::{FxHashMap, FxHashSet};

use super::super::byte_offset_to_line_col;
use super::super::package_json_utils::{dep_line_col, read_pkg_json_content};
use super::{PolicyAnalysisInput, wire_severity};
use crate::discover::FileId;
use crate::resolve::{ResolveResult, ResolvedModule};

/// Collect all `bannedDependencies` violations across manifests and source
/// modules, appending them to `violations`.
pub(super) fn collect_banned_dependencies(
    input: PolicyAnalysisInput<'_>,
    violations: &mut Vec<PolicyViolation>,
) {
    if input.config.banned_dependencies.is_empty() {
        return;
    }
    let compiled = CompiledBannedDependencies::compile(&input.config.banned_dependencies);
    if compiled.is_empty() {
        return;
    }

    let root_name = input.pkg.and_then(|pkg| pkg.name.clone());
    let ws_index =
        BannedDependencyWorkspaceIndex::new(&input.config.root, root_name, input.workspaces);
    compiled.warn_unmatched_workspace_selectors(&ws_index);

    let mut scoped_file_counts = vec![0usize; compiled.rules().len()];
    let mut catalogs_cache = CatalogCache::Unloaded;

    collect_manifest_violations(
        &compiled,
        &ws_index,
        &mut catalogs_cache,
        input.config,
        input.pkg,
        input.workspaces,
        &mut scoped_file_counts,
        violations,
    );

    collect_source_violations(
        &compiled,
        &ws_index,
        input,
        &mut scoped_file_counts,
        violations,
    );

    warn_unmatched_banned_dep_files(input.config, &compiled, &ws_index, &scoped_file_counts);
}

/// Warn for each `files`-scoped `bannedDependencies` rule that matched zero
/// analyzed files or manifests, unless production mode dropped a matching
/// source file (issue #6608).
fn warn_unmatched_banned_dep_files(
    config: &ResolvedConfig,
    compiled: &CompiledBannedDependencies,
    ws_index: &BannedDependencyWorkspaceIndex,
    scoped_file_counts: &[usize],
) {
    let rules = compiled.rules();
    let unmatched: Vec<usize> = rules
        .iter()
        .enumerate()
        .filter(|(index, rule)| !rule.rule.files.is_empty() && scoped_file_counts[*index] == 0)
        .map(|(index, _)| index)
        .collect();
    if unmatched.is_empty() {
        return;
    }
    let mut production_matched = vec![false; unmatched.len()];
    super::visit_production_excluded_policy_files(config, |path, relative, zone| {
        let (owner_name, owner_rel_root) = ws_index.owner_of(path);
        for (matched, &rule_index) in production_matched.iter_mut().zip(&unmatched) {
            if !*matched
                && let Some(rule) = rules.get(rule_index)
                && rule.scope_applies(relative, zone, owner_name, owner_rel_root)
            {
                *matched = true;
            }
        }
    });
    for (matched, &rule_index) in production_matched.into_iter().zip(&unmatched) {
        let Some(rule) = rules.get(rule_index) else {
            continue;
        };
        if matched {
            tracing::debug!(
                "bannedDependencies['{}']: `files` globs matched 0 analyzed files because \
                 production mode excludes its files",
                rule.key
            );
            continue;
        }
        tracing::warn!(
            "bannedDependencies['{}']: `files` globs matched no analyzed file or manifest; the rule currently enforces nothing",
            rule.key
        );
    }
}

/// Load `pnpm-workspace.yaml` or root `package.json` catalog definitions
/// through the bounded project-root readers so `catalog:` references pointing
/// at `npm:<banned>` aliases are detected safely.
pub(in crate::analyze) fn load_root_catalogs(root: &Path) -> Option<PnpmCatalogData> {
    match fallow_io::read_guard::read_to_string_inside(
        root,
        Path::new("pnpm-workspace.yaml"),
        fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
    ) {
        Ok(yaml) => {
            if let Ok(loaded) = parse_pnpm_catalog_data_with_includes(root, &yaml)
                && !loaded.data.catalogs.is_empty()
            {
                return Some(loaded.data);
            }
        }
        Err(refusal) if refusal.is_not_found() => {}
        Err(refusal) => {
            tracing::warn!("{refusal}");
        }
    }
    let root_pkg_path = root.join("package.json");
    if let Ok(json) = PackageJson::read_source(&root_pkg_path) {
        let data = parse_package_json_catalog_data(&json);
        if !data.catalogs.is_empty() {
            return Some(data);
        }
    }
    None
}

enum CatalogCache {
    Unloaded,
    Loaded(Option<PnpmCatalogData>),
}

impl CatalogCache {
    fn get_or_load(&mut self, root: &Path) -> Option<&PnpmCatalogData> {
        if matches!(self, Self::Unloaded) {
            *self = Self::Loaded(load_root_catalogs(root));
        }
        match self {
            Self::Loaded(data) => data.as_ref(),
            Self::Unloaded => None,
        }
    }
}

fn resolve_alias_target(
    root: &Path,
    catalogs_cache: &mut CatalogCache,
    dep_name: &str,
    raw_spec: &str,
) -> Option<String> {
    let resolved_spec: &str = if raw_spec.starts_with("catalog:") {
        catalogs_cache
            .get_or_load(root)
            .and_then(|data| data.resolve_reference(dep_name, raw_spec))
            .unwrap_or(raw_spec)
    } else {
        raw_spec
    };
    PackageJson::npm_alias_name(resolved_spec)
        .filter(|target| *target != dep_name)
        .map(str::to_owned)
}

#[expect(
    clippy::too_many_arguments,
    reason = "manifest scanning borrows compiled rules, workspace index, catalogs, and accumulators directly"
)]
fn collect_manifest_violations(
    compiled: &CompiledBannedDependencies,
    ws_index: &BannedDependencyWorkspaceIndex,
    catalogs_cache: &mut CatalogCache,
    config: &ResolvedConfig,
    root_pkg: Option<&PackageJson>,
    workspaces: &[fallow_config::WorkspaceInfo],
    scoped_file_counts: &mut [usize],
    violations: &mut Vec<PolicyViolation>,
) {
    let mut seen_manifests: FxHashSet<PathBuf> = FxHashSet::default();

    let root_manifest_path = config.root.join("package.json");
    if let Some(pkg) = root_pkg {
        let canonical =
            dunce::canonicalize(&root_manifest_path).unwrap_or_else(|_| root_manifest_path.clone());
        if seen_manifests.insert(canonical) {
            scan_manifest(
                compiled,
                ws_index,
                catalogs_cache,
                config,
                &root_manifest_path,
                pkg,
                scoped_file_counts,
                violations,
            );
        }
    }

    let mut ws_roots: Vec<&Path> = workspaces.iter().map(|ws| ws.root.as_path()).collect();
    ws_roots.sort_unstable();
    for ws_root in ws_roots {
        if ws_root == config.root {
            continue;
        }
        let manifest_path = ws_root.join("package.json");
        let canonical =
            dunce::canonicalize(&manifest_path).unwrap_or_else(|_| manifest_path.clone());
        if !seen_manifests.insert(canonical) {
            continue;
        }
        let Ok(pkg) = PackageJson::load(&manifest_path) else {
            continue;
        };
        scan_manifest(
            compiled,
            ws_index,
            catalogs_cache,
            config,
            &manifest_path,
            &pkg,
            scoped_file_counts,
            violations,
        );
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "single-manifest scan borrows all context slices without allocating a carrier struct"
)]
fn scan_manifest(
    compiled: &CompiledBannedDependencies,
    ws_index: &BannedDependencyWorkspaceIndex,
    catalogs_cache: &mut CatalogCache,
    config: &ResolvedConfig,
    manifest_path: &Path,
    pkg: &PackageJson,
    scoped_file_counts: &mut [usize],
    violations: &mut Vec<PolicyViolation>,
) {
    if config
        .resolve_rules_for_path(manifest_path)
        .policy_violation
        == Severity::Off
    {
        return;
    }
    let Ok(relative_path) = manifest_path.strip_prefix(&config.root) else {
        return;
    };
    let relative = relative_path.to_string_lossy().replace('\\', "/");
    let zone = config.boundaries.classify_zone(&relative);
    let (owner_name, owner_rel_root) = ws_index.owner_of(manifest_path);
    let in_scope = compiled.rules_in_scope(&relative, zone, owner_name, owner_rel_root);
    if in_scope.is_empty() {
        return;
    }
    for &index in &in_scope {
        scoped_file_counts[index] += 1;
    }

    let raw_content = read_pkg_json_content(manifest_path);
    for section in BannedDependencySection::ALL {
        for (dep_name, raw_spec) in manifest_section_sorted_entries(pkg, section) {
            let matches = match_manifest_entry(
                compiled,
                catalogs_cache,
                config,
                manifest_path,
                &in_scope,
                section,
                dep_name,
                raw_spec,
            );
            if matches.is_empty() {
                continue;
            }
            let (line, col) = dep_line_col(raw_content.as_deref(), dep_name, section.as_str());
            for (rule, severity, matched) in matches {
                let Some(wire_sev) = wire_severity(severity) else {
                    continue;
                };
                violations.push(PolicyViolation {
                    path: manifest_path.to_path_buf(),
                    line,
                    col,
                    pack: BANNED_DEPENDENCIES_PACK.to_owned(),
                    rule_id: rule.key.clone(),
                    kind: PolicyRuleKind::BannedDependency,
                    matched,
                    severity: wire_sev,
                    message: rule.message.clone(),
                });
            }
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "entry matcher borrows manifest context directly without allocating a carrier struct"
)]
fn match_manifest_entry<'a>(
    compiled: &'a CompiledBannedDependencies,
    catalogs_cache: &mut CatalogCache,
    config: &ResolvedConfig,
    manifest_path: &Path,
    in_scope: &[usize],
    section: BannedDependencySection,
    dep_name: &str,
    raw_spec: &str,
) -> Vec<(
    &'a fallow_config::CompiledBannedDependencyRule,
    Severity,
    String,
)> {
    let direct =
        compiled.match_manifest_dependency(dep_name, section, in_scope, config, manifest_path);
    let alias =
        resolve_alias_target(&config.root, catalogs_cache, dep_name, raw_spec).and_then(|target| {
            compiled
                .match_manifest_dependency(&target, section, in_scope, config, manifest_path)
                .map(|(rule, severity)| (rule, severity, target))
        });

    let mut matched = Vec::with_capacity(2);
    if let Some((rule, severity)) = direct {
        matched.push((rule, severity, format!("{dep_name} ({})", section.as_str())));
    }
    if let Some((rule, severity, target)) = alias {
        let same_rule = direct.is_some_and(|(direct_rule, _)| direct_rule.key == rule.key);
        if !same_rule {
            matched.push((
                rule,
                severity,
                format!("{dep_name} -> npm:{target} ({})", section.as_str()),
            ));
        }
    }
    matched
}

fn manifest_section_sorted_entries(
    pkg: &PackageJson,
    section: BannedDependencySection,
) -> Vec<(&str, &str)> {
    let deps = match section {
        BannedDependencySection::Dependencies => pkg.dependencies.as_ref(),
        BannedDependencySection::DevDependencies => pkg.dev_dependencies.as_ref(),
        BannedDependencySection::PeerDependencies => pkg.peer_dependencies.as_ref(),
        BannedDependencySection::OptionalDependencies => pkg.optional_dependencies.as_ref(),
    };
    let Some(deps) = deps else {
        return Vec::new();
    };
    let mut entries: Vec<(&str, &str)> = deps
        .iter()
        .map(|(name, spec)| (name.as_str(), spec.as_str()))
        .collect();
    entries.sort_unstable_by(|a, b| a.0.cmp(b.0));
    entries
}

fn collect_source_violations(
    compiled: &CompiledBannedDependencies,
    ws_index: &BannedDependencyWorkspaceIndex,
    input: PolicyAnalysisInput<'_>,
    scoped_file_counts: &mut [usize],
    violations: &mut Vec<PolicyViolation>,
) {
    let resolved_by_id: FxHashMap<FileId, &ResolvedModule> = input
        .resolved_modules
        .iter()
        .map(|module| (module.file_id, module))
        .collect();
    let modules_by_id: FxHashMap<FileId, &ModuleInfo> = input
        .modules
        .iter()
        .map(|module| (module.file_id, module))
        .collect();

    for node in input.graph.modules() {
        if input
            .config
            .resolve_rules_for_path(&node.path)
            .policy_violation
            == Severity::Off
        {
            continue;
        }
        let Ok(relative_path) = node.path.strip_prefix(&input.config.root) else {
            continue;
        };
        let relative = relative_path.to_string_lossy().replace('\\', "/");
        let zone = input.config.boundaries.classify_zone(&relative);
        let (owner_name, owner_rel_root) = ws_index.owner_of(&node.path);
        let in_scope = compiled.rules_in_scope(&relative, zone, owner_name, owner_rel_root);
        if in_scope.is_empty() {
            continue;
        }
        for &index in &in_scope {
            scoped_file_counts[index] += 1;
        }

        let mut seen_sites: FxHashSet<(String, String, u32)> = FxHashSet::default();
        let mut check_site = |source: &str, is_type_only: bool, span_start: u32| {
            let Some((rule, severity)) = compiled.match_source_specifier(
                source,
                is_type_only,
                &in_scope,
                input.config,
                &node.path,
            ) else {
                return;
            };
            let Some(wire_sev) = wire_severity(severity) else {
                return;
            };
            if !seen_sites.insert((rule.key.clone(), source.to_owned(), span_start)) {
                return;
            }
            let (line, col) =
                byte_offset_to_line_col(input.line_offsets_by_file, node.file_id, span_start);
            if input.suppressions.is_policy_suppressed(
                node.file_id,
                line,
                BANNED_DEPENDENCIES_PACK,
                &rule.key,
            ) {
                return;
            }
            violations.push(PolicyViolation {
                path: node.path.clone(),
                line,
                col,
                pack: BANNED_DEPENDENCIES_PACK.to_owned(),
                rule_id: rule.key.clone(),
                kind: PolicyRuleKind::BannedDependency,
                matched: source.to_owned(),
                severity: wire_sev,
                message: rule.message.clone(),
            });
        };

        visit_module_source_sites(
            resolved_by_id.get(&node.file_id).copied(),
            modules_by_id.get(&node.file_id).copied(),
            &mut check_site,
        );
    }
}

fn visit_module_source_sites(
    resolved: Option<&ResolvedModule>,
    module: Option<&ModuleInfo>,
    check_site: &mut impl FnMut(&str, bool, u32),
) {
    if let Some(resolved) = resolved {
        visit_resolved_source_sites(resolved, check_site);
    } else if let Some(module) = module {
        visit_fallback_source_sites(module, check_site);
    }

    if let Some(module) = module {
        let resolve_sites = if module.package_resolve_specifiers().is_empty() {
            module.package_resolve_sites()
        } else {
            module.package_resolve_specifiers()
        };
        for (specifier, span_start) in resolve_sites {
            check_site(specifier, false, *span_start);
        }
    }
}

fn visit_resolved_source_sites(
    resolved: &ResolvedModule,
    check_site: &mut impl FnMut(&str, bool, u32),
) {
    for import in &resolved.resolved_imports {
        if !matches!(import.target, ResolveResult::SyntheticAutoImport(_)) {
            let anchor = anchor_span_start(import.info.statement_span, import.info.span);
            check_site(&import.info.source, import.info.is_type_only, anchor);
        }
    }
    for dynamic in &resolved.resolved_dynamic_imports {
        if !matches!(dynamic.target, ResolveResult::SyntheticAutoImport(_)) {
            let anchor = anchor_span_start(dynamic.info.statement_span, dynamic.info.span);
            check_site(&dynamic.info.source, false, anchor);
        }
    }
    for re_export in &resolved.re_exports {
        let anchor = anchor_span_start(re_export.info.statement_span, re_export.info.span);
        check_site(&re_export.info.source, re_export.info.is_type_only, anchor);
    }
}

/// Fallback for direct unit tests that omit `resolved_modules`.
fn visit_fallback_source_sites(module: &ModuleInfo, check_site: &mut impl FnMut(&str, bool, u32)) {
    for import in &module.imports {
        let anchor = anchor_span_start(import.statement_span, import.span);
        check_site(&import.source, import.is_type_only, anchor);
    }
    for re_export in &module.re_exports {
        let anchor = anchor_span_start(re_export.statement_span, re_export.span);
        check_site(&re_export.source, re_export.is_type_only, anchor);
    }
    super::visit_runtime_import_sites(
        module,
        |_kind, source, _destructured, is_type_only, span_start| {
            check_site(source, is_type_only, span_start);
        },
    );
}

/// Anchor a multi-binding statement on its statement start so one statement
/// emits one finding and a suppression comment above it covers every binding.
const fn anchor_span_start(statement_span: oxc_span::Span, fallback_span: oxc_span::Span) -> u32 {
    if statement_span.start == statement_span.end {
        fallback_span.start
    } else {
        statement_span.start
    }
}
