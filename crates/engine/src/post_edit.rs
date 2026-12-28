//! The check that each source edit keeps the meaning of the code that it
//! keeps.
//!
//! `fallow fix`, the language server and the CI review comments remove code
//! that the analysis found unused. A guard before an edit protects one known
//! shape. This module compares the facts of the text before and after the
//! edit, so that an edit of a new shape gets the same check:
//!
//! - the edited text parses;
//! - each kept class element and enum member is still there, in the same
//!   class or enum and in the same order;
//! - each kept enum member keeps its constant value;
//! - each kept top-level statement is still a statement of its own;
//! - no reference that resolved before the edit is unresolved after it;
//! - no import stays behind whose binding only a removed export list used.
//!
//! [`SourceFacts::is_module`] tells whether the text is a module, so that a
//! caller can keep a file a module when an edit removes its last export.
//!
//! [`SourceFacts::exports`] gives the exported names of the text, so that a
//! caller can also check the exports that other files use.

use std::path::Path;

use oxc_ast::ast::{
    BinaryExpression, BinaryOperator, Class, ClassElement, Declaration,
    ExportDefaultDeclarationKind, Expression, ImportDeclarationSpecifier, MethodDefinitionKind,
    Program, PropertyKey, Statement, TSEnumDeclaration, TSEnumMemberName,
    TSExternalModuleDeclaration, TSGlobalDeclaration, TSModuleReference, TSNamespaceDeclaration,
    UnaryOperator,
};
use oxc_ast_visit::Visit;
use oxc_span::GetSpan;
use oxc_syntax::symbol::SymbolFlags;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::source_edits::{MergeKind, SpanEdit, declaration_names, script_blocks};

/// Why the check refuses an edit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PostEditViolation {
    /// The edited text does not parse.
    DoesNotParse,
    /// A class or an enum outside the edited bytes is not in the edited text.
    DeclarationLost {
        /// The name of the class or the enum.
        name: String,
    },
    /// A class element or an enum member outside the edited bytes is not in
    /// the edited text, for example because the edit joined two members.
    MemberLost {
        /// The name of the class or the enum.
        container: String,
        /// The key of the lost member.
        member: String,
    },
    /// Two kept top-level statements became one, for example because the edit
    /// removed the statement between them in code without semicolons.
    StatementsJoined,
    /// A kept enum member has a different constant value.
    ValueChanged {
        /// The name of the enum.
        enumeration: String,
        /// The name of the member.
        member: String,
    },
    /// A reference that resolved before the edit is unresolved after it.
    UnresolvedReference {
        /// The referenced name.
        name: String,
    },
    /// The edit removes an export that other code still uses. The caller
    /// reports this violation: the check of one file does not know the other
    /// files.
    ExportInUse {
        /// The exported name.
        name: String,
    },
    /// Declarations of one name that TypeScript merges are partly exported,
    /// as after the removal of `export` from one overload signature, or from
    /// a class but not from its interface. TypeScript requires all
    /// declarations of one merge to be exported, or none.
    MixedExport {
        /// The declared name.
        name: String,
    },
    /// An import stays, but the export list that used its binding is gone.
    ImportLeftBehind {
        /// The local name of the import binding.
        name: String,
    },
    /// Removing the last `import` or `export` from a module leaves a top-level
    /// ambient declaration in a script file, where TypeScript places it in the
    /// global scope.
    AmbientEscapedToGlobal,
}

impl PostEditViolation {
    /// A short text for a person.
    #[must_use]
    pub fn describe(&self) -> String {
        match self {
            Self::DoesNotParse => "the edited file does not parse".to_owned(),
            Self::DeclarationLost { name } => format!("the edit also removes `{name}`"),
            Self::MemberLost { container, member } => {
                format!("the edit also removes `{member}` of `{container}`")
            }
            Self::StatementsJoined => {
                "the edit joins two statements that the file keeps".to_owned()
            }
            Self::ValueChanged {
                enumeration,
                member,
            } => format!("the edit changes the value of `{enumeration}.{member}`"),
            Self::UnresolvedReference { name } => {
                format!("the edit leaves a reference to `{name}` without a declaration")
            }
            Self::ExportInUse { name } => {
                format!("the edit removes the export `{name}`, and other code still uses it")
            }
            Self::MixedExport { name } => {
                format!("the edit leaves merged declarations of `{name}` partly exported")
            }
            Self::ImportLeftBehind { name } => {
                format!("the edit leaves the import of `{name}` with no use")
            }
            Self::AmbientEscapedToGlobal => {
                "the edit leaves an ambient declaration in a script file, making it global"
                    .to_owned()
            }
        }
    }
}

/// The constant value of an enum member.
#[derive(Debug, Clone)]
enum ConstValue {
    Number(f64),
    Text(String),
}

impl PartialEq for ConstValue {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Number(left), Self::Number(right)) => left.to_bits() == right.to_bits(),
            (Self::Text(left), Self::Text(right)) => left == right,
            _ => false,
        }
    }
}

/// The kind (`true` for an enum) and the name of a class or an enum. An
/// anonymous class has the name `""`.
type ContainerKey = (bool, String);

/// One class or enum of a text.
#[derive(Debug)]
struct Container {
    /// The bytes of the whole declaration, in file offsets.
    span: (u32, u32),
    /// The key and the bytes of each member, in source order.
    members: Vec<(String, (u32, u32))>,
    /// The constant value of each member of an enum, by member key. `None`
    /// when the syntax does not give a constant value.
    values: FxHashMap<String, Option<ConstValue>>,
}

/// The facts of one file text that the check compares.
#[derive(Debug, Default)]
pub struct SourceFacts {
    /// The classes and enums of each kind and name, in source order.
    containers: FxHashMap<ContainerKey, Vec<Container>>,
    /// The bytes of each top-level statement and directive in file offsets,
    /// without a last `;`. An empty statement is not in the list.
    statements: Vec<(u32, u32)>,
    exports: FxHashSet<String>,
    /// Exported names that provide a value, such as a namespace with values.
    value_exports: FxHashSet<String>,
    /// Exported names that provide only a type, such as an interface or an
    /// ambient namespace.
    type_exports: FxHashSet<String>,
    /// The exported `declare namespace` names.
    ambient_namespaces: FxHashSet<String>,
    unresolved: FxHashSet<String>,
    /// The number of references of each top-level import binding.
    import_uses: FxHashMap<String, usize>,
    /// The local names that an `export { ... }` list without `from` names.
    listed_locals: FxHashSet<String>,
    /// The merge kinds of the exported top-level declarations of each name,
    /// including a named `export default function` or `class`.
    exported_declarations: FxHashMap<String, FxHashSet<MergeKind>>,
    /// The merge kinds of the top-level declarations without `export`.
    local_declarations: FxHashMap<String, FxHashSet<MergeKind>>,
    /// Whether the file contains top-level ES or CommonJS module syntax.
    is_module: bool,
    /// Whether the file contains a non-exported top-level ambient declaration
    /// (any `declare` declaration, or any top-level declaration in a `.d.ts`
    /// file).
    has_local_ambient_declaration: bool,
}

impl SourceFacts {
    /// The facts of `source`, the text of the file at `path`. `None` for a
    /// file type that the engine does not parse here, or for a text with a
    /// parse error.
    #[must_use]
    pub fn collect(path: &Path, source: &str) -> Option<Self> {
        let mut facts = Self::default();
        for block in script_blocks(path, source)? {
            let text = block.text.as_ref();
            let parsed = fallow_extract::parse_bounded(text, || {
                let allocator = oxc_allocator::Allocator::default();
                let parsed = oxc_parser::Parser::new(&allocator, text, block.source_type).parse();
                if parsed.fatal_error || parsed.diagnostics.has_errors() {
                    return false;
                }
                let mut collector = FactCollector {
                    text,
                    offset: block.offset,
                    ambient_depth: usize::from(block.source_type.is_typescript_definition()),
                    facts: &mut facts,
                };
                collector.visit_program(&parsed.program);
                collector.record_statements(&parsed.program);
                collect_module_facts(
                    &parsed.program,
                    block.source_type.is_typescript_definition(),
                    &mut facts,
                );
                true
            });
            if parsed != Some(true) {
                return None;
            }
        }
        facts.is_module |= fallow_extract::is_sfc_file(path)
            || path
                .extension()
                .is_some_and(|extension| extension == "astro");
        Some(facts)
    }

    /// True when TypeScript and the JavaScript module detection of Node.js
    /// read the text as a module: it has a top-level `import` or `export`
    /// statement. Without one, TypeScript reads a file as a global script,
    /// and its top-level declarations share one scope with every other
    /// script (TS2451 for two files that declare the same name). A Vue,
    /// Svelte or Astro file is always a module.
    #[must_use]
    pub fn is_module(&self) -> bool {
        self.is_module
    }

    /// Each name that the text exports. A default export has the name
    /// `default`.
    #[must_use]
    pub fn exports(&self) -> &FxHashSet<String> {
        &self.exports
    }

    /// Exported names that provide a value, such as a namespace with values.
    #[must_use]
    pub(crate) fn value_exports(&self) -> &FxHashSet<String> {
        &self.value_exports
    }

    /// Exported names that provide only a type, such as an interface or an
    /// ambient namespace.
    #[must_use]
    pub(crate) fn type_exports(&self) -> &FxHashSet<String> {
        &self.type_exports
    }

    /// Whether an import of `name` has no value to load. A `declare namespace`
    /// counts as a type export, but TypeScript keeps an import of it when it
    /// declares a value.
    pub(crate) fn import_is_erased(&self, name: &str) -> bool {
        self.type_exports.contains(name)
            && !self.value_exports.contains(name)
            && !self.ambient_namespaces.contains(name)
    }

    /// The local names of the top-level import bindings, with the type-only
    /// bindings.
    pub(crate) fn import_locals(&self) -> impl Iterator<Item = &String> {
        self.import_uses.keys()
    }

    /// Check `after`, the edited text of the file at `path`. `deleted` holds
    /// the byte ranges of the deletions in the text before the edit. A member
    /// or a declaration inside one of these ranges may go; each other member
    /// must stay.
    ///
    /// # Errors
    ///
    /// The first violation that the check finds.
    pub fn check(
        &self,
        path: &Path,
        after: &str,
        deleted: &[(u32, u32)],
    ) -> Result<Self, PostEditViolation> {
        let facts = Self::collect(path, after).ok_or(PostEditViolation::DoesNotParse)?;
        let inside = |span: (u32, u32)| {
            deleted
                .iter()
                .any(|&(start, end)| start <= span.0 && span.1 <= end)
        };
        let mut keys: Vec<&ContainerKey> = self.containers.keys().collect();
        keys.sort();
        for key in keys {
            let now = facts.containers.get(key).map_or(&[][..], Vec::as_slice);
            for (before, now) in pair_containers(&key.1, &self.containers[key], now, &inside)? {
                compare_members(&key.1, before, now, &inside)?;
                if key.0 {
                    compare_values(&key.1, before, now)?;
                }
            }
        }
        let deletions = merged_ranges(deleted);
        let kept = self
            .statements
            .iter()
            .filter(|span| {
                !deletions
                    .iter()
                    .any(|&(start, end)| start <= span.0 && span.1 <= end)
            })
            .count();
        if facts.statements.len() < kept {
            return Err(PostEditViolation::StatementsJoined);
        }
        let mut unresolved: Vec<&String> = facts.unresolved.difference(&self.unresolved).collect();
        unresolved.sort();
        if let Some(name) = unresolved.first() {
            return Err(PostEditViolation::UnresolvedReference {
                name: (*name).clone(),
            });
        }
        let split_before = self.split_merges();
        let mut mixed: Vec<&String> = facts
            .split_merges()
            .into_iter()
            .filter(|name| !split_before.contains(name))
            .collect();
        mixed.sort();
        if let Some(name) = mixed.first() {
            return Err(PostEditViolation::MixedExport {
                name: (*name).clone(),
            });
        }
        let mut imports: Vec<(&String, &usize)> = facts.import_uses.iter().collect();
        imports.sort();
        for (name, uses) in imports {
            let used_before = self.import_uses.get(name).is_some_and(|before| *before > 0);
            if *uses == 0
                && used_before
                && self.listed_locals.contains(name)
                && !facts.listed_locals.contains(name)
            {
                return Err(PostEditViolation::ImportLeftBehind { name: name.clone() });
            }
        }
        if self.is_module && !facts.is_module && facts.has_local_ambient_declaration {
            return Err(PostEditViolation::AmbientEscapedToGlobal);
        }
        Ok(facts)
    }

    /// The names with an exported and a local declaration that TypeScript
    /// merges, which it rejects (TS2383, TS2395).
    fn split_merges(&self) -> Vec<&String> {
        self.exported_declarations
            .iter()
            .filter(|(name, exported)| {
                self.local_declarations.get(*name).is_some_and(|local| {
                    exported
                        .iter()
                        .any(|kind| local.iter().any(|other| kind.merges_with(*other)))
                })
            })
            .map(|(name, _)| name)
            .collect()
    }

    /// Check each edit against these source facts. The caller specifies
    /// which exported names the edits can remove.
    ///
    /// # Errors
    ///
    /// Return the first violation. Invalid or overlapping byte ranges and
    /// invalid syntax cause the parse check to fail.
    #[cfg(test)]
    pub(crate) fn check_edits(
        &self,
        path: &Path,
        source: &str,
        edits: &[SpanEdit],
        removable: impl Fn(&str) -> bool,
    ) -> Result<(), PostEditViolation> {
        self.check_edits_keeping_module(path, source, edits, removable)
            .map(|_| ())
    }

    /// Check the edits against the original source facts. When the edits remove
    /// the last `import` or `export` statement of a module, also return the
    /// edit that appends `export {};`, so that the file stays a module
    /// (issue #6706).
    ///
    /// # Errors
    ///
    /// The first violation that the check finds.
    pub fn check_edits_keeping_module(
        &self,
        path: &Path,
        source: &str,
        edits: &[SpanEdit],
        removable: impl Fn(&str) -> bool,
    ) -> Result<Option<SpanEdit>, PostEditViolation> {
        self.check_edits_keeping_module_for_namespaces(path, source, edits, &removable, &removable)
    }

    /// Check the edits against the original source facts, distinguishing value
    /// exports from type-only exports so a merged value declaration cannot be
    /// unexported under type-only evidence.
    ///
    /// # Errors
    ///
    /// The first violation that the check finds.
    pub(crate) fn check_edits_keeping_module_for_namespaces(
        &self,
        path: &Path,
        source: &str,
        edits: &[SpanEdit],
        removable_value: impl Fn(&str) -> bool,
        removable_type: impl Fn(&str) -> bool,
    ) -> Result<Option<SpanEdit>, PostEditViolation> {
        let after = apply(source, edits).ok_or(PostEditViolation::DoesNotParse)?;
        let deleted: Vec<(u32, u32)> = edits
            .iter()
            .filter(|edit| edit.replacement.is_empty())
            .map(|edit| (edit.start, edit.end))
            .collect();
        let facts = self.check(path, &after, &deleted)?;
        let mut removed_values: Vec<&String> = self
            .value_exports
            .difference(&facts.value_exports)
            .collect();
        removed_values.sort();
        if let Some(name) = removed_values
            .into_iter()
            .find(|name| !removable_value(name))
        {
            return Err(PostEditViolation::ExportInUse { name: name.clone() });
        }
        let mut removed_types: Vec<&String> =
            self.type_exports.difference(&facts.type_exports).collect();
        removed_types.sort();
        if let Some(name) = removed_types.into_iter().find(|name| {
            if self.value_exports.contains(*name) {
                !removable_type(name)
            } else {
                !removable_type(name) && !removable_value(name)
            }
        }) {
            return Err(PostEditViolation::ExportInUse { name: name.clone() });
        }
        let mut removed: Vec<&String> = self.exports.difference(&facts.exports).collect();
        removed.sort();
        if let Some(name) = removed
            .into_iter()
            .find(|name| !removable_value(name) && !removable_type(name))
        {
            return Err(PostEditViolation::ExportInUse { name: name.clone() });
        }
        if !self.is_module || facts.is_module {
            return Ok(None);
        }
        let line_ending = if source.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        let end = u32::try_from(source.len()).map_err(|_| PostEditViolation::DoesNotParse)?;
        Ok(Some(SpanEdit {
            start: end,
            end,
            replacement: module_marker_suffix(source, &after, line_ending),
        }))
    }
}

/// The text that goes after `edited` so that it ends with the statement
/// `export {}` on a line of its own. `original` is the text before the
/// edit: the statement ends with `;` when a line of `original` does, and
/// the result ends with a line ending when `original` does.
#[must_use]
pub(crate) fn module_marker_suffix(original: &str, edited: &str, line_ending: &str) -> String {
    let mut suffix = String::new();
    if !edited.is_empty() && !edited.ends_with(line_ending) {
        suffix.push_str(line_ending);
    }
    suffix.push_str("export {}");
    if original
        .split(line_ending)
        .any(|line| line.trim_end().ends_with(';'))
    {
        suffix.push(';');
    }
    if original.ends_with(line_ending) {
        suffix.push_str(line_ending);
    }
    suffix
}

/// True for a file type that the check parses: JavaScript, TypeScript, and
/// the script blocks of Vue, Svelte and Astro files.
#[must_use]
pub(crate) fn checks_file(path: &Path) -> bool {
    script_blocks(path, "").is_some()
}

#[cfg(test)]
pub(crate) fn check_edits(
    path: &Path,
    source: &str,
    edits: &[SpanEdit],
    removable: impl Fn(&str) -> bool,
) -> Result<(), PostEditViolation> {
    SourceFacts::collect(path, source)
        .ok_or(PostEditViolation::DoesNotParse)?
        .check_edits(path, source, edits, removable)
}

/// `source` with `edits` applied, or `None` when two edits overlap or an edit
/// is not a valid range of `source`.
fn apply(source: &str, edits: &[SpanEdit]) -> Option<String> {
    let mut sorted: Vec<&SpanEdit> = edits.iter().collect();
    sorted.sort_by_key(|edit| (edit.start, edit.end));
    let mut result = String::with_capacity(source.len());
    let mut position = 0;
    for edit in sorted {
        let (start, end) = (edit.start as usize, edit.end as usize);
        if start < position || end < start {
            return None;
        }
        result.push_str(source.get(position..start)?);
        result.push_str(&edit.replacement);
        source.get(start..end)?;
        position = end;
    }
    result.push_str(source.get(position..)?);
    Some(result)
}

/// `ranges` sorted by start, with ranges that touch or overlap joined to one.
fn merged_ranges(ranges: &[(u32, u32)]) -> Vec<(u32, u32)> {
    let mut sorted = ranges.to_vec();
    sorted.sort_unstable();
    let mut merged: Vec<(u32, u32)> = Vec::with_capacity(sorted.len());
    for (start, end) in sorted {
        match merged.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    merged
}

/// Pair each class or enum of one kind and name after the edit with its
/// declaration before the edit. A declaration inside a deletion may go. When
/// fewer declarations stay, the first ones inside a deletion are the removed
/// ones.
fn pair_containers<'c>(
    name: &str,
    before: &'c [Container],
    now: &'c [Container],
    inside: &impl Fn((u32, u32)) -> bool,
) -> Result<Vec<(&'c Container, &'c Container)>, PostEditViolation> {
    let lost = || PostEditViolation::DeclarationLost {
        name: name.to_owned(),
    };
    let required = before
        .iter()
        .filter(|container| !inside(container.span))
        .count();
    if now.len() < required || now.len() > before.len() {
        return Err(lost());
    }
    let mut removed = before.len() - now.len();
    let kept = before.iter().filter(|container| {
        if removed > 0 && inside(container.span) {
            removed -= 1;
            return false;
        }
        true
    });
    Ok(kept.zip(now).collect())
}

/// Check that the member keys of `now` keep the order of `before`, and that
/// each member outside a deletion is still there. Two members can share a
/// key, such as an overload signature and its implementation, so the check
/// counts the members of each key.
fn compare_members(
    container: &str,
    before: &Container,
    now: &Container,
    inside: &impl Fn((u32, u32)) -> bool,
) -> Result<(), PostEditViolation> {
    let lost = |member: &str| PostEditViolation::MemberLost {
        container: container.to_owned(),
        member: member.to_owned(),
    };
    let mut remaining = before.members.iter();
    for (key, _) in &now.members {
        if !remaining.any(|(before_key, _)| before_key == key) {
            return Err(lost(key));
        }
    }
    let mut required: FxHashMap<&str, usize> = FxHashMap::default();
    for (key, span) in &before.members {
        if !inside(*span) {
            *required.entry(key.as_str()).or_default() += 1;
        }
    }
    let mut present: FxHashMap<&str, usize> = FxHashMap::default();
    for (key, _) in &now.members {
        *present.entry(key.as_str()).or_default() += 1;
    }
    let mut keys: Vec<(&str, usize)> = required.into_iter().collect();
    keys.sort_unstable();
    match keys
        .into_iter()
        .find(|(key, count)| present.get(key).copied().unwrap_or_default() < *count)
    {
        Some((key, _)) => Err(lost(key)),
        None => Ok(()),
    }
}

/// Check that each enum member with a known value in `before` has the same
/// value in `now`.
fn compare_values(
    enumeration: &str,
    before: &Container,
    now: &Container,
) -> Result<(), PostEditViolation> {
    for (key, _) in &now.members {
        let Some(Some(old)) = before.values.get(key) else {
            continue;
        };
        if now.values.get(key).and_then(Option::as_ref) != Some(old) {
            return Err(PostEditViolation::ValueChanged {
                enumeration: enumeration.to_owned(),
                member: key.clone(),
            });
        }
    }
    Ok(())
}

fn add_merge(map: &mut FxHashMap<String, FxHashSet<MergeKind>>, name: &str, kind: MergeKind) {
    map.entry(name.to_owned()).or_default().insert(kind);
}

fn statement_is_module_syntax(statement: &Statement<'_>) -> bool {
    match statement {
        Statement::ImportDeclaration(_)
        | Statement::ExportDeclaration(_)
        | Statement::ExportNamedDeclaration(_)
        | Statement::ExportFromDeclaration(_)
        | Statement::ExportAllDeclaration(_)
        | Statement::ExportDefaultDeclaration(_)
        | Statement::TSExportAssignment(_) => true,
        Statement::TSImportEqualsDeclaration(import) => matches!(
            import.module_reference,
            TSModuleReference::ExternalModuleReference(_)
        ),
        _ => false,
    }
}

fn declaration_is_type_only(declaration: &Declaration<'_>) -> bool {
    matches!(
        declaration,
        Declaration::TSInterfaceDeclaration(_) | Declaration::TSTypeAliasDeclaration(_)
    )
}

/// The name of a namespace that has only types and is not ambient.
/// TypeScript merges it into a value of the same name.
fn mergeable_type_namespace<'a>(declaration: &'a Declaration<'_>) -> Option<&'a str> {
    let Declaration::TSNamespaceDeclaration(namespace) = declaration else {
        return None;
    };
    (!namespace.declare && fallow_extract::visitor::namespace_is_type_only(namespace))
        .then_some(namespace.id.name.as_str())
}

fn record_export_name(facts: &mut SourceFacts, name: String, is_type_only: bool) {
    if is_type_only {
        facts.type_exports.insert(name.clone());
    } else {
        facts.value_exports.insert(name.clone());
    }
    facts.exports.insert(name);
}

/// The top-level names that are only a type: a local interface or type alias
/// without a value of the same name, and an import with the `type` modifier.
/// `export { Shape }` of such a name exports a type without the `type` keyword.
fn type_only_locals(program: &Program<'_>) -> FxHashSet<String> {
    let mut types: FxHashSet<String> = FxHashSet::default();
    let mut values: FxHashSet<String> = FxHashSet::default();
    for statement in &program.body {
        let declaration = match statement {
            Statement::ImportDeclaration(import) => {
                for specifier in import.specifiers.iter().flatten() {
                    let is_type_only = import.import_kind.is_type()
                        || matches!(specifier, ImportDeclarationSpecifier::ImportSpecifier(named) if named.import_kind.is_type());
                    let names = if is_type_only {
                        &mut types
                    } else {
                        &mut values
                    };
                    names.insert(specifier.local().name.to_string());
                }
                None
            }
            Statement::ExportDefaultDeclaration(export) => {
                values.extend(named_default(&export.declaration).map(|(name, _)| name.to_owned()));
                None
            }
            Statement::ExportDeclaration(export) => Some(&export.declaration),
            other => other.as_declaration(),
        };
        if let Some(declaration) = declaration
            && let Some((_, names)) = declaration_names(declaration)
        {
            if declaration_is_type_only(declaration) {
                types.extend(names);
            } else {
                values.extend(names);
            }
        }
    }
    types.retain(|name| !values.contains(name));
    types
}

/// Record `export <declaration>`. [`collect_module_facts`] records the name of
/// a mergeable namespace, because that needs the value exports of the file.
fn record_exported_declaration(declaration: &Declaration<'_>, facts: &mut SourceFacts) {
    let Some((_, names)) = declaration_names(declaration) else {
        return;
    };
    if let Some(kind) = MergeKind::of(declaration) {
        for name in &names {
            add_merge(&mut facts.exported_declarations, name, kind);
        }
    }
    if mergeable_type_namespace(declaration).is_some() {
        return;
    }
    let is_ambient_namespace =
        matches!(declaration, Declaration::TSNamespaceDeclaration(namespace) if namespace.declare);
    if is_ambient_namespace {
        facts.ambient_namespaces.extend(names.iter().cloned());
    }
    let is_type_only = declaration_is_type_only(declaration) || is_ambient_namespace;
    for name in names {
        // The extractor turns an earlier type export into the value export of
        // a function with the same name, so there is no finding for the type.
        if matches!(declaration, Declaration::FunctionDeclaration(_)) {
            facts.type_exports.remove(&name);
        }
        record_export_name(facts, name, is_type_only);
    }
}

/// Record the exports and the merge kinds of one top-level statement.
fn record_statement(
    statement: &Statement<'_>,
    is_declaration_file: bool,
    type_only_locals: &FxHashSet<String>,
    facts: &mut SourceFacts,
) {
    match statement {
        Statement::ExportDeclaration(export) => {
            record_exported_declaration(&export.declaration, facts);
        }
        Statement::ExportDefaultDeclaration(export) => {
            let is_type_only = matches!(
                export.declaration,
                ExportDefaultDeclarationKind::TSInterfaceDeclaration(_)
            );
            record_export_name(facts, "default".to_owned(), is_type_only);
            if let Some((name, kind)) = named_default(&export.declaration) {
                add_merge(&mut facts.exported_declarations, name, kind);
            }
        }
        Statement::ExportNamedDeclaration(export) => {
            for specifier in &export.specifiers {
                let is_type_only = export.export_kind.is_type()
                    || specifier.export_kind.is_type()
                    || type_only_locals.contains(specifier.local.name().as_str());
                record_export_name(facts, specifier.exported.name().to_string(), is_type_only);
                facts
                    .listed_locals
                    .insert(specifier.local.name().to_string());
            }
        }
        Statement::ExportFromDeclaration(export) => {
            for specifier in &export.specifiers {
                let is_type_only = export.export_kind.is_type() || specifier.export_kind.is_type();
                record_export_name(facts, specifier.exported.name().to_string(), is_type_only);
            }
        }
        Statement::ExportAllDeclaration(export) => {
            if let Some(exported) = &export.exported {
                record_export_name(
                    facts,
                    exported.name().to_string(),
                    export.export_kind.is_type(),
                );
            }
        }
        other => {
            if let Some(declaration) = other.as_declaration() {
                record_local_declaration(declaration, is_declaration_file, facts);
            }
        }
    }
}

/// Record a non-exported top-level declaration for merge and ambient-scope checks.
fn record_local_declaration(
    declaration: &oxc_ast::ast::Declaration<'_>,
    is_declaration_file: bool,
    facts: &mut SourceFacts,
) {
    if is_declaration_file || declaration.declare() {
        facts.has_local_ambient_declaration = true;
    }
    if let Some(kind) = MergeKind::of(declaration)
        && let Some((_, names)) = declaration_names(declaration)
    {
        for name in &names {
            add_merge(&mut facts.local_declarations, name, kind);
        }
    }
}

/// The name and the merge kind of a named `export default function` or
/// `export default class`.
fn named_default<'a>(
    declaration: &'a ExportDefaultDeclarationKind<'_>,
) -> Option<(&'a str, MergeKind)> {
    match declaration {
        ExportDefaultDeclarationKind::FunctionDeclaration(function) => function
            .id
            .as_ref()
            .map(|id| (id.name.as_str(), MergeKind::Function)),
        ExportDefaultDeclarationKind::ClassDeclaration(class) => class
            .id
            .as_ref()
            .map(|id| (id.name.as_str(), MergeKind::Class)),
        _ => None,
    }
}

/// Collect the exports, the unresolved references and the import uses of one
/// parsed block.
fn collect_module_facts(program: &Program<'_>, is_declaration_file: bool, facts: &mut SourceFacts) {
    let type_only_locals = type_only_locals(program);
    for statement in &program.body {
        facts.is_module |= statement_is_module_syntax(statement);
        record_statement(statement, is_declaration_file, &type_only_locals, facts);
    }
    let exported = program.body.iter().filter_map(|statement| match statement {
        Statement::ExportDeclaration(export) => Some(&export.declaration),
        _ => None,
    });
    for name in exported.filter_map(mergeable_type_namespace) {
        let is_type_only = !facts.value_exports.contains(name);
        record_export_name(facts, name.to_owned(), is_type_only);
    }
    let semantic = oxc_semantic::SemanticBuilder::new().build(program);
    let scoping = semantic.semantic.scoping();
    facts.unresolved.extend(
        scoping
            .root_unresolved_references()
            .keys()
            .map(ToString::to_string),
    );
    let root = scoping.root_scope_id();
    for symbol in scoping.symbol_ids() {
        if scoping.symbol_scope_id(symbol) != root
            || !scoping
                .symbol_flags(symbol)
                .intersects(SymbolFlags::Import | SymbolFlags::TypeImport)
        {
            continue;
        }
        *facts
            .import_uses
            .entry(scoping.symbol_name(symbol).to_string())
            .or_default() += scoping.get_resolved_reference_ids(symbol).len();
    }
}

/// Collects the classes and enums of one block.
struct FactCollector<'t, 'f> {
    text: &'t str,
    offset: u32,
    /// The number of enclosing ambient contexts: a declaration file, and each
    /// `declare` module, namespace or global block around the visit position.
    ambient_depth: usize,
    facts: &'f mut SourceFacts,
}

impl FactCollector<'_, '_> {
    fn span(&self, span: oxc_span::Span) -> (u32, u32) {
        (span.start + self.offset, span.end + self.offset)
    }

    fn record_statements(&mut self, program: &Program<'_>) {
        let directives = program.directives.iter().map(|directive| directive.span);
        let statements = program
            .body
            .iter()
            .filter(|statement| !matches!(statement, Statement::EmptyStatement(_)))
            .map(GetSpan::span);
        for span in directives.chain(statements) {
            let (start, end) = self.span(span);
            let semicolon = u32::from(self.slice(span).ends_with(';'));
            self.facts.statements.push((start, end - semicolon));
        }
    }

    fn slice(&self, span: oxc_span::Span) -> &str {
        self.text
            .get(span.start as usize..span.end as usize)
            .unwrap_or_default()
    }

    fn push(&mut self, is_enum: bool, name: String, container: Container) {
        self.facts
            .containers
            .entry((is_enum, name))
            .or_default()
            .push(container);
    }

    fn within(&mut self, declare: bool, walk: impl FnOnce(&mut Self)) {
        let depth = usize::from(declare);
        self.ambient_depth += depth;
        walk(self);
        self.ambient_depth -= depth;
    }

    fn element_key(&self, element: &ClassElement<'_>) -> String {
        let key = |kind: &str, is_static: bool, computed: bool, key: &PropertyKey<'_>| {
            let text = self.slice(key.span());
            format!(
                "{kind}{}{}{text}",
                if is_static { " static " } else { " " },
                if computed { "computed " } else { "" },
            )
        };
        match element {
            ClassElement::MethodDefinition(method) => {
                let kind = match method.kind {
                    MethodDefinitionKind::Constructor => "constructor",
                    MethodDefinitionKind::Method => "method",
                    MethodDefinitionKind::Get => "get",
                    MethodDefinitionKind::Set => "set",
                };
                key(kind, method.r#static, method.key.is_computed(), &method.key)
            }
            ClassElement::PropertyDefinition(property) => key(
                "property",
                property.r#static,
                property.key.is_computed(),
                &property.key,
            ),
            ClassElement::AccessorProperty(accessor) => key(
                "accessor",
                accessor.r#static,
                accessor.key.is_computed(),
                &accessor.key,
            ),
            ClassElement::StaticBlock(_) => "static block".to_owned(),
            // The span of an index signature takes in the optional `;` or
            // `,` after it, also across a line break, so a separator that an
            // edit adds after the signature would change the key.
            ClassElement::TSIndexSignature(signature) => format!(
                "index {}",
                self.slice(signature.span)
                    .trim_end_matches(|c: char| c == ';' || c == ',' || c.is_whitespace())
            ),
        }
    }

    fn enum_member_key(&self, name: &TSEnumMemberName<'_>) -> String {
        match name {
            TSEnumMemberName::Identifier(id) => id.name.to_string(),
            TSEnumMemberName::String(name) | TSEnumMemberName::ComputedString(name) => name
                .value
                .as_str()
                .map_or_else(|| name.value.display().to_string(), str::to_owned),
            TSEnumMemberName::ComputedTemplateString(template) => {
                self.slice(template.span).to_owned()
            }
        }
    }
}

impl<'a> Visit<'a> for FactCollector<'_, '_> {
    fn visit_class(&mut self, it: &Class<'a>) {
        let members = it
            .body
            .body
            .iter()
            .map(|element| (self.element_key(element), self.span(element.span())))
            .collect();
        let name = it
            .id
            .as_ref()
            .map_or_else(String::new, |id| id.name.to_string());
        let container = Container {
            span: self.span(it.span),
            members,
            values: FxHashMap::default(),
        };
        self.push(false, name, container);
        oxc_ast_visit::walk::walk_class(self, it);
    }

    fn visit_ts_enum_declaration(&mut self, it: &TSEnumDeclaration<'a>) {
        let ambient = (it.declare || self.ambient_depth > 0) && !it.r#const;
        let name = it.id.name.to_string();
        let mut known: FxHashMap<String, ConstValue> = FxHashMap::default();
        let mut previous: Option<Option<ConstValue>> = None;
        let mut members = Vec::with_capacity(it.body.members.len());
        let mut values = FxHashMap::default();
        for member in &it.body.members {
            let key = self.enum_member_key(&member.id);
            let value = match &member.initializer {
                Some(initializer) => evaluate(initializer, &name, &known),
                None if ambient => None,
                None => match &previous {
                    None => Some(ConstValue::Number(0.0)),
                    Some(Some(ConstValue::Number(number))) => {
                        Some(ConstValue::Number(number + 1.0))
                    }
                    Some(_) => None,
                },
            };
            if let Some(value) = &value {
                known.insert(key.clone(), value.clone());
            }
            previous = Some(value.clone());
            values.insert(key.clone(), value);
            members.push((key, self.span(member.span)));
        }
        let container = Container {
            span: self.span(it.span),
            members,
            values,
        };
        self.push(true, name, container);
        oxc_ast_visit::walk::walk_ts_enum_declaration(self, it);
    }

    fn visit_ts_external_module_declaration(&mut self, it: &TSExternalModuleDeclaration<'a>) {
        self.within(it.declare, |collector| {
            oxc_ast_visit::walk::walk_ts_external_module_declaration(collector, it);
        });
    }

    fn visit_ts_namespace_declaration(&mut self, it: &TSNamespaceDeclaration<'a>) {
        self.within(it.declare, |collector| {
            oxc_ast_visit::walk::walk_ts_namespace_declaration(collector, it);
        });
    }

    fn visit_ts_global_declaration(&mut self, it: &TSGlobalDeclaration<'a>) {
        self.within(it.declare, |collector| {
            oxc_ast_visit::walk::walk_ts_global_declaration(collector, it);
        });
    }
}

/// The constant value of an enum initializer, as TypeScript computes it for
/// a constant enum expression. `known` holds the values of the members
/// before it. `None` for each other expression.
fn evaluate(
    expression: &Expression<'_>,
    enumeration: &str,
    known: &FxHashMap<String, ConstValue>,
) -> Option<ConstValue> {
    match expression {
        Expression::NumericLiteral(literal) => Some(ConstValue::Number(literal.value)),
        Expression::StringLiteral(literal) => {
            Some(ConstValue::Text(literal.value.as_str()?.to_owned()))
        }
        Expression::TemplateLiteral(template) if template.expressions.is_empty() => {
            let quasi = template.quasis.first()?;
            Some(ConstValue::Text(quasi.value.cooked?.as_str()?.to_owned()))
        }
        Expression::ParenthesizedExpression(inner) => {
            evaluate(&inner.expression, enumeration, known)
        }
        Expression::Identifier(identifier) => known.get(identifier.name.as_str()).cloned(),
        Expression::StaticMemberExpression(member) => match &member.object {
            Expression::Identifier(object) if object.name == enumeration => {
                known.get(member.property.name.as_str()).cloned()
            }
            _ => None,
        },
        Expression::ComputedMemberExpression(member) => {
            match (&member.object, &member.expression) {
                (Expression::Identifier(object), Expression::StringLiteral(property))
                    if object.name == enumeration =>
                {
                    known.get(property.value.as_str()?).cloned()
                }
                _ => None,
            }
        }
        Expression::UnaryExpression(unary) => {
            let ConstValue::Number(value) = evaluate(&unary.argument, enumeration, known)? else {
                return None;
            };
            let result = match unary.operator {
                UnaryOperator::UnaryPlus => value,
                UnaryOperator::UnaryNegation => -value,
                UnaryOperator::BitwiseNot => f64::from(!to_int32(value)),
                _ => return None,
            };
            Some(ConstValue::Number(result))
        }
        Expression::BinaryExpression(binary) => evaluate_binary(binary, enumeration, known),
        _ => None,
    }
}

fn evaluate_binary(
    binary: &BinaryExpression<'_>,
    enumeration: &str,
    known: &FxHashMap<String, ConstValue>,
) -> Option<ConstValue> {
    let left = evaluate(&binary.left, enumeration, known)?;
    let right = evaluate(&binary.right, enumeration, known)?;
    let (left, right) = match (left, right) {
        (ConstValue::Number(left), ConstValue::Number(right)) => (left, right),
        (ConstValue::Text(left), ConstValue::Text(right))
            if binary.operator == BinaryOperator::Addition =>
        {
            return Some(ConstValue::Text(format!("{left}{right}")));
        }
        _ => return None,
    };
    let shift = |value: f64| to_int32(value).cast_unsigned() & 31;
    let result = match binary.operator {
        BinaryOperator::Addition => left + right,
        BinaryOperator::Subtraction => left - right,
        BinaryOperator::Multiplication => left * right,
        BinaryOperator::Division => left / right,
        BinaryOperator::Remainder => left % right,
        BinaryOperator::Exponential => left.powf(right),
        BinaryOperator::ShiftLeft => f64::from(to_int32(left).wrapping_shl(shift(right))),
        BinaryOperator::ShiftRight => f64::from(to_int32(left).wrapping_shr(shift(right))),
        BinaryOperator::ShiftRightZeroFill => {
            f64::from(to_int32(left).cast_unsigned().wrapping_shr(shift(right)))
        }
        BinaryOperator::BitwiseAnd => f64::from(to_int32(left) & to_int32(right)),
        BinaryOperator::BitwiseOR => f64::from(to_int32(left) | to_int32(right)),
        BinaryOperator::BitwiseXOR => f64::from(to_int32(left) ^ to_int32(right)),
        _ => return None,
    };
    Some(ConstValue::Number(result))
}

/// The ECMAScript `ToInt32` conversion of a number.
fn to_int32(value: f64) -> i32 {
    const TWO_32: f64 = 4_294_967_296.0;
    if !value.is_finite() {
        return 0;
    }
    let wrapped = value.trunc().rem_euclid(TWO_32);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "rem_euclid gives an integer in 0..2^32"
    )]
    let unsigned = wrapped as u32;
    unsigned.cast_signed()
}

#[cfg(test)]
#[path = "post_edit_tests.rs"]
mod tests;

#[cfg(test)]
mod namespace_tests {
    use super::*;

    #[test]
    fn rejects_unexporting_merged_class_under_type_only_evidence() {
        let source = "export interface Thing { a: number }\nexport class Thing { b = 1; }\n";
        let path = Path::new("lib.ts");
        let facts = SourceFacts::collect(path, source).expect("parses");
        let edits = [
            SpanEdit {
                start: 0,
                end: 7,
                replacement: String::new(),
            },
            SpanEdit {
                start: 37,
                end: 44,
                replacement: String::new(),
            },
        ];
        assert_eq!(
            facts.check_edits_keeping_module_for_namespaces(
                path,
                source,
                &edits,
                |_| false,
                |name| name == "Thing",
            ),
            Err(PostEditViolation::ExportInUse {
                name: "Thing".to_owned(),
            })
        );
        assert!(
            facts
                .check_edits_keeping_module_for_namespaces(
                    path,
                    source,
                    &edits,
                    |name| name == "Thing",
                    |name| name == "Thing",
                )
                .is_ok()
        );
    }

    #[test]
    fn a_name_is_a_type_only_without_a_value_of_that_name() {
        let unused_type = |source: &str| {
            let path = Path::new("lib.ts");
            let facts = SourceFacts::collect(path, source).expect("parses");
            let edits: Vec<SpanEdit> = source
                .match_indices("export ")
                .map(|(start, keyword)| {
                    let end = if source[start..].starts_with("export {") {
                        source.len()
                    } else {
                        start + keyword.len()
                    };
                    SpanEdit {
                        start: u32::try_from(start).expect("small source"),
                        end: u32::try_from(end).expect("small source"),
                        replacement: String::new(),
                    }
                })
                .collect();
            facts
                .check_edits_keeping_module_for_namespaces(
                    path,
                    source,
                    &edits,
                    |_| false,
                    |name| name == "A",
                )
                .is_ok()
        };
        for (source, expected) in [
            ("interface A {}\nexport { A };\n", true),
            ("interface A {}\nconst A = 1;\nexport { A };\n", false),
            ("export namespace A { export interface B {} }\n", true),
            (
                "export declare namespace A { const b: number; }\nexport{};\n",
                true,
            ),
            ("export namespace A { export const b = 1; }\n", false),
        ] {
            assert_eq!(unused_type(source), expected, "{source}");
        }
    }

    /// The extractor reports only a value export for these merged pairs.
    #[test]
    fn a_function_makes_its_merged_namespace_a_value() {
        for source in [
            "export namespace A { export interface B {} }\nexport function A() {}\n",
            "export function A() {}\nexport namespace A { export interface B {} }\n",
            "export declare namespace A { export interface B {} }\nexport function A() {}\n",
        ] {
            let facts = SourceFacts::collect(Path::new("lib.ts"), source).expect("parses");
            assert!(facts.value_exports().contains("A"), "{source}");
            assert!(!facts.type_exports().contains("A"), "{source}");
        }
    }

    #[test]
    fn allows_unexporting_independent_type_while_value_stays_exported() {
        let source = "export type Thing = number;\nexport const Thing = 1;\n";
        let path = Path::new("lib.ts");
        let facts = SourceFacts::collect(path, source).expect("parses");
        let edits = [SpanEdit {
            start: 0,
            end: 7,
            replacement: String::new(),
        }];
        assert_eq!(
            facts.check_edits_keeping_module_for_namespaces(
                path,
                source,
                &edits,
                |_| false,
                |name| name == "Thing",
            ),
            Ok(None)
        );
    }
}
