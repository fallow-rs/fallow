//! The files and directories that config resolution reads, other than the
//! config file and its `extends` targets.
//!
//! A long-lived process, such as the language server, keeps a resolved config
//! between runs. A snapshot of these inputs tells it when that config is out
//! of date.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::{
    FallowConfig, config_file_name, external_plugin_source_files, is_default_external_plugin_file,
};

/// Fixed file names, other than the fallow config names of
/// [`crate::config_file_name`], that can change discovery, module resolution,
/// or the workspace set of a long-lived session.
///
/// Both `fallow watch` and `fallow-lsp` consume this list so watched inputs
/// stay aligned across CLI and editor sessions.
pub const SESSION_INPUT_FILE_NAMES: &[&str] = &[
    "package.json",
    "package-lock.json",
    "npm-shrinkwrap.json",
    "pnpm-lock.yaml",
    "pnpm-workspace.yaml",
    "yarn.lock",
    "bun.lock",
    "bun.lockb",
    "deno.json",
    "deno.jsonc",
    "deno.lock",
    "nx.json",
    "project.json",
    ".gitignore",
];

/// Whether a change to `path` can change discovery, resolved config, module
/// resolution, or the workspace set of a session.
///
/// Source files return `false` because incremental runs re-parse changed
/// source files without reloading session configuration.
#[must_use]
pub fn is_session_input_file(path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    if name.ends_with(".d.ts") {
        return false;
    }
    is_tsconfig_or_jsconfig_name(name)
        || SESSION_INPUT_FILE_NAMES.contains(&name)
        || config_file_name(name)
        || is_default_external_plugin_file(path)
}

fn is_tsconfig_or_jsconfig_name(name: &str) -> bool {
    (name.starts_with("tsconfig") || name.starts_with("jsconfig"))
        && Path::new(name).extension().is_some_and(|ext| {
            ext.eq_ignore_ascii_case("json") || ext.eq_ignore_ascii_case("jsonc")
        })
}

/// The inputs that [`FallowConfig::resolve`] reads for one project root:
/// the external plugin files, the rule pack files, and the directories that
/// `autoDiscover` lists.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConfigInputs {
    root: PathBuf,
    rule_pack_root: PathBuf,
    plugin_paths: Vec<String>,
    rule_pack_paths: Vec<String>,
    auto_discover_dirs: Vec<PathBuf>,
}

/// The content of [`ConfigInputs`] at one moment. Two snapshots that differ
/// tell that a resolved config can be out of date.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConfigInputsSnapshot {
    /// Each file with its content, or `None` when the file did not read. The
    /// read is the bounded read of a regular file inside the root.
    files: Vec<(PathBuf, Option<Vec<u8>>)>,
    /// Each directory with the sorted names of its child directories, or
    /// `None` when the directory did not read.
    dirs: Vec<(PathBuf, Option<Vec<OsString>>)>,
}

impl ConfigInputs {
    /// The inputs of `config` for `root`. Take a [`Self::snapshot`] before
    /// [`FallowConfig::resolve`] and one after it: when the two differ, an
    /// input changed while resolution read it.
    #[must_use]
    pub fn new(root: &Path, config: &FallowConfig) -> Self {
        Self::with_rule_pack_root(root, root, config)
    }

    /// The inputs of `config` for `root`, reading `rulePacks` from
    /// `rule_pack_root`.
    #[must_use]
    pub fn with_rule_pack_root(root: &Path, rule_pack_root: &Path, config: &FallowConfig) -> Self {
        Self {
            root: config.config_base(root).to_path_buf(),
            rule_pack_root: config.rule_pack_base(root, rule_pack_root).to_path_buf(),
            plugin_paths: config.plugins.clone(),
            rule_pack_paths: config
                .rule_packs
                .iter()
                .filter_map(crate::rule_pack::RulePackRef::as_path)
                .map(str::to_owned)
                .collect(),
            auto_discover_dirs: config.boundaries.auto_discover_dirs(root),
        }
    }

    /// Read the current content of the inputs.
    #[must_use]
    pub fn snapshot(&self) -> ConfigInputsSnapshot {
        let plugin_files = external_plugin_source_files(&self.root, &self.plugin_paths)
            .into_iter()
            .map(|path| (&self.root, path));
        let pack_files = self
            .rule_pack_paths
            .iter()
            .map(|path| (&self.rule_pack_root, self.rule_pack_root.join(path)));
        let pnpm_workspace_path = self.root.join("pnpm-workspace.yaml");
        let pnpm_workspace_bytes = fallow_io::read_guard::read_bytes_inside(
            &self.root,
            &pnpm_workspace_path,
            fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
        )
        .ok();
        let pnpm_include_paths = pnpm_workspace_bytes
            .as_deref()
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
            .map(crate::pnpm_workspace_include_paths_from_source)
            .unwrap_or_default();
        let pnpm_include_files = pnpm_include_paths
            .into_iter()
            .map(|relative| (&self.root, self.root.join(relative)));
        let mut files: Vec<(PathBuf, Option<Vec<u8>>)> = plugin_files
            .chain(pack_files)
            .chain(pnpm_include_files)
            .map(|(guard_root, path)| {
                let content = fallow_io::read_guard::read_bytes_inside(
                    guard_root,
                    &path,
                    fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
                )
                .ok();
                (path, content)
            })
            .collect();
        if pnpm_workspace_bytes.is_some() {
            files.push((pnpm_workspace_path, pnpm_workspace_bytes));
        }
        let dirs = self
            .auto_discover_dirs
            .iter()
            .map(|dir| (dir.clone(), child_dir_names(dir)))
            .collect();
        ConfigInputsSnapshot { files, dirs }
    }
}

fn child_dir_names(dir: &Path) -> Option<Vec<OsString>> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut names: Vec<OsString> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|file_type| file_type.is_dir()))
        .map(|entry| entry.file_name())
        .collect();
    names.sort();
    Some(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs(root: &Path, config: &str) -> ConfigInputs {
        ConfigInputs::new(root, &serde_json::from_str(config).unwrap())
    }

    #[test]
    fn a_plugin_edit_or_a_new_plugin_file_changes_the_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join(".fallow/plugins")).unwrap();
        std::fs::write(root.join(".fallow/plugins/a.json"), r#"{"name":"a"}"#).unwrap();
        let inputs = inputs(root, "{}");
        let before = inputs.snapshot();
        assert_eq!(before, inputs.snapshot());

        std::fs::write(root.join(".fallow/plugins/a.json"), r#"{"name":"b"}"#).unwrap();
        let edited = inputs.snapshot();
        assert_ne!(before, edited, "an edit to a plugin file");

        std::fs::write(root.join("fallow-plugin-c.toml"), "name = \"c\"").unwrap();
        assert_ne!(edited, inputs.snapshot(), "a new root plugin file");
    }

    #[test]
    fn configured_plugins_and_rule_packs_are_inputs_also_before_they_exist() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let inputs = inputs(
            root,
            r#"{"plugins":["tools/plugin.json"],"rulePacks":["policy.json"]}"#,
        );
        let before = inputs.snapshot();

        std::fs::create_dir_all(root.join("tools")).unwrap();
        std::fs::write(root.join("tools/plugin.json"), r#"{"name":"a"}"#).unwrap();
        let with_plugin = inputs.snapshot();
        assert_ne!(before, with_plugin, "a configured plugin file appeared");

        std::fs::write(root.join("policy.json"), "{}").unwrap();
        assert_ne!(with_plugin, inputs.snapshot(), "a rule pack appeared");
    }

    #[test]
    fn a_new_child_of_an_auto_discover_dir_changes_the_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("src/features/auth")).unwrap();
        let inputs = inputs(
            root,
            r#"{"boundaries":{"zones":[{"name":"features","patterns":[],"autoDiscover":["./src/features/"]}],"rules":[]}}"#,
        );
        let before = inputs.snapshot();

        std::fs::write(root.join("src/features/index.ts"), "").unwrap();
        assert_eq!(before, inputs.snapshot(), "a file is not a zone");
        std::fs::create_dir_all(root.join("src/features/billing")).unwrap();
        assert_ne!(before, inputs.snapshot(), "a new zone directory");
    }

    #[test]
    fn a_preset_auto_discover_dir_is_an_input() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("src/features/auth")).unwrap();
        let inputs = inputs(root, r#"{"boundaries":{"preset":"bulletproof"}}"#);
        let before = inputs.snapshot();

        std::fs::create_dir_all(root.join("src/features/billing")).unwrap();
        assert_ne!(before, inputs.snapshot(), "a new zone directory");
    }

    #[cfg(unix)]
    fn make_fifo(path: &Path) {
        let status = std::process::Command::new("mkfifo")
            .arg(path)
            .status()
            .expect("run mkfifo");
        assert!(status.success(), "mkfifo must create the test pipe");
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_pipe_among_the_inputs_does_not_block_the_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        std::fs::create_dir_all(root.join(".fallow/plugins")).unwrap();
        make_fifo(&root.join("pipe"));
        std::os::unix::fs::symlink(root.join("pipe"), root.join(".fallow/plugins/a.json")).unwrap();
        std::os::unix::fs::symlink(root.join("pipe"), root.join("fallow-plugin-b.json")).unwrap();
        let listed = external_plugin_source_files(&root, &[]);
        assert!(listed.is_empty(), "{listed:?}");

        let inputs = inputs(&root, r#"{"plugins":["pipe"],"rulePacks":["pipe"]}"#);
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = send.send(inputs.snapshot());
        });
        let snapshot = receive
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the snapshot must not wait on a pipe");
        assert!(snapshot.files.iter().all(|(_, content)| content.is_none()));
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn an_edit_to_an_included_pnpm_catalog_file_changes_the_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join(".config/pnpm")).unwrap();
        std::fs::write(
            root.join("pnpm-workspace.yaml"),
            "packages:\n  - 'packages/*'\ninclude:\n  ./.config/pnpm/catalog.yaml: [catalogs]\n",
        )
        .unwrap();
        let inputs = inputs(root, "{}");
        let missing = inputs.snapshot();

        std::fs::write(
            root.join(".config/pnpm/catalog.yaml"),
            "catalogs:\n  ui:\n    react: ^18.0.0\n",
        )
        .unwrap();
        let created = inputs.snapshot();
        assert_ne!(
            missing, created,
            "creating the included catalog file must invalidate"
        );

        std::fs::write(
            root.join(".config/pnpm/catalog.yaml"),
            "catalogs:\n  ui:\n    react: ^19.0.0\n",
        )
        .unwrap();
        let edited = inputs.snapshot();
        assert_ne!(
            created, edited,
            "editing the included catalog file must invalidate"
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn scalar_star_pnpm_include_invalidates_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(
            root.join("pnpm-workspace.yaml"),
            "packages:\n  - 'packages/*'\ninclude:\n  ./deps.yaml: '*'\n",
        )
        .unwrap();
        std::fs::write(root.join("deps.yaml"), "catalog:\n  react: ^18.0.0\n").unwrap();
        let inputs = inputs(root, "{}");
        let before = inputs.snapshot();

        std::fs::write(root.join("deps.yaml"), "catalog:\n  react: ^19.0.0\n").unwrap();
        assert_ne!(
            before,
            inputs.snapshot(),
            "scalar '*' include must be tracked in ConfigInputsSnapshot"
        );
    }

    #[test]
    fn session_input_file_covers_configs_lockfiles_plugins_and_gitignore() {
        for path in [
            "package.json",
            "package-lock.json",
            "npm-shrinkwrap.json",
            "pnpm-lock.yaml",
            "pnpm-workspace.yaml",
            "yarn.lock",
            "bun.lock",
            "bun.lockb",
            "deno.json",
            "deno.jsonc",
            "deno.lock",
            "nx.json",
            "packages/app/project.json",
            ".gitignore",
            "packages/app/.gitignore",
            "tsconfig.json",
            "tsconfig.base.json",
            "tsconfig.app.jsonc",
            "jsconfig.json",
            ".fallowrc.json",
            "fallow.toml",
            "fallow-plugin-custom.toml",
            ".fallow/plugins/custom.jsonc",
        ] {
            assert!(
                is_session_input_file(Path::new(path)),
                "{path} must be a session input"
            );
        }
        for path in [
            "src/index.ts",
            "types.d.ts",
            "tsconfig.ts",
            "jsconfig.md",
            ".fallow/cache.bin",
            "README.md",
        ] {
            assert!(
                !is_session_input_file(Path::new(path)),
                "{path} must not be a session input"
            );
        }
    }
}
