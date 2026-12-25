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
