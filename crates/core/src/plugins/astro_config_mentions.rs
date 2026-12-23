//! Pages and layouts that the Astro config names without an import.
//!
//! An integration can name a file that Astro does not route:
//! `vue({ appEntrypoint: "/src/pages/_app" })` or
//! `injectRoute({ entrypoint: "./src/pages/_lab/index.astro" })`. A remark
//! plugin can set the layout of each Markdown file with
//! `file.data.astro.frontmatter.layout = ...`. The path is often computed, so
//! this module only tells whether such a name is possible. The plugin then
//! keeps the whole directory.

use rustc_hash::FxHashSet;

use super::super::config_parser::{ParsedConfigAst, is_relative_specifier, resolve_sibling_module};

/// The maximum number of modules that one config can load. Above this number,
/// each name is possible.
const MAX_MODULES: usize = 64;

const MODULE_EXTENSIONS: &[&str] = &["js", "ts", "mjs", "mts", "cjs", "cts"];

/// The directories that the config or a local module below it can name.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct ConfigMentions {
    pub(super) pages: bool,
    pub(super) layouts: bool,
}

impl ConfigMentions {
    /// Read the text of the config and of each local module that it loads.
    pub(super) fn read(ast: &ParsedConfigAst<'_, '_>) -> Self {
        let mut mentions = Self::default();
        let mut visited = FxHashSet::default();
        let mut pending = vec![(ast.path.to_path_buf(), ast.source.to_owned())];
        while let Some((path, source)) = pending.pop() {
            if !visited.insert(path.clone()) {
                continue;
            }
            if visited.len() > MAX_MODULES {
                return Self {
                    pages: true,
                    layouts: true,
                };
            }
            mentions.pages |= names_directory(&source, "pages");
            mentions.layouts |= names_directory(&source, "layouts")
                || (source.contains("frontmatter") && source.contains("layout"));
            pending.extend(
                module_specifiers(&source)
                    .filter_map(|specifier| resolve_sibling_module(&path, specifier)),
            );
        }
        mentions
    }
}

/// Whether `source` has `name` as a path segment: before a slash, or as the
/// end of a string, as in `join("src", "pages", file)`.
fn names_directory(source: &str, name: &str) -> bool {
    source
        .match_indices(name)
        .any(|(start, _)| source[start + name.len()..].starts_with(['/', '"', '\'', '`']))
}

/// The relative paths of script modules in the string literals of `source`.
fn module_specifiers(source: &str) -> impl Iterator<Item = &str> {
    source
        .split(['"', '\'', '`'])
        .filter(|text| is_relative_specifier(text) && !text.contains(['\n', '$']))
        .filter(|text| {
            let name = text.rsplit('/').next().unwrap_or(text);
            name.rsplit_once('.')
                .is_none_or(|(_, extension)| MODULE_EXTENSIONS.contains(&extension))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A missed mention reports a file that Astro loads as unused.
    #[test]
    fn a_page_or_layout_name_in_a_module_of_the_config_counts() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir_all(dir.path().join("plugins")).expect("create dir");
        for (path, source) in [
            (
                "plugins/index.mjs",
                "export { layout } from './layout.mjs';",
            ),
            (
                "plugins/layout.mjs",
                "export const layout = () => (_, file) => {
                    file.data.astro.frontmatter.layout ??= defaultLayout;
                };",
            ),
        ] {
            std::fs::write(dir.path().join(path), source).expect("write module");
        }
        let config = dir.path().join("astro.config.mjs");
        for (source, pages, layouts) in [
            (
                "export default { site: 'https://example.com' };",
                false,
                false,
            ),
            (
                "export default { integrations: [vue({ appEntrypoint: '/src/pages/_app' })] };",
                true,
                false,
            ),
            (
                "const page = join('src', 'pages', name); export default {};",
                true,
                false,
            ),
            (
                "export default { x: './src/layouts/Main.astro' };",
                false,
                true,
            ),
            (
                "import { layout } from './plugins/index.mjs'; export default {};",
                false,
                true,
            ),
        ] {
            let mentions = ParsedConfigAst::with(source, &config, |ast| ConfigMentions::read(ast));
            assert_eq!(mentions, ConfigMentions { pages, layouts }, "{source}");
        }
    }
}
