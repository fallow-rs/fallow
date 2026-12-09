//! Bounded pre-check and gitignore-aware scan for skipped hidden directories.
//!
//! Avoids constructing a `WalkBuilder` (and re-parsing parent `.gitignore`
//! files) for dotdirs like `.vscode/` that hold no candidate module files,
//! while falling back to the full gitignore walk whenever a candidate source
//! file or entry ceiling is encountered.

use std::path::{Path, PathBuf};

use fallow_config::ResolvedConfig;

use super::SCRIPT_SCOPE_DENYLIST;
use super::walk::{
    DOTDIR_SCAN_MAX_DEPTH, DOTDIR_SCAN_MAX_ENTRIES, has_module_extension, is_excluded_from_analysis,
};

enum QuickScanOutcome {
    /// Exhaustively confirmed no reportable source file exists within the
    /// depth cap (without reading `.gitignore` files), after visiting `visited`
    /// directory entries (including the root dotdir at depth 0).
    NoSource { visited: usize },
    /// Found a candidate source file, an ignore file, an entry cap, or an I/O
    /// error; run the gitignore-aware `WalkBuilder`.
    NeedsGitignoreWalk,
}

enum EntryVerdict {
    Skip,
    Descend(PathBuf),
    NeedsGitignoreWalk,
}

fn is_ignore_control_file(name: &std::ffi::OsStr) -> bool {
    matches!(
        name.to_str(),
        Some(".gitignore" | ".ignore" | ".rgignore" | ".fallowignore")
    )
}

fn inspect_dotdir_entry(
    entry_res: std::io::Result<std::fs::DirEntry>,
    depth: usize,
    config: &ResolvedConfig,
    production_excludes: Option<&globset::GlobSet>,
) -> EntryVerdict {
    let Ok(entry) = entry_res else {
        return EntryVerdict::NeedsGitignoreWalk;
    };
    let Ok(ft) = entry.file_type() else {
        return EntryVerdict::NeedsGitignoreWalk;
    };
    #[expect(
        clippy::filetype_is_file,
        reason = "regular files only is the point: !is_dir() would readmit fifos and sockets"
    )]
    let is_regular_file = ft.is_file();
    if ft.is_dir() {
        let allowed = entry
            .file_name()
            .to_str()
            .is_none_or(|name| !SCRIPT_SCOPE_DENYLIST.contains(&name) && name != "node_modules");
        if allowed && depth + 1 < DOTDIR_SCAN_MAX_DEPTH + 1 {
            return EntryVerdict::Descend(entry.path());
        }
        return EntryVerdict::Skip;
    }
    if is_regular_file {
        if is_ignore_control_file(&entry.file_name()) {
            return EntryVerdict::NeedsGitignoreWalk;
        }
        let path = entry.path();
        if has_module_extension(&path)
            && !is_excluded_from_analysis(config, production_excludes, &path)
        {
            return EntryVerdict::NeedsGitignoreWalk;
        }
    }
    EntryVerdict::Skip
}

/// Bounded `read_dir` pre-check over `dir` up to `DOTDIR_SCAN_MAX_DEPTH + 1`.
///
/// Since gitignore rules can only prune entries (never add files or follow
/// symlinks), finding zero matching regular files and zero ignore control files
/// across the complete bounded subtree proves the gitignore walk would also
/// return `false` without emitting ignore-file warnings.
fn quick_scan_dotdir(
    config: &ResolvedConfig,
    production_excludes: Option<&globset::GlobSet>,
    dir: &Path,
    max_entries: usize,
) -> QuickScanOutcome {
    if max_entries <= 1 {
        return QuickScanOutcome::NeedsGitignoreWalk;
    }
    let mut visited = 1_usize; // root directory at depth 0
    let mut stack: Vec<(PathBuf, usize)> = vec![(dir.to_path_buf(), 0)];

    while let Some((cur_dir, depth)) = stack.pop() {
        let Ok(read_dir) = std::fs::read_dir(&cur_dir) else {
            return QuickScanOutcome::NeedsGitignoreWalk;
        };
        for entry_res in read_dir {
            visited += 1;
            if visited >= max_entries {
                return QuickScanOutcome::NeedsGitignoreWalk;
            }
            match inspect_dotdir_entry(entry_res, depth, config, production_excludes) {
                EntryVerdict::Skip => {}
                EntryVerdict::Descend(path) => stack.push((path, depth + 1)),
                EntryVerdict::NeedsGitignoreWalk => {
                    return QuickScanOutcome::NeedsGitignoreWalk;
                }
            }
        }
    }

    QuickScanOutcome::NoSource { visited }
}

/// Depth- and entry-capped search for one reportable source file, stopping at
/// the first hit. Never a recursive walk of an unbounded tree: the ceiling is
/// `1 + DOTDIR_SCAN_MAX_ENTRIES` directory reads for one dotdir, and
/// `DOTDIR_SCAN_TOTAL_ENTRIES` across the whole walk.
///
/// Runs a lightweight `read_dir` pre-check first and falls back to
/// `fallow_config::source_walk_builder` (the git settings of the source walk)
/// whenever a candidate source file, ignore file, or entry cap is reached,
/// because "the project has not excluded it" has to mean what git means.
pub(super) fn scan_for_reportable_source(
    config: &ResolvedConfig,
    production_excludes: Option<&globset::GlobSet>,
    dir: &Path,
    budget: &mut usize,
) -> bool {
    if *budget == 0 {
        return false;
    }

    let max_entries = DOTDIR_SCAN_MAX_ENTRIES.min(*budget);
    if let QuickScanOutcome::NoSource { visited } =
        quick_scan_dotdir(config, production_excludes, dir, max_entries)
    {
        *budget = budget.saturating_sub(visited);
        return false;
    }

    let mut builder = fallow_config::source_walk_builder(dir, |entry| {
        if entry.depth() == 0 || !entry.file_type().is_some_and(|ft| ft.is_dir()) {
            return true;
        }
        entry
            .file_name()
            .to_str()
            .is_none_or(|name| !SCRIPT_SCOPE_DENYLIST.contains(&name) && name != "node_modules")
    });
    builder
        .follow_links(false)
        .max_depth(Some(DOTDIR_SCAN_MAX_DEPTH + 1))
        .threads(1);

    let mut per_dotdir = DOTDIR_SCAN_MAX_ENTRIES;
    for entry in builder.build() {
        if per_dotdir == 0 || *budget == 0 {
            return false;
        }
        per_dotdir -= 1;
        *budget -= 1;
        let Ok(entry) = entry else {
            continue;
        };
        // Regular files only. A symlink is never followed out of the scan, and
        // a fifo or a socket named `pipe.ts` is not source either.
        #[expect(
            clippy::filetype_is_file,
            reason = "regular files only is the point: !is_dir() would readmit fifos and sockets"
        )]
        let is_regular_file = entry
            .file_type()
            .is_some_and(|file_type| file_type.is_file());
        if !is_regular_file {
            continue;
        }
        if has_module_extension(entry.path())
            && !is_excluded_from_analysis(config, production_excludes, entry.path())
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use fallow_config::{FallowConfig, OutputFormat};

    use super::*;

    fn test_config(root: PathBuf) -> ResolvedConfig {
        FallowConfig::default().resolve(root, OutputFormat::Human, 1, true, true, None)
    }

    #[test]
    fn quick_scan_skips_gitignore_walk_for_non_source_dotdirs_and_counts_entries() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let vscode = dir.path().join(".vscode");
        std::fs::create_dir_all(&vscode).expect("mkdir .vscode");
        std::fs::write(vscode.join("settings.json"), "{}").expect("write settings");
        std::fs::write(vscode.join("extensions.json"), "{}").expect("write extensions");

        let config = test_config(dir.path().to_path_buf());
        let mut budget = 10;
        assert!(!scan_for_reportable_source(
            &config,
            None,
            &vscode,
            &mut budget
        ));
        assert_eq!(budget, 7, "root dotdir plus two files consume 3 entries");
    }

    #[test]
    fn quick_scan_falls_back_when_source_file_exists_at_max_depth() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let deep = dir.path().join(".tooling/a/b");
        std::fs::create_dir_all(&deep).expect("mkdir deep");
        std::fs::write(deep.join("mod.ts"), "export const x = 1;\n").expect("write mod.ts");

        let config = test_config(dir.path().to_path_buf());
        assert!(matches!(
            quick_scan_dotdir(
                &config,
                None,
                &dir.path().join(".tooling"),
                DOTDIR_SCAN_MAX_ENTRIES,
            ),
            QuickScanOutcome::NeedsGitignoreWalk
        ));
    }

    #[test]
    fn quick_scan_falls_back_when_dotdir_contains_ignore_file() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let sub = dir.path().join(".tooling/sub");
        std::fs::create_dir_all(&sub).expect("mkdir sub");
        std::fs::write(sub.join(".ignore"), "*.log\n").expect("write .ignore");

        let config = test_config(dir.path().to_path_buf());
        assert!(matches!(
            quick_scan_dotdir(
                &config,
                None,
                &dir.path().join(".tooling"),
                DOTDIR_SCAN_MAX_ENTRIES,
            ),
            QuickScanOutcome::NeedsGitignoreWalk
        ));
    }
}
