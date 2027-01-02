//! Class members that a package type or a project contract requires.
//!
//! Code in a package calls the members of an interface or a base class that
//! the package declares. A project base class calls its `abstract` members,
//! and an implemented project type alias, utility type, namespace interface,
//! or class requires its non-optional members. No call site on the class reads
//! them, so they look unused. This module finds each required member in the
//! heritage of a class, also through a project interface, a project base
//! class, a type alias, and a re-export.
//!
//! The declaration file of the package gives the member names. A member that
//! it does not name is still reported. When a package interface is not
//! readable, for example because the package is not installed, no public
//! instance member of the class is a certain finding. An interface that a
//! `usedClassMembers` rule or a built-in hook list describes needs no
//! declaration file.
//!
//! The extracted facts of a module do not hold type aliases, qualified parents
//! or `Pick` keys. So the walk reads the heritage from the project file itself.
//! A component file is not plain TypeScript, and there the facts must do.

use std::sync::{Arc, OnceLock};

use super::ancestor_heritage::project_parents;
use super::declaration_file::{
    DeclarationFile, ExportTarget, ImportedType, KeyFilter, Need, Optionality, ParentTarget,
    ParentType, TypeShape,
};
use super::external_override::is_external_target;
use super::lifecycle::has_built_in_hooks;
use super::package_declarations::{PackageDeclarations, TypeMembers};
use super::*;
use crate::resolve::ResolveResult;
use fallow_types::extract::{ClassHeritageInfo, ImportedName};

/// The most project types that the walk for one class visits.
const MAX_WALK_NODES: usize = 256;

/// The members that package types, abstract base classes, and implemented
/// project types require from one class.
#[derive(Debug, Default)]
pub(super) struct PackageContract {
    required: TypeMembers,
}

impl PackageContract {
    /// Whether a package type, an abstract base class, or an implemented
    /// project type requires `member`, so that a finding on it is not
    /// certain. A type constrains instance members only, and an interface has
    /// no protected members.
    pub(super) fn keeps(&self, member: &MemberInfo) -> bool {
        !member.is_static
            && (self.required.names.contains(&member.name)
                || (!member.is_protected && self.required.may_have(&member.name)))
    }
}

/// How a class names a type in its heritage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Heritage {
    /// An `implements` clause. The class must have each required member, so a
    /// package type that is not readable makes the contract open.
    Interface,
    /// An `extends` clause. Only a member that a package declaration names or
    /// an `abstract` member of a project base class counts.
    Class,
    /// An interface whose members a rule or a built-in hook list names. Required
    /// project members still count, but an unreadable package type does not
    /// open the contract.
    Named,
}

/// Finds the package types in the heritage of a class on demand.
pub(super) struct PackageContracts<'a> {
    graph: &'a ModuleGraph,
    modules: &'a [ModuleInfo],
    indexes: MemberPassIndexes<'a>,
    parent_to_children: FxHashMap<ExportKey, Vec<ExportKey>>,
    parents: OnceLock<FxHashMap<ExportKey, Vec<ExportKey>>>,
    module_by_id: OnceLock<FxHashMap<FileId, &'a ModuleInfo>>,
    declarations: PackageDeclarations<'a>,
    /// The scoped `usedClassMembers` rules with an interface name.
    interface_rules: Vec<(&'a str, &'a ScopedUsedClassMemberRule)>,
}

impl<'a> PackageContracts<'a> {
    pub(super) fn new(
        root: &Path,
        graph: &'a ModuleGraph,
        modules: &'a [ModuleInfo],
        indexes: MemberPassIndexes<'a>,
        parent_to_children: FxHashMap<ExportKey, Vec<ExportKey>>,
        rules: impl Iterator<Item = &'a UsedClassMemberRule>,
    ) -> Self {
        let interface_rules = rules
            .filter_map(|rule| match rule {
                UsedClassMemberRule::Scoped(rule) => Some((rule.implements.as_deref()?, rule)),
                UsedClassMemberRule::Name(_) => None,
            })
            .collect();
        // A declaration file without an import or an export declares a module
        // instead of an augmentation, and extraction records no fact for it.
        let ambient_files = modules
            .iter()
            .filter_map(|module| {
                let path = &indexes.module_by_id.get(&module.file_id)?.path;
                let declares_modules = !module.type_package_references().is_empty()
                    || fallow_graph::graph::is_declaration_file_path(path);
                declares_modules.then(|| path.clone())
            })
            .collect();
        Self {
            graph,
            modules,
            indexes,
            parent_to_children,
            parents: OnceLock::new(),
            module_by_id: OnceLock::new(),
            declarations: PackageDeclarations::new(root, ambient_files),
            interface_rules,
        }
    }

    /// Read the override text of a declaration file instead of the disk text.
    pub(super) fn with_source_overrides(
        mut self,
        source_overrides: Option<&'a SourceOverrides>,
    ) -> Self {
        self.declarations.source_overrides = source_overrides;
        self
    }

    /// The direct project base classes of each exported class.
    pub(super) fn parents(&self) -> &FxHashMap<ExportKey, Vec<ExportKey>> {
        self.parents.get_or_init(|| {
            project_parents(
                self.graph,
                self.modules,
                &self.indexes,
                &self.parent_to_children,
            )
        })
    }

    /// The package contract of the class at `key`, with the contracts that it
    /// inherits from its project base classes.
    pub(super) fn for_class(
        &self,
        key: &ExportKey,
        interfaces: &RequiredTypeMemberIndex,
    ) -> PackageContract {
        let parents = self.parents();
        let mut visited: FxHashSet<&ExportKey> = FxHashSet::default();
        let mut classes: Vec<(FileId, &ClassHeritageInfo)> = Vec::new();
        let mut pending = vec![key];
        while let Some(class) = pending.pop() {
            if !visited.insert(class) {
                continue;
            }
            if let Some(heritage) = self.heritage(class) {
                classes.push((class.file_id, heritage));
            }
            pending.extend(parents.get(class).into_iter().flatten());
        }
        let mut walk = ContractWalk {
            contracts: self,
            interfaces,
            described_interfaces: self.described_interfaces(&classes),
            visited: FxHashSet::default(),
            required: TypeMembers::default(),
        };
        for (file, heritage) in classes {
            walk.add_class(file, heritage);
        }
        PackageContract {
            required: walk.required,
        }
    }

    /// The interfaces whose members a rule names for a class with the heritage
    /// in `classes`. A rule can also ask for a base class.
    fn described_interfaces(&self, classes: &[(FileId, &ClassHeritageInfo)]) -> FxHashSet<&'a str> {
        self.interface_rules
            .iter()
            .filter(|(_, rule)| {
                rule.extends.as_ref().is_none_or(|base| {
                    classes.iter().any(|(_, heritage)| {
                        heritage.super_class.as_ref() == Some(base)
                            || heritage.local_base_extends.contains(base)
                    })
                })
            })
            .map(|(interface, _)| *interface)
            .collect()
    }

    fn module(&self, file: FileId) -> Option<&'a ModuleInfo> {
        self.module_by_id
            .get_or_init(|| {
                self.modules
                    .iter()
                    .map(|module| (module.file_id, module))
                    .collect()
            })
            .get(&file)
            .copied()
    }

    fn heritage(&self, class: &ExportKey) -> Option<&'a ClassHeritageInfo> {
        self.module(class.file_id)?
            .class_heritage
            .iter()
            .find(|heritage| heritage.export_name == class.export_name)
    }

    /// The local name of the class that `file` exports as `export_name`.
    fn local_class_name(&self, file: FileId, export_name: &str) -> Option<&'a str> {
        self.module(file)?
            .exports
            .iter()
            .find(|export| export.name.matches_str(export_name))?
            .local_name()
    }
}

/// How the walk reached a type: the clause, the keys that the `Pick` and
/// `Omit` types on the way keep, and the outer `Partial` or `Required`
/// wrapper.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Reach {
    heritage: Heritage,
    filters: Vec<KeyFilter>,
    optionality: Optionality,
}

impl Reach {
    fn direct(heritage: Heritage) -> Self {
        Self {
            heritage,
            filters: Vec::new(),
            optionality: Optionality::Declared,
        }
    }

    fn through(&self, parent: &ParentType) -> Self {
        Self {
            heritage: self.heritage,
            filters: [&self.filters, parent.filters.as_slice()].concat(),
            optionality: self.optionality.around(parent.optionality),
        }
    }

    fn requires(&self, need: Need) -> bool {
        match need.under(self.optionality) {
            Need::Optional => false,
            Need::Implementer => self.heritage != Heritage::Class,
            Need::Subclass => true,
        }
    }
}

/// The walk from the heritage of a class to the package types behind it.
struct ContractWalk<'w, 'a> {
    contracts: &'w PackageContracts<'a>,
    interfaces: &'w RequiredTypeMemberIndex,
    described_interfaces: FxHashSet<&'a str>,
    visited: FxHashSet<(FileId, String, Reach)>,
    required: TypeMembers,
}

impl<'a> ContractWalk<'_, 'a> {
    fn add_class(&mut self, file: FileId, heritage: &ClassHeritageInfo) {
        let bases: Vec<&String> = heritage
            .super_class
            .iter()
            .chain(&heritage.local_base_extends)
            .collect();
        let interfaces: Vec<&String> = heritage
            .implements
            .iter()
            .chain(&heritage.local_base_implements)
            .collect();
        for name in &bases {
            self.add_local(file, name, &Reach::direct(Heritage::Class));
        }
        if bases.is_empty() && interfaces.is_empty() {
            return;
        }
        let name = self
            .contracts
            .local_class_name(file, &heritage.export_name)
            .unwrap_or(&heritage.export_name);
        if let Some(declared) = self.declaration_file(file)
            && declared.implements.contains_key(name)
        {
            self.add_declared(file, &declared, name, &Reach::direct(Heritage::Class));
            return;
        }
        for name in interfaces {
            self.add_local(file, name, &Reach::direct(Heritage::Interface));
        }
    }

    fn resolved(&self, file: FileId) -> Option<&'a ResolvedModule> {
        self.contracts.indexes.module_by_id.get(&file).copied()
    }

    fn declaration_file(&self, file: FileId) -> Option<Arc<DeclarationFile>> {
        self.contracts.declarations.file(&self.resolved(file)?.path)
    }

    /// Enter one node. `false` when the walk was there or is at its limit.
    fn enter(&mut self, file: FileId, name: String, reach: &Reach) -> bool {
        self.visited.len() < MAX_WALK_NODES && self.visited.insert((file, name, reach.clone()))
    }

    /// Follow the dotted type `name` as the module at `file` sees it.
    fn add_local(&mut self, file: FileId, name: &str, reach: &Reach) {
        let described = (reach.heritage == Heritage::Interface
            && self.described_interfaces.contains(name))
        .then(|| Reach {
            heritage: Heritage::Named,
            ..reach.clone()
        });
        let reach = described.as_ref().unwrap_or(reach);
        if !self.enter(file, name.to_string(), reach) {
            return;
        }
        let Some(resolved) = self.resolved(file) else {
            return;
        };
        let mut segments = name.split('.');
        let root = segments.next().unwrap_or(name);
        let import = resolved
            .resolved_imports
            .iter()
            .find(|import| import.info.local_name() == root);
        let Some(import) = import else {
            match self.declaration_file(file) {
                Some(declared) => self.add_declared(file, &declared, name, reach),
                None => {
                    for parent in self.interfaces.parents(file, name) {
                        self.add_local(file, parent, reach);
                    }
                }
            }
            return;
        };
        let head = match import.info.imported_name() {
            ImportedName::Named(name) => Some(name.to_string()),
            ImportedName::Default => Some("default".to_string()),
            ImportedName::Namespace => None,
            ImportedName::SideEffect => return,
        };
        let path: Vec<String> = head
            .into_iter()
            .chain(segments.map(str::to_string))
            .collect();
        self.add_target(resolved, &import.target, &import.info.source, path, reach);
    }

    /// Follow the heritage of the type or the class `name` that a project file
    /// declares, and collect its required members.
    fn add_declared(
        &mut self,
        file: FileId,
        declared: &DeclarationFile,
        name: &str,
        reach: &Reach,
    ) {
        if let Some(implements) = declared.implements.get(name) {
            let interface = Reach {
                heritage: Heritage::Interface,
                ..reach.clone()
            };
            self.add_shape(file, declared, name, implements, &interface);
        }
        if let Some(shape) = declared.types.get(name) {
            self.add_shape(file, declared, name, shape, reach);
        }
    }

    fn add_shape(
        &mut self,
        file: FileId,
        declared: &DeclarationFile,
        scope: &str,
        shape: &TypeShape,
        reach: &Reach,
    ) {
        let required = shape
            .members
            .iter()
            .filter(|member| reach.requires(member.need))
            .map(|member| member.name.as_str());
        self.required.add_names(required, &reach.filters);
        for parent in &shape.parents {
            let reach = reach.through(parent);
            match &parent.target {
                ParentTarget::Name(name) => {
                    let name = declared
                        .declared_name(name, scope)
                        .unwrap_or_else(|| name.clone());
                    // `type Local<T> = T` has the members of its argument.
                    if declared
                        .types
                        .get(&name)
                        .is_some_and(|target| target.has_parameter_parent)
                    {
                        for argument in &parent.arguments {
                            self.add_shape(file, declared, scope, argument, &reach);
                        }
                    }
                    self.add_local(file, &name, &reach);
                }
                ParentTarget::Import(imported) => {
                    if let Some(resolved) = self.resolved(file)
                        && let Some(import) = resolved
                            .resolved_imports
                            .iter()
                            .find(|import| import.info.source == imported.source)
                    {
                        self.add_target(
                            resolved,
                            &import.target,
                            &imported.source,
                            imported.path.clone(),
                            &reach,
                        );
                    }
                }
            }
        }
    }

    /// Follow the export `path` of the module that `source` resolves to.
    fn add_target(
        &mut self,
        importer: &ResolvedModule,
        target: &ResolveResult,
        source: &str,
        path: Vec<String>,
        reach: &Reach,
    ) {
        if is_external_target(target, source) {
            self.add_package_type(importer, source, path, reach, false);
        } else if let Some(target) = target.internal_file_id() {
            self.add_exported(target, &path, reach);
        }
    }

    /// Follow the export `path` of the module at `file`. An export with this
    /// name goes before each `export *`.
    fn add_exported(&mut self, file: FileId, path: &[String], reach: &Reach) {
        let Some((name, rest)) = path.split_first() else {
            return;
        };
        let Some(resolved) = self.resolved(file) else {
            return;
        };
        if let Some(export) = resolved
            .exports
            .iter()
            .find(|export| export.name.matches_str(name))
        {
            let local = export
                .local_name()
                .map(str::to_string)
                .or_else(|| self.declared_export(file, name))
                .unwrap_or_else(|| name.clone());
            let dotted = std::iter::once(local.as_str())
                .chain(rest.iter().map(String::as_str))
                .collect::<Vec<_>>()
                .join(".");
            self.add_local(file, &dotted, reach);
            return;
        }
        if !self.enter(file, format!("export {}", path.join(".")), reach) {
            return;
        }
        let explicit = resolved
            .re_exports
            .iter()
            .find(|re_export| re_export.info.exported_name == *name);
        if let Some(re_export) = explicit {
            let path = std::iter::once(&re_export.info.imported_name)
                .filter(|imported| *imported != "*")
                .chain(rest)
                .cloned()
                .collect();
            let source = &re_export.info.source;
            self.add_target(resolved, &re_export.target, source, path, reach);
            return;
        }
        if name == "default" {
            return;
        }
        for re_export in &resolved.re_exports {
            if re_export.info.exported_name != "*" {
                continue;
            }
            let source = &re_export.info.source;
            let target = &re_export.target;
            if is_external_target(target, source) {
                // The type can come from another star, so a package without a
                // declaration of it proves nothing.
                self.add_package_type(resolved, source, path.to_vec(), reach, true);
            } else {
                self.add_target(resolved, target, source, path.to_vec(), reach);
            }
        }
    }

    fn declared_export(&self, file: FileId, name: &str) -> Option<String> {
        match self.declaration_file(file)?.exports.get(name)? {
            ExportTarget::Local(local) => Some(local.clone()),
            ExportTarget::From(_) => None,
        }
    }

    fn add_package_type(
        &mut self,
        importer: &ResolvedModule,
        source: &str,
        path: Vec<String>,
        reach: &Reach,
        must_be_declared: bool,
    ) {
        let imported = ImportedType {
            source: source.to_string(),
            path,
        };
        let members = self
            .contracts
            .declarations
            .members(&importer.path, &imported);
        let can_open = reach.heritage == Heritage::Interface
            && !has_built_in_hooks(source)
            && (members.is_declared || !must_be_declared);
        self.required.add(&members, &reach.filters, can_open);
    }
}
