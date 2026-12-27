//! Cross-platform path classification helpers.
//!
//! Rust's [`std::path::Path::is_absolute`] uses platform-specific semantics:
//! on Unix a path starting with `/` is absolute, while on Windows a path needs
//! a drive prefix (`C:\foo`) or a UNC root (`\\?\C:\foo`). A POSIX-style
//! absolute path like `/project/foo.ts` returns `false` from `is_absolute()`
//! on Windows, which breaks code that conditionally joins relative paths
//! against a root.
//!
//! Use these helpers whenever input paths may originate from user-supplied
//! data shared across CI runners, config files, source maps, or diff output.

use std::path::{Component, Path};

/// Returns `true` if `path` is anchored under either platform's path
/// conventions.
///
/// Recognises host-absolute paths, POSIX-style rooted paths (`/foo`), and
/// Windows drive-prefixed paths (`C:\foo`, `c:/foo`) regardless of the host OS.
pub fn is_absolute_path_any_platform(path: &Path) -> bool {
    if path.is_absolute() {
        return true;
    }
    if matches!(path.components().next(), Some(Component::RootDir)) {
        return true;
    }
    looks_like_windows_drive_absolute(path.as_os_str().as_encoded_bytes())
}

/// Returns `true` if `value` looks like a Windows-style absolute path
/// with a drive letter, colon, and path separator.
///
/// This string-shaped variant is useful before constructing a [`Path`].
pub fn looks_like_windows_absolute_path(value: &str) -> bool {
    looks_like_windows_drive_absolute(value.as_bytes())
}

/// Renders `path` relative to `root` with forward slashes.
///
/// A path outside `root` keeps its full form. A path equal to `root` gives an
/// empty string. The slash normalisation keeps the output the same on all
/// platforms, so every message and report that shows a root-relative path must
/// use this helper.
#[must_use]
pub fn display_relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string()
        .replace('\\', "/")
}

fn looks_like_windows_drive_absolute(bytes: &[u8]) -> bool {
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\')
}

/// Directory names whose contents are commonly consumed through paths
/// fallow's static graph cannot see: Vitest / Jest `__mocks__` aliases,
/// Playwright / Cypress e2e suites, published-package `examples`, and
/// fixture / golden harnesses wired up by a build step. Removing an
/// `export` from a file under any of these is low confidence: `fallow fix`
/// withholds the rewrite, and the finding has the confidence reason
/// `off_graph_consumer_dir`.
///
/// Matched against every directory component of the file's
/// project-root-relative path.
///
/// Deliberately EXCLUDED (documented so the set does not silently grow):
/// `test` / `tests` / `__tests__` (genuinely-dead test helpers are common
/// and SHOULD auto-remove), bare `mocks` (too generic), `stories` /
/// `.storybook` (frequently a declared entry point, so skipping would
/// regress). Issue #602.
const OFF_GRAPH_CONSUMER_DIRS: &[&str] = &[
    "__mocks__",
    "__fixtures__",
    "fixtures",
    "e2e",
    "e2e-tests",
    "cypress",
    "playwright",
    "examples",
    "evals",
    "golden",
];

/// Whether a directory in `relative`, the path of a file below the project
/// root, is an off-graph consumer surface such as `e2e` or `fixtures`. The file
/// name does not count, so a script `bin/e2e` is not a match.
#[must_use]
pub fn is_off_graph_consumer_path(relative: &Path) -> bool {
    relative
        .parent()
        .into_iter()
        .flat_map(Path::components)
        .any(|component| {
            component
                .as_os_str()
                .to_str()
                .is_some_and(|segment| OFF_GRAPH_CONSUMER_DIRS.contains(&segment))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_relative_strips_root_prefix() {
        assert_eq!(
            display_relative(Path::new("/project"), Path::new("/project/src/a.ts")),
            "src/a.ts"
        );
    }

    #[test]
    fn display_relative_keeps_path_outside_root() {
        assert_eq!(
            display_relative(Path::new("/project"), Path::new("/other/a.ts")),
            "/other/a.ts"
        );
    }

    #[test]
    fn display_relative_normalises_backslashes() {
        assert_eq!(
            display_relative(Path::new("/project"), Path::new(r"packages\ui\a.ts")),
            "packages/ui/a.ts"
        );
    }

    #[test]
    fn display_relative_of_root_is_empty() {
        assert_eq!(
            display_relative(Path::new("/project"), Path::new("/project")),
            ""
        );
    }

    #[test]
    fn posix_style_root_is_absolute_on_any_platform() {
        assert!(is_absolute_path_any_platform(Path::new(
            "/project/src/a.ts"
        )));
        assert!(is_absolute_path_any_platform(Path::new("/foo")));
        assert!(is_absolute_path_any_platform(Path::new("/")));
    }

    #[test]
    fn windows_drive_letter_is_absolute_on_any_platform() {
        assert!(is_absolute_path_any_platform(Path::new(
            "C:\\project\\src\\a.ts"
        )));
        assert!(is_absolute_path_any_platform(Path::new(
            "C:/project/src/a.ts"
        )));
        assert!(is_absolute_path_any_platform(Path::new("d:/foo")));
    }

    #[test]
    fn relative_paths_return_false() {
        assert!(!is_absolute_path_any_platform(Path::new("src/a.ts")));
        assert!(!is_absolute_path_any_platform(Path::new("./src/a.ts")));
        assert!(!is_absolute_path_any_platform(Path::new("../parent/a.ts")));
        assert!(!is_absolute_path_any_platform(Path::new("a.ts")));
        assert!(!is_absolute_path_any_platform(Path::new("")));
    }

    #[test]
    fn looks_like_windows_absolute_path_recognises_drive_shapes() {
        assert!(looks_like_windows_absolute_path("C:\\foo"));
        assert!(looks_like_windows_absolute_path("c:/foo"));
        assert!(looks_like_windows_absolute_path("Z:/very/deep/path.ts"));
        assert!(!looks_like_windows_absolute_path("/foo"));
        assert!(!looks_like_windows_absolute_path("src/foo"));
        assert!(!looks_like_windows_absolute_path("C:"));
        assert!(!looks_like_windows_absolute_path("CC:/foo"));
        assert!(!looks_like_windows_absolute_path(""));
    }

    #[test]
    fn is_off_graph_consumer_path_matches_every_listed_dir() {
        for dir in OFF_GRAPH_CONSUMER_DIRS {
            let p = format!("src/{dir}/file.ts");
            assert!(
                is_off_graph_consumer_path(Path::new(&p)),
                "{dir} should match"
            );
        }
        assert!(is_off_graph_consumer_path(Path::new(
            "packages/app/e2e/utils/helper.ts"
        )));
        assert!(is_off_graph_consumer_path(Path::new(
            "src/components/__mocks__/api.ts"
        )));
    }

    #[test]
    fn is_off_graph_consumer_path_rejects_normal_and_excluded_dirs() {
        for p in [
            "src/utils.ts",
            "src/components/App.tsx",
            "test/foo.ts",
            "tests/foo.ts",
            "__tests__/foo.ts",
            "src/stories/Button.stories.ts",
            "src/mocks/handlers.ts",
            "src/fixtured/data.ts",
            "src/golden-path/route.ts",
            "bin/e2e",
        ] {
            assert!(!is_off_graph_consumer_path(Path::new(p)), "{p} matched");
        }
    }
}
