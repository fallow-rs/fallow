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

/// The entries of a Nuxt source directory that also show the source directory in
/// the root of a project.
const NUXT_ENTRIES: &[&str] = &[
    "app.vue",
    "App.vue",
    "assets",
    "layouts",
    "middleware",
    "pages",
    "plugins",
];

/// More entries of the `app` directory of a Nuxt project. A project with its
/// sources in the root can have an `app` directory with only
/// `router.options.ts` or `spa-loading-template.html`.
const NUXT_APP_ENTRIES: &[&str] = &[
    "app.config.ts",
    "app.config.js",
    "components",
    "composables",
    "error.vue",
    "utils",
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

/// A framework that changes the directories that a bundler reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Framework {
    /// Nuxt with its application in the `app` directory.
    NuxtAppDir,
    /// The Laravel plugin of Vite, which turns the `public` directory off.
    Laravel,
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
        let nuxt_version = fields.iter().find_map(|field| field.get("nuxt"));
        let framework = if (has_nuxt_config || nuxt_version.is_some())
            && nuxt_reads_app_dir(dir, nuxt_version.and_then(Value::as_str))
        {
            Framework::NuxtAppDir
        } else if depends_on("laravel-vite-plugin") {
            Framework::Laravel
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

/// Whether the source directory of the Nuxt project in `dir` is its `app`
/// directory.
///
/// Nuxt 4 uses an `app` directory with sources in it, also when the project root
/// has an entry of the application. Nuxt 3 uses the root, unless the project
/// opts in to the layout of Nuxt 4. The entries of the root show that choice.
fn nuxt_reads_app_dir(dir: &Path, version: Option<&str>) -> bool {
    let app_dir = dir.join("app");
    if !app_dir.traced_is_dir() {
        return false;
    }
    let major = version.and_then(|range| {
        let digits = range.trim_start_matches(|c: char| !c.is_ascii_digit());
        digits
            .split(|c: char| !c.is_ascii_digit())
            .next()?
            .parse::<u32>()
            .ok()
    });
    let has_entry =
        |dir: &Path, names: &[&str]| names.iter().any(|name| dir.join(name).traced_exists());
    !has_entry(dir, NUXT_ENTRIES)
        || (major.is_some_and(|major| major >= 4)
            && (has_entry(&app_dir, NUXT_ENTRIES) || has_entry(&app_dir, NUXT_APP_ENTRIES)))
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
}

/// The application roots of an importer in `source_dir`.
///
/// The first one is the nearest directory with a bundler configuration file, or
/// with a `package.json` that is more than a marker. Nuxt can read from its `app`
/// directory instead, for each importer of the project. Next come the directories below that have an
/// `index.html`, because the `root` option of a bundler can name one.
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
        };
    };
    let (root, marks) = candidates[position];
    let below = &candidates[..position];
    let first = if marks.framework == Framework::NuxtAppDir {
        Cow::Owned(root.join("app"))
    } else {
        Cow::Borrowed(root)
    };
    let pages = below.iter().filter(|(_, marks)| marks.has_page);
    ApplicationRoots {
        dirs: std::iter::once(first)
            .chain(pages.map(|(dir, _)| Cow::Borrowed(*dir)))
            .collect(),
        serves_public: marks.framework != Framework::Laravel,
    }
}

fn declares_workspaces(ctx: &ResolveContext<'_>) -> bool {
    let in_manifest = ctx.package_manifests.iter().any(|manifest| {
        manifest.root == ctx.root && !manifest.package_json.workspace_patterns().is_empty()
    });
    in_manifest || ctx.root.join("pnpm-workspace.yaml").traced_is_file()
}
