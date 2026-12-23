//! What an `@import` path names: the tool that loads the file, and the files that
//! a path with a variable can mean.

use std::path::Path;

use fallow_types::extract::StyleImport;

use crate::css_imports::{has_style_extension, normalize_css_import_path};
use crate::import_rule::ImportPath;
use crate::visitor::escape_glob_literal;

/// The target of an `@import`.
#[derive(Debug, PartialEq, Eq)]
pub enum ImportTarget {
    /// The path names one file. The kind names the tool that loads it.
    File(StyleImport),
    /// The path has a variable. The stylesheet or the build configuration can set
    /// it, so the glob gives the possible files, and a missing file is unknown.
    Pattern(String),
    /// The path names no known file, or a file that is not a stylesheet.
    Unknown,
}

impl ImportTarget {
    /// Classify the `path` with the source `text` in a stylesheet of `syntax`.
    pub fn new(syntax: StyleImport, path: &ImportPath<'_>, text: &str) -> Self {
        let (loader, variable) = match syntax {
            StyleImport::Less => {
                if path.has_option("inline") && has_other_extension(text) {
                    return Self::Unknown;
                }
                (less_loader(path, text), "@{")
            }
            // Sass fills in a `url()` only. It rejects another path with a variable.
            StyleImport::Sass if path.is_url => (StyleImport::Css, "#{"),
            StyleImport::Sass if path.has_condition || names_css_file(text) => {
                return Self::File(StyleImport::Css);
            }
            syntax => return Self::File(syntax),
        };
        if text.contains(variable) {
            return possible_files(text, variable, loader).map_or(Self::Unknown, Self::Pattern);
        }
        Self::File(loader)
    }
}

/// The tool that loads an `@import` of a Less stylesheet.
///
/// Less leaves an import for the CSS step of the bundler when the path ends in
/// `.css`, unless an option decides. `inline` always loads the file. A missing
/// file is not an error only when Less loads it.
fn less_loader(path: &ImportPath<'_>, text: &str) -> StyleImport {
    // Less does not read a rule without a space before the quote.
    let is_plain_css = path.is_compact
        || (!path.has_option("inline")
            && !path.has_option("less")
            && (path.has_option("css") || names_css_file(text)));
    if !is_plain_css {
        return if path.has_option("optional") {
            StyleImport::LessOptional
        } else {
            StyleImport::Less
        };
    }
    // Less writes `"./kit.css"` as `"kit.css"`, which can also name a package.
    if text.starts_with("./") && !path.is_url && !path.is_compact {
        StyleImport::CssName
    } else {
        StyleImport::Css
    }
}

fn has_other_extension(path: &str) -> bool {
    Path::new(path).extension().is_some() && !has_style_extension(path)
}

fn names_css_file(path: &str) -> bool {
    let file = path.split(['?', '#']).next().unwrap_or(path);
    Path::new(file).extension().is_some_and(|ext| ext == "css")
}

/// The glob of the files that `path` can name, relative to the stylesheet or, with
/// a leading `/`, to the root of the application. Each variable matches any text.
///
/// Returns `None` for a path of a package or a URL, and for a path without a
/// literal name. `@{file}.less` would match every stylesheet of the directory.
fn possible_files(path: &str, variable: &str, loader: StyleImport) -> Option<String> {
    let path = if path.starts_with(variable) {
        format!("./{path}")
    } else {
        normalize_css_import_path(path.to_owned(), true)
    };
    if !path.starts_with(['.', '/']) {
        return None;
    }
    let mut glob = String::new();
    let mut literal = String::new();
    let mut rest = path.as_str();
    while let Some((before, name)) = rest.split_once(variable) {
        literal.push_str(before);
        glob.push_str(&escape_glob_literal(before));
        glob.push('*');
        rest = name.split_once('}')?.1;
    }
    literal.push_str(rest);
    glob.push_str(&escape_glob_literal(rest));

    let name = if has_style_extension(&path) {
        literal.rsplit_once('.')?.0
    } else {
        glob.push_str(match loader {
            StyleImport::Css | StyleImport::CssName => ".css",
            _ => LESS_EXTENSIONS,
        });
        literal.as_str()
    };
    name.contains(char::is_alphanumeric).then_some(glob)
}

/// The extensions that Less appends. The resolver keeps a `.css` file only when no
/// `.less` file has the same name.
const LESS_EXTENSIONS: &str = "{.less,.css}";

#[cfg(test)]
mod tests {
    use fallow_types::extract::StyleImport::{self, Css, CssName, Less, LessOptional, Sass};

    use super::ImportTarget::{self, File, Pattern, Unknown};
    use crate::import_rule::import_paths;

    /// The results of real builds, see the PR of issue #7332.
    #[test]
    fn the_rule_names_the_tool_that_loads_the_file() {
        let pattern = |glob: &str| Pattern(glob.to_owned());
        for (syntax, rule, expected) in [
            (Css, r#""a""#, File(Css)),
            (Sass, r#""a""#, File(Sass)),
            (Sass, r#""./a.css""#, File(Css)),
            (Sass, r#""a" screen"#, File(Css)),
            (Sass, "url(a)", File(Css)),
            (Sass, "url('#{$t}/a')", pattern("./*/a.css")),
            (Less, r#""mixins""#, File(Less)),
            (Less, r#""a" screen"#, File(Less)),
            (Less, "url(a)", File(Less)),
            (Less, r#"(reference) "./a.less""#, File(Less)),
            (Less, r#"(inline) "a.css""#, File(Less)),
            (Less, r#"(css, inline) "a""#, File(Less)),
            // `inline` can load any file, also one that is not a stylesheet.
            (Less, r#"(inline) "notes.txt""#, Unknown),
            (Less, r#"(less, optional) "a.css""#, File(LessOptional)),
            (Less, r#"( Optional ) "@acme/a""#, File(LessOptional)),
            // Less leaves these for the CSS step of the bundler.
            (Less, r#"(css) "a""#, File(Css)),
            (Less, r#"(css) "./a""#, File(CssName)),
            (Less, r#"(css) url("./a")"#, File(Css)),
            (Less, r#"(optional) "/a.css?v=1""#, File(Css)),
            (Less, r#"(optional, css) "a""#, File(Css)),
            (
                Less,
                r#""[a]/@{theme}/vars.less""#,
                pattern("./[[]a[]]/*/vars.less"),
            ),
            (Less, r#""../@{a}/x-@{b}""#, pattern("../*/x-*{.less,.css}")),
            (Less, r#"(css) "@{a}/x""#, pattern("./*/x.css")),
            (Less, r#""/@{a}/x.css""#, pattern("/*/x.css")),
            // Nothing in the path limits the match.
            (Less, r#""@{file}.less""#, Unknown),
            (Less, r#""@{file}""#, Unknown),
        ] {
            assert_target(syntax, &format!("@import {rule};"), &expected);
        }
        assert_target(Less, r#"@import"./a";"#, &File(Css));
    }

    fn assert_target(syntax: StyleImport, source: &str, expected: &ImportTarget) {
        let paths = import_paths(source, "@import".len(), syntax);
        let [path] = paths.as_slice() else {
            panic!("{source}: {paths:?}");
        };
        let target = ImportTarget::new(syntax, path, &source[path.range.clone()]);
        assert_eq!(&target, expected, "{source}");
    }
}
