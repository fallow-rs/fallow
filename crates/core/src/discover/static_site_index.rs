//! Static-site and nested HTML pages as runtime entry points.
//!
//! A browser loads the root `index.html` of a static site, and the page links
//! the scripts and stylesheets. A static site often has a `package.json` only
//! for development tools, such as a formatter, a linter or a dev server. So
//! the presence of a `package.json` does not show that a project is not a
//! static site. A framework plugin, a package entry field or a configured
//! entry does show that something else owns the package's root entry points.
//! Then a stale package-root `index.html` is not an entry, and the files that
//! only that page links stay unused.
//!
//! A standalone HTML page in a project subdirectory (for example
//! `tools/view/index.html` or `marketing/fonts.html`) that loads local scripts,
//! stylesheets, or inline module imports is also a runtime entry point, unless
//! it lives inside a fixture, test, or hidden directory, is excluded by
//! `supportEntry` in production mode, or sits beside a `package.json` that
//! declares its own package entry fields. HTML files are never reported as
//! unused files, so leaving such a page unseeded reports the script that the
//! page loads as unused (issue #6645).

use std::path::{Path, PathBuf};

use fallow_config::{ResolvedConfig, WorkspaceInfo};
use fallow_types::discover::{DiscoveredFile, EntryPoint, EntryPointSource};
use rustc_hash::FxHashSet;

use super::CategorizedEntryPoints;

/// The page that a browser loads first on a static site.
const STATIC_SITE_INDEX: &str = "index.html";

/// Directory names under `root` whose nested HTML files are test data,
/// fixtures, or test harnesses rather than standalone runtime pages.
const EXCLUDED_HTML_DIRS: &[&str] = &[
    "fixture",
    "fixtures",
    "__fixtures__",
    "testdata",
    "__mocks__",
    "__snapshots__",
    "__goldens__",
    "test",
    "tests",
    "__tests__",
    "spec",
    "specs",
    "e2e",
    "test-d",
];

/// Filename suffixes that identify Angular component templates or test/fixture
/// HTML files rather than standalone runtime pages.
const EXCLUDED_HTML_SUFFIXES: &[&str] = &[
    ".component.html",
    ".fixture.html",
    ".golden.html",
    ".test.html",
    ".spec.html",
    ".e2e.html",
];

/// Context shared across candidate HTML paths in one discovery pass.
struct HtmlCandidateContext<'a> {
    root: &'a Path,
    workspace_roots: FxHashSet<&'a Path>,
    owned_workspaces: FxHashSet<&'a Path>,
    existing: FxHashSet<&'a Path>,
    root_has_owner: bool,
}

impl CategorizedEntryPoints {
    /// Add static-site root HTML pages and nested standalone HTML pages as
    /// runtime entry points.
    pub(crate) fn add_html_entries(
        &mut self,
        config: &ResolvedConfig,
        workspaces: &[WorkspaceInfo],
        files: &[DiscoveredFile],
    ) {
        let root = &config.root;
        let existing: FxHashSet<&Path> = self
            .all
            .iter()
            .map(|entry| entry.path.as_path())
            .chain(self.production_excluded.iter().map(PathBuf::as_path))
            .collect();
        let mut added = Vec::new();

        let root_index = static_site_index_entry(&self.runtime, root, files)
            .filter(|entry| !existing.contains(entry.path.as_path()));
        let root_index_path = root_index.as_ref().map(|entry| entry.path.clone());
        if let Some(entry) = root_index {
            added.push(entry);
        }

        let workspace_roots: FxHashSet<&Path> =
            workspaces.iter().map(|ws| ws.root.as_path()).collect();
        let owned_workspaces = owned_workspace_roots(&self.runtime, &workspace_roots);
        let ctx = HtmlCandidateContext {
            root,
            workspace_roots,
            owned_workspaces,
            existing,
            root_has_owner: has_owning_entry(&self.runtime),
        };

        for file in files {
            if root_index_path.as_deref() == Some(file.path.as_path()) {
                continue;
            }
            if is_html_candidate(&file.path, &ctx)
                && html_file_has_local_references(root, &file.path)
            {
                added.push(EntryPoint {
                    path: file.path.clone(),
                    source: EntryPointSource::DefaultIndex,
                });
            }
        }

        self.extend_runtime(added);
    }
}

/// The root `index.html` entry, when no runtime entry comes from a plugin, a
/// package entry field or the `entry` config.
fn static_site_index_entry(
    runtime: &[EntryPoint],
    root: &Path,
    files: &[DiscoveredFile],
) -> Option<EntryPoint> {
    if has_owning_entry(runtime) {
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

/// Whether `path` passes all path- and manifest-level checks for automatic
/// HTML entry discovery before reading the HTML file contents.
fn is_html_candidate(path: &Path, ctx: &HtmlCandidateContext<'_>) -> bool {
    if !is_html_extension(path) || ctx.existing.contains(path) || is_excluded_html_filename(path) {
        return false;
    }
    let Some(parent) = path.parent() else {
        return false;
    };
    if parent == ctx.root {
        return !ctx.root_has_owner;
    }
    if is_below_excluded_html_dir(path, ctx.root) {
        return false;
    }
    if ctx.workspace_roots.contains(parent) {
        return !ctx.owned_workspaces.contains(parent);
    }
    !directory_has_owning_manifest(ctx.root, parent)
}

fn is_html_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext == "html")
}

fn is_excluded_html_filename(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    EXCLUDED_HTML_SUFFIXES
        .iter()
        .any(|suffix| lower.ends_with(suffix))
}

fn is_below_excluded_html_dir(path: &Path, root: &Path) -> bool {
    let relative = path.strip_prefix(root).unwrap_or(path);
    relative.parent().is_some_and(|dir| {
        dir.iter().any(|component| {
            component
                .to_str()
                .is_some_and(|name| name.starts_with('.') || EXCLUDED_HTML_DIRS.contains(&name))
        })
    })
}

/// Whether `dir` holds a `package.json` that declares its own package entry
/// fields (`main`, `module`, `exports`, `bin`, `types`, `typings`, `source`,
/// or `browser`). A tool-only `package.json` with no entry fields returns
/// `false`, keeping static sites with dev tools working.
fn directory_has_owning_manifest(root: &Path, dir: &Path) -> bool {
    super::project_read::package_json(root, dir).is_some_and(|pkg| !pkg.entry_points().is_empty())
}

fn html_file_has_local_references(root: &Path, path: &Path) -> bool {
    super::project_read::read_project_file(root, path)
        .is_some_and(|content| fallow_extract::html_has_local_references(&content))
}

fn has_owning_entry(runtime: &[EntryPoint]) -> bool {
    runtime.iter().any(|entry| owns_entry_points(&entry.source))
}

/// Map each owning runtime entry to its nearest enclosing workspace root so a
/// child workspace does not suppress an unowned parent workspace's `index.html`.
fn owned_workspace_roots<'a>(
    runtime: &[EntryPoint],
    workspace_roots: &FxHashSet<&'a Path>,
) -> FxHashSet<&'a Path> {
    let mut owned = FxHashSet::default();
    if workspace_roots.is_empty() {
        return owned;
    }
    for entry in runtime {
        if !owns_entry_points(&entry.source) {
            continue;
        }
        if let Some(ws) = entry
            .path
            .ancestors()
            .skip(1)
            .find_map(|dir| workspace_roots.get(dir).copied())
        {
            owned.insert(ws);
        }
    }
    owned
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
        | EntryPointSource::DynamicallyLoaded
        | EntryPointSource::ContractConsumer => false,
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

    fn context<'a>(
        root: &'a Path,
        workspace_roots: FxHashSet<&'a Path>,
        runtime: &[EntryPoint],
    ) -> HtmlCandidateContext<'a> {
        let owned_workspaces = owned_workspace_roots(runtime, &workspace_roots);
        HtmlCandidateContext {
            root,
            workspace_roots,
            owned_workspaces,
            existing: FxHashSet::default(),
            root_has_owner: has_owning_entry(runtime),
        }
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

    #[test]
    fn excluded_dirs_and_filenames_block_non_standalone_html() {
        let root = Path::new("/repo");
        let fixture_ws = root.join("fixtures/demo");
        let workspace_roots: FxHashSet<&Path> = std::iter::once(fixture_ws.as_path()).collect();
        let ctx_unowned = context(root, workspace_roots, &[]);
        for blocked in [
            "fixture/demo/index.html",
            "fixtures/demo/index.html",
            "packages/a/__fixtures__/page.html",
            "tests/e2e/page.html",
            "e2e/smoke.html",
            ".storybook/preview-head.html",
            "src/app.component.html",
            "tools/sample.fixture.html",
            "tools/page.golden.html",
        ] {
            let path = root.join(blocked);
            assert!(
                !is_html_candidate(&path, &ctx_unowned),
                "expected {blocked} to be excluded"
            );
        }

        let owned_runtime = [entry(
            root,
            "src/index.ts",
            EntryPointSource::PackageJsonMain,
        )];
        let ctx_owned = context(root, FxHashSet::default(), &owned_runtime);
        for allowed_rel in [
            "tools/view/index.html",
            "marketing/fonts.html",
            "packages/app/src/web/index.html",
        ] {
            let path = root.join(allowed_rel);
            assert!(
                is_html_candidate(&path, &ctx_owned),
                "expected {allowed_rel} to be a candidate"
            );
        }
    }

    #[test]
    fn workspace_root_html_respects_nearest_workspace_ownership() {
        let root = Path::new("/repo");
        let ws_owned = root.join("packages/lib");
        let ws_site = root.join("packages/site");
        let ws_nested_lib = root.join("packages/site/lib");
        let workspace_roots: FxHashSet<&Path> = [
            ws_owned.as_path(),
            ws_site.as_path(),
            ws_nested_lib.as_path(),
        ]
        .into_iter()
        .collect();
        let runtime = [
            entry(
                root,
                "packages/lib/src/index.ts",
                EntryPointSource::PackageJsonMain,
            ),
            entry(
                root,
                "packages/site/lib/src/index.ts",
                EntryPointSource::PackageJsonMain,
            ),
        ];
        let ctx = context(root, workspace_roots, &runtime);

        assert!(!is_html_candidate(&ws_owned.join("index.html"), &ctx));
        assert!(!is_html_candidate(&ws_nested_lib.join("index.html"), &ctx));
        assert!(
            is_html_candidate(&ws_site.join("index.html"), &ctx),
            "owning entry in child workspace must not suppress parent workspace index.html"
        );
    }
}
