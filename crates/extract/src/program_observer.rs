//! A hook that reads the program of a JavaScript or TypeScript parse.

use std::path::Path;

use fallow_types::discover::FileId;
use oxc_ast::ast::Program;
use oxc_span::SourceType;

/// The JavaScript or TypeScript program that the parse of one file built.
pub struct ObservedProgram<'p, 'a> {
    /// The file of the parse.
    pub file_id: FileId,
    /// The path of the file.
    pub path: &'p Path,
    /// The source of the file, without its byte order mark.
    pub source: &'p str,
    /// The text that the parser read. It differs from `source` only for a
    /// Glimmer file, whose templates are blanked out.
    pub parser_source: &'p str,
    /// The source type of the parse.
    pub source_type: SourceType,
    /// The program of the first parse, before a JSX retry.
    pub program: &'p Program<'a>,
}

/// A reader of the programs that a parse builds, so another analysis can use
/// the parse and does not parse the file again.
///
/// The parse calls [`Self::observe`] once for each standard JavaScript or
/// TypeScript file that it parses from source. A file that the parse serves
/// from its cache, a file that nests too deep, and an embedded script of a
/// markup file give no call.
pub trait ProgramObserver: Sync {
    /// Read the program of one file.
    fn observe(&self, program: &ObservedProgram<'_, '_>);

    /// Record that the parse of `path` was not clean. The call follows
    /// [`Self::observe`] of the same file, and the counts are those of the
    /// parse that the extraction kept.
    fn observe_parse_errors(&self, path: &Path, error_count: u32, panicked: bool);
}
