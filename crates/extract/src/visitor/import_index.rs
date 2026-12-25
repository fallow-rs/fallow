//! Incremental presence flags and local-name index for module imports.

use rustc_hash::FxHashMap;

use crate::ImportInfo;

use super::ModuleInfoExtractor;

fallow_types::flag_set! {
    /// Presence flags for framework and runtime import sources in the module.
    pub(in crate::visitor) struct ImportPresenceFlags {
        HAS_VUE,
        HAS_VUE_REACTIVITY,
        HAS_VUE_RUNTIME_CORE,
        HAS_SVELTE,
        HAS_SVELTE_STORE,
        HAS_RUNED,
        HAS_ANGULAR,
        HAS_GRAPHQL_REGISTER_ENUM,
        HAS_ORM,
        HAS_MOBX,
        HAS_PLAYWRIGHT,
        HAS_CLOUDFLARE_WORKERS,
        HAS_LIT_DECORATOR,
        HAS_NODE_MODULE,
        HAS_FILE_MIGRATION_PROVIDER,
        HAS_KIT_RESOLVER,
        HAS_ROUTE_LOADER_DATA,
        HAS_SECURITY_VALIDATION_PKG,
    }
}

/// Inline single-index storage for imports sharing a local binding name.
enum ImportIndices {
    One(u32),
    Many(Vec<u32>),
}

impl ImportIndices {
    fn push(&mut self, index: u32) {
        match self {
            Self::One(first) => {
                *self = Self::Many(vec![*first, index]);
            }
            Self::Many(indices) => indices.push(index),
        }
    }

    fn as_slice(&self) -> &[u32] {
        match self {
            Self::One(index) => std::slice::from_ref(index),
            Self::Many(indices) => indices.as_slice(),
        }
    }
}

/// Compact import presence flags and `local_name -> import indices` lookup.
#[derive(Default)]
pub(super) struct ImportIndex {
    flags: ImportPresenceFlags,
    by_local_name: FxHashMap<String, ImportIndices>,
}

/// The flag of a UI framework package, or no flag for another source.
fn ui_framework_flag(source: &str) -> ImportPresenceFlags {
    match source {
        "vue" => ImportPresenceFlags::HAS_VUE,
        "@vue/reactivity" => ImportPresenceFlags::HAS_VUE_REACTIVITY,
        "@vue/runtime-core" => ImportPresenceFlags::HAS_VUE_RUNTIME_CORE,
        "svelte" => ImportPresenceFlags::HAS_SVELTE,
        "svelte/store" => ImportPresenceFlags::HAS_SVELTE_STORE,
        "runed" => ImportPresenceFlags::HAS_RUNED,
        "@angular/core" => ImportPresenceFlags::HAS_ANGULAR,
        _ => ImportPresenceFlags::empty(),
    }
}

impl ImportIndex {
    fn record(&mut self, index: usize, import: &ImportInfo) {
        let source = import.source.as_str();
        if !source.starts_with('.') {
            self.record_source_flags(source, import.is_type_only);
        }
        let local_name = import.local_name();
        if local_name.is_empty() {
            return;
        }
        let Ok(index) = u32::try_from(index) else {
            return;
        };
        if let Some(entry) = self.by_local_name.get_mut(local_name) {
            entry.push(index);
        } else {
            self.by_local_name
                .insert(local_name.to_owned(), ImportIndices::One(index));
        }
    }

    fn record_source_flags(&mut self, source: &str, is_type_only: bool) {
        match source {
            "@nestjs/graphql" | "type-graphql" if !is_type_only => {
                self.flags
                    .insert(ImportPresenceFlags::HAS_GRAPHQL_REGISTER_ENUM);
            }
            "typeorm" | "@nestjs/typeorm" => self.flags.insert(ImportPresenceFlags::HAS_ORM),
            "mobx" => self.flags.insert(ImportPresenceFlags::HAS_MOBX),
            "@playwright/test" | "playwright/test" => {
                self.flags.insert(ImportPresenceFlags::HAS_PLAYWRIGHT);
            }
            "cloudflare:workers" => {
                self.flags
                    .insert(ImportPresenceFlags::HAS_CLOUDFLARE_WORKERS);
            }
            "lit/decorators.js" | "lit/decorators/custom-element.js" => {
                self.flags.insert(ImportPresenceFlags::HAS_LIT_DECORATOR);
            }
            "node:module" | "module" => {
                self.flags.insert(ImportPresenceFlags::HAS_NODE_MODULE);
            }
            "kysely" | "kysely/migration" => {
                self.flags
                    .insert(ImportPresenceFlags::HAS_FILE_MIGRATION_PROVIDER);
            }
            "@nuxt/kit" | "nuxt/kit" | "astro-integration-kit" => {
                self.flags.insert(ImportPresenceFlags::HAS_KIT_RESOLVER);
            }
            "react-router" | "react-router-dom" | "@remix-run/react" => {
                self.flags
                    .insert(ImportPresenceFlags::HAS_ROUTE_LOADER_DATA);
            }
            _ => self.flags.insert(ui_framework_flag(source)),
        }
        if source.starts_with("@mikro-orm/") {
            self.flags.insert(ImportPresenceFlags::HAS_ORM);
        }
        if !is_type_only && matches_security_validation_package(source) {
            self.flags
                .insert(ImportPresenceFlags::HAS_SECURITY_VALIDATION_PKG);
        }
    }

    pub(super) fn clear(&mut self) {
        self.flags = ImportPresenceFlags::empty();
        self.by_local_name.clear();
    }

    pub(super) fn rebuild(&mut self, imports: &[ImportInfo]) {
        self.clear();
        for (index, import) in imports.iter().enumerate() {
            self.record(index, import);
        }
    }

    #[inline]
    fn contains_flag(&self, flag: ImportPresenceFlags) -> bool {
        self.flags.contains(flag)
    }

    #[inline]
    pub(super) fn has_vue_reactivity_import(&self) -> bool {
        self.flags.contains(ImportPresenceFlags::HAS_VUE)
            || self.flags.contains(ImportPresenceFlags::HAS_VUE_REACTIVITY)
    }

    #[inline]
    pub(super) fn has_di_import(&self) -> bool {
        self.flags.contains(ImportPresenceFlags::HAS_VUE)
            || self
                .flags
                .contains(ImportPresenceFlags::HAS_VUE_RUNTIME_CORE)
            || self.flags.contains(ImportPresenceFlags::HAS_SVELTE)
            || self.flags.contains(ImportPresenceFlags::HAS_ANGULAR)
    }

    #[inline]
    fn has_local(&self, name: &str) -> bool {
        !self.by_local_name.is_empty() && self.by_local_name.contains_key(name)
    }

    #[inline]
    fn indices_for_local(&self, name: &str) -> &[u32] {
        if self.by_local_name.is_empty() {
            return &[];
        }
        self.by_local_name
            .get(name)
            .map_or(&[], ImportIndices::as_slice)
    }
}

fn matches_security_validation_package(source: &str) -> bool {
    const PACKAGES: &[&str] = &[
        "@nestjs/common",
        "elysia",
        "fastify",
        "@trpc/server",
        "hono",
        "@hono/zod-validator",
        "express-validator",
    ];
    PACKAGES.iter().any(|package| {
        source == *package
            || source
                .strip_prefix(package)
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

/// Join two dotted path segments without `core::fmt` overhead.
#[inline]
pub(in crate::visitor) fn join_dot(left: &str, right: &str) -> String {
    let mut out = String::with_capacity(left.len() + 1 + right.len());
    out.push_str(left);
    out.push('.');
    out.push_str(right);
    out
}

impl ModuleInfoExtractor {
    /// Record an import and update the local-name index and presence flags.
    pub(in crate::visitor) fn push_import(&mut self, import: ImportInfo) {
        let index = self.imports.len();
        self.import_index.record(index, &import);
        self.imports.push(import);
    }

    /// Re-index imports appended directly to `self.imports`.
    pub(crate) fn sync_import_index_from(&mut self, start: usize) {
        for (offset, import) in self.imports[start..].iter().enumerate() {
            self.import_index.record(start + offset, import);
        }
    }

    #[inline]
    pub(in crate::visitor) fn has_imported_local(&self, name: &str) -> bool {
        self.import_index.has_local(name)
    }

    #[inline]
    pub(in crate::visitor) fn has_namespace_import_local(&self, name: &str) -> bool {
        self.imports_for_local(name)
            .any(|import| matches!(import.imported_name(), crate::ImportedName::Namespace))
    }

    #[inline]
    pub(in crate::visitor) fn imports_for_local<'a>(
        &'a self,
        name: &str,
    ) -> impl Iterator<Item = &'a ImportInfo> {
        self.import_index
            .indices_for_local(name)
            .iter()
            .filter_map(|&index| self.imports.get(index as usize))
    }

    #[inline]
    pub(in crate::visitor) fn has_import_flag(&self, flag: ImportPresenceFlags) -> bool {
        self.import_index.contains_flag(flag)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ImportedName;

    fn record_source(source: &str, is_type_only: bool) -> ImportIndex {
        let mut index = ImportIndex::default();
        let import = ImportInfo::new(
            source.to_string(),
            ImportedName::Named("x".to_string()),
            "x".to_string(),
        )
        .with_type_only(is_type_only);
        index.record(0, &import);
        index
    }

    #[test]
    fn import_presence_flags_cover_all_framework_and_runtime_sources() {
        let cases: &[(&[&str], ImportPresenceFlags, bool)] = &[
            (&["vue"], ImportPresenceFlags::HAS_VUE, true),
            (
                &["@vue/reactivity"],
                ImportPresenceFlags::HAS_VUE_REACTIVITY,
                true,
            ),
            (
                &["@vue/runtime-core"],
                ImportPresenceFlags::HAS_VUE_RUNTIME_CORE,
                true,
            ),
            (&["svelte"], ImportPresenceFlags::HAS_SVELTE, true),
            (&["@angular/core"], ImportPresenceFlags::HAS_ANGULAR, true),
            (
                &["@nestjs/graphql", "type-graphql"],
                ImportPresenceFlags::HAS_GRAPHQL_REGISTER_ENUM,
                false,
            ),
            (
                &["typeorm", "@nestjs/typeorm", "@mikro-orm/core"],
                ImportPresenceFlags::HAS_ORM,
                true,
            ),
            (&["mobx"], ImportPresenceFlags::HAS_MOBX, true),
            (
                &["@playwright/test", "playwright/test"],
                ImportPresenceFlags::HAS_PLAYWRIGHT,
                true,
            ),
            (
                &["cloudflare:workers"],
                ImportPresenceFlags::HAS_CLOUDFLARE_WORKERS,
                true,
            ),
            (
                &["lit/decorators.js", "lit/decorators/custom-element.js"],
                ImportPresenceFlags::HAS_LIT_DECORATOR,
                true,
            ),
            (
                &["node:module", "module"],
                ImportPresenceFlags::HAS_NODE_MODULE,
                true,
            ),
            (
                &["kysely", "kysely/migration"],
                ImportPresenceFlags::HAS_FILE_MIGRATION_PROVIDER,
                true,
            ),
            (
                &["@nuxt/kit", "nuxt/kit", "astro-integration-kit"],
                ImportPresenceFlags::HAS_KIT_RESOLVER,
                true,
            ),
            (
                &["react-router", "react-router-dom", "@remix-run/react"],
                ImportPresenceFlags::HAS_ROUTE_LOADER_DATA,
                true,
            ),
            (
                &[
                    "@nestjs/common",
                    "@nestjs/common/pipes",
                    "elysia",
                    "fastify",
                    "@trpc/server",
                    "hono",
                    "@hono/zod-validator",
                    "express-validator",
                ],
                ImportPresenceFlags::HAS_SECURITY_VALIDATION_PKG,
                false,
            ),
        ];

        for &(sources, flag, sets_for_type_only) in cases {
            for &source in sources {
                let value_index = record_source(source, false);
                assert!(
                    value_index.contains_flag(flag),
                    "expected value import {source:?} to set {flag:?}"
                );
                let type_index = record_source(source, true);
                assert_eq!(
                    type_index.contains_flag(flag),
                    sets_for_type_only,
                    "type-only import {source:?} mismatch for {flag:?}"
                );
            }
        }

        let relative = record_source("./vue", false);
        assert_eq!(relative.flags, ImportPresenceFlags::empty());
    }
}
