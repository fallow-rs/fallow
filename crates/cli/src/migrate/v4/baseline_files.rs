//! Baseline files that only a command option or a CI input names. The config
//! owns the automatic conversion, so these files need a manual step.

use std::path::{Path, PathBuf};

use fallow_io::path_guard::outside_link;

use super::files::{Edit, Plan};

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

/// The config key and the command that saves a baseline in the version 3
/// format. A version 4 file has a `version` and no `kind`.
fn version_three(source: &str) -> Option<(&'static str, &'static str)> {
    let value: serde_json::Value = serde_json::from_str(source).ok()?;
    if value.get("version").is_some() {
        return None;
    }
    match value.get("kind")?.as_str()? {
        "dead-code" => Some(("dead_code", "dead-code")),
        "health" => Some(("health", "health")),
        "dupes" => Some(("duplication", "duplication")),
        _ => None,
    }
}

/// Add a note for each version 3 baseline that the plan does not convert.
pub(super) fn note_unconverted<'a>(
    plan: &mut Plan,
    edited: impl Iterator<Item = &'a PathBuf>,
    candidates: &'a [PathBuf],
) {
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
            let Some((key, command)) = version_three(file.before()) else {
                continue;
            };
            let display = |path: &Path| path.to_string_lossy().replace('\\', "/");
            let baseline = display(&file.path);
            plan.notes.push(format!(
                "{}:{line}: {baseline} is a version 3 baseline, and version 4 rejects this format. The migration converts only the baselines that the config names. Save it again on version 4 with `fallow {command} --save-baseline {baseline}`. To convert it instead, set `baselines.{key}` to this path and repeat the migration. A config key applies to each command that reads this baseline.",
                display(script.strip_prefix(&root).unwrap_or(script)),
            ));
        }
    }
}

/// The versions that can run the migrated commands.
pub(super) fn version_note(plan: &Plan) -> String {
    if plan.introduces("--include-duplication") {
        return "The rewritten scripts, workflows and CI variables require fallow 4.0 or newer (`--include-duplication` is not accepted by fallow 3.59).".to_owned();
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
    fn a_baseline_that_only_a_command_names_needs_a_note() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        let package = root.join("packages/app");
        std::fs::create_dir_all(&package).unwrap();
        for (path, text) in [
            ("old.json", r#"{"kind":"dupes","clone_groups":[]}"#),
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
        plan.notes.clear();
        let mut planned = Edit::read(&root, &root.join("planned.json")).unwrap();
        planned.after = "{}".to_owned();
        plan.add(planned).unwrap();
        let edited = [package.join("package.json")];
        note_unconverted(&mut plan, edited.iter(), &[root.join("ci.sh")]);
        assert_eq!(plan.notes.len(), 2, "{:?}", plan.notes);
        assert!(plan.notes[0].starts_with("ci.sh:1: old.json is a version 3 baseline"));
        assert!(plan.notes[0].contains("`baselines.duplication`"));
        assert!(plan.notes[1].starts_with(
            "packages/app/package.json:1: packages/app/local.json is a version 3 baseline"
        ));
        assert!(plan.notes[1].contains("`fallow dead-code --save-baseline"));
    }
}
