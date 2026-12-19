use super::common::{create_config, fixture_path};

#[test]
fn quoted_wrapper_option_does_not_credit_a_dependency_named_inside_it() {
    let config = create_config(fixture_path("varlock-quoted-args"));
    let results = crate::run(&config).expect("analysis should succeed");
    let unused: Vec<&str> = results
        .unused_dev_dependencies
        .iter()
        .map(|finding| finding.dep.package_name.as_str())
        .collect();
    assert!(
        unused.contains(&"is-ci"),
        "option content is not a child executable: {unused:?}"
    );
    assert!(
        !unused.contains(&"publint"),
        "the real child must be credited: {unused:?}"
    );
    assert!(
        !unused.contains(&"varlock"),
        "the wrapper must be credited: {unused:?}"
    );
}

#[test]
fn divergent_binary_name_not_flagged_as_unused() {
    let root = fixture_path("bin-script-deps");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_dev_dep_names: Vec<&str> = results
        .unused_dev_dependencies
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();

    assert!(
        !unused_dev_dep_names.contains(&"@arethetypeswrong/cli"),
        "@arethetypeswrong/cli should be detected as used via its 'attw' binary in scripts, unused dev deps: {unused_dev_dep_names:?}"
    );

    assert!(
        !unused_dev_dep_names.contains(&"publint"),
        "publint should be detected as used via scripts, unused dev deps: {unused_dev_dep_names:?}"
    );
    assert!(
        unused_dev_dep_names.contains(&"a-other-cli"),
        "only publint owns the shared command without a link: {unused_dev_dep_names:?}"
    );

    assert!(
        !unused_dev_dep_names.contains(&"@j178/prek"),
        "@j178/prek should be detected as used via its 'prek' binary in `bun --bun prek install`, unused dev deps: {unused_dev_dep_names:?}"
    );

    assert!(
        !unused_dev_dep_names.contains(&"is-ci"),
        "is-ci should be detected as used via scripts, unused dev deps: {unused_dev_dep_names:?}"
    );

    assert!(
        !unused_dev_dep_names.contains(&"varlock"),
        "varlock should be detected as used via scripts, unused dev deps: {unused_dev_dep_names:?}"
    );
}

#[test]
fn workspace_bin_credits_declaring_package_without_node_modules() {
    let config = create_config(fixture_path("workspace-bin-without-node-modules"));
    let results = crate::run(&config).expect("analysis should succeed");
    let unused: Vec<String> = results
        .unused_dependencies
        .iter()
        .map(|finding| &finding.dep)
        .chain(
            results
                .unused_dev_dependencies
                .iter()
                .map(|finding| &finding.dep),
        )
        .map(|dep| {
            format!(
                "{} {}",
                dep.package_name,
                dep.path.to_string_lossy().replace('\\', "/")
            )
        })
        .collect();
    assert!(
        !unused.iter().any(|entry| entry.starts_with("@scope/tool ")),
        "`my-tool` and `tool-alias` are bins of workspace package @scope/tool: {unused:?}"
    );
}

fn write(root: &std::path::Path, relative: &str, data: &str) {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, data).unwrap();
}

fn install(root: &std::path::Path, name: &str) {
    write(
        root,
        &format!("node_modules/{name}/package.json"),
        &format!(r#"{{"name":"{name}","bin":{{"shared":"./cli.js"}}}}"#),
    );
    write(root, &format!("node_modules/{name}/cli.js"), "");
}

#[test]
fn shared_bin_uses_the_shim_of_each_script_directory() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let workspace = root.join("packages/p");
    write(
        root,
        "package.json",
        r#"{"name":"root","private":true,"workspaces":["packages/*"],"devDependencies":{"pkg-a":"1"},"scripts":{"run":"shared"}}"#,
    );
    write(
        &workspace,
        "package.json",
        r#"{"name":"p","main":"index.js","devDependencies":{"pkg-b":"1"},"scripts":{"run":"shared"}}"#,
    );
    write(&workspace, "index.js", "console.log(1)");
    for (base, name) in [(root, "pkg-a"), (workspace.as_path(), "pkg-b")] {
        install(base, name);
        write(
            base,
            "node_modules/.bin/shared",
            &format!("# cmd-shim-target=../{name}/cli.js\n"),
        );
    }
    let results = crate::run(&create_config(root.to_owned())).unwrap();
    assert!(
        results.unused_dev_dependencies.is_empty(),
        "{:?}",
        results.unused_dev_dependencies
    );
}

#[cfg(unix)]
#[test]
fn shared_bin_matches_a_workspace_package_by_its_real_path() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"root","private":true,"workspaces":["packages/*"],"devDependencies":{"pkg-a":"1","pkg-b":"workspace:*"},"scripts":{"run":"shared"}}"#,
    );
    install(root, "pkg-a");
    write(
        root,
        "packages/tool/package.json",
        r#"{"name":"pkg-b","bin":{"shared":"./cli.js"}}"#,
    );
    write(root, "packages/tool/cli.js", "console.log(1)");
    std::os::unix::fs::symlink("../packages/tool", root.join("node_modules/pkg-b")).unwrap();
    for (script, unused) in [
        ("../../packages/tool/cli.js", "pkg-a"),
        ("../pkg-a/cli.js", "pkg-b"),
    ] {
        write(
            root,
            "node_modules/.bin/shared",
            &format!(r#"exec node "$basedir/{script}" "$@""#),
        );
        let results = crate::run(&create_config(root.to_owned())).unwrap();
        let names: Vec<_> = results
            .unused_dev_dependencies
            .iter()
            .map(|d| d.dep.package_name.as_str())
            .collect();
        assert_eq!(names, [unused]);
    }
}

#[test]
fn shared_bin_without_a_link_activates_only_the_last_package_plugin() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"root","private":true,"workspaces":["packages/*"],"devDependencies":{"pkg-a":"1","pkg-b":"1"}}"#,
    );
    write(
        root,
        "packages/p/package.json",
        r#"{"name":"p","main":"index.js","scripts":{"run":"shared"}}"#,
    );
    write(root, "packages/p/index.js", "console.log(1)");
    for suffix in ["a", "b"] {
        install(root, &format!("pkg-{suffix}"));
        write(
            root,
            &format!("packages/p/gen/{suffix}.js"),
            "console.log(1)",
        );
        write(
            root,
            &format!("fallow-plugin-{suffix}.json"),
            &format!(
                r#"{{"name":"plugin-{suffix}","enablers":["pkg-{suffix}"],"entryPoints":["gen/{suffix}.js"]}}"#
            ),
        );
    }
    let results = crate::run(&create_config(root.to_owned())).unwrap();
    assert_eq!(results.unused_files.len(), 1);
    assert!(
        results.unused_files[0].file.path.ends_with("gen/a.js"),
        "{:?}",
        results.unused_files
    );
}

#[cfg(unix)]
#[test]
fn shared_bin_uses_the_local_workspace_link_when_the_root_has_another_provider() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"root","private":true,"workspaces":["packages/*"],"devDependencies":{"pkg-a":"1"},"scripts":{"run":"shared"}}"#,
    );
    install(root, "pkg-a");
    write(
        root,
        "node_modules/.bin/shared",
        "# cmd-shim-target=../pkg-a/cli.js\n",
    );
    write(
        root,
        "packages/tool/package.json",
        r#"{"name":"pkg-b","bin":{"shared":"./cli.js"}}"#,
    );
    write(root, "packages/tool/cli.js", "console.log(1)");
    let workspace = root.join("packages/p");
    write(
        &workspace,
        "package.json",
        r#"{"name":"p","main":"index.js","devDependencies":{"pkg-b":"workspace:*"},"scripts":{"run":"shared"}}"#,
    );
    write(&workspace, "index.js", "console.log(1)");
    write(
        &workspace,
        "node_modules/.bin/shared",
        r#"exec node "$basedir/../../../tool/cli.js" "$@""#,
    );
    std::os::unix::fs::symlink("../../tool", workspace.join("node_modules/pkg-b")).unwrap();

    let results = crate::run(&create_config(root.to_owned())).unwrap();
    assert!(
        results.unused_dev_dependencies.is_empty(),
        "{:?}",
        results.unused_dev_dependencies
    );
}

#[cfg(unix)]
#[test]
fn shared_bin_keeps_the_alias_when_the_original_package_is_also_installed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"root","private":true,"devDependencies":{"pkg":"1","next":"npm:pkg@2"},"scripts":{"run":"shared"}}"#,
    );
    install(root, "pkg");
    install(&root.join("node_modules/.pnpm/pkg@2"), "pkg");
    std::os::unix::fs::symlink(
        ".pnpm/pkg@2/node_modules/pkg",
        root.join("node_modules/next"),
    )
    .unwrap();
    write(
        root,
        "node_modules/.bin/shared",
        r#"exec node "$basedir/../.pnpm/pkg@2/node_modules/pkg/cli.js" "$@""#,
    );

    let results = crate::run(&create_config(root.to_owned())).unwrap();
    let names: Vec<_> = results
        .unused_dev_dependencies
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();
    assert_eq!(names, ["pkg"]);
}
