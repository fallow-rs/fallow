//! The test files that a test runner runs without file arguments.

use std::path::Path;

use fallow_config::{MutationRunner, ResolvedConfig};

use super::config_files::{ConfigMode, resolve_files};
use super::{PathRule, project_read};
use crate::plugins::{bun, vitest};
use crate::scripts::node_test;

/// The test files that `mutation.runner` runs at the project root without
/// file arguments. `auto` names no runner and gives none.
pub fn of(config: &ResolvedConfig) -> Vec<PathRule> {
    let root = &config.root;
    let globs = match config.mutation.runner {
        MutationRunner::Auto => Vec::new(),
        MutationRunner::NodeTest => node_test::node_default_test_patterns(),
        MutationRunner::BunTest => bun::default_test_patterns(root),
        MutationRunner::Vitest => {
            return vitest_files(root, config.mutation.runner_config.as_deref());
        }
    };
    globs.into_iter().map(PathRule::new).collect()
}

/// The test files of a `vitest run` at `root`: the includes of `config`, else
/// of the config that Vitest finds at `root`. The default include applies
/// unless the config replaces it. A config that cannot be read gives none.
fn vitest_files(root: &Path, config: Option<&str>) -> Vec<PathRule> {
    let path = match config {
        Some(config) => Some(root.join(config)),
        None => vitest::VITEST_CONFIG_FILES
            .iter()
            .map(|file| root.join(file))
            .find(|path| project_read::probed_exists(path)),
    };
    let default_include = || PathRule::new(vitest::VITEST_DEFAULT_INCLUDE);
    let Some(path) = path else {
        return vec![default_include()];
    };
    let mode = ConfigMode::Script {
        production_mode: false,
        emit_overrides: &[],
    };
    let files = [(path.as_path(), &vitest::VitestPlugin as &dyn super::Plugin)];
    let Some(mut result) = resolve_files(&files, root, root, mode).pop().flatten() else {
        return Vec::new();
    };
    if !result.replace_entry_patterns {
        result.entry_patterns.push(default_include());
    }
    result.entry_patterns
}
