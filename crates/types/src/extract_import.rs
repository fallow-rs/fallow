//! Import bindings and their source locations.

use super::{ImportedName, Span};

#[derive(Debug, Clone, Copy)]
#[repr(u8)]
enum ImportKind {
    Named = 0,
    Aliased = 1,
    Default = 2,
    Namespace = 3,
    SideEffect = 4,
}

const KIND_MASK: u8 = 0b0111;
const FLAG_JSDOC: u8 = 1 << 3;

impl ImportKind {
    const fn from_bits(bits: u8) -> Self {
        match bits & KIND_MASK {
            0 => Self::Named,
            1 => Self::Aliased,
            2 => Self::Default,
            3 => Self::Namespace,
            _ => Self::SideEffect,
        }
    }
}

/// The stylesheet syntax of an import, when the file extension of the importer
/// does not give it.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    Hash,
    serde::Serialize,
    serde::Deserialize,
    bitcode::Encode,
    bitcode::Decode,
)]
#[repr(u8)]
pub enum StyleImport {
    /// A script import, or an `@import`, `@use` or `@forward` of a stylesheet
    /// file. The extension of that file gives the syntax.
    #[default]
    None,
    /// An `@import` or a `src` of an SFC `<style>` block that is not Sass.
    Css,
    /// An `@import`, `@use`, `@forward` or `src` of an SFC Sass `<style>`
    /// block.
    Sass,
    /// A Tailwind CSS `@plugin` or `@config` of any stylesheet. Its target is a script.
    Plugin,
    /// A Sass `@import` with `url()` or with a condition. Sass leaves it in the
    /// output, and the CSS step of the build loads the file.
    CssFromSass,
    /// A Less `@import (optional)` loaded by Less itself. A missing target
    /// does not report `unresolved-import`, while an existing target is
    /// credited as used.
    LessOptional,
}

impl StyleImport {
    /// The number of kinds. The last kind of the enum gives it.
    pub const COUNT: usize = Self::LessOptional as usize + 1;

    /// Whether the import of an SFC `<style>` block loads a stylesheet.
    #[must_use]
    pub const fn loads_stylesheet(self) -> bool {
        matches!(
            self,
            Self::Css | Self::Sass | Self::CssFromSass | Self::LessOptional
        )
    }

    /// The syntax of one import in a `<style>` block with the syntax `block`. An
    /// import with a syntax of its own keeps it.
    #[must_use]
    pub const fn or(self, block: Self) -> Self {
        match self {
            Self::None => block,
            own => own,
        }
    }
}

/// An import declaration.
#[derive(Debug, Clone)]
pub struct ImportInfo {
    /// The import specifier (e.g., `./utils` or `react`).
    pub source: String,
    // A named binding without an alias needs just one spelling. An alias
    // follows the imported name in the same allocation.
    names: Box<str>,
    imported_len: u32,
    // Low 3 bits store `ImportKind`; `FLAG_JSDOC` marks JSDoc type-comment imports.
    // Packed into one byte so `ImportInfo` stays 72 bytes.
    kind_flags: u8,
    /// Whether this is a type-only import (`import type`).
    pub is_type_only: bool,
    /// Whether this whole-module import forwards type meanings only.
    ///
    /// Set for `export type *` and `export type * as ns` inside a
    /// `declare module '...'` body (issue #2375). Those forms record the same
    /// bindingless whole-module shape the plain ambient star records
    /// (issue #2357), but the star they stand for erases every value meaning,
    /// so the graph credits the target's star surface in the type namespace
    /// alone. Every other import leaves this false: `is_type_only` already
    /// decides their namespace on its own.
    pub is_type_only_star: bool,
    /// The stylesheet syntax of this import.
    pub style: StyleImport,
    /// Source span of the import declaration.
    pub span: Span,
    /// Span of the source string literal used by the LSP to highlight the specifier.
    pub source_span: Span,
    /// Span of the whole import statement. A multi-binding statement yields
    /// one `ImportInfo` per binding, each with a per-binding `span`. Findings
    /// on the import anchor on this span, so a suppression comment above the
    /// statement covers them. Empty (`start == end`) for synthesized imports
    /// that have no owning statement.
    pub statement_span: Span,
}

impl ImportInfo {
    /// An import with no source locations or type and style modifiers.
    ///
    /// # Panics
    ///
    /// Panics if an aliased import has an imported name longer than
    /// `u32::MAX` bytes. Such a name cannot fit in a source span.
    #[must_use]
    pub fn new(source: String, imported: ImportedName, local: String) -> Self {
        match imported {
            ImportedName::Named(name) if name == local => Self::named(source, name),
            ImportedName::Named(mut name) => {
                let Ok(end) = u32::try_from(name.len()) else {
                    panic!("imported name exceeds the source span limit");
                };
                name.push_str(&local);
                Self::binding(source, ImportKind::Aliased, name, end)
            }
            ImportedName::Default => Self::binding(source, ImportKind::Default, local, 0),
            ImportedName::Namespace => Self::binding(source, ImportKind::Namespace, local, 0),
            ImportedName::SideEffect => Self::binding(source, ImportKind::SideEffect, local, 0),
        }
    }

    /// A named import whose local binding uses the imported name.
    #[must_use]
    pub fn named(source: String, name: String) -> Self {
        Self::binding(source, ImportKind::Named, name, 0)
    }

    fn binding(source: String, kind: ImportKind, names: String, imported_len: u32) -> Self {
        Self {
            source,
            names: names.into_boxed_str(),
            kind_flags: kind as u8,
            imported_len,
            is_type_only: false,
            is_type_only_star: false,
            style: StyleImport::None,
            span: Span::default(),
            source_span: Span::default(),
            statement_span: Span::default(),
        }
    }

    /// Replace the names while keeping the source, modifiers and locations.
    ///
    /// # Panics
    ///
    /// The imported name has the same length limit as in [`Self::new`].
    #[must_use]
    pub fn with_binding(self, imported: ImportedName, local: String) -> Self {
        let is_jsdoc = self.is_jsdoc();
        Self::new(self.source, imported, local)
            .with_spans(self.span, self.source_span, self.statement_span)
            .with_type_only(self.is_type_only)
            .with_type_only_star(self.is_type_only_star)
            .with_jsdoc(is_jsdoc)
            .with_style(self.style)
    }

    /// Attach the binding, source literal and enclosing statement spans.
    #[must_use]
    pub const fn with_spans(mut self, span: Span, source: Span, statement: Span) -> Self {
        self.span = span;
        self.source_span = source;
        self.statement_span = statement;
        self
    }

    /// Set the type-only modifier.
    #[must_use]
    pub const fn with_type_only(mut self, value: bool) -> Self {
        self.is_type_only = value;
        self
    }

    /// Set the ambient type-only star modifier.
    #[must_use]
    pub const fn with_type_only_star(mut self, value: bool) -> Self {
        self.is_type_only_star = value;
        self
    }

    /// Whether this import came from a JSDoc type comment (`@type`, `@param`,
    /// `@typedef`, `@import`, and similar tags).
    ///
    /// JSDoc imports credit declared packages and referenced exports, but they
    /// do not load the package at run time and do not report
    /// `unlisted-dependency` (issue #8100).
    #[must_use]
    pub const fn is_jsdoc(&self) -> bool {
        self.kind_flags & FLAG_JSDOC != 0
    }

    /// Mark whether this import came from a JSDoc type comment.
    #[must_use]
    pub const fn with_jsdoc(mut self, value: bool) -> Self {
        if value {
            self.kind_flags |= FLAG_JSDOC;
        } else {
            self.kind_flags &= !FLAG_JSDOC;
        }
        self
    }

    /// Set the stylesheet syntax.
    #[must_use]
    pub const fn with_style(mut self, value: StyleImport) -> Self {
        self.style = value;
        self
    }

    /// The imported symbol, borrowed from the binding.
    #[must_use]
    pub fn imported_name(&self) -> ImportedName<&str> {
        match ImportKind::from_bits(self.kind_flags) {
            ImportKind::Named => ImportedName::Named(&self.names),
            ImportKind::Aliased => ImportedName::Named(&self.names[..self.imported_len as usize]),
            ImportKind::Default => ImportedName::Default,
            ImportKind::Namespace => ImportedName::Namespace,
            ImportKind::SideEffect => ImportedName::SideEffect,
        }
    }

    /// The local spelling. Empty for an import without a binding.
    #[must_use]
    pub fn local_name(&self) -> &str {
        &self.names[self.imported_len as usize..]
    }

    /// The spelling to store when the imported name does not supply it.
    #[must_use]
    pub fn explicit_local_name(&self) -> Option<&str> {
        (!matches!(ImportKind::from_bits(self.kind_flags), ImportKind::Named))
            .then(|| self.local_name())
    }
}

impl ImportedName<&str> {
    /// Copy a borrowed binding into independently owned storage.
    #[must_use]
    pub fn into_owned(self) -> ImportedName {
        match self {
            Self::Named(name) => ImportedName::Named(name.to_owned()),
            Self::Default => ImportedName::Default,
            Self::Namespace => ImportedName::Namespace,
            Self::SideEffect => ImportedName::SideEffect,
        }
    }
}

impl ImportedName {
    /// Borrow the spelling of a named import.
    #[must_use]
    pub fn as_borrowed(&self) -> ImportedName<&str> {
        match self {
            Self::Named(name) => ImportedName::Named(name),
            Self::Default => ImportedName::Default,
            Self::Namespace => ImportedName::Namespace,
            Self::SideEffect => ImportedName::SideEffect,
        }
    }
}
