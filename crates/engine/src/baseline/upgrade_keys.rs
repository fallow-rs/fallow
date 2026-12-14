//! Convert only legacy keys that contain all parts of a dc1 identity.

use fallow_types::identity::{IdentityPaths, dead_code_canonical_key};
use std::path::Path;

const PATH_NAMES: &[(&str, &str)] = &[
    ("unused_exports", "unused-export"),
    ("unused_types", "unused-type"),
    ("deprecated_exports_in_use", "deprecated-export-in-use"),
    ("invalid_client_exports", "invalid-client-export"),
    ("unresolved_imports", "unresolved-import"),
    ("unprovided_injects", "unprovided-inject"),
    ("unrendered_components", "unrendered-component"),
    ("unused_server_actions", "unused-server-action"),
    ("unused_load_data_keys", "unused-load-data-key"),
    ("route_collisions", "route-collision"),
    (
        "dynamic_segment_name_conflicts",
        "dynamic-segment-name-conflict",
    ),
    ("boundary_call_violations", "boundary-call-violation"),
];

const PACKAGES: &[(&str, &str)] = &[
    ("unused_dependencies", "unused-dependency"),
    ("unused_dev_dependencies", "unused-dev-dependency"),
    ("unused_optional_dependencies", "unused-optional-dependency"),
    ("type_only_dependencies", "type-only-dependency"),
    ("test_only_dependencies", "test-only-dependency"),
    (
        "dev_dependencies_in_production",
        "dev-dependency-in-production",
    ),
];

const MEMBERS: &[(&str, &str)] = &[
    ("unused_enum_members", "unused-enum-member"),
    ("unused_class_members", "unused-class-member"),
    ("unused_namespace_members", "unused-namespace-member"),
    (
        "unused_protected_class_members",
        "unused-protected-class-member",
    ),
    ("unused_store_members", "unused-store-member"),
];

fn rule_token<'a>(rules: &[(&str, &'a str)], category: &str) -> Option<&'a str> {
    rules
        .iter()
        .find_map(|&(field, rule)| (field == category).then_some(rule))
}

/// The canonical key of a legacy dead-code baseline key, when the legacy form
/// holds every part of the canonical key and no line.
pub(super) fn canonical_from_legacy(category: &str, key: &str) -> Option<String> {
    let paths = IdentityPaths::new(Path::new(""));
    let path = |value: &str| paths.key(Path::new(value));
    let set = |values: &[&str]| paths.set(values.iter().map(Path::new));
    let canonical = |rule: &str, parts: &[String]| {
        let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
        Some(dead_code_canonical_key(rule, &parts))
    };
    if let Some(rule) = rule_token(PATH_NAMES, category) {
        let (file, name) = key.split_once(':')?;
        if name.contains(':') {
            return None;
        }
        return canonical(rule, &[path(file), name.to_owned()]);
    }
    if let Some(rule) = rule_token(PACKAGES, category) {
        let (manifest, package) = key.rsplit_once(':')?;
        if !manifest.ends_with("package.json") {
            return None;
        }
        return canonical(rule, &[path(manifest), package.to_owned()]);
    }
    if let Some(rule) = rule_token(MEMBERS, category) {
        let (file, member) = key.split_once(':')?;
        let (parent, name) = member.split_once('.')?;
        return canonical(rule, &[path(file), parent.to_owned(), name.to_owned()]);
    }
    match category {
        "unused_files" => canonical("unused-file", &[path(key)]),
        "boundary_coverage_violations" => canonical("boundary-coverage", &[path(key)]),
        "unlisted_dependencies" => canonical("unlisted-dependency", &[key.to_owned()]),
        "private_type_leaks" => {
            let (file, rest) = key.split_once(':')?;
            let (export, leaked) = rest.split_once("->")?;
            canonical(
                "private-type-leak",
                &[path(file), export.to_owned(), leaked.to_owned()],
            )
        }
        "duplicate_exports" => {
            let mut parts = key.split('|');
            let name = parts.next()?.to_owned();
            let files: Vec<&str> = parts.collect();
            if files.is_empty() {
                return None;
            }
            canonical("duplicate-export", &[name, set(&files)])
        }
        "circular_dependencies" => {
            let files: Vec<&str> = key.split("->").collect();
            canonical("circular-dependency", &[set(&files)])
        }
        "re_export_cycles" => {
            let (kind, rest) = key.split_once(':')?;
            let files: Vec<&str> = rest.split("<->").collect();
            canonical("re-export-cycle", &[kind.to_owned(), set(&files)])
        }
        "boundary_violations" => {
            let (from, to) = key.split_once("->")?;
            canonical("boundary-violation", &[path(from), path(to)])
        }
        "unused_dependency_overrides" => {
            let (source, raw_key) = key.split_once(':')?;
            canonical(
                "unused-dependency-override",
                &[source.to_owned(), raw_key.to_owned()],
            )
        }
        "misconfigured_dependency_overrides" => {
            let (source, raw_key) = key.split_once(':')?;
            canonical(
                "misconfigured-dependency-override",
                &[source.to_owned(), raw_key.to_owned()],
            )
        }
        // Keys with a line (stale suppressions, misplaced directives, catalog
        // references), keys without the path or component name of the
        // canonical key (catalog entries and groups, component contracts),
        // keys whose parts cannot be split safely (policy violations) and
        // keys whose canonical key has fewer parts (client and server barrels)
        // have no translation.
        _ => None,
    }
}
