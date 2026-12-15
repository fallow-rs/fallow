//! Graph edges for wildcard aliases such as Next.js `turbopack.resolveAlias`.
//!
//! A wildcard alias such as `"foo/*": "./stubs/*"` maps every matching project
//! import to the corresponding stub file, also when the aliased module is an
//! installed package or a tsconfig path that primary resolution resolved
//! elsewhere. This pass resolves each matched stub and adds a whole-module
//! namespace edge from the importing module (preserving static vs dynamic load
//! kind) so the selected stub and its exports stay used while unselected stubs
//! stay unused.

use std::path::Path;

use fallow_types::discover::FileId;
use fallow_types::extract::{ImportInfo, ImportedName};
use rustc_hash::FxHashSet;

use super::fallbacks::normalize_path_lexically;
use super::specifier::resolve_with_extension_policy;
use super::types::{ResolveContext, ResolveResult, ResolvedImport, ResolvedModule, WildcardAlias};

/// Resolve wildcard alias targets for each module's imports and re-exports,
/// upgrading unresolvable matches and adding whole-module edges to matched
/// stub files while preserving static vs dynamic load kind.
pub(super) fn synthesize_wildcard_alias_edges(
    resolved: &mut [ResolvedModule],
    wildcard_aliases: &[WildcardAlias],
    ctx: &ResolveContext<'_>,
) {
    if wildcard_aliases.is_empty() {
        return;
    }
    for module in resolved.iter_mut() {
        let applicable: Vec<&WildcardAlias> = wildcard_aliases
            .iter()
            .filter(|rule| {
                !rule.target_prefix.starts_with("../")
                    && (rule.scope.is_empty()
                        || module.path.starts_with(ctx.root.join(&rule.scope)))
            })
            .collect();
        if applicable.is_empty() {
            continue;
        }
        let mut seen = FxHashSet::default();
        let mut extra_static = process_import_list(
            &mut module.resolved_imports,
            module.file_id,
            &applicable,
            ctx,
            &mut seen,
        );
        for re_export in &mut module.re_exports {
            let targets = resolve_wildcard_targets(ctx, &applicable, &re_export.info.source);
            let Some(&first) = targets.iter().find(|&&id| id != module.file_id) else {
                continue;
            };
            upgrade_target(ctx, &mut re_export.target, first);
            if !re_export.info.is_type_only {
                for file_id in targets.into_iter().filter(|&id| id != module.file_id) {
                    if seen.insert(file_id) {
                        extra_static.push(whole_module_edge(&re_export.info.source, file_id));
                    }
                }
            }
        }
        let extra_dynamic = process_import_list(
            &mut module.resolved_dynamic_imports,
            module.file_id,
            &applicable,
            ctx,
            &mut seen,
        );
        module.resolved_imports.extend(extra_static);
        module.resolved_dynamic_imports.extend(extra_dynamic);
    }
}

fn process_import_list(
    imports: &mut [ResolvedImport],
    importer: FileId,
    rules: &[&WildcardAlias],
    ctx: &ResolveContext<'_>,
    seen: &mut FxHashSet<FileId>,
) -> Vec<ResolvedImport> {
    let mut extra = Vec::new();
    for import in imports {
        let targets = resolve_wildcard_targets(ctx, rules, &import.info.source);
        let Some(&first) = targets.iter().find(|&&id| id != importer) else {
            continue;
        };
        upgrade_target(ctx, &mut import.target, first);
        if !import.info.is_type_only {
            for file_id in targets.into_iter().filter(|&id| id != importer) {
                if seen.insert(file_id) {
                    extra.push(whole_module_edge(&import.info.source, file_id));
                }
            }
        }
    }
    extra
}

/// Upgrade an unresolved import or an undeclared bare package match to the
/// resolved stub file so suffix wildcards do not report false unresolved
/// imports or unlisted dependencies.
fn upgrade_target(ctx: &ResolveContext<'_>, target: &mut ResolveResult, file_id: FileId) {
    let should_upgrade = match target {
        ResolveResult::Unresolvable(_) => true,
        ResolveResult::NpmPackage(pkg) | ResolveResult::CommonJsNpmPackage(pkg) => {
            !is_declared_dependency(ctx, pkg)
        }
        _ => false,
    };
    if should_upgrade {
        *target = ResolveResult::InternalModule(file_id);
    }
}

fn is_declared_dependency(ctx: &ResolveContext<'_>, pkg: &str) -> bool {
    ctx.package_manifests.iter().any(|manifest| {
        manifest
            .package_json
            .all_dependency_names()
            .iter()
            .any(|name| name == pkg)
    })
}

fn whole_module_edge(source: &str, file_id: FileId) -> ResolvedImport {
    ResolvedImport {
        info: ImportInfo {
            source: source.to_owned(),
            imported_name: ImportedName::Namespace,
            local_name: String::new(),
            is_type_only: false,
            is_type_only_star: false,
            from_style: false,
            span: oxc_span::Span::default(),
            source_span: oxc_span::Span::default(),
            statement_span: oxc_span::Span::default(),
        },
        target: ResolveResult::InternalModule(file_id),
    }
}

/// Resolve all wildcard targets matching `specifier` from the deepest
/// matching scope.
fn resolve_wildcard_targets(
    ctx: &ResolveContext<'_>,
    rules: &[&WildcardAlias],
    specifier: &str,
) -> Vec<FileId> {
    let deepest_scope = rules
        .iter()
        .filter(|rule| match_wildcard_rule(rule, specifier).is_some())
        .map(|rule| rule.scope.as_str())
        .max_by_key(|scope| Path::new(scope).components().count());
    let Some(owner_scope) = deepest_scope else {
        return Vec::new();
    };
    let mut targets = Vec::new();
    for rule in rules.iter().filter(|rule| rule.scope == owner_scope) {
        let Some(capture) = match_wildcard_rule(rule, specifier) else {
            continue;
        };
        let relative = format!("{}{}{}", rule.target_prefix, capture, rule.target_suffix);
        let candidate = normalize_path_lexically(&ctx.root.join(&relative));
        if !candidate.starts_with(ctx.root) {
            continue;
        }
        let substituted = format!("./{relative}");
        let Ok(resolved) = resolve_with_extension_policy(ctx, ctx.root, &substituted, false) else {
            continue;
        };
        if let Some(file_id) = lookup_internal_file_id(ctx, resolved.path())
            && !targets.contains(&file_id)
        {
            targets.push(file_id);
        }
    }
    targets
}

fn match_wildcard_rule<'a>(rule: &WildcardAlias, specifier: &'a str) -> Option<&'a str> {
    let rest = specifier.strip_prefix(&rule.find_prefix)?;
    let capture = rest.strip_suffix(&rule.find_suffix)?;
    (!capture.is_empty()).then_some(capture)
}

fn lookup_internal_file_id(ctx: &ResolveContext<'_>, resolved_path: &Path) -> Option<FileId> {
    if let Some(&file_id) = ctx.raw_path_to_id.get(resolved_path) {
        return Some(file_id);
    }
    let canonical = ctx.canonicalize_cache.get(resolved_path)?;
    ctx.path_to_id.get(canonical.as_path()).copied()
}
