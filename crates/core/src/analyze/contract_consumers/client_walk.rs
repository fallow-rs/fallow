//! Safe, bounded expansion of `contractConsumers[].clients` globs inside the
//! project root, with `!` negation support.

use std::path::{Component, Path, PathBuf};

use fallow_config::{PathMatcher, compile_path_glob, try_compile_matcher};
use fallow_types::discover::host_path_text;
use rustc_hash::FxHashSet;

/// Maximum number of client files scanned per contract-consumer entry.
const MAX_CLIENT_FILES: usize = 5_000;

/// Directories skipped while expanding client globs.
const SKIP_DIRS: &[&str] = &["node_modules", ".git", "target", ".build"];

/// Reject empty, absolute, or parent-traversing (`..`) paths.
pub(super) fn is_safe_relative_path(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    let path = Path::new(trimmed);
    if path.is_absolute() {
        return false;
    }
    path.components()
        .all(|component| matches!(component, Component::Normal(_) | Component::CurDir))
}

/// Expand `clients` globs safely inside `canonical_root`, honoring `!`
/// negation patterns and skipping build/VCS directories and symlinks escaping
/// the project root.
pub(super) fn expand_client_files(
    root: &Path,
    canonical_root: &Path,
    patterns: &[String],
) -> Vec<PathBuf> {
    let globs = CompiledClientGlobs::compile(root, patterns);
    if globs.positive.is_empty() {
        return Vec::new();
    }

    let mut state = ClientWalkState::default();
    for start_dir in &globs.search_roots {
        if state.matched_files.len() >= MAX_CLIENT_FILES {
            break;
        }
        visit_search_root(root, canonical_root, start_dir, &globs, &mut state);
    }

    state.matched_files.sort();
    state.matched_files
}

struct CompiledClientGlobs {
    positive: Vec<PathMatcher>,
    negative: Vec<PathMatcher>,
    search_roots: Vec<PathBuf>,
}

impl CompiledClientGlobs {
    fn compile(root: &Path, patterns: &[String]) -> Self {
        let mut positive = Vec::new();
        let mut negative = Vec::new();
        let mut search_roots = Vec::new();

        for raw in patterns {
            let trimmed = raw.trim();
            let (is_negated, body) = trimmed
                .strip_prefix('!')
                .map_or((false, trimmed), |rest| (true, rest.trim()));
            let normalized = body.trim_start_matches("./");
            if !is_safe_relative_path(normalized) {
                continue;
            }
            let Some(matcher) = compile_matcher(normalized) else {
                continue;
            };
            if is_negated {
                negative.push(matcher);
            } else {
                let start_dir = search_root_for(root, normalized);
                if !search_roots.contains(&start_dir) {
                    search_roots.push(start_dir);
                }
                positive.push(matcher);
            }
        }

        Self {
            positive,
            negative,
            search_roots,
        }
    }

    fn matches(&self, relative_path: &str) -> bool {
        self.positive
            .iter()
            .any(|matcher| matcher.is_match(relative_path))
            && !self
                .negative
                .iter()
                .any(|matcher| matcher.is_match(relative_path))
    }
}

fn compile_matcher(pattern: &str) -> Option<PathMatcher> {
    let glob = compile_path_glob(pattern).ok()?;
    try_compile_matcher(&glob).ok()
}

fn search_root_for(root: &Path, pattern: &str) -> PathBuf {
    let prefix = literal_directory_prefix(pattern);
    if prefix.as_os_str().is_empty() {
        root.to_path_buf()
    } else {
        root.join(prefix)
    }
}

fn literal_directory_prefix(pattern: &str) -> PathBuf {
    let mut prefix = PathBuf::new();
    let segments: Vec<&str> = pattern.split('/').collect();
    for (index, segment) in segments.iter().enumerate() {
        if segment.is_empty() || *segment == "." {
            continue;
        }
        if segment.contains(['*', '?', '[', ']', '{', '}']) {
            break;
        }
        // Keep the final segment only when the pattern has a single literal
        // file path; otherwise stop before a filename so we can stat it.
        if index + 1 == segments.len() && segments.len() > 1 {
            break;
        }
        prefix.push(segment);
    }
    prefix
}

#[derive(Default)]
struct ClientWalkState {
    visited_dirs: FxHashSet<PathBuf>,
    seen_files: FxHashSet<PathBuf>,
    matched_files: Vec<PathBuf>,
}

fn visit_search_root(
    root: &Path,
    canonical_root: &Path,
    start_dir: &Path,
    globs: &CompiledClientGlobs,
    state: &mut ClientWalkState,
) {
    let Ok(meta) = std::fs::metadata(start_dir) else {
        return;
    };
    if meta.is_file() {
        try_record_file(root, canonical_root, start_dir.to_path_buf(), globs, state);
        return;
    }
    walk_client_dir(root, canonical_root, start_dir, globs, state);
}

fn try_record_file(
    root: &Path,
    canonical_root: &Path,
    path: PathBuf,
    globs: &CompiledClientGlobs,
    state: &mut ClientWalkState,
) {
    let Ok(canonical) = dunce::canonicalize(&path) else {
        return;
    };
    if !canonical.starts_with(canonical_root) {
        return;
    }
    let rel_text = host_path_text(path.strip_prefix(root).unwrap_or(&path));
    if globs.matches(&rel_text) && state.seen_files.insert(canonical) {
        state.matched_files.push(path);
    }
}

fn walk_client_dir(
    root: &Path,
    canonical_root: &Path,
    start_dir: &Path,
    globs: &CompiledClientGlobs,
    state: &mut ClientWalkState,
) {
    let Ok(start_canonical) = dunce::canonicalize(start_dir) else {
        return;
    };
    if !start_canonical.starts_with(canonical_root) || !state.visited_dirs.insert(start_canonical) {
        return;
    }

    let mut stack = vec![start_dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if state.matched_files.len() >= MAX_CLIENT_FILES {
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if state.matched_files.len() >= MAX_CLIENT_FILES {
                break;
            }
            process_dir_entry(root, canonical_root, &entry, globs, state, &mut stack);
        }
    }
}

fn process_dir_entry(
    root: &Path,
    canonical_root: &Path,
    entry: &std::fs::DirEntry,
    globs: &CompiledClientGlobs,
    state: &mut ClientWalkState,
    stack: &mut Vec<PathBuf>,
) {
    let file_name = entry.file_name();
    let Some(name_str) = file_name.to_str() else {
        return;
    };
    let path = entry.path();
    let Ok(canonical) = dunce::canonicalize(&path) else {
        return;
    };
    if !canonical.starts_with(canonical_root) {
        return;
    }
    if canonical.is_dir() {
        if !SKIP_DIRS.contains(&name_str) && state.visited_dirs.insert(canonical) {
            stack.push(path);
        }
        return;
    }
    if canonical.is_file() {
        let rel_text = host_path_text(path.strip_prefix(root).unwrap_or(&path));
        if globs.matches(&rel_text) && state.seen_files.insert(canonical) {
            state.matched_files.push(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsafe_relative_paths() {
        assert!(is_safe_relative_path("openapi.json"));
        assert!(is_safe_relative_path("specs/api.yaml"));
        assert!(!is_safe_relative_path(""));
        assert!(!is_safe_relative_path("../secret.json"));
        assert!(!is_safe_relative_path("specs/../../secret.json"));
        assert!(!is_safe_relative_path("/etc/passwd"));
    }

    #[test]
    fn negation_glob_excludes_generated_client_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("ios/App")).unwrap();
        std::fs::create_dir_all(root.join("ios/Generated")).unwrap();
        std::fs::write(root.join("ios/App/Service.swift"), "").unwrap();
        std::fs::write(root.join("ios/Generated/Api.swift"), "").unwrap();

        let canonical_root = dunce::canonicalize(root).unwrap();
        let matched = expand_client_files(
            root,
            &canonical_root,
            &["ios/**/*.swift".to_owned(), "!ios/Generated/**".to_owned()],
        );
        let rel: Vec<String> = matched
            .iter()
            .map(|p| host_path_text(p.strip_prefix(root).unwrap()))
            .collect();
        assert_eq!(rel, vec!["ios/App/Service.swift"]);
    }
}
