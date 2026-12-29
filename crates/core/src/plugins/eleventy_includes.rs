//! Files and packages that Eleventy templates include.
//!
//! A Nunjucks or Liquid template can paste a file into the page with
//! `{% include "path" %}`, for example a stylesheet into a `<style>` element.
//! No module imports such a file, so the plugin reads the include tags of
//! each `.njk` and `.liquid` file in the input and includes directories.
//!
//! Eleventy 3 looks up an include path in these directories, in order:
//!
//! - Nunjucks: the includes directory, then the working directory, which is
//!   the project root. A `./` or `../` path is relative to the template.
//! - Liquid: the includes directory, then the input directory. A `./` or
//!   `../` path is relative to the template first, then to these
//!   directories.
//!
//! The first file that exists wins. A file in `node_modules` credits its
//! package, and another file becomes an entry point. When no candidate
//! exists, for example because the dependencies are not installed, the
//! first candidate in `node_modules` credits its package.
//!
//! A page that `.eleventyignore` names, or whose format is not in the
//! static template formats, is not rendered, so the plugin skips it. A file
//! in the includes directory can be a layout of any page, so the plugin
//! reads it always.
//!
//! The plugin reads only a quoted path. A path that the template builds from
//! a variable stays unread. Both paths of an inline `if ... else` count. Text
//! in a comment, in an output expression, or in a `raw`, `verbatim` or
//! `comment` block is not a tag, so the plugin skips it.

use std::path::{Path, PathBuf};

use crate::discover::project_read;

use super::{PluginResult, config_parser};

/// A limit on the templates that the plugin reads, to keep the work bounded
/// in a large repository.
const MAX_TEMPLATES: usize = 10_000;

/// A limit on the directory entries that the walk visits.
const MAX_WALK_ENTRIES: usize = 200_000;

const IGNORE_FILE: &str = ".eleventyignore";

/// The root-relative directories that Eleventy reads templates from.
pub(super) struct TemplateDirs<'a> {
    pub input: &'a Path,
    /// `None` when the includes directory is outside the project.
    pub includes: Option<&'a Path>,
    /// The static template formats, or `None` for the default formats.
    pub formats: Option<&'a [String]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Engine {
    Nunjucks,
    Liquid,
}

impl Engine {
    fn of(path: &Path) -> Option<Self> {
        match path.extension()?.to_str()? {
            "njk" => Some(Self::Nunjucks),
            "liquid" => Some(Self::Liquid),
            _ => None,
        }
    }

    const fn format(self) -> &'static str {
        match self {
            Self::Nunjucks => "njk",
            Self::Liquid => "liquid",
        }
    }
}

/// Credit the files and packages that the templates include. The templates
/// are the files below the input directory and below the includes directory.
pub(super) fn credit_template_includes(
    result: &mut PluginResult,
    root: &Path,
    dirs: &TemplateDirs<'_>,
) {
    let ignored = ignored_pages(root, dirs.input);
    let mut templates = template_files(root, &root.join(dirs.input));
    if let Some(includes) = dirs.includes
        && !includes.starts_with(dirs.input)
    {
        templates.extend(template_files(root, &root.join(includes)));
    }
    for template in templates {
        let Some(engine) = Engine::of(&template) else {
            continue;
        };
        let Some(relative) = template.strip_prefix(root).ok() else {
            continue;
        };
        let is_layout = dirs
            .includes
            .is_some_and(|includes| relative.starts_with(includes));
        if !is_layout
            && (ignored.is_match(relative)
                || dirs
                    .formats
                    .is_some_and(|formats| !formats.iter().any(|f| f == engine.format())))
        {
            continue;
        }
        let Some(source) = project_read::read_project_file(root, &template) else {
            continue;
        };
        let template_dir = relative.parent().unwrap_or_else(|| Path::new(""));
        for path in include_paths(&source, engine) {
            credit_include(result, root, dirs, engine, template_dir, path);
        }
    }
}

/// The pages that `.eleventyignore` in the root or in the input directory
/// names. A line names a glob or a directory, relative to the directory of
/// its file.
fn ignored_pages(root: &Path, input: &Path) -> globset::GlobSet {
    let mut builder = globset::GlobSetBuilder::new();
    let mut dirs = vec![PathBuf::new()];
    if !input.as_os_str().is_empty() {
        dirs.push(input.to_path_buf());
    }
    for dir in dirs {
        let Some(text) = project_read::read_project_file(root, &root.join(&dir).join(IGNORE_FILE))
        else {
            continue;
        };
        for line in text.lines().map(str::trim) {
            if line.is_empty() || line.starts_with(['#', '!']) {
                continue;
            }
            let Some(relative) = super::eleventy::root_relative(
                root,
                &dir.join(line.trim_start_matches("./").trim_end_matches('/')),
            ) else {
                continue;
            };
            let pattern = config_parser::path_to_config_string(&relative);
            for glob in [pattern.clone(), format!("{pattern}/**")] {
                if let Ok(glob) = fallow_config::compile_path_glob(&glob) {
                    builder.add(glob);
                }
            }
        }
    }
    builder
        .build()
        .unwrap_or_else(|_| globset::GlobSet::empty())
}

/// The `.njk` and `.liquid` files below `dir`, outside `node_modules` and
/// hidden directories, in a stable order. A `dir` that resolves outside the
/// read scope of `root`, for example through a symlink, gives no files. The
/// walk does not follow a symlink below `dir`.
fn template_files(root: &Path, dir: &Path) -> Vec<PathBuf> {
    if !project_read::is_probed_dir(dir) || !project_read::is_inside_scope(root, dir) {
        return Vec::new();
    }
    project_read::record_traced_walk_dir(dir);
    let walker = fallow_config::source_walk_builder(dir, |entry| {
        let is_dir = entry.file_type().is_some_and(|t| t.is_dir());
        let allowed = entry.depth() == 0
            || !entry
                .file_name()
                .to_str()
                .is_some_and(|name| name == "node_modules" || (name.starts_with('.') && is_dir));
        if is_dir && allowed {
            project_read::record_traced_walk_dir(entry.path());
        }
        allowed
    })
    .build();
    let mut templates: Vec<_> = walker
        .take(MAX_WALK_ENTRIES)
        .flatten()
        .filter(|entry| entry.file_type().is_some_and(|t| !t.is_dir()))
        .map(ignore::DirEntry::into_path)
        .filter(|path| Engine::of(path).is_some())
        .collect();
    templates.sort();
    templates.truncate(MAX_TEMPLATES);
    templates
}

/// Credit the package or the file that one include path names.
fn credit_include(
    result: &mut PluginResult,
    root: &Path,
    dirs: &TemplateDirs<'_>,
    engine: Engine,
    template_dir: &Path,
    path: &str,
) {
    let path = Path::new(path);
    let is_relative = path.starts_with(".") || path.starts_with("..");
    let mut bases: Vec<&Path> = Vec::with_capacity(3);
    if is_relative {
        bases.push(template_dir);
    }
    if !is_relative || engine == Engine::Liquid {
        bases.extend(dirs.includes);
        bases.push(match engine {
            Engine::Nunjucks => Path::new(""),
            Engine::Liquid => dirs.input,
        });
    }
    let candidates: Vec<PathBuf> = bases
        .iter()
        .filter_map(|base| super::eleventy::root_relative(root, &base.join(path)))
        .filter(|candidate| !candidate.as_os_str().is_empty())
        .collect();
    let found = candidates
        .iter()
        .find(|candidate| project_read::is_probed_file(&root.join(candidate)));
    if let Some(found) = found {
        if let Some(package) = super::eleventy::node_modules_package(found) {
            result.referenced_dependencies.push(package);
        } else {
            result.push_entry_pattern(globset::escape(&config_parser::path_to_config_string(
                found,
            )));
        }
    } else if let Some(package) = candidates
        .iter()
        .find_map(|candidate| super::eleventy::node_modules_package(candidate))
    {
        result.referenced_dependencies.push(package);
    }
}

/// The static paths of the `include` tags in a template.
fn include_paths(source: &str, engine: Engine) -> Vec<&str> {
    let mut paths = Vec::new();
    let mut rest = source;
    while let Some((body, after)) = next_tag(rest, engine) {
        rest = after;
        let (name, arguments) = split_tag(body);
        if let Some(block) = text_block(name, engine) {
            let Some(end) = text_block_end(rest, block, engine) else {
                break;
            };
            rest = &rest[end..];
        } else if name == "liquid" && engine == Engine::Liquid {
            for line in arguments.lines() {
                paths.extend(include_tag_paths(split_tag(line), engine));
            }
        } else {
            paths.extend(include_tag_paths((name, arguments), engine));
        }
    }
    paths
}

/// The paths of one tag when it is an `include` tag.
fn include_tag_paths<'a>((name, arguments): (&str, &'a str), engine: Engine) -> Vec<&'a str> {
    if name == "include" {
        static_paths(arguments, engine)
    } else {
        Vec::new()
    }
}

/// The body of the next `{% %}` tag in `text` and the text after it. The
/// scan skips output expressions and Nunjucks comments. `None` at the end
/// of the text or at a tag that does not close.
fn next_tag(text: &str, engine: Engine) -> Option<(&str, &str)> {
    let mut rest = text;
    loop {
        let after = &rest[rest.find('{')? + 1..];
        let skipped = if let Some(output) = after.strip_prefix('{') {
            Some((output, "}}"))
        } else if engine == Engine::Nunjucks {
            after.strip_prefix('#').map(|comment| (comment, "#}"))
        } else {
            None
        };
        if let Some((inner, close)) = skipped {
            rest = &inner[inner.find(close)? + close.len()..];
        } else if let Some(tag) = after.strip_prefix('%') {
            let close = tag.find("%}")?;
            return Some((&tag[..close], &tag[close + 2..]));
        } else {
            rest = after;
        }
    }
}

/// The name and the arguments of a tag body, without whitespace control.
fn split_tag(body: &str) -> (&str, &str) {
    let body = body.trim_matches(['-', '~']).trim();
    body.split_once(char::is_whitespace).unwrap_or((body, ""))
}

/// The tags whose content is text up to the closing tag.
fn text_block(name: &str, engine: Engine) -> Option<&'static str> {
    match (name, engine) {
        ("raw", _) => Some("raw"),
        ("verbatim", Engine::Nunjucks) => Some("verbatim"),
        ("comment", Engine::Liquid) => Some("comment"),
        _ => None,
    }
}

/// The offset in `text` after the tag that closes the `block` text block.
/// Only a complete `{% endblock %}` tag closes it. A Nunjucks block of the
/// same name inside it nests.
fn text_block_end(text: &str, block: &str, engine: Engine) -> Option<usize> {
    let mut depth = 1_usize;
    let mut offset = 0;
    while let Some(open) = text[offset..].find("{%") {
        let start = offset + open + 2;
        offset = start;
        let close = text[start..].find("%}")?;
        let (name, arguments) = split_tag(&text[start..start + close]);
        if !arguments.is_empty() || name.contains(['{', '%']) {
            continue;
        }
        if name.strip_prefix("end") == Some(block) {
            depth -= 1;
            if depth == 0 {
                return Some(start + close + 2);
            }
        } else if name == block && engine == Engine::Nunjucks {
            depth += 1;
        }
    }
    None
}

/// The quoted paths of the `include` arguments. Nunjucks reads both paths
/// of `"a" if test else "b"`. No path when an operator after the string
/// builds the path from more values, as in `"css/" + name`.
fn static_paths(arguments: &str, engine: Engine) -> Vec<&str> {
    let Some((path, after)) = quoted(arguments) else {
        return Vec::new();
    };
    if engine == Engine::Nunjucks
        && let Some(test) = after.strip_prefix("if")
        && test.starts_with(char::is_whitespace)
    {
        let other = test
            .split_once(" else ")
            .and_then(|(_, other)| quoted(other));
        return std::iter::once(path)
            .chain(other.map(|(other, _)| other))
            .collect();
    }
    let is_static = after.is_empty()
        || after.starts_with(',')
        || after.starts_with(|c: char| c.is_ascii_alphabetic());
    if is_static { vec![path] } else { Vec::new() }
}

/// The quoted string at the start of `text` and the text after it.
fn quoted(text: &str) -> Option<(&str, &str)> {
    let text = text.trim_start();
    let quote = text.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let literal = &text[1..];
    let end = literal.find(quote)?;
    let path = &literal[..end];
    (!path.is_empty() && !path.contains(['\\', '{']))
        .then(|| (path, literal[end + 1..].trim_start()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_static_include_paths() {
        let source = r#"
            <style>{% include "css/index.css" %}</style>
            <script>{%- include 'node_modules/@scope/pkg/a.js' -%}</script>
            {% include "partials/card.njk" ignore missing %}
            {% include "footer.njk" with page %}
            {% include "css/" + name %}
            {% include name %}
            {% include "{{ name }}.css" %}
            {% include "first.css" if wide else "second.css" %}
            {% render "card.liquid" %}
        "#;
        assert_eq!(
            include_paths(source, Engine::Nunjucks),
            vec![
                "css/index.css",
                "node_modules/@scope/pkg/a.js",
                "partials/card.njk",
                "footer.njk",
                "first.css",
                "second.css",
            ]
        );
    }

    #[test]
    fn skips_nunjucks_comments_output_and_text_blocks() {
        let source = r#"
            {# {% include "a.css" %} #}
            {{ '{% include "b.css" %}' }}
            {% raw %}An open {% tag. {% include "c.css" %}{% endraw %}
            {% raw %}{% raw %}{% endraw %}{% include "d.css" %}{% endraw %}
            {%- verbatim -%}{% include "e.css" %}{%- endverbatim -%}
            {% include "f.css" %}
        "#;
        assert_eq!(include_paths(source, Engine::Nunjucks), vec!["f.css"]);
    }

    #[test]
    fn reads_liquid_tags() {
        let source = "{# {% include 'a.css' %} #}\n\
            {% comment %}{% include 'b.css' %}{% endcomment %}\n\
            {% raw %}{% raw %}{% endraw %}{% include 'c.css' %}\n\
            {% include 'd.liquid', title: page.title %}\n\
            {% liquid\n  assign x = 1\n  include 'e.css'\n%}\n\
            {% # {% include 'f.css' %}";
        assert_eq!(
            include_paths(source, Engine::Liquid),
            vec!["a.css", "c.css", "d.liquid", "e.css"]
        );
    }

    #[test]
    fn an_unclosed_tag_ends_the_scan() {
        assert!(include_paths(r#"{% include "a.css" "#, Engine::Nunjucks).is_empty());
        assert!(include_paths(r#"{# {% include "a.css" %}"#, Engine::Nunjucks).is_empty());
        assert!(include_paths(r#"{% raw %}{% include "a.css" %}"#, Engine::Nunjucks).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_template_dir_that_links_out_of_the_project_gives_no_templates() {
        let outside = tempfile::tempdir().expect("temp dir");
        std::fs::write(outside.path().join("base.njk"), "{% include \"a.css\" %}").expect("write");
        let project = tempfile::tempdir().expect("temp dir");
        let root = project.path();
        std::os::unix::fs::symlink(outside.path(), root.join("content")).expect("symlink");
        std::fs::create_dir(root.join("_includes")).expect("create dir");
        std::fs::write(root.join("_includes/base.njk"), "").expect("write");

        assert!(template_files(root, &root.join("content")).is_empty());
        assert_eq!(
            template_files(root, &root.join("_includes")),
            vec![root.join("_includes/base.njk")]
        );
    }
}
