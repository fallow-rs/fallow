//! Translation of a regular-expression `testMatch` or `testIgnore` into globs.
//!
//! Playwright tests a regular expression against the absolute file path. The
//! translation covers a regular expression that matches inside one path
//! segment: literal characters, escaped punctuation, `.` for any character,
//! groups of literal alternatives such as `(spec|test)`, a `?` after a
//! character or a group, alternatives at the top level, an optional leading
//! `.*`, and an optional trailing `$`. Any other regular expression has no
//! translation.
//!
//! The globs of a `testMatch` name select every file that the expression
//! selects, and can select more. The globs of a `testIgnore` name select
//! only files that the expression selects, because a broader exclusion would
//! make a test file look unused.

/// The most file names that one regular expression can expand to. A larger
/// expansion has no translation.
const MAX_NAMES: usize = 64;

/// The glob fragment for a `.` of the regular expression. A `.` matches one
/// UTF-16 unit, which can be a part of a character, and also a `/`. A glob
/// `?` matches one byte, so the fragment is `*` or `/`, which selects more.
const ANY_CHARACTER: &str = "{*,/}";

/// One literal name that a regular expression matches in a path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RegexName {
    /// The name as a glob fragment. A `.` of the regular expression becomes
    /// [`ANY_CHARACTER`].
    pub(super) glob: String,
    /// Whether the regular expression ends with `$`. The name is then the
    /// end of the file name.
    pub(super) at_end: bool,
}

impl RegexName {
    /// The globs, relative to a directory, of the files that a `testMatch`
    /// name can match. A name at the end matches the end of the file name.
    /// Any other name matches a part of the file name or of a directory name.
    /// The globs ignore case, and also accept the Unicode case folds `ſ` of
    /// `s` and `K` (Kelvin sign) of `k` that an `iu` expression accepts.
    pub(super) fn match_globs(&self) -> Vec<String> {
        let glob = super::case_insensitive_glob(&self.glob)
            .replace("[sS]", "[sS\u{17f}]")
            .replace("[kK]", "[kK\u{212a}]");
        self.globs(&glob)
    }

    /// The globs, relative to a directory, of the files that a `testIgnore`
    /// name matches, or `None` when the name has a `.`: a glob cannot match
    /// exactly one UTF-16 unit.
    pub(super) fn ignore_globs(&self, case_insensitive: bool) -> Option<Vec<String>> {
        if self.glob.contains(ANY_CHARACTER) {
            return None;
        }
        let glob = if case_insensitive {
            super::case_insensitive_glob(&self.glob)
        } else {
            self.glob.clone()
        };
        Some(self.globs(&glob))
    }

    fn globs(&self, glob: &str) -> Vec<String> {
        if self.at_end {
            vec![format!("**/*{glob}")]
        } else {
            vec![format!("**/*{glob}*"), format!("**/*{glob}*/**")]
        }
    }

    /// Whether the name can match a part of the absolute path at or above
    /// `testDir`, whose lowercase directory names are `dir_names`. A name
    /// without an end anchor can match inside one of the names. A `.` can
    /// match the `/` after one of them, so a name with a `.` counts when a
    /// name holds the part before the first `.`.
    pub(super) fn can_match_above(&self, dir_names: &[String]) -> bool {
        let inside_name = |name: &String| {
            globset::GlobBuilder::new(&format!("*{}*", self.glob))
                .case_insensitive(true)
                .build()
                .is_ok_and(|glob| glob.compile_matcher().is_match(name))
        };
        if !self.at_end && dir_names.iter().any(inside_name) {
            return true;
        }
        match self.glob.split_once(ANY_CHARACTER) {
            Some(("", _)) => true,
            Some((head, _)) => {
                let head = head.to_lowercase();
                dir_names.iter().any(|name| name.contains(&head))
            }
            None => false,
        }
    }
}

/// The names that a regular expression matches, or `None` when the
/// expression has no translation.
pub(super) fn translate(pattern: &str) -> Option<Vec<RegexName>> {
    let mut names = Vec::new();
    for alternative in split_top_level(pattern)? {
        let alternative = alternative.strip_prefix(".*").unwrap_or(alternative);
        if alternative.starts_with('^') {
            return None;
        }
        let (body, at_end) = match alternative.strip_suffix('$') {
            Some(body) if !body.ends_with('\\') => (body, true),
            _ => (alternative, false),
        };
        for glob in expand(body)? {
            if glob.is_empty() {
                return None;
            }
            names.push(RegexName { glob, at_end });
            if names.len() > MAX_NAMES {
                return None;
            }
        }
    }
    Some(names)
}

/// The alternatives of the top level of a regular expression.
fn split_top_level(pattern: &str) -> Option<Vec<&str>> {
    let mut alternatives = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    let mut escaped = false;
    for (index, ch) in pattern.char_indices() {
        match ch {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '(' => depth += 1,
            ')' => depth = depth.checked_sub(1)?,
            '|' if depth == 0 => {
                alternatives.push(&pattern[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    (depth == 0 && !escaped).then(|| {
        alternatives.push(&pattern[start..]);
        alternatives
    })
}

/// The glob fragments that a sequence of tokens expands to.
fn expand(body: &str) -> Option<Vec<String>> {
    let mut results = vec![String::new()];
    let chars: Vec<char> = body.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        let (mut choices, next) = token(&chars, index)?;
        index = next;
        if chars.get(index) == Some(&'?') {
            choices.push(String::new());
            index += 1;
        }
        let mut expanded = Vec::with_capacity(results.len() * choices.len());
        for result in &results {
            for choice in &choices {
                expanded.push(format!("{result}{choice}"));
            }
        }
        if expanded.len() > MAX_NAMES {
            return None;
        }
        results = expanded;
    }
    Some(results)
}

/// The choices of one token at `index`, and the index after it.
fn token(chars: &[char], index: usize) -> Option<(Vec<String>, usize)> {
    match chars[index] {
        '\\' => {
            let escaped = *chars.get(index + 1)?;
            matches!(escaped, '.' | '-' | '_' | '@').then(|| (vec![escaped.to_string()], index + 2))
        }
        // `.*` or `.+` inside the expression can match across path segments.
        '.' => (!matches!(chars.get(index + 1), Some('*' | '+')))
            .then(|| (vec![ANY_CHARACTER.to_string()], index + 1)),
        '(' => group(chars, index),
        ch if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '@') => {
            Some((vec![ch.to_string()], index + 1))
        }
        _ => None,
    }
}

/// The literal alternatives of a group such as `(spec|test)` or `(?:a|b)`.
fn group(chars: &[char], index: usize) -> Option<(Vec<String>, usize)> {
    let close = index + chars[index..].iter().position(|ch| *ch == ')')?;
    let inner: String = chars[index + 1..close].iter().collect();
    let inner = inner.strip_prefix("?:").unwrap_or(&inner);
    if inner.contains(['(', '?']) {
        return None;
    }
    let mut choices = Vec::new();
    for alternative in inner.split('|') {
        choices.extend(expand(alternative)?);
    }
    Some((choices, close + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(pattern: &str) -> Vec<(String, bool)> {
        translate(pattern)
            .unwrap_or_else(|| panic!("{pattern} has a translation"))
            .into_iter()
            .map(|name| (name.glob, name.at_end))
            .collect()
    }

    fn owned(names: &[(&str, bool)]) -> Vec<(String, bool)> {
        names
            .iter()
            .map(|(glob, at_end)| ((*glob).to_string(), *at_end))
            .collect()
    }

    #[test]
    fn literal_names_translate() {
        assert_eq!(
            names(r"auth\.setup\.ts"),
            owned(&[("auth.setup.ts", false)])
        );
        assert_eq!(names(r".*\.spec\.ts"), owned(&[(".spec.ts", false)]));
        assert_eq!(names(r"\.spec\.ts$"), owned(&[(".spec.ts", true)]));
        assert_eq!(
            names(r"global.setup\.ts"),
            owned(&[("global{*,/}setup.ts", false)])
        );
    }

    #[test]
    fn groups_optional_parts_and_alternatives_expand() {
        assert_eq!(
            names(r"\.(spec|test)\.tsx?$"),
            owned(&[
                (".spec.tsx", true),
                (".spec.ts", true),
                (".test.tsx", true),
                (".test.ts", true),
            ])
        );
        assert_eq!(
            names(r"a\.ts$|b(?:-x)?\.ts"),
            owned(&[("a.ts", true), ("b-x.ts", false), ("b.ts", false)])
        );
    }

    #[test]
    fn other_regular_expressions_have_no_translation() {
        for pattern in [
            r"^e2e/.*\.ts$",
            r"e2e/a\.ts",
            r"a.*b\.ts",
            r"[ab]\.spec\.ts",
            r"\d+\.spec\.ts",
            r"(a(b))\.ts",
            r"a{2}\.ts",
            r"a+\.ts",
            r"",
            r"x?",
            r"(a|b|c|d)(a|b|c|d)(a|b|c|d)(a|b|c|d)",
        ] {
            assert_eq!(translate(pattern), None, "{pattern}");
        }
    }

    fn glob_matches(globs: &[String], path: &str) -> bool {
        globs.iter().any(|glob| {
            crate::plugins::entry_rule_glob(glob)
                .unwrap()
                .compile_matcher()
                .is_match(path)
        })
    }

    #[test]
    fn match_globs_select_every_file_that_the_expression_selects() {
        let matches = |pattern: &str, path: &str| {
            translate(pattern)
                .unwrap()
                .iter()
                .any(|name| glob_matches(&name.match_globs(), path))
        };
        assert!(matches(r".*\.spec\.ts", "e2e/home.spec.ts"));
        assert!(matches(r".*\.spec\.ts", "e2e/home.spec.tsx"));
        assert!(!matches(r".*\.spec\.ts", "e2e/hydration.ts"));
        assert!(matches(r"\.spec\.ts$", "a/b/home.spec.ts"));
        assert!(!matches(r"\.spec\.ts$", "a/b/home.spec.tsx"));
        assert!(matches(r"auth\.setup\.ts", "auth.setup.ts"));
        assert!(matches(r"setup", "setup/helpers.ts"));
        assert!(matches(r"global.setup\.ts$", "global/setup.ts"));
        assert!(matches(r"global.setup\.ts$", "global-setup.ts"));
        assert!(matches(r"a.b\.ts$", "a\u{e9}b.ts"));
        assert!(matches(r"skip", "\u{17f}kip.ts"));
        assert!(matches(r"kit", "\u{212a}it.ts"));
    }

    #[test]
    fn ignore_globs_select_only_files_that_the_expression_selects() {
        let ignored = |pattern: &str, case_insensitive: bool, path: &str| {
            translate(pattern).unwrap().iter().any(|name| {
                name.ignore_globs(case_insensitive)
                    .is_some_and(|globs| glob_matches(&globs, path))
            })
        };
        assert!(ignored(
            r"\.mobile\.spec\.ts$",
            false,
            "e2e/a.mobile.spec.ts"
        ));
        assert!(!ignored(
            r"\.mobile\.spec\.ts$",
            false,
            "e2e/a.MOBILE.spec.ts"
        ));
        assert!(ignored(
            r"\.mobile\.spec\.ts$",
            true,
            "e2e/a.MOBILE.spec.ts"
        ));
        assert!(ignored(r"legacy", false, "e2e/legacy/a.ts"));
        assert!(
            !ignored(r"a..b\.ts$", false, "a\u{e9}b.ts"),
            "a `.` has no ignore glob"
        );
    }

    #[test]
    fn a_name_can_match_a_directory_at_or_above_test_dir() {
        let can = |pattern: &str, names: &[&str]| {
            let names: Vec<String> = names.iter().map(|name| (*name).to_string()).collect();
            translate(pattern).unwrap()[0].can_match_above(&names)
        };
        assert!(can("e2e", &["home", "my-e2e-tests"]));
        assert!(!can("e2e", &["home", "src"]));
        assert!(!can(r"\.ts$", &["x.ts"]));
        assert!(can(r"qa.login\.ts$", &["project", "qa"]));
        assert!(!can(r"qa.login\.ts$", &["project", "e2e"]));
        assert!(can(r".login\.ts$", &["project"]));
    }
}
