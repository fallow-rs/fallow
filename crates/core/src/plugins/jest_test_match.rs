//! Jest `testMatch` glob normalization and `--rootDir` script overrides.
//!
//! Jest matches `testMatch` patterns with micromatch after it replaces
//! `<rootDir>` with the effective root directory. A `package.json` script can
//! pass `--rootDir` to `jest`, which replaces the `rootDir` option of the
//! config.

use std::path::{Path, PathBuf};

use super::config_parser;
use crate::plugins::PathRule;

const ROOT_DIR_TOKEN: &str = "<rootDir>";

const DEFAULT_ROOT_CONFIG_FILENAMES: &[&str] = &[
    "jest.config.ts",
    "jest.config.js",
    "jest.config.mjs",
    "jest.config.mts",
    "jest.config.cjs",
    "jest.config.cts",
    "jest.config.json",
    "package.json",
];

/// Compile Jest `testMatch` patterns into entry rules relative to `root`.
///
/// Each pattern is split on top-level `|` alternations, `<rootDir>` is
/// expanded against every effective `root_dir`, and bare `(a|b)` groups become
/// extglob `@(a|b)` groups before `PathRule::from_extglob` rewrites them.
pub(super) fn compile_test_match_rules(
    patterns: &[String],
    root_dirs: &[PathBuf],
    root: &Path,
) -> Vec<PathRule> {
    let mut rules = Vec::new();
    for pattern in patterns {
        for branch in split_top_level_alternation(pattern) {
            if branch.starts_with(ROOT_DIR_TOKEN) {
                for root_dir in root_dirs {
                    if let Some(resolved) = resolve_root_dir_glob(branch, root_dir, root) {
                        push_unique(&mut rules, PathRule::from_extglob(&jest_extglob(&resolved)));
                    }
                }
            } else {
                let normalized = branch.strip_prefix("./").unwrap_or(branch);
                push_unique(
                    &mut rules,
                    PathRule::from_extglob(&jest_extglob(normalized)),
                );
            }
        }
    }
    rules
}

/// Resolve the effective `rootDir` values for a Jest config, applying any
/// `--rootDir` flag from `package.json` scripts that run this config.
pub(super) fn effective_root_dirs(
    config_path: &Path,
    root: &Path,
    project_root: &Path,
    config_root_dir: PathBuf,
) -> Vec<PathBuf> {
    let manifest_path = root.join("package.json");
    let Some(content) =
        crate::discover::project_read::read_project_file(project_root, &manifest_path)
    else {
        return vec![config_root_dir];
    };
    let Ok(manifest) = serde_json::from_str::<serde_json::Value>(&content) else {
        return vec![config_root_dir];
    };
    let Some(scripts) = manifest
        .get("scripts")
        .and_then(serde_json::Value::as_object)
    else {
        return vec![config_root_dir];
    };

    let normalized_config = config_parser::lexical_normalize(config_path);
    let normalized_root = config_parser::lexical_normalize(root);
    let mut overrides: Vec<PathBuf> = Vec::new();
    let mut has_unoverridden = false;

    for script in scripts.values().filter_map(serde_json::Value::as_str) {
        for segment in crate::scripts::split_shell_operators(script) {
            let Some(invocation) = parse_jest_invocation(segment) else {
                continue;
            };
            if !invocation_targets_config(&invocation, &normalized_config, &normalized_root, root) {
                continue;
            }
            if let Some(dir) = invocation.root_dir {
                let resolved = config_parser::lexical_normalize(&root.join(dir));
                if !overrides.contains(&resolved) {
                    overrides.push(resolved);
                }
            } else {
                has_unoverridden = true;
            }
        }
    }

    if overrides.is_empty() {
        return vec![config_root_dir];
    }
    if has_unoverridden && !overrides.contains(&config_root_dir) {
        overrides.push(config_root_dir);
    }
    overrides
}

fn push_unique(rules: &mut Vec<PathRule>, rule: PathRule) {
    if !rules.contains(&rule) {
        rules.push(rule);
    }
}

/// Split a glob on top-level unescaped `|` characters (outside `()`, `[]`,
/// and `{}` groups).
fn split_top_level_alternation(pattern: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut paren_depth = 0usize;
    let mut bracket_depth = 0usize;
    let mut brace_depth = 0usize;
    let mut escaped = false;

    for (idx, ch) in pattern.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '(' => paren_depth += 1,
            ')' => paren_depth = paren_depth.saturating_sub(1),
            '[' => bracket_depth += 1,
            ']' => bracket_depth = bracket_depth.saturating_sub(1),
            '{' => brace_depth += 1,
            '}' => brace_depth = brace_depth.saturating_sub(1),
            '|' if paren_depth == 0 && bracket_depth == 0 && brace_depth == 0 => {
                let slice = &pattern[start..idx];
                if !slice.is_empty() {
                    parts.push(slice);
                }
                start = idx + 1;
            }
            _ => {}
        }
    }
    let tail = &pattern[start..];
    if !tail.is_empty() {
        parts.push(tail);
    }
    parts
}

/// Replace a leading `<rootDir>` token with the path of `root_dir` relative to
/// `root`. Returns `None` when the normalized prefix escapes `root`.
fn resolve_root_dir_glob(branch: &str, root_dir: &Path, root: &Path) -> Option<String> {
    let rest = branch
        .strip_prefix(ROOT_DIR_TOKEN)?
        .trim_start_matches(['/', '\\']);
    let mut dir = root_dir.to_path_buf();
    let mut suffix_segments: Vec<&str> = Vec::new();
    let mut in_glob = false;

    for segment in rest.split(['/', '\\']).filter(|s| !s.is_empty()) {
        if !in_glob && !has_glob_meta(segment) {
            dir.push(segment);
        } else {
            in_glob = true;
            suffix_segments.push(segment);
        }
    }

    let normalized_dir = config_parser::lexical_normalize(&dir);
    let normalized_root = config_parser::lexical_normalize(root);
    let rel = normalized_dir.strip_prefix(&normalized_root).ok()?;
    let rel_str = config_parser::path_to_config_string(rel);
    let suffix = suffix_segments.join("/");

    match (rel_str.is_empty(), suffix.is_empty()) {
        (true, true) => None,
        (true, false) => Some(suffix),
        (false, true) => Some(rel_str),
        (false, false) => Some(format!("{rel_str}/{suffix}")),
    }
}

fn has_glob_meta(segment: &str) -> bool {
    segment.bytes().any(|b| {
        matches!(
            b,
            b'*' | b'?' | b'[' | b'{' | b'(' | b'!' | b'+' | b'@' | b'|' | b'\\'
        )
    })
}

/// Convert bare `(a|b)` groups into extglob `@(a|b)` groups so
/// `fallow_config::extglob::rewrite_include` rewrites them to `{a,b}`.
fn jest_extglob(pattern: &str) -> String {
    let mut out = String::with_capacity(pattern.len() + 2);
    let mut previous = None;
    let mut escaped = false;
    for ch in pattern.chars() {
        if ch == '(' && !escaped && !matches!(previous, Some('@' | '?' | '+' | '*' | '!')) {
            out.push('@');
        }
        escaped = ch == '\\' && !escaped;
        previous = Some(ch);
        out.push(ch);
    }
    out
}

struct JestInvocation {
    config: Option<String>,
    root_dir: Option<String>,
}

fn parse_jest_invocation(segment: &str) -> Option<JestInvocation> {
    let words = split_shell_words(segment);
    let start = find_jest_binary_index(&words)?;
    let mut config = None;
    let mut root_dir = None;
    let mut i = start + 1;
    while i < words.len() {
        let word = words[i].as_str();
        if let Some(val) = word
            .strip_prefix("--config=")
            .or_else(|| word.strip_prefix("-c="))
        {
            if !val.is_empty() {
                config = Some(val.to_string());
            }
        } else if (word == "--config" || word == "-c") && i + 1 < words.len() {
            config = Some(words[i + 1].clone());
            i += 1;
        } else if let Some(val) = word.strip_prefix("--rootDir=") {
            if !val.is_empty() {
                root_dir = Some(val.to_string());
            }
        } else if word == "--rootDir" && i + 1 < words.len() {
            root_dir = Some(words[i + 1].clone());
            i += 1;
        }
        i += 1;
    }
    Some(JestInvocation { config, root_dir })
}

fn find_jest_binary_index(words: &[String]) -> Option<usize> {
    let mut i = 0;
    while i < words.len() {
        let word = words[i].as_str();
        if is_env_assignment(word) {
            i += 1;
            continue;
        }
        if matches!(word, "npx" | "bunx" | "cross-env") {
            i += 1;
            continue;
        }
        if matches!(word, "yarn" | "pnpm" | "npm" | "bun") {
            i += 1;
            if words
                .get(i)
                .is_some_and(|next| matches!(next.as_str(), "exec" | "run"))
            {
                i += 1;
            }
            while words.get(i).is_some_and(|flag| {
                matches!(
                    flag.as_str(),
                    "-T" | "-B" | "--top-level" | "--binaries-only" | "--"
                )
            }) {
                i += 1;
            }
            continue;
        }
        if word == "node" {
            i += 1;
            while words.get(i).is_some_and(|flag| flag.starts_with('-')) {
                i += 1;
            }
            if words
                .get(i)
                .is_some_and(|script| script.ends_with("/jest") || script.ends_with("/jest.js"))
            {
                return Some(i);
            }
            return None;
        }
        let binary = Path::new(word)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(word);
        if binary == "jest" {
            return Some(i);
        }
        return None;
    }
    None
}

fn is_env_assignment(word: &str) -> bool {
    let Some((key, _)) = word.split_once('=') else {
        return false;
    };
    !key.is_empty() && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn invocation_targets_config(
    invocation: &JestInvocation,
    normalized_config: &Path,
    normalized_root: &Path,
    root: &Path,
) -> bool {
    if let Some(cfg) = &invocation.config {
        let target = config_parser::lexical_normalize(&root.join(cfg));
        return normalized_config == target || normalized_config.parent() == Some(target.as_path());
    }
    let Some(filename) = normalized_config.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    normalized_config.parent() == Some(normalized_root)
        && DEFAULT_ROOT_CONFIG_FILENAMES.contains(&filename)
}

fn split_shell_words(segment: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;

    for ch in segment.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                current.push(ch);
            }
            continue;
        }
        if in_double {
            match ch {
                '"' => in_double = false,
                '\\' => escaped = true,
                _ => current.push(ch),
            }
            continue;
        }
        match ch {
            '\'' => in_single = true,
            '"' => in_double = true,
            '\\' => escaped = true,
            c if c.is_ascii_whitespace() => {
                if !current.is_empty() {
                    words.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(ch),
        }
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}
