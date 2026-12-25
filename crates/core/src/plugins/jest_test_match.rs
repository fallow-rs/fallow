//! Translate Jest testMatch globs to the entry rules of the package.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::super::{PathRule, config_parser};
use crate::discover::project_read::read_project_file;
use crate::scripts::{
    ScriptCatalog, invoked_command, split_shell_operators, split_unquoted_tokens,
};

pub(super) fn rules(
    patterns: &[String],
    config: &Path,
    root_dir: &Path,
    root: &Path,
    project_root: &Path,
) -> Vec<PathRule> {
    let mut roots = BTreeSet::new();
    if patterns.iter().any(|pattern| pattern.contains("<rootDir>")) {
        collect_script_roots(&mut roots, config, root_dir, root, project_root);
    }
    if roots.is_empty() {
        roots.insert(root_dir.to_path_buf());
    }

    let mut rules = Vec::new();
    for dir in roots {
        add_patterns(&mut rules, patterns, &dir, root);
    }
    rules
}

fn add_patterns(rules: &mut Vec<PathRule>, patterns: &[String], dir: &Path, root: &Path) {
    let mut excluded = Vec::new();
    // Later negative globs exclude a match. A later positive glob can
    // select the file again.
    for raw in patterns.iter().rev() {
        let negative = raw.starts_with('!') && !raw.starts_with("!(");
        let raw = if negative { &raw[1..] } else { raw };
        for glob in alternatives(raw)
            .into_iter()
            .filter_map(|pattern| package_glob(pattern, dir, root))
        {
            if negative {
                excluded.push(glob);
            } else {
                rules.push(include_rule(&glob).with_excluded_extglobs(&excluded));
            }
        }
    }
}

fn package_glob(pattern: String, dir: &Path, root: &Path) -> Option<String> {
    let Some(rest) = pattern.strip_prefix("<rootDir>") else {
        return Some(super::super::normalize_entry_pattern(pattern));
    };
    let path = config_parser::lexical_normalize(&dir.join(rest.trim_start_matches(['/', '\\'])));
    let relative = path.strip_prefix(root).ok()?;
    Some(relative.to_string_lossy().replace('\\', "/"))
}

/// The shared matcher approximates `+(spec|test)` with `{spec,test}*`.
/// Require the last repetition too, so `a.testing.js` stays unused.
/// Required globs match the whole path, including any workspace prefix.
fn include_rule(glob: &str) -> PathRule {
    let rule = PathRule::from_extglob(glob);
    if !glob.contains("+(") || glob.contains('\\') {
        return rule;
    }
    let suffix = glob.replace("+(", "*@(");
    let last = fallow_config::extglob::rewrite_include(&suffix);
    rule.with_required_glob(format!("**/{}", last.include))
}

/// Jest accepts bare groups like `(js|ts)` as well as `@(js|ts)`. A pipe
/// outside a group separates whole globs, as in the Vue CLI preset.
fn alternatives(pattern: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut depth = 0usize;
    let mut class = false;
    let mut chars = pattern.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => {
                current.push(ch);
                current.extend(chars.next());
                continue;
            }
            '[' => class = true,
            ']' => class = false,
            '(' if !class => {
                if !current.ends_with(['@', '?', '+', '*', '!']) {
                    current.push('@');
                }
                depth += 1;
            }
            ')' if !class => depth = depth.saturating_sub(1),
            '|' if !class && depth == 0 => {
                parts.push(std::mem::take(&mut current));
                continue;
            }
            _ => {}
        }
        current.push(ch);
    }
    parts.push(current);
    parts
}

/// Each Jest invocation can select a different config and root. A command
/// without a root override still runs the tests under the configured root.
fn collect_script_roots(
    roots: &mut BTreeSet<PathBuf>,
    config: &Path,
    root_dir: &Path,
    root: &Path,
    project_root: &Path,
) {
    let Some(source) = read_project_file(project_root, &root.join("package.json")) else {
        return;
    };
    if !source.contains("--rootDir") && !source.contains("--root-dir") {
        return;
    }
    let Ok(pkg) = serde_json::from_str::<serde_json::Value>(&source) else {
        return;
    };
    let Some(scripts) = pkg.get("scripts").and_then(serde_json::Value::as_object) else {
        return;
    };
    let default = super::probe_directory_for_jest_config(root, project_root);
    for segment in scripts
        .values()
        .filter_map(serde_json::Value::as_str)
        .flat_map(split_shell_operators)
    {
        let words = split_unquoted_tokens(segment);
        let Some(cmd) = invoked_command(&words, 0, &ScriptCatalog::default()) else {
            continue;
        };
        if !cmd.run_dirs().iter().any(String::is_empty) {
            continue;
        }
        if words[cmd.index].rsplit('/').next() != Some("jest") {
            continue;
        }
        let mut args = words[cmd.index + 1..]
            .iter()
            .map(|s| s.trim_matches(['\'', '"']))
            .take_while(|s| *s != "--");
        let mut selected = default.clone();
        let mut dir = None;
        while let Some(arg) = args.next() {
            let (key, value) = arg.split_once('=').map_or((arg, None), |(key, v)| {
                (key, Some(v.trim_matches(['\'', '"'])))
            });
            match key {
                "--config" | "-c" => {
                    selected = value
                        .or_else(|| args.next())
                        .map(|v| config_parser::lexical_normalize(&root.join(v)));
                }
                "--rootDir" | "--root-dir" => dir = value.or_else(|| args.next()),
                _ => {}
            }
        }
        if selected.as_deref() == Some(config) {
            roots.insert(dir.map_or_else(
                || root_dir.to_path_buf(),
                |v| config_parser::lexical_normalize(&root.join(v)),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::Plugin;
    use super::super::JestPlugin;
    use super::package_glob;

    #[test]
    fn script_root_dir_in_other_directory_does_not_override_root_config() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(
            root.join("package.json"),
            r#"{"scripts":{"test:pkg":"pnpm --dir packages/a exec jest --rootDir=client"}}"#,
        )
        .unwrap();
        let config_source =
            r#"module.exports = { rootDir: "server", testMatch: ["<rootDir>/**/*.test.js"] };"#;
        let config_path = root.join("jest.config.js");
        std::fs::write(&config_path, config_source).unwrap();

        let result = JestPlugin.resolve_fixture(&config_path, config_source, root);
        let patterns: Vec<&str> = result
            .entry_patterns
            .iter()
            .map(|rule| rule.pattern.as_str())
            .collect();

        assert!(
            patterns.contains(&"server/**/*.test.js"),
            "root config rootDir must remain active, got: {patterns:?}"
        );
        assert!(
            !patterns.contains(&"client/**/*.test.js"),
            "other-directory script --rootDir must not leak into root config, got: {patterns:?}"
        );
    }

    #[test]
    fn script_root_dir_in_workspace_command_does_not_override_root_config() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(
            root.join("package.json"),
            r#"{"scripts":{"test:ws":"pnpm -r exec jest --rootDir=client"}}"#,
        )
        .unwrap();
        let config_source =
            r#"module.exports = { rootDir: "server", testMatch: ["<rootDir>/**/*.test.js"] };"#;
        let config_path = root.join("jest.config.js");
        std::fs::write(&config_path, config_source).unwrap();

        let result = JestPlugin.resolve_fixture(&config_path, config_source, root);
        let patterns: Vec<&str> = result
            .entry_patterns
            .iter()
            .map(|rule| rule.pattern.as_str())
            .collect();

        assert!(
            patterns.contains(&"server/**/*.test.js"),
            "root config rootDir must remain active, got: {patterns:?}"
        );
        assert!(
            !patterns.contains(&"client/**/*.test.js"),
            "workspace-targeted script --rootDir must not leak into root config, got: {patterns:?}"
        );
    }

    #[test]
    fn package_glob_trims_leading_backslash_after_root_dir() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let glob = package_glob(
            "<rootDir>\\src\\*.test.js".to_string(),
            &root.join("server"),
            root,
        );
        assert_eq!(glob.as_deref(), Some("server/src/*.test.js"));
    }
}
