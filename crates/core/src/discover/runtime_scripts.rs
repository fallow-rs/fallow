//! The package scripts that run in production.

use rustc_hash::{FxHashMap, FxHashSet};

use crate::scripts::{ScriptCatalog, WorkspacePackages};

/// The scripts of each package, by package directory relative to the
/// project root (empty for the root package), that a runtime script of
/// another package calls.
pub type RuntimeScriptSeeds = FxHashMap<String, FxHashSet<String>>;

/// npm's start lifecycle is a production execution surface. Other package
/// scripts are conservatively treated as tooling: their files stay reachable,
/// but do not prove that a devDependency ships with the application.
#[expect(
    clippy::disallowed_types,
    reason = "API matches serde-deserialized package.json scripts map"
)]
pub(super) fn runtime_package_script_names(
    scripts: &std::collections::HashMap<String, String>,
    catalog: &ScriptCatalog,
) -> FxHashSet<String> {
    runtime_package_script_names_with_seeds(scripts, catalog, &FxHashSet::default())
}

#[expect(
    clippy::disallowed_types,
    reason = "API matches serde-deserialized package.json scripts map"
)]
pub(super) fn runtime_package_script_names_with_seeds(
    scripts: &std::collections::HashMap<String, String>,
    catalog: &ScriptCatalog,
    seeds: &FxHashSet<String>,
) -> FxHashSet<String> {
    let mut runtime = FxHashSet::default();
    let mut pending = Vec::new();

    enqueue_runtime_script("start", scripts, &mut runtime, &mut pending);
    for seed in seeds {
        enqueue_runtime_script(seed, scripts, &mut runtime, &mut pending);
    }

    while let Some(name) = pending.pop() {
        let Some(body) = scripts.get(&name) else {
            continue;
        };
        for referenced in crate::scripts::referenced_package_scripts(body, catalog) {
            enqueue_runtime_script(&referenced, scripts, &mut runtime, &mut pending);
        }
    }

    runtime
}

/// The scripts of each package that a runtime script of another package
/// calls, such as `serve` for a root `start` script
/// `pnpm --filter api run serve`, `pnpm -r run serve`, or
/// `pnpm -C packages/api run serve`. The calls are followed transitively.
pub fn workspace_runtime_script_seeds(
    packages: &std::sync::Arc<WorkspacePackages>,
) -> RuntimeScriptSeeds {
    let catalog_of = |scripts, dir: &str| {
        ScriptCatalog::from_scripts(scripts).with_workspaces(std::sync::Arc::clone(packages), dir)
    };
    let mut seeds = RuntimeScriptSeeds::default();
    let mut pending: Vec<(String, String)> = packages
        .iter()
        .flat_map(|package| {
            runtime_package_script_names(
                package.scripts(),
                &catalog_of(package.scripts(), package.dir()),
            )
            .into_iter()
            .map(|name| (package.dir().to_string(), name))
        })
        .collect();

    let mut visited = FxHashSet::default();
    while let Some((dir, name)) = pending.pop() {
        if !visited.insert((dir.clone(), name.clone())) {
            continue;
        }
        let Some(package) = packages.find_dir(&dir) else {
            continue;
        };
        let Some(body) = package.scripts().get(&name) else {
            continue;
        };
        let catalog = catalog_of(package.scripts(), &dir);
        for (target_dir, script) in crate::scripts::referenced_workspace_scripts(body, &catalog) {
            let Some(target) = packages.find_dir(&target_dir) else {
                continue;
            };
            let target_catalog = catalog_of(target.scripts(), &target_dir);
            let target_seeds = FxHashSet::from_iter([script]);
            for runtime_name in runtime_package_script_names_with_seeds(
                target.scripts(),
                &target_catalog,
                &target_seeds,
            ) {
                if seeds
                    .entry(target_dir.clone())
                    .or_default()
                    .insert(runtime_name.clone())
                {
                    pending.push((target_dir.clone(), runtime_name));
                }
            }
        }
    }
    seeds
}

#[expect(
    clippy::disallowed_types,
    reason = "API matches serde-deserialized package.json scripts map"
)]
fn enqueue_runtime_script(
    name: &str,
    scripts: &std::collections::HashMap<String, String>,
    runtime: &mut FxHashSet<String>,
    pending: &mut Vec<String>,
) {
    for candidate in [
        format!("pre{name}"),
        name.to_string(),
        format!("post{name}"),
    ] {
        if scripts.contains_key(&candidate) && runtime.insert(candidate.clone()) {
            pending.push(candidate);
        }
    }
}
