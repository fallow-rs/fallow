//! Package-manager and task-runner forms that run a command in another
//! location, the npm config flags that take a value, and script names that
//! shadow a binary.

#![expect(
    clippy::disallowed_types,
    reason = "ScriptCatalog takes the serde-deserialized std HashMap"
)]

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use rustc_hash::{FxHashMap, FxHashSet};

use super::{
    IgnoredCommandEntries, NPM_DEPENDENCY_VALUE_FLAGS, NPM_LOCATION_VALUE_FLAGS,
    NPM_OUTPUT_VALUE_FLAGS, NPM_PUBLISH_VALUE_FLAGS, NPM_REGISTRY_VALUE_FLAGS,
    NPM_RUNTIME_VALUE_FLAGS, ScriptAnalysis, ScriptCatalog, WorkspacePackages,
    analyze_commands_with_context,
};

pub(super) fn scripts_map(scripts: &[(&str, &str)]) -> HashMap<String, String> {
    scripts
        .iter()
        .map(|(name, body)| ((*name).to_string(), (*body).to_string()))
        .collect()
}

fn analyze_with_catalog(
    command: &str,
    catalog: &ScriptCatalog,
    declared: &[&str],
) -> ScriptAnalysis {
    let declared: FxHashSet<String> = declared.iter().map(|name| (*name).to_string()).collect();
    analyze_commands_with_context(
        &[command.to_string()],
        Path::new("/nonexistent"),
        &FxHashMap::default(),
        &declared,
        catalog,
        IgnoredCommandEntries::NONE,
    )
}

fn analyze(command: &str, scripts: &[(&str, &str)], declared: &[&str]) -> ScriptAnalysis {
    analyze_with_catalog(
        command,
        &ScriptCatalog::from_scripts(&scripts_map(scripts)),
        declared,
    )
}

#[test]
fn a_linter_in_other_workspace_packages_is_credited_without_entries() {
    for command in [
        "yarn workspace web eslint src/dead.ts",
        "yarn workspace web run eslint src/dead.ts",
        "yarn workspace web exec eslint src/dead.ts",
        "yarn workspaces foreach -A exec eslint src/dead.ts",
        "yarn workspaces foreach --all --parallel -j 4 run eslint src/dead.ts",
        "yarn workspaces run eslint src/dead.ts",
        "yarn workspaces run -s eslint src/dead.ts",
        "pnpm --filter web eslint src/dead.ts",
        "pnpm -F web eslint src/dead.ts",
        "pnpm --filter=web eslint src/dead.ts",
        "pnpm -r eslint src/dead.ts",
        "pnpm --recursive --parallel eslint src/dead.ts",
        "npm exec -w web -- eslint src/dead.ts",
        "npm --workspaces exec -- eslint src/dead.ts",
    ] {
        let result = analyze(command, &[], &["eslint"]);
        assert!(
            result.used_packages.contains("eslint"),
            "`{command}` did not credit eslint: {:?}",
            result.used_packages
        );
        assert!(
            result.entry_files.is_empty(),
            "`{command}` produced entries: {:?}",
            result.entry_files
        );
    }
}

#[test]
fn a_runner_in_other_workspace_packages_makes_no_entry_here() {
    for command in [
        "yarn workspace web tsx scripts/run.ts",
        "yarn workspaces foreach -A exec tsx scripts/run.ts",
        "pnpm --filter web tsx scripts/run.ts",
        "pnpm --filter web exec tsx scripts/run.ts",
        "pnpm -r exec tsx scripts/run.ts",
        "npm exec --workspace=web -- tsx scripts/run.ts",
        "varlock run -- pnpm -r exec tsx scripts/run.ts",
    ] {
        let result = analyze(command, &[], &["tsx", "varlock"]);
        assert!(
            result.used_packages.contains("tsx"),
            "`{command}` did not credit tsx: {:?}",
            result.used_packages
        );
        assert!(
            result.entry_files.is_empty(),
            "`{command}` produced entries relative to the calling package: {:?}",
            result.entry_files
        );
    }
}

#[test]
fn a_runner_in_another_directory_resolves_its_file_there() {
    for command in [
        "pnpm -C packages/web exec tsx scripts/run.ts",
        "pnpm --dir=packages/web exec tsx ./scripts/run.ts",
        "npm --prefix packages/web exec -- tsx scripts/run.ts",
        "yarn --cwd packages/web tsx scripts/run.ts",
    ] {
        let result = analyze(command, &[], &["tsx"]);
        assert_eq!(
            result.entry_files,
            vec!["packages/web/scripts/run.ts"],
            "`{command}`"
        );
    }
}

#[test]
fn a_script_call_in_other_workspace_packages_makes_no_entry_here() {
    let scripts = [("gen", "node scripts/gen.js"), ("lint", "eslint")];
    for command in [
        "pnpm -r run gen -- src/a.ts",
        "pnpm -r gen src/a.ts",
        "pnpm --recursive run lint -- src/a.ts",
        "pnpm --filter web run gen src/a.ts",
        "pnpm run --filter web gen src/a.ts",
        "pnpm -C packages/web run gen src/a.ts",
        "npm -w web run gen -- src/a.ts",
        "npm --workspace=web run gen -- src/a.ts",
        "npm --workspaces run gen -- src/a.ts",
        "npm --prefix packages/web run gen -- src/a.ts",
        "yarn workspace web gen src/a.ts",
        "yarn workspace web run gen src/a.ts",
        "yarn workspaces foreach -A run gen src/a.ts",
        "yarn workspaces foreach --include 'web*' gen src/a.ts",
        "yarn workspaces run gen src/a.ts",
        "yarn -s workspaces run lint src/a.ts",
        "yarn workspaces run -s gen src/a.ts",
    ] {
        let result = analyze(command, &scripts, &[]);
        assert!(
            result.entry_files.is_empty(),
            "`{command}` produced entries relative to the calling package: {:?}",
            result.entry_files
        );
    }
}

#[test]
fn a_task_runner_forwards_no_entry() {
    for command in [
        "turbo run lint -- src/dead.ts",
        "turbo lint -- src/dead.ts",
        "npx turbo run lint --filter=web -- src/dead.ts",
        "nx run-many -t lint -- src/dead.ts",
        "lerna run lint -- src/dead.ts",
        "lerna exec -- node scripts/run.ts",
    ] {
        let result = analyze(command, &[], &["turbo", "nx", "lerna"]);
        assert!(
            result.entry_files.is_empty() && result.config_files.is_empty(),
            "`{command}` produced entries: {:?} {:?}",
            result.entry_files,
            result.config_files
        );
    }
    let result = analyze("turbo run lint -- src/dead.ts", &[], &["turbo"]);
    assert!(result.used_packages.contains("turbo"));
}

/// Call `gen` with `flag value` before a forwarded file and check that npm
/// consumes the value: only the forwarded file becomes an entry. A flag that
/// selects a workspace or a directory runs the script in another location,
/// so no file becomes an entry of the calling package.
fn assert_npm_consumes_values(group: &[&str]) {
    // `mocha` runs every forwarded file, so a flag value that npm forwards
    // would become an entry.
    let scripts = [("gen", "mocha scripts/gen.js")];
    for flag in group {
        for command in [
            format!("npm run gen {flag} cfg/value.ts src/a.ts"),
            format!("npm run {flag} cfg/value.ts gen src/a.ts"),
        ] {
            let result = analyze(&command, &scripts, &[]);
            let expected: &[&str] = if matches!(*flag, "-w" | "--workspace" | "-C" | "--prefix") {
                &[]
            } else {
                &["scripts/gen.js", "src/a.ts"]
            };
            assert_eq!(result.entry_files, expected, "`{command}`");
        }
    }
}

#[test]
fn npm_location_flags_take_a_value() {
    assert_npm_consumes_values(NPM_LOCATION_VALUE_FLAGS);
}

#[test]
fn npm_registry_flags_take_a_value() {
    assert_npm_consumes_values(NPM_REGISTRY_VALUE_FLAGS);
}

#[test]
fn npm_dependency_flags_take_a_value() {
    assert_npm_consumes_values(NPM_DEPENDENCY_VALUE_FLAGS);
}

#[test]
fn npm_runtime_flags_take_a_value() {
    assert_npm_consumes_values(NPM_RUNTIME_VALUE_FLAGS);
}

#[test]
fn npm_output_flags_take_a_value() {
    assert_npm_consumes_values(NPM_OUTPUT_VALUE_FLAGS);
}

#[test]
fn npm_publish_flags_take_a_value() {
    assert_npm_consumes_values(NPM_PUBLISH_VALUE_FLAGS);
}

#[test]
fn a_declared_script_named_after_a_linter_keeps_its_targets() {
    let scripts = [("eslint", "mocha tools/check.js")];
    for command in [
        "yarn eslint src/a.ts",
        "yarn run eslint src/a.ts",
        "yarn run -s eslint src/a.ts",
        "pnpm eslint src/a.ts",
        "varlock run -- yarn eslint src/a.ts",
    ] {
        let result = analyze(command, &scripts, &["eslint", "varlock"]);
        assert!(
            result.entry_files.iter().any(|path| path == "src/a.ts"),
            "`{command}` lost the target of the declared `eslint` script: {:?}",
            result.entry_files
        );
    }
}

#[test]
fn a_wrapped_call_of_a_linter_script_makes_no_entry() {
    let scripts = [("lint", "eslint")];
    for command in [
        "varlock run -- yarn lint src/dead.ts",
        "varlock run -- pnpm lint src/dead.ts",
        "varlock run -- npm run lint -- src/dead.ts",
    ] {
        let result = analyze(command, &scripts, &["eslint", "varlock"]);
        assert!(
            result.entry_files.is_empty(),
            "`{command}` produced entries: {:?}",
            result.entry_files
        );
    }
}

/// Two workspace packages: `web` in `packages/web` and `@acme/api` in
/// `packages/api`. `web` declares a `gen` script that runs `tsx` and a
/// `lint` script that runs `eslint`. `@acme/api` declares only `gen`.
fn workspace_packages() -> Arc<WorkspacePackages> {
    let mut packages = WorkspacePackages::default();
    packages.add(
        "web",
        "packages/web",
        Some(&scripts_map(&[("gen", "tsx"), ("lint", "eslint")])),
    );
    packages.add(
        "@acme/api",
        "packages/api",
        Some(&scripts_map(&[("gen", "tsx")])),
    );
    Arc::new(packages)
}

/// Analyze `command` as a script of the package in `package_dir`, with the
/// workspace packages of [`workspace_packages`]. The calling package
/// declares neither `gen` nor `lint`.
fn analyze_in_workspace(command: &str, package_dir: &str) -> ScriptAnalysis {
    let catalog = ScriptCatalog::from_scripts(&scripts_map(&[("check", "node tools/check.js")]))
        .with_workspaces(workspace_packages(), package_dir);
    analyze_with_catalog(command, &catalog, &["tsx", "eslint", "varlock"])
}

#[test]
fn a_runner_in_a_named_workspace_package_resolves_its_file_there() {
    for command in [
        "pnpm --filter web exec tsx scripts/a.ts",
        "pnpm -F web exec tsx scripts/a.ts",
        "pnpm --filter=web exec tsx ./scripts/a.ts",
        "pnpm --filter web tsx scripts/a.ts",
        "pnpm --filter ./packages/web exec tsx scripts/a.ts",
        "pnpm --filter {packages/web} exec tsx scripts/a.ts",
        "yarn workspace web tsx scripts/a.ts",
        "yarn workspace web exec tsx scripts/a.ts",
        "yarn workspace web node scripts/a.ts",
        "npm exec -w web -- tsx scripts/a.ts",
        "npm exec --workspace=packages/web -- tsx scripts/a.ts",
        "npm -w web exec -- node scripts/a.ts",
        "varlock run -- yarn workspace web node scripts/a.ts",
    ] {
        let result = analyze_in_workspace(command, "");
        assert_eq!(
            result.entry_files,
            vec!["packages/web/scripts/a.ts"],
            "`{command}`"
        );
    }
}

#[test]
fn a_script_call_in_a_named_workspace_package_resolves_its_file_there() {
    for command in [
        "npm run -w web gen -- scripts/a.ts",
        "npm -w web run gen -- scripts/a.ts",
        "npm run gen --workspace=web -- scripts/a.ts",
        "pnpm --filter web run gen scripts/a.ts",
        "pnpm --filter web gen scripts/a.ts",
        "yarn workspace web gen scripts/a.ts",
        "yarn workspace web run gen scripts/a.ts",
    ] {
        let result = analyze_in_workspace(command, "");
        assert_eq!(
            result.entry_files,
            vec!["packages/web/scripts/a.ts"],
            "`{command}`"
        );
        assert!(
            result.used_packages.contains("tsx"),
            "`{command}` did not credit tsx: {:?}",
            result.used_packages
        );
    }
}

#[test]
fn a_glob_filter_resolves_the_file_in_each_selected_package() {
    for command in [
        "pnpm --filter './packages/*' exec tsx scripts/a.ts",
        "pnpm --filter web --filter @acme/api exec tsx scripts/a.ts",
        "pnpm --filter '*' run gen scripts/a.ts",
    ] {
        let mut entries = analyze_in_workspace(command, "").entry_files;
        entries.sort();
        assert_eq!(
            entries,
            vec!["packages/api/scripts/a.ts", "packages/web/scripts/a.ts"],
            "`{command}`"
        );
    }
    let result = analyze_in_workspace("pnpm --filter '@acme/*' exec tsx scripts/a.ts", "");
    assert_eq!(result.entry_files, vec!["packages/api/scripts/a.ts"]);
}

#[test]
fn a_named_workspace_selection_resolves_from_another_package() {
    let result = analyze_in_workspace("yarn workspace web node scripts/a.ts", "packages/api");
    assert_eq!(result.entry_files, vec!["../web/scripts/a.ts"]);
}

#[test]
fn a_linter_in_a_named_workspace_package_makes_no_entry() {
    for command in [
        "yarn workspace web eslint src/a.ts",
        "pnpm --filter web exec eslint src/a.ts",
        "npm exec -w web -- eslint src/a.ts",
        "npm run -w web lint -- src/a.ts",
        "yarn workspace web lint src/a.ts",
        "pnpm --filter './packages/*' run lint src/a.ts",
    ] {
        let result = analyze_in_workspace(command, "");
        assert!(
            result.entry_files.is_empty(),
            "`{command}` produced entries: {:?}",
            result.entry_files
        );
        assert!(
            result.used_packages.contains("eslint"),
            "`{command}` did not credit eslint: {:?}",
            result.used_packages
        );
    }
}

#[test]
fn an_unknown_or_unsupported_selection_makes_no_entry() {
    for command in [
        "yarn workspace docs node scripts/a.ts",
        "pnpm --filter docs exec tsx scripts/a.ts",
        "pnpm --filter 'web...' exec tsx scripts/a.ts",
        "pnpm --filter '[origin/main]' exec tsx scripts/a.ts",
        "npm run -w docs gen -- scripts/a.ts",
    ] {
        let result = analyze_in_workspace(command, "");
        assert!(
            result.entry_files.is_empty(),
            "`{command}` produced entries: {:?}",
            result.entry_files
        );
    }
}

#[test]
fn yarn_node_runs_its_file() {
    for (command, expected) in [
        ("yarn node scripts/a.ts", "scripts/a.ts"),
        ("yarn node --inspect scripts/a.ts", "scripts/a.ts"),
        (
            "yarn --cwd packages/web node scripts/a.ts",
            "packages/web/scripts/a.ts",
        ),
        (
            "yarn --cwd=packages/web node ./scripts/a.ts",
            "packages/web/scripts/a.ts",
        ),
    ] {
        let result = analyze(command, &[], &[]);
        assert_eq!(result.entry_files, vec![expected], "`{command}`");
    }
}

fn sorted_entries(command: &str, package_dir: &str) -> Vec<String> {
    let mut entries = analyze_in_workspace(command, package_dir).entry_files;
    entries.sort();
    entries
}

#[test]
fn a_runner_in_every_workspace_package_resolves_its_file_in_each_package() {
    for command in [
        "pnpm -r exec tsx scripts/a.ts",
        "pnpm --recursive --parallel exec tsx scripts/a.ts",
        "pnpm -r tsx scripts/a.ts",
        "varlock run -- pnpm -r exec tsx scripts/a.ts",
        "yarn workspaces foreach -A exec tsx scripts/a.ts",
        "yarn workspaces foreach --all --parallel node scripts/a.ts",
        "npm --workspaces exec -- tsx scripts/a.ts",
        "npm exec -ws -- tsx scripts/a.ts",
    ] {
        assert_eq!(
            sorted_entries(command, ""),
            vec!["packages/api/scripts/a.ts", "packages/web/scripts/a.ts"],
            "`{command}`"
        );
    }
}

#[test]
fn lerna_exec_resolves_its_file_in_each_selected_package() {
    const API: &str = "packages/api/scripts/a.ts";
    const WEB: &str = "packages/web/scripts/a.ts";
    let cases: &[(&str, &[&str])] = &[
        ("", &[API, WEB]),
        ("--parallel --concurrency 2", &[API, WEB]),
        ("--since main", &[API, WEB]),
        ("--scope web", &[WEB]),
        ("--scope='@acme/*'", &[API]),
        ("--scope '*'", &[WEB]),
        ("--scope web --scope @acme/api", &[API, WEB]),
        ("--scope '!web'", &[API]),
        ("--ignore web", &[API]),
        ("--ignore='@acme/*'", &[WEB]),
        ("--scope web --include-dependencies", &[API, WEB]),
    ];
    for (options, expected) in cases {
        let command = format!("lerna exec {options} -- node scripts/a.ts");
        assert_eq!(sorted_entries(&command, ""), *expected, "`{command}`");
    }
}

#[test]
fn every_workspace_package_resolves_from_a_workspace_package() {
    assert_eq!(
        sorted_entries("pnpm -r exec tsx scripts/a.ts", "packages/api"),
        vec!["../web/scripts/a.ts", "scripts/a.ts"]
    );
    // npm sets the calling package as the default workspace.
    assert_eq!(
        sorted_entries("npm --workspaces exec -- tsx scripts/a.ts", "packages/api"),
        vec!["scripts/a.ts"]
    );
    // npm resolves a workspace path against the calling package.
    assert_eq!(
        sorted_entries("npm exec -w ../web -- tsx scripts/a.ts", "packages/api"),
        vec!["../web/scripts/a.ts"]
    );
    assert!(
        sorted_entries(
            "npm exec -w packages/web -- tsx scripts/a.ts",
            "packages/api"
        )
        .is_empty()
    );
}

#[test]
fn excluding_and_including_selections_narrow_every_package() {
    for (command, expected) in [
        (
            "pnpm --filter '!web' exec tsx scripts/a.ts",
            "packages/api/scripts/a.ts",
        ),
        (
            "pnpm -r --filter '!web' exec tsx scripts/a.ts",
            "packages/api/scripts/a.ts",
        ),
        (
            "pnpm -r --filter web exec tsx scripts/a.ts",
            "packages/web/scripts/a.ts",
        ),
        (
            "yarn workspaces foreach -A --include web exec tsx scripts/a.ts",
            "packages/web/scripts/a.ts",
        ),
        (
            "yarn workspaces foreach -A --exclude web exec tsx scripts/a.ts",
            "packages/api/scripts/a.ts",
        ),
    ] {
        assert_eq!(sorted_entries(command, ""), vec![expected], "`{command}`");
    }
    for command in [
        "yarn workspaces foreach -R exec tsx scripts/a.ts",
        "yarn workspaces foreach --since exec tsx scripts/a.ts",
        "yarn workspaces foreach -A --from web exec tsx scripts/a.ts",
        "yarn workspaces foreach -W exec tsx scripts/a.ts",
    ] {
        assert!(sorted_entries(command, "").is_empty(), "`{command}`");
    }
}

#[test]
fn a_script_call_in_every_workspace_package_resolves_its_file_in_each_package() {
    for command in [
        "pnpm -r run gen -- scripts/a.ts",
        "pnpm -r gen scripts/a.ts",
        "npm --workspaces run gen -- scripts/a.ts",
        "npm run gen -ws -- scripts/a.ts",
        "yarn workspaces foreach -A run gen scripts/a.ts",
        "yarn workspaces run gen scripts/a.ts",
        "yarn workspaces run -s gen scripts/a.ts",
    ] {
        let result = analyze_in_workspace(command, "");
        let mut entries = result.entry_files.clone();
        entries.sort();
        assert_eq!(
            entries,
            vec!["packages/api/scripts/a.ts", "packages/web/scripts/a.ts"],
            "`{command}`"
        );
        assert!(
            result.used_packages.contains("tsx"),
            "`{command}` did not credit tsx: {:?}",
            result.used_packages
        );
    }
}

#[test]
fn a_linter_in_every_workspace_package_makes_no_entry() {
    for command in [
        "pnpm -r exec eslint src/a.ts",
        "pnpm -r run lint -- src/a.ts",
        "yarn workspaces foreach -A run lint src/a.ts",
        "yarn workspaces run lint src/a.ts",
        "npm --workspaces run lint -- src/a.ts",
        "pnpm -C packages/web run lint src/a.ts",
    ] {
        let result = analyze_in_workspace(command, "");
        assert!(
            result.entry_files.is_empty(),
            "`{command}` produced entries: {:?}",
            result.entry_files
        );
        assert!(
            result.used_packages.contains("eslint"),
            "`{command}` did not credit eslint: {:?}",
            result.used_packages
        );
    }
}

#[test]
fn a_script_call_in_a_package_directory_resolves_its_file_there() {
    for command in [
        "pnpm -C packages/web run gen scripts/a.ts",
        "pnpm --dir=packages/web gen scripts/a.ts",
        "npm --prefix packages/web run gen -- scripts/a.ts",
        "npm run gen --prefix packages/web -- scripts/a.ts",
        "yarn --cwd packages/web gen scripts/a.ts",
        "yarn --cwd=packages/web run gen ./scripts/a.ts",
    ] {
        let result = analyze_in_workspace(command, "");
        assert_eq!(
            result.entry_files,
            vec!["packages/web/scripts/a.ts"],
            "`{command}`"
        );
        assert!(
            result.used_packages.contains("tsx"),
            "`{command}` did not credit tsx: {:?}",
            result.used_packages
        );
    }
    assert_eq!(
        sorted_entries("pnpm -C ../web run gen scripts/a.ts", "packages/api"),
        vec!["../web/scripts/a.ts"]
    );
    // A directory that holds no workspace package forwards nothing.
    assert!(sorted_entries("pnpm -C docs run gen scripts/a.ts", "").is_empty());
}

/// The packages of [`workspace_packages`] plus the root package `monorepo`,
/// which declares a `gen` script that runs `tsx`.
fn analyze_with_root(command: &str, package_dir: &str) -> Vec<String> {
    let mut packages = WorkspacePackages::default();
    packages.add_root("monorepo", Some(&scripts_map(&[("gen", "tsx")])));
    packages.add(
        "web",
        "packages/web",
        Some(&scripts_map(&[("gen", "tsx"), ("lint", "eslint")])),
    );
    packages.add(
        "@acme/api",
        "packages/api",
        Some(&scripts_map(&[("gen", "tsx")])),
    );
    let catalog = ScriptCatalog::from_scripts(&scripts_map(&[("check", "node tools/check.js")]))
        .with_workspaces(Arc::new(packages), package_dir);
    let mut entries = analyze_with_catalog(command, &catalog, &["tsx", "eslint"]).entry_files;
    entries.sort();
    entries
}

#[test]
fn yarn_foreach_all_runs_in_the_root_workspace_too() {
    for command in [
        "yarn workspaces foreach -A exec tsx scripts/a.ts",
        "yarn workspaces foreach --all node scripts/a.ts",
        "yarn workspaces foreach -A run gen scripts/a.ts",
    ] {
        assert_eq!(
            analyze_with_root(command, ""),
            vec![
                "packages/api/scripts/a.ts",
                "packages/web/scripts/a.ts",
                "scripts/a.ts"
            ],
            "`{command}`"
        );
    }
    assert_eq!(
        analyze_with_root(
            "yarn workspaces foreach -A exec tsx scripts/a.ts",
            "packages/web"
        ),
        vec!["../../scripts/a.ts", "../api/scripts/a.ts", "scripts/a.ts"]
    );
    assert_eq!(
        analyze_with_root(
            "yarn workspaces foreach -A --exclude . exec tsx scripts/a.ts",
            ""
        ),
        vec!["packages/api/scripts/a.ts", "packages/web/scripts/a.ts"],
        "yarn matches `--exclude` against the workspace directory"
    );
    assert_eq!(
        analyze_with_root(
            "yarn workspaces foreach -A --include 'packages/*' exec tsx scripts/a.ts",
            ""
        ),
        vec!["packages/api/scripts/a.ts", "packages/web/scripts/a.ts"]
    );
}

#[test]
fn only_the_forms_that_select_the_root_package_run_there() {
    for command in [
        "pnpm -r exec tsx scripts/a.ts",
        "npm --workspaces exec -- tsx scripts/a.ts",
        "yarn workspaces run gen scripts/a.ts",
    ] {
        assert_eq!(
            analyze_with_root(command, ""),
            vec!["packages/api/scripts/a.ts", "packages/web/scripts/a.ts"],
            "`{command}` leaves out the root package"
        );
    }
    assert_eq!(
        analyze_with_root("pnpm -r --include-workspace-root exec tsx scripts/a.ts", ""),
        vec![
            "packages/api/scripts/a.ts",
            "packages/web/scripts/a.ts",
            "scripts/a.ts"
        ]
    );
    assert_eq!(
        analyze_with_root("pnpm -w exec tsx scripts/a.ts", "packages/web"),
        vec!["../../scripts/a.ts"]
    );
    assert_eq!(
        analyze_with_root("pnpm --workspace-root run gen scripts/a.ts", "packages/web"),
        vec!["../../scripts/a.ts"]
    );
    assert_eq!(
        analyze_with_root("yarn workspace monorepo gen scripts/a.ts", "packages/web"),
        vec!["../../scripts/a.ts"]
    );
}

#[test]
fn pnpm_include_workspace_root_adds_the_root_to_an_excluding_filter() {
    for command in [
        "pnpm --filter '!web' --include-workspace-root exec tsx scripts/a.ts",
        "pnpm --include-workspace-root --filter '!web' exec tsx scripts/a.ts",
        "pnpm --filter '!web' --include-workspace-root run gen scripts/a.ts",
    ] {
        assert_eq!(
            analyze_with_root(command, ""),
            vec!["packages/api/scripts/a.ts", "scripts/a.ts"],
            "`{command}`"
        );
    }
    assert_eq!(
        analyze_with_root(
            "pnpm --filter web --include-workspace-root exec tsx scripts/a.ts",
            ""
        ),
        vec!["packages/web/scripts/a.ts"],
        "an including filter keeps the root out"
    );
}

#[test]
fn npm_include_workspace_root_adds_the_root_to_a_workspace_selection() {
    for command in [
        "npm exec -ws --include-workspace-root -- tsx scripts/a.ts",
        "npm -ws -iwr exec -- tsx scripts/a.ts",
        "npm --include-workspace-root=true --workspaces exec -- tsx scripts/a.ts",
        "npm run gen --workspaces --include-workspace-root -- scripts/a.ts",
        "npm -iwr run gen -ws -- scripts/a.ts",
    ] {
        assert_eq!(
            analyze_with_root(command, ""),
            vec![
                "packages/api/scripts/a.ts",
                "packages/web/scripts/a.ts",
                "scripts/a.ts"
            ],
            "`{command}`"
        );
    }
    assert_eq!(
        analyze_with_root(
            "npm -w web --include-workspace-root exec -- tsx scripts/a.ts",
            ""
        ),
        vec!["packages/web/scripts/a.ts", "scripts/a.ts"]
    );
    assert_eq!(
        analyze_with_root(
            "npm -ws --include-workspace-root exec -- tsx scripts/a.ts",
            "packages/api"
        ),
        vec!["../../scripts/a.ts", "scripts/a.ts"],
        "`--workspaces` in a workspace package selects that package and the root"
    );
    assert_eq!(
        analyze_with_root(
            "npm -ws --include-workspace-root=false exec -- tsx scripts/a.ts",
            ""
        ),
        vec!["packages/api/scripts/a.ts", "packages/web/scripts/a.ts"]
    );
    assert_eq!(
        analyze_with_root("npm -iwr exec -- tsx scripts/a.ts", "packages/web"),
        vec!["scripts/a.ts"],
        "the flag without a workspace selection runs in the calling package"
    );
}

#[test]
fn yarn_run_flags_keep_the_jest_config_of_the_binary() {
    for command in [
        "run -T jest --config ./jest.config.front.js",
        "run --top-level jest --config ./jest.config.front.js",
        "run -B jest --config ./jest.config.front.js",
        "yarn run -T jest --config ./jest.config.front.js",
        "yarn run --binaries-only jest --config ./jest.config.front.js",
        "yarn run --inspect jest --config ./jest.config.front.js",
        "yarn run --require ./hook.js jest --config ./jest.config.front.js",
    ] {
        let result = analyze(command, &[], &["jest"]);
        let pairs: Vec<(&str, &str)> = result
            .binary_config_files
            .iter()
            .map(|file| (file.binary.as_str(), file.path.as_str()))
            .collect();
        assert_eq!(
            pairs,
            vec![("jest", "./jest.config.front.js")],
            "`{command}`"
        );
        assert!(
            result.used_packages.contains("jest"),
            "`{command}` did not credit jest: {:?}",
            result.used_packages
        );
    }
}

#[test]
fn bare_yarn_run_of_a_declared_script_follows_the_script() {
    let scripts = [("check", "eslint src/a.ts")];
    let result = analyze("run check", &scripts, &["eslint"]);
    assert!(
        result.used_packages.is_empty() && result.entry_files.is_empty(),
        "{:?} {:?}",
        result.used_packages,
        result.entry_files
    );
}

#[test]
fn yarn_run_top_level_and_binaries_only_skip_a_local_script_of_that_name() {
    let scripts = [("jest", "echo local")];
    for command in [
        "run -T jest --config ./jest.config.front.js",
        "yarn run --binaries-only jest --config ./jest.config.front.js",
    ] {
        let result = analyze(command, &scripts, &["jest"]);
        let pairs: Vec<(&str, &str)> = result
            .binary_config_files
            .iter()
            .map(|file| (file.binary.as_str(), file.path.as_str()))
            .collect();
        assert_eq!(
            pairs,
            vec![("jest", "./jest.config.front.js")],
            "`{command}`"
        );
    }
}

#[test]
fn nub_exec_runs_its_binary() {
    for command in [
        "nub exec tsx scripts/a.ts",
        "nub exec --node tsx scripts/a.ts",
        "nub exec --node --no-check tsx scripts/a.ts",
        "nub --silent exec --node tsx scripts/a.ts",
        "nub exec --color=never tsx scripts/a.ts",
        "nub --env-file .env exec tsx scripts/a.ts",
        "nub --env-file=.env --loglevel error --no-env-file exec tsx scripts/a.ts",
        "nub exec -- tsx scripts/a.ts",
        "nubx tsx scripts/a.ts",
        "nubx --node -y -p tsx tsx scripts/a.ts",
        "nubx --env-file-if-exists .env.local --show-warnings tsx scripts/a.ts",
    ] {
        let result = analyze(command, &[], &["tsx"]);
        assert!(
            result.used_packages.contains("tsx"),
            "`{command}` did not credit tsx: {:?}",
            result.used_packages
        );
        assert_eq!(result.entry_files, vec!["scripts/a.ts"], "`{command}`");
    }
}

#[test]
fn nub_exec_of_a_linter_makes_no_entry() {
    let result = analyze("nub exec --node eslint src/a.ts", &[], &["eslint"]);
    assert!(result.used_packages.contains("eslint"));
    assert!(result.entry_files.is_empty(), "{:?}", result.entry_files);
}

#[test]
fn nub_run_follows_the_script_and_forwards_arguments() {
    for command in [
        "nub run lint --format gha",
        "nub run lint -- --format gha",
        "nub run --if-present lint --format gha",
        "nub --loglevel error run lint --format gha",
    ] {
        let result = analyze(
            command,
            &[("lint", "eslint .")],
            &["eslint", "eslint-formatter-gha"],
        );
        assert!(
            result.used_packages.contains("eslint-formatter-gha"),
            "`{command}` did not forward to the script: {:?}",
            result.used_packages
        );
    }
}

#[test]
fn nub_run_never_runs_a_binary() {
    let result = analyze("nub run eslint src/a.ts", &[], &["eslint"]);
    assert!(!result.used_packages.contains("eslint"));
    assert!(result.entry_files.is_empty(), "{:?}", result.entry_files);
}

#[test]
fn nub_selects_workspace_packages_and_directories() {
    for command in [
        "nub exec -r tsx scripts/a.ts",
        "nub exec --recursive --parallel tsx scripts/a.ts",
        "nub exec --workspaces tsx scripts/a.ts",
    ] {
        assert_eq!(
            sorted_entries(command, ""),
            vec!["packages/api/scripts/a.ts", "packages/web/scripts/a.ts"],
            "`{command}`"
        );
    }
    for command in [
        "nub exec --filter web tsx scripts/a.ts",
        "nub exec -F web --node tsx scripts/a.ts",
        "nub exec --workspace=web tsx scripts/a.ts",
        "nub run --filter web gen scripts/a.ts",
        "nub --cwd packages/web exec tsx scripts/a.ts",
    ] {
        assert_eq!(
            sorted_entries(command, ""),
            vec!["packages/web/scripts/a.ts"],
            "`{command}`"
        );
    }
}

#[test]
fn nub_file_runs_and_nubx_binaries_named_like_a_subcommand_keep_their_reading() {
    let result = analyze(
        "nubx run scripts/a.ts",
        &[("run", "node tools/run.js")],
        &[],
    );
    assert!(
        !result.entry_files.contains(&"tools/run.js".to_string()),
        "`nubx run` runs a binary named run, not the script: {:?}",
        result.entry_files
    );
    for command in ["nub scripts/a.ts", "nub --conditions dev scripts/a.ts"] {
        let result = analyze(command, &[], &[]);
        assert_eq!(result.entry_files, vec!["scripts/a.ts"], "`{command}`");
    }
}
