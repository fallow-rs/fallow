//! The `repository` value of `audit.addedDependencyScope`.
//!
//! An `added-dependency` finding then needs a package that no manifest of the
//! project installed directly at the merge base. The root manifest and each
//! workspace manifest count. A `peerDependencies` entry of another manifest
//! does not count, because it asks the consumer to install the package. The
//! lockfile does not count, so a transitive package is new when a manifest
//! first declares it.
//!
//! The workspaces come from the base tree, not from the head: a workspace
//! that the change deletes or moves still declared its packages. The module
//! copies the files that workspace discovery reads from the merge base to a
//! temporary folder, and runs the discovery there.

use std::path::{Component, Path, PathBuf};

use fallow_config::ResolvedConfig;
use rustc_hash::FxHashSet;

use super::BaseSource;
use super::config_chain::list_base_tree_files;
use crate::audit::audit_run::BaseRead;
use crate::programmatic::dependency_deltas::{
    WorkspaceLookup, is_workspace_dependency, manifest_dependency_sections,
    manifest_dependency_specifiers,
};

/// The package that a dependency entry installs.
///
/// The key of an entry is not always the package: `"react17":
/// "npm:react@17"` installs `react`. A known key with another source must not
/// hide a new package, so two entries are the same package only when this
/// value is equal.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum PackageIdentity {
    /// A package of the npm registry.
    Npm(String),
    /// A package of the JSR registry.
    Jsr(String),
    /// A file or folder on disk. The relative path differs per manifest, so
    /// the key names the package.
    Local(String),
    /// A git repository or a URL, without the revision.
    Remote(String),
}

/// How a specifier selects its package.
enum Specifier<'a> {
    /// A range, a tag, `catalog:` or `workspace:`. The key names the package.
    Keyed,
    /// `npm:`, with the package when the specifier names one.
    Npm(Option<&'a str>),
    /// `jsr:`, with the package when the specifier names one.
    Jsr(Option<&'a str>),
    Local,
    Remote(&'a str),
}

impl<'a> Specifier<'a> {
    fn parse(specifier: &'a str) -> Self {
        let specifier = specifier.trim();
        if let Some(rest) = specifier.strip_prefix("npm:") {
            return Self::Npm(target_package(rest));
        }
        if let Some(rest) = specifier.strip_prefix("jsr:") {
            return Self::Jsr(target_package(rest));
        }
        if ["workspace:", "catalog:"]
            .iter()
            .any(|protocol| specifier.starts_with(protocol))
        {
            return Self::Keyed;
        }
        if ["file:", "link:", "portal:", "./", "../", "~/", "/"]
            .iter()
            .any(|prefix| specifier.starts_with(prefix))
        {
            return Self::Local;
        }
        // `github:owner/repo`, `git@host:owner/repo`, `https://host/x.tgz`
        // and `owner/repo`. A range or a tag has no `:` and no `/`.
        if specifier.contains([':', '/']) {
            let source = specifier.split('#').next().unwrap_or(specifier);
            return Self::Remote(source);
        }
        Self::Keyed
    }
}

/// The package in the part of a specifier after `npm:` or `jsr:`. `None` when
/// that part is only a range, as in the Yarn form `npm:^1.0.0`.
fn target_package(rest: &str) -> Option<&str> {
    // The first character can be the `@` of a scope.
    if let Some((at, _)) = rest.char_indices().skip(1).find(|(_, c)| *c == '@') {
        return Some(&rest[..at]);
    }
    // A package name can start with a digit (`7zip-bin`), a version starts
    // with a number (`1`, `1.0.0-beta`).
    let is_version = rest
        .split('.')
        .next()
        .is_some_and(|major| major.chars().all(|c| c.is_ascii_digit()));
    let is_name = rest.starts_with(|c: char| c == '@' || c.is_ascii_alphanumeric());
    (is_name && !is_version).then_some(rest)
}

/// The package and the specifier that a Yarn `patch:` entry changes:
/// `patch:zod@npm%3A4.0.0#./zod.patch` changes `zod` at `npm:4.0.0`.
fn patched_entry(specifier: &str) -> Option<(String, String)> {
    let patched = specifier.trim().strip_prefix("patch:")?.split('#').next()?;
    let (at, _) = patched.char_indices().skip(1).find(|(_, c)| *c == '@')?;
    let source = percent_encoding::percent_decode_str(&patched[at + 1..]).decode_utf8_lossy();
    Some((patched[..at].to_owned(), source.into_owned()))
}

/// The host and the first two folders of a tarball URL. The other parts can
/// hold the version. `None` for each other source.
fn tarball_origin(source: &str) -> Option<Vec<&str>> {
    let address = source
        .strip_prefix("https://")
        .or_else(|| source.strip_prefix("http://"))?;
    let address = address.split('?').next().unwrap_or(address);
    let is_tarball = [".tgz", ".tar.gz"].iter().any(|end| address.ends_with(end));
    let (folders, _) = address.rsplit_once('/')?;
    is_tarball.then(|| folders.split('/').take(3).collect())
}

impl PackageIdentity {
    fn new(name: &str, specifier: &str) -> Self {
        if let Some((package, source)) = patched_entry(specifier) {
            return Self::new(&package, &source);
        }
        match Specifier::parse(specifier) {
            Specifier::Keyed => Self::Npm(name.to_owned()),
            Specifier::Npm(target) => Self::Npm(target.unwrap_or(name).to_owned()),
            Specifier::Jsr(target) => Self::Jsr(target.unwrap_or(name).to_owned()),
            Specifier::Local => Self::Local(name.to_owned()),
            Specifier::Remote(source) => Self::Remote(source.to_owned()),
        }
    }

    /// Whether an entry can go from this package to `head` without a new
    /// package. A tarball URL holds the version, so another URL of the same
    /// origin is an update. A local file or folder is code of the repository.
    fn can_become(&self, head: &Self) -> bool {
        match (self, head) {
            (_, Self::Local(_)) => true,
            (Self::Remote(from), Self::Remote(to)) => {
                tarball_origin(from).is_some_and(|origin| tarball_origin(to) == Some(origin))
            }
            _ => false,
        }
    }
}

/// Whether an entry is an edge to a workspace of the project. A workspace
/// name with a specifier that selects a registry package or a remote source
/// installs that source, so it is no edge.
fn is_workspace_edge(
    name: &str,
    specifier: &str,
    workspace_names: Option<&FxHashSet<String>>,
) -> bool {
    is_workspace_dependency(name, specifier, workspace_names)
        && matches!(
            Specifier::parse(specifier),
            Specifier::Keyed | Specifier::Local
        )
}

/// A package name with its `(section, range, line)` occurrences in a manifest.
pub(super) type AddedPackage = (String, Vec<(String, String, u32)>);

/// The registry package of an entry whose key is another name.
pub(super) fn aliased_package(name: &str, specifier: &str) -> Option<String> {
    match PackageIdentity::new(name, specifier) {
        PackageIdentity::Npm(package) | PackageIdentity::Jsr(package) if package != name => {
            Some(package)
        }
        _ => None,
    }
}

/// The packages of `head` that are external and that the same manifest did not
/// install at `base`, sorted by name. An entry that keeps its key and selects another package counts,
/// for example `"lodash": "npm:other@1"` in place of `"lodash": "^4.0.0"`.
fn packages_new_in_manifest(
    base: &str,
    head: &str,
    workspace_names: Option<&FxHashSet<String>>,
) -> Vec<AddedPackage> {
    let base_entries: Vec<_> = manifest_dependency_specifiers(base)
        .into_iter()
        .filter(|(_, name, specifier)| !is_workspace_edge(name, specifier, workspace_names))
        .map(|(_, name, specifier)| {
            let identity = PackageIdentity::new(&name, &specifier);
            (name, identity)
        })
        .collect();
    let is_new = |name: &str, specifier: &str| {
        let identity = PackageIdentity::new(name, specifier);
        !base_entries.iter().any(|(base_name, base_identity)| {
            *base_identity == identity || (base_name == name && base_identity.can_become(&identity))
        })
    };
    let mut names: Vec<String> = manifest_dependency_specifiers(head)
        .into_iter()
        .map(|(_, name, _)| name)
        .collect();
    names.sort_unstable();
    names.dedup();
    names
        .into_iter()
        .filter_map(|name| {
            let mut occurrences = manifest_dependency_sections(head, &name);
            occurrences.retain(|(_, specifier, _)| {
                !is_workspace_edge(&name, specifier, workspace_names) && is_new(&name, specifier)
            });
            (!occurrences.is_empty()).then_some((name, occurrences))
        })
        .collect()
}

/// The external packages that the project installed directly at the merge base.
#[derive(Debug)]
pub(super) enum BasePackages {
    Known(FxHashSet<PackageIdentity>),
    /// Git or the temporary folder failed. No package counts as known, so
    /// each external addition stays a finding.
    Unavailable,
}

impl BasePackages {
    /// Read the packages at the merge base of `source`.
    pub(super) fn read(root: &Path, config: &ResolvedConfig, source: &mut BaseSource) -> Self {
        read_base_packages(root, config, source).map_or_else(
            || {
                tracing::warn!(
                    "Fallow cannot read the package manifests at the audit base. `added-dependency` reports each added external package."
                );
                Self::Unavailable
            },
            Self::Known,
        )
    }

    /// The external packages of the `head` manifest that neither the same
    /// manifest nor the project installed at the base.
    pub(super) fn new_packages(
        &self,
        base: &str,
        head: &str,
        workspace_names: Option<&FxHashSet<String>>,
    ) -> Vec<AddedPackage> {
        let mut added = packages_new_in_manifest(base, head, workspace_names);
        if let Self::Known(known) = self {
            for (name, occurrences) in &mut added {
                occurrences.retain(|(_, specifier, _)| {
                    !known.contains(&PackageIdentity::new(name, specifier))
                });
            }
            added.retain(|(_, occurrences)| !occurrences.is_empty());
        }
        added
    }
}

fn read_base_packages(
    root: &Path,
    config: &ResolvedConfig,
    source: &mut BaseSource,
) -> Option<FxHashSet<PackageIdentity>> {
    let root = dunce::canonicalize(root).ok()?;
    let paths = discovery_inputs(&root, source)?;
    let copy = tempfile::Builder::new()
        .prefix("fallow-base-manifests-")
        .tempdir()
        .ok()?;
    let base_root = dunce::canonicalize(copy.path()).ok()?;
    for relative in paths {
        let text = match source.read(&root.join(&relative)) {
            BaseRead::Content(text) => text,
            BaseRead::Missing => continue,
            BaseRead::Error => return None,
        };
        let target = base_root.join(&relative);
        std::fs::create_dir_all(target.parent()?).ok()?;
        std::fs::write(&target, text).ok()?;
    }

    // The matcher keeps the ignored folders of each root that it sees. A new
    // matcher keeps the temporary root out of the one of the run.
    let ignore_workspaces =
        fallow_config::IgnoreWorkspacesMatcher::compile(config.ignore_workspaces.patterns());
    let workspaces = crate::discover::discover_workspace_packages_with_ignores(
        &base_root,
        &config.workspace_patterns,
        &ignore_workspaces,
    );
    let lookup = WorkspaceLookup::new(&workspaces, &base_root);
    let workspace_names = lookup.names_for("package.json");

    let mut packages = FxHashSet::default();
    let manifests = std::iter::once(base_root.join("package.json")).chain(
        workspaces
            .iter()
            .map(|workspace| workspace.root.join("package.json")),
    );
    for manifest in manifests {
        // A Deno workspace has no `package.json`.
        let Ok(text) = std::fs::read_to_string(manifest) else {
            continue;
        };
        for (section, name, specifier) in manifest_dependency_specifiers(&text) {
            if section != "peerDependencies"
                && !is_workspace_edge(&name, &specifier, workspace_names)
            {
                packages.insert(PackageIdentity::new(&name, &specifier));
            }
        }
    }
    Some(packages)
}

/// The root-relative paths of the regular files at the merge base that
/// workspace discovery reads.
fn discovery_inputs(root: &Path, source: &BaseSource) -> Option<Vec<PathBuf>> {
    let tree = list_base_tree_files(&source.git_root, &source.commit, root)?;
    Some(
        tree.regular_files
            .iter()
            .filter_map(|file| file.strip_prefix(root).ok())
            .filter(|relative| is_discovery_input(relative))
            .map(Path::to_path_buf)
            .collect(),
    )
}

/// Whether discovery reads a file with this root-relative path. A path with a
/// component such as `..` could leave the temporary folder, so it does not
/// count.
fn is_discovery_input(relative: &Path) -> bool {
    let is_input = relative.file_name().is_some_and(|name| {
        [
            "package.json",
            "pnpm-workspace.yaml",
            "deno.json",
            "deno.jsonc",
            "tsconfig.json",
        ]
        .iter()
        .any(|input| name == *input)
    });
    is_input
        && relative
            .components()
            .all(|component| matches!(component, Component::Normal(part) if part != "node_modules"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_is_the_installed_package() {
        let npm = |name: &str| PackageIdentity::Npm(name.to_owned());
        for (key, specifier, expected) in [
            ("zod", "^4.0.0", npm("zod")),
            ("zod", "catalog:tools", npm("zod")),
            ("react17", "npm:react@17", npm("react")),
            ("react17", "npm:@scope/react@^17", npm("@scope/react")),
            ("zod", "npm:^4.0.0", npm("zod")),
            ("zod", "npm:1.0.0-beta", npm("zod")),
            ("zod", "npm:other", npm("other")),
            ("zip", "npm:7zip-bin@^5.0.0", npm("7zip-bin")),
            ("zip", "npm:7zip-bin", npm("7zip-bin")),
            ("zod", "patch:zod@npm%3A4.0.0#./zod.patch", npm("zod")),
            ("zod", "patch:zod@npm%3Aother@4.0.0#./a.patch", npm("other")),
            (
                "path",
                "jsr:@std/path@^1",
                PackageIdentity::Jsr("@std/path".to_owned()),
            ),
            (
                "local",
                "file:../../vendor/local",
                PackageIdentity::Local("local".to_owned()),
            ),
            (
                "zod",
                "acme/zod#v2",
                PackageIdentity::Remote("acme/zod".to_owned()),
            ),
            (
                "zod",
                "git+https://example.com/zod.git#abc",
                PackageIdentity::Remote("git+https://example.com/zod.git".to_owned()),
            ),
        ] {
            assert_eq!(
                PackageIdentity::new(key, specifier),
                expected,
                "{key}@{specifier}"
            );
        }
    }

    #[test]
    fn a_workspace_name_from_another_source_is_no_edge() {
        let names = FxHashSet::from_iter(["@acme/shared".to_owned()]);
        let edge = |specifier: &str| is_workspace_edge("@acme/shared", specifier, Some(&names));
        assert!(edge("workspace:*"));
        assert!(edge("^1.0.0"));
        assert!(edge("link:../shared"));
        assert!(!edge("npm:other@1.0.0"));
        assert!(!edge("github:other/shared"));
    }

    #[test]
    fn an_entry_that_selects_another_package_is_new() {
        let new_names = |base: &str, head: &str| -> Vec<String> {
            let manifest = |entry: &str| format!(r#"{{"dependencies":{{"x":"{entry}"}}}}"#);
            packages_new_in_manifest(&manifest(base), &manifest(head), None)
                .into_iter()
                .map(|(name, _)| name)
                .collect()
        };
        for (base, head) in [
            ("^1.0.0", "npm:other@1.0.0"),
            ("^1.0.0", "github:other/x"),
            ("github:acme/x#v1", "github:other/x#v1"),
            ("https://host/x-1.tgz", "https://other/x-1.tgz"),
            (
                "https://host/acme/x/v1/x.tgz",
                "https://host/other/x/v1/x.tgz",
            ),
            ("workspace:*", "^1.0.0"),
            ("file:./x", "^1.0.0"),
        ] {
            assert_eq!(new_names(base, head), ["x"], "{base} -> {head}");
        }
        for (base, head) in [
            ("^1.0.0", "^2.0.0"),
            ("^1.0.0", "catalog:"),
            ("npm:other@1", "npm:other@2"),
            ("github:acme/x#v1", "github:acme/x#v2"),
            ("https://host/x-1.tgz", "https://host/x-2.tgz"),
            (
                "https://host/acme/x/v1/x.tgz",
                "https://host/acme/x/v2/x.tgz",
            ),
            ("^1.0.0", "patch:x@npm%3A1.0.0#./x.patch"),
            ("^1.0.0", "file:./x"),
        ] {
            assert!(new_names(base, head).is_empty(), "{base} -> {head}");
        }
    }

    #[test]
    fn only_discovery_files_inside_the_tree_are_copied() {
        for (path, expected) in [
            ("packages/a/package.json", true),
            ("pnpm-workspace.yaml", true),
            ("../a/package.json", false),
            ("node_modules/a/package.json", false),
            ("src/index.ts", false),
        ] {
            assert_eq!(is_discovery_input(Path::new(path)), expected, "{path}");
        }
    }
}
