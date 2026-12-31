//! The directory that a bundler reads a `/...` specifier from.
//!
//! A bundler takes its working directory as the root of the application, unless
//! the configuration names another one. Resolution cannot see that directory,
//! so the files around the importer give it.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use dashmap::DashMap;
use rustc_hash::FxBuildHasher;
use serde_json::Value;

use super::types::ResolveContext;
use crate::read_trace::{self, TracedPath};

/// Configuration files that a bundler reads from the root of an application.
const CONFIG_STEMS: &[&str] = &["vite.config", "astro.config", "svelte.config"];
const VITE_PACKAGES: &[&str] = &["vite", "rolldown-vite", "vite-plus"];
const NUXT_CONFIG_STEM: &str = "nuxt.config";
const CONFIG_EXTENSIONS: &[&str] = &["ts", "js", "mjs", "mts", "cjs", "cts"];

/// The manifest fields of a package that a developer runs or installs. A nested
/// `package.json` without them only sets a name or the module type of a
/// directory.
const PACKAGE_FIELDS: &[&str] = &[
    "scripts",
    "dependencies",
    "devDependencies",
    "peerDependencies",
    "optionalDependencies",
];

/// What a directory is to a bundler that runs in it or above it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DirectoryRole {
    /// A directory without a manifest or a bundler configuration file.
    Plain,
    /// A `package.json` without one of [`PACKAGE_FIELDS`].
    Marker,
    /// The bundler can run here.
    Application,
}

/// A framework that changes the directories that a bundler reads, or the files
/// that a script can import from them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Framework {
    /// Nuxt, which reads from the source directory of the project.
    Nuxt,
    /// The Laravel plugin of Vite, which turns the `public` directory off.
    Laravel,
    Astro,
    /// Vite without one of the frameworks above.
    Vite,
    Other,
}

#[derive(Debug, Clone, Copy)]
struct DirectoryMarks {
    role: DirectoryRole,
    framework: Framework,
    /// The directory has an `index.html`.
    has_page: bool,
}

impl DirectoryMarks {
    fn of(dir: &Path) -> Self {
        let has_config = |stem: &str| {
            CONFIG_EXTENSIONS
                .iter()
                .any(|extension| dir.join(format!("{stem}.{extension}")).traced_is_file())
        };
        let has_nuxt_config = has_config(NUXT_CONFIG_STEM);
        let has_page = dir.join("index.html").traced_is_file();
        let manifest_path = dir.join("package.json");
        let manifest: Option<Value> = manifest_path.traced_is_file().then(|| {
            read_trace::read_to_string(&manifest_path)
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or_default()
        });
        let fields: Vec<&Value> = PACKAGE_FIELDS
            .iter()
            .filter_map(|field| manifest.as_ref()?.get(field))
            .collect();
        let depends_on = |package: &str| fields.iter().any(|field| field.get(package).is_some());

        let is_application = has_nuxt_config
            || !fields.is_empty()
            || CONFIG_STEMS.iter().any(|stem| has_config(stem))
            // An Nx application can have a `project.json` as its only manifest.
            || (has_page && (manifest.is_some() || dir.join("project.json").traced_is_file()));
        let role = if is_application {
            DirectoryRole::Application
        } else if manifest.is_some() {
            DirectoryRole::Marker
        } else {
            DirectoryRole::Plain
        };
        let framework = if has_nuxt_config || depends_on("nuxt") {
            Framework::Nuxt
        } else if depends_on("laravel-vite-plugin") {
            Framework::Laravel
        } else if depends_on("astro") || has_config("astro.config") {
            Framework::Astro
        } else if VITE_PACKAGES.iter().any(|package| depends_on(package))
            || has_config("vite.config")
        {
            Framework::Vite
        } else {
            Framework::Other
        };
        Self {
            role,
            framework,
            has_page,
        }
    }
}

/// The alias that Nuxt gives to the source directory of a project.
const NUXT_SOURCE_ALIAS: &str = "~/";

/// An alias that the Nuxt plugin gives to each app and to no layer. A layer
/// can have a `~/` alias of its own, but the app around it is what Vite serves.
const NUXT_APP_ALIAS: &str = "#shared/";

/// The directories that Nuxt can read `/...` from for the project in `dir`.
///
/// The `~/` alias of the Nuxt plugin names the source directory. Without an
/// alias for `dir`, `dir` is a layer, which the project around it builds, or a
/// project with only a `nuxt.config` file.
fn nuxt_source_dirs<'p>(ctx: &'p ResolveContext<'_>, dir: &'p Path) -> Vec<Cow<'p, Path>> {
    let project_wide = ctx
        .path_aliases
        .iter()
        .map(|(prefix, target)| (Cow::Borrowed(ctx.root), prefix, target));
    let is_app_scope = |scope: &str| {
        ctx.scoped_path_aliases
            .iter()
            .any(|alias| alias.prefix == NUXT_APP_ALIAS && alias.scope == scope)
    };
    let scoped = ctx
        .scoped_path_aliases
        .iter()
        .filter(|alias| alias.prefix == NUXT_SOURCE_ALIAS && is_app_scope(&alias.scope))
        .map(|alias| {
            (
                Cow::Owned(ctx.root.join(&alias.scope)),
                &alias.prefix,
                &alias.replacement,
            )
        });
    let nearest = project_wide
        .chain(scoped)
        .filter(|(scope, prefix, _)| *prefix == NUXT_SOURCE_ALIAS && dir.starts_with(scope))
        .max_by_key(|(scope, ..)| scope.components().count());
    match nearest {
        Some((scope, _, target)) if scope == dir => vec![Cow::Owned(ctx.root.join(target))],
        nearest => nearest
            .map(|(_, _, target)| Cow::Owned(ctx.root.join(target)))
            .into_iter()
            .chain([Cow::Owned(dir.join("app")), Cow::Borrowed(dir)])
            .collect(),
    }
}

/// The marks of each directory that an import looked at, so that the imports of
/// one directory read its files once.
#[derive(Debug, Clone, Default)]
pub(super) struct ApplicationDirs(DashMap<PathBuf, DirectoryMarks, FxBuildHasher>);

impl ApplicationDirs {
    fn marks(&self, dir: &Path) -> DirectoryMarks {
        if let Some(marks) = self.0.get(dir) {
            return *marks;
        }
        let marks = DirectoryMarks::of(dir);
        self.0.insert(dir.to_path_buf(), marks);
        marks
    }
}

/// The directories that a bundler can read `/...` from.
pub(super) struct ApplicationRoots<'p> {
    /// The most likely directory goes first.
    pub dirs: Vec<Cow<'p, Path>>,
    /// Whether the bundler gives the files of `public` at `/`.
    pub serves_public: bool,
    pub framework: Framework,
}

/// The application roots of an importer in `source_dir`.
///
/// The first one is the nearest directory with a bundler configuration file, or
/// with a `package.json` that is more than a marker. Nuxt reads from its source
/// directory instead, for each importer of the project. Next come the directories
/// below that have an `index.html`, because the `root` option of a bundler can
/// name one.
///
/// The search stays inside the workspace package of the importer when the
/// project declares workspaces. It never falls back to the repository root,
/// because the build has no such fallback.
pub(super) fn application_roots<'p>(
    ctx: &'p ResolveContext<'_>,
    source_dir: &'p Path,
) -> ApplicationRoots<'p> {
    let boundary = ctx
        .workspace_roots
        .values()
        .copied()
        .filter(|dir| source_dir.starts_with(dir) && declares_workspaces(ctx))
        .max_by_key(|dir| dir.components().count())
        .unwrap_or(ctx.root);
    let candidates: Vec<(&Path, DirectoryMarks)> = source_dir
        .ancestors()
        .take_while(|dir| dir.starts_with(boundary))
        .map(|dir| (dir, ctx.package_manifests.application_dirs.marks(dir)))
        .collect();
    let position = candidates
        .iter()
        .position(|(_, marks)| marks.role == DirectoryRole::Application)
        .or_else(|| {
            candidates
                .iter()
                .position(|(_, marks)| marks.role == DirectoryRole::Marker)
        })
        .or_else(|| candidates.len().checked_sub(1));
    let Some(position) = position else {
        return ApplicationRoots {
            dirs: vec![Cow::Borrowed(boundary)],
            serves_public: true,
            framework: Framework::Other,
        };
    };
    let (root, marks) = candidates[position];
    let below = &candidates[..position];
    let first = if marks.framework == Framework::Nuxt {
        nuxt_source_dirs(ctx, root)
    } else {
        vec![Cow::Borrowed(root)]
    };
    let pages = below.iter().filter(|(_, marks)| marks.has_page);
    ApplicationRoots {
        dirs: first
            .into_iter()
            .chain(pages.map(|(dir, _)| Cow::Borrowed(*dir)))
            .collect(),
        serves_public: marks.framework != Framework::Laravel,
        framework: marks.framework,
    }
}

/// Whether `source_dir` is in an application or a package below `outer`.
pub(super) fn is_in_nested_app(ctx: &ResolveContext<'_>, outer: &Path, source_dir: &Path) -> bool {
    source_dir
        .ancestors()
        .take_while(|dir| *dir != outer && dir.starts_with(outer))
        .any(|dir| ctx.package_manifests.application_dirs.marks(dir).role != DirectoryRole::Plain)
}

fn declares_workspaces(ctx: &ResolveContext<'_>) -> bool {
    let in_manifest = ctx.package_manifests.iter().any(|manifest| {
        manifest.root == ctx.root && !manifest.package_json.workspace_patterns().is_empty()
    });
    in_manifest || ctx.root.join("pnpm-workspace.yaml").traced_is_file()
}
