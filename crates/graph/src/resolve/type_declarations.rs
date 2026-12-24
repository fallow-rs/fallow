//! Resolution of an import to the TypeScript file that declares its types.
//!
//! Import resolution maps an installed package to its name, because the
//! dependency checks need no more. An analysis that reads the types of a
//! package needs the declaration file. This resolver finds it with the lookup
//! of TypeScript, which differs from the lookup of Node.js: a target that has
//! no TypeScript file does not end the search, so the next export condition,
//! the `types` field or the `@types` package can still give the file.

use std::path::{Component, Path, PathBuf};

use serde_json::{Map, Value};

use super::path_info::{extract_package_name, is_bare_specifier};
use super::semver_range::npm_semver_range_matches;
use crate::read_trace::{self, TracedPath};

/// The version that `typesVersions` and the `types@<range>` conditions compare
/// with.
const TYPESCRIPT_VERSION: &str = "6.0.0";

/// The extensions that TypeScript adds to a path, in lookup order.
const ADDED_EXTENSIONS: [&str; 3] = [".ts", ".tsx", ".d.ts"];

/// The TypeScript extensions for each JavaScript extension, in lookup order.
const REPLACED_EXTENSIONS: [(&str, &[&str]); 4] = [
    (".js", &[".ts", ".tsx", ".d.ts"]),
    (".jsx", &[".tsx", ".ts", ".d.ts"]),
    (".mjs", &[".mts", ".d.mts"]),
    (".cjs", &[".cts", ".d.cts"]),
];

/// The extensions of a file that can declare types.
const TYPE_EXTENSIONS: [&str; 4] = [".ts", ".tsx", ".mts", ".cts"];

/// The file that declares the types of `specifier` for an import in
/// `from_file`, or `None` when no such file exists. The path has no symlinks,
/// so an import in the file finds the dependencies of its own package.
#[must_use]
pub fn resolve_type_declaration(from_file: &Path, specifier: &str) -> Option<PathBuf> {
    let directory = from_file.parent()?;
    let found = if specifier.starts_with('.') {
        file_or_directory(&join_lexically(directory, specifier))
    } else if is_bare_specifier(specifier) {
        // A bundler uses the `import` condition for each file that is not
        // CommonJS by its extension.
        let is_commonjs = from_file
            .extension()
            .is_some_and(|extension| extension == "cts" || extension == "cjs");
        let modes = if is_commonjs {
            ["require", "import"]
        } else {
            ["import", "require"]
        };
        installed_package(directory, specifier, modes)
    } else {
        None
    }?;
    read_trace::canonicalize(&found).ok()
}

/// How the lookup reads a package with an `exports` map.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PackageLookup {
    /// Only the `exports` map counts.
    Exports,
    /// `moduleResolution: node10` ignores the `exports` map.
    WithoutExports,
}

/// Search `node_modules` of each directory from `directory` upward. An own
/// declaration of the package goes before the `@types` package. The fields that
/// an `exports` map hides count only when no package gives a file.
fn installed_package(
    directory: &Path,
    specifier: &str,
    modes: [&'static str; 2],
) -> Option<PathBuf> {
    let name = extract_package_name(specifier);
    let subpath = specifier[name.len()..].trim_start_matches('/');
    let types_name = (!name.starts_with("@types/")).then(|| {
        let mangled = name
            .strip_prefix('@')
            .map_or_else(|| name.clone(), |scoped| scoped.replacen('/', "__", 1));
        format!("@types/{mangled}")
    });
    [PackageLookup::Exports, PackageLookup::WithoutExports]
        .into_iter()
        .find_map(|lookup| {
            directory.ancestors().find_map(|ancestor| {
                let modules = ancestor.join("node_modules");
                [Some(&name), types_name.as_ref()]
                    .into_iter()
                    .flatten()
                    .map(|package| modules.join(package))
                    .filter(|package| package.traced_is_dir())
                    .find_map(|package| package_subpath(&package, subpath, modes, lookup))
            })
        })
}

fn package_subpath(
    package: &Path,
    subpath: &str,
    modes: [&'static str; 2],
    lookup: PackageLookup,
) -> Option<PathBuf> {
    let manifest = manifest(package);
    let exports = manifest.get("exports").filter(|exports| !exports.is_null());
    match (lookup, exports) {
        (PackageLookup::Exports, Some(exports)) => {
            return modes
                .iter()
                .find_map(|mode| Exports { package, mode }.subpath(exports, subpath));
        }
        // The first lookup covered a package without an `exports` map.
        (PackageLookup::WithoutExports, None) => return None,
        (PackageLookup::Exports, None) | (PackageLookup::WithoutExports, Some(_)) => {}
    }
    if subpath.is_empty() {
        directory_entry(package, &manifest)
    } else {
        through_types_versions(package, &manifest, subpath)
            .or_else(|| file_or_directory(&package.join(subpath)))
    }
}

/// The lookup in the `exports` map of `package`.
struct Exports<'a> {
    package: &'a Path,
    /// `import` or `require`.
    mode: &'a str,
}

/// The result of one target of an `exports` map.
enum Target {
    Found(PathBuf),
    /// The target is `null`, which ends the search.
    Blocked,
    /// No TypeScript file is here, so the search continues.
    Missing,
}

impl Exports<'_> {
    fn subpath(&self, exports: &Value, subpath: &str) -> Option<PathBuf> {
        let keyed = exports
            .as_object()
            .filter(|map| map.keys().any(|key| key.starts_with('.')));
        let target = match keyed {
            None if subpath.is_empty() => self.target(exports, ""),
            None => return None,
            Some(map) => {
                let key = if subpath.is_empty() {
                    ".".to_string()
                } else {
                    format!("./{subpath}")
                };
                if let Some(target) = map.get(&key).filter(|_| !key.contains('*')) {
                    self.target(target, "")
                } else {
                    let (target, capture) = matching_pattern(map, &key)?;
                    self.target(target, capture)
                }
            }
        };
        match target {
            Target::Found(path) => Some(path),
            Target::Blocked | Target::Missing => None,
        }
    }

    fn target(&self, target: &Value, capture: &str) -> Target {
        match target {
            Value::String(path) if path.starts_with("./") => {
                let path = path.replace('*', capture);
                let path = Path::new(&path);
                if path.components().any(|part| part == Component::ParentDir) {
                    return Target::Missing;
                }
                exact_file(&join_lexically(self.package, path))
                    .map_or(Target::Missing, Target::Found)
            }
            Value::Object(conditions) => conditions
                .iter()
                .filter(|(condition, _)| self.applies(condition))
                .map(|(_, target)| self.target(target, capture))
                .find(|result| !matches!(result, Target::Missing))
                .unwrap_or(Target::Missing),
            Value::Array(targets) => targets
                .iter()
                .map(|target| self.target(target, capture))
                .find(|result| !matches!(result, Target::Missing))
                .unwrap_or(Target::Missing),
            Value::Null => Target::Blocked,
            _ => Target::Missing,
        }
    }

    fn applies(&self, condition: &str) -> bool {
        matches!(condition, "types" | "node" | "default")
            || condition == self.mode
            || condition
                .strip_prefix("types@")
                .is_some_and(|range| npm_semver_range_matches(TYPESCRIPT_VERSION, range))
    }
}

/// The value of the most specific pattern key that matches `specifier`, with
/// the text that `*` stands for. The longest text before `*` goes first.
fn matching_pattern<'v, 's>(
    map: &'v Map<String, Value>,
    specifier: &'s str,
) -> Option<(&'v Value, &'s str)> {
    map.iter()
        .filter_map(|(pattern, value)| {
            let (prefix, suffix) = pattern.split_once('*')?;
            let capture = specifier.strip_prefix(prefix)?.strip_suffix(suffix)?;
            Some(((prefix.len(), pattern.len()), (value, capture)))
        })
        .max_by_key(|(rank, _)| *rank)
        .map(|(_, found)| found)
}

/// The file at `path` with the extensions of TypeScript, else the entry of the
/// directory at `path`.
fn file_or_directory(path: &Path) -> Option<PathBuf> {
    exact_file(path)
        .or_else(|| added_extension(path))
        .or_else(|| {
            if !path.traced_is_dir() {
                return None;
            }
            directory_entry(path, &manifest(path))
        })
}

/// The entry of a directory: the `types`, `typings` or `main` field of its
/// manifest, else its `index` file.
fn directory_entry(directory: &Path, manifest: &Value) -> Option<PathBuf> {
    let field = ["typings", "types", "main"].iter().find_map(|field| {
        manifest
            .get(field)
            .and_then(Value::as_str)
            .filter(|path| !path.is_empty())
    });
    let entry = field.unwrap_or("index").trim_start_matches("./");
    through_types_versions(directory, manifest, entry)
        .or_else(|| {
            let path = join_lexically(directory, field?);
            exact_file(&path)
                .or_else(|| added_extension(&path))
                .or_else(|| added_extension(&path.join("index")))
        })
        .or_else(|| added_extension(&directory.join("index")))
}

/// Map `subpath` through the first `typesVersions` range that accepts the
/// TypeScript version.
fn through_types_versions(directory: &Path, manifest: &Value, subpath: &str) -> Option<PathBuf> {
    let (_, paths) = manifest
        .get("typesVersions")?
        .as_object()?
        .iter()
        .find(|(range, _)| npm_semver_range_matches(TYPESCRIPT_VERSION, range))?;
    let paths = paths.as_object()?;
    let (targets, capture) = paths
        .get(subpath)
        .map(|targets| (targets, ""))
        .or_else(|| matching_pattern(paths, subpath))?;
    targets
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .find_map(|target| {
            let path = join_lexically(directory, target.replacen('*', capture, 1));
            exact_file(&path)
                .or_else(|| added_extension(&path))
                .or_else(|| added_extension(&path.join("index")))
        })
}

/// `path` itself when it is a TypeScript file, else the TypeScript file for the
/// JavaScript file `path`.
fn exact_file(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_str()?;
    if TYPE_EXTENSIONS
        .iter()
        .any(|extension| name.ends_with(extension))
    {
        return path.traced_is_file().then(|| path.to_path_buf());
    }
    let (stem, replacements) =
        REPLACED_EXTENSIONS
            .iter()
            .find_map(|(javascript, replacements)| {
                Some((name.strip_suffix(javascript)?, replacements))
            })?;
    first_file(path, stem, replacements)
}

fn added_extension(path: &Path) -> Option<PathBuf> {
    first_file(path, path.file_name()?.to_str()?, &ADDED_EXTENSIONS)
}

fn first_file(path: &Path, stem: &str, extensions: &[&str]) -> Option<PathBuf> {
    extensions
        .iter()
        .map(|extension| path.with_file_name(format!("{stem}{extension}")))
        .find(|candidate| candidate.traced_is_file())
}

/// The manifest of `directory`, or `null` when it has none.
fn manifest(directory: &Path) -> Value {
    read_trace::read_to_string(directory.join("package.json"))
        .ok()
        .and_then(|content| serde_json::from_str(&content).ok())
        .unwrap_or_default()
}

/// `base` joined with `relative`, without `.` and `..` parts.
fn join_lexically(base: &Path, relative: impl AsRef<Path>) -> PathBuf {
    let mut joined = base.to_path_buf();
    for part in relative.as_ref().components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                joined.pop();
            }
            part => joined.push(part),
        }
    }
    joined
}

#[cfg(test)]
#[cfg(not(miri))]
mod tests {
    use super::*;

    fn write(root: &Path, path: &str, content: &str) {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
        std::fs::write(path, content).expect("file");
    }

    /// Each case is one package layout, with the file that TypeScript selects.
    /// A competing file shows that the order of the lookup counts.
    #[test]
    fn finds_the_declaration_file_of_each_package_layout() {
        let cases: [(&str, &str, &[&str], Option<&str>); 10] = [
            (
                "conditions",
                r#"{"types":"old.d.ts","exports":{".":{"require":{"types":"./c.d.cts"},"import":{"types":"./e.d.mts"}}}}"#,
                &["c.d.cts", "e.d.mts", "old.d.ts"],
                Some("e.d.mts"),
            ),
            // The `types` target has no file for a subpath with an extension,
            // so the next condition gives the file.
            (
                "wildcard/r.js",
                r#"{"exports":{"./*":{"types":"./out/*.d.ts","import":"./out/*"}}}"#,
                &["out/r.js", "out/r.d.ts"],
                Some("out/r.d.ts"),
            ),
            (
                "versions",
                r#"{"types":"index.d.ts","typesVersions":{"<4":{"*":["old/*"]},"*":{"*":["new/*"]}}}"#,
                &["index.d.ts", "old/index.d.ts", "new/index.d.ts"],
                Some("new/index.d.ts"),
            ),
            // `moduleResolution: node10` reads a subpath that `exports` hides.
            (
                "closed/dist/router",
                r#"{"exports":{".":"./index.js"}}"#,
                &["dist/router.d.ts"],
                Some("dist/router.d.ts"),
            ),
            (
                "source",
                r#"{"main":"lib/a.js"}"#,
                &["lib/a.js", "lib/a.ts", "lib/a.d.ts"],
                Some("lib/a.ts"),
            ),
            (
                "directory/sub",
                "{}",
                &["sub/index.d.ts"],
                Some("sub/index.d.ts"),
            ),
            (
                "@scope/plain",
                r#"{"main":"index.js"}"#,
                &["index.js", "../../@types/scope__plain/index.d.ts"],
                Some("../../@types/scope__plain/index.d.ts"),
            ),
            // The `types` field that `exports` hides goes after `@types`.
            (
                "hidden",
                r#"{"types":"old.d.ts","exports":"./index.js"}"#,
                &["index.js", "old.d.ts", "../@types/hidden/index.d.ts"],
                Some("../@types/hidden/index.d.ts"),
            ),
            ("untyped", r#"{"main":"index.js"}"#, &["index.js"], None),
            (
                "blocked/internal",
                r#"{"exports":{"./internal":null}}"#,
                &["index.d.ts"],
                None,
            ),
        ];
        let directory = tempfile::tempdir().expect("project");
        let root = dunce::canonicalize(directory.path()).expect("root");
        let modules = root.join("node_modules");
        for (specifier, manifest, files, expected) in cases {
            let package = extract_package_name(specifier);
            write(&modules, &format!("{package}/package.json"), manifest);
            for file in files {
                write(&modules, &format!("{package}/{file}"), "");
            }
            assert_eq!(
                resolve_type_declaration(&root.join("src/index.ts"), specifier),
                expected.map(|file| join_lexically(&modules.join(package), file)),
                "{specifier}"
            );
        }
        assert_eq!(
            resolve_type_declaration(&root.join("src/index.cts"), "conditions"),
            Some(modules.join("conditions/c.d.cts")),
            "a CommonJS file"
        );
    }
}
