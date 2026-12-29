//! Public entry points that parse one source into a [`ModuleInfo`] on a stack
//! that is large enough for it.

use std::path::Path;

use fallow_types::discover::FileId;
use fallow_types::extract::ModuleInfo;

use crate::parse::parse_source_to_module_unbounded;
use fallow_types::extract::FlagPatterns;

/// Extraction settings that must agree with the caller's cache identity.
pub struct ExtractionOptions<'a> {
    pub flag_patterns: &'a FlagPatterns,
    pub mode: fallow_types::shared_state::ExtractionMode,
    /// Flags for this request.
    pub needs: crate::ParseNeeds,
    /// A reader of the JavaScript or TypeScript program of the parse.
    pub observer: Option<&'a dyn crate::ProgramObserver>,
}

impl ExtractionOptions<'_> {
    pub const fn gates(&self) -> ExtractionGates {
        ExtractionGates {
            mode: self.mode,
            needs: self.needs,
        }
    }
}

/// The optional semantic facts that a parse collects, carried from
/// [`ExtractionOptions`] to the semantic pass of each embedded script.
#[derive(Clone, Copy)]
pub struct ExtractionGates {
    pub mode: fallow_types::shared_state::ExtractionMode,
    pub needs: crate::ParseNeeds,
}

impl ExtractionGates {
    /// Whether the parse collects `fact`.
    pub const fn collects(self, fact: crate::ParseNeeds) -> bool {
        self.needs.contains(fact)
    }

    /// Whether the visitor leaves out the security facts.
    pub const fn skips_security(self) -> bool {
        !self.collects(crate::ParseNeeds::SECURITY)
    }
}

#[cfg(test)]
impl ExtractionGates {
    /// Every fact in the standard mode, for tests that expect a full module.
    pub const STANDARD: Self = Self {
        mode: fallow_types::shared_state::ExtractionMode::Standard,
        needs: crate::ParseNeeds::ALL,
    };
}

/// Parse source text into a [`ModuleInfo`].
///
/// When `need_complexity` is false the per-function complexity visitor is
/// skipped, saving one full AST walk per file.  The dead-code analysis
/// pipeline never consumes complexity data, so callers that only need
/// imports/exports should pass `false`.
///
/// Flag detection uses the built-in patterns only; see
/// [`parse_source_to_module_with_flags`].
pub fn parse_source_to_module(
    file_id: FileId,
    path: &Path,
    source: &str,
    content_hash: u64,
    need_complexity: bool,
) -> ModuleInfo {
    parse_source_to_module_with_flags(
        file_id,
        path,
        source,
        content_hash,
        need_complexity,
        &FlagPatterns::default(),
    )
}

/// Parse source text into a [`ModuleInfo`] without any optional fact, for a
/// caller that reads only the exports, the imports or the parse errors.
pub fn parse_source_without_optional_facts(
    file_id: FileId,
    path: &Path,
    source: &str,
) -> ModuleInfo {
    parse_source_without_bom(
        file_id,
        path,
        crate::strip_bom(source),
        0,
        false,
        &ExtractionOptions {
            flag_patterns: &FlagPatterns::default(),
            mode: fallow_types::shared_state::ExtractionMode::Standard,
            needs: crate::ParseNeeds::empty(),
            observer: None,
        },
    )
}

/// Parse source text into a [`ModuleInfo`], with the user flag patterns
/// applied on top of the built-in ones.
///
/// A leading byte order mark is removed, and the spans count from the end of
/// it.
pub fn parse_source_to_module_with_flags(
    file_id: FileId,
    path: &Path,
    source: &str,
    content_hash: u64,
    need_complexity: bool,
    flag_patterns: &FlagPatterns,
) -> ModuleInfo {
    parse_source_without_bom(
        file_id,
        path,
        crate::strip_bom(source),
        content_hash,
        need_complexity,
        &ExtractionOptions {
            flag_patterns,
            mode: fallow_types::shared_state::ExtractionMode::Standard,
            needs: crate::ParseNeeds::ALL,
            observer: None,
        },
    )
}

/// [`parse_source_to_module_with_flags`] for a source that a caller already
/// read without its byte order mark.
///
/// Only the first U+FEFF of a file is the mark. Thus this function must not
/// remove a U+FEFF again: a second U+FEFF is source text, and the spans
/// count it.
pub fn parse_source_without_bom(
    file_id: FileId,
    path: &Path,
    source: &str,
    content_hash: u64,
    need_complexity: bool,
    options: &ExtractionOptions<'_>,
) -> ModuleInfo {
    let mut module = parse_source_bounded(
        file_id,
        path,
        source,
        content_hash,
        need_complexity,
        options,
    );
    let generated = crate::generated_file::has_generated_header(source);
    module.module_flags = module
        .module_flags
        .with_value(
            fallow_types::extract::ModuleFlags::HAS_GENERATED_HEADER,
            generated,
        )
        .with_value(
            fallow_types::extract::ModuleFlags::HAS_DO_NOT_EDIT_DIRECTIVE,
            !generated && crate::generated_file::has_do_not_edit_directive(source),
        );
    if !options.needs.contains(crate::ParseNeeds::CALL_FACTS) {
        // The visitor and the HTML host mark call facts outside the gated
        // collection, so an empty marker must not reach a run without them.
        module.function_contracts = None;
    }
    if !options
        .needs
        .contains(crate::ParseNeeds::COMPONENT_CONTRACTS)
    {
        // The HTML host collects its template contracts outside the gate.
        module.component_contracts = None;
    }
    if !options.needs.contains(crate::ParseNeeds::SECURITY) {
        // Template expressions and HTML inline scripts capture sinks with an
        // extractor that does not read the gate.
        clear_security_facts(&mut module);
    }
    module
}

/// Drop the security facts of `module`, so that a run without a security
/// reader holds none of them in memory and a cache hit equals a fresh parse.
pub fn clear_security_facts(module: &mut ModuleInfo) {
    module.security_facts = None;
}

fn parse_source_bounded(
    file_id: FileId,
    path: &Path,
    source: &str,
    content_hash: u64,
    need_complexity: bool,
    options: &ExtractionOptions<'_>,
) -> ModuleInfo {
    let bounded = crate::nesting::parse_file_bounded(path, source, || {
        crate::nesting::take_refused_fragment();
        let module = parse_source_to_module_unbounded(
            file_id,
            path,
            source,
            content_hash,
            need_complexity,
            options,
        );
        // A fragment that nests too deep refuses the whole file. The CSS
        // comment mask counts on the thread that parsed. Carry both back in
        // case that was a sized thread.
        let refused = crate::nesting::take_refused_fragment();
        (module, crate::css_masked_bytes::take(), refused)
    });
    match bounded {
        Some((_, _, true)) | None => crate::nesting::too_deep_module(file_id, source, content_hash),
        Some((module, masked_bytes, false)) => {
            crate::css_masked_bytes::add(masked_bytes);
            module
        }
    }
}

/// Parse source with explicit optional semantic facts.
#[cfg(test)]
pub fn parse_source_to_module_with_mode(
    file_id: FileId,
    path: &Path,
    source: &str,
    content_hash: u64,
    need_complexity: bool,
    mode: fallow_types::shared_state::ExtractionMode,
) -> ModuleInfo {
    parse_source_without_bom(
        file_id,
        path,
        crate::strip_bom(source),
        content_hash,
        need_complexity,
        &ExtractionOptions {
            flag_patterns: &FlagPatterns::default(),
            mode,
            needs: crate::ParseNeeds::ALL,
            observer: None,
        },
    )
}
