//! A Dockerfile command names project files by their path in the container.
//! `WORKDIR` and `COPY` map that path to the project (issue #8095).

use super::common::create_config;

/// The unused files and the unused dependencies of a project with the workspace
/// package `apps/worker`. Each finding that a correct command removes has a
/// control that no command names: `orphan.ts` and `unused`.
fn findings(start: &str, dockerfile: &str) -> Vec<String> {
    let dir = tempfile::tempdir().expect("temp project");
    let root = dir.path();
    let manifest = serde_json::json!({
        "name": "root",
        "private": true,
        "workspaces": ["apps/*"],
        "scripts": { "start": start },
    });
    let files = [
        ("package.json", manifest.to_string()),
        ("Dockerfile", format!("FROM node:24\n{dockerfile}")),
        (
            "apps/worker/package.json",
            r#"{"name":"worker","main":"index.ts","dependencies":{"tsx":"4","unused":"1"}}"#.into(),
        ),
        ("apps/worker/index.ts", "console.log('index');\n".into()),
        ("apps/worker/worker.ts", "import './lib';\n".into()),
        ("apps/worker/lib.ts", "console.log('lib');\n".into()),
        ("apps/worker/orphan.ts", "console.log('orphan');\n".into()),
        (
            "apps/web/package.json",
            r#"{"name":"web","main":"index.ts"}"#.into(),
        ),
        ("apps/web/index.ts", "console.log('web');\n".into()),
        ("apps/web/worker.ts", "console.log('other');\n".into()),
    ];
    for (path, content) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, content).expect("write");
    }
    let results = crate::run(&create_config(root.to_path_buf())).expect("analysis");
    let files = results.unused_files.iter().map(|finding| {
        let path = finding.file.path.strip_prefix(root).expect("project file");
        path.to_string_lossy().replace('\\', "/")
    });
    let packages = results
        .unused_dependencies
        .iter()
        .map(|finding| finding.dep.package_name.clone());
    files.chain(packages).collect()
}

/// The findings when a command runs `apps/worker/worker.ts` with `tsx`.
const CREDITED: &[&str] = &["apps/web/worker.ts", "apps/worker/orphan.ts", "unused"];

#[test]
fn a_container_path_credits_the_project_file_behind_it() {
    let wrong: Vec<_> = [
        // The exec form with a `cd` and the builtin `exec`.
        r#"WORKDIR /data
COPY . .
CMD ["sh", "-c", "cd /data/apps/worker && exec tsx worker.ts"]
"#,
        // A shell of its own runs each command of `concurrently`.
        r#"WORKDIR /data
COPY . .
CMD ["sh", "-c", "export PATH=/data/node_modules/.bin:$PATH && exec concurrently -k -n web,worker \"cd /data/apps/web && node index.ts\" \"cd /data/apps/worker && exec tsx worker.ts\""]
"#,
        "COPY . /data\nRUN cd /data/apps/web && cd /data/apps/worker && tsx worker.ts\n",
        "COPY . /data\nRUN cd /data/apps/web && tsx /data/apps/worker/worker.ts\n",
        "COPY . /data\nRUN (tsx /data/apps/worker/worker.ts)\n",
        "COPY . /data\nRUN <<EOF\ncd /data/apps/web\ncd /data/apps/worker\ntsx worker.ts\nEOF\n",
        "COPY . /data\nRUN <<EOF\ncd /data/apps/web\nsh -c \"cd /data/apps/worker && tsx worker.ts\"\nEOF\n",
        "WORKDIR /data\nCOPY . .\nWORKDIR apps/worker\nCMD [\"tsx\", \"worker.ts\"]\n",
        "WORKDIR /data/apps/web\nCOPY . /data\nCMD cd ../worker && tsx worker.ts\n",
        "COPY --chown=node:node [\"apps/worker\", \"/srv/job/\"]\nCMD cd /srv/job && tsx worker.ts\n",
        "COPY --parents apps/worker /srv/\nCMD cd /srv/apps/worker && tsx worker.ts\n",
        // A later stage copies the project from a stage before it.
        "FROM node:24 AS build\nWORKDIR /src\nCOPY . .\nFROM node:24-slim\nWORKDIR /data\nCOPY --from=build /src/apps ./apps\nCMD cd /data/apps/worker && tsx worker.ts\n",
        "FROM node:24 AS base\nWORKDIR /data\nCOPY . .\nFROM base\nCMD cd /data/apps/worker && tsx worker.ts\n",
        "COPY . /src/app\nFROM node:24-slim\nCOPY --from=0 /src /data\nCMD cd /data/app/apps/worker && tsx worker.ts\n",
    ]
    .into_iter()
    .map(|dockerfile| (dockerfile, findings("node .", dockerfile)))
    .filter(|(_, findings)| findings != CREDITED)
    .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The quoted command of a package script follows its own `cd` too.
#[test]
fn a_quoted_command_of_a_script_follows_its_cd() {
    let wrong: Vec<_> = [
        r#"concurrently "cd apps/web && node index.ts" "cd apps/worker && exec tsx worker.ts""#,
        r#"node . ; npx concurrently "cd apps/worker && tsx worker.ts""#,
        r#"sh -c "cd apps/worker && tsx worker.ts""#,
        r#"cd apps/web && sh -c "cd ../worker && tsx worker.ts""#,
    ]
    .into_iter()
    .map(|script| (script, findings(script, "")))
    .filter(|(_, findings)| findings != CREDITED)
    .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A list whose `cd` no reader follows keeps the project root as the start of
/// each path, so `worker.ts` of the root is not the file of the command.
#[test]
fn a_list_with_an_unknown_directory_change_credits_the_named_file() {
    for command in [". ./env.sh", "eval \"$SETUP\"", "pushd lib"] {
        let run = format!(
            "COPY . /data\nRUN cd /data/apps/web && {command} && tsx /data/apps/worker/worker.ts\n"
        );
        assert_eq!(findings("node .", &run), CREDITED, "{command}");
    }
}

/// A container path without a known project directory credits no file.
#[test]
fn an_unknown_container_path_credits_no_file() {
    let run = "CMD cd /data/apps/worker && node worker.ts\n";
    let wrong: Vec<_> = [
        "",
        "WORKDIR /srv\nCOPY . .\n",
        "WORKDIR /data\nCOPY package.json ./\n",
        "WORKDIR $HOME\nCOPY . .\n",
        "WORKDIR /data\nCOPY --from=ghcr.io/acme/app . .\n",
        "COPY . /data\nFROM node:24-slim\nWORKDIR /data\n",
        "COPY apps/web /data/apps/worker\n",
    ]
    .into_iter()
    .map(|dockerfile| {
        (
            dockerfile,
            findings("node .", &format!("{dockerfile}{run}")),
        )
    })
    .filter(|(_, findings)| !findings.contains(&"apps/worker/worker.ts".to_string()))
    .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}
