//! The source files that a duplication run could not read or fully parse.

use std::path::Path;
use std::sync::Mutex;

use bitcode::{Decode, Encode};
use fallow_types::discover::DiscoveredFile;
use fallow_types::extract::{SourceParseDegradation, SourceReadFailure};

use super::token_types::ParseStatus;
use crate::results::DuplicationSourceProblems;

/// The parse errors of one file, as the token cache stores them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Encode, Decode)]
pub(super) struct ParseProblem {
    pub(super) error_count: u32,
    pub(super) panicked: bool,
    pub(super) nesting_limit: Option<u32>,
}

impl ParseProblem {
    /// The problem of a file that the tokenizer read with `status`.
    ///
    /// The extraction parses a file with errors again, because its counts
    /// include the retry and the embedded scripts. Thus this run and a
    /// dead-code run report the same file in the same way. The tokenizer reads
    /// markup and styles without a parser, so an error that only the extraction
    /// finds there hides no token and gives no problem here.
    pub(super) fn of(file: &DiscoveredFile, source: &str, status: ParseStatus) -> Option<Self> {
        match status {
            ParseStatus::Clean => None,
            ParseStatus::TooDeep => Some(Self {
                error_count: 1,
                panicked: true,
                nesting_limit: Some(fallow_extract::MAX_NESTING_DEPTH),
            }),
            ParseStatus::Errors => {
                // The extraction removes one byte order mark. `source` is
                // already without its mark, so a U+FEFF here is source text.
                let marked = source
                    .starts_with('\u{feff}')
                    .then(|| format!("\u{feff}{source}"));
                let source = marked.as_deref().unwrap_or(source);
                let module = fallow_extract::parse_source_without_optional_facts(
                    file.id, &file.path, source,
                );
                (module.parse_error_count > 0).then(|| Self {
                    error_count: module.parse_error_count,
                    panicked: module.parse_panicked(),
                    nesting_limit: module
                        .parse_nesting_too_deep()
                        .then_some(fallow_extract::MAX_NESTING_DEPTH),
                })
            }
        }
    }
}

/// Collects the problems of the files from the worker threads.
#[derive(Default)]
pub(super) struct ProblemCollector(Mutex<DuplicationSourceProblems>);

impl ProblemCollector {
    fn update(&self, add: impl FnOnce(&mut DuplicationSourceProblems)) {
        add(&mut self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner));
    }

    pub(super) fn read_failure(&self, file: &DiscoveredFile, error: &std::io::Error) {
        self.update(|problems| {
            problems.read_failures.push(SourceReadFailure {
                file_id: file.id,
                path: file.path.clone(),
                error: error.to_string(),
            });
        });
    }

    pub(super) fn parse(&self, file: &DiscoveredFile, problem: Option<ParseProblem>) {
        let Some(problem) = problem else {
            return;
        };
        self.update(|problems| {
            problems.parse_degradations.push(SourceParseDegradation {
                file_id: file.id,
                path: file.path.clone(),
                error_count: problem.error_count,
                panicked: problem.panicked,
                nesting_limit: problem.nesting_limit,
            });
        });
    }

    /// The collected problems, sorted by path.
    pub(super) fn finish(self) -> DuplicationSourceProblems {
        let mut problems = self
            .0
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let key = |path: &Path| path.to_path_buf();
        problems
            .read_failures
            .sort_by_cached_key(|failure| key(&failure.path));
        problems
            .parse_degradations
            .sort_by_cached_key(|degradation| key(&degradation.path));
        problems
    }
}
