//! Discover unmigrated secondary configs and child directory configs
//! so `migrate v4` can give actionable follow-up commands.

use std::path::{Path, PathBuf};

use fallow_io::read_guard::{DEFAULT_MAX_READ_BYTES, read_to_string_inside};
use rustc_hash::FxHashSet;

use super::files::Plan;
use super::{config, config_format, parse, support};

const SKIPPED_CHILD_DIRS: &[&str] = &[
    "node_modules",
    "target",
    "dist",
    "build",
    "coverage",
    "vendor",
    "out",
];
const MAX_CHILD_DEPTH: usize = 4;
const MAX_INLINE_CHILD_CONFIGS: usize = 10;

/// Append notes for unmigrated secondary configs and child-directory configs
/// inside `plan.root`.
pub(super) fn add(plan: &mut Plan, handled: &FxHashSet<PathBuf>) {
    let mut all_handled = handled.clone();
    add_secondary_config_notes(plan, &mut all_handled);
    add_child_config_notes(plan, &all_handled);
}

fn add_secondary_config_notes(plan: &mut Plan, handled: &mut FxHashSet<PathBuf>) {
    let mut candidates = plan.shared.referenced_configs().to_vec();
    candidates.extend(sibling_root_configs(&plan.root));

    let mut seen = FxHashSet::default();
    let mut found: Vec<(String, PathBuf)> = Vec::new();
    for candidate in candidates {
        let Ok(meta) = std::fs::symlink_metadata(&candidate) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        let Ok(canonical) = dunce::canonicalize(&candidate) else {
            continue;
        };
        if !canonical.starts_with(&plan.root)
            || handled.contains(&canonical)
            || !seen.insert(canonical.clone())
        {
            continue;
        }
        if !config_file_needs_migration(&plan.root, &canonical, handled, plan.v3_test_patterns) {
            continue;
        }
        let display = display_path(&plan.root, &canonical);
        found.push((display, canonical));
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));

    for (display, canonical) in found {
        handled.insert(canonical);
        let note = match support::shell_path_arg(&display) {
            Some(arg) => format!(
                "Secondary config {display} uses v3 settings. From the project root, run `fallow migrate v4 --write --config {arg}`."
            ),
            None => format!(
                "Secondary config {display} uses v3 settings. From the project root, run `fallow migrate v4 --write --config` on it."
            ),
        };
        plan.notes.push(note);
    }
}

fn sibling_root_configs(root: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_type()
                .is_ok_and(|ft| !ft.is_dir() && !ft.is_symlink())
        })
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(is_sibling_config_name)
        })
        .map(|entry| entry.path())
        .collect()
}

fn is_sibling_config_name(name: &str) -> bool {
    let has_middle = |prefix: &str, suffix: &str| {
        name.strip_prefix(prefix)
            .and_then(|rest| rest.strip_suffix(suffix))
            .is_some_and(|mid| !mid.is_empty())
    };
    support::CONFIG_FILE_NAMES.contains(&name)
        || has_middle(".fallowrc.", ".json")
        || has_middle(".fallowrc.", ".jsonc")
        || has_middle("fallow.", ".toml")
}

fn is_valid_v4_config(value: &serde_json::Value) -> bool {
    let mut candidate = value.clone();
    if let Some(obj) = candidate.as_object_mut() {
        obj.remove("extends");
    }
    support::load_upgraded_settings(&candidate).is_ok()
}

fn config_file_needs_migration(
    root: &Path,
    path: &Path,
    handled: &FxHashSet<PathBuf>,
    live: config::V3TestPatterns,
) -> bool {
    let Ok(source) = read_to_string_inside(root, path, DEFAULT_MAX_READ_BYTES) else {
        return false;
    };
    let Ok(before) = parse(&source, config_format(path)) else {
        return false;
    };
    if support::config_has_known_v3_signal(&before) {
        return true;
    }
    if before.get("extends").is_some()
        && let Ok((ancestors, _)) = support::migration_extends_order(root, path)
        && ancestors.iter().any(|ancestor| {
            !handled.contains(ancestor) && ancestor_needs_migration(root, ancestor, live)
        })
    {
        return true;
    }
    if is_valid_v4_config(&before) {
        return false;
    }
    let mut after = before.clone();
    config::upgrade(&mut after, &before, false, live, &mut Vec::new()).is_ok() && after != before
}

fn ancestor_needs_migration(root: &Path, path: &Path, live: config::V3TestPatterns) -> bool {
    let Ok(source) = read_to_string_inside(root, path, DEFAULT_MAX_READ_BYTES) else {
        return false;
    };
    let Ok(before) = parse(&source, config_format(path)) else {
        return false;
    };
    if support::config_has_known_v3_signal(&before) {
        return true;
    }
    if is_valid_v4_config(&before) {
        return false;
    }
    let mut after = before.clone();
    config::upgrade(&mut after, &before, false, live, &mut Vec::new()).is_ok() && after != before
}

struct ChildConfig {
    dir: String,
    file: String,
    extends_outside: bool,
}

impl ChildConfig {
    /// The option and the path that select this config. A run with `--root`
    /// refuses an `extends` source outside that root. Without such a source,
    /// `--root` also resolves the baseline paths of the child.
    fn option(&self) -> (&'static str, &str) {
        if self.extends_outside {
            ("--config", &self.file)
        } else {
            ("--root", &self.dir)
        }
    }
}

/// Whether the `extends` chain of a child config leaves its directory.
fn extends_outside(root: &Path, dir: &Path, config_path: &Path) -> bool {
    let Ok(dir) = dunce::canonicalize(dir) else {
        return false;
    };
    let mut seen = FxHashSet::default();
    let mut pending = vec![config_path.to_path_buf()];
    while let Some(path) = pending.pop() {
        if !seen.insert(path.clone()) {
            continue;
        }
        let Some(value) = read_to_string_inside(root, &path, DEFAULT_MAX_READ_BYTES)
            .ok()
            .and_then(|source| parse(&source, config_format(&path)).ok())
        else {
            continue;
        };
        let extends = &value["extends"];
        let entries = extends.as_str().into_iter().chain(
            extends
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(serde_json::Value::as_str),
        );
        for entry in entries.filter(|entry| !entry.contains("://")) {
            if let Some(package) = entry.strip_prefix("npm:") {
                let mut parts = package.split('/');
                let name: PathBuf = parts
                    .by_ref()
                    .take(if package.starts_with('@') { 2 } else { 1 })
                    .collect();
                if !dir.join("node_modules").join(name).is_dir() {
                    return true;
                }
                continue;
            }
            let target = path.parent().unwrap_or(&dir).join(entry);
            let target = dunce::canonicalize(&target).unwrap_or(target);
            if !target.starts_with(&dir) {
                return true;
            }
            pending.push(target);
        }
    }
    false
}

fn add_child_config_notes(plan: &mut Plan, handled: &FxHashSet<PathBuf>) {
    let mut found: Vec<ChildConfig> = Vec::new();
    collect_child_configs(
        &plan.root,
        &plan.root,
        0,
        handled,
        plan.v3_test_patterns,
        &mut found,
    );
    if found.is_empty() {
        return;
    }
    found.sort_by(|a, b| a.dir.cmp(&b.dir));

    if let [child] = &*found {
        let file = &child.file;
        let (option, path) = child.option();
        let note = match support::shell_path_arg(path) {
            Some(arg) => format!(
                "Found child config {file}. From the project root, run `fallow migrate v4 --write {option} {arg}`."
            ),
            None => format!(
                "Found child config {file}. Migrate it separately with `fallow migrate v4 --write {option}`."
            ),
        };
        plan.notes.push(note);
        return;
    }

    let shown = &found[..found.len().min(MAX_INLINE_CHILD_CONFIGS)];
    let remaining = found.len().saturating_sub(shown.len());
    let files: Vec<&str> = shown.iter().map(|child| child.file.as_str()).collect();
    let commands: Vec<String> = shown
        .iter()
        .filter_map(|child| {
            let (option, path) = child.option();
            support::shell_path_arg(path)
                .map(|arg| format!("`fallow migrate v4 --write {option} {arg}`"))
        })
        .collect();

    let suffix = if remaining > 0 {
        format!(", and {remaining} more")
    } else {
        String::new()
    };
    let file_list = files.join(", ");
    if commands.is_empty() {
        plan.notes.push(format!(
            "Found child configs: {file_list}{suffix}. Migrate each config separately with `fallow migrate v4 --write --config`."
        ));
    } else {
        let command_list = commands.join(", ");
        plan.notes.push(format!(
            "Found child configs: {file_list}{suffix}. From the project root, run: {command_list}{suffix}."
        ));
    }
}

fn collect_child_configs(
    root: &Path,
    dir: &Path,
    depth: usize,
    handled: &FxHashSet<PathBuf>,
    live: config::V3TestPatterns,
    found: &mut Vec<ChildConfig>,
) {
    if depth >= MAX_CHILD_DEPTH {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut subdirs = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() || !file_type.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if name_str.starts_with('.') || SKIPPED_CHILD_DIRS.contains(&name_str) {
            continue;
        }
        subdirs.push(entry.path());
    }
    subdirs.sort();

    for subdir in subdirs {
        if let Some(config_path) = first_child_config(&subdir, root, handled, live) {
            found.push(ChildConfig {
                dir: display_path(root, &subdir),
                file: display_path(root, &config_path),
                extends_outside: extends_outside(root, &subdir, &config_path),
            });
        }
        collect_child_configs(root, &subdir, depth + 1, handled, live, found);
    }
}

fn first_child_config(
    subdir: &Path,
    root: &Path,
    handled: &FxHashSet<PathBuf>,
    live: config::V3TestPatterns,
) -> Option<PathBuf> {
    for name in support::CONFIG_FILE_NAMES {
        let path = subdir.join(name);
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        // Only inspect the winning config file for this directory so a
        // lower-precedence shadowed file never generates a false hint.
        let Ok(canonical) = dunce::canonicalize(&path) else {
            return None;
        };
        if !canonical.starts_with(root)
            || handled.contains(&canonical)
            || !config_file_needs_migration(root, &canonical, handled, live)
        {
            return None;
        }
        return Some(canonical);
    }
    None
}

fn display_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shadowed_standard_configs_get_secondary_migration_notes_without_rewriting() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        let primary = root.join(".fallowrc.json");
        std::fs::write(&primary, r#"{"rules":{"unused-files":"error"}}"#).unwrap();
        let shadowed_toml = root.join("fallow.toml");
        let shadowed_dot_toml = root.join(".fallow.toml");
        let shadowed_jsonc = root.join(".fallowrc.jsonc");
        std::fs::write(&shadowed_toml, "[rules]\nunused-files = \"warn\"\n").unwrap();
        std::fs::write(&shadowed_dot_toml, "[rules]\nunused-files = \"error\"\n").unwrap();
        std::fs::write(&shadowed_jsonc, r#"{"rules":{"unused-files":"warn"}}"#).unwrap();

        let mut plan = Plan::new(&root);
        let handled = FxHashSet::from_iter([dunce::canonicalize(&primary).unwrap()]);
        add(&mut plan, &handled);

        assert!(plan.changes().is_empty(), "hints must not rewrite files");
        assert!(
            !plan
                .notes
                .iter()
                .any(|note| note.contains(".fallowrc.json ")),
            "primary handled config should not be noted: {:?}",
            plan.notes
        );
        for name in ["fallow.toml", ".fallow.toml", ".fallowrc.jsonc"] {
            assert!(
                plan.notes.iter().any(|note| {
                    note.contains(&format!("Secondary config {name} uses v3 settings."))
                        && note.contains(&format!("fallow migrate v4 --write --config {name}"))
                }),
                "expected note for shadowed config {name}, got: {:?}",
                plan.notes
            );
        }
    }

    #[test]
    fn valid_v4_sibling_config_does_not_trigger_migration_note() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        let primary = root.join(".fallowrc.json");
        std::fs::write(&primary, "{}").unwrap();
        std::fs::write(
            root.join("fallow.toml"),
            "[duplication]\nthreshold = 4\n[duplication.tests]\nignore = true\n",
        )
        .unwrap();

        let mut plan = Plan::new(&root);
        let handled = FxHashSet::from_iter([dunce::canonicalize(&primary).unwrap()]);
        add(&mut plan, &handled);

        assert!(
            !plan
                .notes
                .iter()
                .any(|note| note.contains("fallow.toml") || note.contains("Secondary config")),
            "valid v4 sibling fallow.toml must not trigger a v3 migration note: {:?}",
            plan.notes
        );
    }

    #[test]
    fn a_child_config_that_extends_the_root_uses_the_config_option() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        let v3 = r#""rules":{"unused-files":"error"}"#;
        std::fs::write(root.join(".fallowrc.json"), "{}").unwrap();
        for (package, extends) in [
            ("web", r#""../../.fallowrc.json""#),
            ("chain", r#"["./base.json"]"#),
            ("own", r#""./base.json""#),
        ] {
            let package_dir = root.join("packages").join(package);
            std::fs::create_dir_all(&package_dir).unwrap();
            std::fs::write(
                package_dir.join(".fallowrc.json"),
                format!("{{\"extends\":{extends},{v3}}}"),
            )
            .unwrap();
        }
        let base = |package: &str, text: &str| {
            std::fs::write(root.join("packages").join(package).join("base.json"), text).unwrap();
        };
        base("chain", r#"{"extends":"../../.fallowrc.json"}"#);
        base("own", "{}");

        let mut plan = Plan::new(&root);
        add(&mut plan, &FxHashSet::default());
        let note = plan.notes.last().unwrap();
        for expected in [
            "`fallow migrate v4 --write --config packages/web/.fallowrc.json`",
            "`fallow migrate v4 --write --config packages/chain/.fallowrc.json`",
            "`fallow migrate v4 --write --root packages/own`",
        ] {
            assert!(note.contains(expected), "{note}");
        }
    }
}
