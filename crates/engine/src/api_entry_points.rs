//! The files that `typeAware.apiEntryPoints` selects.

use std::path::{Path, PathBuf};

use fallow_config::ResolvedConfig;

/// File extensions that the companion loads as TypeScript or JavaScript
/// source. A glob match with another extension is not an API entry point.
const SOURCE_EXTENSIONS: [&str; 8] = ["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"];

/// The source paths that `typeAware.apiEntryPoints` selects, sorted and
/// without duplicates. `None` when the list is empty.
///
/// A pattern that names an existing file selects that file. Another pattern
/// is a glob: the walk starts at its literal leading folders, skips
/// `node_modules`, hidden folders and the paths of `ignorePatterns`, and
/// selects each matching TypeScript or JavaScript source file that is not a
/// declaration file. A pattern that selects no file gives its own path under the
/// root, so the type-coupling query reports it as an unresolved entry point.
#[must_use]
pub fn configured_api_entry_paths(config: &ResolvedConfig) -> Option<Vec<PathBuf>> {
    let patterns = &config.type_aware.api_entry_points;
    if patterns.is_empty() {
        return None;
    }
    let mut paths = Vec::new();
    for pattern in patterns {
        let pattern = strip_dot_slash(pattern);
        let before = paths.len();
        let literal = config.root.join(pattern);
        if literal.is_file() {
            paths.push(literal);
        } else {
            push_glob_matches(config, pattern, &mut paths);
            if paths.len() == before {
                paths.push(literal);
            }
        }
    }
    paths.sort();
    paths.dedup();
    Some(paths)
}

fn strip_dot_slash(pattern: &str) -> &str {
    let mut rest = pattern;
    while let Some(stripped) = rest.strip_prefix("./") {
        rest = stripped;
    }
    rest
}

/// The leading path segments of a glob that hold no glob syntax.
fn literal_base(pattern: &str) -> PathBuf {
    let segments = pattern.split('/').collect::<Vec<_>>();
    let folder_count = segments.len().saturating_sub(1);
    segments
        .into_iter()
        .take(folder_count)
        .take_while(|segment| !segment.contains(['*', '?', '[', ']', '{', '}']))
        .collect()
}

fn push_glob_matches(config: &ResolvedConfig, pattern: &str, paths: &mut Vec<PathBuf>) {
    let Some(matcher) = fallow_config::compile_path_glob(pattern)
        .ok()
        .and_then(|glob| fallow_config::try_compile_matcher(&glob).ok())
    else {
        return;
    };
    let base = config.root.join(literal_base(pattern));
    if !base.is_dir() {
        return;
    }
    let root = config.root.as_path();
    let walk = ignore::WalkBuilder::new(&base)
        .standard_filters(false)
        .filter_entry(|entry| {
            entry.depth() == 0
                || !entry.file_type().is_some_and(|kind| kind.is_dir())
                || !is_skipped_directory(entry.file_name())
        })
        .build();
    for entry in walk.filter_map(Result::ok) {
        if entry.file_type().is_none_or(|kind| kind.is_dir()) {
            continue;
        }
        let relative = relative_path(root, entry.path());
        if is_source_file(relative)
            && matcher.is_match(relative)
            && !config.ignore_patterns.is_match(relative)
        {
            paths.push(entry.into_path());
        }
    }
}

fn is_skipped_directory(name: &std::ffi::OsStr) -> bool {
    name == "node_modules" || name.as_encoded_bytes().starts_with(b".")
}

fn is_source_file(path: &Path) -> bool {
    !crate::graph::is_declaration_file_path(path)
        && path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| SOURCE_EXTENSIONS.contains(&extension))
}

fn relative_path<'a>(root: &Path, path: &'a Path) -> &'a Path {
    path.strip_prefix(root).unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::{configured_api_entry_paths, literal_base};
    use fallow_config::{FallowConfig, OutputFormat, ResolvedConfig};
    use std::path::{Path, PathBuf};

    fn project(files: &[&str], config: &str) -> (tempfile::TempDir, ResolvedConfig) {
        let dir = tempfile::tempdir().expect("temp dir");
        for file in files {
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
            std::fs::write(&path, "export const a = 1;\n").expect("write");
        }
        let config_path = dir.path().join(".fallowrc.json");
        std::fs::write(&config_path, config).expect("config");
        let config = FallowConfig::load(&config_path).expect("load").resolve(
            dir.path().to_path_buf(),
            OutputFormat::Json,
            1,
            true,
            true,
            None,
        );
        (dir, config)
    }

    fn relative(root: &Path, paths: &[PathBuf]) -> Vec<String> {
        paths
            .iter()
            .map(|path| {
                path.strip_prefix(root)
                    .expect("under root")
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect()
    }

    #[test]
    fn an_empty_list_selects_no_entry_point() {
        let (_dir, config) = project(&["src/index.ts"], "{}");
        assert_eq!(configured_api_entry_paths(&config), None);
    }

    #[test]
    fn a_glob_skips_dependencies_and_ignored_paths() {
        let (dir, config) = project(
            &[
                "src/api/a.ts",
                "src/api/nested/b.ts",
                "src/api/node_modules/dep/index.ts",
                "src/api/generated/c.ts",
                "src/api/.cache/d.ts",
                "src/internal.ts",
            ],
            r#"{"ignorePatterns":["src/api/generated/**"],"typeAware":{"apiEntryPoints":["./src/api/**/*.ts"]}}"#,
        );
        let paths = configured_api_entry_paths(&config).expect("configured");
        assert_eq!(
            relative(dir.path(), &paths),
            ["src/api/a.ts", "src/api/nested/b.ts"]
        );
    }

    #[test]
    fn a_glob_selects_only_source_files() {
        let (dir, config) = project(
            &[
                "src/a.ts",
                "src/b.tsx",
                "src/c.json",
                "src/d.d.ts",
                "src/e.css",
                "src/f.mjs",
            ],
            r#"{"typeAware":{"apiEntryPoints":["src/**"]}}"#,
        );
        let paths = configured_api_entry_paths(&config).expect("configured");
        assert_eq!(
            relative(dir.path(), &paths),
            ["src/a.ts", "src/b.tsx", "src/f.mjs"]
        );
    }

    #[test]
    fn an_existing_file_wins_over_glob_syntax_in_its_name() {
        let (dir, config) = project(
            &["app/[id]/page.ts"],
            r#"{"typeAware":{"apiEntryPoints":["app/[id]/page.ts"]}}"#,
        );
        let paths = configured_api_entry_paths(&config).expect("configured");
        assert_eq!(relative(dir.path(), &paths), ["app/[id]/page.ts"]);
    }

    #[test]
    fn a_pattern_without_a_match_keeps_its_own_path() {
        let (dir, config) = project(
            &["src/index.ts"],
            r#"{"typeAware":{"apiEntryPoints":["lib/**/*.ts","src/index.ts","src/index.ts"]}}"#,
        );
        let paths = configured_api_entry_paths(&config).expect("configured");
        assert_eq!(
            relative(dir.path(), &paths),
            ["lib/**/*.ts", "src/index.ts"]
        );
    }

    #[test]
    fn the_config_rejects_an_api_entry_point_outside_the_root() {
        let dir = tempfile::tempdir().expect("temp dir");
        let config_path = dir.path().join(".fallowrc.json");
        std::fs::write(
            &config_path,
            r#"{"typeAware":{"apiEntryPoints":["../outside/index.ts"]}}"#,
        )
        .expect("config");
        let error = FallowConfig::load(&config_path).expect_err("traversal");
        assert!(
            format!("{error:#}").contains("typeAware.apiEntryPoints"),
            "{error:#}"
        );
    }

    #[test]
    fn literal_base_stops_at_the_first_glob_segment() {
        assert_eq!(literal_base("src/api/**/*.ts"), PathBuf::from("src/api"));
        assert_eq!(literal_base("src/*/index.ts"), PathBuf::from("src"));
        assert_eq!(literal_base("**/*.api.ts"), PathBuf::new());
        assert_eq!(literal_base("src/index.ts"), PathBuf::from("src"));
        assert_eq!(literal_base("app/[id]/page.tsx"), PathBuf::from("app"));
    }
}
