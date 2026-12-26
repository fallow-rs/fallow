//! Whether an installed npm package has code or only type declarations.

use std::path::{Path, PathBuf};

use fallow_io::read_guard::{DEFAULT_MAX_READ_BYTES, read_to_string_bounded};

/// Whether the package that `specifier` names has type declarations and no
/// code. The nearest installed package decides. Without one, a dependency on
/// the package in a `package.json` above `importer` means that it can have
/// code, and a `@types` package without it means that it has none.
///
/// Yarn Plug'n'Play has no `node_modules` that can show a missing package.
pub fn has_only_types(importer: &Path, specifier: &str) -> bool {
    if crate::core_backend::is_builtin_module(specifier) || is_json(Path::new(specifier)) {
        return false;
    }
    let name = fallow_graph::resolve::extract_package_name(specifier);
    let types_name = types_package_name(&name);
    let mut has_types_package = false;
    for dir in importer.ancestors().skip(1) {
        if [".pnp.cjs", ".pnp.js"]
            .iter()
            .any(|file| dir.join(file).is_file())
        {
            return false;
        }
        let modules = dir.join("node_modules");
        let package = modules.join(&name);
        if package.is_dir() {
            if has_only_declarations(package.clone()) {
                return true;
            }
            if let Some(subpath) = specifier
                .strip_prefix(&name)
                .and_then(|rest| rest.strip_prefix('/'))
            {
                return subpath_has_only_declarations(&package, subpath);
            }
            return false;
        }
        has_types_package |= modules.join(&types_name).is_dir();
    }
    for dir in importer.ancestors().skip(1) {
        let Some(manifest) = read_manifest(&dir.join("package.json")) else {
            continue;
        };
        let declares = |dependency: &str| {
            [
                "dependencies",
                "devDependencies",
                "peerDependencies",
                "optionalDependencies",
            ]
            .iter()
            .any(|section| manifest[*section].get(dependency).is_some())
        };
        if declares(&name) {
            return false;
        }
        has_types_package |= declares(&types_name);
    }
    has_types_package
}

/// The DefinitelyTyped package of `name`: `@types/scope__pkg` for `@scope/pkg`.
pub fn types_package_name(name: &str) -> String {
    name.strip_prefix('@').map_or_else(
        || format!("@types/{name}"),
        |scoped| format!("@types/{}", scoped.replacen('/', "__", 1)),
    )
}

/// Whether the installed package in `package` has a declaration file, and no
/// other file that a statement can load. The entry fields of `package.json`
/// do not decide this, because each bundler reads fields of its own. A link,
/// a read error and a very large package count as code.
fn has_only_declarations(package: PathBuf) -> bool {
    const MAX_ENTRIES: usize = 5_000;
    let mut dirs = vec![package];
    let mut entries = 0;
    let mut has_declarations = false;
    while let Some(dir) = dirs.pop() {
        let Ok(children) = std::fs::read_dir(&dir) else {
            return false;
        };
        for child in children {
            entries += 1;
            let Ok(child) = child else {
                return false;
            };
            let Ok(kind) = child.file_type() else {
                return false;
            };
            #[expect(
                clippy::filetype_is_file,
                reason = "a link, a FIFO and a socket count as code"
            )]
            let is_regular_file = kind.is_file();
            let path = child.path();
            if entries > MAX_ENTRIES {
                return false;
            }
            if kind.is_dir() {
                if child.file_name() != "node_modules" {
                    dirs.push(path);
                }
            } else if is_regular_file && is_declaration_file(&path) {
                has_declarations = true;
            } else if !is_regular_file || !is_package_text(&path) {
                return false;
            }
        }
    }
    has_declarations
}

/// Whether no import loads the package file at `path`: a manifest, a document,
/// a source map, a Flow declaration or a hidden file.
fn is_package_text(path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    name.starts_with('.')
        || ["package.json", "tsconfig.json"].contains(&name.as_str())
        || match Path::new(&name)
            .extension()
            .and_then(std::ffi::OsStr::to_str)
        {
            Some(extension) => ["md", "txt", "map", "flow"].contains(&extension),
            None => ["license", "licence", "readme", "changelog", "notice"]
                .iter()
                .any(|document| name.starts_with(document)),
        }
}

fn is_json(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension == "json")
}

fn is_declaration_file(path: &Path) -> bool {
    path.file_name()
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(|name| {
            [".d.ts", ".d.mts", ".d.cts"]
                .iter()
                .any(|extension| name.ends_with(extension))
        })
}

fn read_manifest(path: &Path) -> Option<serde_json::Value> {
    let content = read_to_string_bounded(path, DEFAULT_MAX_READ_BYTES).ok()?;
    serde_json::from_str(&content).ok()
}

fn is_normal_relative_subpath(subpath: &str) -> bool {
    let path = Path::new(subpath);
    !subpath.is_empty()
        && path
            .components()
            .all(|component| matches!(component, std::path::Component::Normal(_)))
}

/// Whether a specific subpath within an installed package resolves only to
/// type declarations and has no runtime module target.
fn subpath_has_only_declarations(package: &Path, subpath: &str) -> bool {
    if !is_normal_relative_subpath(subpath) {
        return false;
    }
    if let Some(manifest) = read_manifest(&package.join("package.json"))
        && let Some(exports) = manifest.get("exports")
    {
        let key = format!("./{subpath}");
        return exports
            .as_object()
            .and_then(|map| resolve_exports_target(map, &key))
            .is_some_and(|(target, capture)| {
                exports_target_has_only_declarations(package, target, capture.as_deref())
            });
    }
    direct_subpath_has_only_declarations(package, subpath)
}

/// Match `key` against a `package.json` `exports` map using Node precedence:
/// exact key first, then wildcard patterns ordered by longest prefix and then
/// longest suffix.
fn resolve_exports_target<'a>(
    map: &'a serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Option<(&'a serde_json::Value, Option<String>)> {
    if let Some(exact) = map.get(key) {
        return Some((exact, None));
    }
    let mut best: Option<((usize, usize), &'a serde_json::Value, String)> = None;
    for (pattern, target) in map {
        let Some((prefix, suffix)) = pattern.split_once('*') else {
            continue;
        };
        if suffix.contains('*') || key.len() <= prefix.len() + suffix.len() {
            continue;
        }
        if key.starts_with(prefix) && key.ends_with(suffix) {
            let captured = &key[prefix.len()..key.len() - suffix.len()];
            let rank = (prefix.len(), suffix.len());
            if best
                .as_ref()
                .is_none_or(|(best_rank, _, _)| rank > *best_rank)
            {
                best = Some((rank, target, captured.to_owned()));
            }
        }
    }
    best.map(|(_, target, capture)| (target, Some(capture)))
}

fn exports_target_has_only_declarations(
    package: &Path,
    target: &serde_json::Value,
    capture: Option<&str>,
) -> bool {
    match target {
        serde_json::Value::String(rel) => export_file_is_declaration(package, rel, capture),
        serde_json::Value::Object(map) => {
            all_non_null_exports_are_declarations(package, map.values(), capture)
        }
        serde_json::Value::Array(items) => {
            all_non_null_exports_are_declarations(package, items.iter(), capture)
        }
        _ => false,
    }
}

fn export_file_is_declaration(package: &Path, rel: &str, capture: Option<&str>) -> bool {
    let substituted = match capture {
        Some(sub) => std::borrow::Cow::Owned(rel.replace('*', sub)),
        None => std::borrow::Cow::Borrowed(rel),
    };
    let Some(trimmed) = substituted.strip_prefix("./") else {
        return false;
    };
    if !is_normal_relative_subpath(trimmed) {
        return false;
    }
    let resolved = package.join(trimmed);
    let Ok(meta) = std::fs::symlink_metadata(&resolved) else {
        return false;
    };
    #[expect(
        clippy::filetype_is_file,
        reason = "a link, a FIFO and a socket count as code"
    )]
    let is_regular_file = meta.file_type().is_file();
    is_regular_file && is_declaration_file(&resolved)
}

fn all_non_null_exports_are_declarations<'a>(
    package: &Path,
    values: impl Iterator<Item = &'a serde_json::Value>,
    capture: Option<&str>,
) -> bool {
    let mut has_decl = false;
    for value in values {
        if value.is_null() {
            continue;
        }
        if !exports_target_has_only_declarations(package, value, capture) {
            return false;
        }
        has_decl = true;
    }
    has_decl
}

/// Whether a nested subpath directory's `package.json` declares a runtime entry
/// point (such as `"main": "../runtime.js"`), which can redirect resolution
/// outside the declaration-only directory.
fn nested_manifest_has_runtime_entry(dir: &Path) -> bool {
    let manifest_path = dir.join("package.json");
    if !manifest_path.exists() {
        return false;
    }
    let Some(manifest) = read_manifest(&manifest_path) else {
        return true;
    };
    const RUNTIME_ENTRY_FIELDS: &[&str] = &[
        "main",
        "module",
        "browser",
        "exports",
        "svelte",
        "react-native",
        "unpkg",
        "jsdelivr",
    ];
    RUNTIME_ENTRY_FIELDS
        .iter()
        .any(|field| manifest.get(*field).is_some_and(|v| !v.is_null()))
}

fn direct_subpath_has_only_declarations(package: &Path, subpath: &str) -> bool {
    let target = package.join(subpath);
    let Some(parent) = target.parent() else {
        return false;
    };
    let Some(stem) = target.file_name().and_then(std::ffi::OsStr::to_str) else {
        return false;
    };

    if let Ok(meta) = std::fs::symlink_metadata(&target) {
        let kind = meta.file_type();
        #[expect(
            clippy::filetype_is_file,
            reason = "a link, a FIFO and a socket count as code"
        )]
        let is_regular_file = kind.is_file();
        if is_regular_file {
            return is_declaration_file(&target);
        }
        if kind.is_dir() {
            return !sibling_files_have_code(parent, stem)
                && !nested_manifest_has_runtime_entry(&target)
                && has_only_declarations(target);
        }
        return false;
    }

    let match_stem = [".js", ".mjs", ".cjs"]
        .iter()
        .find_map(|ext| stem.strip_suffix(ext))
        .unwrap_or(stem);
    sibling_entries_have_only_declarations(parent, match_stem)
}

fn sibling_files_have_code(parent: &Path, stem: &str) -> bool {
    let Ok(children) = std::fs::read_dir(parent) else {
        return true;
    };
    let dotted = format!("{stem}.");
    for child in children {
        let Ok(child) = child else {
            return true;
        };
        let Some(name) = child.file_name().to_str().map(str::to_owned) else {
            return true;
        };
        if !name.starts_with(&dotted) {
            continue;
        }
        let Ok(kind) = child.file_type() else {
            return true;
        };
        #[expect(
            clippy::filetype_is_file,
            reason = "a link, a FIFO and a socket count as code"
        )]
        let is_regular_file = kind.is_file();
        let path = child.path();
        if !is_regular_file || (!is_declaration_file(&path) && !is_package_text(&path)) {
            return true;
        }
    }
    false
}

fn sibling_entries_have_only_declarations(parent: &Path, stem: &str) -> bool {
    let Ok(children) = std::fs::read_dir(parent) else {
        return false;
    };
    let dotted = format!("{stem}.");
    let mut has_declarations = false;
    for child in children {
        let Ok(child) = child else {
            return false;
        };
        let Some(name) = child.file_name().to_str().map(str::to_owned) else {
            return false;
        };
        if name != stem && !name.starts_with(&dotted) {
            continue;
        }
        let Ok(kind) = child.file_type() else {
            return false;
        };
        #[expect(
            clippy::filetype_is_file,
            reason = "a link, a FIFO and a socket count as code"
        )]
        let is_regular_file = kind.is_file();
        let path = child.path();
        if is_regular_file && is_declaration_file(&path) {
            has_declarations = true;
        } else if !is_regular_file || !is_package_text(&path) {
            return false;
        }
    }
    has_declarations
}

#[cfg(test)]
mod tests {
    use super::*;

    const TYPES: &str = r#"{ "types": "index.d.ts" }"#;

    /// The label, the specifier, the files of the project and the answer.
    type Case = (
        &'static str,
        &'static str,
        &'static [(&'static str, &'static str)],
        bool,
    );

    const CASES: &[Case] = &[
        (
            "only declarations",
            "pkg/sub",
            &[
                (
                    "node_modules/pkg/package.json",
                    r#"{ "exports": { "./sub": "./a/sub.d.ts" }, "keywords": ["node.js"] }"#,
                ),
                ("node_modules/pkg/a/sub.d.ts", ""),
                ("node_modules/pkg/license", ""),
                ("node_modules/pkg/README.md", ""),
            ],
            true,
        ),
        (
            "code that no standard field names",
            "pkg",
            &[
                (
                    "node_modules/pkg/package.json",
                    r#"{ "svelte": "./dist/index", "types": "index.d.ts" }"#,
                ),
                ("node_modules/pkg/index.d.ts", ""),
                ("node_modules/pkg/dist/index.js", ""),
            ],
            false,
        ),
        (
            "no declaration file",
            "pkg",
            &[("node_modules/pkg/package.json", TYPES)],
            false,
        ),
        (
            "manifest import",
            "pkg/package.json",
            &[("node_modules/pkg/index.d.ts", "")],
            false,
        ),
        (
            "DefinitelyTyped",
            "@a/b",
            &[("node_modules/@types/a__b/package.json", TYPES)],
            true,
        ),
        (
            "built-in module",
            "events",
            &[("node_modules/@types/events/package.json", TYPES)],
            false,
        ),
        (
            "declared but not installed",
            "pkg",
            &[
                ("node_modules/@types/pkg/package.json", TYPES),
                ("package.json", r#"{ "peerDependencies": { "pkg": "1" } }"#),
            ],
            false,
        ),
        (
            "Plug'n'Play",
            "pkg",
            &[
                ("node_modules/@types/pkg/package.json", TYPES),
                (".pnp.cjs", ""),
            ],
            false,
        ),
        (
            "declarations-only subpath alongside unrelated package js",
            "pkg/types",
            &[
                (
                    "node_modules/pkg/package.json",
                    r#"{ "name": "pkg", "version": "1.0.0", "main": "index.js" }"#,
                ),
                ("node_modules/pkg/index.js", "exports.foo = 2;"),
                (
                    "node_modules/pkg/types.d.ts",
                    "export interface Item { id: number }",
                ),
            ],
            true,
        ),
        (
            "subpath with both declarations and runtime js",
            "pkg/types",
            &[
                (
                    "node_modules/pkg/package.json",
                    r#"{ "name": "pkg", "version": "1.0.0", "main": "index.js" }"#,
                ),
                ("node_modules/pkg/index.js", "exports.foo = 2;"),
                ("node_modules/pkg/types.js", "exports.Item = 1;"),
                (
                    "node_modules/pkg/types.d.ts",
                    "export interface Item { id: number }",
                ),
            ],
            false,
        ),
        (
            "declarations-only subpath in package exports map",
            "pkg/types",
            &[
                (
                    "node_modules/pkg/package.json",
                    r#"{ "name": "pkg", "exports": { ".": "./index.js", "./types": { "types": "./types.d.ts" } } }"#,
                ),
                ("node_modules/pkg/index.js", "exports.foo = 2;"),
                (
                    "node_modules/pkg/types.d.ts",
                    "export interface Item { id: number }",
                ),
            ],
            true,
        ),
        (
            "subpath with runtime condition in package exports map",
            "pkg/types",
            &[
                (
                    "node_modules/pkg/package.json",
                    r#"{ "name": "pkg", "exports": { ".": "./index.js", "./types": { "types": "./types.d.ts", "import": "./types.js" } } }"#,
                ),
                ("node_modules/pkg/index.js", "exports.foo = 2;"),
                ("node_modules/pkg/types.js", "export const Item = 1;"),
                (
                    "node_modules/pkg/types.d.ts",
                    "export interface Item { id: number }",
                ),
            ],
            false,
        ),
        (
            "declarations-only subpath directory alongside unrelated package js",
            "pkg/types",
            &[
                (
                    "node_modules/pkg/package.json",
                    r#"{ "name": "pkg", "version": "1.0.0", "main": "index.js" }"#,
                ),
                ("node_modules/pkg/index.js", "exports.foo = 2;"),
                (
                    "node_modules/pkg/types/index.d.ts",
                    "export interface Item { id: number }",
                ),
            ],
            true,
        ),
        (
            "nested directory package.json pointing to runtime entry outside directory",
            "pkg/sub",
            &[
                (
                    "node_modules/pkg/package.json",
                    r#"{ "name": "pkg", "version": "1.0.0", "main": "index.js" }"#,
                ),
                ("node_modules/pkg/index.js", "exports.foo = 2;"),
                ("node_modules/pkg/runtime.js", "exports.x = 1;"),
                (
                    "node_modules/pkg/sub/package.json",
                    r#"{ "main": "../runtime.js", "types": "index.d.ts" }"#,
                ),
                (
                    "node_modules/pkg/sub/index.d.ts",
                    "export interface Item { id: number }",
                ),
            ],
            false,
        ),
        (
            "wildcard exports pattern resolving only to declarations",
            "pkg/foo",
            &[
                (
                    "node_modules/pkg/package.json",
                    r#"{ "name": "pkg", "exports": { ".": "./index.js", "./*": { "types": "./types/*.d.ts" } } }"#,
                ),
                ("node_modules/pkg/index.js", "exports.foo = 2;"),
                (
                    "node_modules/pkg/types/foo.d.ts",
                    "export interface Item { id: number }",
                ),
            ],
            true,
        ),
        (
            "wildcard exports pattern with runtime condition stays runtime",
            "pkg/foo",
            &[
                (
                    "node_modules/pkg/package.json",
                    r#"{ "name": "pkg", "exports": { ".": "./index.js", "./*": { "types": "./types/*.d.ts", "import": "./dist/*.js" } } }"#,
                ),
                ("node_modules/pkg/index.js", "exports.foo = 2;"),
                (
                    "node_modules/pkg/types/foo.d.ts",
                    "export interface Item { id: number }",
                ),
                ("node_modules/pkg/dist/foo.js", "export const Item = 1;"),
            ],
            false,
        ),
        (
            "wildcard exports pattern requires non-empty capture",
            "pkg/foo",
            &[
                (
                    "node_modules/pkg/package.json",
                    r#"{ "name": "pkg", "exports": { "./foo*": "./types/index.d.ts", "./*": "./dist/*.js" } }"#,
                ),
                (
                    "node_modules/pkg/types/index.d.ts",
                    "export interface Item { id: number }",
                ),
                ("node_modules/pkg/dist/foo.js", "export const Item = 1;"),
            ],
            false,
        ),
    ];

    /// A wrong `true` deletes a statement that runs code, so each unclear
    /// package must give `false`.
    #[test]
    fn only_a_package_without_code_has_only_types() {
        for (label, specifier, files, expected) in CASES {
            let dir = tempfile::tempdir().unwrap();
            for (path, text) in *files {
                let path = dir.path().join(path);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            }
            let importer = dir.path().join("src/a.ts");
            assert_eq!(has_only_types(&importer, specifier), *expected, "{label}");
        }
    }
}
