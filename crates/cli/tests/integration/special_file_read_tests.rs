//! A special file in a project must not stop an analysis. These tests use named
//! pipes, because a wrong read then only waits.

#![cfg(unix)]

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use crate::common::{commit_all, fallow_command, git, output_bounded_with_timeout};

fn make_pipe(path: &Path) {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("parent directory");
    let made = Command::new("mkfifo").arg(path).status().expect("mkfifo");
    assert!(made.success(), "mkfifo {}", path.display());
}

#[test]
fn each_analysis_ends_when_the_project_holds_special_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let write = |name: &str, text: &str| {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("parent directory");
        std::fs::write(path, text).expect("write");
    };
    write(
        "package.json",
        r#"{"name":"p","main":"src/index.ts","scripts":{"build":"sh build.sh && ./tool"}}"#,
    );
    write(
        "src/index.ts",
        "import { a } from './lib';\nimport './pipe';\nimport 'dep';\nconsole.log(a);\n",
    );
    write(
        "src/lib/index.ts",
        "export const a = 1;\nexport const unused = 2;\n",
    );
    git(root, &["init", "-q"]);
    commit_all(root, "init");
    write(
        "src/lib/index.ts",
        "export const a = 3;\nexport const unused = 2;\n",
    );
    for name in [
        "src/pipe.ts",
        "src/lib/package.json",
        "node_modules/dep/package.json",
        "tsconfig.json",
        "build.sh",
        "tool",
    ] {
        make_pipe(&root.join(name));
    }

    for args in [
        &["dead-code"][..],
        &["duplication"],
        &["health"],
        &["security"],
        &["architecture"],
        &["audit", "--base", "HEAD"],
        &["audit", "--base", "HEAD", "--brief"],
    ] {
        let mut command = fallow_command();
        command
            .args(args)
            .args(["--format", "json", "--quiet", "--root"])
            .arg(root);
        let output = output_bounded_with_timeout(&mut command, Duration::from_secs(60));
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            matches!(output.status.code(), Some(0 | 1)),
            "{args:?}: {:?}\n{stdout}\n{stderr}",
            output.status
        );
        if args == ["dead-code"] {
            assert!(stdout.contains("\"unused\""), "{stdout}");
        }
    }
}
