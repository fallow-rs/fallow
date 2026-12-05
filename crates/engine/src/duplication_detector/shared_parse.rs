//! Duplication tokens from the parse of the dead-code analysis.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use fallow_types::discover::FileId;
use rustc_hash::FxHashMap;

use super::cache::TokenCacheEntry;
use super::tokenize::{ParsedScript, standard_script_source_type, tokenize_js_ts_program};
use super::{DuplicatesConfig, IgnoreSet, build_ignore_set, token_cache_entry};

/// The duplication tokens of the files that the parse of another analysis
/// read.
///
/// The parse gives each JavaScript or TypeScript program to this store. The
/// store tokenizes the program as the duplication analysis does, so that
/// analysis does not read or parse the file again. The tokens of a file are
/// the same as the tokens of a parse by the duplication analysis.
pub struct SharedParseTokens {
    root: PathBuf,
    ignores: Option<IgnoreSet>,
    normalization: fallow_config::ResolvedNormalization,
    strip_types: bool,
    skip_imports: bool,
    read_started_ns: u64,
    entries: Mutex<FxHashMap<FileId, TokenCacheEntry>>,
}

impl SharedParseTokens {
    /// An empty store for a duplication analysis of `root` with `config`.
    ///
    /// Make the store before the parse starts. The token cache records the
    /// time of this call as the time before the source reads.
    #[must_use]
    pub fn new(root: &Path, config: &DuplicatesConfig) -> Self {
        Self {
            root: root.to_path_buf(),
            ignores: build_ignore_set(config),
            normalization: fallow_config::ResolvedNormalization::resolve(
                config.mode,
                &config.normalization,
            ),
            strip_types: config.cross_language,
            skip_imports: config.ignore_imports,
            read_started_ns: fallow_types::source_fingerprint::now_ns(),
            entries: Mutex::new(FxHashMap::default()),
        }
    }

    /// The reader that a parse gives its programs to.
    pub fn observer(&self) -> &dyn fallow_extract::ProgramObserver {
        self
    }

    /// Whether the store can serve a duplication analysis with `config`.
    pub(super) fn serves(&self, config: &DuplicatesConfig) -> bool {
        let normalization =
            fallow_config::ResolvedNormalization::resolve(config.mode, &config.normalization);
        normalization == self.normalization
            && config.cross_language == self.strip_types
            && config.ignore_imports == self.skip_imports
    }

    /// The time before the parse read the sources.
    pub(super) const fn read_started_ns(&self) -> u64 {
        self.read_started_ns
    }

    /// Take the tokens of `file_id` out of the store.
    pub(super) fn take(&self, file_id: FileId) -> Option<TokenCacheEntry> {
        self.entries.lock().ok()?.remove(&file_id)
    }

    /// Whether the duplication analysis skips `path` by an ignore pattern.
    /// The analysis checks the pattern and the symlinks again, so a file that
    /// this check keeps only costs the tokenization.
    fn ignored(&self, path: &Path) -> bool {
        let Some(ignores) = &self.ignores else {
            return false;
        };
        let relative = path.strip_prefix(&self.root).unwrap_or(path);
        ignores.match_path(relative, &mut Vec::new()).is_some()
    }
}

impl fallow_extract::ProgramObserver for SharedParseTokens {
    fn observe(&self, program: &fallow_extract::ObservedProgram<'_, '_>) {
        if standard_script_source_type(program.path) != Some(program.source_type)
            || self.ignored(program.path)
        {
            return;
        }
        let file_tokens = tokenize_js_ts_program(
            &ParsedScript {
                source: program.source,
                parser_source: program.parser_source,
                source_type: program.source_type,
                program: program.program,
            },
            self.strip_types,
            self.skip_imports,
        );
        let entry = token_cache_entry(program.source, file_tokens, self.normalization);
        if let Ok(mut entries) = self.entries.lock() {
            entries.insert(program.file_id, entry);
        }
    }
}
