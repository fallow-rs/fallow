//! The type declarations of one TypeScript file, by dotted name.

use std::borrow::Cow;
use std::path::Path;

use fallow_extract::JsText;
use oxc_ast::ast::*;
use rustc_hash::{FxHashMap, FxHashSet};

use super::SourceOverrides;

/// A type that a file imports: the specifier, and the path of names below the
/// module. The first name is the export name, for example `["default"]`, or
/// `["Server", "Options"]` for the type `Server.Options`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct ImportedType {
    pub(super) source: String,
    pub(super) path: Vec<String>,
}

/// The declarations of one file. A dotted name such as `Server.Options` is the
/// type `Options` in the namespace `Server`. A name in the block
/// `declare module "x"` starts with [`ambient_module`] of `x`.
#[derive(Debug, Default)]
pub(super) struct DeclarationFile {
    pub(super) types: FxHashMap<String, TypeShape>,
    /// The `implements` clauses of each class.
    pub(super) implements: FxHashMap<String, TypeShape>,
    /// Imports by local name. A namespace import has an empty path.
    pub(super) imports: FxHashMap<String, ImportedType>,
    /// The `export { ... }` and `export default` names.
    pub(super) exports: FxHashMap<String, ExportTarget>,
    /// The sources of `export * from`.
    pub(super) stars: Vec<String>,
    /// The name in `export = name`.
    pub(super) export_assignment: Option<String>,
    /// The specifiers of the `declare module "x"` blocks.
    pub(super) ambient_modules: Vec<String>,
    /// The file has an import or an export. A `declare module "x"` block then
    /// adds to the module `x`. In another file it declares the whole module.
    pub(super) is_module: bool,
    /// The top-level names with an `export` keyword.
    exported_names: FxHashSet<String>,
    /// A declaration file without an export list or an export assignment
    /// exports each top-level declaration.
    exports_each_name: bool,
}

#[derive(Debug)]
pub(super) enum ExportTarget {
    Local(String),
    From(ImportedType),
}

/// How a wrapper type (`Partial` or `Required`) changes member optionality.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Optionality {
    #[default]
    Declared,
    Partial,
    Required,
}

impl Optionality {
    pub(super) fn around(self, inner: Self) -> Self {
        match self {
            Self::Declared => inner,
            Self::Partial | Self::Required => self,
        }
    }
}

/// Whether a class that names a type must define a member of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Need {
    /// Optional (`a?: T`).
    Optional,
    /// Required when a class `implements` the type.
    Implementer,
    /// `abstract` on a base class: required when a class `extends` or
    /// `implements` the class.
    Subclass,
}

impl Need {
    pub(super) fn under(self, optionality: Optionality) -> Self {
        match (optionality, self) {
            (Optionality::Partial, _) => Self::Optional,
            (Optionality::Required, Self::Optional) => Self::Implementer,
            (_, need) => need,
        }
    }
}

/// One member of a declared type.
#[derive(Debug)]
pub(super) struct ShapeMember {
    pub(super) name: String,
    pub(super) need: Need,
}

impl ShapeMember {
    fn required(name: String) -> Self {
        Self {
            name,
            need: Need::Implementer,
        }
    }

    fn need_of(is_optional: bool) -> Need {
        if is_optional {
            Need::Optional
        } else {
            Need::Implementer
        }
    }
}

/// The members and the parents of a type.
#[derive(Debug, Default)]
pub(super) struct TypeShape {
    pub(super) members: Vec<ShapeMember>,
    pub(super) parents: Vec<ParentType>,
    /// The type can have members that `members` and `parents` do not give.
    pub(super) is_open: bool,
    /// The keys that an open type certainly does not have, because `Omit`
    /// removes them.
    pub(super) dropped: Vec<String>,
    /// A type parameter gives members, as in `type Local<T> = T`.
    pub(super) has_parameter_parent: bool,
}

/// A type whose members another type has.
#[derive(Debug)]
pub(super) struct ParentType {
    pub(super) target: ParentTarget,
    pub(super) filters: Vec<KeyFilter>,
    pub(super) optionality: Optionality,
    pub(super) arguments: Vec<TypeShape>,
}

#[derive(Debug, Clone)]
pub(super) enum ParentTarget {
    /// A dotted name in the scope of the declaration.
    Name(String),
    /// `import("./x").Name`.
    Import(ImportedType),
}

/// The keys that `Pick` or `Omit` keeps.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum KeyFilter {
    Only(Vec<String>),
    Except(Vec<String>),
}

impl KeyFilter {
    pub(super) fn keeps(&self, key: &str) -> bool {
        match self {
            Self::Only(keys) => keys.iter().any(|kept| kept == key),
            Self::Except(keys) => keys.iter().all(|dropped| dropped != key),
        }
    }
}

/// The scope name of the block `declare module "source"`. The dots of the
/// specifier become a character that no identifier has.
pub(super) fn ambient_module(source: &str) -> String {
    format!("\"{}\"", source.replace('.', "\u{0}"))
}

/// The text that replaces the file at `path`. Package resolution can give a
/// path through a symlink, and the keys of `sources` are canonical.
fn override_text<'s>(path: &Path, sources: &'s SourceOverrides) -> Option<&'s str> {
    if sources.is_empty() {
        return None;
    }
    sources
        .get(path)
        .or_else(|| sources.get(&dunce::canonicalize(path).ok()?))
        .map(String::as_str)
}

impl DeclarationFile {
    /// Parse the file at `path`. The text in `overrides` replaces the file on
    /// disk.
    pub(super) fn read_with_overrides(
        path: &Path,
        overrides: Option<&SourceOverrides>,
    ) -> Option<Self> {
        let source = match overrides.and_then(|sources| override_text(path, sources)) {
            Some(text) => Cow::Borrowed(text),
            None => Cow::Owned(
                fallow_io::read_guard::read_to_string_bounded(
                    path,
                    fallow_io::read_guard::DEFAULT_MAX_READ_BYTES,
                )
                .ok()?,
            ),
        };
        let source_type = oxc_span::SourceType::from_path(path).ok()?;
        let file = fallow_extract::parse_bounded(&source, || {
            let allocator = oxc_allocator::Allocator::default();
            let parsed = oxc_parser::Parser::new(&allocator, &source, source_type).parse();
            if parsed.fatal_error {
                return None;
            }
            let body = &parsed.program.body;
            let names = FileNames::of(body);
            let mut reader = Reader {
                file: Self {
                    is_module: body
                        .iter()
                        .any(|statement| statement.as_module_declaration().is_some()),
                    exports_each_name: source_type.is_typescript_definition()
                        && !body.iter().any(is_export_statement),
                    ..Self::default()
                },
                names: &names,
            };
            for statement in body {
                reader.add_statement(statement, "");
            }
            Some(reader.file)
        });
        file?
    }

    /// Whether the dotted `name` starts with an import.
    pub(super) fn imports_name(&self, name: &str) -> bool {
        self.imports
            .contains_key(name.split('.').next().unwrap_or(name))
    }

    /// The full name of the declaration that the dotted `name` means in the
    /// scope of the declaration `scope`. The innermost namespace goes first.
    pub(super) fn declared_name(&self, name: &str, scope: &str) -> Option<String> {
        let mut namespace = scope.rsplit_once('.').map(|(namespace, _)| namespace);
        while let Some(current) = namespace {
            let candidate = qualified(current, name);
            if self.types.contains_key(&candidate) {
                return Some(candidate);
            }
            namespace = current.rsplit_once('.').map(|(outer, _)| outer);
        }
        self.types.contains_key(name).then(|| name.to_string())
    }

    /// Whether another module can import the top-level name `name`.
    pub(super) fn exports_name(&self, name: &str) -> bool {
        self.exports_each_name || self.exported_names.contains(name)
    }
}

/// Adds the statements of one file to its declarations.
struct Reader<'n> {
    file: DeclarationFile,
    names: &'n FileNames,
}

impl<'n> Reader<'n> {
    fn add_statement(&mut self, statement: &Statement<'_>, namespace: &str) {
        if let Some(declaration) = statement.as_declaration() {
            self.add_declaration(declaration, namespace);
        } else if let Some(module) = statement.as_module_declaration() {
            self.add_module_declaration(module, namespace);
        }
    }

    fn add_declaration(&mut self, declaration: &Declaration<'_>, namespace: &str) {
        match declaration {
            Declaration::TSInterfaceDeclaration(interface) => {
                self.add_interface(interface, namespace);
            }
            Declaration::TSTypeAliasDeclaration(alias) => {
                let scope = self.scope(alias.type_parameters.as_deref());
                self.shape(namespace, &alias.id.name)
                    .absorb(TypeShape::of(&alias.type_annotation, &scope));
            }
            Declaration::ClassDeclaration(class) => {
                if let Some(id) = &class.id {
                    self.add_class(class, namespace, &id.name);
                }
            }
            Declaration::TSNamespaceDeclaration(nested) => {
                self.add_namespace(nested, namespace);
            }
            Declaration::TSExternalModuleDeclaration(module) if namespace.is_empty() => {
                let source = module.id.value.text().into_owned();
                let scope = ambient_module(&source);
                self.file.ambient_modules.push(source);
                for statement in module.body.iter().flat_map(|body| &body.body) {
                    self.add_statement(statement, &scope);
                }
            }
            Declaration::TSImportEqualsDeclaration(import) if namespace.is_empty() => {
                self.add_import_equals(import);
            }
            _ => {}
        }
    }

    fn add_interface(&mut self, interface: &TSInterfaceDeclaration<'_>, namespace: &str) {
        let scope = self.scope(interface.type_parameters.as_deref());
        let shape = self.shape(namespace, &interface.id.name);
        shape.add_signatures(&interface.body.body, scope.names);
        for parent in &interface.extends {
            shape.absorb(TypeShape::of_reference(
                &parent.type_name,
                parent.type_arguments.as_deref(),
                &scope,
            ));
        }
    }

    fn add_class(&mut self, class: &Class<'_>, namespace: &str, name: &str) {
        let scope = self.scope(class.type_parameters.as_deref());
        let mut implements = TypeShape::default();
        for clause in &class.implements {
            implements.absorb(TypeShape::of_reference(
                &clause.expression,
                clause.type_arguments.as_deref(),
                &scope,
            ));
        }
        self.file
            .implements
            .insert(qualified(namespace, name), implements);
        self.shape(namespace, name).add_class(class, scope.names);
    }

    fn add_namespace(&mut self, declaration: &TSNamespaceDeclaration<'_>, namespace: &str) {
        let mut name = qualified(namespace, &declaration.id.name);
        let mut body = &declaration.body;
        while let TSNamespaceDeclarationBody::TSNamespaceDeclaration(nested) = body {
            name = qualified(&name, &nested.id.name);
            body = &nested.body;
        }
        if let TSNamespaceDeclarationBody::TSModuleBlock(block) = body {
            for statement in &block.body {
                self.add_statement(statement, &name);
            }
        }
    }

    fn add_import_equals(&mut self, import: &TSImportEqualsDeclaration<'_>) {
        let local = import.id.name.to_string();
        match &import.module_reference {
            TSModuleReference::ExternalModuleReference(module) => {
                self.file.imports.insert(
                    local,
                    ImportedType {
                        source: module.expression.value.text().into_owned(),
                        path: Vec::new(),
                    },
                );
            }
            TSModuleReference::IdentifierReference(target) => {
                self.shape("", &local).add_parent(target.name.to_string());
            }
            TSModuleReference::QualifiedName(target) => {
                let shape = self.shape("", &local);
                match type_name(&target.left) {
                    Some(left) => shape.add_parent(qualified(&left, &target.right.name)),
                    None => shape.is_open = true,
                }
            }
        }
    }

    fn add_module_declaration(&mut self, module: &ModuleDeclaration<'_>, namespace: &str) {
        match module {
            ModuleDeclaration::ExportDeclaration(export) => {
                if namespace.is_empty()
                    && let Some(name) = declared_name(&export.declaration)
                {
                    self.file.exported_names.insert(name.to_string());
                }
                self.add_declaration(&export.declaration, namespace);
            }
            // The other forms are module syntax of the file itself.
            _ if !namespace.is_empty() => {}
            ModuleDeclaration::ImportDeclaration(import) => self.add_import(import),
            ModuleDeclaration::ExportNamedDeclaration(export) => {
                for specifier in &export.specifiers {
                    self.file.exports.insert(
                        specifier.exported.name().to_string(),
                        ExportTarget::Local(specifier.local.name().to_string()),
                    );
                }
            }
            ModuleDeclaration::ExportFromDeclaration(export) => {
                for specifier in &export.specifiers {
                    self.file.exports.insert(
                        specifier.exported.name().to_string(),
                        ExportTarget::From(ImportedType {
                            source: export.source.value.text().into_owned(),
                            path: vec![specifier.local.name().to_string()],
                        }),
                    );
                }
            }
            ModuleDeclaration::ExportAllDeclaration(export) => {
                let source = export.source.value.text().into_owned();
                match &export.exported {
                    Some(exported) => {
                        self.file.exports.insert(
                            exported.name().to_string(),
                            ExportTarget::From(ImportedType {
                                source,
                                path: Vec::new(),
                            }),
                        );
                    }
                    None => self.file.stars.push(source),
                }
            }
            ModuleDeclaration::ExportDefaultDeclaration(export) => {
                self.add_default_export(&export.declaration);
            }
            ModuleDeclaration::TSExportAssignment(assignment) => {
                self.file.export_assignment = expression_name(&assignment.expression);
            }
            ModuleDeclaration::TSNamespaceExportDeclaration(_) => {}
        }
    }

    fn add_import(&mut self, import: &ImportDeclaration<'_>) {
        let source = import.source.value.text();
        for specifier in import.specifiers.iter().flatten() {
            let (local, path) = match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(named) => {
                    (&named.local, vec![named.imported.name().to_string()])
                }
                ImportDeclarationSpecifier::ImportDefaultSpecifier(default) => {
                    (&default.local, vec!["default".to_string()])
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(all) => {
                    (&all.local, Vec::new())
                }
            };
            self.file.imports.insert(
                local.name.to_string(),
                ImportedType {
                    source: source.to_string(),
                    path,
                },
            );
        }
    }

    fn add_default_export(&mut self, declaration: &ExportDefaultDeclarationKind<'_>) {
        let local = match declaration {
            ExportDefaultDeclarationKind::TSInterfaceDeclaration(interface) => {
                self.add_interface(interface, "");
                Some(interface.id.name.to_string())
            }
            ExportDefaultDeclarationKind::ClassDeclaration(class) => {
                let name = class
                    .id
                    .as_ref()
                    .map_or_else(|| "default".to_string(), |id| id.name.to_string());
                self.add_class(class, "", &name);
                Some(name)
            }
            other => other.as_expression().and_then(expression_name),
        };
        if let Some(local) = local {
            self.file
                .exports
                .insert("default".to_string(), ExportTarget::Local(local));
        }
    }

    /// The shape of a declared type. Declarations with one name merge, as
    /// TypeScript merges them.
    fn shape(&mut self, namespace: &str, name: &str) -> &mut TypeShape {
        self.file
            .types
            .entry(qualified(namespace, name))
            .or_default()
    }

    fn scope<'p>(&self, parameters: Option<&'p TSTypeParameterDeclaration<'_>>) -> TypeScope<'p>
    where
        'n: 'p,
    {
        TypeScope {
            names: self.names,
            parameters: parameters
                .into_iter()
                .flat_map(|parameters| &parameters.params)
                .map(|parameter| parameter.name.name.as_str())
                .collect(),
        }
    }
}

/// The utility types that [`TypeShape::of_reference`] reads.
const UTILITY_TYPES: [&str; 6] = ["Partial", "Readonly", "Required", "Pick", "Omit", "Record"];

/// The top-level names of a file that change how a type of the file reads. A
/// type can come before them in the file.
#[derive(Default)]
struct FileNames {
    /// The utility types that the file declares or imports itself.
    own_utilities: FxHashSet<String>,
    /// The constants and the enum members (`Key.Hook`) that a computed key can
    /// name, with the string value. A symbol has no value.
    constants: FxHashMap<String, Option<String>>,
}

impl FileNames {
    fn of(body: &[Statement<'_>]) -> Self {
        let mut names = Self::default();
        for statement in body {
            let declaration = match statement.as_module_declaration() {
                Some(ModuleDeclaration::ImportDeclaration(import)) => {
                    for specifier in import.specifiers.iter().flatten() {
                        names.add_type(&specifier.local().name);
                    }
                    None
                }
                Some(ModuleDeclaration::ExportDeclaration(export)) => Some(&export.declaration),
                Some(_) => None,
                None => statement.as_declaration(),
            };
            match declaration {
                Some(Declaration::VariableDeclaration(variables)) => {
                    for variable in &variables.declarations {
                        names.add_constant(variable);
                    }
                }
                Some(Declaration::TSEnumDeclaration(declaration)) => names.add_enum(declaration),
                Some(declaration) => {
                    if let Some(name) = declared_name(declaration) {
                        names.add_type(name);
                    }
                }
                None => {}
            }
        }
        names
    }

    fn add_type(&mut self, name: &str) {
        if UTILITY_TYPES.contains(&name) {
            self.own_utilities.insert(name.to_string());
        }
    }

    fn add_constant(&mut self, variable: &VariableDeclarator<'_>) {
        let Some(name) = variable.id.get_identifier_name() else {
            return;
        };
        let annotation = variable
            .type_annotation
            .as_ref()
            .map(|annotation| &annotation.type_annotation);
        let value = match (annotation, &variable.init) {
            (Some(TSType::TSTypeOperatorType(operator)), _)
                if operator.operator == TSTypeOperatorOperator::Unique =>
            {
                None
            }
            (Some(TSType::TSLiteralType(literal)), _) => match &literal.literal {
                TSLiteral::StringLiteral(value) => Some(value.value.text().into_owned()),
                _ => return,
            },
            (None, Some(Expression::StringLiteral(value))) => Some(value.value.text().into_owned()),
            _ => return,
        };
        self.constants.insert(name.to_string(), value);
    }

    fn add_enum(&mut self, declaration: &TSEnumDeclaration<'_>) {
        for member in &declaration.body.members {
            let name = match &member.id {
                TSEnumMemberName::Identifier(name) => name.name.to_string(),
                TSEnumMemberName::String(name) | TSEnumMemberName::ComputedString(name) => {
                    name.value.text().into_owned()
                }
                TSEnumMemberName::ComputedTemplateString(_) => continue,
            };
            let value = match &member.initializer {
                Some(Expression::StringLiteral(value)) => Some(value.value.text().into_owned()),
                // A number names no class member that has a finding.
                _ => None,
            };
            self.constants
                .insert(qualified(&declaration.id.name, &name), value);
        }
    }
}

/// What the names in a type mean: the names of the file, and the type
/// parameters of the declaration, which stand for unknown types.
struct TypeScope<'p> {
    names: &'p FileNames,
    parameters: Vec<&'p str>,
}

/// Whether a statement ends the implicit export of a declaration file.
fn is_export_statement(statement: &Statement<'_>) -> bool {
    matches!(
        statement.as_module_declaration(),
        Some(
            ModuleDeclaration::ExportNamedDeclaration(_)
                | ModuleDeclaration::ExportFromDeclaration(_)
                | ModuleDeclaration::ExportAllDeclaration(_)
                | ModuleDeclaration::TSExportAssignment(_)
        )
    )
}

fn declared_name<'a>(declaration: &'a Declaration<'_>) -> Option<&'a str> {
    match declaration {
        Declaration::TSInterfaceDeclaration(interface) => Some(&interface.id.name),
        Declaration::TSTypeAliasDeclaration(alias) => Some(&alias.id.name),
        Declaration::ClassDeclaration(class) => class.id.as_ref().map(|id| id.name.as_str()),
        Declaration::TSNamespaceDeclaration(namespace) => Some(&namespace.id.name),
        Declaration::TSImportEqualsDeclaration(import) => Some(&import.id.name),
        _ => None,
    }
}

impl TypeShape {
    fn open() -> Self {
        Self {
            is_open: true,
            ..Self::default()
        }
    }

    /// The shape of a type.
    fn of(ty: &TSType<'_>, scope: &TypeScope<'_>) -> Self {
        match ty {
            TSType::TSTypeLiteral(literal) => {
                let mut shape = Self::default();
                shape.add_signatures(&literal.members, scope.names);
                shape
            }
            TSType::TSParenthesizedType(inner) => Self::of(&inner.type_annotation, scope),
            TSType::TSIntersectionType(intersection) => {
                let mut shape = Self::default();
                for part in &intersection.types {
                    shape.absorb(Self::of(part, scope));
                }
                shape
            }
            TSType::TSTypeReference(reference) => Self::of_reference(
                &reference.type_name,
                reference.type_arguments.as_deref(),
                scope,
            ),
            TSType::TSImportType(import) => match import.qualifier.as_ref() {
                Some(qualifier) => Self {
                    parents: vec![ParentType {
                        target: ParentTarget::Import(ImportedType {
                            source: import.source.value.text().into_owned(),
                            path: qualifier_path(qualifier),
                        }),
                        filters: Vec::new(),
                        optionality: Optionality::Declared,
                        arguments: Vec::new(),
                    }],
                    ..Self::default()
                },
                None => Self::open(),
            },
            _ => Self::open(),
        }
    }

    fn of_reference(
        name: &TSTypeName<'_>,
        arguments: Option<&TSTypeParameterInstantiation<'_>>,
        scope: &TypeScope<'_>,
    ) -> Self {
        let Some(name) = type_name(name) else {
            return Self::open();
        };
        let arguments = arguments.map_or(&[][..], |arguments| arguments.params.as_slice());
        if scope.parameters.contains(&name.as_str()) {
            return Self {
                is_open: true,
                has_parameter_parent: true,
                ..Self::default()
            };
        }
        // A utility type of the file itself is an ordinary type.
        let utility = match name.as_str() {
            name if scope.names.own_utilities.contains(name) => "",
            name => name,
        };
        match (utility, arguments) {
            ("Partial", [inner]) => Self::of(inner, scope).with(Optionality::Partial),
            ("Required", [inner]) => Self::of(inner, scope).with(Optionality::Required),
            ("Readonly", [inner]) => Self::of(inner, scope),
            ("Pick", [inner, keys]) => {
                Self::of(inner, scope).filtered(literal_keys(keys).map(KeyFilter::Only))
            }
            ("Omit", [inner, keys]) => {
                Self::of(inner, scope).filtered(literal_keys(keys).map(KeyFilter::Except))
            }
            ("Record", [keys, _]) => match literal_keys(keys) {
                Some(keys) => Self {
                    members: keys.into_iter().map(ShapeMember::required).collect(),
                    ..Self::default()
                },
                None => Self::open(),
            },
            _ => Self {
                parents: vec![ParentType {
                    target: ParentTarget::Name(name),
                    filters: Vec::new(),
                    optionality: Optionality::Declared,
                    arguments: arguments
                        .iter()
                        .map(|argument| Self::of(argument, scope))
                        .collect(),
                }],
                ..Self::default()
            },
        }
    }

    fn with(mut self, optionality: Optionality) -> Self {
        for member in &mut self.members {
            member.need = member.need.under(optionality);
        }
        for parent in &mut self.parents {
            parent.optionality = optionality.around(parent.optionality);
        }
        self
    }

    /// Keep only the keys that `filter` keeps. Without a filter, because its
    /// keys are not readable, each key stays.
    fn filtered(mut self, filter: Option<KeyFilter>) -> Self {
        let Some(filter) = filter else {
            return self;
        };
        self.members.retain(|member| filter.keeps(&member.name));
        self.has_parameter_parent = false;
        for parent in &mut self.parents {
            parent.filters.push(filter.clone());
        }
        if self.is_open {
            match filter {
                KeyFilter::Only(keys) => {
                    self.members = keys.into_iter().map(ShapeMember::required).collect();
                    self.is_open = false;
                }
                KeyFilter::Except(keys) => self.dropped.extend(keys),
            }
        }
        self
    }

    fn absorb(&mut self, other: Self) {
        // Two open parts: only a key that both drop is certainly not a member.
        self.dropped = match (self.is_open, other.is_open) {
            (true, true) => {
                let mut dropped = std::mem::take(&mut self.dropped);
                dropped.retain(|key| other.dropped.contains(key));
                dropped
            }
            (false, true) => other.dropped,
            (_, false) => std::mem::take(&mut self.dropped),
        };
        self.has_parameter_parent |= other.has_parameter_parent;
        self.members.extend(other.members);
        self.parents.extend(other.parents);
        self.is_open |= other.is_open;
    }

    fn add_parent(&mut self, name: String) {
        self.parents.push(ParentType {
            target: ParentTarget::Name(name),
            filters: Vec::new(),
            optionality: Optionality::Declared,
            arguments: Vec::new(),
        });
    }

    fn add_key(&mut self, key: &PropertyKey<'_>, names: &FileNames, need: Need) {
        if let Some(name) = key.static_name() {
            self.members.push(ShapeMember {
                name: name.text().into_owned(),
                need,
            });
            return;
        }
        let Some(expression) = key.as_expression() else {
            return;
        };
        let path = expression_name(expression).unwrap_or_default();
        if path.starts_with("Symbol.") || path.ends_with("inspect.custom") {
            return;
        }
        match names.constants.get(&path) {
            Some(Some(value)) => self.members.push(ShapeMember {
                name: value.clone(),
                need,
            }),
            Some(None) => {}
            None => self.is_open = true,
        }
    }

    fn add_signatures(&mut self, signatures: &[TSSignature<'_>], names: &FileNames) {
        for signature in signatures {
            match signature {
                TSSignature::TSPropertySignature(property) => {
                    self.add_key(
                        &property.key,
                        names,
                        ShapeMember::need_of(property.optional),
                    );
                }
                TSSignature::TSMethodSignature(method) => {
                    self.add_key(&method.key, names, ShapeMember::need_of(method.optional));
                }
                TSSignature::TSIndexSignature(_) => self.is_open = true,
                TSSignature::TSCallSignatureDeclaration(_)
                | TSSignature::TSConstructSignatureDeclaration(_) => {}
            }
        }
    }

    /// Add the properties that a constructor declares with a modifier, such as
    /// `constructor(readonly name: string)`.
    fn add_parameter_properties(&mut self, parameters: &FormalParameters<'_>) {
        self.members.extend(
            parameters
                .items
                .iter()
                .filter(|parameter| match parameter.accessibility {
                    Some(accessibility) => accessibility != TSAccessibility::Private,
                    None => parameter.readonly || parameter.r#override,
                })
                .filter_map(|parameter| {
                    let name = parameter.pattern.get_identifier_name()?;
                    Some(ShapeMember {
                        name: name.to_string(),
                        need: ShapeMember::need_of(parameter.optional),
                    })
                }),
        );
    }

    fn add_class(&mut self, class: &Class<'_>, names: &FileNames) {
        if let Some(heritage) = &class.heritage {
            match expression_name(&heritage.expression) {
                Some(name) => self.add_parent(name),
                None => self.is_open = true,
            }
        }
        for element in &class.body.body {
            let (key, is_static, is_optional, accessibility) = match element {
                ClassElement::MethodDefinition(method) => {
                    if method.kind == MethodDefinitionKind::Constructor {
                        self.add_parameter_properties(&method.value.params);
                        continue;
                    }
                    (
                        &method.key,
                        method.r#static,
                        method.optional,
                        method.accessibility,
                    )
                }
                ClassElement::PropertyDefinition(property) => (
                    &property.key,
                    property.r#static,
                    property.optional,
                    property.accessibility,
                ),
                ClassElement::AccessorProperty(accessor) => (
                    &accessor.key,
                    accessor.r#static,
                    false,
                    accessor.accessibility,
                ),
                ClassElement::TSIndexSignature(_) => {
                    self.is_open = true;
                    continue;
                }
                ClassElement::StaticBlock(_) => continue,
            };
            if !is_static && accessibility != Some(TSAccessibility::Private) {
                let need = if element.is_abstract() {
                    Need::Subclass
                } else {
                    ShapeMember::need_of(is_optional)
                };
                self.add_key(key, names, need);
            }
        }
    }
}

/// The keys of a string literal type or of a union of them, sorted.
fn literal_keys(ty: &TSType<'_>) -> Option<Vec<String>> {
    let mut keys = match ty {
        TSType::TSLiteralType(literal) => match &literal.literal {
            TSLiteral::StringLiteral(key) => vec![key.value.text().into_owned()],
            _ => return None,
        },
        TSType::TSParenthesizedType(inner) => literal_keys(&inner.type_annotation)?,
        TSType::TSUnionType(union) => union
            .types
            .iter()
            .map(literal_keys)
            .collect::<Option<Vec<_>>>()?
            .concat(),
        _ => return None,
    };
    keys.sort_unstable();
    Some(keys)
}

pub(super) fn qualified(namespace: &str, name: &str) -> String {
    if namespace.is_empty() {
        name.to_string()
    } else {
        format!("{namespace}.{name}")
    }
}

fn qualifier_path(qualifier: &TSImportTypeQualifier<'_>) -> Vec<String> {
    let mut segments = Vec::new();
    let mut current = qualifier;
    while let TSImportTypeQualifier::QualifiedName(name) = current {
        segments.push(name.right.name.to_string());
        current = &name.left;
    }
    if let TSImportTypeQualifier::Identifier(root) = current {
        segments.push(root.name.to_string());
    }
    segments.reverse();
    segments
}

/// The dotted form of a type name, or `None` for a `this` root.
fn type_name(name: &TSTypeName<'_>) -> Option<String> {
    let mut segments = Vec::new();
    let mut current = name;
    loop {
        match current {
            TSTypeName::QualifiedName(qualified) => {
                segments.push(qualified.right.name.as_str());
                current = &qualified.left;
            }
            TSTypeName::IdentifierReference(root) => {
                segments.push(root.name.as_str());
                break;
            }
            TSTypeName::ThisExpression(_) => return None,
        }
    }
    segments.reverse();
    Some(segments.join("."))
}

/// The dotted form of a member expression, or `None` for any other form.
fn expression_name(expression: &Expression<'_>) -> Option<String> {
    let mut segments = Vec::new();
    let mut current = expression;
    while let Expression::StaticMemberExpression(member) = current {
        segments.push(member.property.name.as_str());
        current = &member.object;
    }
    let Expression::Identifier(root) = current else {
        return None;
    };
    segments.push(root.name.as_str());
    segments.reverse();
    Some(segments.join("."))
}
