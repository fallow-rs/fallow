//! The `layout` property in the frontmatter of Markdown and MDX pages.
//!
//! Astro wraps the page in the component that `layout` names. No import names
//! that component, and it can be outside `src/layouts/`.

use std::path::{Path, PathBuf};

use super::super::alias_replacement::resolve_tsconfig_target;
use super::super::config_parser::{is_relative_specifier, lexical_normalize};
use super::super::{PluginResult, project_glob};

const MARKDOWN_PAGES: &str = "src/pages/**/*.{md,mdx}";

const FENCE: &str = "---";

/// Mark the layout component of each Markdown page as used.
pub(super) fn credit_page_layouts(result: &mut PluginResult, root: &Path) {
    if !root.join("src").join("pages").is_dir() {
        return;
    }
    for page in project_glob::expand(root, MARKDOWN_PAGES, root).paths {
        let layout = crate::discover::project_read::read_project_file(root, &page)
            .and_then(|source| frontmatter_layout(&source));
        let Some(path) = layout.and_then(|layout| layout_path(&layout, &page, root)) else {
            continue;
        };
        if !result.setup_files.contains(&path) {
            result.setup_files.push(path);
        }
    }
}

/// The `layout` string in the YAML frontmatter of `source`.
fn frontmatter_layout(source: &str) -> Option<String> {
    let body = source
        .trim_start_matches('\u{feff}')
        .trim_start()
        .strip_prefix(FENCE)?;
    let end = body.find("\n---")?;
    let frontmatter = &body[..end];
    if !frontmatter.contains("layout") {
        return None;
    }
    let document = fallow_config::yaml::parse(frontmatter).ok()?;
    let layout = document.root().get("layout")?.as_str()?;
    (!layout.is_empty()).then(|| layout.to_owned())
}

/// The file that `layout` names: relative to the page, below the project root
/// for a leading slash, or through the `paths` of the tsconfig.
fn layout_path(layout: &str, page: &Path, root: &Path) -> Option<PathBuf> {
    if is_relative_specifier(layout) {
        return Some(lexical_normalize(&page.parent()?.join(layout)));
    }
    if let Some(from_root) = layout.strip_prefix('/') {
        return Some(lexical_normalize(&root.join(from_root)));
    }
    resolve_tsconfig_target(layout, &root.join("src"), root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_layouts_outside_the_layout_directory_are_used_files() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        let write = |path: &str, source: &str| {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
            std::fs::write(path, source).expect("write file");
        };
        write(
            "tsconfig.json",
            r#"{"compilerOptions":{"baseUrl":".","paths":{"@ui/*":["src/ui/*"]}}}"#,
        );
        write("src/ui/Aliased.astro", "<slot />");
        write(
            "src/pages/about.md",
            "---\nlayout: ../ui/Page.astro\n---\n# About\n",
        );
        write(
            "src/pages/a/b.mdx",
            "---\nlayout: '/src/ui/Root.astro'\n---\n",
        );
        write("src/pages/c.md", "---\nlayout: '@ui/Aliased.astro'\n---\n");
        write(
            "src/pages/d.md",
            "# No frontmatter\n\nlayout: ../ui/Other.astro\n",
        );

        let mut result = PluginResult::default();
        credit_page_layouts(&mut result, root);

        let mut files: Vec<String> = result
            .setup_files
            .iter()
            .filter_map(|path| path.file_name()?.to_str().map(str::to_owned))
            .collect();
        files.sort();
        assert_eq!(files, ["Aliased.astro", "Page.astro", "Root.astro"]);
    }
}
