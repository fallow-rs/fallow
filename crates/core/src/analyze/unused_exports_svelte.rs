//! Svelte component props for the `duplicate-export` check.

use fallow_types::extract::{SemanticFact, SvelteInstanceScriptFact};
use rustc_hash::FxHashMap;

use crate::discover::FileId;
use crate::graph::ExportSymbol;
use crate::resolve::ResolvedModule;

/// The instance script of each Svelte component that has an `export` in it.
///
/// Such an `export` declares a prop or a member of the component instance. No
/// other file can import it, so it is not a duplicate of a module export.
pub(super) struct SvelteInstanceScripts<'a>(FxHashMap<FileId, &'a SvelteInstanceScriptFact>);

impl<'a> SvelteInstanceScripts<'a> {
    pub(super) fn collect(resolved_modules: &'a [ResolvedModule]) -> Self {
        Self(
            resolved_modules
                .iter()
                .filter(|module| module.path.extension().is_some_and(|ext| ext == "svelte"))
                .filter_map(|module| {
                    let script = module.semantic_facts.iter().find_map(|fact| match fact {
                        SemanticFact::SvelteInstanceScript(script) => Some(script),
                        _ => None,
                    })?;
                    Some((module.file_id, script))
                })
                .collect(),
        )
    }

    /// True when the instance script of `file_id` declares `export`.
    pub(super) fn declares(&self, file_id: FileId, export: &ExportSymbol) -> bool {
        self.0
            .get(&file_id)
            .is_some_and(|script| (script.start..script.end).contains(&export.span.start))
    }
}
