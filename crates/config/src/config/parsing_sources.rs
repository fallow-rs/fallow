//! The files and the other sources that a load of a config file reads.

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use super::extends_entry::{ExtendsTarget, LocalTarget};
use super::{
    CONFIG_NAMES, ConfigLoadOptions, ExtendsResolver, FallowConfig, NPM_PREFIX, NoRemoteFetcher,
    is_repo_root, remote_config_display,
};

/// The most symbolic links that one path can go through. Linux has the same
/// limit.
const MAX_LINKS: usize = 40;

/// One source of a loaded config: the config file, or an `extends` target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigSource {
    /// A local file.
    File {
        /// The absolute path as the config names it.
        path: PathBuf,
        /// Each symbolic link that `path` goes through, in the order that the
        /// file system follows them. The parent directory of a link holds no
        /// other link.
        links: Vec<PathBuf>,
        /// The canonical path of the file that the load reads.
        target: PathBuf,
    },
    /// An `npm:` entry, as the config names it. The files of a package in the
    /// project are also in the list, each as a [`ConfigSource::File`].
    Package(String),
    /// An `https://` entry, without credentials.
    Url(String),
}

/// The paths that decide which config a project has.
///
/// The config stays the same as long as each file of `files` stays the same
/// and no path of `absent` becomes a file. An installed package and a remote
/// config have no path here.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConfigSources {
    /// The config file first, then each `extends` target of the chain. A
    /// target that two entries name with different paths is in the list for
    /// each path.
    pub files: Vec<ConfigSource>,
    /// Each path where the load looks for a file, finds none, and then uses
    /// another file or the default config. A path goes through no link.
    pub absent: Vec<PathBuf>,
}

impl ConfigSources {
    fn add_file(&mut self, source: ConfigSource) {
        if !self.files.contains(&source) {
            self.files.push(source);
        }
    }

    fn add_absent(&mut self, path: &Path) {
        let path = std::path::absolute(path)
            .map_or_else(|_| path.to_owned(), |path| follow_links(&path).0);
        if !self.absent.contains(&path) {
            self.absent.push(path);
        }
    }
}

/// The directories where config discovery looks for a config: `start`, then
/// each parent up to the repository root.
pub(super) fn config_search_dirs(start: &Path) -> impl Iterator<Item = &Path> {
    let mut last = false;
    start.ancestors().take_while(move |dir| {
        let search = !last;
        last = is_repo_root(dir);
        search
    })
}

impl ConfigSource {
    fn file(path: &Path) -> Result<Self, miette::Report> {
        let read = |error| miette::miette!("Failed to resolve {}: {error}", path.display());
        let path = std::path::absolute(path).map_err(read)?;
        Ok(Self::File {
            links: follow_links(&path).1,
            target: dunce::canonicalize(&path).map_err(read)?,
            path,
        })
    }
}

/// The absolute `path` without links, and each symbolic link that it goes
/// through, also a link of a directory and a link that another link names. The
/// end of `path` does not have to exist.
fn follow_links(path: &Path) -> (PathBuf, Vec<PathBuf>) {
    enum Step {
        Root(OsString),
        Parent,
        Name(OsString),
    }
    fn steps(path: &Path) -> impl DoubleEndedIterator<Item = Step> {
        path.components().filter_map(|component| match component {
            Component::Prefix(_) | Component::RootDir => {
                Some(Step::Root(component.as_os_str().to_owned()))
            }
            Component::CurDir => None,
            Component::ParentDir => Some(Step::Parent),
            Component::Normal(name) => Some(Step::Name(name.to_owned())),
        })
    }

    let mut links = Vec::new();
    let mut resolved = PathBuf::new();
    let mut pending: Vec<Step> = steps(path).rev().collect();
    while let Some(step) = pending.pop() {
        match step {
            Step::Root(root) => resolved.push(root),
            Step::Parent => {
                resolved.pop();
            }
            Step::Name(name) => {
                // The parent can have a short Windows name or another case.
                resolved = dunce::canonicalize(&resolved).unwrap_or(resolved);
                let entry = resolved.join(name);
                let Ok(target) = std::fs::read_link(&entry) else {
                    resolved = entry;
                    continue;
                };
                links.push(entry);
                if links.len() == MAX_LINKS {
                    break;
                }
                let target = dunce::simplified(&target);
                pending.extend(steps(target).rev());
            }
        }
    }
    (resolved, links)
}

impl ExtendsResolver {
    /// Record the source of the `extends` entry `entry`. A normal load records
    /// nothing.
    ///
    /// The file of an installed package is not a file of the project, so only
    /// the entry goes in the list. A workspace package is a part of the
    /// project, so its files follow the entry: the `package.json` that selects
    /// the config, and the config.
    pub(super) fn record_source(
        &mut self,
        entry: &str,
        target: &ExtendsTarget<'_>,
    ) -> Result<(), miette::Report> {
        let Some(sources) = &mut self.sources else {
            return Ok(());
        };
        let local = match target {
            ExtendsTarget::Remote(url) => {
                sources.add_file(ConfigSource::Url(remote_config_display(url)));
                return Ok(());
            }
            ExtendsTarget::Local(local) => local,
        };
        if entry.starts_with(NPM_PREFIX) {
            sources.add_file(ConfigSource::Package(entry.to_owned()));
            let in_project = self
                .scope
                .as_deref()
                .is_some_and(|scope| is_project_file(scope, local));
            if !in_project {
                return Ok(());
            }
        }
        if let Some(manifest) = &local.manifest {
            sources.add_file(ConfigSource::file(manifest)?);
        }
        for path in &local.absent {
            sources.add_absent(path);
        }
        sources.add_file(ConfigSource::file(&local.named)?);
        Ok(())
    }
}

/// Whether the file is in the project and not in a `node_modules` directory.
fn is_project_file(scope: &Path, local: &LocalTarget) -> bool {
    local.file.strip_prefix(scope).is_ok_and(|relative| {
        !relative
            .components()
            .any(|component| component.as_os_str() == "node_modules")
    })
}

impl FallowConfig {
    /// The sources of the config at `path` for an analysis of `root`. With
    /// `discovered`, config discovery found `path`, or found no config when
    /// `path` is `None`. The paths that discovery checked before `path` are then
    /// in the result.
    ///
    /// # Errors
    ///
    /// Returns an error when a file of the chain cannot be read or `options`
    /// refuses an entry.
    pub fn config_sources(
        path: Option<&Path>,
        discovered: bool,
        root: &Path,
        options: ConfigLoadOptions,
    ) -> Result<ConfigSources, miette::Report> {
        let mut sources = ConfigSources::default();
        if discovered {
            config_search_dirs(root)
                .flat_map(|dir| CONFIG_NAMES.iter().map(|name| dir.join(name)))
                .take_while(|candidate| Some(candidate.as_path()) != path)
                .for_each(|candidate| sources.add_absent(&candidate));
        }
        let Some(path) = path else {
            return Ok(sources);
        };
        sources.add_file(ConfigSource::file(path)?);
        let mut resolver = ExtendsResolver::new(options);
        resolver.project_root = Some(dunce::canonicalize(root).unwrap_or_else(|_| root.to_owned()));
        resolver.sources = Some(sources);
        resolver.resolve_local(path, 0)?;
        Ok(resolver.sources.unwrap_or_default())
    }

    /// The local files that a load of the config file at `path` reads.
    ///
    /// The list holds `path` and each local or `npm:` `extends` target, as
    /// canonical paths in the order that the load reads them. It leaves out
    /// remote `https://` targets and does not fetch them. The walk stops at
    /// the first entry that does not resolve, so a broken chain gives the
    /// files up to that entry.
    ///
    /// A host that keeps a loaded config across runs compares these files to
    /// know when to load the config again.
    #[must_use]
    pub fn local_source_files(path: &Path) -> Vec<PathBuf> {
        let options = ConfigLoadOptions::new(true).with_remote_fetcher(Arc::new(NoRemoteFetcher));
        let mut resolver = ExtendsResolver::new(options);
        let _ = resolver.resolve_local(path, 0);
        resolver.local_files
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, content: &str) {
        std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
        std::fs::write(path, content).expect("file");
    }

    fn project(files: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dunce::canonicalize(dir.path()).expect("canonical");
        std::fs::create_dir(root.join(".git")).expect("git marker");
        for (file, content) in files {
            write(&root.join(file), content);
        }
        (dir, root)
    }

    fn sources(root: &Path) -> ConfigSources {
        let path = FallowConfig::find_config_path(root);
        FallowConfig::config_sources(
            path.as_deref(),
            true,
            root,
            ConfigLoadOptions::new(true).with_remote_fetcher(Arc::new(NoRemoteFetcher)),
        )
        .expect("the config loads")
    }

    fn plain(path: PathBuf) -> ConfigSource {
        ConfigSource::File {
            links: Vec::new(),
            target: path.clone(),
            path,
        }
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn each_extends_target_is_a_source_with_its_type() {
        let (_dir, root) = project(&[
            (
                ".fallowrc.json",
                r#"{"extends":["./shared/base.json","npm:installed","https://user:secret@example.com/c.json"]}"#,
            ),
            ("shared/base.json", r#"{"extends":"./leaf.json"}"#),
            ("shared/leaf.json", "{}"),
            ("node_modules/installed/fallow.toml", ""),
        ]);
        let url = remote_config_display("https://user:secret@example.com/c.json");
        assert!(!url.contains("secret"), "{url}");
        assert_eq!(
            sources(&root).files,
            vec![
                plain(root.join(".fallowrc.json")),
                plain(root.join("shared").join("base.json")),
                ConfigSource::Package("npm:installed".to_owned()),
                ConfigSource::Url(url),
                plain(root.join("shared").join("leaf.json")),
            ]
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn the_absent_paths_are_the_paths_that_the_search_checks_first() {
        let (_dir, root) = project(&[("pkg/app/index.ts", ""), ("fallow.toml", "")]);
        let app = root.join("pkg").join("app");
        let names = |dir: &Path, count| {
            CONFIG_NAMES[..count]
                .iter()
                .map(|name| dir.join(name))
                .collect::<Vec<_>>()
        };
        let below = [names(&app, 4), names(&root.join("pkg"), 4)].concat();

        assert_eq!(
            sources(&app).absent,
            [below.clone(), names(&root, 2)].concat()
        );
        std::fs::remove_file(root.join("fallow.toml")).expect("removed config");
        let none = sources(&app);
        assert_eq!(none.absent, [below, names(&root, 4)].concat());
        assert!(none.files.is_empty());
    }

    #[cfg(unix)]
    #[test]
    #[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
    fn a_file_source_lists_each_link_of_its_path() {
        use std::os::unix::fs::symlink;
        let (_dir, root) = project(&[
            (
                ".fallowrc.json",
                r#"{"extends":["./current/base.json","./v2/real.json","npm:@acme/preset"]}"#,
            ),
            ("v2/real.json", "{}"),
            (
                "packages/preset/package.json",
                r#"{"exports":"./dist/a.json","main":"base.json"}"#,
            ),
            ("packages/preset/base.json", "{}"),
        ]);
        symlink("v2", root.join("current")).expect("directory link");
        symlink("second.json", root.join("v2/base.json")).expect("first link");
        symlink(root.join("v2/real.json"), root.join("v2/second.json")).expect("second link");
        std::fs::create_dir_all(root.join("node_modules/@acme")).expect("scope");
        symlink(
            "../../packages/preset",
            root.join("node_modules/@acme/preset"),
        )
        .expect("workspace link");

        let sources = sources(&root);
        let missing_export = root.join("packages/preset/dist/a.json");
        assert_eq!(sources.absent, [missing_export]);
        assert_eq!(
            sources.files[1..],
            [
                ConfigSource::File {
                    path: root.join("current/base.json"),
                    links: vec![
                        root.join("current"),
                        root.join("v2/base.json"),
                        root.join("v2/second.json"),
                    ],
                    target: root.join("v2/real.json"),
                },
                plain(root.join("v2/real.json")),
                ConfigSource::Package("npm:@acme/preset".to_owned()),
                ConfigSource::File {
                    path: root.join("node_modules/@acme/preset/package.json"),
                    links: vec![root.join("node_modules/@acme/preset")],
                    target: root.join("packages/preset/package.json"),
                },
                ConfigSource::File {
                    path: root.join("node_modules/@acme/preset/base.json"),
                    links: vec![root.join("node_modules/@acme/preset")],
                    target: root.join("packages/preset/base.json"),
                },
            ]
        );
    }
}
