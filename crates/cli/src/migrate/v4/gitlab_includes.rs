//! Follow local GitLab includes from the repository root. Remote templates
//! and project includes belong to other repositories.

use super::support;
use fallow_io::path_guard::outside_link;
use std::path::{Component, Path, PathBuf};

use support::yaml::YamlNode;

use super::invocation_files::Note;

pub(super) fn local_files(
    source: &str,
    document: YamlNode<'_>,
    root: &Path,
    candidates: &[PathBuf],
    notes: &mut Vec<Note>,
) -> Vec<PathBuf> {
    let Some(include) = document.get("include") else {
        return Vec::new();
    };
    let mut paths = Vec::new();
    let mut collect = |item: YamlNode<'_>| {
        let local = item.get("local").unwrap_or(item);
        let Some(value) = local.as_str() else { return };
        if value.contains("://") {
            return;
        }
        let name = value.strip_prefix('/').unwrap_or(value);
        let line = local
            .byte_range()
            .map_or(1, |span| source[..span.start].matches('\n').count() + 1);
        let path = Path::new(name);
        let safe = path
            .components()
            .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
            && !name.contains(['$', '\\'])
            && matches!(
                path.extension().and_then(|ext| ext.to_str()),
                Some("yml" | "yaml")
            );
        let before = paths.len();
        if safe && name.contains(['*', '?', '[']) {
            if let Ok(glob) = globset::GlobBuilder::new(name)
                .literal_separator(true)
                .build()
            {
                let matcher = glob.compile_matcher();
                paths.extend(
                    candidates
                        .iter()
                        .filter(|file| {
                            file.strip_prefix(root)
                                .is_ok_and(|rel| matcher.is_match(rel))
                        })
                        .cloned(),
                );
                paths[before..].sort();
            }
        } else if safe {
            let file = root.join(path);
            // A link in the project can name a network path. On Windows, a
            // file check on it connects to that server.
            if outside_link(root, &file).is_none() && file.is_file() {
                paths.push(file);
            }
        }
        if before == paths.len() {
            notes.push((line, format!("Check local include `{value}` for FALLOW_ONLY_RULES and the v4 analysis options")));
        }
    };
    if let Some(items) = include.as_sequence() {
        items.for_each(collect);
    } else {
        collect(include);
    }
    // Keep directive order. A later include overrides an earlier one.
    paths
}
