//! The imports without a target that `fallow fix` reads.

use std::path::PathBuf;

use crate::extract::ImportedName;

/// One import binding or re-export whose specifier has no target.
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
    pub imported: ImportedName,
    /// True when the `unresolved-import` rule covers the specifier. False for
    /// a specifier that `ignoreUnresolvedImports` or a gitignore rule covers,
    /// and for an unlisted package.
    pub is_unresolved: bool,
    /// True when the specifier can be a path alias of a project file.
    pub can_be_alias: bool,
}
