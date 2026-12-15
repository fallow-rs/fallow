//! The root `index.html` of a static site as a runtime entry point.
//!
//! A browser loads the root `index.html` of a static site, and the page links
//! the scripts and stylesheets. A static site often has a `package.json` only
//! for development tools, such as a formatter, a linter or a dev server. So
//! the presence of a `package.json` does not show that a project is not a
//! static site. A framework plugin, a package entry field or a configured
//! entry does show that something else owns the entry points. Then a root
//! `index.html` is not an entry, and the files that only a stale page links
//! stay unused.

use std::path::Path;

use fallow_types::discover::{DiscoveredFile, EntryPoint, EntryPointSource};

use super::CategorizedEntryPoints;

/// The page that a browser loads first on a static site.
const STATIC_SITE_INDEX: &str = "index.html";

/// Add the root `index.html` as a runtime entry when no runtime entry comes
/// from a plugin, a package entry field or the `entry` config.
pub fn add_static_site_index(
    entry_points: &mut CategorizedEntryPoints,
    root: &Path,
    files: &[DiscoveredFile],
) {
    if let Some(entry) = static_site_index_entry(&entry_points.runtime, root, files) {
        entry_points.extend_runtime([entry]);
    }
}

/// The root `index.html` entry, when no runtime entry comes from a plugin, a
/// package entry field or the `entry` config.
fn static_site_index_entry(
    runtime: &[EntryPoint],
    root: &Path,
    files: &[DiscoveredFile],
) -> Option<EntryPoint> {
    if runtime.iter().any(|entry| owns_entry_points(&entry.source)) {
        return None;
    }
    let index = root.join(STATIC_SITE_INDEX);
    files
        .iter()
        .find(|file| file.path == index)
        .map(|file| EntryPoint {
            path: file.path.clone(),
            source: EntryPointSource::DefaultIndex,
        })
}

/// Whether an entry of this source shows that a framework, a package or the
/// user owns the entry points. Scripts, infrastructure files and default
/// index files do not: a static site can have each of them.
const fn owns_entry_points(source: &EntryPointSource) -> bool {
    match source {
        EntryPointSource::PackageJsonMain
        | EntryPointSource::PackageJsonModule
        | EntryPointSource::PackageJsonExports
        | EntryPointSource::PackageJsonBin
        | EntryPointSource::PackageJsonTypes
        | EntryPointSource::PackageJsonTypings
        | EntryPointSource::PackageJsonSource
        | EntryPointSource::PackageJsonBrowser
        | EntryPointSource::Plugin { .. }
        | EntryPointSource::ManualEntry => true,
        EntryPointSource::PackageJsonScript { .. }
        | EntryPointSource::TestFile
        | EntryPointSource::DefaultIndex
        | EntryPointSource::InfrastructureConfig
        | EntryPointSource::DynamicallyLoaded => false,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use fallow_types::discover::FileId;

    use super::*;

    fn entry(root: &Path, path: &str, source: EntryPointSource) -> EntryPoint {
        EntryPoint {
            path: root.join(path),
            source,
        }
    }

    fn index_entry(runtime: &[EntryPoint], root: &Path) -> Option<PathBuf> {
        let files: Vec<DiscoveredFile> = ["index.html", "public/index.html", "main.js"]
            .iter()
            .enumerate()
            .map(|(idx, path)| DiscoveredFile {
                id: FileId(idx as u32),
                path: root.join(path),
                size_bytes: 0,
            })
            .collect();
        static_site_index_entry(runtime, root, &files).map(|entry| entry.path)
    }

    /// The root `index.html` is an entry next to sources that a static site
    /// can have, and not next to a source that owns the entry points.
    #[test]
    fn root_index_html_is_an_entry_only_when_nothing_owns_the_entries() {
        let root = Path::new("/site");
        let static_site = [
            entry(root, "main.js", EntryPointSource::DefaultIndex),
            entry(
                root,
                "server.js",
                EntryPointSource::PackageJsonScript {
                    script: "start".to_owned(),
                },
            ),
        ];
        assert_eq!(index_entry(&[], root), Some(root.join("index.html")));
        assert_eq!(
            index_entry(&static_site, root),
            Some(root.join("index.html"))
        );

        for source in [
            EntryPointSource::Plugin {
                name: "nextjs".to_owned(),
            },
            EntryPointSource::PackageJsonMain,
            EntryPointSource::PackageJsonExports,
            EntryPointSource::ManualEntry,
        ] {
            let runtime = [entry(root, "src/app.ts", source.clone())];
            assert_eq!(index_entry(&runtime, root), None, "{source:?}");
        }
    }
}
