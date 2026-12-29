//! The stylesheets that `css.preprocessorOptions.*.additionalData` of Vite loads.

use fallow_graph::resolve::PreprocessorSyntax;

use super::PluginResult;
use super::config_parser::{self, ParsedConfigAst};

/// Credit each file and package that an `additionalData` string imports.
pub(super) fn credit_additional_data(
    result: &mut PluginResult,
    ast: &ParsedConfigAst<'_, '_>,
    root: &std::path::Path,
) {
    for preprocessor in ["scss", "sass", "less", "stylus"] {
        let load_dirs = load_path_dirs(result, preprocessor, root);
        let is_scss_like = matches!(preprocessor, "scss" | "sass");
        let body =
            ast.string_or_array(&["css", "preprocessorOptions", preprocessor, "additionalData"]);
        for blob in body {
            for spec in fallow_extract::css::extract_css_import_sources(&blob, is_scss_like) {
                if let Some(dep) = additional_data_package_name(root, &load_dirs, &spec) {
                    result.referenced_dependencies.push(dep);
                }
                for pattern in additional_data_entry_patterns(root, &load_dirs, &spec) {
                    result.push_entry_pattern(pattern);
                }
            }
        }
    }
}

/// The root-relative load paths of the Sass syntax that `preprocessor` names. A
/// file of `node_modules` is not an entry, so its directories do not count.
fn load_path_dirs(
    result: &PluginResult,
    preprocessor: &str,
    root: &std::path::Path,
) -> Vec<String> {
    let syntax = match preprocessor {
        "scss" => PreprocessorSyntax::Scss,
        "sass" => PreprocessorSyntax::Sass,
        _ => return Vec::new(),
    };
    result
        .style_load_paths
        .iter()
        .filter(|config| config.syntax == syntax)
        .flat_map(|config| &config.dirs)
        .filter_map(|dir| dir.strip_prefix(root).ok())
        .filter(|dir| {
            !dir.as_os_str().is_empty() && !dir.iter().any(|component| component == "node_modules")
        })
        .map(config_parser::path_to_config_string)
        .collect()
}

fn additional_data_entry_patterns(
    root: &std::path::Path,
    load_dirs: &[String],
    source: &fallow_extract::css::CssImportSource,
) -> Vec<String> {
    let normalized = source.normalized.trim_start_matches("./");
    if normalized.is_empty()
        || normalized.starts_with('/')
        || is_additional_data_package_import(root, load_dirs, source, normalized)
    {
        return Vec::new();
    }
    // Sass resolves `@use "src/styles/tokens"` to `_tokens.scss`, `tokens.scss`
    // or a directory index. An entry pattern is a glob, so it must name the
    // file that Sass loads, not the specifier text.
    let files = additional_data_files(root, load_dirs, normalized);
    if files.is_empty() {
        return vec![normalized.to_string()];
    }
    files
}

/// The root-relative file that `normalized` names in the root, or else in each
/// load path. The order of the load paths can be unknown.
fn additional_data_files(
    root: &std::path::Path,
    load_dirs: &[String],
    normalized: &str,
) -> Vec<String> {
    if let Some(file) = local_style_candidate(root, normalized) {
        return vec![file];
    }
    load_dirs
        .iter()
        .filter_map(|dir| local_style_candidate(root, &format!("{dir}/{normalized}")))
        .collect()
}

fn additional_data_package_name(
    root: &std::path::Path,
    load_dirs: &[String],
    source: &fallow_extract::css::CssImportSource,
) -> Option<String> {
    let normalized = source.normalized.trim_start_matches("./");
    is_additional_data_package_import(root, load_dirs, source, normalized)
        .then(|| crate::resolve::extract_package_name(normalized))
}

fn is_additional_data_package_import(
    root: &std::path::Path,
    load_dirs: &[String],
    source: &fallow_extract::css::CssImportSource,
    normalized: &str,
) -> bool {
    let raw = source.raw.strip_prefix("pkg:").unwrap_or(&source.raw);
    if raw.starts_with('.') || raw.starts_with('/') || raw.contains(':') {
        return false;
    }
    if local_style_candidate(root, normalized).is_some() {
        return false;
    }
    // Sass reads an installed package before the load paths.
    let package = crate::resolve::extract_package_name(normalized);
    crate::discover::project_read::is_probed_dir(&root.join("node_modules").join(package))
        || additional_data_files(root, load_dirs, normalized).is_empty()
}

/// The root-relative path of the local style file that a preprocessor loads
/// for `normalized`: the exact file or its partial, then `<name>.<ext>`, the
/// `_<name>.<ext>` partial, and the `<name>/_index.<ext>` and `<name>/index.<ext>` indexes.
fn local_style_candidate(root: &std::path::Path, normalized: &str) -> Option<String> {
    let path = std::path::Path::new(normalized);
    if crate::discover::project_read::is_probed_file_if_cached(&root.join(path)) {
        return Some(normalized.to_string());
    }

    let file_name = path.file_name().and_then(|name| name.to_str())?;
    let parent = normalized
        .rsplit_once('/')
        .map(|(parent, _)| parent)
        .filter(|parent| !parent.is_empty());
    let with_parent =
        |name: &str| parent.map_or_else(|| name.to_string(), |p| format!("{p}/{name}"));

    let has_style_ext = path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        matches!(
            e.to_ascii_lowercase().as_str(),
            "css" | "scss" | "sass" | "less" | "stylus"
        )
    });
    if has_style_ext {
        return Some(with_parent(&format!("_{file_name}"))).filter(|partial| {
            crate::discover::project_read::is_probed_file_if_cached(&root.join(partial))
        });
    }

    ["scss", "sass", "css", "less", "stylus"]
        .iter()
        .flat_map(|ext| {
            [
                with_parent(&format!("{file_name}.{ext}")),
                with_parent(&format!("_{file_name}.{ext}")),
                format!("{normalized}/_index.{ext}"),
                format!("{normalized}/index.{ext}"),
            ]
        })
        .find(|candidate| {
            crate::discover::project_read::is_probed_file_if_cached(&root.join(candidate))
        })
}
