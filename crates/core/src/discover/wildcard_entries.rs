//! Expansion of wildcard package.json entry targets to entry points.

use std::path::{Path, PathBuf};

use fallow_config::{PackageEntryField, PackageJson};
use fallow_graph::resolve::{MISSING_ONLY_OUTPUT_DIRS, OUTPUT_DIRS, output_source_dirs};
use fallow_types::discover::{DiscoveredFile, EntryPoint, EntryPointSource};
use rustc_hash::FxHashMap;

use crate::plugins::config_parser::lexical_normalize;

/// Lazy view of a workspace package's discovered files, computing the
/// binary-searched slice below `ws_root` only when a wildcard or fallback needs it.
pub(super) struct WorkspaceFileView<'a> {
    ws_root: &'a Path,
    all_files: &'a [DiscoveredFile],
    package_files: Option<&'a super::PackageFiles<'a>>,
    below_ws: Option<&'a [DiscoveredFile]>,
}

impl<'a> WorkspaceFileView<'a> {
    pub(super) const fn new(
        ws_root: &'a Path,
        all_files: &'a [DiscoveredFile],
        package_files: Option<&'a super::PackageFiles<'a>>,
    ) -> Self {
        Self {
            ws_root,
            all_files,
            package_files,
            below_ws: None,
        }
    }

    pub(super) fn below_ws(&mut self) -> &'a [DiscoveredFile] {
        self.below_ws.get_or_insert_with(|| {
            self.package_files
                .map_or(self.all_files, |files| files.below(self.ws_root))
        })
    }

    pub(super) fn expand_wildcard(
        &mut self,
        pkg: &PackageJson,
        pattern: &str,
        field: PackageEntryField,
        entries: &mut Vec<EntryPoint>,
    ) {
        let is_plain_relative = Path::new(pattern).components().all(|c| {
            matches!(
                c,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        });
        let files = if is_plain_relative {
            self.below_ws()
        } else {
            self.all_files
        };
        expand_wildcard_entries(self.ws_root, pkg, pattern, field, files, entries);
    }
}

/// Expand a wildcard package.json entry target to the discovered files it
/// matches. Each match gets the source of `field`, the package.json field
/// that declares the target.
///
/// Follows the Node subpath pattern rule: every `*` in the target stands for
/// the same substring, and that substring can contain `/`. So the target
/// `./src/*.ts` matches `src/top.ts` and also `src/nested/deep.ts`.
///
/// A target in build output also matches its source files, with the rule of
/// [`wildcard_source_patterns`].
///
/// A target at the package root with a JavaScript output suffix, such as
/// `./*.js`, matches every file of that type in the package: configs,
/// scripts and tests too. When its source pattern in `src` matches files,
/// those files are entries, and of the direct matches only the files directly
/// in the package root stay entries. A package that publishes its build output
/// as the package root has no committed JavaScript files there, but a
/// hand-written package exports its root files and keeps helpers in `src`.
pub(super) fn expand_wildcard_entries(
    base: &Path,
    pkg: &PackageJson,
    pattern: &str,
    field: PackageEntryField,
    files: &[DiscoveredFile],
    entries: &mut Vec<EntryPoint>,
) {
    let source = EntryPointSource::from(field);
    let package_root = lexical_normalize(base);
    let mut nested_packages = FxHashMap::default();
    let mut push = |pattern: &str, capture, entries: &mut Vec<EntryPoint>| {
        push_wildcard_matches(
            base,
            &package_root,
            pattern,
            files,
            entries,
            capture,
            &source,
            &mut nested_packages,
        );
    };
    let before = entries.len();
    let root_output = is_root_output_target(pattern);
    if !root_output {
        push(pattern, Capture::Any, entries);
    }
    let has_direct_match = entries.len() > before;
    let svelte_root = svelte_export_root(base, pkg, field);
    for candidate in wildcard_source_patterns(pattern, has_direct_match, svelte_root) {
        let start = entries.len();
        for variant in source_extension_patterns(candidate) {
            push(&variant, Capture::Any, entries);
        }
        if entries.len() > start {
            break;
        }
    }
    if root_output {
        let capture = if entries.len() == before {
            Capture::Any
        } else {
            Capture::SingleSegment
        };
        push(pattern, capture, entries);
    }
}

fn svelte_export_root(
    base: &Path,
    pkg: &PackageJson,
    field: PackageEntryField,
) -> Option<&'static str> {
    if field != PackageEntryField::Exports || !pkg.is_svelte_package() {
        return None;
    }
    // A package can keep helpers under `src/lib` and still publish all of `src`.
    let from_src = pkg
        .scripts
        .iter()
        .flat_map(|scripts| scripts.values())
        .filter(|script| script.contains("svelte-package"))
        .flat_map(|script| crate::scripts::split_shell_operators(script))
        .any(|command| {
            let mut words = command
                .split_whitespace()
                .skip_while(|word| *word != "svelte-package")
                .skip(1);
            while let Some(word) = words.next() {
                let input = match word {
                    "--input" | "-i" => words.next(),
                    _ => word.strip_prefix("--input="),
                };
                if let Some(path) = input {
                    return Path::new(path.trim_matches(['\'', '"']).trim_start_matches("./"))
                        == Path::new("src");
                }
            }
            false
        });
    Some(
        if from_src || !super::project_read::is_probed_dir(&base.join("src/lib")) {
            "src"
        } else {
            "src/lib"
        },
    )
}

/// Whether `pattern` has its first `*` at the package root and ends in a
/// JavaScript output suffix, such as `./*.js` or `./*.d.ts`.
fn is_root_output_target(pattern: &str) -> bool {
    let relative = pattern.trim_start_matches("./");
    relative
        .split('/')
        .next()
        .is_some_and(|first| first.contains('*'))
        && relative.rsplit_once('*').is_some_and(|(_, suffix)| {
            WILDCARD_OUTPUT_SUFFIXES
                .iter()
                .any(|output| suffix.ends_with(output))
        })
}

/// JavaScript output file suffixes that a build makes from a source file.
const WILDCARD_OUTPUT_SUFFIXES: &[&str] =
    &[".d.ts", ".d.mts", ".d.cts", ".js", ".mjs", ".cjs", ".jsx"];

/// Source extensions that a JavaScript output file can come from.
const WILDCARD_SOURCE_EXTENSIONS: &[&str] = &["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"];

/// Map only the directories before the first wildcard. A capture can span
/// multiple directories and each occurrence must match the same substring.
fn wildcard_source_patterns(
    pattern: &str,
    has_direct_match: bool,
    svelte_root: Option<&str>,
) -> Vec<String> {
    let relative = pattern.trim_start_matches("./");
    let Some((literal, _)) = relative.split_once('*') else {
        return Vec::new();
    };
    let Some((dir, _)) = literal.rsplit_once('/') else {
        return if has_direct_match {
            Vec::new()
        } else {
            vec![format!("./src/{relative}")]
        };
    };
    let tail = &relative[dir.len() + 1..];
    let dir = Path::new(dir);
    let patterns = |dirs: &[&str]| {
        output_source_dirs(dir, &[dirs])
            .map(|source| {
                format!(
                    "./{}",
                    source.join(tail).to_string_lossy().replace('\\', "/")
                )
            })
            .collect::<Vec<_>>()
    };
    let mut sources = patterns(OUTPUT_DIRS);
    // svelte-package copies the library tree into one output directory.
    // A subdirectory such as `build` is part of the component path.
    if let Some(input) = svelte_root
        && let Some((root, suffix)) = relative.split_once('/')
        && OUTPUT_DIRS.contains(&root)
    {
        let suffix = suffix
            .strip_suffix(".d.ts")
            .filter(|name| name.ends_with(".svelte"))
            .unwrap_or(suffix);
        let library = format!("./{input}/{suffix}");
        // A Svelte condition can also point to a separate ESM or CommonJS build.
        if sources.len() > 1 {
            sources.insert(0, library);
            return sources;
        }
        return vec![library];
    }
    if !has_direct_match {
        sources.extend(patterns(MISSING_ONLY_OUTPUT_DIRS));
    }
    sources
}

/// A JavaScript build can change a source extension or emit a declaration.
fn source_extension_patterns(source_pattern: String) -> Vec<String> {
    let Some(star) = source_pattern.rfind('*') else {
        return Vec::new();
    };
    let (head, suffix) = source_pattern.split_at(star + 1);
    match WILDCARD_OUTPUT_SUFFIXES
        .iter()
        .find_map(|output| suffix.strip_suffix(output))
    {
        Some(stem) => WILDCARD_SOURCE_EXTENSIONS
            .iter()
            .map(|extension| format!("{head}{stem}.{extension}"))
            .collect(),
        None => vec![source_pattern],
    }
}

/// The substrings that a `*` of a wildcard target can stand for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Capture {
    /// Any non-empty substring, also with `/`, as Node resolves it.
    Any,
    /// A non-empty substring without `/`.
    SingleSegment,
}

/// Push the discovered files that match one wildcard target, each with
/// `source`.
#[expect(
    clippy::too_many_arguments,
    reason = "shares normalized package root and nested-package cache across pattern expansions"
)]
fn push_wildcard_matches(
    base: &Path,
    package_root: &Path,
    pattern: &str,
    files: &[DiscoveredFile],
    entries: &mut Vec<EntryPoint>,
    capture: Capture,
    source: &EntryPointSource,
    nested_packages: &mut FxHashMap<PathBuf, bool>,
) {
    let target = lexical_normalize(&base.join(pattern));
    let literal_dir: PathBuf = target
        .components()
        .take_while(|component| !component.as_os_str().to_string_lossy().contains('*'))
        .collect();
    let target = target.to_string_lossy().replace('\\', "/");
    let parts: Vec<&str> = target.split('*').collect();
    for file in files {
        if !file.path.starts_with(&literal_dir) {
            continue;
        }
        let raw = file.path.to_string_lossy();
        let path: std::borrow::Cow<'_, str> = if raw.contains('\\') {
            std::borrow::Cow::Owned(raw.replace('\\', "/"))
        } else {
            raw
        };
        let Some(captured) = subpath_capture(&path, &parts) else {
            continue;
        };
        if (capture == Capture::Any || !captured.contains('/'))
            && !is_in_nested_package(&file.path, package_root, nested_packages)
        {
            entries.push(EntryPoint {
                path: file.path.clone(),
                source: source.clone(),
            });
        }
    }
}

/// Whether `file` belongs to a package below `package_root`: a directory
/// between the two has a `package.json` with a `name`. A `*` can match `/`,
/// so `./*.js` of the root package also matches the files of nested workspace
/// packages, which the root package does not export.
///
/// A `package.json` without a `name` is not a package. Component libraries
/// put one in each component directory to set `sideEffects` or `main`, and
/// the files of that directory stay part of the package.
fn is_in_nested_package(
    file: &Path,
    package_root: &Path,
    cache: &mut FxHashMap<PathBuf, bool>,
) -> bool {
    let mut dir = file.parent();
    while let Some(current) = dir {
        if current == package_root || !current.starts_with(package_root) {
            return false;
        }
        let is_package = *cache
            .entry(current.to_path_buf())
            .or_insert_with(|| is_named_package(current));
        if is_package {
            return true;
        }
        dir = current.parent();
    }
    false
}

fn is_named_package(dir: &Path) -> bool {
    let manifest = dir.join("package.json");
    manifest.is_file() && PackageJson::load(&manifest).is_ok_and(|pkg| pkg.name.is_some())
}

/// The substring that stands for every `*` when `path` matches a target split
/// at its `*` characters. Every `*` must stand for the same non-empty
/// substring.
fn subpath_capture<'a>(path: &'a str, parts: &[&str]) -> Option<&'a str> {
    let [prefix, .., suffix] = parts else {
        return None;
    };
    if !path.starts_with(prefix) || !path.ends_with(suffix) {
        return None;
    }
    let literal_len: usize = parts.iter().map(|part| part.len()).sum();
    let stars = parts.len() - 1;
    let captured_len = path.len().checked_sub(literal_len)?;
    if captured_len == 0 || captured_len % stars != 0 {
        return None;
    }
    let capture = path.get(prefix.len()..prefix.len() + captured_len / stars)?;
    (stars == 1 || parts.join(capture) == path).then_some(capture)
}

/// The sub-package directories that the `exports` keys of the root
/// `package.json` name. A directory must resolve inside the canonical root
/// before the search reads its `package.json`.
pub(super) fn exports_package_dirs(
    root: &Path,
    canonical_root: &Path,
    names: &[String],
) -> Vec<PathBuf> {
    names
        .iter()
        .map(|name| root.join(name))
        .filter(|dir| dir.is_dir())
        .filter(|dir| fallow_io::read_guard::is_inside_root(canonical_root, dir))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn exports_package_dirs_stay_inside_the_root() {
        let outside = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        std::fs::create_dir(root.join("compat")).unwrap();
        std::os::unix::fs::symlink(outside.path(), root.join("linked")).unwrap();
        let dirs = exports_package_dirs(&root, &root, &["compat".to_owned(), "linked".to_owned()]);
        assert_eq!(dirs, vec![root.join("compat")]);
    }
    use fallow_types::discover::FileId;

    fn discovered_files_under(root: &Path) -> Vec<DiscoveredFile> {
        let mut paths = Vec::new();
        let mut pending = vec![root.to_path_buf()];
        while let Some(dir) = pending.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    pending.push(path);
                } else {
                    paths.push(path);
                }
            }
        }
        paths.sort();
        paths
            .into_iter()
            .enumerate()
            .map(|(index, path)| DiscoveredFile {
                id: FileId(u32::try_from(index).unwrap()),
                path,
                size_bytes: 1,
            })
            .collect()
    }

    fn entry_names(entries: &[EntryPoint], root: &Path) -> Vec<String> {
        let mut names: Vec<String> = entries
            .iter()
            .map(|ep| {
                ep.path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        names.sort();
        names
    }

    #[test]
    fn expands_wildcard_css_entries() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let themes = dir.path().join("src").join("themes");
        std::fs::create_dir_all(&themes).unwrap();
        std::fs::write(themes.join("dark.css"), ":root { --bg: #000; }").unwrap();
        std::fs::write(themes.join("light.css"), ":root { --bg: #fff; }").unwrap();

        let files = discovered_files_under(dir.path());
        let mut entries = Vec::new();
        expand_wildcard_entries(
            dir.path(),
            &PackageJson::default(),
            "./src/themes/*.css",
            PackageEntryField::Exports,
            &files,
            &mut entries,
        );

        assert_eq!(entries.len(), 2, "should expand wildcard to 2 CSS files");
        let paths: Vec<String> = entries
            .iter()
            .map(|ep| ep.path.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert!(paths.contains(&"dark.css".to_string()));
        assert!(paths.contains(&"light.css".to_string()));
        assert!(
            entries
                .iter()
                .all(|ep| matches!(ep.source, EntryPointSource::PackageJsonExports))
        );
    }

    #[test]
    fn wildcard_does_not_match_nonexistent_files() {
        let dir = tempfile::tempdir().expect("create temp dir");
        std::fs::create_dir_all(dir.path().join("src/themes")).unwrap();

        let files = discovered_files_under(dir.path());
        let mut entries = Vec::new();
        expand_wildcard_entries(
            dir.path(),
            &PackageJson::default(),
            "./src/themes/*.css",
            PackageEntryField::Exports,
            &files,
            &mut entries,
        );

        assert!(
            entries.is_empty(),
            "should return empty when no files match the wildcard"
        );
    }

    #[test]
    fn wildcard_only_matches_specified_extension() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let themes = dir.path().join("src").join("themes");
        std::fs::create_dir_all(&themes).unwrap();
        std::fs::write(themes.join("dark.css"), ":root {}").unwrap();
        std::fs::write(themes.join("index.ts"), "export {};").unwrap();

        let files = discovered_files_under(dir.path());
        let mut entries = Vec::new();
        expand_wildcard_entries(
            dir.path(),
            &PackageJson::default(),
            "./src/themes/*.css",
            PackageEntryField::Exports,
            &files,
            &mut entries,
        );

        assert_eq!(entries.len(), 1, "should only match CSS files");
        assert!(
            entries[0]
                .path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .ends_with(".css")
        );
    }

    #[test]
    fn wildcard_matches_files_in_nested_directories() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let src = dir.path().join("src");
        std::fs::create_dir_all(src.join("nested/deeper")).unwrap();
        std::fs::write(src.join("top.ts"), "export {};").unwrap();
        std::fs::write(src.join("nested/deep.ts"), "export {};").unwrap();
        std::fs::write(src.join("nested/deeper/leaf.ts"), "export {};").unwrap();
        std::fs::write(src.join("nested/helper.js"), "export {};").unwrap();
        std::fs::write(dir.path().join("outside.ts"), "export {};").unwrap();

        let files = discovered_files_under(dir.path());
        let mut entries = Vec::new();
        expand_wildcard_entries(
            dir.path(),
            &PackageJson::default(),
            "./src/*.ts",
            PackageEntryField::Exports,
            &files,
            &mut entries,
        );

        assert_eq!(
            entry_names(&entries, dir.path()),
            vec![
                "src/nested/deep.ts",
                "src/nested/deeper/leaf.ts",
                "src/top.ts"
            ],
        );
    }

    #[test]
    fn wildcard_without_suffix_matches_every_nested_file() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let src = dir.path().join("src");
        std::fs::create_dir_all(src.join("a/b")).unwrap();
        std::fs::write(src.join("top.ts"), "export {};").unwrap();
        std::fs::write(src.join("a/b/orphan.tsx"), "export {};").unwrap();
        std::fs::write(dir.path().join("index.ts"), "export {};").unwrap();

        let files = discovered_files_under(dir.path());
        let mut entries = Vec::new();
        expand_wildcard_entries(
            dir.path(),
            &PackageJson::default(),
            "./src/*",
            PackageEntryField::Exports,
            &files,
            &mut entries,
        );

        assert_eq!(
            entry_names(&entries, dir.path()),
            vec!["src/a/b/orphan.tsx", "src/top.ts"],
        );
    }

    fn source_patterns(pattern: &str, has_direct_match: bool) -> Vec<String> {
        wildcard_source_patterns(pattern, has_direct_match, None)
            .into_iter()
            .flat_map(source_extension_patterns)
            .collect()
    }

    #[test]
    fn wildcard_source_patterns_map_output_dirs_to_src() {
        assert_eq!(source_patterns("./dist/*.d.ts", true)[0], "./src/*.ts");
        assert_eq!(
            source_patterns("./esm/*.mjs", false),
            WILDCARD_SOURCE_EXTENSIONS
                .iter()
                .map(|extension| format!("./src/*.{extension}"))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            source_patterns("./packages/ui/dist/*", true),
            vec!["./packages/ui/src/*"]
        );
    }

    #[test]
    fn svelte_package_preserves_the_path_below_the_output_directory() {
        for (target, expected) in [
            ("./dist/*", "./src/lib/*"),
            ("./dist/build/*.svelte.d.ts", "./src/lib/build/*.svelte"),
        ] {
            assert_eq!(
                wildcard_source_patterns(target, false, Some("src/lib")),
                [expected]
            );
        }
    }

    #[test]
    fn wildcard_source_patterns_keep_present_lib_and_root_targets() {
        assert!(source_patterns("./lib/*.js", true).is_empty());
        assert_eq!(source_patterns("./lib/*.js", false)[0], "./src/*.ts");
        assert!(source_patterns("./*.js", true).is_empty());
        assert_eq!(source_patterns("./*.js", false)[0], "./src/*.ts");
        assert!(source_patterns("./themes/*.css", false).is_empty());
    }

    #[test]
    fn wildcard_with_several_stars_requires_one_substring() {
        let dir = tempfile::tempdir().expect("create temp dir");
        std::fs::create_dir_all(dir.path().join("src/button")).unwrap();
        std::fs::create_dir_all(dir.path().join("src/card")).unwrap();
        std::fs::write(dir.path().join("src/button/button.ts"), "export {};").unwrap();
        std::fs::write(dir.path().join("src/card/other.ts"), "export {};").unwrap();

        let files = discovered_files_under(dir.path());
        let mut entries = Vec::new();
        expand_wildcard_entries(
            dir.path(),
            &PackageJson::default(),
            "./src/*/*.ts",
            PackageEntryField::Exports,
            &files,
            &mut entries,
        );

        assert_eq!(
            entry_names(&entries, dir.path()),
            vec!["src/button/button.ts"],
        );
    }

    #[test]
    fn root_output_target_prefers_source_over_unrelated_js_files() {
        let dir = tempfile::tempdir().expect("create temp dir");
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::create_dir_all(dir.path().join("scripts")).unwrap();
        std::fs::write(dir.path().join("src/middleware.ts"), "export {};").unwrap();
        std::fs::write(dir.path().join("scripts/orphan.js"), "export {};").unwrap();

        let files = discovered_files_under(dir.path());
        let mut entries = Vec::new();
        expand_wildcard_entries(
            dir.path(),
            &PackageJson::default(),
            "./*.js",
            PackageEntryField::Exports,
            &files,
            &mut entries,
        );

        assert_eq!(entry_names(&entries, dir.path()), vec!["src/middleware.ts"],);
    }

    #[test]
    fn root_output_target_keeps_root_files_of_hand_written_package() {
        let dir = tempfile::tempdir().expect("create temp dir");
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::create_dir_all(dir.path().join("scripts")).unwrap();
        std::fs::write(dir.path().join("foo.js"), "import './src/impl.js';").unwrap();
        std::fs::write(dir.path().join("bar.js"), "export {};").unwrap();
        std::fs::write(dir.path().join("src/impl.js"), "export {};").unwrap();
        std::fs::write(dir.path().join("scripts/orphan.js"), "export {};").unwrap();

        let files = discovered_files_under(dir.path());
        let mut entries = Vec::new();
        expand_wildcard_entries(
            dir.path(),
            &PackageJson::default(),
            "./*.js",
            PackageEntryField::Exports,
            &files,
            &mut entries,
        );

        assert_eq!(
            entry_names(&entries, dir.path()),
            vec!["bar.js", "foo.js", "src/impl.js"],
        );
    }

    #[test]
    fn root_output_target_without_source_matches_files_on_disk() {
        let dir = tempfile::tempdir().expect("create temp dir");
        std::fs::write(dir.path().join("plugin.js"), "export {};").unwrap();

        let files = discovered_files_under(dir.path());
        let mut entries = Vec::new();
        expand_wildcard_entries(
            dir.path(),
            &PackageJson::default(),
            "./*.js",
            PackageEntryField::Exports,
            &files,
            &mut entries,
        );

        assert_eq!(entry_names(&entries, dir.path()), vec!["plugin.js"]);
    }

    #[test]
    fn wildcard_keeps_files_under_package_json_without_name() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let button = dir.path().join("src/Button");
        std::fs::create_dir_all(&button).unwrap();
        std::fs::write(
            button.join("package.json"),
            r#"{"sideEffects":false,"main":"./index.ts"}"#,
        )
        .unwrap();
        std::fs::write(button.join("index.ts"), "export {};").unwrap();

        let files = discovered_files_under(dir.path());
        let mut entries = Vec::new();
        expand_wildcard_entries(
            dir.path(),
            &PackageJson::default(),
            "./src/*/index.ts",
            PackageEntryField::Exports,
            &files,
            &mut entries,
        );

        assert_eq!(
            entry_names(&entries, dir.path()),
            vec!["src/Button/index.ts"],
        );
    }

    #[test]
    fn root_wildcard_skips_files_of_named_nested_packages() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let nested = dir.path().join("packages/a");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(nested.join("package.json"), r#"{"name":"a"}"#).unwrap();
        std::fs::write(nested.join("index.js"), "export {};").unwrap();
        std::fs::write(dir.path().join("src/top.ts"), "export {};").unwrap();

        let files = discovered_files_under(dir.path());
        let mut entries = Vec::new();
        expand_wildcard_entries(
            dir.path(),
            &PackageJson::default(),
            "./*",
            PackageEntryField::Exports,
            &files,
            &mut entries,
        );

        assert_eq!(entry_names(&entries, dir.path()), vec!["src/top.ts"]);
    }

    #[test]
    fn workspace_wildcards_use_package_slice_for_plain_relative_and_all_files_for_parent() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let ws_root = dir.path().join("packages/a");
        let sibling = dir.path().join("packages/shared");
        std::fs::create_dir_all(ws_root.join("src")).unwrap();
        std::fs::create_dir_all(&sibling).unwrap();
        std::fs::write(ws_root.join("src/index.ts"), "export {};").unwrap();
        std::fs::write(sibling.join("helper.ts"), "export {};").unwrap();

        let files = discovered_files_under(dir.path());
        let package_files = super::super::PackageFiles::new(&files);
        let pkg: PackageJson =
            serde_json::from_str(r#"{"name":"a","exports":{"./*":"./src/*.ts"}}"#)
                .expect("parse pkg");
        let packages = std::sync::Arc::default();
        let runtime_seeds = super::super::RuntimeScriptSeeds::default();
        let discovery = super::super::discover_workspace_package_entry_points(
            &ws_root,
            &files,
            Some(&package_files),
            Some(&pkg),
            crate::scripts::IgnoredCommandEntries::NONE,
            super::super::ScriptWorkspaces {
                packages: &packages,
                project_root: dir.path(),
                runtime_seeds: &runtime_seeds,
                discovered: None,
            },
        );
        assert_eq!(
            entry_names(&discovery.entries, dir.path()),
            vec!["packages/a/src/index.ts"]
        );

        let mut view = WorkspaceFileView::new(&ws_root, &files, Some(&package_files));
        let mut parent_entries = Vec::new();
        view.expand_wildcard(
            &pkg,
            "../shared/*.ts",
            PackageEntryField::Exports,
            &mut parent_entries,
        );
        assert_eq!(
            entry_names(&parent_entries, dir.path()),
            vec!["packages/shared/helper.ts"]
        );
    }
}
