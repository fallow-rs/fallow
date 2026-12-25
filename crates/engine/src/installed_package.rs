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
            return has_only_declarations(package);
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
