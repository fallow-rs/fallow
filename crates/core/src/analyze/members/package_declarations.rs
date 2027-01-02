//! The members of a type that an installed package declares.
//!
//! Extraction covers project files only, so the member pass knows nothing
//! about an interface or a base class of a package. This module reads the
//! declaration files of the package on demand. It follows `extends` clauses,
//! type aliases, imports and re-exports, also into other packages, and it adds
//! the `declare module` blocks of the project.
//!
//! A file is read only when it is inside the project root or in a
//! `node_modules` directory, which can be above the root in a monorepo.

use std::ffi::{OsStr, OsString};
use std::hash::Hash;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use fallow_graph::resolve::resolve_type_declaration;
use rustc_hash::{FxHashMap, FxHashSet};

use super::SourceOverrides;
use super::declaration_file::{
    DeclarationFile, ExportTarget, ImportedType, KeyFilter, ParentTarget, ambient_module, qualified,
};

/// The most declarations, imports and exports that one lookup visits. A real type tree
/// stays far below it. A lookup that reaches it gives an open type.
const MAX_LOOKUP_STEPS: usize = 1024;

/// The members of a package type.
#[derive(Debug, Default, Clone)]
pub(super) struct TypeMembers {
    pub(super) names: FxHashSet<String>,
    /// Set when the type can have members that `names` does not hold: a
    /// declaration is missing, or its form is not readable, such as a mapped
    /// type. The set holds the keys that the type certainly does not have.
    open_except: Option<FxHashSet<String>>,
    /// A declaration of the type exists.
    pub(super) is_declared: bool,
}

impl TypeMembers {
    /// Whether the type can have the member `name` without a known
    /// declaration of it.
    pub(super) fn may_have(&self, name: &str) -> bool {
        self.open_except
            .as_ref()
            .is_some_and(|dropped| !dropped.contains(name))
    }

    /// Add the members of `other` that each filter keeps.
    pub(super) fn add(&mut self, other: &Self, filters: &[KeyFilter], can_open: bool) {
        self.add_names(other.names.iter().map(String::as_str), filters);
        if let Some(dropped) = other.open_except.as_ref().filter(|_| can_open) {
            self.add_unknown(dropped.iter(), filters);
        }
    }

    /// Add the unknown members of a type that does not have the keys in
    /// `dropped`. `Pick` with literal keys names the members.
    fn add_unknown<'k>(
        &mut self,
        dropped: impl Iterator<Item = &'k String>,
        filters: &[KeyFilter],
    ) {
        let mut dropped: FxHashSet<String> = dropped.cloned().collect();
        let mut picked = None;
        for filter in filters {
            match filter {
                KeyFilter::Only(keys) => picked = Some(keys),
                KeyFilter::Except(keys) => dropped.extend(keys.iter().cloned()),
            }
        }
        if let Some(keys) = picked {
            let keys = keys.iter().filter(|key| !dropped.contains(*key));
            self.add_names(keys.map(String::as_str), filters);
            return;
        }
        // A key that another open part can have stays possible.
        self.open_except = Some(match self.open_except.take() {
            Some(before) => before.intersection(&dropped).cloned().collect(),
            None => dropped,
        });
    }

    /// Add the `names` that each filter keeps.
    pub(super) fn add_names<'n>(
        &mut self,
        names: impl Iterator<Item = &'n str>,
        filters: &[KeyFilter],
    ) {
        self.names.extend(
            names
                .filter(|name| filters.iter().all(|filter| filter.keeps(name)))
                .map(str::to_string),
        );
    }
}

/// The members of a global type of the runtime that package types often extend.
/// `None` when the type is not in this list.
fn global_type_members(name: &str) -> Option<&'static [&'static str]> {
    Some(match name {
        "Error" => &["name", "message", "stack", "cause"],
        "Iterable" | "AsyncIterable" | "Disposable" | "AsyncDisposable" => &[],
        "Iterator"
        | "AsyncIterator"
        | "IterableIterator"
        | "AsyncIterableIterator"
        | "Generator"
        | "AsyncGenerator" => &["next", "return", "throw"],
        "PromiseLike" => &["then"],
        "EventListenerObject" => &["handleEvent"],
        _ => return None,
    })
}

/// Values that are made once for each key, also when many threads ask.
struct OnceMap<K, V>(Mutex<FxHashMap<K, Arc<OnceLock<V>>>>);

impl<K, V> Default for OnceMap<K, V> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}

impl<K: Eq + Hash, V: Clone> OnceMap<K, V> {
    fn get_or_init(&self, key: K, make: impl FnOnce() -> V) -> V {
        let slot = {
            let mut slots = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            Arc::clone(slots.entry(key).or_default())
        };
        slot.get_or_init(make).clone()
    }
}

/// The directory and the extension of an importing file. The lookup of a
/// specifier depends on nothing else of the file.
type Importer = (PathBuf, Option<OsString>);

fn importer(file: &Path) -> Importer {
    (
        file.parent().unwrap_or(file).to_path_buf(),
        file.extension().map(OsStr::to_os_string),
    )
}

/// A declared type, by its file and its dotted name in that file.
type DeclaredType = (PathBuf, String);

/// Reads declaration files and keeps each parsed file for the run.
pub(super) struct PackageDeclarations<'s> {
    root: PathBuf,
    /// The project files that can have a `declare module "x"` block.
    ambient_files: Vec<PathBuf>,
    /// Source text that replaces the file on disk.
    pub(super) source_overrides: Option<&'s SourceOverrides>,
    /// The blocks of `ambient_files` that add members to a package type.
    augmentations: OnceLock<FxHashMap<DeclaredType, Vec<DeclaredType>>>,
    /// The declaration file of a specifier.
    resolved: OnceMap<(Importer, String), Option<PathBuf>>,
    files: OnceMap<PathBuf, Option<Arc<DeclarationFile>>>,
    members: OnceMap<(Importer, ImportedType), Arc<TypeMembers>>,
}

impl PackageDeclarations<'_> {
    pub(super) fn new(root: &Path, ambient_files: Vec<PathBuf>) -> Self {
        Self {
            root: root.to_path_buf(),
            ambient_files,
            source_overrides: None,
            augmentations: OnceLock::new(),
            resolved: OnceMap::default(),
            files: OnceMap::default(),
            members: OnceMap::default(),
        }
    }

    /// The members of the type that `from_file` imports.
    pub(super) fn members(&self, from_file: &Path, imported: &ImportedType) -> Arc<TypeMembers> {
        self.members
            .get_or_init((importer(from_file), imported.clone()), || {
                Arc::new(Lookup::new(self).members(from_file, imported))
            })
    }

    /// The declarations of the file at `path`.
    pub(super) fn file(&self, path: &Path) -> Option<Arc<DeclarationFile>> {
        self.files.get_or_init(path.to_path_buf(), || {
            DeclarationFile::read_with_overrides(path, self.source_overrides).map(Arc::new)
        })
    }

    fn resolve(&self, from_file: &Path, source: &str) -> Option<PathBuf> {
        self.resolved
            .get_or_init((importer(from_file), source.to_string()), || {
                resolve_type_declaration(from_file, source).filter(|path| self.may_read(path))
            })
    }

    fn may_read(&self, path: &Path) -> bool {
        path.starts_with(&self.root)
            || path
                .components()
                .any(|part| part.as_os_str() == "node_modules")
    }

    /// The project files that declare the whole module `source`. TypeScript then
    /// does not read the package.
    fn ambient_declarations(&self, source: &str) -> impl Iterator<Item = &Path> {
        self.ambient_files
            .iter()
            .filter(move |path| {
                self.file(path).is_some_and(|file| {
                    !file.is_module && file.ambient_modules.iter().any(|module| module == source)
                })
            })
            .map(PathBuf::as_path)
    }

    /// The project declarations that merge into each package type.
    fn augmentations(&self) -> &FxHashMap<DeclaredType, Vec<DeclaredType>> {
        self.augmentations.get_or_init(|| {
            let mut merged: FxHashMap<DeclaredType, Vec<DeclaredType>> = FxHashMap::default();
            for path in &self.ambient_files {
                let Some(file) = self.file(path).filter(|file| file.is_module) else {
                    continue;
                };
                for source in &file.ambient_modules {
                    let scope = ambient_module(source);
                    for name in file.types.keys() {
                        let Some(name) = name
                            .strip_prefix(scope.as_str())
                            .and_then(|name| name.strip_prefix('.'))
                        else {
                            continue;
                        };
                        let export: Vec<String> = name.split('.').map(str::to_string).collect();
                        let target = Lookup::new(self)
                            .imported(path, source, &export)
                            .filter(|(target, _)| target != path);
                        if let Some(target) = target {
                            merged
                                .entry(target)
                                .or_default()
                                .push((path.clone(), qualified(&scope, name)));
                        }
                    }
                }
            }
            merged
        })
    }
}

/// One walk over the declarations of a type.
struct Lookup<'a> {
    declarations: &'a PackageDeclarations<'a>,
    /// The exports that the walk follows now. An export that is already in it
    /// is a cycle.
    open_exports: Vec<(PathBuf, Vec<String>)>,
    steps: usize,
}

impl<'a> Lookup<'a> {
    fn new(declarations: &'a PackageDeclarations<'a>) -> Self {
        Self {
            declarations,
            open_exports: Vec::new(),
            steps: 0,
        }
    }

    fn members(&mut self, from_file: &Path, imported: &ImportedType) -> TypeMembers {
        let mut members = TypeMembers::default();
        let Some(declared) = self.imported(from_file, &imported.source, &imported.path) else {
            members.add_unknown(std::iter::empty(), &[]);
            return members;
        };
        members.is_declared = true;
        let mut visited: FxHashSet<(DeclaredType, Vec<KeyFilter>)> = FxHashSet::default();
        let mut pending: Vec<(DeclaredType, Vec<KeyFilter>)> = vec![(declared, Vec::new())];
        while let Some((declared, filters)) = pending.pop() {
            if !visited.insert((declared.clone(), filters.clone())) {
                continue;
            }
            if !self.step() {
                members.add_unknown(std::iter::empty(), &[]);
                break;
            }
            let (path, name) = &declared;
            let file = self.declarations.file(path);
            let Some(shape) = file.as_ref().and_then(|file| file.types.get(name)) else {
                members.add_unknown(std::iter::empty(), &filters);
                continue;
            };
            members.add_names(
                shape.members.iter().map(|member| member.name.as_str()),
                &filters,
            );
            if shape.is_open {
                members.add_unknown(shape.dropped.iter(), &filters);
            }
            for parent in &shape.parents {
                let filters = [filters.as_slice(), &parent.filters].concat();
                let target = match &parent.target {
                    ParentTarget::Name(parent) => self.local(path, parent, name),
                    ParentTarget::Import(import) => {
                        self.imported(path, &import.source, &import.path)
                    }
                };
                if let Some(target) = target {
                    pending.push((target, filters));
                } else if let ParentTarget::Name(parent) = &parent.target
                    && !file.as_ref().is_some_and(|file| file.imports_name(parent))
                    && let Some(names) = global_type_members(parent)
                {
                    members.add_names(names.iter().copied(), &filters);
                } else {
                    members.add_unknown(std::iter::empty(), &filters);
                }
            }
            if let Some(added) = self.declarations.augmentations().get(&declared) {
                pending.extend(added.iter().map(|added| (added.clone(), filters.clone())));
            }
        }
        members
    }

    /// Count one step. `false` when the lookup is at its limit.
    fn step(&mut self) -> bool {
        self.steps += 1;
        self.steps <= MAX_LOOKUP_STEPS
    }

    /// The declaration behind the export `path` of the module `source`. The
    /// project can declare the module or the export in a `declare module`
    /// block.
    fn imported(&mut self, from: &Path, source: &str, path: &[String]) -> Option<DeclaredType> {
        if !self.step() {
            return None;
        }
        let declarations = self.declarations;
        let mut ambient = declarations.ambient_declarations(source).peekable();
        if ambient.peek().is_some() {
            return ambient.find_map(|file| self.ambient_export(file, source, path));
        }
        declarations
            .resolve(from, source)
            .and_then(|target| self.module_export(&target, source, path))
            .or_else(|| {
                declarations
                    .ambient_files
                    .iter()
                    .find_map(|file| self.ambient_export(file, source, path))
            })
    }

    /// The declaration behind the export `path` of `target`, the declaration
    /// file of the module `source`. The file can declare the module in a
    /// `declare module` block.
    fn module_export(
        &mut self,
        target: &Path,
        source: &str,
        path: &[String],
    ) -> Option<DeclaredType> {
        self.exported(target, path)
            .or_else(|| self.ambient_export(target, source, path))
    }

    fn ambient_export(&self, file: &Path, source: &str, path: &[String]) -> Option<DeclaredType> {
        let name = join(&ambient_module(source), path);
        self.declarations
            .file(file)?
            .types
            .contains_key(&name)
            .then(|| (file.to_path_buf(), name))
    }

    /// The declaration behind the export `path` of the file `file_path`.
    fn exported(&mut self, file_path: &Path, path: &[String]) -> Option<DeclaredType> {
        let export = (file_path.to_path_buf(), path.to_vec());
        if !self.step() || self.open_exports.contains(&export) {
            return None;
        }
        self.open_exports.push(export);
        let declared = self.follow_export(file_path, path);
        self.open_exports.pop();
        declared
    }

    fn follow_export(&mut self, file_path: &Path, path: &[String]) -> Option<DeclaredType> {
        let file = self.declarations.file(file_path)?;
        let Some((head, rest)) = path.split_first() else {
            // `import Server = require("server")` names the module itself.
            return self.local(file_path, file.export_assignment.as_deref()?, "");
        };
        match file.exports.get(head) {
            Some(ExportTarget::Local(local)) => {
                return self.local(file_path, &join(local, rest), "");
            }
            Some(ExportTarget::From(imported)) => {
                return self.through_import(file_path, imported, rest);
            }
            None => {}
        }
        let name = join(head, rest);
        if file.exports_name(head) {
            return file
                .types
                .contains_key(&name)
                .then(|| (file_path.to_path_buf(), name));
        }
        if let Some(assigned) = &file.export_assignment {
            let below = if head == "default" { rest } else { path };
            return self.local(file_path, &join(assigned, below), "");
        }
        // `export *` does not pass on the default export.
        if head == "default" {
            return None;
        }
        file.stars
            .iter()
            .find_map(|source| self.imported(file_path, source, path))
    }

    /// The declaration that the dotted `name` means in `file_path`, from the
    /// scope of the declaration `scope`.
    fn local(&mut self, file_path: &Path, name: &str, scope: &str) -> Option<DeclaredType> {
        if !self.step() {
            return None;
        }
        let file = self.declarations.file(file_path)?;
        if let Some(declared) = file.declared_name(name, scope) {
            return Some((file_path.to_path_buf(), declared));
        }
        let mut segments = name.split('.').map(str::to_string);
        let imported = file.imports.get(&segments.next()?)?;
        let rest: Vec<String> = segments.collect();
        self.through_import(file_path, imported, &rest)
    }

    fn through_import(
        &mut self,
        file_path: &Path,
        imported: &ImportedType,
        rest: &[String],
    ) -> Option<DeclaredType> {
        let path: Vec<String> = imported.path.iter().chain(rest).cloned().collect();
        self.imported(file_path, &imported.source, &path)
    }
}

fn join(head: &str, rest: &[String]) -> String {
    std::iter::once(head)
        .chain(rest.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(".")
}
