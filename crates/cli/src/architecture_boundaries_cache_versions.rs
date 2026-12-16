use super::workspace_root;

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
    // Shared on purpose. Both majors read user decisions from these files.
    let shared = [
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
