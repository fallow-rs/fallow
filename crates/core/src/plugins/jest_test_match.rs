//! Translate Jest testMatch globs to the entry rules of the package.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::super::{PathRule, config_parser};
use crate::discover::project_read::{is_probed_dir, is_probed_project_file, read_project_file};
use crate::scripts::{
    ScriptCatalog, WorkspacePackages, invoked_command, mentions_directory_change,
    split_shell_operators, split_unquoted_tokens,
};

pub(super) fn effective_roots(
    config: &Path,
    root_dir: &Path,
    root: &Path,
    project_root: &Path,
) -> BTreeSet<PathBuf> {
    let mut roots = BTreeSet::new();
    collect_script_roots(&mut roots, config, root_dir, root, project_root);
    if roots.is_empty() {
        roots.insert(root_dir.to_path_buf());
    }
    roots
}

pub(super) fn rules(
    patterns: &[String],
    config: &Path,
    root_dir: &Path,
    root: &Path,
    project_root: &Path,
) -> Vec<PathRule> {
    let roots = if patterns.iter().any(|pattern| pattern.contains("<rootDir>")) {
        effective_roots(config, root_dir, root, project_root)
    } else {
        BTreeSet::from([root_dir.to_path_buf()])
    };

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
    let catalog = package_catalog(&pkg, root, project_root);
    let ctx = ScriptRootContext {
        config,
        root_dir,
        root,
        project_root,
    };
    for script in scripts.values().filter_map(serde_json::Value::as_str) {
        let tracked = catalog.read_plain_list(script, |located, cmd_catalog| {
            collect_segment_root(roots, located.text, &located.dir, cmd_catalog, &ctx, false);
        });
        if !tracked {
            let keep_default_root = mentions_directory_change(script);
            let script_catalog = catalog.within(script);
            for segment in split_shell_operators(script) {
                collect_segment_root(roots, segment, "", &script_catalog, &ctx, keep_default_root);
            }
        }
    }
}

struct ScriptRootContext<'a> {
    config: &'a Path,
    root_dir: &'a Path,
    root: &'a Path,
    project_root: &'a Path,
}

fn find_jest_config(exec_dir: &Path, project_root: &Path) -> Option<PathBuf> {
    let mut cur = exec_dir;
    loop {
        if !cur.starts_with(project_root) {
            return None;
        }
        if let Some(found) = super::probe_directory_for_jest_config(cur, project_root) {
            return Some(found);
        }
        if is_probed_project_file(project_root, &cur.join("package.json")) || cur == project_root {
            return None;
        }
        cur = cur.parent()?;
    }
}

fn package_catalog(pkg: &serde_json::Value, root: &Path, project_root: &Path) -> ScriptCatalog {
    let mut workspaces = WorkspacePackages::default().with_project_root(project_root);
    let name = pkg
        .get("name")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let package_dir = root
        .strip_prefix(project_root)
        .ok()
        .map(|rel| rel.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();
    if package_dir.is_empty() {
        workspaces.add_root(name, None);
    } else {
        workspaces.add(name, &package_dir, None);
    }
    ScriptCatalog::default().with_workspaces(Arc::new(workspaces), &package_dir)
}

fn collect_segment_root(
    roots: &mut BTreeSet<PathBuf>,
    segment: &str,
    base_dir: &str,
    catalog: &ScriptCatalog,
    ctx: &ScriptRootContext<'_>,
    keep_default_root: bool,
) {
    let words = split_unquoted_tokens(segment);
    let Some(cmd) = invoked_command(&words, 0, catalog) else {
        return;
    };
    let run_dirs = cmd.run_dirs();
    if run_dirs.is_empty() || words[cmd.index].rsplit('/').next() != Some("jest") {
        return;
    }
    if keep_default_root {
        roots.insert(ctx.root_dir.to_path_buf());
    }
    let mut args = words[cmd.index + 1..]
        .iter()
        .map(|s| s.trim_matches(['\'', '"']))
        .take_while(|s| *s != "--");
    let mut config_arg = None;
    let mut dir = None;
    while let Some(arg) = args.next() {
        let (key, value) = arg.split_once('=').map_or((arg, None), |(key, v)| {
            (key, Some(v.trim_matches(['\'', '"'])))
        });
        match key {
            "--config" | "-c" => config_arg = value.or_else(|| args.next()),
            "--rootDir" | "--root-dir" => dir = value.or_else(|| args.next()),
            _ => {}
        }
    }
    let base = if base_dir.is_empty() {
        ctx.root.to_path_buf()
    } else {
        config_parser::lexical_normalize(&ctx.root.join(base_dir))
    };
    for run_dir in run_dirs {
        let exec_dir = if run_dir.is_empty() {
            base.clone()
        } else {
            config_parser::lexical_normalize(&base.join(run_dir))
        };
        let selected = config_arg.map_or_else(
            || find_jest_config(&exec_dir, ctx.project_root),
            |v| {
                let config_path = config_parser::lexical_normalize(&exec_dir.join(v));
                if config_path.starts_with(ctx.project_root) && is_probed_dir(&config_path) {
                    find_jest_config(&config_path, ctx.project_root)
                } else {
                    Some(config_path)
                }
            },
        );
        let normalized_config = config_parser::lexical_normalize(ctx.config);
        if selected.as_deref() == Some(normalized_config.as_path()) {
            roots.insert(dir.map_or_else(
                || ctx.root_dir.to_path_buf(),
                |v| config_parser::lexical_normalize(&exec_dir.join(v)),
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
        std::fs::create_dir_all(root.join("packages/a")).unwrap();
        std::fs::write(root.join("packages/a/package.json"), "{}").unwrap();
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

    #[test]
    fn script_root_dir_with_pnpm_root_flag_overrides_root_config() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(
            root.join("package.json"),
            r#"{"scripts":{"test:root":"pnpm -w exec jest --rootDir=client"}}"#,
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
            patterns.contains(&"client/**/*.test.js"),
            "root-targeted pnpm -w --rootDir must apply to root config, got: {patterns:?}"
        );
        assert!(
            !patterns.contains(&"server/**/*.test.js"),
            "overridden rootDir must not remain active, got: {patterns:?}"
        );
    }

    #[test]
    fn script_root_dir_with_pnpm_filter_dot_overrides_root_config() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(
            root.join("package.json"),
            r#"{"scripts":{"test:root":"pnpm --filter . exec jest --rootDir=client"}}"#,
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
            patterns.contains(&"client/**/*.test.js"),
            "root-targeted pnpm --filter . --rootDir must apply to root config, got: {patterns:?}"
        );
        assert!(
            !patterns.contains(&"server/**/*.test.js"),
            "overridden rootDir must not remain active, got: {patterns:?}"
        );
    }

    #[test]
    fn script_root_dir_with_pnpm_recursive_include_root_overrides_root_config() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(
            root.join("package.json"),
            r#"{"scripts":{"test:root":"pnpm -r --include-workspace-root exec jest --rootDir=client"}}"#,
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
            patterns.contains(&"client/**/*.test.js"),
            "pnpm -r --include-workspace-root --rootDir must apply to root config, got: {patterns:?}"
        );
        assert!(
            !patterns.contains(&"server/**/*.test.js"),
            "overridden rootDir must not remain active, got: {patterns:?}"
        );
    }

    #[test]
    fn script_root_dir_after_cd_to_other_directory_does_not_override_root_config() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("packages/a")).unwrap();
        std::fs::write(root.join("packages/a/package.json"), "{}").unwrap();
        std::fs::write(
            root.join("package.json"),
            r#"{"scripts":{"test:pkg":"cd packages/a && jest --rootDir=client"}}"#,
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
            "cd-targeted script --rootDir must not leak into root config, got: {patterns:?}"
        );
    }

    #[test]
    fn script_root_dir_in_subshell_cd_keeps_configured_root_dir() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("packages/a")).unwrap();
        std::fs::write(
            root.join("package.json"),
            r#"{"scripts":{"test:pkg":"(cd packages/a && jest --rootDir=client)"}}"#,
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
            "untrackable subshell cd must not drop configured rootDir, got: {patterns:?}"
        );
    }

    #[test]
    fn script_after_cd_into_subdir_without_package_json_uses_root_config() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("server")).unwrap();
        std::fs::write(
            root.join("package.json"),
            r#"{"scripts":{"test:client":"jest --rootDir=client","test:server":"cd server && jest"}}"#,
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
            patterns.contains(&"client/**/*.test.js"),
            "client --rootDir override must be active, got: {patterns:?}"
        );
        assert!(
            patterns.contains(&"server/**/*.test.js"),
            "cd server && jest must resolve upward to root jest.config.js, got: {patterns:?}"
        );
    }

    #[test]
    fn script_after_cd_with_relative_config_flag_uses_root_config() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("tools")).unwrap();
        std::fs::write(
            root.join("package.json"),
            r#"{"scripts":{"test:client":"jest --rootDir=client","test:tools":"cd tools && jest --config ../jest.config.js"}}"#,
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
            patterns.contains(&"client/**/*.test.js"),
            "client --rootDir override must be active, got: {patterns:?}"
        );
        assert!(
            patterns.contains(&"server/**/*.test.js"),
            "cd tools && jest --config ../jest.config.js must select root config, got: {patterns:?}"
        );
    }

    #[test]
    fn script_pnpm_dir_into_subdir_without_package_json_uses_root_config() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("server")).unwrap();
        std::fs::write(
            root.join("package.json"),
            r#"{"scripts":{"test:client":"jest --rootDir=client","test:server":"pnpm --dir server exec jest"}}"#,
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
            patterns.contains(&"client/**/*.test.js"),
            "client --rootDir override must be active, got: {patterns:?}"
        );
        assert!(
            patterns.contains(&"server/**/*.test.js"),
            "pnpm --dir server exec jest must resolve upward to root config, got: {patterns:?}"
        );
    }

    #[test]
    fn script_untracked_cd_with_relative_config_keeps_configured_root_dir() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("tools")).unwrap();
        std::fs::write(
            root.join("package.json"),
            r#"{"scripts":{"test:client":"jest --rootDir=client","test:tools":"(cd tools && jest --config ../jest.config.js)"}}"#,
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
            patterns.contains(&"client/**/*.test.js"),
            "client --rootDir override must be active, got: {patterns:?}"
        );
        assert!(
            patterns.contains(&"server/**/*.test.js"),
            "untracked cd with relative --config must keep configured rootDir, got: {patterns:?}"
        );
    }

    #[test]
    fn script_after_cd_with_directory_config_flag_uses_root_config() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("tools")).unwrap();
        std::fs::write(
            root.join("package.json"),
            r#"{"scripts":{"test:client":"jest --rootDir=client","test:tools":"cd tools && jest --config .."}}"#,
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
            patterns.contains(&"client/**/*.test.js"),
            "client --rootDir override must be active, got: {patterns:?}"
        );
        assert!(
            patterns.contains(&"server/**/*.test.js"),
            "cd tools && jest --config .. must resolve directory config to root config, got: {patterns:?}"
        );
    }
}
