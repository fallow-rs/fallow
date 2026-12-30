//! The `email` binary of React Email (`react-email`).
//!
//! `email dev`, `email build`, `email start` and `email export` read every
//! email template in one directory. `--dir` / `-d` names the directory, and
//! the default is `emails`. React Email walks the subdirectories too and
//! reads `.js`, `.jsx` and `.tsx` files. The templates are entry points.
//!
//! `email dev`, `email build` and `email start` run a preview app that the
//! project installs as a package of its own. The CLI asks for an install when
//! the package is not there. `email export` does not use it.

use std::path::{Path, PathBuf};

/// The React Email binary, and the package name that `npx react-email` takes.
const BINARY_NAMES: &[&str] = &["email", "react-email"];

/// The subcommands that read the templates of the email directory.
const TEMPLATE_SUBCOMMANDS: &[&str] = &["dev", "build", "start", "export"];

/// The subcommands that run the preview app.
const PREVIEW_SUBCOMMANDS: &[&str] = &["dev", "build", "start"];

/// The package of the preview app from [`UI_PACKAGE_FROM`].
const UI_PACKAGE: &str = "@react-email/ui";

/// The first version that uses [`UI_PACKAGE`].
const UI_PACKAGE_FROM: Version = Version(6, 0);

/// The package of the preview app from [`PREVIEW_SERVER_PACKAGE_FROM`] to
/// [`UI_PACKAGE_FROM`].
const PREVIEW_SERVER_PACKAGE: &str = "@react-email/preview-server";

/// The first version that uses [`PREVIEW_SERVER_PACKAGE`]. Earlier versions
/// contain the preview app.
const PREVIEW_SERVER_PACKAGE_FROM: Version = Version(4, 1);

/// The packages that can hold the preview app.
const PREVIEW_PACKAGES: &[&str] = &[UI_PACKAGE, PREVIEW_SERVER_PACKAGE];

/// The flags whose value is the email directory.
const DIR_FLAGS: &[&str] = &["-d", "--dir"];

/// The email directory when the command gives no `--dir`.
const DEFAULT_DIR: &str = "emails";

/// The template files in the email directory.
const TEMPLATE_GLOB: &str = "**/*.{js,jsx,tsx}";

/// Return `true` when `name` starts the React Email CLI.
pub(in crate::scripts) fn is_react_email(name: &str) -> bool {
    BINARY_NAMES.contains(&name)
}

/// The packages that can hold the preview app of an `email` command.
pub(in crate::scripts) fn preview_packages(args: &[&str]) -> &'static [&'static str] {
    match subcommand(args) {
        Some(name) if PREVIEW_SUBCOMMANDS.contains(&name) => PREVIEW_PACKAGES,
        _ => &[],
    }
}

/// Remove the preview packages that the React Email version of the project in
/// `root` does not use. All stay when the version is not known.
pub(in crate::scripts) fn retain_used_preview_packages(packages: &mut Vec<String>, root: &Path) {
    let version = match installed_manifest(root) {
        Some(manifest) => manifest.version.and_then(|text| Version::parse(&text)),
        None => declared_version(root),
    };
    if let Some(version) = version {
        packages.retain(|name| {
            !PREVIEW_PACKAGES.contains(&name.as_str()) || version.uses_preview_package(name)
        });
    }
}

/// The major and the minor of a React Email version.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Version(u64, u64);

impl Version {
    /// The version of `text`, such as `6.1.0`. A prerelease can have the
    /// preview package of the previous release, so it gives nothing.
    fn parse(text: &str) -> Option<Self> {
        if text.contains('-') {
            return None;
        }
        let mut parts = text.split('.').map(|part| part.parse().ok());
        Some(Self(parts.next()??, parts.next()??))
    }

    /// The newest version that `range` admits. A range that has more than one
    /// part or no upper bound gives nothing.
    fn newest_in_range(range: &str) -> Option<Self> {
        let range = range.strip_prefix("npm:react-email@").unwrap_or(range);
        if range.contains([' ', '|']) {
            return None;
        }
        if let Some(version) = range.strip_prefix('^') {
            return Some(Self(version.split('.').next()?.parse().ok()?, u64::MAX));
        }
        Self::parse(range.trim_start_matches(['~', '=', 'v']))
    }

    fn uses_preview_package(self, name: &str) -> bool {
        if self >= UI_PACKAGE_FROM {
            name == UI_PACKAGE
        } else {
            self >= PREVIEW_SERVER_PACKAGE_FROM && name == PREVIEW_SERVER_PACKAGE
        }
    }
}

/// `root` without symlinks, and the directory that bounds a search above it.
fn resolved_scope(root: &Path) -> Option<(PathBuf, PathBuf)> {
    let root = dunce::canonicalize(root).ok()?;
    let scope = fallow_config::project_scope_base(&root);
    Some((root, scope))
}

/// The manifest of the installed React Email that a script in `root` runs.
fn installed_manifest(root: &Path) -> Option<fallow_config::PackageJson> {
    let (root, scope) = resolved_scope(root)?;
    root.ancestors()
        .take_while(|dir| dir.starts_with(&scope))
        .find_map(|dir| {
            let manifest = dir.join("node_modules/react-email/package.json");
            match fallow_config::PackageJson::load_in_scope(&scope, &manifest) {
                Ok(pkg) => {
                    crate::discover::project_read::record_traced_file(&manifest);
                    Some(pkg)
                }
                Err(_) => {
                    crate::discover::project_read::record_traced_missing(&manifest);
                    None
                }
            }
        })
}

/// The newest version that the nearest manifest with a `react-email`
/// dependency admits, from `root` up.
fn declared_version(root: &Path) -> Option<Version> {
    let (root, scope) = resolved_scope(root)?;
    root.ancestors()
        .take_while(|dir| dir.starts_with(&scope))
        .find_map(|dir| {
            let manifest_path = dir.join("package.json");
            let Ok(manifest) = fallow_config::PackageJson::load(&manifest_path) else {
                crate::discover::project_read::record_traced_missing(&manifest_path);
                return None;
            };
            crate::discover::project_read::record_traced_file(&manifest_path);
            [manifest.dependencies, manifest.dev_dependencies]
                .into_iter()
                .flatten()
                .find_map(|deps| deps.get("react-email").cloned())
        })
        .and_then(|range| Version::newest_in_range(range.trim()))
}

fn subcommand<'a>(args: &[&'a str]) -> Option<&'a str> {
    args.iter().find(|arg| !arg.starts_with('-')).copied()
}

/// Return the template glob of an `email` command, or nothing when the
/// subcommand reads no templates or the directory is not static.
pub(super) fn template_globs(args: &[&str]) -> Vec<String> {
    if !subcommand(args).is_some_and(|name| TEMPLATE_SUBCOMMANDS.contains(&name)) {
        return Vec::new();
    }
    let dir = email_dir(args).unwrap_or(DEFAULT_DIR);
    if dir.is_empty() || dir.contains(['$', '*', '{', '`']) {
        return Vec::new();
    }
    let dir = dir.trim_end_matches('/');
    vec![format!("{dir}/{TEMPLATE_GLOB}")]
}

fn email_dir<'a>(args: &[&'a str]) -> Option<&'a str> {
    let mut iter = args.iter();
    while let Some(&arg) = iter.next() {
        if DIR_FLAGS.contains(&arg) {
            return iter.next().copied();
        }
        if let Some(value) = DIR_FLAGS
            .iter()
            .find_map(|flag| arg.strip_prefix(flag)?.strip_prefix('='))
        {
            return Some(value);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dir_flag_names_the_template_folder() {
        assert_eq!(
            template_globs(&["dev", "-p", "3050", "--dir", "src/emails"]),
            vec!["src/emails/**/*.{js,jsx,tsx}"]
        );
        assert_eq!(
            template_globs(&["build", "-d", "./mail/"]),
            vec!["./mail/**/*.{js,jsx,tsx}"]
        );
        assert_eq!(
            template_globs(&["export", "--dir=templates"]),
            vec!["templates/**/*.{js,jsx,tsx}"]
        );
    }

    #[test]
    fn default_folder_is_emails() {
        assert_eq!(template_globs(&["dev"]), vec!["emails/**/*.{js,jsx,tsx}"]);
    }

    #[test]
    fn other_subcommands_and_dynamic_folders_give_nothing() {
        assert!(template_globs(&[]).is_empty());
        assert!(template_globs(&["--help"]).is_empty());
        assert!(template_globs(&["upgrade"]).is_empty());
        assert!(template_globs(&["dev", "--dir", "$EMAIL_DIR"]).is_empty());
    }
}
