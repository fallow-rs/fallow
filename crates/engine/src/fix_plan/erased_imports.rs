//! Which imports of a removed export have no module to load at run time.
//!
//! `fallow fix` replaces `import { a } from './a'` with `import './a'` when it
//! removes the last binding, so that the module still runs. An import that
//! TypeScript erases never loaded a module. A bare import in its place adds a
//! load that can fail, for example `import 'estree'` when only
//! `@types/estree` is installed.

use std::path::{Path, PathBuf};

use rustc_hash::{FxHashMap, FxHashSet};

use super::SourceReader;
use crate::installed_package::{has_only_types, types_package_name};
use crate::module_graph::{ImportTarget, NamedImport, NamedReExport};
use crate::post_edit::SourceFacts;

/// The import and re-export targets of the project files, by reader.
pub(super) struct ErasedImports<'a> {
    /// The package names that each file imports, as `(file, package)`. A
    /// package can also be a workspace package of the project.
    packages: FxHashSet<(&'a Path, &'a str)>,
    /// The local names that each file imports from a project file.
    project_locals: FxHashSet<(&'a Path, &'a str)>,
    /// Keyed by the re-exporting file and the name that it exports. The graph
    /// also records `import { a } from './a'; export { a };` as a re-export.
    re_exports: FxHashMap<(&'a Path, &'a str), Source<'a>>,
    /// Keyed by the importing file and the local name.
    imports: FxHashMap<(&'a Path, &'a str), Source<'a>>,
    reader: &'a dyn SourceReader,
}

/// The export that an import or a re-export reads.
#[derive(Clone, Copy)]
struct Source<'a> {
    path: &'a Path,
    name: &'a str,
    target: ImportTarget,
}

impl<'a> ErasedImports<'a> {
    pub(super) fn new(
        re_exports: &'a [NamedReExport],
        imports: &'a [NamedImport],
        package_imports: &'a [(PathBuf, String)],
        project_locals: &'a [(PathBuf, String)],
        reader: &'a dyn SourceReader,
    ) -> Self {
        Self {
            reader,
            packages: names_by_file(package_imports),
            project_locals: names_by_file(project_locals),
            re_exports: sources_by_name(re_exports.iter().map(|re_export| {
                let key = (re_export.path.as_path(), re_export.exported_name.as_str());
                let source = Source {
                    path: &re_export.source_path,
                    name: &re_export.imported_name,
                    target: re_export.target,
                };
                (key, source)
            })),
            imports: sources_by_name(imports.iter().map(|import| {
                let key = (import.path.as_path(), import.local_name.as_str());
                let source = Source {
                    path: &import.source_path,
                    name: &import.imported_name,
                    target: import.target,
                };
                (key, source)
            })),
        }
    }

    /// The target of the export `name` of the file at `path`, when the file
    /// re-exports it from another project file.
    pub(super) fn re_export_target(&self, path: &Path, name: &str) -> Option<ImportTarget> {
        let source = self.re_exports.get(&(path, name))?;
        Some(self.checked_target(*source))
    }

    /// The target of the import binding `local` of the file at `path`, when it
    /// comes from another project file. A binding without a known target, such
    /// as a namespace import, is a value.
    pub(super) fn import_target(&self, path: &Path, local: &str) -> Option<ImportTarget> {
        let key = (path, local);
        let of_project = || self.project_locals.contains(&key);
        self.imports
            .get(&key)
            .map(|source| self.checked_target(*source))
            .or_else(|| of_project().then_some(ImportTarget::Value))
    }

    /// The target of `source`, after a check of a type against the text of the
    /// module that declares it. The graph keeps only the type when a module
    /// has `interface Foo {}` and `export { Foo } from 'package'`.
    fn checked_target(&self, source: Source<'a>) -> ImportTarget {
        const MAX_CHAIN: usize = 32;
        if source.target != ImportTarget::Type {
            return source.target;
        }
        let declaring = std::iter::successors(Some(source), |source| {
            self.re_exports.get(&(source.path, source.name)).copied()
        })
        .take(MAX_CHAIN)
        .last()
        .unwrap_or(source);
        let is_only_a_type = self
            .reader
            .read(declaring.path)
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .and_then(|text| SourceFacts::collect(declaring.path, &text))
            .is_some_and(|facts| facts.import_is_erased(declaring.name));
        if is_only_a_type {
            ImportTarget::Type
        } else {
            ImportTarget::Value
        }
    }

    /// Whether `export { names } from 'specifier'` in the file at `path` loads
    /// no module.
    pub(super) fn re_export_loads_no_module(
        &self,
        path: &Path,
        specifier: &str,
        names: &[String],
    ) -> bool {
        let targets: Vec<_> = names
            .iter()
            .map(|name| self.re_export_target(path, name))
            .collect();
        self.loads_no_module(path, specifier, &targets)
    }

    /// Whether a value import or re-export of `specifier` in the file at
    /// `path` loads no module. `targets` holds the target of each name that
    /// the statement binds without the `type` modifier.
    ///
    /// TypeScript erases such a statement when each name is only a type. With
    /// `verbatimModuleSyntax` it does not, but that option rejects an unmarked
    /// import of a type. A JavaScript file keeps each statement.
    pub(super) fn loads_no_module(
        &self,
        path: &Path,
        specifier: &str,
        targets: &[Option<ImportTarget>],
    ) -> bool {
        if !oxc_span::SourceType::from_path(path).is_ok_and(|source| source.is_typescript()) {
            return false;
        }
        if targets.iter().any(Option::is_some) {
            return targets.iter().all(|target| {
                matches!(
                    target,
                    Some(ImportTarget::Declarations | ImportTarget::Type)
                )
            });
        }
        let name = fallow_graph::resolve::extract_package_name(specifier);
        let imports_package = self.packages.contains(&(path, name.as_str()))
            || self
                .packages
                .contains(&(path, types_package_name(&name).as_str()));
        imports_package && has_only_types(path, specifier)
    }
}

fn names_by_file(names: &[(PathBuf, String)]) -> FxHashSet<(&Path, &str)> {
    names
        .iter()
        .map(|(path, name)| (path.as_path(), name.as_str()))
        .collect()
}

/// Index `sources` by name. One file can export a type and a value with one
/// name from two modules. The value then decides, so that its module load
/// stays.
fn sources_by_name<'a>(
    sources: impl Iterator<Item = ((&'a Path, &'a str), Source<'a>)>,
) -> FxHashMap<(&'a Path, &'a str), Source<'a>> {
    let mut by_name = FxHashMap::default();
    for (key, source) in sources {
        by_name
            .entry(key)
            .and_modify(|known| {
                if source.target == ImportTarget::Value {
                    *known = source;
                }
            })
            .or_insert(source);
    }
    by_name
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A statement stays when one of its names can be a value, or when the
    /// file is JavaScript.
    #[test]
    fn a_statement_goes_only_when_each_name_is_a_type() {
        let path = PathBuf::from("src/a.ts");
        let source_path = PathBuf::from("src/b.ts");
        let text = "export interface Type {}\nexport interface Both {}\n\
                    export interface Hidden {}\nexport { Hidden } from 'package';\n\
                    export declare namespace Ambient { const a: number }\n";
        let reader = |_: &Path| Ok(text.as_bytes().to_vec());
        let import = |local: &str, target| NamedImport {
            path: path.clone(),
            source_path: source_path.clone(),
            imported_name: local.to_owned(),
            local_name: local.to_owned(),
            target,
        };
        let imports = [
            import("Type", ImportTarget::Type),
            import("Hidden", ImportTarget::Type),
            import("Ambient", ImportTarget::Type),
            import("Both", ImportTarget::Value),
            import("Both", ImportTarget::Type),
        ];
        let locals = ["Type", "Namespace"].map(|local| (path.clone(), local.to_owned()));
        let erased = ErasedImports::new(&[], &imports, &[], &locals, &reader);
        let goes = |file: &str, names: &[&str]| {
            let targets: Vec<_> = names
                .iter()
                .map(|name| erased.import_target(&path, name))
                .collect();
            erased.loads_no_module(Path::new(file), "./b", &targets)
        };
        assert!(goes("src/a.ts", &["Type"]));
        assert!(!goes("src/a.js", &["Type"]));
        for value in ["Both", "Hidden", "Ambient", "Namespace"] {
            assert!(!goes("src/a.ts", &[value]), "{value}");
            assert!(!goes("src/a.ts", &["Type", value]), "{value}");
        }
    }
}
