//! The guard for a dependency that a package script can run by its binary.
//!
//! The analysis credits the packages of the commands that it understands. A
//! wrapper that it does not know can take a command as its arguments, as in
//! `custom-runner acme-build --watch`. The dependency is then reported as
//! unused, and its removal breaks the script.

use std::path::{Path, PathBuf};

use fallow_config::PackageJson;
use fallow_io::read_guard::{DEFAULT_MAX_READ_BYTES, read_to_string_bounded};

/// Characters that end a word of a script: spaces, quotes, shell operators and
/// the `=` of an assignment or a flag value.
const WORD_BREAKS: &[char] = &[
    '\'', '"', '`', ';', '&', '|', '(', ')', '<', '>', '=', '$', '{', '}', ',', '\\',
];

/// The binary directory that a script can name in front of a binary.
const BIN_DIRECTORY: &str = "node_modules/.bin/";

/// A package script and the binary that it names.
pub(super) struct NamedBinary {
    /// The manifest that holds the script.
    pub(super) manifest: PathBuf,
    pub(super) script: String,
    pub(super) binary: String,
}

struct Script {
    manifest: PathBuf,
    name: String,
    command: String,
}

/// The scripts that can run a binary of a dependency of one package.
pub(super) struct PackageScripts {
    package_dir: PathBuf,
    scripts: Vec<Script>,
}

impl PackageScripts {
    /// Read the scripts of the package in `package_dir`, and of the workspace
    /// packages below it. A package manager puts the binaries of each parent
    /// package on the path of a script.
    pub(super) fn read(root: &Path, package_dir: &Path, manifest: &serde_json::Value) -> Self {
        let mut scripts = Vec::new();
        push_scripts(&mut scripts, &package_dir.join("package.json"), manifest);
        for workspace in fallow_config::discover_workspaces(root) {
            if workspace.root != package_dir && workspace.root.starts_with(package_dir) {
                let path = workspace.root.join("package.json");
                if let Some(manifest) = read_manifest(&path) {
                    push_scripts(&mut scripts, &path, &manifest);
                }
            }
        }
        Self {
            package_dir: package_dir.to_path_buf(),
            scripts,
        }
    }

    /// Find the first script that names a binary of `package`. `specifier` is
    /// the version specifier of the dependency.
    pub(super) fn naming_binary_of(
        &self,
        package: &str,
        specifier: Option<&str>,
    ) -> Option<NamedBinary> {
        if self.scripts.is_empty() {
            return None;
        }
        let binaries = binary_names(&self.package_dir, package, specifier);
        self.scripts.iter().find_map(|script| {
            let binary = words(&script.command)
                .find_map(|word| binaries.iter().find(|binary| binary.as_str() == word))?;
            Some(NamedBinary {
                manifest: script.manifest.clone(),
                script: script.name.clone(),
                binary: binary.clone(),
            })
        })
    }
}

fn push_scripts(scripts: &mut Vec<Script>, path: &Path, manifest: &serde_json::Value) {
    let entries = manifest
        .get("scripts")
        .and_then(serde_json::Value::as_object)
        .into_iter()
        .flatten();
    scripts.extend(entries.filter_map(|(name, command)| {
        Some(Script {
            manifest: path.to_path_buf(),
            name: name.clone(),
            command: command.as_str()?.to_owned(),
        })
    }));
}

fn words(command: &str) -> impl Iterator<Item = &str> {
    command
        .split(|c: char| c.is_whitespace() || WORD_BREAKS.contains(&c))
        .filter(|word| !word.is_empty())
        .map(|word| {
            word.rsplit_once(BIN_DIRECTORY)
                .map_or(word, |(_, binary)| binary)
        })
}

/// The binaries that the installed manifest of `package` declares. When the
/// package is not installed, these are the unscoped dependency key and the
/// unscoped package name of an `npm:` specifier.
///
/// A string `bin` takes the name of the installed manifest. That name differs
/// from the dependency key for an alias such as `"runner": "npm:@acme/build@1"`.
fn binary_names(package_dir: &Path, package: &str, specifier: Option<&str>) -> Vec<String> {
    let unscoped = |name: &str| vec![name.rsplit('/').next().unwrap_or(name).to_owned()];
    let Some(manifest) = installed_manifest(package_dir, package) else {
        let mut names = unscoped(package);
        if let Some(target) = specifier.and_then(PackageJson::npm_alias_name) {
            names.extend(unscoped(target));
        }
        return names;
    };
    match manifest.get("bin") {
        Some(serde_json::Value::String(_)) => {
            let name = manifest.get("name").and_then(serde_json::Value::as_str);
            unscoped(name.filter(|name| !name.is_empty()).unwrap_or(package))
        }
        Some(serde_json::Value::Object(binaries)) => binaries.keys().cloned().collect(),
        _ => Vec::new(),
    }
}

/// Read the manifest of `package` from the nearest `node_modules` directory.
/// The directory of a package can be a link to a store outside the project.
fn installed_manifest(package_dir: &Path, package: &str) -> Option<serde_json::Value> {
    package_dir
        .ancestors()
        .find_map(|dir| read_manifest(&dir.join("node_modules").join(package).join("package.json")))
}

fn read_manifest(path: &Path) -> Option<serde_json::Value> {
    let content = read_to_string_bounded(path, DEFAULT_MAX_READ_BYTES).ok()?;
    serde_json::from_str(&content).ok()
}
