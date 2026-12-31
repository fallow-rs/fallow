//! Directories that a framework or a tool serves at a URL path, such as the
//! Storybook `staticDirs`.

use std::path::{Path, PathBuf};

use super::root_relative::{nearest_package_dir, resolve_existing_file};
use super::types::{ResolveContext, ResolveResult};
use super::url_suffix::strip_url_suffix;

/// Only an HTML document names assets by URL path, so only one can resolve
/// through a mount.
fn serves_static_dir_mounts(from_file: &Path) -> bool {
    from_file.extension().and_then(|ext| ext.to_str()) == Some("html")
}

/// Storybook serves its `staticDirs` for its own preview documents, so a mount
/// it declared answers only for those.
fn is_storybook_preview_html(from_file: &Path) -> bool {
    matches!(
        from_file.file_name().and_then(|name| name.to_str()),
        Some("preview-head.html" | "preview-body.html")
    ) && from_file
        .parent()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        == Some(".storybook")
}

pub(super) fn static_mount_url_path(specifier: &str) -> Option<String> {
    let lookup = strip_url_suffix(specifier);
    if lookup.starts_with("../") {
        return None;
    }
    if lookup.starts_with('/') {
        return Some(lookup.to_string());
    }
    lookup
        .strip_prefix("./")
        .map(|rest| format!("/{rest}"))
        .or_else(|| (!lookup.starts_with('.')).then(|| format!("/{lookup}")))
}

fn static_dir_relative_path<'a>(url_path: &'a str, mount: &str) -> Option<&'a str> {
    if mount == "/" {
        return url_path.strip_prefix('/');
    }
    if url_path == mount {
        return Some("");
    }
    url_path
        .strip_prefix(mount)
        .and_then(|rest| rest.strip_prefix('/'))
}

pub(super) fn is_safe_static_dir_relative_path(relative: &str) -> bool {
    !Path::new(relative).components().any(|component| {
        matches!(
            component,
            std::path::Component::ParentDir
                | std::path::Component::RootDir
                | std::path::Component::Prefix(_)
        )
    })
}

/// Resolve through a directory served at a URL mount, preferring the longest
/// matching mount. A directory is not a match, so `#name`, which has an empty
/// URL path, stays a package import. Neither list holds anything unless
/// something declared a mount, so this never guesses at a directory name.
pub(super) fn resolve_through_mounts<'m>(
    ctx: &ResolveContext<'_>,
    mounts: impl IntoIterator<Item = &'m (PathBuf, String)>,
    url_path: &str,
) -> Option<ResolveResult> {
    mounts
        .into_iter()
        .filter_map(|(from_dir, mount)| {
            let relative = static_dir_relative_path(url_path, mount)?;
            if !is_safe_static_dir_relative_path(relative) {
                return None;
            }
            Some((mount.len(), from_dir.join(relative)))
        })
        .max_by_key(|(mount_len, _)| *mount_len)
        .and_then(|(_, path)| resolve_existing_file(ctx, &path))
}

/// Resolve through the framework directories that the app in `app_dir` serves.
/// Each app of a project can serve its own directory at `/`. The served
/// directory can hold a `package.json`, so the search for its app starts above
/// it.
pub(super) fn resolve_through_app_mounts(
    ctx: &ResolveContext<'_>,
    app_dir: &Path,
    url_path: &str,
) -> Option<ResolveResult> {
    let mounts = ctx.framework_static_dir_mappings.iter().filter(|(dir, _)| {
        let owner = dir
            .parent()
            .and_then(|parent| nearest_package_dir(ctx.root, parent));
        owner.unwrap_or(ctx.root) == app_dir
    });
    resolve_through_mounts(ctx, mounts, url_path)
}

/// Resolve a root-absolute reference in an HTML document through a declared
/// mount. The two lists differ in reach, not in mechanism: a framework
/// convention describes how the whole project is served, so any HTML document
/// reaches it, while a tool's config describes how that tool serves its own
/// documents, so it stays scoped to them. Merging the two would let a
/// Storybook `staticDirs` entry answer for an application's own entry HTML.
pub(super) fn try_static_dir_mapping(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
) -> Option<ResolveResult> {
    if !serves_static_dir_mounts(from_file) {
        return None;
    }
    let url_path = static_mount_url_path(specifier)?;
    let app_dir = from_file
        .parent()
        .and_then(|dir| nearest_package_dir(ctx.root, dir))
        .unwrap_or(ctx.root);
    resolve_through_app_mounts(ctx, app_dir, &url_path)
        .or_else(|| resolve_through_mounts(ctx, ctx.framework_static_dir_mappings, &url_path))
        .or_else(|| {
            is_storybook_preview_html(from_file)
                .then(|| resolve_through_mounts(ctx, ctx.static_dir_mappings, &url_path))
                .flatten()
        })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{
        is_safe_static_dir_relative_path, serves_static_dir_mounts, static_dir_relative_path,
        static_mount_url_path,
    };

    #[test]
    fn static_dir_relative_path_safety_rejects_escape_paths() {
        assert!(is_safe_static_dir_relative_path("js/app.js"));
        assert!(is_safe_static_dir_relative_path("style/index.css"));
        assert!(!is_safe_static_dir_relative_path("../secret.js"));
        assert!(!is_safe_static_dir_relative_path("/absolute.js"));
    }

    #[cfg(windows)]
    #[test]
    fn static_dir_relative_path_safety_rejects_windows_prefix() {
        assert!(!is_safe_static_dir_relative_path("C:/secret.js"));
    }

    #[test]
    fn static_mount_url_path_root_relative_returns_unchanged() {
        assert_eq!(
            static_mount_url_path("/js/app.js"),
            Some("/js/app.js".to_string())
        );
    }

    #[test]
    fn static_mount_url_path_dot_slash_prepends_root() {
        assert_eq!(
            static_mount_url_path("./icons/logo.svg"),
            Some("/icons/logo.svg".to_string())
        );
    }

    #[test]
    fn static_mount_url_path_bare_prepends_root() {
        assert_eq!(
            static_mount_url_path("fonts/inter.woff2"),
            Some("/fonts/inter.woff2".to_string())
        );
    }

    #[test]
    fn static_mount_url_path_parent_relative_returns_none() {
        assert_eq!(static_mount_url_path("../escape.js"), None);
    }

    #[test]
    fn static_mount_url_path_strips_query_before_prefix() {
        assert_eq!(
            static_mount_url_path("/js/app.js?v=1"),
            Some("/js/app.js".to_string())
        );
    }

    #[test]
    fn static_dir_relative_path_root_mount_strips_leading_slash() {
        assert_eq!(
            static_dir_relative_path("/icons/logo.svg", "/"),
            Some("icons/logo.svg")
        );
    }

    #[test]
    fn static_dir_relative_path_exact_mount_returns_empty() {
        assert_eq!(static_dir_relative_path("/assets", "/assets"), Some(""));
    }

    #[test]
    fn static_dir_relative_path_subdirectory_strips_mount_and_slash() {
        assert_eq!(
            static_dir_relative_path("/assets/logo.png", "/assets"),
            Some("logo.png")
        );
    }

    #[test]
    fn static_dir_relative_path_non_matching_mount_returns_none() {
        assert_eq!(static_dir_relative_path("/other/file.js", "/assets"), None);
    }

    #[test]
    fn serves_static_dir_mounts_accepts_any_html_document() {
        for path in [
            ".storybook/preview-head.html",
            "src/app.html",
            "public/index.html",
        ] {
            assert!(serves_static_dir_mounts(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn serves_static_dir_mounts_rejects_non_html_importers() {
        for path in ["src/main.ts", "src/App.svelte", "styles/app.css"] {
            assert!(!serves_static_dir_mounts(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn static_dir_relative_path_prefix_collision_does_not_match() {
        assert_eq!(
            static_dir_relative_path("/assetsExtra/file.js", "/assets"),
            None
        );
    }
}
