//! The imports without a target that `fallow fix` reads.

use std::path::PathBuf;

/// What an import without a target reads from that target.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum UnresolvedRead {
    /// The export that a static import or re-export of a JavaScript file needs.
    /// The target must export a value with this name. The default export has
    /// the name `default`.
    Value(String),
    /// The export that a static import or re-export needs. The syntax does not
    /// show whether it is a type or a value.
    Name(String),
    /// An export that the target can lack: a type, or a member of a namespace
    /// object or of a `require()` or `import()` result.
    Member(String),
    /// Each named export, but not the default export (`export * from`).
    Star,
    /// Each export: the code can pass the namespace object on.
    Namespace,
    /// No export (`import "./setup"`).
    SideEffect,
}

/// One read of an import binding or re-export whose specifier has no target.
///
/// The `unresolved-import` finding obeys the rule severity, the suppression
/// comments and the scope of the run. This record does not, so `fallow fix`
/// also knows the imports that the report does not show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnresolvedImportFact {
    /// The file that holds the import.
    pub path: PathBuf,
    /// The specifier as written in the source.
    pub specifier: String,
    /// What the import reads from its target.
    pub read: UnresolvedRead,
    /// True when the `unresolved-import` rule covers the specifier. False for
    /// a specifier that `ignoreUnresolvedImports` or a gitignore rule covers,
    /// and for an unlisted package.
    pub is_unresolved: bool,
    /// True when the specifier can be a path alias of a project file.
    pub can_be_alias: bool,
}
