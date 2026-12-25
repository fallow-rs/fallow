//! The error of a coverage map that does not parse.

use std::path::Path;

/// The formats that `--coverage` reads. A file of another format, such as an
/// LCOV `lcov.info`, fails as JSON, and the parser message does not say why.
const SUPPORTED_FORMATS: &str = "Supported formats: Istanbul JSON (coverage-final.json) and raw V8 \
     coverage JSON (NODE_V8_COVERAGE). LCOV is not supported";

/// The text for `error` in the coverage map at `file`.
///
/// A coverage path can name a file outside the project. The text then names
/// the file and the position only. The message of the parser can show a value
/// or a field name of that file. The config loader has the same
/// policy for a file outside the project.
pub(in crate::health) fn parse_error(
    kind: &str,
    file: &Path,
    project_root: Option<&Path>,
    error: &serde_json::Error,
) -> String {
    let outside = project_root.is_some_and(|root| {
        let project = fallow_config::project_scope_base(root);
        !fallow_io::read_guard::is_inside_root(&project, file)
    });
    let file = file.display();
    if !outside {
        return format!("failed to parse {kind} {file}: {error}. {SUPPORTED_FORMATS}");
    }
    format!(
        "failed to parse {kind} {file}: the file is not a valid coverage map at line \
         {} column {}. The text of a file outside the project is not shown. {SUPPORTED_FORMATS}",
        error.line(),
        error.column()
    )
}

#[cfg(test)]
mod tests {
    use super::super::load_istanbul_coverage_for_sources;

    const SECRET_MAP: &str = r#"{"secretField": "HUNTER2SECRET"}"#;

    fn load_error(root: &std::path::Path, map: &std::path::Path) -> String {
        load_istanbul_coverage_for_sources(map, None, Some(root), None, false)
            .err()
            .expect("the map must not parse")
    }

    #[test]
    fn a_map_outside_the_project_shows_the_position_only() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("project");
        std::fs::create_dir_all(&root).expect("project dir");
        let map = dir.path().join("secret.json");
        std::fs::write(&map, SECRET_MAP).expect("map");

        for given in [map, std::path::PathBuf::from("../secret.json")] {
            let error = load_error(&root, &given);
            assert!(error.contains("secret.json"), "{error}");
            assert!(error.contains("line 1 column"), "{error}");
            assert!(error.ends_with(super::SUPPORTED_FORMATS), "{error}");
            assert!(!error.contains("HUNTER2SECRET"), "{error}");
            assert!(!error.contains("secretField"), "{error}");
        }
    }

    #[test]
    fn a_map_inside_the_project_keeps_the_parser_message() {
        let dir = tempfile::tempdir().expect("temp dir");
        let map = dir.path().join("coverage-final.json");
        std::fs::write(&map, SECRET_MAP).expect("map");

        let error = load_error(dir.path(), &map);
        assert!(error.contains("invalid type"), "{error}");
    }
}
