use std::ops::ControlFlow;
use std::path::Path;

use fallow_config::{PackageJson, ResolvedConfig};
use fallow_types::results::DependencyLocation;
use rustc_hash::FxHashSet;

/// The position of a scan relative to the top-level object of a
/// `package.json`. Each variant except `Idle` holds the top-level key.
#[derive(Clone, Copy)]
enum SectionScanState<'a> {
    Idle,
    AwaitColon(&'a str),
    AwaitOpenBrace(&'a str),
    Inside(&'a str),
}

fn skip_block_comment(bytes: &[u8], i: &mut usize, line: &mut u32) {
    *i += 2;
    while *i < bytes.len() {
        if bytes[*i] == b'*' && bytes.get(*i + 1) == Some(&b'/') {
            *i += 2;
            return;
        }
        if bytes[*i] == b'\n' {
            *line += 1;
        }
        *i += 1;
    }
}

/// Skip JSON/JSONC whitespace and comments (`//...`, `/*...*/`), updating `line`.
fn skip_ws_and_comments(bytes: &[u8], i: &mut usize, line: &mut u32) {
    while *i < bytes.len() {
        match bytes[*i] {
            b' ' | b'\t' | b'\r' => *i += 1,
            b'\n' => {
                *line += 1;
                *i += 1;
            }
            b'/' if bytes.get(*i + 1) == Some(&b'/') => {
                *i += 2;
                while *i < bytes.len() && bytes[*i] != b'\n' {
                    *i += 1;
                }
            }
            b'/' if bytes.get(*i + 1) == Some(&b'*') => skip_block_comment(bytes, i, line),
            _ => break,
        }
    }
}

/// Read a quoted JSON string literal starting at `bytes[*i] == b'"'`, updating
/// `line` and advancing `i` past the closing quote.
fn read_jsonc_string<'a>(
    content: &'a str,
    bytes: &[u8],
    i: &mut usize,
    line: &mut u32,
) -> Option<(&'a str, u32, bool)> {
    let start_line = *line;
    *i += 1;
    let str_start = *i;
    while *i < bytes.len() {
        let b = bytes[*i];
        if b == b'\\' {
            *i += 1;
            if *i < bytes.len() && bytes[*i] == b'\n' {
                *line += 1;
            }
            *i += 1;
            continue;
        }
        if b == b'"' {
            let raw = &content[str_start..*i];
            *i += 1;
            let mut look = *i;
            let mut look_line = *line;
            skip_ws_and_comments(bytes, &mut look, &mut look_line);
            return Some((raw, start_line, bytes.get(look) == Some(&b':')));
        }
        if b == b'\n' {
            *line += 1;
        }
        *i += 1;
    }
    None
}

struct SectionTracker<'a> {
    brace_depth: usize,
    state: SectionScanState<'a>,
}

impl<'a> SectionTracker<'a> {
    fn step_byte(&mut self, b: u8) {
        match b {
            b'{' => {
                self.brace_depth += 1;
                self.state = match self.state {
                    SectionScanState::AwaitOpenBrace(section) if self.brace_depth == 2 => {
                        SectionScanState::Inside(section)
                    }
                    SectionScanState::Inside(section) => SectionScanState::Inside(section),
                    _ => SectionScanState::Idle,
                };
            }
            b'}' => {
                self.brace_depth = self.brace_depth.saturating_sub(1);
                if self.brace_depth < 2 {
                    self.state = SectionScanState::Idle;
                } else {
                    self.reset_if_pending();
                }
            }
            b':' => {
                self.state = match self.state {
                    SectionScanState::AwaitColon(section) => {
                        SectionScanState::AwaitOpenBrace(section)
                    }
                    SectionScanState::Inside(section) => SectionScanState::Inside(section),
                    SectionScanState::Idle | SectionScanState::AwaitOpenBrace(_) => {
                        SectionScanState::Idle
                    }
                };
            }
            _ => self.reset_if_pending(),
        }
    }

    fn reset_if_pending(&mut self) {
        if !matches!(self.state, SectionScanState::Inside(_)) {
            self.state = SectionScanState::Idle;
        }
    }

    /// Return the section of `key` when the key sits directly in the object
    /// of a top-level key.
    fn step_key(&mut self, key: &'a str) -> Option<&'a str> {
        if self.brace_depth == 1 {
            self.state = SectionScanState::AwaitColon(key);
            return None;
        }
        if let SectionScanState::Inside(section) = self.state
            && self.brace_depth == 2
        {
            return Some(section);
        }
        self.reset_if_pending();
        None
    }
}

/// Call `visit` with the top-level section, the key and the 1-based line of
/// each key that sits directly in the object of a top-level `package.json`
/// key. The scan reads JSON and JSONC, and skips comments and string values.
/// Keys are not escape-decoded, so a key with an escape sequence keeps its
/// raw text.
///
/// The scan stops at the first [`ControlFlow::Break`] and returns its value.
/// It returns `None` at the end of the text and for an unterminated string.
pub(super) fn visit_section_keys<'a, B>(
    content: &'a str,
    mut visit: impl FnMut(&'a str, &'a str, u32) -> ControlFlow<B>,
) -> Option<B> {
    let bytes = content.as_bytes();
    let mut i = 0;
    let mut line: u32 = 1;
    let mut tracker = SectionTracker {
        brace_depth: 0,
        state: SectionScanState::Idle,
    };

    loop {
        skip_ws_and_comments(bytes, &mut i, &mut line);
        if i >= bytes.len() {
            return None;
        }
        if bytes[i] != b'"' {
            tracker.step_byte(bytes[i]);
            i += 1;
            continue;
        }
        let (key, start_line, is_key) = read_jsonc_string(content, bytes, &mut i, &mut line)?;
        if !is_key {
            tracker.reset_if_pending();
            continue;
        }
        if let Some(section) = tracker.step_key(key)
            && let ControlFlow::Break(found) = visit(section, key, start_line)
        {
            return Some(found);
        }
    }
}

/// Find the 1-based line number of a dependency key inside a top-level
/// `package.json` section (`dependencies`, `devDependencies`,
/// `optionalDependencies`). A key with the same name in `peerDependencies`,
/// `overrides` or `pnpm.overrides` does not match.
///
/// Returns `1` if the section or key is missing (safe fallback).
fn find_dep_line_in_section(content: &str, package_name: &str, section: &str) -> u32 {
    visit_section_keys(content, |key_section, key, line| {
        if key_section == section && key == package_name {
            ControlFlow::Break(line)
        } else {
            ControlFlow::Continue(())
        }
    })
    .unwrap_or(1)
}

/// The top-level `package.json` section of production dependencies.
pub(super) const DEPENDENCIES: &str = "dependencies";
/// The top-level `package.json` section of dev dependencies.
pub(super) const DEV_DEPENDENCIES: &str = "devDependencies";
/// The top-level `package.json` section of peer dependencies.
pub(super) const PEER_DEPENDENCIES: &str = "peerDependencies";
/// The top-level `package.json` section of optional dependencies.
pub(super) const OPTIONAL_DEPENDENCIES: &str = "optionalDependencies";

/// Map a [`DependencyLocation`] to its top-level `package.json` section key.
pub(super) const fn section_name(location: &DependencyLocation) -> &'static str {
    match location {
        DependencyLocation::Dependencies => DEPENDENCIES,
        DependencyLocation::DevDependencies => DEV_DEPENDENCIES,
        DependencyLocation::OptionalDependencies => OPTIONAL_DEPENDENCIES,
    }
}

/// Find the 1-based line of `package_name` in the `section` of a
/// `package.json` text. Returns `1` when there is no text or no entry.
pub(super) fn dep_line(content: Option<&str>, package_name: &str, section: &str) -> u32 {
    content.map_or(1, |c| find_dep_line_in_section(c, package_name, section))
}

/// Read a package.json file's raw text for line-number scanning.
pub fn read_pkg_json_content(pkg_path: &Path) -> Option<String> {
    PackageJson::read_source(pkg_path).ok()
}

/// Collect every package name declared across the root `package.json` and each
/// workspace `package.json`. This is the dependency universe the plugin system
/// activates on, reused by the framework-scoped security catalogue rows (#861) to
/// gate a row on the active framework. Missing or malformed manifests contribute
/// nothing (a framework row simply stays inert), matching the conservative
/// false-negatives-over-false-positives posture.
pub(super) fn collect_declared_dependency_names(
    config: &ResolvedConfig,
    root_pkg: Option<&PackageJson>,
    workspaces: &[fallow_config::WorkspaceInfo],
) -> FxHashSet<String> {
    let mut deps: FxHashSet<String> = FxHashSet::default();
    if let Some(pkg) = root_pkg {
        deps.extend(pkg.all_dependency_names());
    }
    for ws in workspaces {
        if ws.root == config.root {
            continue; // already covered by root_pkg
        }
        if let Some(pkg) = fallow_config::load_dir_package_json(&ws.root) {
            deps.extend(pkg.all_dependency_names());
        }
    }
    deps
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dependencies_line(content: &str, package_name: &str) -> u32 {
        find_dep_line_in_section(content, package_name, "dependencies")
    }

    #[test]
    fn finds_dependency_key() {
        let content = r#"{
  "name": "my-app",
  "dependencies": {
    "react": "^18.0.0",
    "lodash": "^4.17.21"
  }
}"#;
        assert_eq!(dependencies_line(content, "lodash"), 5);
        assert_eq!(dependencies_line(content, "react"), 4);
    }

    #[test]
    fn returns_1_when_not_found() {
        let content = r#"{ "dependencies": {} }"#;
        assert_eq!(dependencies_line(content, "missing"), 1);
    }

    #[test]
    fn handles_scoped_packages() {
        let content = r#"{
  "devDependencies": {
    "@typescript-eslint/parser": "^6.0.0"
  }
}"#;
        assert_eq!(
            find_dep_line_in_section(content, "@typescript-eslint/parser", "devDependencies"),
            3
        );
    }

    #[test]
    fn skips_line_comments() {
        let content = r#"{
  // "dependencies": { "lodash": "old version" },
  "dependencies": {
    // "lodash": "old version",
    "lodash": "^4.17.21"
  }
}"#;
        assert_eq!(dependencies_line(content, "lodash"), 5);
    }

    #[test]
    fn skips_block_comments() {
        let content = r#"{
  "dependencies": {
    /* "lodash": "old" */
    "lodash": "^4.17.21"
  }
}"#;
        assert_eq!(dependencies_line(content, "lodash"), 4);
    }

    #[test]
    fn skips_multiline_block_comment() {
        let content = r#"{
  "dependencies": {
    /*
      "lodash": "commented out",
      "react": "also commented"
    */
    "lodash": "^4.17.21"
  }
}"#;
        assert_eq!(dependencies_line(content, "lodash"), 7);
    }

    #[test]
    fn finds_key_after_block_comment_end_on_same_line() {
        let content =
            "{\n  \"dependencies\": {\n    /* comment */ \"lodash\": \"^4.17.21\"\n  }\n}";
        assert_eq!(dependencies_line(content, "lodash"), 3);
    }

    #[test]
    fn finds_key_inside_and_after_block_comment() {
        let content = "{\n  \"dependencies\": {\n    /* \"lodash\": \"old\" */ \"lodash\": \"^4.17.21\"\n  }\n}";
        assert_eq!(dependencies_line(content, "lodash"), 3);
    }

    #[test]
    fn finds_key_after_minimal_block_comment() {
        let content = "{\n  \"dependencies\": {\n    /**/ \"lodash\": \"^4.17.21\"\n  }\n}";
        assert_eq!(dependencies_line(content, "lodash"), 3);
    }

    #[test]
    fn finds_key_after_multiline_block_comment_end() {
        let content = "{\n  \"dependencies\": {\n    /* start of comment\n    end */ \"lodash\": \"^4.17.21\"\n  }\n}";
        assert_eq!(dependencies_line(content, "lodash"), 4);
    }

    #[test]
    fn finds_key_after_line_with_block_comment_end() {
        let content = "{\n  \"dependencies\": {\n    /* start\n    end */ \"other\": \"1.0.0\",\n    \"lodash\": \"^4.17.21\"\n  }\n}";
        assert_eq!(dependencies_line(content, "lodash"), 5);
    }

    #[test]
    fn does_not_match_a_value() {
        let content = r#"{
  "dependencies": {
    "my-lodash-wrapper": "lodash"
  }
}"#;
        assert_eq!(dependencies_line(content, "lodash"), 1);
        assert_eq!(dependencies_line(content, "my-lodash-wrapper"), 3);
    }

    #[test]
    fn does_not_match_a_key_inside_a_string_value() {
        let content = r#"{
  "description": "\"lodash\": {",
  "dependencies": {
    "a": "x\"y",
    "lodash": "^4.17.21"
  }
}"#;
        assert_eq!(dependencies_line(content, "lodash"), 5);
    }

    #[test]
    fn returns_1_for_empty_content() {
        assert_eq!(dependencies_line("", "lodash"), 1);
    }

    #[test]
    fn returns_1_for_malformed_content() {
        assert_eq!(dependencies_line("this is not json at all", "lodash"), 1);
        assert_eq!(dependencies_line("{{{", "lodash"), 1);
        assert_eq!(dependencies_line("null", "lodash"), 1);
        assert_eq!(
            dependencies_line("{\n  \"dependencies\": {\n    \"lodash", "lodash"),
            1
        );
    }

    #[test]
    fn read_pkg_json_content_nonexistent_path() {
        let result = read_pkg_json_content(Path::new("/nonexistent/path/package.json"));
        assert!(result.is_none(), "nonexistent path should return None");
    }

    #[test]
    fn read_pkg_json_content_valid_path() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let pkg_path = dir.path().join("package.json");
        std::fs::write(&pkg_path, r#"{"name": "test"}"#).expect("write temp file");

        let result = read_pkg_json_content(&pkg_path);
        assert!(result.is_some(), "valid path should return Some");
        assert_eq!(result.unwrap(), r#"{"name": "test"}"#);
    }

    #[test]
    fn handles_deeply_nested_scoped_package() {
        let content = r#"{
  "dependencies": {
    "@babel/plugin-transform-runtime": "^7.0.0",
    "@babel/core": "^7.0.0"
  }
}"#;
        assert_eq!(
            dependencies_line(content, "@babel/plugin-transform-runtime"),
            3
        );
        assert_eq!(dependencies_line(content, "@babel/core"), 4);
    }

    #[test]
    fn handles_trailing_comma_jsonc() {
        let content = "{\n  \"dependencies\": {\n    \"lodash\": \"^4.17.21\",\n  }\n}";
        assert_eq!(dependencies_line(content, "lodash"), 3);
    }

    #[test]
    fn counts_lines_in_crlf_content() {
        let content = "{\r\n  \"peerDependencies\": {\r\n    \"react\": \">=18\"\r\n  },\r\n  \"devDependencies\": {\r\n    \"react\": \"^19.0.0\"\r\n  }\r\n}";
        assert_eq!(
            find_dep_line_in_section(content, "react", "devDependencies"),
            6
        );
    }

    #[test]
    fn finds_key_in_sections_that_share_a_line() {
        let content = "{\"peerDependencies\":{\"react\":\">=18\"},\"dependencies\":{},\n\"devDependencies\":{\"react\":\"^19.0.0\"}}";
        assert_eq!(
            find_dep_line_in_section(content, "react", "devDependencies"),
            2
        );
    }

    #[test]
    fn ignores_a_section_name_below_the_top_level() {
        let content = r#"{
  "workspaces": ["packages/*", {"devDependencies": {"react": "1"}}],
  "overrides": { "foo": { "devDependencies": { "react": "1" } } },
  "devDependencies": {
    "react": "^19.0.0"
  }
}"#;
        assert_eq!(
            find_dep_line_in_section(content, "react", "devDependencies"),
            5
        );
    }

    #[test]
    fn visit_section_keys_reports_each_key_of_each_top_level_object() {
        let content = r#"{
  "name": "demo",
  "scripts": { "build": "tsc" },
  "dependencies": {
    "react": "^19.0.0",
    "nested": { "inner": "1" }
  }
}"#;
        let mut keys = Vec::new();
        let result = visit_section_keys::<()>(content, |section, key, line| {
            keys.push((section, key, line));
            ControlFlow::Continue(())
        });
        assert_eq!(result, None);
        assert_eq!(
            keys,
            [
                ("scripts", "build", 3),
                ("dependencies", "react", 5),
                ("dependencies", "nested", 6),
            ]
        );
    }

    #[test]
    fn visit_section_keys_returns_the_break_value_and_stops() {
        let content = "{\n  \"dependencies\": {\n    \"a\": \"1\",\n    \"b\": \"1\"\n  }\n}";
        let mut seen = 0;
        let result = visit_section_keys(content, |_, key, line| {
            seen += 1;
            if key == "a" {
                ControlFlow::Break(line)
            } else {
                ControlFlow::Continue(())
            }
        });
        assert_eq!(result, Some(3));
        assert_eq!(seen, 1);
    }

    #[test]
    fn visit_section_keys_returns_none_for_an_unterminated_string() {
        let content = "{\n  \"dependencies\": {\n    \"a\": \"1\",\n    \"b";
        let result = visit_section_keys::<()>(content, |_, _, _| ControlFlow::Continue(()));
        assert_eq!(result, None);
    }

    #[test]
    fn find_dep_line_in_section_skips_peer_dependencies_before_dev_dependencies() {
        let content = r#"{
  "peerDependencies": {
    "react": ">=18"
  },
  "devDependencies": {
    "react": "^19.0.0"
  }
}"#;
        assert_eq!(
            find_dep_line_in_section(content, "react", "devDependencies"),
            6
        );
        assert_eq!(
            find_dep_line_in_section(content, "react", "dependencies"),
            1
        );
    }

    #[test]
    fn find_dep_line_in_section_skips_overrides_and_resolutions_before_target_section() {
        let content = r#"{
  "overrides": {
    "dependencies": {
      "react": "^17.0.0"
    },
    "lodash": "^4.17.21"
  },
  "resolutions": {
    "chalk": "^5.0.0"
  },
  "pnpm": {
    "overrides": {
      "chalk": "^5.0.0"
    }
  },
  "dependencies": {
    "react": "^19.0.0"
  },
  "devDependencies": {
    "lodash": "^4.17.21"
  },
  "optionalDependencies": {
    "chalk": "^5.3.0"
  }
}"#;
        assert_eq!(
            find_dep_line_in_section(content, "react", "dependencies"),
            17
        );
        assert_eq!(
            find_dep_line_in_section(content, "lodash", "devDependencies"),
            20
        );
        assert_eq!(
            find_dep_line_in_section(content, "chalk", "optionalDependencies"),
            23
        );
    }

    #[test]
    fn find_dep_line_in_section_handles_same_package_across_sections_and_missing_fallback() {
        let content = r#"{
  "dependencies": {
    "react": "^18.0.0"
  },
  "devDependencies": {
    "react": "^19.0.0"
  }
}"#;
        assert_eq!(
            find_dep_line_in_section(content, "react", "dependencies"),
            3
        );
        assert_eq!(
            find_dep_line_in_section(content, "react", "devDependencies"),
            6
        );
        assert_eq!(
            find_dep_line_in_section(content, "react", "optionalDependencies"),
            1
        );
    }
}
