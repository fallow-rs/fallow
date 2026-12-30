//! The files and packages that only the config of a command runner starts.

use super::common::{create_config, create_production_config};

/// The unused files and the unused dependencies of a project.
fn unused(files: &[(&str, &str)]) -> Vec<String> {
    unused_with(files, create_config)
}

fn unused_with(
    files: &[(&str, &str)],
    config: fn(std::path::PathBuf) -> fallow_config::ResolvedConfig,
) -> Vec<String> {
    let dir = tempfile::tempdir().expect("temp dir");
    for (path, contents) in files {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
        std::fs::write(path, contents).expect("write file");
    }
    let results = crate::run(&config(dir.path().to_path_buf())).expect("analysis should succeed");
    let files = results.unused_files.iter().map(|finding| {
        let path = &finding.file.path;
        path.file_name()
            .expect("file name")
            .to_string_lossy()
            .into_owned()
    });
    let dependencies = results.unused_dependencies.iter().map(|f| &f.dep);
    let packages = dependencies
        .chain(results.unused_dev_dependencies.iter().map(|f| &f.dep))
        .map(|dep| dep.package_name.clone());
    let mut unused: Vec<String> = files.chain(packages).collect();
    unused.sort();
    unused
}

#[test]
fn nodemon_exec_credits_the_runner_and_the_start_file() {
    let package = r#"{ "name": "app", "main": "index.js", "scripts": { "dev": "nodemon" },
        "devDependencies": { "nodemon": "3.1.14", "ts-node": "10.9.2", "left-pad": "1.3.0" } }"#;
    let files = [
        ("package.json", package),
        ("index.js", "console.log(1);"),
        ("nodemon.json", r#"{ "exec": "ts-node ./server/app.ts" }"#),
        ("server/app.ts", "console.log(1);"),
        ("server/dead.ts", "console.log(1);"),
    ];
    assert_eq!(unused(&files), ["dead.ts", "left-pad"]);
}

#[test]
fn pm2_apps_credit_their_script_from_cwd() {
    let package = r#"{ "name": "app", "main": "index.js", "scripts": { "start": "pm2 start" },
        "devDependencies": { "pm2": "7.1.4" } }"#;
    let files = [
        ("package.json", package),
        ("index.js", "console.log(1);"),
        (
            "ecosystem.config.js",
            "module.exports = { apps: [
                { name: 'web', script: './server/web.js' },
                { name: 'worker', script: 'worker.js', cwd: './jobs' },
            ] };",
        ),
        ("server/web.js", "console.log(1);"),
        ("jobs/worker.js", "console.log(1);"),
        ("jobs/dead.js", "console.log(1);"),
    ];
    assert_eq!(unused(&files), ["dead.js"]);
}

#[test]
fn mocha_yaml_config_credits_spec_require_and_reporter() {
    let package = r#"{ "name": "app", "main": "index.js", "scripts": { "test": "mocha" },
        "devDependencies": { "mocha": "12.0.3", "ts-node": "10.9.2", "mochawesome": "7.1.3" } }"#;
    let files = [
        ("package.json", package),
        ("index.js", "console.log(1);"),
        (
            ".mocharc.yml",
            "require:\n  - ts-node/register\n  - ./setup/hooks.js\nspec: checks/**/*.js\nreporter: mochawesome\n",
        ),
        ("setup/hooks.js", "console.log(1);"),
        ("setup/dead.js", "console.log(1);"),
        ("checks/a.js", "console.log(1);"),
    ];
    assert_eq!(unused(&files), ["dead.js"]);
}

#[test]
fn mocha_package_json_config_credits_file_spec_and_ui() {
    let package = r#"{
        "name": "app",
        "main": "index.js",
        "scripts": { "test": "mocha" },
        "devDependencies": { "mocha": "12.0.3", "mocha-ui-custom": "1.0.0" },
        "mocha": {
            "spec": "checks/**/*.js",
            "file": ["./setup/init.js"],
            "ui": "mocha-ui-custom"
        }
    }"#;
    let files = [
        ("package.json", package),
        ("index.js", "console.log(1);"),
        ("setup/init.js", "console.log(1);"),
        ("setup/dead.js", "console.log(1);"),
        ("checks/a.js", "console.log(1);"),
    ];
    assert_eq!(unused(&files), ["dead.js"]);
}

#[test]
fn mocha_subdirectory_script_config_resolves_paths_from_package_root() {
    let package = r#"{
        "name": "app",
        "main": "index.js",
        "scripts": { "test": "mocha --config config/.mocharc.json" },
        "devDependencies": { "mocha": "12.0.3" }
    }"#;
    let files = [
        ("package.json", package),
        ("index.js", "console.log(1);"),
        (
            "config/.mocharc.json",
            r#"{ "spec": "checks/index", "require": ["./setup/hooks.js"], "file": ["./setup/init.js"] }"#,
        ),
        ("checks/index.js", "console.log(1);"),
        ("setup/hooks.js", "console.log(1);"),
        ("setup/init.js", "console.log(1);"),
        ("setup/dead.js", "console.log(1);"),
    ];
    assert_eq!(unused(&files), ["dead.js"]);
}

#[test]
fn mocha_workspace_shared_script_config_credits_package_dependencies() {
    let root_pkg = r#"{ "private": true, "workspaces": ["packages/*"] }"#;
    let pkg_a = r#"{
        "name": "@ws/a",
        "main": "index.js",
        "scripts": { "test": "mocha --config ../shared/.mocharc.json" },
        "devDependencies": { "mocha": "12.0.3", "ts-node": "10.9.2" }
    }"#;
    let shared_pkg = r#"{ "name": "@ws/shared", "main": "index.js" }"#;
    let files = [
        ("package.json", root_pkg),
        ("packages/a/package.json", pkg_a),
        ("packages/a/index.js", "console.log(1);"),
        ("packages/a/checks/unit.js", "console.log(1);"),
        ("packages/a/checks/dead.js", "console.log(1);"),
        ("packages/shared/package.json", shared_pkg),
        ("packages/shared/index.js", "console.log(1);"),
        (
            "packages/shared/.mocharc.json",
            r#"{ "require": ["ts-node/register"], "spec": "checks/unit" }"#,
        ),
    ];
    assert_eq!(unused(&files), ["dead.js"]);
}

#[test]
fn mocha_script_positional_dir_stays_used_with_mocharc_spec() {
    let package = r#"{
        "name": "app",
        "main": "index.js",
        "scripts": {
            "test": "mocha",
            "test:int": "mocha test/integration",
            "lint": "eslint test/mocha src"
        },
        "devDependencies": { "mocha": "12.0.3" }
    }"#;
    let files = [
        ("package.json", package),
        ("index.js", "console.log(1);"),
        (".mocharc.json", r#"{ "spec": "test/unit/**/*.js" }"#),
        ("test/unit/a.js", "console.log(1);"),
        ("test/integration/b.js", "console.log(1);"),
        ("src/dead.js", "console.log(1);"),
    ];
    assert_eq!(unused(&files), ["dead.js"]);
}

#[test]
fn prisma_seed_credits_the_runner_and_script() {
    for (manifest, config, unused_runner) in [
        (r#""prisma":{"seed":"tsx db/start.ts"},"#, "", "ts-node"),
        (
            "",
            "export default defineConfig({ migrations: { seed: 'ts-node db/start.ts' } });",
            "tsx",
        ),
    ] {
        let package = format!(
            r#"{{"name":"app",{manifest}"devDependencies":{{"prisma":"*","tsx":"*","ts-node":"*"}}}}"#
        );
        let mut files = vec![
            ("package.json", package.as_str()),
            ("index.js", "console.log(1);"),
            ("db/start.ts", "console.log(1);"),
            ("db/dead.ts", "console.log(1);"),
            ("prisma/schema.prisma", ""),
        ];
        if !config.is_empty() {
            files.push(("prisma.config.ts", config));
        }
        assert_eq!(unused(&files), ["dead.ts", unused_runner]);
    }
}

#[test]
fn wireit_commands_credit_the_packages_and_files_that_they_run() {
    let package = r#"{
        "name": "app",
        "main": "index.js",
        "scripts": {
            "build": "wireit",
            "serve": "yarn run -TB wireit",
            "check": "wireit",
            "docs": "../../node_modules/.bin/wireit",
            "lint": "eslint index.js",
            "note": "cross-env CI=1 wireit"
        },
        "wireit": {
            "build": { "command": "premove dist && node tasks/build.js", "dependencies": ["types"] },
            "types": { "command": "shx rm -rf types" },
            "serve": { "command": "http-server public", "service": true },
            "check": { "dependencies": ["build"], "files": ["tasks/**"] },
            "docs": { "command": "typedoc" },
            "lint": { "command": "rollup -c" },
            "note": { "command": "rimraf dist" }
        },
        "devDependencies": {
            "wireit": "0.15.0",
            "premove": "4.0.0",
            "shx": "0.4.0",
            "http-server": "14.1.1",
            "eslint": "10.0.0",
            "rollup": "4.0.0",
            "rimraf": "6.0.0",
            "typedoc": "0.28.0",
            "left-pad": "1.3.0"
        }
    }"#;
    let files = [
        ("package.json", package),
        ("index.js", "console.log(1);"),
        ("tasks/build.js", "console.log(1);"),
        ("tasks/dead.js", "console.log(1);"),
    ];
    // wireit does not accept the scripts of `lint` and `note`, so it never runs
    // their commands.
    assert_eq!(unused(&files), ["dead.js", "left-pad", "rimraf", "rollup"]);
}

#[test]
fn wireit_commands_of_a_workspace_package_run_from_its_directory() {
    let root = r#"{ "private": true, "workspaces": ["packages/*"],
        "devDependencies": { "wireit": "0.15.0", "premove": "4.0.0", "left-pad": "1.3.0" } }"#;
    let package = r#"{ "name": "@ws/a", "main": "index.js", "scripts": { "build": "wireit" },
        "wireit": { "build": { "command": "premove dist && node tasks/build.js" } } }"#;
    let files = [
        ("package.json", root),
        ("packages/a/package.json", package),
        ("packages/a/index.js", "console.log(1);"),
        ("packages/a/tasks/build.js", "console.log(1);"),
        ("packages/a/tasks/dead.js", "console.log(1);"),
    ];
    assert_eq!(unused(&files), ["dead.js", "left-pad"]);
}

#[test]
fn production_mode_treats_a_wireit_command_as_the_same_command_in_scripts() {
    let wireit = r#""scripts": { "build:app": "wireit", "bench": "wireit" }, "wireit": {
        "build:app": { "command": "premove dist && node tasks/build.js" },
        "bench": { "command": "shx ls && node tasks/bench.js" } }"#;
    let scripts = r#""scripts": {
        "build:app": "premove dist && node tasks/build.js",
        "bench": "shx ls && node tasks/bench.js" }"#;
    for commands in [wireit, scripts] {
        let package = format!(
            r#"{{ "name": "app", "main": "index.js", {commands},
                "dependencies": {{ "premove": "4.0.0", "shx": "0.4.0" }} }}"#
        );
        let files = [
            ("package.json", package.as_str()),
            ("index.js", "console.log(1);"),
            ("tasks/build.js", "console.log(1);"),
            ("tasks/bench.js", "console.log(1);"),
            ("tasks/dead.js", "console.log(1);"),
        ];
        // `bench` is not a production script, so its package does not count.
        assert_eq!(
            unused_with(&files, create_production_config),
            ["dead.js", "shx"],
            "{commands}"
        );
    }
}

#[test]
fn a_wireit_command_that_runs_build_output_credits_its_source() {
    let package = r#"{ "name": "app", "main": "index.js", "scripts": { "build": "wireit" },
        "wireit": {
            "build": { "command": "node lib/gen.js", "dependencies": ["check"] },
            "check": { "command": "node lib/check.js" }
        } }"#;
    let files = [
        ("package.json", package),
        (
            "tsconfig.json",
            r#"{ "compilerOptions": { "rootDir": "src", "outDir": "lib" }, "include": ["src"] }"#,
        ),
        ("index.js", "console.log(1);"),
        ("src/gen.ts", "import './helper';"),
        ("src/helper.ts", "console.log(1);"),
        ("src/check.ts", "console.log(1);"),
        ("src/dead.ts", "console.log(1);"),
    ];
    assert_eq!(unused(&files), ["dead.ts"]);
}

#[test]
fn a_wireit_command_that_runs_a_file_in_a_hidden_directory_credits_its_packages() {
    let package = r#"{ "name": "app", "main": "index.js", "scripts": { "build": "wireit" },
        "wireit": { "build": { "command": "node .scripts/gen.js" } },
        "devDependencies": { "wireit": "0.15.0", "rimraf": "6.0.0", "left-pad": "1.3.0" } }"#;
    let files = [
        ("package.json", package),
        ("index.js", "console.log(1);"),
        (".scripts/gen.js", "require('rimraf');"),
    ];
    assert_eq!(unused(&files), ["left-pad"]);
}

#[test]
fn a_tool_that_only_a_wireit_command_calls_activates_its_plugin_in_a_workspace_package() {
    let root = r#"{ "private": true, "workspaces": ["packages/*"],
        "devDependencies": { "wireit": "0.15.0", "mocha": "11.0.0" } }"#;
    let package = r#"{ "name": "@ws/a", "main": "index.js", "scripts": { "test": "wireit" },
        "wireit": { "test": { "command": "mocha" } } }"#;
    let files = [
        ("package.json", root),
        ("packages/a/package.json", package),
        ("packages/a/index.js", "console.log(1);"),
        ("packages/a/test/a.js", "require('./helper');"),
        ("packages/a/test/helper.js", "console.log(1);"),
        ("packages/a/other/dead.js", "console.log(1);"),
    ];
    assert_eq!(unused(&files), ["dead.js"]);
}
