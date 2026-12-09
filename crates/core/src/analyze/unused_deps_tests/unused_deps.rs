use super::helpers::*;

#[test]
fn unused_dep_flagged_when_never_imported() {
    let (graph, _) = build_graph_with_npm_imports(&[("react", false)]);
    let pkg = make_pkg(&["react", "lodash"], &[], &[]);
    let config = test_config(PathBuf::from("/project"));

    let (unused, unused_dev, unused_optional) =
        find_unused_dependencies(&graph, &pkg, &config, None, &[]);

    assert!(
        unused.iter().any(|d| d.package_name == "lodash"),
        "lodash is never imported and should be flagged"
    );
    assert!(
        !unused.iter().any(|d| d.package_name == "react"),
        "react is imported and should NOT be flagged"
    );
    assert!(unused_dev.is_empty());
    assert!(unused_optional.is_empty());
}

#[test]
fn known_tooling_dev_deps_credit_libraries_and_referenced_cli_tools() {
    let (graph, _) = build_graph_with_npm_imports(&[]);
    let pkg = make_pkg(&[], &["jsdom", "sass", "jest", "vitest"], &[]);
    let config = test_config(PathBuf::from("/project"));

    let (unused, unused_dev, _) = find_unused_dependencies(&graph, &pkg, &config, None, &[]);
    assert!(unused.is_empty());
    let mut names: Vec<&str> = unused_dev.iter().map(|d| d.package_name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        vec!["jest", "vitest"],
        "catalogue libraries keep their credit, command-line tools need a reference"
    );

    let mut plugin_result = AggregatedPluginResult::default();
    plugin_result
        .script_used_packages
        .extend(["jest".to_string(), "vitest".to_string()]);
    let (_, unused_dev, _) =
        find_unused_dependencies(&graph, &pkg, &config, Some(&plugin_result), &[]);
    assert!(
        unused_dev.is_empty(),
        "a script reference credits the command-line tools, found: {unused_dev:?}"
    );
}

#[test]
fn unused_dev_dep_non_tooling_is_flagged() {
    let (graph, _) = build_graph_with_npm_imports(&[]);
    let pkg = make_pkg(&[], &["my-custom-lib"], &[]);
    let config = test_config(PathBuf::from("/project"));

    let (_, unused_dev, _) = find_unused_dependencies(&graph, &pkg, &config, None, &[]);

    assert!(
        unused_dev.iter().any(|d| d.package_name == "my-custom-lib"),
        "non-tooling dev dep should be flagged as unused"
    );
}

#[test]
fn unused_optional_dep_flagged_when_never_imported() {
    let (graph, _) = build_graph_with_npm_imports(&[]);
    let pkg = make_pkg(&[], &[], &["sharp"]);
    let config = test_config(PathBuf::from("/project"));

    let (_, _, unused_optional) = find_unused_dependencies(&graph, &pkg, &config, None, &[]);

    assert!(
        unused_optional.iter().any(|d| d.package_name == "sharp"),
        "unused optional dep should be flagged"
    );
}

#[test]
fn implicit_deps_not_flagged_as_unused() {
    let (graph, _) = build_graph_with_npm_imports(&[]);
    let pkg = make_pkg(&["react-dom", "@types/node"], &[], &[]);
    let config = test_config(PathBuf::from("/project"));

    let (unused, _, _) = find_unused_dependencies(&graph, &pkg, &config, None, &[]);

    assert!(
        !unused.iter().any(|d| d.package_name == "react-dom"),
        "react-dom is implicit and should not be flagged"
    );
    assert!(
        !unused.iter().any(|d| d.package_name == "@types/node"),
        "@types/node is implicit and should not be flagged"
    );
}

#[test]
fn unused_workspace_package_names_are_flagged() {
    let (graph, _) = build_graph_with_npm_imports(&[]);
    let pkg = make_pkg(&["@myorg/shared"], &[], &[]);
    let config = test_config(PathBuf::from("/project"));

    let workspaces = vec![WorkspaceInfo {
        root: PathBuf::from("/project/packages/shared"),
        name: "@myorg/shared".to_string(),
        is_internal_dependency: false,
    }];

    let (unused, _, _) = find_unused_dependencies(&graph, &pkg, &config, None, &workspaces);

    assert!(
        unused.iter().any(|d| d.package_name == "@myorg/shared"),
        "declared workspace package dependency should be flagged when unused"
    );
}

#[test]
fn ignore_dependencies_config_filters_deps() {
    let (graph, _) = build_graph_with_npm_imports(&[]);
    let pkg = make_pkg(&["my-internal-pkg"], &[], &[]);

    let config = FallowConfig {
        ignore_dependencies: vec!["my-internal-pkg".to_string()],
        ignore_command_entries: vec![],
        ignore_unresolved_imports: vec![],
        ..Default::default()
    }
    .resolve(
        PathBuf::from("/project"),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );

    let (unused, _, _) = find_unused_dependencies(&graph, &pkg, &config, None, &[]);

    assert!(
        !unused.iter().any(|d| d.package_name == "my-internal-pkg"),
        "deps in ignoreDependencies should not be flagged"
    );
}

#[test]
fn ignore_dependencies_glob_filters_every_package_in_scope() {
    let (graph, _) = build_graph_with_npm_imports(&[]);
    let pkg = make_pkg(
        &["@acme/lib", "@acme/ui", "left-pad"],
        &["@acme/tooling"],
        &[],
    );

    let config = FallowConfig {
        ignore_dependencies: vec!["@acme/*".to_string(), "@typo/*".to_string()],
        ..Default::default()
    }
    .resolve(
        PathBuf::from("/project"),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );

    let (unused, unused_dev, _) = find_unused_dependencies(&graph, &pkg, &config, None, &[]);

    let names: Vec<&str> = unused
        .iter()
        .chain(&unused_dev)
        .map(|d| d.package_name.as_str())
        .collect();
    assert_eq!(
        names,
        vec!["left-pad"],
        "only the unscoped package stays flagged"
    );
    assert_eq!(
        config.ignore_dependencies.unmatched_globs(),
        vec!["@typo/*"],
        "a glob that matches no declared dependency is reported"
    );
}

#[test]
fn plugin_referenced_deps_not_flagged() {
    let (graph, _) = build_graph_with_npm_imports(&[]);
    let pkg = make_pkg(&["tailwindcss"], &[], &[]);
    let config = test_config(PathBuf::from("/project"));

    let mut plugin_result = AggregatedPluginResult::default();
    plugin_result
        .referenced_dependencies
        .push("tailwindcss".to_string());

    let (unused, _, _) = find_unused_dependencies(&graph, &pkg, &config, Some(&plugin_result), &[]);

    assert!(
        !unused.iter().any(|d| d.package_name == "tailwindcss"),
        "plugin-referenced deps should not be flagged"
    );
}

#[test]
fn plugin_tooling_deps_not_flagged() {
    let (graph, _) = build_graph_with_npm_imports(&[]);
    let pkg = make_pkg(&["my-framework-runtime"], &[], &[]);
    let config = test_config(PathBuf::from("/project"));

    let mut plugin_result = AggregatedPluginResult::default();
    plugin_result
        .tooling_dependencies
        .push("my-framework-runtime".to_string());

    let (unused, _, _) = find_unused_dependencies(&graph, &pkg, &config, Some(&plugin_result), &[]);

    assert!(
        !unused
            .iter()
            .any(|d| d.package_name == "my-framework-runtime"),
        "plugin tooling deps should not be flagged"
    );
}

#[test]
fn script_used_packages_not_flagged() {
    let (graph, _) = build_graph_with_npm_imports(&[]);
    let pkg = make_pkg(&["concurrently"], &[], &[]);
    let config = test_config(PathBuf::from("/project"));

    let mut plugin_result = AggregatedPluginResult::default();
    plugin_result
        .script_used_packages
        .insert("concurrently".to_string());

    let (unused, _, _) = find_unused_dependencies(&graph, &pkg, &config, Some(&plugin_result), &[]);

    assert!(
        !unused.iter().any(|d| d.package_name == "concurrently"),
        "packages used in scripts should not be flagged"
    );
}

#[test]
fn peer_dependency_of_used_package_not_flagged() {
    let tmp = tempfile::tempdir().expect("create temp dir");
    let root = tmp.path();
    std::fs::create_dir_all(root.join("node_modules/react-dom")).expect("create react-dom dir");
    std::fs::write(
        root.join("node_modules/react-dom/package.json"),
        r#"{"name":"react-dom","peerDependencies":{"react":"^18.0.0"}}"#,
    )
    .expect("write react-dom package");

    let (graph, _) = build_graph_with_npm_imports(&[("react-dom", false)]);
    let pkg = make_pkg(&["react", "react-dom"], &[], &[]);
    let config = test_config(root.to_path_buf());

    let (unused, _, _) = find_unused_dependencies(&graph, &pkg, &config, None, &[]);

    assert!(
        !unused.iter().any(|d| d.package_name == "react"),
        "react is a peer dependency of used react-dom and should not be flagged: {unused:?}"
    );
}

#[test]
fn peer_dependency_of_parent_installed_package_not_flagged() {
    let tmp = tempfile::tempdir().expect("create temp dir");
    let root = tmp.path().join("monorepo/packages/app");
    let parent = tmp.path().join("monorepo");
    std::fs::create_dir_all(parent.join("node_modules/react-dom"))
        .expect("create parent react-dom dir");
    std::fs::write(
        parent.join("node_modules/react-dom/package.json"),
        r#"{"name":"react-dom","peerDependencies":{"react":"^18.0.0"}}"#,
    )
    .expect("write parent react-dom package");
    // The root manifest of the workspace lists the app, so the installed
    // packages of the workspace root are in the scope of the app.
    std::fs::create_dir_all(&root).expect("create app dir");
    std::fs::write(
        parent.join("package.json"),
        r#"{"private":true,"workspaces":["packages/*"]}"#,
    )
    .expect("write workspace root package");

    let (graph, _) = build_graph_with_npm_imports(&[("react-dom", false)]);
    let pkg = make_pkg(&["react", "react-dom"], &[], &[]);
    let config = test_config(root);

    let (unused, _, _) = find_unused_dependencies(&graph, &pkg, &config, None, &[]);

    assert!(
        !unused.iter().any(|d| d.package_name == "react"),
        "react is a peer dependency of hoisted react-dom and should not be flagged: {unused:?}"
    );
}

#[test]
fn recursive_peer_dependencies_of_used_package_not_flagged() {
    let tmp = tempfile::tempdir().expect("create temp dir");
    let root = tmp.path();
    std::fs::create_dir_all(root.join("node_modules/plugin-a")).expect("create plugin-a dir");
    std::fs::create_dir_all(root.join("node_modules/plugin-b")).expect("create plugin-b dir");
    std::fs::write(
        root.join("node_modules/plugin-a/package.json"),
        r#"{"name":"plugin-a","peerDependencies":{"plugin-b":"^1.0.0"}}"#,
    )
    .expect("write plugin-a package");
    std::fs::write(
        root.join("node_modules/plugin-b/package.json"),
        r#"{"name":"plugin-b","peerDependencies":{"react":"^18.0.0"}}"#,
    )
    .expect("write plugin-b package");

    let (graph, _) = build_graph_with_npm_imports(&[("plugin-a", false)]);
    let pkg = make_pkg(&["plugin-a", "plugin-b", "react"], &[], &[]);
    let config = test_config(root.to_path_buf());

    let (unused, _, _) = find_unused_dependencies(&graph, &pkg, &config, None, &[]);
    let unused_names: Vec<&str> = unused.iter().map(|dep| dep.package_name.as_str()).collect();

    assert!(
        !unused_names.contains(&"plugin-b") && !unused_names.contains(&"react"),
        "recursive peer deps should be credited from used plugin-a, got: {unused_names:?}"
    );
}

#[test]
fn optional_peer_dependency_of_used_package_not_flagged() {
    let tmp = tempfile::tempdir().expect("create temp dir");
    let root = tmp.path();
    for (name, peer) in [
        ("plugin-a", "optional-peer"),
        ("unused-plugin", "peer-of-unused"),
    ] {
        std::fs::create_dir_all(root.join("node_modules").join(name)).expect("create package dir");
        std::fs::write(
            root.join("node_modules").join(name).join("package.json"),
            format!(
                r#"{{
  "name": "{name}",
  "peerDependencies": {{"{peer}": "^1.0.0"}},
  "peerDependenciesMeta": {{"{peer}": {{"optional": true}}}}
}}"#
            ),
        )
        .expect("write package");
    }

    let (graph, _) = build_graph_with_npm_imports(&[("plugin-a", false)]);
    let pkg = make_pkg(
        &[
            "plugin-a",
            "optional-peer",
            "unused-plugin",
            "peer-of-unused",
        ],
        &[],
        &[],
    );
    let config = test_config(root.to_path_buf());

    let (unused, _, _) = find_unused_dependencies(&graph, &pkg, &config, None, &[]);
    let mut unused_names: Vec<&str> = unused.iter().map(|dep| dep.package_name.as_str()).collect();
    unused_names.sort_unstable();

    assert_eq!(
        unused_names,
        vec!["peer-of-unused", "unused-plugin"],
        "an optional peer of a used package is credited; one of an unused package is not"
    );
}

/// An optional peer that the manifest does not list is not turned on, so it
/// does not pass credit on to its own peers, required or optional. A listed
/// optional peer does.
#[test]
fn unlisted_optional_peer_does_not_credit_its_own_peers() {
    let tmp = tempfile::tempdir().expect("create temp dir");
    let root = tmp.path();
    for (name, manifest) in [
        (
            "host",
            r#"{"name":"host","peerDependencies":{"unlisted-mid":"^1","listed-mid":"^1"},
"peerDependenciesMeta":{"unlisted-mid":{"optional":true},"listed-mid":{"optional":true}}}"#,
        ),
        (
            "unlisted-mid",
            r#"{"name":"unlisted-mid","peerDependencies":{"leaf-a":"^1","leaf-b":"^1"},
"peerDependenciesMeta":{"leaf-a":{"optional":true}}}"#,
        ),
        (
            "listed-mid",
            r#"{"name":"listed-mid","peerDependencies":{"leaf-c":"^1"},
"peerDependenciesMeta":{"leaf-c":{"optional":true}}}"#,
        ),
    ] {
        std::fs::create_dir_all(root.join("node_modules").join(name)).expect("create package dir");
        std::fs::write(
            root.join("node_modules").join(name).join("package.json"),
            manifest,
        )
        .expect("write package");
    }

    let (graph, _) = build_graph_with_npm_imports(&[("host", false)]);
    let pkg = make_pkg(
        &["host", "listed-mid", "leaf-a", "leaf-b", "leaf-c"],
        &[],
        &[],
    );
    let config = test_config(root.to_path_buf());

    let (unused, _, _) = find_unused_dependencies(&graph, &pkg, &config, None, &[]);
    let mut unused_names: Vec<&str> = unused.iter().map(|dep| dep.package_name.as_str()).collect();
    unused_names.sort_unstable();

    assert_eq!(unused_names, vec!["leaf-a", "leaf-b"]);
}

/// The root check credits a root package through an optional peer that only
/// a workspace manifest lists. The workspace turns the optional peer on for
/// the shared install, so the root closure follows it.
#[test]
fn optional_peer_listed_by_workspace_credits_root_peer() {
    let tmp = tempfile::tempdir().expect("create temp dir");
    let root = tmp.path();
    for (name, manifest) in [
        (
            "host",
            r#"{"name":"host","peerDependencies":{"mid":"^1"},
"peerDependenciesMeta":{"mid":{"optional":true}}}"#,
        ),
        ("mid", r#"{"name":"mid","peerDependencies":{"leaf":"^1"}}"#),
    ] {
        std::fs::create_dir_all(root.join("node_modules").join(name)).expect("create package dir");
        std::fs::write(
            root.join("node_modules").join(name).join("package.json"),
            manifest,
        )
        .expect("write package");
    }
    let ws_root = root.join("packages").join("app");
    std::fs::create_dir_all(&ws_root).expect("create workspace dir");
    std::fs::write(
        ws_root.join("package.json"),
        r#"{"name":"app","dependencies":{"host":"^1","mid":"^1"}}"#,
    )
    .expect("write workspace package");
    let workspaces = vec![WorkspaceInfo {
        root: ws_root,
        name: "app".to_string(),
        is_internal_dependency: false,
    }];

    let (graph, _) = build_graph_with_npm_imports(&[("host", false)]);
    let pkg = make_pkg(&["leaf"], &[], &[]);
    let config = test_config(root.to_path_buf());

    let (unused, _, _) = find_unused_dependencies(&graph, &pkg, &config, None, &workspaces);

    assert!(
        !unused.iter().any(|dep| dep.package_name == "leaf"),
        "leaf is a required peer of mid, which the workspace lists: {unused:?}"
    );
}

#[test]
fn unused_dep_location_is_correct() {
    let (graph, _) = build_graph_with_npm_imports(&[]);
    let pkg = make_pkg(&["unused-dep"], &["unused-dev"], &["unused-opt"]);
    let config = test_config(PathBuf::from("/project"));

    let (unused, unused_dev, unused_optional) =
        find_unused_dependencies(&graph, &pkg, &config, None, &[]);

    assert!(unused.iter().any(|d| d.package_name == "unused-dep"
        && matches!(d.location, DependencyLocation::Dependencies)));
    assert!(unused_dev.iter().any(|d| d.package_name == "unused-dev"
        && matches!(d.location, DependencyLocation::DevDependencies)));
    assert!(
        unused_optional
            .iter()
            .any(|d| d.package_name == "unused-opt"
                && matches!(d.location, DependencyLocation::OptionalDependencies))
    );
}

#[test]
fn scoped_package_subpath_import_recognized_as_used() {
    let (graph, _resolved_modules) = build_graph_with_npm_imports(&[("@chakra-ui/react", false)]);
    let pkg = make_pkg(&["@chakra-ui/react"], &[], &[]);
    let config = test_config(PathBuf::from("/project"));

    let (unused, _, _) = find_unused_dependencies(&graph, &pkg, &config, None, &[]);

    assert!(
        unused.is_empty(),
        "@chakra-ui/react should be recognized as used via subpath import"
    );
}

/// A devDependency that the same manifest lists in `peerDependencies` installs
/// the package's own peer for local build and test, so it is not unused. A
/// devDependency with no peer entry stays reported.
#[test]
fn dev_dep_listed_as_own_peer_not_flagged() {
    let (graph, _) = build_graph_with_npm_imports(&[]);
    let pkg: PackageJson = serde_json::from_str(
        r#"{
  "name": "test-project",
  "peerDependencies": {"react": "^18.0.0"},
  "peerDependenciesMeta": {"react": {"optional": true}},
  "devDependencies": {"react": "^18.3.1", "left-pad": "^1.0.0"}
}"#,
    )
    .expect("pkg should deserialize");
    let config = test_config(PathBuf::from("/project"));

    let (_, unused_dev, _) = find_unused_dependencies(&graph, &pkg, &config, None, &[]);
    let unused_dev_names: Vec<&str> = unused_dev
        .iter()
        .map(|dep| dep.package_name.as_str())
        .collect();

    assert_eq!(unused_dev_names, vec!["left-pad"]);
}

#[test]
fn optional_dep_in_peer_deps_also_counts() {
    let (graph, _) = build_graph_with_npm_imports(&[("sharp", false)]);
    let pkg = make_pkg(&[], &[], &["sharp"]);
    let config = test_config(PathBuf::from("/project"));

    let (_, _, unused_optional) = find_unused_dependencies(&graph, &pkg, &config, None, &[]);

    assert!(
        unused_optional.is_empty(),
        "optional dep that is imported should not be flagged as unused"
    );
}

#[test]
fn no_deps_produces_no_unused() {
    let (graph, _) = build_graph_with_npm_imports(&[]);
    let pkg = make_pkg(&[], &[], &[]);
    let config = test_config(PathBuf::from("/project"));

    let (unused, unused_dev, unused_optional) =
        find_unused_dependencies(&graph, &pkg, &config, None, &[]);

    assert!(unused.is_empty());
    assert!(unused_dev.is_empty());
    assert!(unused_optional.is_empty());
}

#[test]
fn path_alias_imports_not_reported_as_unlisted() {
    let files = vec![DiscoveredFile {
        id: FileId(0),
        path: PathBuf::from("/project/src/index.ts"),
        size_bytes: 100,
    }];
    let entry_points = vec![EntryPoint {
        path: PathBuf::from("/project/src/index.ts"),
        source: EntryPointSource::PackageJsonMain,
    }];
    let resolved_modules = vec![ResolvedModule {
        file_id: FileId(0),
        path: PathBuf::from("/project/src/index.ts"),
        exports: vec![].into(),
        re_exports: vec![],
        resolved_imports: vec![
            ResolvedImport {
                info: ImportInfo {
                    source: "@/components/Button".to_string(),
                    imported_name: ImportedName::Named("Button".to_string()),
                    local_name: "Button".to_string(),
                    is_type_only: false,
                    is_type_only_star: false,
                    from_style: false,
                    span: oxc_span::Span::new(0, 30),
                    source_span: oxc_span::Span::default(),
                    statement_span: oxc_span::Span::default(),
                },
                target: ResolveResult::NpmPackage("@/components/Button".to_string()),
            },
            ResolvedImport {
                info: ImportInfo {
                    source: "~/utils/helper".to_string(),
                    imported_name: ImportedName::Named("helper".to_string()),
                    local_name: "helper".to_string(),
                    is_type_only: false,
                    is_type_only_star: false,
                    from_style: false,
                    span: oxc_span::Span::new(35, 60),
                    source_span: oxc_span::Span::default(),
                    statement_span: oxc_span::Span::default(),
                },
                target: ResolveResult::NpmPackage("~/utils/helper".to_string()),
            },
        ],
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
    }];
    let graph = ModuleGraph::build(&resolved_modules, &entry_points, &files);
    let pkg = make_pkg(&[], &[], &[]);
    let config = test_config(PathBuf::from("/project"));
    let line_offsets: LineOffsetsMap<'_> = FxHashMap::default();

    let unlisted = find_unlisted_dependencies(
        &graph,
        &pkg,
        &config,
        &[],
        None,
        &resolved_modules,
        &line_offsets,
    );

    assert!(
        unlisted.is_empty(),
        "path aliases should never be flagged as unlisted dependencies"
    );
}

#[test]
fn plugin_tooling_dev_deps_need_evidence() {
    let (graph, _) = build_graph_with_npm_imports(&[]);
    let pkg = make_pkg(&[], &["my-dev-tool", "my-dev-tool-addon"], &[]);
    let config = test_config(PathBuf::from("/project"));
    let unused_dev_names = |plugin_result: &AggregatedPluginResult| -> Vec<String> {
        let (_, unused_dev, _) =
            find_unused_dependencies(&graph, &pkg, &config, Some(plugin_result), &[]);
        let mut names: Vec<String> = unused_dev.into_iter().map(|d| d.package_name).collect();
        names.sort();
        names
    };
    let tooling = |has_own_config: bool| {
        let own_config = has_own_config.then(|| PathBuf::from("/project/.my-dev-toolrc"));
        let mut plugin_result = AggregatedPluginResult::default();
        plugin_result
            .tooling_dependencies
            .extend(["my-dev-tool".to_string(), "my-dev-tool-addon".to_string()]);
        plugin_result
            .plugin_tooling
            .push(crate::plugins::PluginToolingDependencies {
                plugin: "my-dev-tool".to_string(),
                dependencies: vec!["my-dev-tool".to_string(), "my-dev-tool-addon".to_string()],
                references: vec!["my-dev-tool".to_string(), "my-dev-tool-addon".to_string()],
                own_config,
            });
        plugin_result
    };

    assert_eq!(
        unused_dev_names(&tooling(false)),
        vec!["my-dev-tool".to_string(), "my-dev-tool-addon".to_string()],
        "an active plugin without a config file or a reference credits nothing"
    );
    assert!(
        unused_dev_names(&tooling(true)).is_empty(),
        "a plugin that found its own config file credits its tooling dev deps"
    );
    let mut referenced = tooling(false);
    referenced
        .script_used_packages
        .insert("my-dev-tool".to_string());
    assert!(
        unused_dev_names(&referenced).is_empty(),
        "a script reference to the tool credits every tooling dev dep of its plugin"
    );
}

#[test]
fn plugin_tooling_prod_deps_keep_declared_credit() {
    let (graph, _) = build_graph_with_npm_imports(&[]);
    let pkg = make_pkg(&["my-runtime-tool"], &[], &[]);
    let config = test_config(PathBuf::from("/project"));

    let mut plugin_result = AggregatedPluginResult::default();
    plugin_result
        .tooling_dependencies
        .push("my-runtime-tool".to_string());

    let (unused, _, _) = find_unused_dependencies(&graph, &pkg, &config, Some(&plugin_result), &[]);

    assert!(
        unused.is_empty(),
        "the evidence rule covers devDependencies only, found: {unused:?}"
    );
}

#[test]
fn platform_binary_optional_deps_not_flagged() {
    let (graph, _) = build_graph_with_npm_imports(&[]);
    let pkg = make_pkg(
        &[],
        &[],
        &[
            "@esbuild/darwin-arm64",
            "@fallow-cli/darwin-arm64",
            "@rollup/rollup-linux-arm64-gnu",
            "@rollup/rollup-linux-x64-gnu",
            "@rollup/rollup-win32-x64-msvc",
            "@swc/core-linux-x64-gnu",
            "@tailwindcss/oxide-linux-x64-gnu",
            "@img/sharp-darwin-arm64",
            "@img/sharp-linux-arm",
            "@e2e-dev/desktop-win32-x64",
            "@img/sharp-darwin-universal",
            "@swc/wasm-wasm32-wasi",
            "@scope/wasm32-wasi",
            "esbuild-darwin-arm64",
            "redis",
            "some-linux-helper",
            "darwin-arm64",
        ],
    );
    let config = test_config(PathBuf::from("/project"));

    let (_, _, unused_optional) = find_unused_dependencies(&graph, &pkg, &config, None, &[]);
    let mut names: Vec<String> = unused_optional
        .into_iter()
        .map(|d| d.package_name)
        .collect();
    names.sort();

    assert_eq!(
        names,
        vec![
            "darwin-arm64".to_string(),
            "redis".to_string(),
            "some-linux-helper".to_string(),
        ],
        "platform binary optionalDependencies must be skipped while regular optionalDependencies stay flagged"
    );
}

#[test]
fn platform_binary_packages_in_prod_or_dev_still_flagged() {
    let (graph, _) = build_graph_with_npm_imports(&[]);
    let pkg = make_pkg(
        &["@rollup/rollup-linux-x64-gnu", "@esbuild/darwin-arm64"],
        &["@swc/core-linux-x64-gnu", "@img/sharp-darwin-arm64"],
        &[],
    );
    let config = test_config(PathBuf::from("/project"));

    let (unused, unused_dev, unused_optional) =
        find_unused_dependencies(&graph, &pkg, &config, None, &[]);
    let mut prod_names: Vec<String> = unused.into_iter().map(|d| d.package_name).collect();
    prod_names.sort();
    let mut dev_names: Vec<String> = unused_dev.into_iter().map(|d| d.package_name).collect();
    dev_names.sort();

    assert_eq!(
        prod_names,
        vec![
            "@esbuild/darwin-arm64".to_string(),
            "@rollup/rollup-linux-x64-gnu".to_string(),
        ]
    );
    assert_eq!(
        dev_names,
        vec![
            "@img/sharp-darwin-arm64".to_string(),
            "@swc/core-linux-x64-gnu".to_string(),
        ]
    );
    assert!(unused_optional.is_empty());
}

#[test]
fn platform_binary_package_matcher_cases() {
    for matching in [
        "@esbuild/darwin-arm64",
        "@esbuild/linux-x64",
        "@esbuild/linux-arm64",
        "@esbuild/freebsd-x64",
        "@esbuild/netbsd-x64",
        "@esbuild/openbsd-arm64",
        "@esbuild/sunos-x64",
        "@esbuild/aix-ppc64",
        "@esbuild/android-arm64",
        "@esbuild/linux-s390x",
        "@esbuild/linux-riscv64",
        "@esbuild/linux-mips",
        "@esbuild/linux-mipsel",
        "@esbuild/linux-mips64el",
        "@esbuild/linux-loong64",
        "@esbuild/win32-ia32",
        "@fallow-cli/darwin-arm64",
        "@scope/linux-x64-gnu",
        "@scope/linux-x64-glibc",
        "@scope/linux-x64-musl",
        "@scope/win32-x64-msvc",
        "@scope/linux-arm-gnueabihf",
        "@scope/linux-arm-gnueabi",
        "@scope/linux-arm-musleabihf",
        "@scope/android-arm-eabi",
        "@scope/linux-x64-gnux32",
        "@scope/darwin-universal",
        "@scope/wasm32-wasi",
        "@scope/haiku-x64",
        "@scope/cygwin-x64",
        "@scope/linux-ppc",
        "@scope/linux-s390",
        "@rollup/rollup-linux-arm64-gnu",
        "@rollup/rollup-linux-x64-gnu",
        "@rollup/rollup-linux-arm-musleabihf",
        "@rollup/rollup-openharmony-arm64",
        "@rollup/rollup-win32-x64-msvc",
        "@parcel/watcher-linux-x64-glibc",
        "@oxfmt/binding-openharmony-arm64",
        "@oxlint/binding-linux-arm-musleabihf",
        "@typescript/typescript-linux-mips64el",
        "@typescript/typescript-netbsd-arm64",
        "@swc/core-linux-x64-gnu",
        "@tailwindcss/oxide-linux-x64-gnu",
        "@img/sharp-darwin-arm64",
        "@img/sharp-darwin-x64",
        "@img/sharp-linux-arm",
        "@img/sharp-linux-arm64",
        "@img/sharp-linux-x64",
        "@img/sharp-linuxmusl-x64",
        "@img/sharp-freebsd-wasm32",
        "@e2e-dev/desktop-darwin-arm64",
        "@e2e-dev/desktop-darwin-x64",
        "@e2e-dev/desktop-win32-x64",
        "@swc/wasm-wasm32-wasi",
        "esbuild-darwin-arm64",
        "turbo-linux-x64-gnu",
        "pkg-wasm32-wasi",
    ] {
        assert!(
            super::super::platform::is_platform_binary_package(matching),
            "expected {matching} to match as a platform binary package"
        );
    }

    for non_matching in [
        "",
        "redis",
        "lodash",
        "fsevents",
        "my-linux-tool",
        "some-linux-helper",
        "darwin-arm64",
        "linux-x64-gnu",
        "wasm32-wasi",
        "-darwin-arm64",
        "--linux-x64",
        "@/darwin-arm64",
        "@scope/",
        "@scope/sub/darwin-arm64",
        "scope/darwin-arm64",
        "@scope/linux-tool",
        "@scope/foo-bar-gnu",
        "@scope/foo-darwin-gnu",
        "linux-only",
    ] {
        assert!(
            !super::super::platform::is_platform_binary_package(non_matching),
            "expected {non_matching} NOT to match as a platform binary package"
        );
    }
}

#[test]
fn ignore_dependencies_entry_for_platform_optional_dep_is_redundant() {
    let (graph, _) = build_graph_with_npm_imports(&[]);
    let pkg = make_pkg(&[], &[], &["@rollup/rollup-linux-x64-gnu", "redis"]);
    let config = FallowConfig {
        ignore_dependencies: vec![
            "@rollup/rollup-linux-x64-gnu".to_string(),
            "redis".to_string(),
        ],
        ..Default::default()
    }
    .resolve(
        PathBuf::from("/project"),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );

    let (_, _, unused_optional) = find_unused_dependencies(&graph, &pkg, &config, None, &[]);
    assert!(unused_optional.is_empty());
    assert_eq!(
        config.ignore_dependencies.redundant_entries(),
        vec!["@rollup/rollup-linux-x64-gnu"],
        "an ignoreDependencies entry for an automatically skipped platform optional dep must be reported as redundant"
    );
}
