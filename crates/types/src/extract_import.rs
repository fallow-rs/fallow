//! Import bindings and their source locations.

use super::{ImportedName, Span};

#[derive(Debug, Clone, Copy)]
enum ImportKind {
    Named,
    Aliased,
    Default,
    Namespace,
    SideEffect,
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
    /// A script import, or a `composes` of a CSS module. The extension of the
    /// importer gives the syntax.
    #[default]
    None,
    /// An `@import` of plain CSS, or the `src` of an SFC `<style>` block that is
    /// not Sass.
    Css,
    /// [`Self::Css`] of a bare name such as `animate.css`. The source has a `./`
    /// prefix, because a file next to the stylesheet goes first.
    CssName,
    /// An `@import`, `@use`, `@forward` or `src` of Sass.
    Sass,
    /// An `@import` of Less.
    Less,
    /// [`Self::Less`] of a bare name, see [`Self::CssName`].
    LessName,
    /// An `@import (optional)` of Less. A missing file is not an error.
    LessOptional,
    /// [`Self::LessOptional`] of a bare name, see [`Self::CssName`].
    LessOptionalName,
    /// A Tailwind CSS `@plugin` of any stylesheet. Its target is a script.
    Plugin,
    /// A Tailwind CSS `@config` of any stylesheet. Its target is a script. A
    /// bare path can name a package or a file next to the stylesheet.
    Config,
    /// A Tailwind CSS `@reference` of any stylesheet. Its target is a stylesheet,
    /// with the same lookup of a bare path as [`Self::Config`].
    Reference,
}

impl StyleImport {
    /// The syntax of a file extension or of the `lang` of a style block.
    #[must_use]
    pub fn of_lang(lang: Option<&str>) -> Self {
        match lang {
            Some("scss" | "sass") => Self::Sass,
            Some("less") => Self::Less,
            _ => Self::Css,
        }
    }

    /// The import of the same syntax with a bare name.
    #[must_use]
    pub const fn of_name(self) -> Self {
        match self {
            Self::Css => Self::CssName,
            Self::Less => Self::LessName,
            Self::LessOptional => Self::LessOptionalName,
            other => other,
        }
    }

    /// Whether a source with a `./` prefix can name a package or an alias: the
    /// stylesheet has a bare name, or it is Sass, where a bundler also reads
    /// `./kit` as the package `kit`.
    #[must_use]
    pub const fn can_name_package(self) -> bool {
        matches!(
            self,
            Self::CssName | Self::Sass | Self::LessName | Self::LessOptionalName
        )
    }

    /// Whether the build passes without the target.
    #[must_use]
    pub const fn is_optional(self) -> bool {
        matches!(self, Self::LessOptional | Self::LessOptionalName)
    }

    /// Whether a rule of a stylesheet or a style block loads a stylesheet.
    #[must_use]
    pub const fn loads_stylesheet(self) -> bool {
        !matches!(self, Self::None | Self::Plugin | Self::Config)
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
    kind: ImportKind,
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
            kind,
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
        Self::new(self.source, imported, local)
            .with_spans(self.span, self.source_span, self.statement_span)
            .with_type_only(self.is_type_only)
            .with_type_only_star(self.is_type_only_star)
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

    /// Set the stylesheet syntax.
    #[must_use]
    pub const fn with_style(mut self, value: StyleImport) -> Self {
        self.style = value;
        self
    }

    /// The imported symbol, borrowed from the binding.
    #[must_use]
    pub fn imported_name(&self) -> ImportedName<&str> {
        match self.kind {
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
        (!matches!(self.kind, ImportKind::Named)).then(|| self.local_name())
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
