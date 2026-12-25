//! Commands that Nx targets run outside the package script layer.
//!
//! `scripts::config_task_scripts` reads the `project.json` of the root and of
//! each workspace package, for commands that run from the package directory.
//! This module reads the other commands of an Nx workspace: a command that runs
//! from another directory (the workspace root when `cwd` is not set), a project
//! without a `package.json`, and the `nx.targets` of a `package.json`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use fallow_config::{PackageJson, ResolvedConfig};
use rustc_hash::FxHashMap;

use crate::discover::project_read::{is_project_file, read_project_file};
use crate::plugins::AggregatedPluginResult;
use crate::plugins::nx_target_options;
use crate::scripts::is_production_script;
use crate::scripts::nx_targets::{Commands, defined_targets, target_commands};
use crate::{
    LoadedWorkspacePackage, ScriptDependencyContext,
    script_sets::{analyze_script_set, merge_script_output},
    workspace_prefix,
};

/// Analyze the Nx target commands that the package script layer does not read.
pub fn analyze_nx_target_scripts(
    config: &ResolvedConfig,
    root_pkg: Option<&PackageJson>,
    workspace_pkgs: &[LoadedWorkspacePackage],
    config_candidates: &[PathBuf],
    deps: &ScriptDependencyContext<'_>,
    plugin_result: &mut AggregatedPluginResult,
) {
    if !is_project_file(&config.root, &config.root.join("nx.json")) {
        return;
    }
    let mut packages: FxHashMap<String, Option<&PackageJson>> = workspace_pkgs
        .iter()
        .map(|(ws, pkg)| (workspace_prefix(&config.root, &ws.root), Some(pkg)))
        .collect();
    packages.insert(String::new(), root_pkg);
    let mut reader = TargetReader {
        config,
        packages: &packages,
        groups: BTreeMap::new(),
        plugin_result,
    };

    let mut project_dirs: BTreeSet<String> = packages.keys().cloned().collect();
    let project_files = config_candidates
        .iter()
        .filter(|path| path.file_name().is_some_and(|name| name == "project.json"));
    for path in project_files {
        let Some(project_dir) = path.parent().map(|dir| workspace_prefix(&config.root, dir)) else {
            continue;
        };
        if let Some(source) = read_project_file(&config.root, path) {
            reader.read_project_json(&source, &project_dir);
        }
        // Nx also reads the `package.json` next to a `project.json`.
        project_dirs.insert(project_dir);
    }
    for project_dir in &project_dirs {
        reader.read_package_json(project_dir);
    }
    reader.analyze(deps);
}

struct TargetReader<'a> {
    config: &'a ResolvedConfig,
    /// The root package and each workspace package, by directory.
    packages: &'a FxHashMap<String, Option<&'a PackageJson>>,
    /// The commands of all projects, by the directory that they run from. Many
    /// projects run commands from the workspace root, so one analysis for each
    /// directory reads a shared config file once.
    groups: BTreeMap<String, Commands>,
    plugin_result: &'a mut AggregatedPluginResult,
}

impl TargetReader<'_> {
    /// The package script layer already reads the commands that run from the
    /// directory of a package.
    fn read_project_json(&mut self, source: &str, project_dir: &str) {
        let mut groups = target_commands(source, &["targets"], project_dir, |_| true);
        if self.packages.contains_key(project_dir) {
            groups.remove(project_dir);
        }
        self.add_commands(project_dir, groups);
        self.credit_options(source, &["targets"], project_dir, |_| true);
    }

    /// Read `nx.targets`. A target that `project.json` defines too has no
    /// effect here.
    fn read_package_json(&mut self, project_dir: &str) {
        let root = &self.config.root;
        let dir = root.join(project_dir);
        let Some(source) = read_project_file(root, &dir.join("package.json"))
            .filter(|source| source.contains("\"targets\""))
        else {
            return;
        };
        let replaced = read_project_file(root, &dir.join("project.json"))
            .map(|source| defined_targets(&source))
            .unwrap_or_default();
        let keep = |name: &str| !replaced.contains(name);
        let targets = &["nx", "targets"];
        self.add_commands(
            project_dir,
            target_commands(&source, targets, project_dir, keep),
        );
        self.credit_options(&source, targets, project_dir, keep);
    }

    fn add_commands(&mut self, project_dir: &str, groups: BTreeMap<String, Commands>) {
        for (cwd, commands) in groups {
            let group = self.groups.entry(cwd).or_default();
            for (name, command) in commands {
                if !self.config.production() || is_production_script(&name) {
                    // A script name holds no NUL, so the name is not a script.
                    group.insert(format!("nx\0{project_dir}\0{name}"), command);
                }
            }
        }
    }

    fn credit_options(
        &mut self,
        source: &str,
        targets_path: &[&str],
        project_dir: &str,
        keep: impl Fn(&str) -> bool,
    ) {
        let (entries, packages) = nx_target_options::option_credits(
            source,
            targets_path,
            project_dir,
            &self.config.root,
            self.config.production(),
            keep,
        );
        self.plugin_result.script_used_packages.extend(packages);
        self.plugin_result.entry_patterns.extend(
            entries
                .into_iter()
                .map(|rule| (rule, "scripts".to_string())),
        );
    }

    fn analyze(self, deps: &ScriptDependencyContext<'_>) {
        for (cwd, commands) in self.groups {
            // A command can call a script of the package that it runs in.
            let callable = self
                .packages
                .get(&cwd)
                .and_then(|package| package.as_ref())
                .and_then(|package| package.scripts.clone())
                .unwrap_or_default();
            let output = analyze_script_set(
                self.config,
                &self.config.root.join(&cwd),
                &cwd,
                &callable,
                &commands.into_iter().collect(),
                deps,
            );
            merge_script_output(self.plugin_result, output);
        }
    }
}
