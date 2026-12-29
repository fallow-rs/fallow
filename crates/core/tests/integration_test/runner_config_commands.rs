//! The files and packages that only a nodemon or a PM2 config starts.

use super::common::create_config;

/// The unused files and the unused development dependencies of a project.
fn unused(files: &[(&str, &str)]) -> Vec<String> {
    let dir = tempfile::tempdir().expect("temp dir");
    for (path, contents) in files {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
        std::fs::write(path, contents).expect("write file");
    }
    let results =
        crate::run(&create_config(dir.path().to_path_buf())).expect("analysis should succeed");
    let files = results.unused_files.iter().map(|finding| {
        let path = &finding.file.path;
        path.file_name()
            .expect("file name")
            .to_string_lossy()
            .into_owned()
    });
    let packages = results
        .unused_dev_dependencies
        .iter()
        .map(|finding| finding.dep.package_name.clone());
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
