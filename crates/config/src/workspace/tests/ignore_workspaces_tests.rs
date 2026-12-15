use super::*;

#[test]
#[cfg_attr(miri, ignore = "creates temp directories on disk")]
fn ignore_workspaces_excludes_from_discovery_diagnostics_and_undeclared_scan() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("apps/web")).unwrap();
    std::fs::create_dir_all(root.join("services/api")).unwrap();
    std::fs::create_dir_all(root.join("services/gateway")).unwrap();
    std::fs::create_dir_all(root.join("services/broken")).unwrap();
    std::fs::create_dir_all(root.join("infra/cdk")).unwrap();
    std::fs::create_dir_all(root.join("extra/undeclared")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"root","private":true,"workspaces":["apps/*","services/*","infra/*"]}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("apps/web/package.json"),
        r#"{"name":"@acme/web","dependencies":{"@acme/gateway":"workspace:*"}}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("services/api/package.json"),
        r#"{"name":"@acme/api","dependencies":{"@acme/web":"workspace:*"}}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("services/gateway/package.json"),
        r#"{"name":"@acme/gateway"}"#,
    )
    .unwrap();
    std::fs::write(root.join("services/broken/package.json"), "{invalid json").unwrap();
    std::fs::write(
        root.join("infra/cdk/package.json"),
        r#"{"name":"@acme/cdk"}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("extra/undeclared/package.json"),
        r#"{"name":"@acme/undeclared"}"#,
    )
    .unwrap();

    let matcher = crate::IgnoreWorkspacesMatcher::compile(&[
        "services/*".to_owned(),
        "!services/gateway".to_owned(),
        "@acme/cdk".to_owned(),
    ]);
    let (workspaces, diagnostics) =
        discover_workspaces_with_config(root, &crate::IgnorePatternSet::empty(), &[], &matcher)
            .expect("root package.json is valid");

    let mut names: Vec<&str> = workspaces.iter().map(|ws| ws.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, vec!["@acme/gateway", "@acme/web"]);
    assert!(
        diagnostics.is_empty(),
        "diagnostics inside ignored workspaces must be suppressed: {diagnostics:?}"
    );

    // Ignored services/api depends on @acme/web, which must not mark @acme/web internal.
    let web = workspaces.iter().find(|ws| ws.name == "@acme/web").unwrap();
    let gateway = workspaces
        .iter()
        .find(|ws| ws.name == "@acme/gateway")
        .unwrap();
    assert!(!web.is_internal_dependency);
    assert!(gateway.is_internal_dependency);

    // Ignored workspaces must not appear as undeclared, while extra/undeclared still does.
    let undeclared = find_undeclared_workspaces_with_workspace_ignores(
        root,
        &workspaces,
        &crate::IgnorePatternSet::empty(),
        &matcher,
    );
    let undeclared_paths: Vec<String> = undeclared
        .iter()
        .map(|d| {
            d.path
                .strip_prefix(root)
                .unwrap_or(&d.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    assert_eq!(undeclared_paths, vec!["extra/undeclared"]);
}

#[test]
#[cfg(unix)]
#[cfg_attr(miri, ignore = "creates temp directories and symlinks on disk")]
fn ignore_workspaces_indexes_both_lexical_and_canonical_symlink_roots() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("packages")).unwrap();
    std::fs::create_dir_all(root.join("real/api/src")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"root","private":true,"workspaces":["packages/*"]}"#,
    )
    .unwrap();
    std::fs::write(root.join("real/api/package.json"), r#"{"name":"@app/api"}"#).unwrap();
    std::fs::write(root.join("real/api/src/index.ts"), "export const x = 1;").unwrap();
    std::os::unix::fs::symlink(root.join("real/api"), root.join("packages/api")).unwrap();

    let matcher = crate::IgnoreWorkspacesMatcher::compile(&["@app/api".to_owned()]);
    let (workspaces, _) =
        discover_workspaces_with_config(root, &crate::IgnorePatternSet::empty(), &[], &matcher)
            .expect("discovery succeeds");
    assert!(
        workspaces.is_empty(),
        "symlinked workspace must be excluded"
    );
    assert!(
        matcher.is_ignored_path(root, &root.join("packages/api/src/index.ts")),
        "lexical path under ignored symlinked workspace must be ignored"
    );
    assert!(
        matcher.is_ignored_path(root, &root.join("real/api/src/index.ts")),
        "canonical target under ignored symlinked workspace must be ignored"
    );
}

#[test]
#[cfg_attr(miri, ignore = "creates temp directories on disk")]
fn ignore_workspaces_star_preserves_root_diagnostics_and_ignores_non_workspace_glob_misses() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("packages/empty")).unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"root","private":true,"workspaces":["packages/*","missing/*"]}"#,
    )
    .unwrap();
    std::fs::write(root.join("tsconfig.json"), "{invalid json").unwrap();

    let matcher =
        crate::IgnoreWorkspacesMatcher::compile(&["*".to_owned(), "packages/*".to_owned()]);
    let (workspaces, diagnostics) =
        discover_workspaces_with_config(root, &crate::IgnorePatternSet::empty(), &[], &matcher)
            .expect("root package.json is valid");
    assert!(workspaces.is_empty());
    assert!(
        diagnostics
            .iter()
            .any(|d| matches!(d.kind, WorkspaceDiagnosticKind::MalformedTsconfig { .. })),
        "root tsconfig diagnostic must not be dropped by ignoreWorkspaces: {diagnostics:?}"
    );
    assert!(
        diagnostics.iter().any(|d| matches!(
            d.kind,
            WorkspaceDiagnosticKind::WorkspacePatternDirMissing { .. }
        )),
        "root missing workspace dir diagnostic must be preserved: {diagnostics:?}"
    );
    assert!(
        !diagnostics.iter().any(|d| matches!(
            d.kind,
            WorkspaceDiagnosticKind::GlobMatchedNoPackageJson { .. }
        )),
        "ignored candidate dir diagnostic should be suppressed: {diagnostics:?}"
    );
    assert!(
        !matcher.has_ignored_workspaces_for(root),
        "GlobMatchedNoPackageJson must not mark a non-workspace dir as an ignored workspace"
    );
}

#[test]
fn validate_ignore_workspace_pattern_rejects_empty_traversal_and_invalid_globs() {
    for invalid in [
        "",
        "   ",
        "!",
        "!./",
        "[unclosed",
        "{..,ok}/x",
        r"packages\..\secret",
        ".//abs",
        "/abs/path",
    ] {
        assert!(
            crate::validate_ignore_workspace_pattern(invalid, "ignoreWorkspaces").is_err(),
            "expected `{invalid}` to be rejected"
        );
    }
    assert_eq!(
        crate::validate_ignore_workspace_pattern("./packages/old/", "ignoreWorkspaces").unwrap(),
        "packages/old"
    );
    assert_eq!(
        crate::validate_ignore_workspace_pattern("!@app/api", "ignoreWorkspaces").unwrap(),
        "!@app/api"
    );
}
