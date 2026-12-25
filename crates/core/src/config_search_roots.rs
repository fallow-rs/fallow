//! The directories that the root plugin run searches for config files.

use std::path::{Path, PathBuf};

/// The directories that the root plugin run searches for config files: the
/// project root, each directory above a discovered file, and each workspace
/// root. A workspace that holds only a manifest and a config file has no
/// discovered file, but its config still names the packages of its manifest.
///
/// Production mode skips the workspace roots. It has no candidate index, so a
/// search root is a walk of the disk that ignores `.gitignore`, and it turns
/// the unused devDependency check off.
pub fn collect_config_search_roots(
    config: &fallow_config::ResolvedConfig,
    file_paths: &[PathBuf],
    workspaces: &[fallow_config::WorkspaceInfo],
) -> Vec<PathBuf> {
    let workspaces = if config.production() { &[] } else { workspaces };
    // The Wrangler plugin gets its config files by path. They add no search
    // root, because a search root applies to the configs of every plugin.
    let file_paths = file_paths
        .iter()
        .filter(|path| !crate::plugins::wrangler::is_config_file(path));
    search_roots(&config.root, file_paths, workspaces)
}

fn search_roots<'a>(
    root: &Path,
    file_paths: impl IntoIterator<Item = &'a PathBuf>,
    workspaces: &[fallow_config::WorkspaceInfo],
) -> Vec<PathBuf> {
    let mut roots: rustc_hash::FxHashSet<PathBuf> = rustc_hash::FxHashSet::default();
    roots.insert(root.to_path_buf());

    for file_path in file_paths {
        let mut current = file_path.parent();
        while let Some(dir) = current {
            if fallow_types::strip_path_prefix(dir, root).is_none() || roots.contains(dir) {
                break;
            }
            roots.insert(dir.to_path_buf());
            if dir == root {
                break;
            }
            current = dir.parent();
        }
    }

    roots.extend(
        workspaces
            .iter()
            .filter(|ws| ws.root.starts_with(root))
            .map(|ws| ws.root.clone()),
    );

    let mut roots_vec: Vec<_> = roots.into_iter().collect();
    roots_vec.sort_by(|a, b| fallow_types::cmp_paths(a, b));
    roots_vec
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collect_config_search_roots_includes_file_ancestors_once() {
        let root = PathBuf::from("/repo");
        let search_roots = search_roots(
            &root,
            &[
                root.join("apps/query/src/main.ts"),
                root.join("packages/shared/lib/index.ts"),
            ],
            &[],
        );

        assert_eq!(
            search_roots,
            vec![
                root.clone(),
                root.join("apps"),
                root.join("apps/query"),
                root.join("apps/query/src"),
                root.join("packages"),
                root.join("packages/shared"),
                root.join("packages/shared/lib"),
            ]
        );
    }
}
