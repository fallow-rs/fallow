//! Follow local GitLab includes from the repository root. Remote templates
//! and project includes belong to other repositories.

use super::support;
use fallow_io::path_guard::outside_link;
use std::path::{Component, Path, PathBuf};

use support::yaml::YamlNode;

use super::action_outputs::{is_commit, is_v3_action_ref, old_pin};
use super::invocation_files::Note;

/// The v3 ref of a remote URL of the Fallow template, as in
/// `https://raw.githubusercontent.com/fallow-rs/fallow/v3.59.1/ci/gitlab-ci.yml`.
fn old_template_ref(url: &str) -> Option<&str> {
    let (_, rest) = url.split_once("/fallow-rs/fallow/")?;
    let (reference, _) = rest.split_once("/ci/")?;
    let pin = reference.rsplit('/').next()?;
    (is_commit(pin) || old_pin(pin) || is_v3_action_ref(pin)).then_some(pin)
}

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
        let local = item
            .get("local")
            .or_else(|| item.get("remote"))
            .unwrap_or(item);
        let Some(value) = local.as_str() else { return };
        let line = local
            .byte_range()
            .map_or(1, |span| source[..span.start].matches('\n').count() + 1);
        if value.contains("://") {
            if let Some(pin) = old_template_ref(value) {
                notes.push((line, format!("The include uses the Fallow template of `{pin}`. Update the ref in the URL to `v4` when you upgrade to v4")));
            }
            return;
        }
        let name = value.strip_prefix('/').unwrap_or(value);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_remote_fallow_template_with_a_v3_ref_needs_an_update() {
        let base = "https://raw.githubusercontent.com/fallow-rs/fallow";
        for (reference, noted) in [
            ("v3.59.1", true),
            ("v3", true),
            ("refs/tags/v3.58.0", true),
            ("0123456789abcdef", true),
            ("v4", false),
            ("v4.0.1", false),
            ("main", false),
        ] {
            let url = format!("{base}/{reference}/ci/gitlab-ci.yml");
            for source in [
                format!("include:\n  - remote: {url}\n"),
                format!("include:\n  '{url}'\n"),
            ] {
                let document = support::yaml::parse_with_locations(&source).unwrap();
                let mut notes = Vec::new();
                let files = local_files(&source, document.root(), Path::new("/x"), &[], &mut notes);
                assert!(files.is_empty());
                assert_eq!(notes.len(), usize::from(noted), "{source}: {notes:?}");
                assert!(notes.iter().all(|(line, _)| *line == 2), "{notes:?}");
            }
        }
        let other = "include:\n  remote: https://example.com/v3.1.0/ci/template.yml\n";
        let document = support::yaml::parse_with_locations(other).unwrap();
        let mut notes = Vec::new();
        local_files(other, document.root(), Path::new("/x"), &[], &mut notes);
        assert!(notes.is_empty(), "{notes:?}");
    }
}
