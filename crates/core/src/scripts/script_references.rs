//! The package.json scripts that the commands of a script call.

use rustc_hash::FxHashSet;

use super::{
    RunLocation, SCRIPT_MULTIPLEXERS, ScriptCatalog, declared_script_invocation, inline_commands,
    shell, skip_command_wrappers,
};

/// Return declared package scripts invoked by `command` through npm, pnpm,
/// yarn, or bun. Used by entry-point discovery to propagate lifecycle roles
/// through script indirection without expanding or executing script bodies.
pub fn referenced_package_scripts(command: &str, catalog: &ScriptCatalog) -> FxHashSet<String> {
    let mut names = FxHashSet::default();
    let is_plain_list = catalog.read_plain_list(command, |located, in_dir| {
        if in_dir.package_of_scripts() == catalog.package_of_scripts() {
            add_called_scripts(located.text, in_dir, &mut names);
        } else if !in_dir.is_in_workspace() {
            // The scripts of another package have a scope of their own. No
            // walk reads the ones of a package outside the workspace, and
            // they can call back into this package. So a script with the same
            // name counts as called.
            add_called_scripts(located.text, catalog, &mut names);
        }
    });
    if !is_plain_list {
        let catalog = catalog.within(command);
        for segment in shell::split_shell_operators(command) {
            add_called_scripts(segment, &catalog, &mut names);
        }
    }
    names
}

/// Add the declared scripts of the package of `catalog` that `segment` calls.
fn add_called_scripts(segment: &str, catalog: &ScriptCatalog, names: &mut FxHashSet<String>) {
    let words = shell::split_words(segment);
    let tokens: Vec<&str> = words.iter().map(|word| word.value.as_ref()).collect();
    let Some(idx) = skip_command_wrappers(&tokens) else {
        return;
    };
    if let Some(binary) = tokens.get(idx).copied()
        && SCRIPT_MULTIPLEXERS.contains(&binary)
    {
        add_multiplexer_scripts(&tokens[idx + 1..], catalog, names);
    }
    if let Some(inline) = inline_commands(tokens[idx], &tokens[idx + 1..], catalog) {
        names.extend(inline.script_names.iter().map(ToString::to_string));
        for command in inline.commands {
            names.extend(referenced_package_scripts(command, catalog));
        }
        return;
    }
    if let Some(invocation) = declared_script_invocation(&tokens, idx, catalog)
        && invocation.location == RunLocation::Here
    {
        names.insert(invocation.name.to_string());
    }
}

/// Add the declared scripts that the arguments of a multiplexer name, as in
/// `run-p build:*` or `concurrently npm:lint`.
fn add_multiplexer_scripts(
    arguments: &[&str],
    catalog: &ScriptCatalog,
    names: &mut FxHashSet<String>,
) {
    let mut skip_next = false;
    for token in arguments {
        if skip_next {
            skip_next = false;
            continue;
        }
        if matches!(*token, "--names" | "--prefix" | "--max-parallel") {
            skip_next = true;
            continue;
        }
        let name = token.strip_prefix("npm:").unwrap_or(token);
        if !name.starts_with('-') && catalog.contains(name) {
            names.insert(name.to_string());
        }
    }
}

/// Return the scripts of workspace packages that `command` calls, as
/// `(package directory, script name)` pairs. The directory is relative to the
/// project root, and empty for the root package. `catalog` is the catalog of
/// the calling package, with the workspace packages attached. Every form that
/// selects packages counts: `pnpm --filter web run serve`,
/// `pnpm -r run serve`, `pnpm -C packages/web run serve`,
/// `npm --prefix packages/web run serve`, `yarn --cwd packages/web serve`,
/// `cd packages/web && npm run serve`, and
/// `yarn workspaces foreach -A run serve`. A selected package that does
/// not declare the script adds nothing.
pub fn referenced_workspace_scripts(
    command: &str,
    catalog: &ScriptCatalog,
) -> Vec<(String, String)> {
    let mut references = Vec::new();
    let is_plain_list = catalog.read_plain_list(command, |located, in_dir| {
        let package = in_dir.package_of_scripts();
        if package != catalog.package_of_scripts()
            && let Some(package) = package
        {
            references.extend(
                referenced_package_scripts(located.text, in_dir)
                    .into_iter()
                    .map(|name| (package.clone(), name)),
            );
        }
        add_workspace_scripts(located.text, in_dir, &mut references);
    });
    if !is_plain_list {
        let catalog = catalog.within(command);
        for segment in shell::split_shell_operators(command) {
            add_workspace_scripts(segment, &catalog, &mut references);
        }
    }
    references.sort_unstable();
    references.dedup();
    references
}

/// Add the scripts of the packages that `segment` selects.
fn add_workspace_scripts(
    segment: &str,
    catalog: &ScriptCatalog,
    references: &mut Vec<(String, String)>,
) {
    let words = shell::split_words(segment);
    let tokens: Vec<&str> = words.iter().map(|word| word.value.as_ref()).collect();
    let Some(idx) = skip_command_wrappers(&tokens) else {
        return;
    };
    if let Some(inline) = inline_commands(tokens[idx], &tokens[idx + 1..], catalog) {
        for command in inline.commands {
            references.extend(referenced_workspace_scripts(command, catalog));
        }
        return;
    }
    let Some(invocation) = declared_script_invocation(&tokens, idx, catalog) else {
        return;
    };
    let RunLocation::Packages(selectors) = &invocation.location else {
        return;
    };
    references.extend(
        catalog
            .selected_packages(selectors)
            .into_iter()
            .filter(|package| package.scripts().contains_key(invocation.name))
            .map(|package| (package.dir().to_string(), invocation.name.to_string())),
    );
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::super::WorkspacePackages;
    use super::*;

    /// The script of a package outside the workspace can call back into the
    /// calling package, and no walk reads it (issue #7435).
    #[test]
    #[expect(
        clippy::disallowed_types,
        reason = "the scripts of a package are a std HashMap"
    )]
    fn a_cd_hides_a_same_named_script_only_for_a_workspace_package() {
        use std::collections::HashMap;

        let project = tempfile::tempdir().expect("temp dir");
        for dir in ["web", "outside"] {
            let dir = project.path().join(dir);
            std::fs::create_dir_all(&dir).expect("directory");
            std::fs::write(
                dir.join("package.json"),
                r#"{"scripts":{"task":"cd .. && npm run task"}}"#,
            )
            .expect("manifest");
        }
        let scripts = HashMap::from([("task".to_string(), "node root.js".to_string())]);
        let mut packages = WorkspacePackages::default();
        packages.add_root("root", Some(&scripts));
        packages.add("web", "web", Some(&scripts));
        let packages = packages.with_project_root(project.path());
        let catalog = ScriptCatalog::from_scripts(&scripts).with_workspaces(Arc::new(packages), "");

        let called = |script| referenced_package_scripts(script, &catalog);
        assert!(called("cd web && npm run task").is_empty());
        assert!(called("cd outside && npm run task").contains("task"));
    }
}
