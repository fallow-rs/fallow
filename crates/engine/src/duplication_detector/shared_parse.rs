//! Duplication tokens from the parse of the dead-code analysis.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rustc_hash::FxHashMap;

use super::cache::TokenCacheEntry;
use super::normalize::NormalizationPlan;
use super::tokenize::{
    ParsedScript, TypeStripping, standard_script_source_type, tokenize_js_ts_program,
};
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
    normalization: NormalizationPlan,
    type_stripping: TypeStripping,
    skip_imports: bool,
    read_started_ns: u64,
    /// The tokens of each file, by the path that the parse read.
    entries: Mutex<FxHashMap<PathBuf, TokenCacheEntry>>,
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
            normalization: NormalizationPlan::from(fallow_config::ResolvedNormalization::resolve(
                config.mode,
                &config.normalization,
            )),
            type_stripping: TypeStripping::from_cross_language(config.cross_language),
            skip_imports: config.ignore_imports,
            read_started_ns: fallow_types::source_fingerprint::now_ns(),
            entries: Mutex::new(FxHashMap::default()),
        }
    }

    /// Whether the store can serve a duplication analysis with `config`.
    pub(super) fn serves(&self, config: &DuplicatesConfig) -> bool {
        let normalization = NormalizationPlan::from(fallow_config::ResolvedNormalization::resolve(
            config.mode,
            &config.normalization,
        ));
        normalization == self.normalization
            && TypeStripping::from_cross_language(config.cross_language) == self.type_stripping
            && config.ignore_imports == self.skip_imports
    }

    /// The time before the parse read the sources.
    pub(super) const fn read_started_ns(&self) -> u64 {
        self.read_started_ns
    }

    /// Take the tokens of the file at `path` out of the store.
    pub(super) fn take(&self, path: &Path) -> Option<TokenCacheEntry> {
        self.entries.lock().ok()?.remove(path)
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
            self.type_stripping,
            self.skip_imports,
        );
        let entry = token_cache_entry(program.source, file_tokens, self.normalization);
        if let Ok(mut entries) = self.entries.lock() {
            entries.insert(program.path.to_path_buf(), entry);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discover::DiscoveredFile;
    use fallow_types::discover::FileId;

    /// Sources whose parse differs between the extraction options and the
    /// options of the duplication tokenizer, or that need a second parse.
    const SOURCES: &[(&str, &str)] = &[
        (
            "commonjs.js",
            "const fs = require('fs');\nif (!fs) { return; }\nmodule.exports = function read(path) { return fs.readFileSync(path, 'utf8'); };\n",
        ),
        (
            "markup.ts",
            "export const view = () => <section className=\"card\"><h1>{title}</h1><p>{body}</p></section>;\nexport const other = 1;\n",
        ),
        (
            "bom.ts",
            "\u{feff}export function sum(values: number[]): number {\n  return values.reduce((total, value) => total + value, 0);\n}\n",
        ),
        (
            "component.gts",
            "import Component from '@glimmer/component';\nexport default class Card extends Component {\n  <template><p>{{@title}}</p></template>\n}\n",
        ),
        (
            "template.ts",
            "// fallow-ignore-next-line code-duplication\nexport const text = `a ${1} b // fallow-ignore-file`;\nexport const regex = /a+b/gu;\n",
        ),
    ];

    fn write_files(root: &Path, sources: &[(&str, &str)]) -> Vec<DiscoveredFile> {
        sources
            .iter()
            .enumerate()
            .map(|(index, (name, source))| {
                let path = root.join(name);
                std::fs::write(&path, source).expect("write source");
                DiscoveredFile {
                    id: FileId(u32::try_from(index).expect("small index")),
                    path,
                    size_bytes: source.len() as u64,
                }
            })
            .collect()
    }

    fn parse_observed(files: &[DiscoveredFile], store: &SharedParseTokens) {
        let patterns = fallow_types::extract::FlagPatterns::default();
        let _ = fallow_extract::parse_all_files_observed(
            files,
            None,
            &fallow_extract::ParseRequest {
                needs: fallow_extract::ParseNeeds::default(),
                cancellation: None,
                flag_patterns: &patterns,
                mode: fallow_types::shared_state::ExtractionMode::Standard,
                observer: Some(store as &dyn fallow_extract::ProgramObserver),
            },
        );
    }

    fn assert_same_entry(name: &str, shared: &TokenCacheEntry, own: &TokenCacheEntry) {
        assert_eq!(
            shared.file_tokens.tokens.to_tokens().len(),
            own.file_tokens.tokens.to_tokens().len(),
            "{name}: token count"
        );
        assert_eq!(
            shared.file_tokens.tokens, own.file_tokens.tokens,
            "{name}: tokens"
        );
        assert_eq!(
            shared.file_tokens.function_spans, own.file_tokens.function_spans,
            "{name}: function spans"
        );
        assert_eq!(
            shared.file_tokens.atomic_invocation_spans, own.file_tokens.atomic_invocation_spans,
            "{name}: atomic invocation spans"
        );
        assert_eq!(
            shared.file_tokens.literal_argument_spans, own.file_tokens.literal_argument_spans,
            "{name}: literal argument spans"
        );
        assert_eq!(
            shared.file_tokens.source, own.file_tokens.source,
            "{name}: source"
        );
        assert_eq!(
            shared.file_tokens.line_count, own.file_tokens.line_count,
            "{name}: line count"
        );
        let hashes = |entry: &TokenCacheEntry| {
            entry
                .hashed_tokens
                .iter()
                .map(|token| token.hash)
                .collect::<Vec<_>>()
        };
        assert_eq!(hashes(shared), hashes(own), "{name}: hashes");
        let lines = |entry: &TokenCacheEntry| {
            entry
                .suppressions
                .iter()
                .map(|suppression| suppression.line)
                .collect::<Vec<_>>()
        };
        assert_eq!(lines(shared), lines(own), "{name}: suppressions");
    }

    #[test]
    fn the_shared_parse_gives_the_tokens_of_the_duplication_tokenizer() {
        for config in [
            DuplicatesConfig::default(),
            DuplicatesConfig {
                cross_language: true,
                ignore_imports: false,
                mode: fallow_config::DetectionMode::Semantic,
                ..DuplicatesConfig::default()
            },
        ] {
            let dir = tempfile::tempdir().expect("temp dir");
            let files = write_files(dir.path(), SOURCES);
            let store = SharedParseTokens::new(dir.path(), &config);
            parse_observed(&files, &store);
            let normalization = NormalizationPlan::from(
                fallow_config::ResolvedNormalization::resolve(config.mode, &config.normalization),
            );
            for (file, (name, raw)) in files.iter().zip(SOURCES) {
                let shared = store
                    .take(&file.path)
                    .unwrap_or_else(|| panic!("{name}: no tokens"));
                let source = raw.strip_prefix('\u{feff}').unwrap_or(raw);
                let own_tokens = if config.cross_language {
                    super::super::tokenize::tokenize_file_cross_language(
                        &file.path,
                        source,
                        true,
                        config.ignore_imports,
                    )
                } else {
                    super::super::tokenize::tokenize_file(&file.path, source, config.ignore_imports)
                };
                let own = token_cache_entry(source, own_tokens, normalization);
                assert!(!own.file_tokens.tokens.is_empty(), "{name}: no own tokens");
                assert_same_entry(name, &shared, &own);
            }
        }
    }

    #[test]
    fn the_store_skips_markup_and_ignored_files() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir_all(dir.path().join("src")).expect("create src");
        let files = write_files(
            dir.path(),
            &[
                (
                    "src/card.vue",
                    "<script setup lang=\"ts\">\nconst a = 1;\n</script>\n",
                ),
                ("src/card.test.ts", "export const value = 1;\n"),
                ("src/card.ts", "export const value = 1;\n"),
            ],
        );
        let store = SharedParseTokens::new(dir.path(), &DuplicatesConfig::default());
        parse_observed(&files, &store);
        assert!(
            store.take(&files[0].path).is_none(),
            "a Vue file has no shared tokens"
        );
        assert!(
            store.take(&files[1].path).is_none(),
            "an ignored test file has no shared tokens"
        );
        assert!(
            store.take(&files[2].path).is_some(),
            "a script file has shared tokens"
        );
    }

    #[test]
    fn a_store_serves_only_its_own_token_settings() {
        let config = DuplicatesConfig::default();
        let store = SharedParseTokens::new(Path::new("/project"), &config);
        assert!(store.serves(&config));
        assert!(!store.serves(&DuplicatesConfig {
            cross_language: !config.cross_language,
            ..config.clone()
        }));
        assert!(!store.serves(&DuplicatesConfig {
            ignore_imports: !config.ignore_imports,
            ..config.clone()
        }));
        assert!(!store.serves(&DuplicatesConfig {
            mode: fallow_config::DetectionMode::Semantic,
            ..config
        }));
    }
}
