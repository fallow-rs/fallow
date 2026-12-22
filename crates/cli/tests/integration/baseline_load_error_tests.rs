//! A `--baseline` file that does not load gives an error that names the file.

use std::path::Path;

use crate::common::{parse_json, run_fallow_in_root};
use tempfile::TempDir;

const BASELINE: &str = "saved-baseline.json";

/// A project with one entry point, and the path of its baseline file.
fn project() -> (TempDir, String) {
    let project = TempDir::new().expect("temp project");
    let root = project.path();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"baseline-load-error","main":"index.ts"}"#,
    )
    .expect("manifest");
    std::fs::write(root.join("index.ts"), "export const a = 1;\n").expect("entry");
    let baseline = root.join(BASELINE).to_str().expect("UTF-8 path").to_owned();
    (project, baseline)
}

/// The error message of `command` for the file at `baseline`, with forward
/// slashes.
fn baseline_error(command: &str, root: &Path, baseline: &str) -> String {
    let args = ["--baseline", baseline, "--format", "json", "--quiet"];
    let output = run_fallow_in_root(command, root, &args);
    assert_eq!(output.code, 2, "{command}: {}", output.stderr);
    parse_json(&output)["message"]
        .as_str()
        .expect("error message")
        .replace('\\', "/")
}

#[test]
fn a_malformed_baseline_error_names_the_file() {
    let (project, baseline) = project();
    std::fs::write(&baseline, "{").expect("baseline");
    for (command, lead) in [
        ("dead-code", "failed to parse baseline "),
        ("health", "failed to parse health baseline "),
        ("duplication", "failed to apply duplication baseline "),
    ] {
        let message = baseline_error(command, project.path(), &baseline);
        assert!(message.starts_with(lead), "{command}: {message}");
        assert!(
            message.contains(&format!("/{BASELINE}: the baseline is not valid JSON")),
            "{command}: {message}"
        );
    }
}

/// Each command reads a valid baseline that another command saved.
#[test]
fn a_baseline_without_the_section_of_the_command_names_the_file() {
    for (saved_by, command) in [
        ("health", "dead-code"),
        ("dead-code", "health"),
        ("dead-code", "duplication"),
    ] {
        let (project, baseline) = project();
        let saved = run_fallow_in_root(
            saved_by,
            project.path(),
            &["--save-baseline", &baseline, "--quiet"],
        );
        assert!(Path::new(&baseline).is_file(), "{}", saved.stderr);
        let message = baseline_error(command, project.path(), &baseline);
        assert!(
            message.contains(&format!(
                "/{BASELINE}: no {command} section in the baseline"
            )),
            "{command}: {message}"
        );
    }
}
