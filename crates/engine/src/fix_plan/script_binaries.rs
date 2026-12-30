//! The guard for a dependency that a package script can run by its binary.
//!
//! The analysis credits the packages of the commands that it understands. A
//! wrapper that it does not know can take a command as its arguments, as in
//! `custom-runner acme-build --watch`. The dependency is then reported as
//! unused, and its removal breaks the script.

use std::cell::OnceCell;
use std::path::{Path, PathBuf};

use fallow_config::{PackageJson, PnpmCatalogData};
use fallow_io::read_guard::{DEFAULT_MAX_READ_BYTES, read_to_string_bounded};

/// Characters that end a word of a script: spaces, quotes, shell operators and
/// the `=` of an assignment or a flag value.
const WORD_BREAKS: &[char] = &[
    '\'', '"', '`', ';', '&', '|', '(', ')', '<', '>', '=', '$', '{', '}', ',',
];

/// The byte order mark that some Windows editors put at the start of a file.
const BYTE_ORDER_MARK: char = '\u{feff}';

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
    root: PathBuf,
    package_dir: PathBuf,
    scripts: Vec<Script>,
    /// The catalogs of the project, read for the first `catalog:` specifier.
    catalogs: OnceCell<Option<PnpmCatalogData>>,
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
            root: root.to_path_buf(),
            package_dir: package_dir.to_path_buf(),
            scripts,
            catalogs: OnceCell::new(),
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
        let alias_target = specifier
            .map(|specifier| self.catalog_specifier(package, specifier))
            .and_then(PackageJson::npm_alias_name);
        let binaries = binary_names(&self.package_dir, package, alias_target);
        self.scripts.iter().find_map(|script| {
            let binary = words(&script.command, package)
                .find_map(|word| binaries.iter().find(|binary| binary.as_str() == word))?;
            Some(NamedBinary {
                manifest: script.manifest.clone(),
                script: script.name.clone(),
                binary: binary.clone(),
            })
        })
    }

    /// The specifier that a `catalog:` reference of `package` names. Any other
    /// specifier, and a reference without a catalog entry, stay as they are.
    fn catalog_specifier<'a>(&'a self, package: &str, specifier: &'a str) -> &'a str {
        if !specifier.trim_start().starts_with("catalog:") {
            return specifier;
        }
        self.catalogs
            .get_or_init(|| fallow_config::read_root_catalogs(&self.root))
            .as_ref()
            .and_then(|catalogs| catalogs.resolve_reference(package, specifier))
            .unwrap_or(specifier)
    }
}

/// Add the `scripts` of `manifest` and the commands of its `wireit` entries.
fn push_scripts(scripts: &mut Vec<Script>, path: &Path, manifest: &serde_json::Value) {
    let object = |key: &str| manifest.get(key).and_then(serde_json::Value::as_object);
    let script = |name: &str, command: &str| Script {
        manifest: path.to_path_buf(),
        name: name.to_owned(),
        command: command.to_owned(),
    };
    let package_scripts = object("scripts");
    scripts.extend(
        package_scripts
            .into_iter()
            .flatten()
            .filter_map(|(name, command)| Some(script(name, command.as_str()?))),
    );
    scripts.extend(
        object("wireit")
            .into_iter()
            .flatten()
            .filter_map(|(name, entry)| {
                let own = package_scripts.and_then(|scripts| scripts.get(name)?.as_str());
                Some(script(
                    name,
                    fallow_config::PackageJson::wireit_command(entry, own)?,
                ))
            }),
    );
}

fn words<'a>(command: &'a str, package: &str) -> impl Iterator<Item = &'a str> {
    command
        .split(|c: char| c.is_whitespace() || WORD_BREAKS.contains(&c))
        .map(|word| word.trim_matches('\\'))
        .filter(|word| !word.is_empty())
        .map(move |word| binary_word(word, package))
        .flat_map(|word| std::iter::once(word).chain(windows_binary_stem(word)))
}

/// A script can name a binary in `node_modules/.bin` or the package directory itself.
/// A shell escape can double a Windows separator.
fn binary_word<'a>(word: &'a str, package: &str) -> &'a str {
    let mut parts = word.rsplit(['/', '\\']).filter(|part| !part.is_empty());
    let name = parts.next().unwrap_or(word);
    match parts.next() {
        Some(".bin") if parts.next() == Some("node_modules") => name,
        Some("node_modules") if package == name => name,
        Some(scope)
            if package.split_once('/') == Some((scope, name))
                && parts.next() == Some("node_modules") =>
        {
            name
        }
        _ => word,
    }
}

/// A package can declare the full name or Windows can supply the suffix.
fn windows_binary_stem(word: &str) -> Option<&str> {
    let (stem, extension) = word.rsplit_once('.')?;
    let windows_suffix = ["cmd", "exe", "bat", "ps1", "com"]
        .iter()
        .any(|suffix| extension.eq_ignore_ascii_case(suffix));
    (!stem.is_empty() && windows_suffix).then_some(stem)
}

/// The names of the binaries that `package` can provide.
///
/// The nearest installed manifest declares them. For an alias, a parent
/// directory can hold another package with the name of the alias key, so only
/// a manifest that names `alias_target` ends the search. The result also holds
/// the binaries of each nearer manifest, because the target of `npm:latest` is
/// a tag and not a name. Without a manifest that ends the search, the result
/// adds the unscoped dependency key and the unscoped name of the target. A
/// wrong candidate keeps a dependency, and a missing one breaks a script.
fn binary_names(package_dir: &Path, package: &str, alias_target: Option<&str>) -> Vec<String> {
    let mut names = Vec::new();
    for dir in package_dir.ancestors() {
        let path = dir.join("node_modules").join(package).join("package.json");
        let Some(manifest) = read_manifest(&path) else {
            continue;
        };
        let name = manifest
            .get("name")
            .and_then(serde_json::Value::as_str)
            .filter(|name| !name.is_empty());
        let binaries = declared_binaries(&manifest, name.unwrap_or(package));
        names.extend(binaries);
        if alias_target.is_none_or(|target| name == Some(target)) {
            return names;
        }
    }
    names.push(unscoped(package));
    names.extend(alias_target.map(unscoped));
    names
}

/// The binaries in the `bin` field of the manifest of the package `name`. A
/// string `bin` takes the name of the package.
fn declared_binaries(manifest: &serde_json::Value, name: &str) -> Vec<String> {
    match manifest.get("bin") {
        Some(serde_json::Value::String(_)) => vec![unscoped(name)],
        Some(serde_json::Value::Object(binaries)) => binaries.keys().cloned().collect(),
        _ => Vec::new(),
    }
}

fn unscoped(name: &str) -> String {
    name.rsplit('/').next().unwrap_or(name).to_owned()
}

/// Read a manifest. The directory of an installed package can be a link to a
/// store outside the project.
fn read_manifest(path: &Path) -> Option<serde_json::Value> {
    let content = read_to_string_bounded(path, DEFAULT_MAX_READ_BYTES).ok()?;
    serde_json::from_str(content.trim_start_matches(BYTE_ORDER_MARK)).ok()
}
