use std::path::Path;

use super::common::create_config;

#[derive(Clone, Copy)]
enum TsconfigShape {
    Root,
    Workspace,
}

fn write(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create parent dir");
    }
    std::fs::write(path, contents).expect("write file");
}

fn write_workspace_tsconfig(root: &Path, module_name: &str) {
    write(
        &root.join(format!("modules/{module_name}/tsconfig.json")),
        r#"{
            "compilerOptions": {
                "baseUrl": ".",
                "paths": {
                    "@darkaura/firlefanz/*": ["../Firlefanz/src/*"]
                }
            }
        }"#,
    );
}

fn create_issue_1032_project(root: &Path, shape: TsconfigShape) {
    write(
        &root.join("package.json"),
        r#"{
            "private": true,
            "workspaces": ["modules/*"]
        }"#,
    );
    write(
        &root.join("modules/App/package.json"),
        r#"{
            "name": "app",
            "private": true,
            "type": "module",
            "main": "src/index.ts",
            "dependencies": {
                "@radix-ui/react-checkbox": "1.0.0"
            }
        }"#,
    );
    write(
        &root.join("modules/Backend/package.json"),
        r#"{
            "name": "backend",
            "private": true,
            "type": "module",
            "main": "src/index.ts"
        }"#,
    );
    write(
        &root.join("modules/Event/package.json"),
        r#"{
            "name": "event",
            "private": true,
            "type": "module",
            "main": "src/index.ts"
        }"#,
    );
    write(
        &root.join("modules/Firlefanz/package.json"),
        r#"{
            "name": "@darkaura/firlefanz",
            "private": true,
            "type": "module"
        }"#,
    );
    write(
        &root.join("modules/App/src/index.ts"),
        r#"import { checkboxRoot } from "@radix-ui/react-checkbox";
           import { componentPatternTypes } from "@darkaura/firlefanz/lib/ecs/componentPatternTypes";

           console.log(checkboxRoot, componentPatternTypes);"#,
    );
    write(
        &root.join("modules/Backend/src/index.ts"),
        r#"import { componentPatternTypes } from "@darkaura/firlefanz/lib/ecs/componentPatternTypes";

           export const backendComponents = componentPatternTypes;"#,
    );
    write(
        &root.join("modules/Event/src/index.ts"),
        r#"import { componentPatternTypes } from "@darkaura/firlefanz/lib/ecs/componentPatternTypes";

           export const eventComponents = componentPatternTypes;"#,
    );
    write(
        &root.join("modules/Firlefanz/src/lib/ecs/componentPatternTypes.ts"),
        r#"export const componentPatternTypes = ["position", "renderable"] as const;"#,
    );
    write(
        &root.join("modules/Firlefanz/src/lib/ecs/dead.ts"),
        r#"export const unusedComponentPattern = "dead";"#,
    );

    match shape {
        TsconfigShape::Root => write(
            &root.join("tsconfig.json"),
            r#"{
                "compilerOptions": {
                    "baseUrl": "modules/App",
                    "paths": {
                        "@darkaura/firlefanz/*": ["../Firlefanz/src/*"]
                    }
                }
            }"#,
        ),
        TsconfigShape::Workspace => {
            write_workspace_tsconfig(root, "App");
            write_workspace_tsconfig(root, "Backend");
            write_workspace_tsconfig(root, "Event");
        }
    }
}

fn assert_issue_1032_project_resolves(root: &Path) {
    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_files: Vec<String> = results
        .unused_files
        .iter()
        .map(|finding| finding.file.path.to_string_lossy().replace('\\', "/"))
        .collect();

    for reachable_path in [
        "modules/App/src/index.ts",
        "modules/Backend/src/index.ts",
        "modules/Event/src/index.ts",
        "modules/Firlefanz/src/lib/ecs/componentPatternTypes.ts",
    ] {
        assert!(
            !unused_files
                .iter()
                .any(|path| path.ends_with(reachable_path)),
            "{reachable_path} should be reachable, got {unused_files:?}"
        );
    }
    assert!(
        unused_files
            .iter()
            .any(|path| path.ends_with("modules/Firlefanz/src/lib/ecs/dead.ts")),
        "unreferenced sibling source file should still report unused, got {unused_files:?}"
    );

    let unresolved_imports: Vec<&str> = results
        .unresolved_imports
        .iter()
        .map(|finding| finding.import.specifier.as_str())
        .collect();
    for specifier in [
        "@darkaura/firlefanz/lib/ecs/componentPatternTypes",
        "@radix-ui/react-checkbox",
    ] {
        assert!(
            !unresolved_imports.contains(&specifier),
            "{specifier} should resolve or remain package-shaped, got {unresolved_imports:?}"
        );
    }

    let unlisted_dependencies: Vec<&str> = results
        .unlisted_dependencies
        .iter()
        .map(|finding| finding.dep.package_name.as_str())
        .collect();
    for package_name in ["@darkaura/firlefanz", "@radix-ui/react-checkbox"] {
        assert!(
            !unlisted_dependencies.contains(&package_name),
            "{package_name} should not be reported as unlisted, got {unlisted_dependencies:?}"
        );
    }

    let unused_dependencies: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|finding| finding.dep.package_name.as_str())
        .collect();
    assert!(
        !unused_dependencies.contains(&"@radix-ui/react-checkbox"),
        "scoped npm dependency should stay package-shaped and credited, got {unused_dependencies:?}"
    );
}

#[test]
fn issue_1032_root_tsconfig_paths_resolve_sibling_src_package_alias() {
    let dir = tempfile::tempdir().expect("temp dir");
    create_issue_1032_project(dir.path(), TsconfigShape::Root);

    assert_issue_1032_project_resolves(dir.path());
}

#[test]
fn issue_1032_workspace_tsconfig_paths_resolve_sibling_src_package_alias() {
    let dir = tempfile::tempdir().expect("temp dir");
    create_issue_1032_project(dir.path(), TsconfigShape::Workspace);

    assert_issue_1032_project_resolves(dir.path());
}

#[test]
fn sibling_paths_credit_only_the_importing_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        &root.join("package.json"),
        r#"{"private":true,"workspaces":["packages/*"]}"#,
    );
    write(
        &root.join("packages/storage/package.json"),
        r#"{"name":"@example/provider","main":"src/index.ts"}"#,
    );
    write(
        &root.join("packages/storage/src/index.ts"),
        "export const value = 1;",
    );
    for name in ["consumer", "other"] {
        write(
            &root.join(format!("packages/{name}/package.json")),
            &format!(
                r#"{{"name":"{name}","main":"src/index.ts","dependencies":{{"@example/provider":"workspace:*"}}}}"#
            ),
        );
    }
    write(&root.join("packages/other/src/index.ts"), "export {};");
    let app = root.join("packages/consumer");
    write(&app.join("src/local.ts"), "export {};");
    write(
        &app.join("tsconfig.json"),
        r##"{"compilerOptions":{"paths":{
            "@internal/*": ["../*/src/index.ts"],
            "#shared/*": ["../*/src/index.ts"],
            "@example/provider/missing": ["./src/missing.ts"],
            "@example/provider/local": ["./src/local.ts"],
            "@example/provider": ["../storage/src/index.ts"]
        }}}"##,
    );
    write(
        &root.join("tsconfig.json"),
        r#"{"compilerOptions":{"paths":{"@shared/*":["./packages/*/src/index.ts"]}}}"#,
    );
    let check = |source: &str, used: bool, missing: bool| {
        write(&app.join("src/index.ts"), source);
        let results = crate::run(&create_config(root.to_path_buf())).unwrap();
        assert!(results.unlisted_dependencies.is_empty(), "{source}");
        assert_eq!(
            results.unresolved_imports.len(),
            usize::from(missing),
            "{source}"
        );
        let unused = |name: &str| {
            results.unused_dependencies.iter().any(|finding| {
                finding.dep.package_name == "@example/provider"
                    && finding
                        .dep
                        .path
                        .ends_with(format!("packages/{name}/package.json"))
            })
        };
        assert!(unused("other"), "{source}");
        assert_eq!(unused("consumer"), !used, "{source}");
    };
    check("export { value } from '@internal/storage';", true, false);
    check("export {};", false, false);
    check("import '#shared/storage';", true, false);
    check("import '@example/provider/local';", false, false);
    check("export { value } from '@example/provider';", true, false);
    check("import '@internal/missing';", false, true);
    check("import '@example/provider/missing';", false, true);
    write(
        &app.join("tsconfig.json"),
        r#"{"extends":"../../tsconfig.json"}"#,
    );
    check(
        "import { value } from '@shared/storage'; console.log(value);",
        true,
        false,
    );
}

#[test]
fn failed_alias_outside_every_workspace_keeps_the_package_credit() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        &root.join("package.json"),
        r#"{"private":true,"workspaces":["packages/*"]}"#,
    );
    write(
        &root.join("packages/b-dir/package.json"),
        r#"{"name":"@example/b","main":"./dist/index.js"}"#,
    );
    write(
        &root.join("packages/consumer/package.json"),
        r#"{"name":"consumer","main":"src/index.ts","dependencies":{"@example/b":"workspace:*"}}"#,
    );
    write(
        &root.join("packages/consumer/src/index.ts"),
        "import '@example/b';",
    );
    write(
        &root.join("packages/consumer/tsconfig.json"),
        r#"{"compilerOptions":{"paths":{"@example/*":["../*/src/index.ts"]}}}"#,
    );

    let results = crate::run(&create_config(root.to_path_buf())).unwrap();

    assert!(
        results.unused_dependencies.is_empty(),
        "the import still uses the package once it is built: {:?}",
        results.unused_dependencies
    );
}

#[test]
fn root_file_alias_credits_the_target_workspace_package() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        &root.join("package.json"),
        r#"{"private":true,"workspaces":["packages/*"],"main":"scripts/run.ts","dependencies":{"@example/provider":"workspace:*"}}"#,
    );
    write(
        &root.join("packages/storage/package.json"),
        r#"{"name":"@example/provider","main":"src/index.ts"}"#,
    );
    write(
        &root.join("packages/storage/src/index.ts"),
        "export const value = 1;",
    );
    write(
        &root.join("tsconfig.json"),
        r#"{"compilerOptions":{"paths":{"@shared/*":["./packages/*/src/index.ts"]}}}"#,
    );
    write(
        &root.join("scripts/run.ts"),
        "import { value } from '@shared/storage'; console.log(value);",
    );

    let results = crate::run(&create_config(root.to_path_buf())).unwrap();

    assert!(
        results.unused_dependencies.is_empty(),
        "{:?}",
        results.unused_dependencies
    );
}
