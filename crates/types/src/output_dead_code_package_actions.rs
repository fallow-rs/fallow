//! Actions for dependencies, catalogs and package overrides.

use super::*;

pub(super) fn unlisted_dependency(dep: &UnlistedDependency) -> Vec<FindingAction> {
    vec![
        FindingAction::Fix(FixAction {
            kind: FixActionType::InstallDependency,
            auto_fixable: false,
            description: "Add this package to dependencies in package.json".to_string(),
            note: Some(
                "Verify this package should be a direct dependency before adding".to_string(),
            ),
            available_in_catalogs: None,
            suggested_target: None,
        }),
        build_ignore_dependencies_suppress_action(&dep.package_name),
    ]
}

pub(super) fn unlisted_binary(binary: &UnlistedBinary) -> Vec<FindingAction> {
    let name = &binary.binary_name;
    vec![
        FindingAction::Fix(FixAction {
            kind: FixActionType::InstallDependency,
            auto_fixable: false,
            description: "Add the package that provides this binary to devDependencies"
                .to_string(),
            note: Some(
                "If the operating system or the CI image provides this binary, add it to ignoreBinaries instead"
                    .to_string(),
            ),
            available_in_catalogs: None,
            suggested_target: None,
        }),
        FindingAction::AddToConfig(AddToConfigAction {
            kind: AddToConfigKind::AddToConfig,
            auto_fixable: false,
            description: format!("Add \"{name}\" to ignoreBinaries in fallow config"),
            config_key: "ignoreBinaries".to_string(),
            value: AddToConfigValue::Scalar(name.clone()),
            value_schema: Some(
                "https://raw.githubusercontent.com/fallow-rs/fallow/main/schema.json#/properties/ignoreBinaries/items"
                    .to_string(),
            ),
        }),
    ]
}

pub(super) fn type_only_dependency(dep: &TypeOnlyDependency) -> Vec<FindingAction> {
    vec![
        FindingAction::Fix(FixAction {
            kind: FixActionType::MoveToDev,
            auto_fixable: false,
            description: "Move to devDependencies (only type imports are used)".to_string(),
            note: Some(dep.move_to_dev_note().to_string()),
            available_in_catalogs: None,
            suggested_target: None,
        }),
        build_ignore_dependencies_suppress_action(&dep.package_name),
    ]
}

pub(super) fn test_only_dependency(dep: &TestOnlyDependency) -> Vec<FindingAction> {
    vec![
        FindingAction::Fix(FixAction {
            kind: FixActionType::MoveToDev,
            auto_fixable: false,
            description: "Move to devDependencies (only test files import this)".to_string(),
            note: Some(
                "Only test files import this package so it does not need to be a production dependency"
                    .to_string(),
            ),
            available_in_catalogs: None,
            suggested_target: None,
        }),
        build_ignore_dependencies_suppress_action(&dep.package_name),
    ]
}

pub(super) fn dev_dependency_in_production(dep: &DevDependencyInProduction) -> Vec<FindingAction> {
    vec![
        FindingAction::Fix(FixAction {
            kind: FixActionType::MoveToProd,
            auto_fixable: false,
            description:
                "Move to dependencies if the deployment installs them (production code imports this)"
                    .to_string(),
            note: Some(
                "A production-only install (`pnpm install --prod`) omits devDependencies, so an import resolved at runtime breaks. A build that inlines the package into its output resolves nothing at runtime, and moving it there can instead make the deployment require an install it did not need"
                    .to_string(),
            ),
            available_in_catalogs: None,
            suggested_target: None,
        }),
        build_ignore_dependencies_suppress_action(&dep.package_name),
    ]
}

pub(super) fn unused_catalog_entry(entry: &UnusedCatalogEntry) -> Vec<FindingAction> {
    let is_editable_pnpm_source = !entry.delegated && is_pnpm_catalog_source(&entry.path);
    let auto_fixable = entry.hardcoded_consumers.is_empty() && is_editable_pnpm_source;
    let is_package_json = entry.path.file_name() == Some(std::ffi::OsStr::new("package.json"));
    let note = if is_editable_pnpm_source {
        Some(
            "If any consumer declares the same package with a hardcoded version, switch the consumer to `catalog:` before removing"
                .to_string(),
        )
    } else if is_package_json {
        Some(
            "fallow fix only edits pnpm-workspace.yaml catalog entries. Edit Bun package.json catalogs manually."
                .to_string(),
        )
    } else {
        Some(
            "fallow fix does not edit delegated pnpm catalog files. Edit this catalog manually."
                .to_string(),
        )
    };
    let mut actions = vec![FindingAction::Fix(FixAction {
        kind: FixActionType::RemoveCatalogEntry,
        auto_fixable,
        description: if is_editable_pnpm_source {
            "Remove the entry from pnpm-workspace.yaml".to_string()
        } else {
            "Remove the entry from the catalog source file manually".to_string()
        },
        note,
        available_in_catalogs: None,
        suggested_target: None,
    })];
    if is_editable_pnpm_source {
        actions.push(FindingAction::SuppressLine(SuppressLineAction {
            kind: SuppressLineKind::SuppressLine,
            auto_fixable: false,
            description: "Suppress with a YAML comment above the line".to_string(),
            comment: "# fallow-ignore-next-line unused-catalog-entry".to_string(),
            scope: None,
        }));
    }
    actions
}

pub(super) fn empty_catalog_group(group: &EmptyCatalogGroup) -> Vec<FindingAction> {
    let auto_fixable = !group.delegated && is_pnpm_catalog_source(&group.path);
    let is_package_json = group.path.file_name() == Some(std::ffi::OsStr::new("package.json"));
    let mut actions = vec![FindingAction::Fix(FixAction {
        kind: FixActionType::RemoveEmptyCatalogGroup,
        auto_fixable,
        description: if auto_fixable {
            "Remove the empty named catalog group from pnpm-workspace.yaml".to_string()
        } else {
            "Remove the empty named catalog group from the catalog source file manually".to_string()
        },
        note: Some(if auto_fixable {
            "Only named groups under `catalogs:` are flagged; the top-level `catalog:` hook is intentionally ignored"
                .to_string()
        } else if is_package_json {
            "fallow fix only edits pnpm-workspace.yaml catalog groups. Edit Bun package.json catalogs manually."
                .to_string()
        } else {
            "fallow fix does not edit delegated pnpm catalog files. Edit this catalog manually."
                .to_string()
        }),
        available_in_catalogs: None,
        suggested_target: None,
    })];
    if auto_fixable {
        actions.push(FindingAction::SuppressLine(SuppressLineAction {
            kind: SuppressLineKind::SuppressLine,
            auto_fixable: false,
            description: "Suppress with a YAML comment above the line".to_string(),
            comment: "# fallow-ignore-next-line empty-catalog-group".to_string(),
            scope: None,
        }));
    }
    actions
}

pub(super) fn unresolved_catalog_reference(
    reference: &UnresolvedCatalogReference,
) -> Vec<FindingAction> {
    // Normalize separators to forward slashes so the
    // `ignoreCatalogReferences.consumer` action value is portable when
    // pasted into a Windows-authored config. See
    // `build_duplicate_exports_ignore_rules` for the same pattern.
    let consumer_path = reference.path.to_string_lossy().replace('\\', "/");
    let primary = catalog_reference_primary_action(reference);
    let fallback = remove_catalog_reference_action();
    let suppress = suppress_catalog_reference_action(reference, consumer_path);
    vec![primary, fallback, suppress]
}

pub(super) fn unused_dependency_override(entry: &UnusedDependencyOverride) -> Vec<FindingAction> {
    let mut actions: Vec<FindingAction> = Vec::with_capacity(2);
    actions.push(FindingAction::Fix(FixAction {
        kind: FixActionType::RemoveDependencyOverride,
        auto_fixable: false,
        description: "Remove the package-manager override entry from its declaration source"
            .to_string(),
        note: Some(
            "Conservative static check; verify against the active package manager's frozen-lockfile install before removing in case the override targets a transitive dependency (CVE-fix pattern)"
                .to_string(),
        ),
        available_in_catalogs: None,
        suggested_target: None,
    }));

    if let Some(suppress) = build_ignore_dependency_overrides_suppress(
        Some(&entry.target_package),
        &entry.raw_key,
        entry.source,
    ) {
        actions.push(suppress);
    }
    actions
}

pub(super) fn misconfigured_dependency_override(
    entry: &MisconfiguredDependencyOverride,
) -> Vec<FindingAction> {
    let mut actions: Vec<FindingAction> = Vec::with_capacity(2);
    actions.push(FindingAction::Fix(FixAction {
        kind: FixActionType::FixDependencyOverride,
        auto_fixable: false,
        description:
            "Fix the package-manager override key or value: invalid entries are rejected or ignored"
                .to_string(),
        note: Some(
            "Common shapes: bare `pkg`, scoped `@scope/pkg`, version-selector `pkg@<2`, parent-chain `parent>child`. Valid values include semver ranges, `-` (removal), `$ref` (self-ref), and `npm:alias@^1`."
                .to_string(),
        ),
        available_in_catalogs: None,
        suggested_target: None,
    }));

    if let Some(suppress) = build_ignore_dependency_overrides_suppress(
        entry.target_package.as_deref(),
        &entry.raw_key,
        entry.source,
    ) {
        actions.push(suppress);
    }
    actions
}

fn catalog_reference_primary_action(reference: &UnresolvedCatalogReference) -> FindingAction {
    if reference.available_in_catalogs.is_empty() {
        return FindingAction::Fix(FixAction {
            kind: FixActionType::AddCatalogEntry,
            auto_fixable: false,
            description: format!(
                "Add `{}` to the `{}` catalog in pnpm-workspace.yaml",
                reference.entry_name, reference.catalog_name
            ),
            note: Some(
                "Pin a version that satisfies the consumer's import; no other catalog declares this package today"
                    .to_string(),
            ),
            available_in_catalogs: None,
            suggested_target: None,
        });
    }

    let available = reference.available_in_catalogs.clone();
    let suggested_target = (available.len() == 1).then(|| available[0].clone());
    FindingAction::Fix(FixAction {
        kind: FixActionType::UpdateCatalogReference,
        auto_fixable: false,
        description: format!(
            "Switch the reference from `catalog:{}` to a catalog that declares `{}`",
            reference.catalog_name, reference.entry_name
        ),
        note: None,
        available_in_catalogs: Some(available),
        suggested_target,
    })
}

fn remove_catalog_reference_action() -> FindingAction {
    FindingAction::Fix(FixAction {
        kind: FixActionType::RemoveCatalogReference,
        auto_fixable: false,
        description: "Remove the catalog reference and pin a hardcoded version in its place"
            .to_string(),
        note: Some(
            "Use only when neither another catalog declares the package nor the named catalog should grow to include it"
                .to_string(),
        ),
        available_in_catalogs: None,
        suggested_target: None,
    })
}

fn suppress_catalog_reference_action(
    reference: &UnresolvedCatalogReference,
    consumer_path: String,
) -> FindingAction {
    let mut suppress_value = serde_json::Map::new();
    suppress_value.insert(
        "package".to_string(),
        serde_json::Value::String(reference.entry_name.clone()),
    );
    suppress_value.insert(
        "catalog".to_string(),
        serde_json::Value::String(reference.catalog_name.clone()),
    );
    suppress_value.insert(
        "consumer".to_string(),
        serde_json::Value::String(consumer_path),
    );
    FindingAction::AddToConfig(AddToConfigAction {
        kind: AddToConfigKind::AddToConfig,
        auto_fixable: false,
        description: "Suppress this reference via ignoreCatalogReferences in fallow config (use when the catalog edit is intentionally landing in a separate PR or the package is a placeholder).".to_string(),
        config_key: "ignoreCatalogReferences".to_string(),
        value: AddToConfigValue::RuleObject(suppress_value),
        value_schema: Some(IGNORE_CATALOG_REFERENCES_VALUE_SCHEMA.to_string()),
    })
}

/// Shared `add-to-config` `ignoreDependencyOverrides` builder for the two
/// override findings. Returns `None` when no non-empty package name is
/// available; the config parser silently drops entries with an empty
/// `package` field, so emitting one would be a no-op that misleads agents.
fn build_ignore_dependency_overrides_suppress(
    target_package: Option<&str>,
    raw_key: &str,
    source: DependencyOverrideSource,
) -> Option<FindingAction> {
    let package = target_package
        .filter(|s| !s.is_empty())
        .or_else(|| Some(raw_key).filter(|s| !s.is_empty()))?
        .to_string();
    let mut value = serde_json::Map::new();
    value.insert("package".to_string(), serde_json::Value::String(package));
    value.insert(
        "source".to_string(),
        serde_json::Value::String(source.as_label().to_string()),
    );
    Some(FindingAction::AddToConfig(AddToConfigAction {
        kind: AddToConfigKind::AddToConfig,
        auto_fixable: false,
        description: "Suppress this override finding via ignoreDependencyOverrides in fallow config (use for CVE-fix overrides that target a purely-transitive package).".to_string(),
        config_key: "ignoreDependencyOverrides".to_string(),
        value: AddToConfigValue::RuleObject(value),
        value_schema: Some(IGNORE_DEPENDENCY_OVERRIDES_VALUE_SCHEMA.to_string()),
    }))
}
