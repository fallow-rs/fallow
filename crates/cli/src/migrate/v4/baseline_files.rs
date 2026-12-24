//! Baseline files that only a command option or a CI input names. The config
//! owns the automatic conversion, so these files need `--baseline`.

use std::path::{Path, PathBuf};

use fallow_io::path_guard::outside_link;

use super::files::{Edit, Plan};
use super::support;

/// Text files that can run Fallow, next to the files that the migration edits.
const SCRIPT_EXTENSIONS: &[&str] = &["sh", "bash", "ps1", "cmd", "bat", "mk", "yml", "yaml"];

fn can_run_commands(path: &Path) -> bool {
    path.extension()
        .is_none_or(|ext| SCRIPT_EXTENSIONS.iter().any(|known| ext == *known))
}

/// The JSON paths on the lines that mention a baseline, with their line.
fn named_files(source: &str) -> impl Iterator<Item = (usize, &str)> {
    source
        .lines()
        .enumerate()
        .filter(|(_, line)| line.contains("baseline") || line.contains("BASELINE"))
        .flat_map(|(index, line)| {
            line.split(|ch: char| {
                ch.is_whitespace() || matches!(ch, '"' | '\'' | '`' | '=' | ',' | ';' | '(' | ')')
            })
            .filter(|word| Path::new(word).extension().is_some_and(|ext| ext == "json"))
            .map(move |word| (index + 1, word))
        })
}

/// The steps for the version 3 baselines that the plan does not convert.
pub(super) fn unconverted<'a>(
    plan: &Plan,
    edited: impl Iterator<Item = &'a PathBuf>,
    candidates: &'a [PathBuf],
) -> Vec<String> {
    let mut steps = Vec::new();
    let root = plan.root.clone();
    let mut scripts: Vec<&PathBuf> = edited
        .chain(candidates.iter().filter(|path| can_run_commands(path)))
        .collect();
    scripts.sort();
    scripts.dedup();
    let mut seen = rustc_hash::FxHashSet::default();
    for script in scripts {
        let Ok(text) = fallow_io::read_guard::read_to_string_inside(&root, script, 1024 * 1024)
        else {
            continue;
        };
        if !text.contains("fallow") && !text.contains("FALLOW_") {
            continue;
        }
        for (line, name) in named_files(&text) {
            // A package script runs in the directory of its package.
            let found = [script.parent(), Some(root.as_path())]
                .into_iter()
                .flatten()
                .map(|dir| dir.join(name))
                // The script can name any path. On Windows, a file check on a
                // network path connects to its server, so refuse a path
                // outside the project before the file check.
                .find(|path| outside_link(&root, path).is_none() && path.is_file());
            let Some(file) = found.and_then(|path| Edit::read(&root, &path).ok()) else {
                continue;
            };
            if plan.has(&file.path)
                || plan.is_noted_baseline(&file.path)
                || !seen.insert(file.path.clone())
            {
                continue;
            }
            if !support::is_v3_baseline(file.before()) {
                continue;
            }
            let display = |path: &Path| path.to_string_lossy().replace('\\', "/");
            let baseline = display(&file.path);
            let convert = support::shell_path_arg(&baseline).map_or_else(
                || "`fallow migrate v4 --write` with `--baseline` and this path".to_owned(),
                |arg| format!("`fallow migrate v4 --write --baseline {arg}`"),
            );
            let config = if text
                .lines()
                .nth(line - 1)
                .is_some_and(|line| line.contains("--config"))
            {
                " Pass the config of this line with `--config` to record its settings."
            } else {
                ""
            };
            steps.push(format!(
                "{}:{line}: {baseline} is a version 3 baseline, and version 4 rejects this format. This migration converts only the baselines that the config names. From the project root, run {convert} to convert this file.{config}",
                display(script.strip_prefix(&root).unwrap_or(script)),
            ));
        }
    }
    steps
}

/// The steps for the variables that v4 rejects. Fallow 3 does not read the new
/// name, so the change belongs to the upgrade of the package.
pub(super) fn removed_variables<'a>(
    plan: &Plan,
    edited: impl Iterator<Item = &'a PathBuf>,
    candidates: &'a [PathBuf],
) -> Vec<String> {
    let mut files: Vec<&PathBuf> = edited
        .chain(candidates.iter().filter(|path| can_run_commands(path)))
        .collect();
    files.sort();
    files.dedup();
    let mut steps = Vec::new();
    for file in files {
        let Ok(text) = fallow_io::read_guard::read_to_string_inside(&plan.root, file, 1024 * 1024)
        else {
            continue;
        };
        let place = file.strip_prefix(&plan.root).unwrap_or(file);
        let place = place.to_string_lossy().replace('\\', "/");
        for (old, new) in support::removed_options::VARIABLES {
            for (index, line) in text.lines().enumerate() {
                let is_set = line
                    .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_')
                    .any(|word| word == *old);
                let place = format!("{place}:{}:", index + 1);
                let is_noted = |note: &String| note.starts_with(&place) && note.contains(old);
                if is_set && !line.trim_start().starts_with('#') && !plan.notes.iter().any(is_noted)
                {
                    steps.push(format!(
                        "{place} v4 exits 2 when `{old}` is set. Rename it to `{new}` when you upgrade. Fallow 3 does not read the new name."
                    ));
                }
            }
        }
    }
    steps
}

/// The versions that can run the migrated commands.
pub(super) fn version_note(plan: &Plan) -> String {
    if plan.introduces("--include-duplication") {
        return "The rewritten scripts, workflows and CI variables require fallow 4.0 or newer (`--include-duplication` is not accepted by fallow 3.59).".to_owned();
    }
    if plan.introduces("--candidates") {
        return "The rewritten scripts, workflows and CI variables require fallow 4.0 or newer (`--candidates` is not accepted by fallow 3.59).".to_owned();
    }
    if plan.introduces("--production-duplication") {
        return "The rewritten scripts, workflows and CI variables require fallow 4.0 or newer (`--production-duplication` is not accepted by fallow 3.59).".to_owned();
    }
    let floor = if plan.introduces("--duplication-baseline") {
        "3.59.1"
    } else {
        "3.59"
    };
    format!(
        "The rewritten scripts, workflows and CI variables need fallow {floor} or newer, and work on v4."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_removed_variable_gets_a_step_in_each_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        let script = "# FALLOW_PRODUCTION_DUPES\nexport FALLOW_PRODUCTION_DUPES=true\n";
        for (path, text) in [
            ("ci.sh", script),
            (
                "package.json",
                r#"{"scripts":{"a":"FALLOW_PRODUCTION_DUPES=1 fallow"}}"#,
            ),
            ("new.sh", "export FALLOW_PRODUCTION_DUPLICATION=true\n"),
        ] {
            std::fs::write(root.join(path), text).unwrap();
        }
        let edited = [root.join("package.json")];
        let candidates = [root.join("ci.sh"), root.join("new.sh")];
        let steps = removed_variables(&Plan::new(&root), edited.iter(), &candidates);
        assert_eq!(steps.len(), 2, "{steps:?}");
        for (step, place) in steps.iter().zip(["ci.sh:2: ", "package.json:1: "]) {
            assert!(step.starts_with(place), "{step}");
            assert!(
                step.contains("Rename it to `FALLOW_PRODUCTION_DUPLICATION`"),
                "{step}"
            );
        }
    }

    #[test]
    fn a_baseline_that_only_a_command_names_needs_a_note() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        let package = root.join("packages/app");
        std::fs::create_dir_all(&package).unwrap();
        for (path, text) in [
            ("old.json", r#"{"clone_groups":[]}"#),
            ("new.json", r#"{"version":4,"duplication":{}}"#),
            ("planned.json", r#"{"kind":"health"}"#),
            ("data.json", r#"{"kind":"other"}"#),
            ("packages/app/local.json", r#"{"kind":"dead-code"}"#),
            (
                "ci.sh",
                "fallow audit --dupes-baseline old.json --health-baseline planned.json\nfallow dupes --baseline=new.json\nfallow dupes --baseline data.json\n",
            ),
            (
                "packages/app/package.json",
                r#"{"scripts":{"lint":"fallow dead-code --baseline ./local.json"}}"#,
            ),
        ] {
            std::fs::write(root.join(path), text).unwrap();
        }
        let mut plan = Plan::new(&root);
        let mut planned = Edit::read(&root, &root.join("planned.json")).unwrap();
        planned.after = "{}".to_owned();
        plan.add(planned).unwrap();
        let edited = [package.join("package.json")];
        let steps = unconverted(&plan, edited.iter(), &[root.join("ci.sh")]);
        assert_eq!(steps.len(), 2, "{steps:?}");
        assert!(steps[0].starts_with("ci.sh:1: old.json is a version 3 baseline"));
        assert!(steps[0].contains("`fallow migrate v4 --write --baseline old.json`"));
        assert!(steps[1].starts_with(
            "packages/app/package.json:1: packages/app/local.json is a version 3 baseline"
        ));
        assert!(steps[1].contains("--baseline packages/app/local.json`"));
    }
}
