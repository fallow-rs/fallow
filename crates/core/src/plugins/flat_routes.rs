//! The MDX route modules of the flat route convention.
//!
//! Remix 2 and `flatRoutes()` of React Router load a file directly in the
//! routes directory, and one file of each folder directly in it. This module
//! gives the exact files, so an MDX file that the framework skips stays an
//! unused file.

use std::path::Path;

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use rustc_hash::FxHashSet;

use crate::discover::project_read;

/// The option of both frameworks that excludes files from the convention.
pub(super) const IGNORED_ROUTE_FILES: &str = "ignoredRouteFiles";

/// The glob that both frameworks always ignore.
const HIDDEN_FILES: &str = "**/.*";

/// The names of the route module of a folder, in the order of the frameworks.
const FOLDER_MODULE_STEMS: &[&str] = &["route", "index"];

/// The extensions of a route module, in the order of the frameworks.
const ROUTE_EXTENSIONS: &[&str] = &["js", "jsx", "ts", "tsx", "md", "mdx"];

/// The MDX files that the framework loads from `routes_dir`. The directories
/// and the result are relative to `root`.
///
/// The framework matches `ignored` against a path relative to `app_dir`: the
/// file for a direct route, and the folder for a route folder. The name without
/// its extension is the route ID. Of two files with one ID, such as `help.mdx`
/// and `help.tsx`, the framework loads the first in name order.
pub(super) fn mdx_route_modules(
    root: &Path,
    app_dir: &str,
    routes_dir: &str,
    ignored: &[String],
) -> Vec<String> {
    let ignored = ignored_globs(ignored);
    let Some(entries) = project_read::read_project_dir(root, &root.join(routes_dir)) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    names.sort_unstable();
    let mut route_ids = FxHashSet::default();
    names
        .into_iter()
        .filter_map(|name| {
            let route = format!("{routes_dir}/{name}");
            if ignored.is_match(relative_to(app_dir, &route)) {
                return None;
            }
            let path = root.join(&route);
            let (route_id, module) = if project_read::is_probed_dir(&path) {
                let module = folder_module(&path)?;
                (name, format!("{route}/{module}"))
            } else {
                let stem = Path::new(&name).file_stem()?.to_str()?;
                (stem.to_owned(), route)
            };
            (route_ids.insert(route_id) && is_mdx(&module)).then_some(module)
        })
        .collect()
}

/// The route module of the route folder `folder`. The framework loads one
/// file, so an MDX file next to `route.tsx` is not a route module.
fn folder_module(folder: &Path) -> Option<String> {
    FOLDER_MODULE_STEMS
        .iter()
        .flat_map(|stem| {
            ROUTE_EXTENSIONS
                .iter()
                .map(move |extension| format!("{stem}.{extension}"))
        })
        .find(|name| project_read::is_probed_file(&folder.join(name)))
}

fn is_mdx(name: &str) -> bool {
    Path::new(name)
        .extension()
        .is_some_and(|extension| extension == "mdx")
}

fn ignored_globs(ignored: &[String]) -> GlobSet {
    let mut set = GlobSetBuilder::new();
    for glob in ignored.iter().map(String::as_str).chain([HIDDEN_FILES]) {
        let compiled = fallow_config::extglob::rewrite_exclude(glob).and_then(|glob| {
            GlobBuilder::new(&glob)
                .literal_separator(true)
                .empty_alternates(true)
                .build()
                .ok()
        });
        if let Some(glob) = compiled {
            set.add(glob);
        }
    }
    set.build().unwrap_or_default()
}

/// `path` relative to `base`, with `../` for each segment that only `base` has.
fn relative_to(base: &str, path: &str) -> String {
    let segments = |path: &'_ str| -> Vec<String> {
        path.split('/')
            .filter(|segment| !segment.is_empty())
            .map(str::to_owned)
            .collect()
    };
    let (base, path) = (segments(base), segments(path));
    let shared = base
        .iter()
        .zip(&path)
        .take_while(|(left, right)| left == right)
        .count();
    let mut relative = vec!["..".to_owned(); base.len() - shared];
    relative.extend_from_slice(&path[shared..]);
    relative.join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_files_that_the_framework_loads_are_route_modules() {
        let dir = tempfile::tempdir().expect("temp dir");
        for path in [
            "app/routes/help.mdx",
            "app/routes/.hidden.mdx",
            "app/routes/draft.mdx",
            "app/routes/home.tsx",
            "app/routes/guide.jsx",
            "app/routes/guide.mdx",
            "app/routes/faq/route.tsx",
            "app/routes/faq.mdx",
            "app/routes/empty/note.txt",
            "app/routes/empty.mdx",
            "app/routes/docs/route.mdx",
            "app/routes/docs/note.mdx",
            "app/routes/docs/deep/route.mdx",
            "app/routes/index-only/index.mdx",
            "app/routes/both/route.mdx",
            "app/routes/both/index.mdx",
            "app/routes/script/route.tsx",
            "app/routes/script/route.mdx",
            "app/routes/private/route.mdx",
            "blog/post.mdx",
            "blog/draft.mdx",
        ] {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
            std::fs::write(path, "# Page\n").expect("write file");
        }
        let modules = |routes: &str, ignored: &[&str]| {
            let ignored: Vec<String> = ignored.iter().map(|glob| (*glob).to_owned()).collect();
            mdx_route_modules(dir.path(), "app", routes, &ignored)
        };

        // The glob for `docs/route.mdx` excludes nothing, because the framework
        // matches the folder.
        assert_eq!(
            modules(
                "app/routes",
                &["**/draft.*", "routes/private", "routes/docs/route.mdx"]
            ),
            [
                "app/routes/both/route.mdx",
                "app/routes/docs/route.mdx",
                "app/routes/empty.mdx",
                "app/routes/help.mdx",
                "app/routes/index-only/index.mdx",
            ]
        );
        assert_eq!(modules("blog", &["../blog/draft.mdx"]), ["blog/post.mdx"]);
    }
}
