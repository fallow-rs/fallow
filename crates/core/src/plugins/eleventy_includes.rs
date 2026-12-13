//! Files and packages that Eleventy templates include.
//!
//! A Nunjucks or Liquid template can paste a file into the page with
//! `{% include "path" %}`, for example a stylesheet into a `<style>` element.
//! No module imports such a file, so the plugin reads the include tags of
//! each `.njk` and `.liquid` file in the input and includes directories.
//!
//! Eleventy looks up an include path in the includes directory first. Then
//! Nunjucks looks in the working directory, which is the project root, and
//! Liquid looks in the input directory. A path that starts with `./` or
//! `../` is relative to the template. A path into `node_modules` credits its
//! package. Another path makes the first file that exists an entry point.
//!
//! The plugin reads only a quoted path. A path that the template builds from
//! a variable stays unread. An include in a comment or in a `raw`,
//! `verbatim` or `comment` block is text, not a tag, so the plugin skips it.

use std::path::Path;

use crate::discover::project_read;

use super::{PluginResult, config_parser};

const TEMPLATE_EXTENSIONS: &[&str] = &["njk", "liquid"];

/// A limit on the templates that the plugin reads, to keep the walk bounded
/// in a large repository.
const MAX_TEMPLATES: usize = 10_000;

/// Tags whose content is text up to the closing tag.
const TEXT_BLOCKS: &[(&str, &str)] = &[
    ("raw", "endraw"),
    ("verbatim", "endverbatim"),
    ("comment", "endcomment"),
];

/// The root-relative directories that Eleventy reads templates and includes
/// from.
pub(super) struct TemplateDirs<'a> {
    pub input: &'a Path,
    pub includes: &'a Path,
}

/// Credit the files and packages that the templates include. The templates
/// are the files below the input directory and below the includes directory.
pub(super) fn credit_template_includes(
    result: &mut PluginResult,
    root: &Path,
    dirs: &TemplateDirs<'_>,
) {
    let mut templates = template_files(&root.join(dirs.input));
    if !dirs.includes.starts_with(dirs.input) {
        templates.extend(template_files(&root.join(dirs.includes)));
    }
    for template in templates {
        let Some(source) = project_read::read_project_file(root, &template) else {
            continue;
        };
        let Some(template_dir) = template
            .parent()
            .and_then(|dir| dir.strip_prefix(root).ok())
        else {
            continue;
        };
        for path in include_paths(&source) {
            credit_include(result, root, dirs, template_dir, path);
        }
    }
}

/// The `.njk` and `.liquid` files below `dir`, outside `node_modules` and
/// hidden directories, in a stable order.
fn template_files(dir: &Path) -> Vec<std::path::PathBuf> {
    if !project_read::is_probed_dir(dir) {
        return Vec::new();
    }
    let walker = fallow_config::source_walk_builder(dir, |entry| {
        entry.depth() == 0
            || !entry.file_name().to_str().is_some_and(|name| {
                name == "node_modules"
                    || (name.starts_with('.') && entry.file_type().is_some_and(|t| t.is_dir()))
            })
    })
    .build();
    let mut templates: Vec<_> = walker
        .flatten()
        .filter(|entry| entry.file_type().is_some_and(|t| !t.is_dir()))
        .map(ignore::DirEntry::into_path)
        .filter(|path| {
            path.extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| TEMPLATE_EXTENSIONS.contains(&extension))
        })
        .take(MAX_TEMPLATES)
        .collect();
    templates.sort();
    templates
}

/// Credit the package or the file that one include path names.
fn credit_include(
    result: &mut PluginResult,
    root: &Path,
    dirs: &TemplateDirs<'_>,
    template_dir: &Path,
    path: &str,
) {
    let path = Path::new(path);
    let bases: &[&Path] = if path.starts_with(".") || path.starts_with("..") {
        &[template_dir]
    } else {
        &[dirs.includes, dirs.input, Path::new("")]
    };
    for base in bases {
        let Some(relative) = super::eleventy::root_relative(root, &base.join(path)) else {
            continue;
        };
        if let Some(package) = super::eleventy::node_modules_package(&relative) {
            result.referenced_dependencies.push(package);
            return;
        }
        if !relative.as_os_str().is_empty() && project_read::is_probed_file(&root.join(&relative)) {
            result.push_entry_pattern(globset::escape(&config_parser::path_to_config_string(
                &relative,
            )));
            return;
        }
    }
}

/// The static paths of the `include` tags in a Nunjucks or Liquid template.
fn include_paths(source: &str) -> Vec<&str> {
    let mut paths = Vec::new();
    let mut rest = source;
    let mut text_block_end: Option<&str> = None;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        if text_block_end.is_none()
            && let Some(comment) = after.strip_prefix('#')
        {
            let Some(close) = comment.find("#}") else {
                break;
            };
            rest = &comment[close + 2..];
            continue;
        }
        let Some(tag) = after.strip_prefix('%') else {
            rest = after;
            continue;
        };
        let Some(close) = tag.find("%}") else {
            break;
        };
        rest = &tag[close + 2..];
        let body = tag[..close].trim_matches(['-', '~']).trim();
        let (name, arguments) = body.split_once(char::is_whitespace).unwrap_or((body, ""));
        if let Some(end) = text_block_end {
            if name == end {
                text_block_end = None;
            }
            continue;
        }
        if let Some((_, end)) = TEXT_BLOCKS.iter().find(|(open, _)| *open == name) {
            text_block_end = Some(end);
        } else if name == "include"
            && let Some(path) = static_path(arguments)
        {
            paths.push(path);
        }
    }
    paths
}

/// The quoted path at the start of the `include` arguments. `None` when an
/// operator after the string builds the path from more values, as in
/// `"css/" + name`.
fn static_path(arguments: &str) -> Option<&str> {
    let arguments = arguments.trim_start();
    let quote = arguments
        .chars()
        .next()
        .filter(|c| matches!(c, '"' | '\''))?;
    let literal = &arguments[1..];
    let end = literal.find(quote)?;
    let path = &literal[..end];
    let after = literal[end + 1..].trim_start();
    let is_static = after.is_empty()
        || after.starts_with(',')
        || after.starts_with(|c: char| c.is_ascii_alphabetic());
    (is_static && !path.is_empty() && !path.contains(['\\', '{'])).then_some(path)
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
            {% include 'card.liquid', title: page.title %}
            {% include "footer.liquid" with page %}
            {% include "css/" + name %}
            {% include name %}
            {% include "{{ name }}.css" %}
            {% render "card.liquid" %}
        "#;
        assert_eq!(
            include_paths(source),
            vec![
                "css/index.css",
                "node_modules/@scope/pkg/a.js",
                "partials/card.njk",
                "card.liquid",
                "footer.liquid",
            ]
        );
    }

    #[test]
    fn skips_includes_in_comments_and_text_blocks() {
        let source = r#"
            {# {% include "a.css" %} #}
            {% raw %}{% include "b.css" %}{% endraw %}
            {%- verbatim -%}{% include "c.css" %}{# not a comment #}{%- endverbatim -%}
            {% comment %}{% include "d.css" %}{% endcomment %}
            {% # {% include "e.css" %}
            {% include "f.css" %}
        "#;
        assert_eq!(include_paths(source), vec!["f.css"]);
    }

    #[test]
    fn an_unclosed_tag_ends_the_scan() {
        assert!(include_paths(r#"{% include "a.css" "#).is_empty());
        assert!(include_paths(r#"{# {% include "a.css" %}"#).is_empty());
    }
}
