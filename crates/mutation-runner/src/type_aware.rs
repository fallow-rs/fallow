//! The optional host service for TypeScript diagnostics.
use fallow_output::{MutantEquivalenceHint, MutationTypecheckSkipReason};
use serde::Serialize;
use std::path::Path;

/// One mutant to type-check: the byte span in the original file and the
/// replacement text.
#[derive(Debug, Clone, Serialize)]
pub struct TypecheckMutant {
    /// The mutant id.
    pub id: String,
    /// The byte offset of the span start.
    pub start: u32,
    /// The byte offset of the span end.
    pub end: u32,
    /// The text that replaces the span.
    pub replacement: String,
}

/// The mutants of one file.
#[derive(Debug, Clone, Serialize)]
pub struct TypecheckFile {
    /// The root-relative path, with forward slashes.
    pub path: String,
    /// The SHA-256 digest of the file at plan time. The companion skips the
    /// file when the digest no longer matches.
    pub source_sha256: String,
    /// The mutants of the file.
    pub mutants: Vec<TypecheckMutant>,
}

/// The result of one mutant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypecheckOutcome {
    /// The mutated file has no new error.
    Compiles,
    /// The mutated file has new errors, with these diagnostic codes.
    CompileError(Vec<u32>),
    /// The mutated file has no new error, and the checker gives an advisory
    /// hint that the mutant may be equivalent.
    Hinted(MutantEquivalenceHint),
    /// The checker did not check the file.
    Unchecked(MutationTypecheckSkipReason),
}

/// A host that can locate and call the semantic companion.
pub trait Typechecker: Send + Sync {
    /// Check availability before any project test starts.
    fn discover(&self, root: &Path) -> Result<(), String>;
    /// Check the mutants of a batch in request order.
    fn check(
        &self,
        root: &Path,
        files: &[TypecheckFile],
    ) -> Result<Vec<(String, TypecheckOutcome)>, String>;
}

/// A host without a semantic companion.
pub(crate) struct Unavailable;

impl Typechecker for Unavailable {
    fn discover(&self, _: &Path) -> Result<(), String> {
        Err("This runner needs a host with type checking support for --typecheck".into())
    }

    fn check(
        &self,
        _: &Path,
        _: &[TypecheckFile],
    ) -> Result<Vec<(String, TypecheckOutcome)>, String> {
        Err("No semantic companion is available".into())
    }
}
