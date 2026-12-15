//! Changes that can install other content for an `npm:` extends source.
//!
//! The detector cannot read the config of an `npm:` source at the base, so it
//! checks the files that decide what the package manager installs:
//!
//! - a `package.json` line that names the package, such as a new version
//!   spec, an `overrides` or `resolutions` selector, or a patch entry;
//! - a `package-lock.json` or `npm-shrinkwrap.json` entry of the package with
//!   another version, source or integrity;
//! - a `pnpm-lock.yaml`, `yarn.lock` or `bun.lock` line that names the
//!   package;
//! - any change of a file that can change every install: `bun.lockb`,
//!   `bunfig.toml`, `pnpm-workspace.yaml`, `.npmrc`, a Yarn config file, a
//!   pnpm hook file, a Yarn PnP file, or a file in a `patches` or `.yarn`
//!   directory.
//!
//! A file that the detector cannot read counts as a change. A package that a
//! link installs from the repository, such as a workspace package, changes
//! with each changed file in its folder.

use std::path::{Path, PathBuf};

use serde_json::Value;

/// How a changed file can change the installed content of a package.
enum InstallFile {
    /// A `package.json` or a lockfile other than the npm one: a line with
    /// the package name. A selector such as `react>@acme/config` names the
    /// package without quotes around it.
    Lines,
    /// An npm lockfile: the entry of the package.
    NpmLock,
    /// A file that can change every install.
    Global,
}

fn install_file(path: &Path) -> Option<InstallFile> {
    let name = path.file_name()?.to_str()?;
    let in_dir = |dir: &str| {
        path.components()
            .any(|component| component.as_os_str() == dir)
    };
    match name {
        "package.json" | "pnpm-lock.yaml" | "yarn.lock" | "bun.lock" => Some(InstallFile::Lines),
        "package-lock.json" | "npm-shrinkwrap.json" => Some(InstallFile::NpmLock),
        "bun.lockb"
        | "bunfig.toml"
        | "pnpm-workspace.yaml"
        | ".npmrc"
        | ".yarnrc"
        | ".yarnrc.yml"
        | ".yarnrc.yaml"
        | ".pnpmfile.cjs"
        | ".pnpmfile.mjs"
        | ".pnp.cjs"
        | ".pnp.loader.mjs"
        | ".pnp.data.json" => Some(InstallFile::Global),
        _ if in_dir("patches") || in_dir(".yarn") => Some(InstallFile::Global),
        _ => None,
    }
}

/// Whether a changed file lies in the repository folder of one of
/// `packages`. The loader finds an `npm:` source in a `node_modules` folder
/// of `root` or of a parent up to `stop`. A link there to a folder of the
/// repository installs the current files of that folder, so a change of such
/// a file changes the package without a manifest change.
pub fn linked_package_changed(
    root: &Path,
    stop: &Path,
    packages: &[&str],
    changed: &rustc_hash::FxHashSet<PathBuf>,
) -> bool {
    packages.iter().any(|package| {
        root.ancestors()
            .take_while(|dir| dir.starts_with(stop))
            .filter_map(|dir| dunce::canonicalize(dir.join("node_modules").join(package)).ok())
            .filter(|target| {
                target.starts_with(stop)
                    && !target
                        .components()
                        .any(|component| component.as_os_str() == "node_modules")
            })
            .any(|target| changed.iter().any(|file| file.starts_with(&target)))
    })
}

/// Whether one of `changed` can install other content for one of
/// `packages`. `read` gives the base and the head text of a file, `None` for
/// a file that the side cannot read.
pub fn packages_changed<'a>(
    changed: impl IntoIterator<Item = &'a Path>,
    packages: &[&str],
    read: &mut dyn FnMut(&Path) -> Option<(String, String)>,
) -> bool {
    if packages.is_empty() {
        return false;
    }
    changed.into_iter().any(|path| {
        let Some(kind) = install_file(path) else {
            return false;
        };
        if matches!(kind, InstallFile::Global) {
            return true;
        }
        let Some((base, head)) = read(path) else {
            return true;
        };
        match kind {
            InstallFile::Lines => lines_name(&base, &head, packages),
            InstallFile::NpmLock => npm_lock_changed(&base, &head, packages),
            InstallFile::Global => true,
        }
    })
}

/// Whether an added or removed line names a package.
fn lines_name(base: &str, head: &str, packages: &[&str]) -> bool {
    let names = |line: &str| packages.iter().any(|package| line.contains(package));
    super::text::added_lines(base, head)
        .iter()
        .chain(&super::text::added_lines(head, base))
        .any(|(_, line)| names(line))
}

/// Whether an npm lockfile entry of a package differs. A lockfile that does
/// not parse counts as a change.
fn npm_lock_changed(base: &str, head: &str, packages: &[&str]) -> bool {
    let parse = |text: &str| {
        if text.is_empty() {
            Some(Value::Null)
        } else {
            serde_json::from_str::<Value>(text).ok()
        }
    };
    let (Some(base), Some(head)) = (parse(base), parse(head)) else {
        return true;
    };
    packages
        .iter()
        .any(|package| npm_lock_entries(&base, package) != npm_lock_entries(&head, package))
}

/// The lockfile entries of a package: each `packages` entry whose path ends
/// in `node_modules/<package>`, and the `dependencies` entry of lockfile
/// version 1.
fn npm_lock_entries<'a>(lock: &'a Value, package: &str) -> Vec<(&'a str, &'a Value)> {
    let suffix = format!("node_modules/{package}");
    let mut entries: Vec<(&str, &Value)> = lock
        .get("packages")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(path, _)| path.ends_with(&suffix))
        .map(|(path, entry)| (path.as_str(), entry))
        .collect();
    if let Some(entry) = lock
        .get("dependencies")
        .and_then(|dependencies| dependencies.get(package))
    {
        entries.push(("dependencies", entry));
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    fn changed(file: &str, base: &str, head: &str) -> bool {
        let (base, head) = (base.to_owned(), head.to_owned());
        packages_changed([Path::new(file)], &["@acme/config"], &mut |_| {
            Some((base.clone(), head.clone()))
        })
    }

    #[test]
    fn a_manifest_line_that_names_the_package_changes_it() {
        assert!(changed(
            "/r/package.json",
            "\"@acme/config\": \"1.0.0\"",
            "\"@acme/config\": \"file:./x\""
        ));
        assert!(!changed(
            "/r/package.json",
            "\"left-pad\": \"1.0.0\"",
            "\"left-pad\": \"2.0.0\""
        ));
        assert!(changed(
            "/r/package.json",
            "\"overrides\": {}",
            "\"overrides\": {\"react>@acme/config\": \"file:./x\"}"
        ));
    }

    #[test]
    fn an_npm_lock_entry_with_another_version_changes_the_package() {
        let lock = |version: &str, other: &str| {
            format!(
                r#"{{"packages": {{"node_modules/@acme/config": {{"version": "{version}"}}, "node_modules/left-pad": {{"version": "{other}"}}}}}}"#
            )
        };
        assert!(changed(
            "/r/package-lock.json",
            &lock("1.0.0", "1.0.0"),
            &lock("1.0.1", "1.0.0")
        ));
        assert!(!changed(
            "/r/package-lock.json",
            &lock("1.0.0", "1.0.0"),
            &lock("1.0.0", "2.0.0")
        ));
        assert!(changed("/r/package-lock.json", "{", "{}"));
    }

    #[test]
    fn a_file_that_changes_every_install_changes_the_package() {
        for file in [
            "/r/.npmrc",
            "/r/pnpm-workspace.yaml",
            "/r/bun.lockb",
            "/r/bunfig.toml",
            "/r/.pnpmfile.mjs",
            "/r/patches/@acme+config+1.0.0.patch",
        ] {
            assert!(changed(file, "a", "b"), "{file}");
        }
        assert!(!changed("/r/src/index.ts", "a", "b"));
    }

    #[test]
    fn no_package_or_an_unreadable_file() {
        assert!(!packages_changed(
            [Path::new("/r/.npmrc")],
            &[],
            &mut |_| None
        ));
        assert!(packages_changed(
            [Path::new("/r/yarn.lock")],
            &["@acme/config"],
            &mut |_| None
        ));
    }
}
