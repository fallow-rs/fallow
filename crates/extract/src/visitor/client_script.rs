//! Merge one client script of a component file into the extractor of the file.
//!
//! Astro bundles each plain `<script>` as its own module, so a name in one
//! script is not the same binding as an equal name in the frontmatter or in
//! another script. A dynamic import keeps its member uses under a local name
//! that only this script has.

use rustc_hash::FxHashSet;

use fallow_types::extract::{ImportedName, SemanticFact, scope_script_local};

use super::ModuleInfoExtractor;

impl ModuleInfoExtractor {
    /// Whether the script loads a module by a path from the site root. Astro
    /// before 7 ships `<script type="module">` unchanged, and there such a path
    /// names a file that the server gives to the browser.
    pub(crate) fn imports_from_site_root(&self) -> bool {
        self.imports
            .iter()
            .map(|import| &import.source)
            .chain(self.dynamic_imports.iter().map(|import| &import.source))
            .any(|source| source.starts_with('/'))
    }

    /// Append the module references of `script`: its static imports, dynamic
    /// imports, import patterns and worker scripts. Call this before
    /// [`Self::into_module_info`]. `script_id` is unique in the file.
    pub(crate) fn append_client_script(&mut self, mut script: Self, script_id: usize) {
        script.finalize_worker_script_urls();
        self.import_load_kind_marks
            .append(&mut script.import_load_kind_marks);
        self.semantic_facts
            .extend(script.semantic_facts.extract_if(.., |fact| {
                matches!(
                    fact,
                    SemanticFact::WorkerScriptUrl(_) | SemanticFact::NewDynamicImportMember(_)
                )
            }));
        // The member reads of a static import stay in the script, so each of
        // these bindings counts as a use of every member.
        self.whole_object_uses.extend(
            script
                .imports
                .iter()
                .filter(|import| !matches!(import.imported_name(), ImportedName::SideEffect))
                .map(|import| import.local_name().to_owned())
                .filter(|local| !local.is_empty()),
        );
        self.dynamic_import_patterns
            .append(&mut script.dynamic_import_patterns);
        if !script.dynamic_imports.is_empty() {
            self.append_script_dynamic_imports(&mut script, script_id);
        }
        self.append_shared_state_imports(script);
    }

    fn append_script_dynamic_imports(&mut self, script: &mut Self, script_id: usize) {
        let aliases = script.finalize_resolution_phase();
        let mut dynamic_imports = std::mem::take(&mut script.dynamic_imports);
        let scoped = |name: &str| scope_script_local(script_id, name);
        let mut locals = FxHashSet::default();
        for import in &mut dynamic_imports {
            let names = import
                .local_name
                .iter_mut()
                .chain(
                    import
                        .destructured_locals
                        .iter_mut()
                        .map(|(_, local)| local),
                )
                .filter(|name| !name.is_empty());
            for name in names {
                let scoped_name = scoped(name);
                locals.insert(std::mem::replace(name, scoped_name));
            }
        }
        // `object` can be a path such as `ns.group`.
        let is_local = |object: &str| locals.contains(object.split('.').next().unwrap_or(object));
        self.member_accesses.extend(
            script
                .member_accesses
                .drain(..)
                .filter(|access| is_local(&access.object))
                .map(|mut access| {
                    access.object = scoped(&access.object);
                    access
                }),
        );
        self.whole_object_uses.extend(
            script
                .whole_object_uses
                .drain(..)
                .chain(aliases.into_iter().map(|alias| alias.namespace_local))
                .filter(|object| is_local(object))
                .map(|object| scoped(&object)),
        );
        self.dynamic_imports.append(&mut dynamic_imports);
    }
}
