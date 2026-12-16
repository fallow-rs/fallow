use super::{rust_sources_under, workspace_crate_manifests, workspace_root};

#[test]
fn disk_cache_versions_stay_out_of_the_v3_range() {
    // Read private constants at their definitions so the guard needs no public API.
    let versions = [
        ("crates/extract/src/cache/types.rs", "CACHE_VERSION"),
        (
            "crates/extract/src/cache/types.rs",
            "DUPLICATION_CACHE_VERSION",
        ),
        ("crates/graph/src/cache/mod.rs", "GRAPH_CACHE_VERSION"),
        (
            "crates/cli/src/audit_cache.rs",
            "AUDIT_BASE_SNAPSHOT_CACHE_VERSION",
        ),
        (
            "crates/engine/src/programmatic/runtime/security.rs",
            "SECURITY_BASE_SNAPSHOT_CACHE_VERSION",
        ),
        ("crates/engine/src/churn.rs", "CHURN_CACHE_VERSION"),
        (
            "crates/mutation-runner/src/mutation/dry_run_cache/mod.rs",
            "FORMAT_VERSION",
        ),
        (
            "crates/mutation-runner/src/mutation/result_cache/mod.rs",
            "FORMAT_VERSION",
        ),
        ("crates/cli/src/impact.rs", "STORE_SCHEMA_VERSION"),
        ("crates/engine/src/flag_age.rs", "CACHE_VERSION"),
        (
            "crates/engine/src/repo_refs_scope.rs",
            "SCOPE_RULES_VERSION",
        ),
        (
            "crates/similar/src/similar_code/cache.rs",
            "VECTOR_CACHE_VERSION",
        ),
    ];
    // Shared on purpose. Both majors read these settings and saved history.
    let shared = [
        (
            "crates/output/src/health_vital_signs.rs",
            "SNAPSHOT_SCHEMA_VERSION",
        ),
        (
            "crates/coverage-runner/src/coverage/mod.rs",
            "SETUP_STATE_SCHEMA_VERSION",
        ),
        ("crates/connect/src/update_check.rs", "CACHE_SCHEMA_VERSION"),
        ("crates/connect/src/telemetry.rs", "CONFIG_SCHEMA_VERSION"),
        (
            "crates/connect/src/telemetry.rs",
            "TELEMETRY_SCHEMA_VERSION",
        ),
        (
            "crates/connect/src/cloud/credentials.rs",
            "CREDENTIALS_VERSION",
        ),
        (
            "crates/connect/src/license/mod.rs",
            "LICENSE_STATUS_SCHEMA_VERSION",
        ),
        (
            "crates/cli/src/walkthrough_state.rs",
            "VIEWED_STATE_VERSION",
        ),
    ];
    require_cache_inventory(&[versions.as_slice(), shared.as_slice()].concat());
    for (path, name) in versions.into_iter().chain(shared) {
        let source =
            std::fs::read_to_string(workspace_root().join(path)).expect("read cache source");
        let file = syn::parse_file(&source).expect("parse cache source");
        let version = file
            .items
            .iter()
            .find_map(|item| {
                let syn::Item::Const(item) = item else {
                    return None;
                };
                if item.ident != name {
                    return None;
                }
                let syn::Expr::Lit(expr) = item.expr.as_ref() else {
                    return None;
                };
                let syn::Lit::Int(value) = &expr.lit else {
                    return None;
                };
                value.base10_parse::<u32>().ok()
            })
            .unwrap_or_else(|| panic!("missing integer constant {path}::{name}"));
        assert_eq!(
            version >= 4000,
            versions.contains(&(path, name)),
            "{path}::{name} = {version} is in the wrong version range"
        );
    }
}

fn require_cache_inventory(listed: &[(&str, &str)]) {
    for manifest in workspace_crate_manifests() {
        let src = manifest.replace("Cargo.toml", "src");
        if !workspace_root().join(&src).is_dir() {
            continue;
        }
        for path in rust_sources_under([src.as_str()]) {
            let source =
                std::fs::read_to_string(workspace_root().join(&path)).expect("read source");
            let suffixes = [
                "CACHE_VERSION",
                "FORMAT_VERSION",
                "CACHE_SCHEMA_VERSION",
                "STORE_SCHEMA_VERSION",
            ];
            if !suffixes.iter().any(|suffix| source.contains(suffix)) {
                continue;
            }
            for item in syn::parse_file(&source).expect("parse source").items {
                let syn::Item::Const(item) = item else {
                    continue;
                };
                let name = item.ident.to_string();
                if suffixes.iter().any(|suffix| name.ends_with(suffix)) {
                    assert!(
                        listed.contains(&(path.as_str(), name.as_str())),
                        "classify {path}::{name} in the disk cache inventory"
                    );
                }
            }
        }
    }
}
