use super::*;

#[test]
fn list_surfaces_reuse_session_discovery() {
    for source_path in [
        "crates/cli/src/list.rs",
        "crates/engine/src/programmatic/list_runtime.rs",
    ] {
        let source = read_source_without_line_comments(source_path).expect("read source");
        assert!(
            source.contains("AnalysisSession::from_") || source.contains("open_session("),
            "{source_path} must open an AnalysisSession before collecting discovered files"
        );
        assert!(
            !source.contains("discover_files_with_plugin_scopes"),
            "{source_path} must reuse AnalysisSession discovery instead of direct discovery"
        );
        if source_path == "crates/cli/src/list.rs" {
            assert!(
                source.contains("session.workspaces()")
                    && source.contains("session.workspace_diagnostics()"),
                "{source_path} must reuse AnalysisSession workspace metadata when a session already exists"
            );
        }
    }
}

#[test]
fn list_surfaces_delegate_inventory_composition_to_engine() {
    for source_path in [
        "crates/cli/src/list.rs",
        "crates/engine/src/programmatic/list_runtime.rs",
    ] {
        let source = read_source_without_line_comments(source_path).expect("read source");
        assert!(
            source.contains(if source_path.starts_with("crates/engine/") {
                "crate::list_inventory"
            } else {
                "fallow_engine::list_inventory"
            }),
            "{source_path} must use engine-owned list inventory helpers"
        );
        for forbidden in [
            "discover_entry_points(",
            "discover_workspace_entry_points(",
            "discover_plugin_entry_points(",
            "PluginRegistry::new",
            "PackageJson::load",
            "merge_active_plugins_from",
        ] {
            assert!(
                !source.contains(forbidden),
                "{source_path} must not own list inventory composition helper `{forbidden}`"
            );
        }
    }
}

#[test]
fn coverage_inventory_reuses_session_discovery() {
    let source = read_source_without_line_comments(
        "crates/coverage-runner/src/coverage/upload_inventory/mod.rs",
    )
    .expect("read coverage upload inventory");
    assert!(
        source.contains(".open_session()"),
        "coverage upload-inventory must open one AnalysisSession for inventory discovery"
    );
    // Whitespace-collapsed so the assertion pins the parameter, not the line
    // wrapping rustfmt happens to choose for the signature.
    let collapsed = source.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        collapsed.contains("fn collect_inventory( session: &AnalysisSession"),
        "coverage inventory collection must receive the shared AnalysisSession"
    );
    assert!(
        collapsed.contains("fn collect_graph_context( session: &AnalysisSession"),
        "caller-edge and route collection must reuse the inventory AnalysisSession"
    );
    assert!(
        !source.contains("discover_files_with_plugin_scopes"),
        "coverage upload-inventory must reuse AnalysisSession discovery instead of direct discovery"
    );
}

#[test]
fn decision_surface_reuses_session_workspace_metadata() {
    let source = read_source_without_line_comments(
        "crates/engine/src/programmatic/runtime/decision_surface.rs",
    )
    .expect("read decision surface runtime");
    assert!(
        source.contains("session.workspaces()"),
        "decision surface must reuse workspace metadata captured by AnalysisSession"
    );
    assert!(
        !source.contains("discover_workspaces("),
        "decision surface must not rediscover workspaces after building an AnalysisSession"
    );
    assert!(
        !source.contains("PackageJson::load"),
        "decision surface must not own root package metadata reads after building an AnalysisSession"
    );

    let review_deltas =
        read_source_without_line_comments("crates/engine/src/programmatic/review_deltas.rs")
            .expect("read deltas");
    assert!(
        review_deltas.contains("crate::project_analysis::public_export_keys_for_graph"),
        "review deltas must use engine-owned public API graph policy"
    );
    assert!(
        !review_deltas.contains("fallow_config::PackageJson"),
        "review deltas must not own package metadata policy"
    );

    let audit = read_source_without_line_comments("crates/cli/src/audit.rs").expect("read audit");
    let deltas = read_source_without_line_comments("crates/cli/src/audit_review_deltas.rs");
    assert!(
        deltas.is_ok_and(|s| s.contains("keys_for(graph, &check.config, &check.workspaces, root)")),
        "audit brief must route public API key selection through review deltas"
    );
    assert!(
        !audit.contains("PackageJson::load"),
        "audit brief must not own public API package metadata reads"
    );
}

#[test]
fn project_info_reuses_session_workspace_metadata() {
    let source =
        read_source_without_line_comments("crates/engine/src/programmatic/list_runtime.rs")
            .expect("read list runtime");
    assert!(
        source.contains("let workspaces = session.workspaces();"),
        "project info must read workspace metadata from the shared AnalysisSession"
    );
    assert!(
        !source.contains("discover_workspaces(")
            && !source.contains("discover_workspaces_with_diagnostics("),
        "project info must not rediscover workspaces after building an AnalysisSession"
    );
}

#[test]
fn session_backed_api_runtimes_defer_workspace_scope_to_session() {
    for source_path in [
        "crates/engine/src/programmatic/runtime/combined.rs",
        "crates/engine/src/programmatic/runtime/dead_code.rs",
        "crates/engine/src/programmatic/runtime/duplication.rs",
        "crates/engine/src/programmatic/runtime/feature_flags.rs",
        "crates/engine/src/programmatic/runtime/decision_surface.rs",
    ] {
        let source = read_source_without_line_comments(source_path).expect("read runtime source");
        assert!(
            source.contains("resolve_programmatic_analysis_context"),
            "{source_path} must defer workspace scope until an AnalysisSession has workspace metadata"
        );
    }

    for source_path in [
        "crates/engine/src/programmatic/runtime/dead_code.rs",
        "crates/engine/src/programmatic/runtime/duplication.rs",
        "crates/engine/src/programmatic/runtime/feature_flags.rs",
        "crates/engine/src/programmatic/runtime/decision_surface.rs",
        "crates/engine/src/programmatic/runtime/mod.rs",
    ] {
        let source = read_source_without_line_comments(source_path).expect("read runtime source");
        assert!(
            source.contains("workspace_roots_for_session("),
            "{source_path} must resolve workspace filters from session.workspaces()"
        );
        assert!(
            !source.contains("resolved.workspace_roots.as_ref()"),
            "{source_path} must not apply eager workspace roots in session-backed analysis"
        );
    }
}

#[test]
fn session_backed_api_next_steps_reuse_session_workspaces() {
    let dead_code =
        read_source_without_line_comments("crates/engine/src/programmatic/runtime/dead_code.rs")
            .expect("read dead-code runtime source");
    assert!(
        dead_code.contains("default_workspace_ref_for_workspaces(root, session.workspaces())"),
        "dead-code next steps must reuse AnalysisSession workspace metadata"
    );
    assert!(
        !dead_code.contains("default_workspace_ref(root)"),
        "dead-code next steps must not rediscover workspaces after building an AnalysisSession"
    );

    let combined =
        read_source_without_line_comments("crates/engine/src/programmatic/runtime/combined.rs")
            .expect("read combined runtime source");
    assert!(
        combined.contains("workspaces: session.as_ref().map(|s| s.workspaces().to_vec())")
            && combined.contains("default_workspace_ref_for_workspaces(root, workspaces)"),
        "combined next steps must carry session workspace metadata into shared-session output"
    );
}

#[test]
fn routing_self_identity_probe_routes_through_engine() {
    let source_path = "crates/engine/src/programmatic/routing.rs";
    let source = read_source_without_line_comments(source_path).expect("read routing source");
    assert!(
        source.contains("crate::repo_refs::current_user_identities"),
        "routing must use engine-owned git identity probing"
    );
    for forbidden in [
        "Command::new(\"git\")",
        "std::process::Command::new(\"git\")",
        "fn current_user_identities",
        "user.email",
        "user.name",
    ] {
        assert!(
            !source.contains(forbidden),
            "{source_path} must not own git identity probing helper `{forbidden}`"
        );
    }
}
