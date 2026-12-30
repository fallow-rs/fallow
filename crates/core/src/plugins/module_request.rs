//! Config values that name a module request instead of project files.

use std::path::{Path, PathBuf};

use super::{PluginResult, config_parser};

/// Brace list of the extensions a bundler tries for a request that names no
/// extension. Entry patterns are plain globs with no extension expansion, so a
/// bare `src/Button` would match no file.
pub(super) const REQUEST_EXTENSIONS: &str =
    "{ts,tsx,mts,cts,gts,js,jsx,mjs,cjs,gjs,vue,svelte,astro,mdx}";

/// The module request a config value names, or `None` when the value names a
/// file or a pattern over project files.
///
/// A bundler resolves a value without a leading `./`, `../` or `/` and without a
/// source extension through module resolution, so it names a package. Both
/// Module Federation `exposes` targets and bundler `entry` values are read this
/// way. A value carrying glob syntax is a path in every case: no module
/// resolution accepts a glob, so `src/pages/**` stays an entry pattern. A
/// resource query is not part of the request, so it is dropped before both
/// tests and before the package name is taken.
pub(super) fn module_request(value: &str) -> Option<&str> {
    let request = strip_resource_query(value);
    (config_parser::is_package_specifier(request)
        && !has_glob_syntax(request)
        && !has_source_extension(request))
    .then_some(request)
}

/// Drop a trailing resource query from a config value.
///
/// A bundler hands everything after the first `?` to the loader, so the standard
/// hot-reload entry `webpack-hot-middleware/client?reload=true` names the
/// package's `client` module. A `?` is also the single-character glob wildcard,
/// so what follows it decides: `reload=true` is a query, the `.ts` of
/// `src/pag?.ts` is not.
fn strip_resource_query(value: &str) -> &str {
    match value.split_once('?') {
        Some((request, query)) if is_resource_query(query) => request,
        _ => value,
    }
}

/// Whether a string is an `&`-separated list of `key` or `key=value` pairs whose
/// keys read like identifiers.
fn is_resource_query(query: &str) -> bool {
    !query.is_empty()
        && query.split('&').all(|pair| {
            let key = pair.split_once('=').map_or(pair, |(key, _)| key);
            key.starts_with(|first: char| first.is_ascii_alphanumeric() || first == '_')
                && key
                    .chars()
                    .all(|char| char.is_ascii_alphanumeric() || matches!(char, '_' | '-' | '.'))
        })
}

/// Whether a config value carries glob metacharacters, which makes it a pattern
/// over project files rather than a single path or module request.
pub(super) fn has_glob_syntax(value: &str) -> bool {
    value.contains('*') || value.contains('?') || value.contains('[') || value.contains('{')
}

/// Whether a config value carries an extension discovery analyzes. Discovery's
/// own extension set decides, so a value naming a file type discovery does not
/// analyze stays a module request.
pub(super) fn has_source_extension(value: &str) -> bool {
    Path::new(value)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            crate::discover::SOURCE_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str())
        })
}

/// Whether a module specifier from a config value names a local module: a
/// relative or absolute path, such as `./plugin.js`.
pub(super) fn is_local_module_specifier(specifier: &str) -> bool {
    specifier.starts_with('.') || Path::new(specifier).is_absolute()
}

/// Mark the local module `specifier` as a file that the config of the tool
/// loads from `dir`.
pub(super) fn push_local_module(result: &mut PluginResult, dir: &Path, specifier: &str) {
    let path = resolve_local_module(dir, specifier);
    if !result.setup_files.contains(&path) {
        result.setup_files.push(path);
    }
}

/// Resolve a local module the way Node resolves a request: the file itself,
/// the file with a source extension, then the index file of a directory. A
/// missing JavaScript file can name its TypeScript source, as in
/// `./webpack.common.js` for `webpack.common.ts`. Without a match, the joined
/// path is returned.
pub(super) fn resolve_local_module(config_dir: &Path, specifier: &str) -> PathBuf {
    let base = config_parser::lexical_normalize(&config_dir.join(specifier));
    if crate::discover::project_read::is_probed_file_if_cached(&base) {
        return base;
    }
    let mut candidates = crate::discover::SOURCE_EXTENSIONS
        .iter()
        .map(|ext| {
            let mut with_ext = base.clone().into_os_string();
            with_ext.push(".");
            with_ext.push(ext);
            PathBuf::from(with_ext)
        })
        .chain(
            crate::discover::SOURCE_EXTENSIONS
                .iter()
                .map(|ext| base.join(format!("index.{ext}"))),
        )
        .chain(typescript_sources(&base));
    let found =
        candidates.find(|path| crate::discover::project_read::is_probed_file_if_cached(path));
    drop(candidates);
    found.unwrap_or(base)
}

/// The TypeScript files that compile to the JavaScript file `path`.
fn typescript_sources(path: &Path) -> impl Iterator<Item = PathBuf> {
    let extensions: &[&str] = match path.extension().and_then(|ext| ext.to_str()) {
        Some("js") => &["ts", "tsx"],
        Some("jsx") => &["tsx"],
        Some("mjs") => &["mts"],
        Some("cjs") => &["cts"],
        _ => &[],
    };
    extensions.iter().map(|ext| path.with_extension(ext))
}

/// Whether an extensionless value names a file under `root`: the value itself,
/// the value with a source extension, or the index file of the directory it
/// names. This is the order in which a bundler resolves a path.
pub(super) fn names_project_file(root: &Path, value: &str) -> bool {
    let base = root.join(value);
    crate::discover::project_read::is_probed_file_if_cached(&base)
        || crate::discover::SOURCE_EXTENSIONS.iter().any(|extension| {
            let mut candidate = base.clone().into_os_string();
            candidate.push(".");
            candidate.push(extension);
            crate::discover::project_read::is_probed_file_if_cached(Path::new(&candidate))
                || crate::discover::project_read::is_probed_file_if_cached(
                    &base.join(format!("index.{extension}")),
                )
        })
}
