use super::common::create_config;

fn run_copied_script_case(source_file: &str, build: &str, start: &str, built: bool) -> Vec<String> {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dunce::canonicalize(dir.path()).expect("canonical root");
    let pkg = serde_json::json!({
        "name": "copied-script",
        "private": true,
        "scripts": {
            "build": build,
            "start": start,
        }
    });
    std::fs::write(root.join("package.json"), pkg.to_string()).expect("write package.json");
    std::fs::write(root.join(".gitignore"), "build\n").expect("write .gitignore");
    let source_path = root.join(source_file);
    if let Some(parent) = source_path.parent() {
        std::fs::create_dir_all(parent).expect("create source parent");
    }
    std::fs::write(&source_path, "console.log('server');\n").expect("write source");
    std::fs::write(root.join("other.js"), "console.log('other');\n").expect("write other.js");
    if built {
        std::fs::create_dir_all(root.join("build")).expect("create build dir");
        std::fs::write(root.join("build/server.js"), "console.log('server');\n")
            .expect("write build/server.js");
        std::fs::write(root.join("build/main.js"), "console.log('server');\n")
            .expect("write build/main.js");
    }

    let results = crate::run(&create_config(root.clone())).expect("analysis should succeed");
    let mut unused: Vec<String> = results
        .unused_files
        .iter()
        .map(|file| {
            file.file
                .path
                .strip_prefix(&root)
                .unwrap_or(&file.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    unused.sort();
    unused
}

#[test]
fn copied_script_source_is_used() {
    for (source_file, build, start) in [
        (
            "server.js",
            "cp server.js build/",
            "cd build && node server.js",
        ),
        ("server.js", "cp server.js build/", "node build/server.js"),
        (
            "src/server.js",
            "cp src/server.js build/",
            "cd build && node server.js",
        ),
        (
            "src/server.js",
            "cp src/server.js build/",
            "node build/server.js",
        ),
        (
            "server.js",
            "cp server.js build/main.js",
            "node build/main.js",
        ),
    ] {
        for built in [false, true] {
            let unused = run_copied_script_case(source_file, build, start, built);
            assert_eq!(
                unused,
                vec!["other.js".to_string()],
                "source={source_file}, build={build:?}, start={start:?}, built={built}"
            );
        }
    }
}

#[test]
fn copied_script_source_needs_a_copy_of_that_file() {
    for build in ["tsc", "cp other.txt build/", "cp server.js dist/"] {
        for built in [false, true] {
            let unused = run_copied_script_case("server.js", build, "node build/server.js", built);
            assert_eq!(
                unused,
                vec!["other.js".to_string(), "server.js".to_string()],
                "build={build:?}, built={built}"
            );
        }
    }
}
