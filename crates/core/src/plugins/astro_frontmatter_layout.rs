//! The `layout` property in the frontmatter of Markdown and MDX files.
//!
//! Astro wraps the file in the component that `layout` names. No import names
//! that component, and it can be outside `src/layouts/`. A page always has this
//! behavior. A file outside `src/pages/` has it when a module imports the file,
//! and an MDX entry of a content collection has it too.

use std::path::{Path, PathBuf};

use super::super::alias_replacement::resolve_tsconfig_target;
use super::super::config_parser::{is_relative_specifier, lexical_normalize};
use super::super::{PathRule, PluginResult, project_glob};

/// The Markdown files of an Astro directory.
const MARKDOWN_FILES: &str = "**/*.{md,mdx}";

/// The maximum number of entries that [`may_hold_markdown`] reads.
const MARKDOWN_PROBE_ENTRIES: usize = 1_000;

const FENCE: &str = "---";

/// Mark the layout component of each Markdown file as used. `src` is the
/// source directory relative to `root`. Without a layout directory, only the
/// pages count, so the Markdown of a large content directory stays unread.
pub(super) fn credit_layouts(result: &mut PluginResult, src: &str, root: &Path) {
    let src_dir = root.join(src);
    let has_layouts = src_dir.join("layouts").is_dir();
    let base = if has_layouts {
        src_dir.clone()
    } else {
        src_dir.join("pages")
    };
    if !base.is_dir() || !(src_dir.is_symlink() || may_hold_markdown(base.clone())) {
        return;
    }
    let files = project_glob::expand(&base, MARKDOWN_FILES, root);
    if files.truncated && has_layouts {
        push_layout_directory(result, src);
    }
    for page in files.paths {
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

/// Keep each layout, because the Markdown files that can name one are not all
/// known.
fn push_layout_directory(result: &mut PluginResult, src: &str) {
    let mut rule = PathRule::new(fallow_config::glob_validation::literal_dir_glob(
        src,
        "layouts/**/*.astro",
    ));
    rule.parent_relative = rule.pattern.starts_with("../");
    rule.package_relative = !rule.parent_relative;
    result.entry_patterns.push(rule);
}

/// Whether the glob expansion of [`MARKDOWN_FILES`] can find a page.
///
/// The expansion compiles a glob and loads the ignore rules above the pages
/// for each workspace, and most Astro packages of a monorepo have no Markdown
/// page. This probe only lists directories. It never follows a symlink, so it
/// reads nothing outside the project root. A symlink, a read error or a large
/// directory gives `true`, and the expansion then decides.
fn may_hold_markdown(pages: PathBuf) -> bool {
    if pages.is_symlink() {
        return true;
    }
    let mut visited = 0;
    let mut pending = vec![pages];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return true;
        };
        for entry in entries {
            let Ok((entry, kind)) = entry.and_then(|entry| {
                let kind = entry.file_type()?;
                Ok((entry, kind))
            }) else {
                return true;
            };
            visited += 1;
            let name = entry.file_name();
            let name = name.as_encoded_bytes();
            if visited > MARKDOWN_PROBE_ENTRIES
                || kind.is_symlink()
                || name.ends_with(b".md")
                || name.ends_with(b".mdx")
            {
                return true;
            }
            if kind.is_dir() {
                pending.push(entry.path());
            }
        }
    }
    false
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
        credit_layouts(&mut result, "src", root);

        let mut files: Vec<String> = result
            .setup_files
            .iter()
            .filter_map(|path| path.file_name()?.to_str().map(str::to_owned))
            .collect();
        files.sort();
        assert_eq!(files, ["Aliased.astro", "Page.astro", "Root.astro"]);
    }

    /// The probe must not hide a page that the expansion finds, so each case
    /// that it does not read to the end goes to the expansion.
    #[test]
    fn the_markdown_probe_gives_false_only_for_pages_without_markdown() {
        let dir = tempfile::tempdir().expect("temp dir");
        let pages = |name: &str, files: &[&str]| {
            let pages = dir.path().join(name);
            for file in files {
                let path = pages.join(file);
                std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
                std::fs::write(path, "").expect("write file");
            }
            pages
        };
        let plain = pages("plain", &["index.astro", "a/b/api.ts", "readme.mdoc"]);
        assert!(!may_hold_markdown(plain));
        assert!(may_hold_markdown(pages("md", &["index.astro", "a/b/c.md"])));
        assert!(may_hold_markdown(pages("mdx", &["a/b/c.mdx"])));
        let names: Vec<String> = (0..=MARKDOWN_PROBE_ENTRIES)
            .map(|index| format!("{index}.ts"))
            .collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        assert!(!may_hold_markdown(pages("full", &names[1..])));
        assert!(may_hold_markdown(pages("over", &names)));
        #[cfg(unix)]
        {
            let linked = pages("linked", &["index.astro"]);
            std::os::unix::fs::symlink(dir.path().join("md"), linked.join("docs"))
                .expect("create symlink");
            assert!(may_hold_markdown(linked));
            let link = dir.path().join("link");
            std::os::unix::fs::symlink(dir.path().join("plain"), &link).expect("create symlink");
            assert!(may_hold_markdown(link));
        }
    }
}
