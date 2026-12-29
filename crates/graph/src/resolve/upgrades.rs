//! Post-resolution specifier upgrade pass.
//!
//! Fixes non-deterministic resolution of bare specifiers that arises from per-file
//! tsconfig path alias discovery (`TsconfigDiscovery::Auto`). The same specifier
//! (e.g., `preact/hooks`) may resolve to `InternalModule` in files under a tsconfig
//! with matching path aliases, but to `NpmPackage` in files without such aliases.
//!
//! This pass scans all resolved imports and re-exports to find bare specifiers where
//! at least one file resolved to `InternalModule`, then upgrades all `NpmPackage`
//! results for that specifier to `InternalModule`. If any tsconfig maps a specifier
//! to a project source file, that file is the canonical origin.
//!
//! One exception: an importing package that declares the specifier as a dependency
//! imports that package, not a local shim that the config of another package names.
//!
//! Run once after all parallel resolution completes, as the final step in
//! [`super::resolve_all_imports`].

use rustc_hash::FxHashMap;

use fallow_types::discover::FileId;

use super::ResolvedModule;
use super::path_info::is_bare_specifier;
use super::types::ResolveResult;

/// A Vitest mock operation retaining enough resolution state for the global
/// cross-tsconfig bare-specifier upgrade and canonical final-state selection.
#[derive(Debug, Clone)]
pub(super) struct ResolvedVitestMockOperation {
    /// File that declared this operation.
    pub(super) source_file: FileId,
    /// Literal module specifier from the mock API call.
    pub(super) source_specifier: String,
    /// Source-order position of the call within `source_file`.
    pub(super) call_start: u32,
    /// Typed mock or unmock action.
    pub(super) action: fallow_types::extract::VitestModuleMockAction,
    /// Per-file resolution result before the global upgrade.
    pub(super) target: ResolveResult,
}

/// Post-resolution pass: deterministic specifier upgrade.
///
/// With `TsconfigDiscovery::Auto`, the same bare specifier (e.g., `preact/hooks`)
/// may resolve to `InternalModule` from files under a tsconfig with path aliases
/// but `NpmPackage` from files without such aliases. The parallel resolution cache
/// makes the per-file result depend on which thread resolved first (non-deterministic).
///
/// Scans all resolved imports/re-exports to find bare specifiers where ANY file resolved
/// to a project-internal module. For those specifiers, upgrades all bare-package results
/// to internal package results. This preserves both the canonical source destination and
/// the package identity used by dependency diagnostics.
///
/// `declares_other_package` gets the importing file, the specifier and the target. When
/// it returns true, the import keeps its package and does not use that target.
///
/// Note: if two tsconfigs map the same specifier to different `FileId`s, the first one
/// that the importing file can use (by module order = `FileId` order) wins. This is
/// deterministic but may be imprecise for that edge case, both files get connected
/// regardless.
pub(super) fn apply_specifier_upgrades(
    resolved: &mut [ResolvedModule],
    mock_operations: &mut [ResolvedVitestMockOperation],
    declares_other_package: impl Fn(FileId, &str, FileId) -> bool,
) {
    let mut specifier_upgrades = SpecifierUpgrades::default();
    for module in resolved.iter() {
        for imp in module
            .resolved_imports
            .iter()
            .chain(module.resolved_dynamic_imports.iter())
        {
            if is_bare_specifier(&imp.info.source)
                && let Some(file_id) = imp.target.internal_file_id()
            {
                note_upgrade(&mut specifier_upgrades, &imp.info.source, file_id);
            }
        }
        for re in &module.re_exports {
            if is_bare_specifier(&re.info.source)
                && let Some(file_id) = re.target.internal_file_id()
            {
                note_upgrade(&mut specifier_upgrades, &re.info.source, file_id);
            }
        }
    }

    for operation in mock_operations.iter() {
        if is_bare_specifier(&operation.source_specifier)
            && let Some(file_id) = operation.target.internal_file_id()
        {
            note_upgrade(
                &mut specifier_upgrades,
                &operation.source_specifier,
                file_id,
            );
        }
    }

    if specifier_upgrades.is_empty() {
        return;
    }

    for module in resolved.iter_mut() {
        let importer = module.file_id;
        for imp in module
            .resolved_imports
            .iter_mut()
            .chain(module.resolved_dynamic_imports.iter_mut())
        {
            upgrade_bare_target(
                &imp.info.source,
                &mut imp.target,
                &specifier_upgrades,
                |target| declares_other_package(importer, &imp.info.source, target),
            );
        }
        for re in &mut module.re_exports {
            upgrade_bare_target(
                &re.info.source,
                &mut re.target,
                &specifier_upgrades,
                |target| declares_other_package(importer, &re.info.source, target),
            );
        }
    }

    for operation in mock_operations {
        upgrade_bare_target(
            &operation.source_specifier,
            &mut operation.target,
            &specifier_upgrades,
            |target| {
                declares_other_package(operation.source_file, &operation.source_specifier, target)
            },
        );
    }
}

/// The distinct internal targets of each bare specifier, in module order.
type SpecifierUpgrades = FxHashMap<String, Vec<FileId>>;

fn note_upgrade(upgrades: &mut SpecifierUpgrades, specifier: &str, file_id: FileId) {
    let targets = upgrades.entry(specifier.to_owned()).or_default();
    if !targets.contains(&file_id) {
        targets.push(file_id);
    }
}

fn upgrade_bare_target(
    source_specifier: &str,
    target: &mut ResolveResult,
    specifier_upgrades: &SpecifierUpgrades,
    declares_other_package: impl Fn(FileId) -> bool,
) {
    if !target.is_bare_package() {
        return;
    }
    let Some(file_id) = specifier_upgrades
        .get(source_specifier)
        .and_then(|targets| {
            targets
                .iter()
                .copied()
                .find(|&target| !declares_other_package(target))
        })
    else {
        return;
    };

    let (package_name, is_commonjs_require) = match target {
        ResolveResult::NpmPackage(package_name) => (std::mem::take(package_name), false),
        ResolveResult::CommonJsNpmPackage(package_name) => (std::mem::take(package_name), true),
        _ => return,
    };
    *target = if is_commonjs_require {
        ResolveResult::CommonJsInternalPackageModule {
            file_id,
            package_name,
        }
    } else {
        ResolveResult::InternalPackageModule {
            file_id,
            package_name,
        }
    };
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use rustc_hash::FxHashSet;

    use fallow_types::discover::FileId;
    use fallow_types::extract::{ImportInfo, ImportedName, ReExportInfo};
    use oxc_span::Span;

    use super::super::types::{ResolvedImport, ResolvedReExport};
    use super::*;

    /// Build a minimal `ResolvedModule` with no imports or re-exports.
    fn empty_module(file_id: FileId) -> ResolvedModule {
        ResolvedModule {
            file_id,
            path: PathBuf::from(format!("/project/src/file_{}.ts", file_id.0)),
            exports: vec![].into(),
            re_exports: vec![],
            resolved_imports: vec![],
            resolved_dynamic_imports: vec![],
            resolved_dynamic_patterns: vec![],
            member_accesses: vec![].into(),
            semantic_facts: std::sync::Arc::default(),
            whole_object_uses: std::sync::Arc::default(),
            has_cjs_exports: false,
            has_angular_component_template_url: false,
            unused_import_bindings: FxHashSet::default(),
            type_referenced_import_bindings: vec![],
            value_referenced_import_bindings: vec![],
            namespace_object_aliases: vec![],
            exported_factory_returns: std::sync::Arc::default(),
            exported_factory_return_object_shapes: std::sync::Arc::default(),
            type_member_types: std::sync::Arc::default(),
            missing_export_targets: vec![],
            resolved_augmentations: Vec::new(),
            multiline_statement_spans: Box::default(),
        }
    }

    /// Build a `ResolvedImport` with the given specifier and target.
    fn make_import(source: &str, target: ResolveResult) -> ResolvedImport {
        ResolvedImport {
            info: ImportInfo::new(source.to_string(), ImportedName::Default, "x".to_string())
                .with_spans(Span::new(0, 0), Span::new(0, 0), oxc_span::Span::default()),
            target,
        }
    }

    /// Build a `ResolvedReExport` with the given specifier and target.
    fn make_re_export(source: &str, target: ResolveResult) -> ResolvedReExport {
        ResolvedReExport {
            info: ReExportInfo {
                source: source.to_string(),
                imported_name: "*".to_string(),
                exported_name: "*".to_string(),
                is_type_only: false,
                span: oxc_span::Span::default(),
                statement_span: oxc_span::Span::new(0, 0),
                source_span: oxc_span::Span::new(0, 0),
                visibility: fallow_types::extract::VisibilityTag::None,
                expected_unused_reason: None,
            },
            target,
        }
    }

    #[test]
    fn empty_modules_no_crash() {
        let mut resolved: Vec<ResolvedModule> = vec![];
        apply_specifier_upgrades(&mut resolved, &mut [], |_, _, _| false);
        assert!(resolved.is_empty());
    }

    #[test]
    fn all_internal_no_changes() {
        let mut m = empty_module(FileId(0));
        m.resolved_imports = vec![
            make_import("preact/hooks", ResolveResult::InternalModule(FileId(1))),
            make_import("preact", ResolveResult::InternalModule(FileId(2))),
        ];
        let mut resolved = vec![m];
        apply_specifier_upgrades(&mut resolved, &mut [], |_, _, _| false);

        assert!(matches!(
            resolved[0].resolved_imports[0].target,
            ResolveResult::InternalModule(FileId(1))
        ));
        assert!(matches!(
            resolved[0].resolved_imports[1].target,
            ResolveResult::InternalModule(FileId(2))
        ));
    }

    #[test]
    fn single_import_upgraded_from_npm_to_internal() {
        let mut m0 = empty_module(FileId(0));
        m0.resolved_imports = vec![make_import(
            "preact/hooks",
            ResolveResult::InternalModule(FileId(10)),
        )];

        let mut m1 = empty_module(FileId(1));
        m1.resolved_imports = vec![make_import(
            "preact/hooks",
            ResolveResult::NpmPackage("preact".to_string()),
        )];

        let mut resolved = vec![m0, m1];
        apply_specifier_upgrades(&mut resolved, &mut [], |_, _, _| false);

        assert!(matches!(
            resolved[0].resolved_imports[0].target,
            ResolveResult::InternalModule(FileId(10))
        ));
        assert!(matches!(
            resolved[1].resolved_imports[0].target,
            ResolveResult::InternalPackageModule {
                file_id: FileId(10),
                ref package_name,
            } if package_name == "preact"
        ));
    }

    #[test]
    fn re_export_specifier_upgraded() {
        let mut m0 = empty_module(FileId(0));
        m0.resolved_imports = vec![make_import(
            "preact/hooks",
            ResolveResult::InternalModule(FileId(10)),
        )];

        let mut m1 = empty_module(FileId(1));
        m1.re_exports = vec![make_re_export(
            "preact/hooks",
            ResolveResult::NpmPackage("preact".to_string()),
        )];

        let mut resolved = vec![m0, m1];
        apply_specifier_upgrades(&mut resolved, &mut [], |_, _, _| false);

        assert!(matches!(
            &resolved[1].re_exports[0].target,
            ResolveResult::InternalPackageModule {
                file_id: FileId(10),
                package_name,
            } if package_name == "preact"
        ));
    }

    #[test]
    fn multiple_imports_mixed_only_npm_upgraded() {
        let mut m0 = empty_module(FileId(0));
        m0.resolved_imports = vec![make_import(
            "preact/hooks",
            ResolveResult::InternalModule(FileId(10)),
        )];

        let mut m1 = empty_module(FileId(1));
        m1.resolved_imports = vec![
            make_import("preact/hooks", ResolveResult::InternalModule(FileId(10))),
            make_import(
                "preact/hooks",
                ResolveResult::NpmPackage("preact".to_string()),
            ),
        ];

        let mut resolved = vec![m0, m1];
        apply_specifier_upgrades(&mut resolved, &mut [], |_, _, _| false);

        assert!(matches!(
            resolved[1].resolved_imports[0].target,
            ResolveResult::InternalModule(FileId(10))
        ));
        assert!(matches!(
            &resolved[1].resolved_imports[1].target,
            ResolveResult::InternalPackageModule {
                file_id: FileId(10),
                package_name,
            } if package_name == "preact"
        ));
    }

    #[test]
    fn upgrade_map_empty_no_changes() {
        let mut m = empty_module(FileId(0));
        m.resolved_imports = vec![
            make_import("lodash", ResolveResult::NpmPackage("lodash".to_string())),
            make_import("react", ResolveResult::NpmPackage("react".to_string())),
        ];
        let mut resolved = vec![m];
        apply_specifier_upgrades(&mut resolved, &mut [], |_, _, _| false);

        assert!(matches!(
            resolved[0].resolved_imports[0].target,
            ResolveResult::NpmPackage(_)
        ));
        assert!(matches!(
            resolved[0].resolved_imports[1].target,
            ResolveResult::NpmPackage(_)
        ));
    }

    #[test]
    fn specifier_not_in_upgrade_map_unchanged() {
        let mut m0 = empty_module(FileId(0));
        m0.resolved_imports = vec![make_import(
            "preact/hooks",
            ResolveResult::InternalModule(FileId(10)),
        )];

        let mut m1 = empty_module(FileId(1));
        m1.resolved_imports = vec![make_import(
            "lodash",
            ResolveResult::NpmPackage("lodash".to_string()),
        )];

        let mut resolved = vec![m0, m1];
        apply_specifier_upgrades(&mut resolved, &mut [], |_, _, _| false);

        assert!(matches!(
            resolved[1].resolved_imports[0].target,
            ResolveResult::NpmPackage(_)
        ));
    }

    #[test]
    fn dynamic_imports_also_upgraded() {
        let mut m0 = empty_module(FileId(0));
        m0.resolved_imports = vec![make_import(
            "preact/hooks",
            ResolveResult::InternalModule(FileId(10)),
        )];

        let mut m1 = empty_module(FileId(1));
        m1.resolved_dynamic_imports = vec![make_import(
            "preact/hooks",
            ResolveResult::NpmPackage("preact".to_string()),
        )];

        let mut resolved = vec![m0, m1];
        apply_specifier_upgrades(&mut resolved, &mut [], |_, _, _| false);

        assert!(matches!(
            &resolved[1].resolved_dynamic_imports[0].target,
            ResolveResult::InternalPackageModule {
                file_id: FileId(10),
                package_name,
            } if package_name == "preact"
        ));
    }

    #[test]
    fn relative_specifier_not_treated_as_bare() {
        let mut m0 = empty_module(FileId(0));
        m0.resolved_imports = vec![make_import(
            "./utils",
            ResolveResult::InternalModule(FileId(5)),
        )];

        let mut m1 = empty_module(FileId(1));
        m1.resolved_imports = vec![make_import(
            "./utils",
            ResolveResult::NpmPackage("utils".to_string()),
        )];

        let mut resolved = vec![m0, m1];
        apply_specifier_upgrades(&mut resolved, &mut [], |_, _, _| false);

        assert!(matches!(
            resolved[1].resolved_imports[0].target,
            ResolveResult::NpmPackage(_)
        ));
    }

    #[test]
    fn first_internal_file_id_wins() {
        let mut m0 = empty_module(FileId(0));
        m0.resolved_imports = vec![make_import(
            "preact/hooks",
            ResolveResult::InternalModule(FileId(10)),
        )];

        let mut m1 = empty_module(FileId(1));
        m1.resolved_imports = vec![make_import(
            "preact/hooks",
            ResolveResult::InternalModule(FileId(20)),
        )];

        let mut m2 = empty_module(FileId(2));
        m2.resolved_imports = vec![make_import(
            "preact/hooks",
            ResolveResult::NpmPackage("preact".to_string()),
        )];

        let mut resolved = vec![m0, m1, m2];
        apply_specifier_upgrades(&mut resolved, &mut [], |_, _, _| false);

        assert!(matches!(
            &resolved[2].resolved_imports[0].target,
            ResolveResult::InternalPackageModule {
                file_id: FileId(10),
                package_name,
            } if package_name == "preact"
        ));
    }

    #[test]
    fn re_export_internal_creates_upgrade_entry() {
        let mut m0 = empty_module(FileId(0));
        m0.re_exports = vec![make_re_export(
            "preact/hooks",
            ResolveResult::InternalModule(FileId(10)),
        )];

        let mut m1 = empty_module(FileId(1));
        m1.resolved_imports = vec![make_import(
            "preact/hooks",
            ResolveResult::NpmPackage("preact".to_string()),
        )];

        let mut resolved = vec![m0, m1];
        apply_specifier_upgrades(&mut resolved, &mut [], |_, _, _| false);

        assert!(matches!(
            &resolved[1].resolved_imports[0].target,
            ResolveResult::InternalPackageModule {
                file_id: FileId(10),
                package_name,
            } if package_name == "preact"
        ));
    }

    #[test]
    fn esm_donor_preserves_commonjs_recipient_mechanism() {
        let mut esm_module = empty_module(FileId(0));
        esm_module.resolved_imports = vec![make_import(
            "shared-package",
            ResolveResult::InternalModule(FileId(10)),
        )];
        let mut commonjs_module = empty_module(FileId(1));
        commonjs_module.resolved_imports = vec![make_import(
            "shared-package",
            ResolveResult::CommonJsNpmPackage("shared-package".to_string()),
        )];

        let mut resolved = vec![esm_module, commonjs_module];
        apply_specifier_upgrades(&mut resolved, &mut [], |_, _, _| false);

        assert!(matches!(
            resolved[1].resolved_imports[0].target,
            ResolveResult::CommonJsInternalPackageModule {
                file_id: FileId(10),
                ref package_name,
            } if package_name == "shared-package"
        ));
    }

    #[test]
    fn commonjs_donor_does_not_contaminate_esm_recipient() {
        let mut commonjs_module = empty_module(FileId(0));
        commonjs_module.resolved_imports = vec![make_import(
            "shared-package",
            ResolveResult::CommonJsInternalModule(FileId(10)),
        )];
        let mut esm_module = empty_module(FileId(1));
        esm_module.resolved_imports = vec![make_import(
            "shared-package",
            ResolveResult::NpmPackage("shared-package".to_string()),
        )];

        let mut resolved = vec![commonjs_module, esm_module];
        apply_specifier_upgrades(&mut resolved, &mut [], |_, _, _| false);

        assert!(matches!(
            resolved[1].resolved_imports[0].target,
            ResolveResult::InternalPackageModule {
                file_id: FileId(10),
                ref package_name,
            } if package_name == "shared-package"
        ));
    }
}
