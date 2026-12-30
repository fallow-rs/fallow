//! Each plugin knows every config file name that the current version of its
//! tool reads (issue #7388).

use super::common::create_config;

const HELPER_IMPORT: &str = "import './tools/helper.js';\nexport default {};\n";

struct Tool {
    /// The packages in `devDependencies`: the tool, and the package that only
    /// the config names.
    packages: &'static [&'static str],
    /// The config names that the tool reads.
    names: &'static [&'static str],
    config: &'static str,
}

const TOOLS: &[Tool] = &[
    Tool {
        packages: &["@biomejs/biome", "shared-biome"],
        names: &[".biome.json", ".biome.jsonc"],
        config: r#"{ "extends": ["shared-biome"] }"#,
    },
    Tool {
        packages: &["commit-and-tag-version"],
        names: &[".versionrc.mjs"],
        config: "export default { bumpFiles: [{ filename: 'VERSION', updater: 'tools/helper.js' }] };\n",
    },
    Tool {
        packages: &["@commitlint/cli"],
        names: &[
            "commitlint.config.mts",
            "commitlint.config.cts",
            ".commitlintrc.mjs",
            ".commitlintrc.ts",
            ".commitlintrc.mts",
            ".commitlintrc.cts",
        ],
        config: HELPER_IMPORT,
    },
    Tool {
        packages: &["cypress"],
        names: &["cypress.config.mts", "cypress.config.cts"],
        config: "export default { e2e: { specPattern: 'tools/*.js', supportFile: false } };\n",
    },
    Tool {
        packages: &["danger"],
        names: &[
            "dangerfile.mts",
            "Dangerfile.mts",
            "Dangerfile.mjs",
            "Dangerfile.ts",
            "Dangerfile.js",
        ],
        config: HELPER_IMPORT,
    },
    Tool {
        packages: &["dependency-cruiser"],
        names: &[
            ".dependency-cruiser.ts",
            ".dependency-cruiser.mts",
            ".dependency-cruiser.cts",
        ],
        config: HELPER_IMPORT,
    },
    Tool {
        packages: &["@docusaurus/core"],
        names: &[
            "docusaurus.config.cjs",
            "docusaurus.config.mts",
            "docusaurus.config.cts",
        ],
        config: HELPER_IMPORT,
    },
    Tool {
        packages: &["drizzle-orm"],
        names: &["drizzle.config.json"],
        config: r#"{ "schema": "./tools/helper.js", "dialect": "sqlite" }"#,
    },
    Tool {
        packages: &["@electron-forge/cli"],
        names: &["forge.config.mjs", "forge.config.mts", "forge.config.cts"],
        config: HELPER_IMPORT,
    },
    Tool {
        packages: &["electron-vite"],
        names: &[
            "electron.vite.config.cjs",
            "electron.vite.config.mts",
            "electron.vite.config.cts",
        ],
        config: HELPER_IMPORT,
    },
    Tool {
        packages: &["jest", "jest-junit"],
        names: &["jest.config.mts", "jest.config.cts"],
        config: "export default { reporters: ['default', 'jest-junit'], setupFiles: ['./tools/helper.js'] };\n",
    },
    Tool {
        packages: &["lint-staged", "sort-package-json"],
        names: &[
            "lint-staged.config.mts",
            "lint-staged.config.cts",
            ".lintstagedrc.mts",
            ".lintstagedrc.cts",
        ],
        config: "import './tools/helper.js';\nexport default { 'package.json': 'sort-package-json' };\n",
    },
];

/// The unused files and development dependencies of a project whose only
/// config file is `name`. A biome config names no file, so its project has no
/// helper file.
fn findings(tool: &Tool, name: &str) -> Vec<String> {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    let dependencies: Vec<String> = tool
        .packages
        .iter()
        .map(|package| format!("\"{package}\": \"*\""))
        .collect();
    let manifest = format!(
        r#"{{ "name": "app", "main": "index.js", "devDependencies": {{ {} }} }}"#,
        dependencies.join(", ")
    );
    std::fs::create_dir(root.join("tools")).expect("tools dir");
    for (path, text) in [
        ("package.json", manifest.as_str()),
        ("index.js", ""),
        (name, tool.config),
    ] {
        std::fs::write(root.join(path), text).expect("write file");
    }
    if tool.config.contains("tools/") {
        std::fs::write(root.join("tools/helper.js"), "globalThis.helper = 1;\n").expect("helper");
    }
    let results = crate::run(&create_config(root.to_path_buf())).expect("analysis should succeed");
    let files = results
        .unused_files
        .iter()
        .filter_map(|finding| finding.file.path.file_name()?.to_str())
        .map(str::to_string);
    let packages = results
        .unused_dev_dependencies
        .iter()
        .map(|finding| finding.dep.package_name.clone());
    files.chain(packages).collect()
}

#[test]
fn a_config_name_that_the_tool_reads_gives_no_finding() {
    let mut reported = Vec::new();
    for tool in TOOLS {
        for name in tool.names {
            let findings = findings(tool, name);
            if !findings.is_empty() {
                reported.push((name, findings));
            }
        }
    }
    assert!(reported.is_empty(), "{reported:#?}");
}

#[test]
fn a_config_name_that_the_tool_does_not_read_gives_no_credit() {
    for (package, name) in [
        ("danger", "dangerfile.cts"),
        ("danger", "Dangerfile.cjs"),
        ("commit-and-tag-version", ".versionrc.mts"),
    ] {
        let tool = TOOLS
            .iter()
            .find(|tool| tool.packages[0] == package)
            .expect("tool");
        assert!(
            findings(tool, name).contains(&"helper.js".to_string()),
            "{package} does not read {name}, so nothing loads the helper"
        );
    }
}

#[test]
fn yarn_constraints_reach_helpers_only_from_the_project_root() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"packageManager":"yarn@4.17.1"}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("yarn.config.cjs"),
        "module.exports = require('./rules.cjs')",
    )
    .unwrap();
    std::fs::write(
        root.join("rules.cjs"),
        "module.exports = { constraints() {} }",
    )
    .unwrap();
    std::fs::create_dir(root.join("nested")).unwrap();
    std::fs::write(root.join("nested/yarn.config.cjs"), "module.exports = {}").unwrap();
    let results = crate::run(&create_config(root.clone())).unwrap();
    let unused: Vec<_> = results.unused_files.iter().map(|f| &f.file.path).collect();
    assert_eq!(unused, [&root.join("nested/yarn.config.cjs")]);

    std::fs::write(
        root.join("package.json"),
        r#"{"packageManager":"yarn@1.22.22"}"#,
    )
    .unwrap();
    let classic = crate::run(&create_config(root.clone())).unwrap();
    assert!(
        classic
            .unused_files
            .iter()
            .any(|file| file.file.path == root.join("yarn.config.cjs"))
    );

    // Issue #7997: without `packageManager`, detect Yarn 4+ from root
    // `yarn.lock` `__metadata.version >= 8`.
    std::fs::write(root.join("package.json"), r#"{"name":"app"}"#).unwrap();
    for lockfile_version in [8, 10] {
        std::fs::write(
            root.join("yarn.lock"),
            format!(
                "# This file is generated by running \"yarn install\" inside your project.\n\n__metadata:\n  version: {lockfile_version}\n  cacheKey: 10c0\n"
            ),
        )
        .unwrap();
        let by_lockfile = crate::run(&create_config(root.clone())).unwrap();
        let unused: Vec<_> = by_lockfile
            .unused_files
            .iter()
            .map(|f| &f.file.path)
            .collect();
        assert_eq!(
            unused,
            [&root.join("nested/yarn.config.cjs")],
            "yarn.lock metadata version {lockfile_version}"
        );
    }

    // Yarn 3.8.0 (`version: 6`) must not credit `yarn.config.cjs`.
    std::fs::write(
        root.join("yarn.lock"),
        "# This file is generated by running \"yarn install\" inside your project.\n\n__metadata:\n  version: 6\n  cacheKey: 8\n",
    )
    .unwrap();
    let yarn3 = crate::run(&create_config(root.clone())).unwrap();
    assert!(
        yarn3
            .unused_files
            .iter()
            .any(|file| file.file.path == root.join("yarn.config.cjs"))
    );

    // An explicit non-Yarn-4 `packageManager` takes precedence over `yarn.lock`.
    std::fs::write(root.join("yarn.lock"), "__metadata:\n  version: 10\n").unwrap();
    std::fs::write(
        root.join("package.json"),
        r#"{"packageManager":"yarn@3.8.0"}"#,
    )
    .unwrap();
    let field_wins = crate::run(&create_config(root.clone())).unwrap();
    assert!(
        field_wins
            .unused_files
            .iter()
            .any(|file| file.file.path == root.join("yarn.config.cjs"))
    );
}
