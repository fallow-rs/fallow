//! Finds the composite GitHub Actions of a project.

use std::path::Path;

use super::{CiFile, CiFormat};

/// The run steps of the composite actions in `.github/actions/<name>/` and
/// `.github/actions/<group>/<name>/`, and of the root `action.yml`, with the
/// directory of each action relative to the project root.
pub(super) fn read_composite_actions(root: &Path) -> Vec<CiFile> {
    let mut actions = Vec::new();
    push_action_file(root, "", &mut actions);
    let Some(entries) =
        crate::discover::project_read::read_project_dir(root, &root.join(".github/actions"))
    else {
        return actions;
    };
    let mut dirs: Vec<String> = entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| format!(".github/actions/{}", entry.file_name().to_string_lossy()))
        .collect();
    dirs.sort();
    for dir in dirs {
        if push_action_file(root, &dir, &mut actions) {
            continue;
        }
        let Some(children) =
            crate::discover::project_read::read_project_dir(root, &root.join(&dir))
        else {
            continue;
        };
        let mut nested: Vec<String> = children
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .map(|entry| format!("{dir}/{}", entry.file_name().to_string_lossy()))
            .collect();
        nested.sort();
        for child in nested {
            push_action_file(root, &child, &mut actions);
        }
    }
    actions
}

/// Read the `action.yml` (or `action.yaml`) in `dir`. Returns whether the
/// directory holds one.
fn push_action_file(root: &Path, dir: &str, actions: &mut Vec<CiFile>) -> bool {
    ["action.yml", "action.yaml"].iter().any(|name| {
        let Some(content) =
            crate::discover::project_read::read_project_file(root, &root.join(dir).join(name))
        else {
            return false;
        };
        let file = if dir.is_empty() {
            (*name).to_string()
        } else {
            format!("{dir}/{name}")
        };
        actions.push(CiFile {
            file,
            format: CiFormat::GitHub,
            action_dir: Some(dir.to_string()),
            content,
        });
        true
    })
}
