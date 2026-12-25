//! Exports-aware public-export-key computation (the hard 80% of 6.A).
//!
//! Given the set of *public-API entry points* (the `package.json` `exports`-mapped
//! modules plus the no-`exports` source-index fallback; computed in core's
//! `public_api_package_entry_points`, which already encodes rule R4), this
//! resolves the set of export symbols reachable through that public surface and
//! returns one stable `"<rel_path>::<name>"` key per public export.
//!
//! A name is public when it resolves to one unique binding in
//! `EffectiveExportIndex` on a public-API entry point. Shadowed and ambiguous
//! star names are not public bindings.
//!
//! Keying on the surface AS EXPOSED (the entry's own name, e.g. `index.js::pub`),
//! not the origin's internal name (`src/impl.ts::pub`), is what makes the delta
//! exports-aware and avoids double-counting one symbol on both the barrel and
//! the origin. A symbol re-exported only through an INTERNAL barrel that is not
//! in `exports` never resolves on a public entry, so it produces
//! ZERO public-API delta (the Aisha repro); one re-exported through the
//! `exports`-mapped entry lands on that entry once (exactly one). This mirrors
//! the exports-aware reachability the `unprovided-inject` and
//! `unrendered-component` detectors use, kept in the graph crate so the review
//! brief (cli) can call it directly off the retained graph.

use std::path::Path;

use super::relativize;

use fallow_types::discover::FileId;
use rustc_hash::FxHashSet;

use super::{EffectiveExportBinding, EffectiveExportResolution, ExportNamespace, ModuleGraph};

/// Direct declaration exposed through at least one public package entry.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PublicExportOrigin {
    file_id: FileId,
    export_name: String,
}

impl PublicExportOrigin {
    /// Module that owns the public declaration.
    #[must_use]
    pub const fn file_id(&self) -> FileId {
        self.file_id
    }

    /// Name of the declaration in its owning module.
    #[must_use]
    pub fn export_name(&self) -> &str {
        &self.export_name
    }
}

impl ModuleGraph {
    /// Compute the set of public-export keys reachable through the given
    /// `public_api_entry_points` (an exports-aware set; see module docs).
    ///
    /// Keys are `"<root-relative forward-slashed path>::<export name>"`.
    /// Type-only exports are skipped: a type erased at build carries no runtime
    /// contract, so it never widens the public *value* surface that 6.A tracks.
    #[must_use]
    pub fn public_export_keys(
        &self,
        public_api_entry_points: &FxHashSet<FileId>,
        root: &Path,
    ) -> FxHashSet<String> {
        let mut keys: FxHashSet<String> = FxHashSet::default();
        let mut name_table: Option<Vec<&str>> = None;

        for &entry_id in public_api_entry_points {
            let Some(entry) = self.modules.get(entry_id.0 as usize) else {
                continue;
            };
            let names = self.effective_exports.names_on(entry_id);
            if names.is_empty() {
                continue;
            }
            let rel = relativize(&entry.path, root);
            for &name_id in names {
                if matches!(
                    self.effective_exports
                        .resolve_id(entry_id, name_id, ExportNamespace::Value),
                    EffectiveExportResolution::Unique(_)
                ) {
                    let table =
                        name_table.get_or_insert_with(|| self.effective_exports.name_table());
                    if let Some(&name) = table.get(name_id.index()) {
                        keys.insert(format!("{rel}::{name}"));
                    }
                }
            }
        }
        keys
    }

    /// Resolve the direct declarations exposed through public package entries.
    /// Shadowed and ambiguous star candidates contribute no origins.
    #[must_use]
    pub fn public_export_origins(
        &self,
        public_api_entry_points: &FxHashSet<FileId>,
    ) -> FxHashSet<PublicExportOrigin> {
        self.public_export_origins_in_namespace(public_api_entry_points, ExportNamespace::Value)
    }

    /// Resolve direct declarations exposed through public package entries in
    /// one export namespace.
    ///
    /// Type-only public surfaces matter to structural consumers such as class
    /// member analysis, while runtime consumers can continue to request only
    /// the value namespace.
    #[must_use]
    pub fn public_export_origins_in_namespace(
        &self,
        public_api_entry_points: &FxHashSet<FileId>,
        namespace: ExportNamespace,
    ) -> FxHashSet<PublicExportOrigin> {
        self.public_export_declaration_bindings_in_namespace(public_api_entry_points, namespace)
            .into_iter()
            .filter_map(|binding| self.export_binding_origin(binding))
            .map(|origin| PublicExportOrigin {
                file_id: origin.file_id(),
                export_name: origin.export().name.to_string(),
            })
            .collect()
    }

    /// Unique value bindings exposed through at least one public package entry.
    #[must_use]
    pub fn public_export_bindings(
        &self,
        public_api_entry_points: &FxHashSet<FileId>,
    ) -> FxHashSet<EffectiveExportBinding> {
        self.public_export_bindings_in_namespace(public_api_entry_points, ExportNamespace::Value)
    }

    fn public_export_bindings_in_namespace(
        &self,
        public_api_entry_points: &FxHashSet<FileId>,
        namespace: ExportNamespace,
    ) -> FxHashSet<EffectiveExportBinding> {
        let mut bindings = FxHashSet::default();
        for &entry in public_api_entry_points {
            self.effective_exports
                .extend_unique_bindings(entry, namespace, &mut bindings);
        }
        bindings
    }

    /// Direct declaration bindings exposed through public entries, including
    /// declarations nested under public namespace-object exports.
    fn public_export_declaration_bindings_in_namespace(
        &self,
        public_api_entry_points: &FxHashSet<FileId>,
        namespace: ExportNamespace,
    ) -> FxHashSet<EffectiveExportBinding> {
        let mut declarations = FxHashSet::default();
        let mut visited = FxHashSet::default();
        let mut stack: Vec<_> = self
            .public_export_bindings_in_namespace(public_api_entry_points, namespace)
            .into_iter()
            .collect();
        while let Some(binding) = stack.pop() {
            if !visited.insert(binding) {
                continue;
            }
            if let Some(source) = binding.namespace_source() {
                stack.extend(self.unique_export_bindings(source, namespace));
            } else if self.export_binding_origin(binding).is_some() {
                declarations.insert(binding);
            }
        }
        declarations
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resolve::{ResolveResult, ResolvedImport, ResolvedModule, ResolvedReExport};
    use fallow_types::discover::{DiscoveredFile, EntryPoint, EntryPointSource};
    use fallow_types::extract::{ExportInfo, ExportName, ImportInfo, ReExportInfo, VisibilityTag};
    use std::path::PathBuf;

    fn file(id: u32, path: &str) -> DiscoveredFile {
        DiscoveredFile {
            id: FileId(id),
            path: PathBuf::from(path),
            size_bytes: 10,
        }
    }

    fn named_export(name: &str) -> ExportInfo {
        ExportInfo::named(name.to_string(), false, oxc_span::Span::new(0, 20))
    }

    fn re_export(imported: &str, exported: &str, target: FileId) -> ResolvedReExport {
        ResolvedReExport {
            info: ReExportInfo {
                source: "./impl".to_string(),
                imported_name: imported.to_string(),
                exported_name: exported.to_string(),
                is_type_only: false,
                span: oxc_span::Span::new(0, 10),
                statement_span: oxc_span::Span::new(0, 0),
                source_span: oxc_span::Span::new(0, 0),
                visibility: VisibilityTag::None,
                expected_unused_reason: None,
            },
            target: ResolveResult::InternalModule(target),
        }
    }

    fn named_import(name: &str, target: FileId) -> ResolvedImport {
        ResolvedImport {
            info: ImportInfo::named("./x".to_string(), name.to_string()).with_spans(
                oxc_span::Span::new(0, 10),
                oxc_span::Span::default(),
                oxc_span::Span::default(),
            ),
            target: ResolveResult::InternalModule(target),
        }
    }

    /// index (0, the exports entry) re-exports `pub` from impl (1, NOT public);
    /// internal-barrel (2) re-exports `priv` from impl. consumer (3) imports both.
    fn build_graph() -> (ModuleGraph, FxHashSet<FileId>) {
        let files = vec![
            file(0, "/p/index.js"),
            file(1, "/p/src/impl.ts"),
            file(2, "/p/src/internal.ts"),
            file(3, "/p/src/consumer.ts"),
        ];
        let entry_points = vec![EntryPoint {
            path: PathBuf::from("/p/index.js"),
            source: EntryPointSource::PackageJsonExports,
        }];
        let resolved = vec![
            ResolvedModule {
                file_id: FileId(0),
                path: PathBuf::from("/p/index.js"),
                re_exports: vec![re_export("pub", "pub", FileId(1))],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(1),
                path: PathBuf::from("/p/src/impl.ts"),
                exports: vec![named_export("pub"), named_export("priv")].into(),
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(2),
                path: PathBuf::from("/p/src/internal.ts"),
                re_exports: vec![re_export("priv", "priv", FileId(1))],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(3),
                path: PathBuf::from("/p/src/consumer.ts"),
                resolved_imports: vec![
                    named_import("pub", FileId(0)),
                    named_import("priv", FileId(2)),
                ],
                ..Default::default()
            },
        ];
        let graph = ModuleGraph::build(&resolved, &entry_points, &files);
        // The exports-mapped entry set: only index.js (PackageJsonExports).
        let public_entries: FxHashSet<FileId> = std::iter::once(FileId(0)).collect();
        (graph, public_entries)
    }

    #[test]
    fn export_reexported_through_exports_path_is_public() {
        let (graph, public_entries) = build_graph();
        let keys = graph.public_export_keys(&public_entries, Path::new("/p"));
        // `pub` is re-exported through the exports-mapped index.js, so it appears
        // on the public surface keyed at the entry (the exposed name), not the
        // internal origin.
        assert!(
            keys.contains("index.js::pub"),
            "exports-reachable symbol must be public: {keys:?}"
        );
    }

    #[test]
    fn export_reexported_only_through_internal_barrel_is_not_public() {
        let (graph, public_entries) = build_graph();
        let keys = graph.public_export_keys(&public_entries, Path::new("/p"));
        // `priv` reaches a consumer ONLY through the internal (non-exports)
        // barrel, so it is on no public-surface key (neither the entry nor a
        // star-target).
        assert!(
            !keys.iter().any(|k| k.ends_with("::priv")),
            "internal-barrel-only symbol must NOT be public: {keys:?}"
        );
    }

    /// Build the Aisha-repro graph parameterized by which impl symbols exist and
    /// which is re-exported through the exports-mapped `index.js`. `internal`
    /// (if present) is re-exported only through the non-exports internal barrel.
    fn build_aisha_graph(
        impl_exports: &[&str],
        exports_reexported: &[&str],
        internal_reexported: &[&str],
    ) -> (ModuleGraph, FxHashSet<FileId>) {
        let files = vec![
            file(0, "/p/index.js"),
            file(1, "/p/src/impl.ts"),
            file(2, "/p/src/internal.ts"),
        ];
        let entry_points = vec![EntryPoint {
            path: PathBuf::from("/p/index.js"),
            source: EntryPointSource::PackageJsonExports,
        }];
        let resolved = vec![
            ResolvedModule {
                file_id: FileId(0),
                path: PathBuf::from("/p/index.js"),
                re_exports: exports_reexported
                    .iter()
                    .map(|n| re_export(n, n, FileId(1)))
                    .collect(),
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(1),
                path: PathBuf::from("/p/src/impl.ts"),
                exports: impl_exports.iter().map(|n| named_export(n)).collect(),
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(2),
                path: PathBuf::from("/p/src/internal.ts"),
                re_exports: internal_reexported
                    .iter()
                    .map(|n| re_export(n, n, FileId(1)))
                    .collect(),
                ..Default::default()
            },
        ];
        let graph = ModuleGraph::build(&resolved, &entry_points, &files);
        let public_entries: FxHashSet<FileId> = std::iter::once(FileId(0)).collect();
        (graph, public_entries)
    }

    #[test]
    fn done_condition_internal_zero_exports_one() {
        let root = Path::new("/p");
        // Base: impl exports `pub`, re-exported through the exports-mapped index.
        let (base_graph, base_entries) = build_aisha_graph(&["pub"], &["pub"], &[]);
        let base = base_graph.public_export_keys(&base_entries, root);

        // Head A: add an internal-barrel symbol NOT in exports -> 0 public deltas.
        let (head_a_graph, head_a_entries) =
            build_aisha_graph(&["pub", "internalOnly"], &["pub"], &["internalOnly"]);
        let head_a = head_a_graph.public_export_keys(&head_a_entries, root);
        let internal_delta: Vec<_> = head_a.difference(&base).collect();
        assert!(
            internal_delta.is_empty(),
            "internal-barrel symbol must yield ZERO public-API delta: {internal_delta:?}"
        );

        // Head B: add a symbol reachable through the exports path -> exactly 1.
        let (head_b_graph, head_b_entries) =
            build_aisha_graph(&["pub", "widget"], &["pub", "widget"], &[]);
        let head_b = head_b_graph.public_export_keys(&head_b_entries, root);
        let exports_delta: Vec<_> = head_b.difference(&base).collect();
        assert_eq!(
            exports_delta.len(),
            1,
            "exports-reachable symbol must yield EXACTLY ONE public-API delta: {exports_delta:?}"
        );
        assert_eq!(exports_delta[0], "index.js::widget");
    }

    #[test]
    fn type_only_exports_are_skipped() {
        let files = vec![file(0, "/p/index.ts")];
        let entry_points = vec![EntryPoint {
            path: PathBuf::from("/p/index.ts"),
            source: EntryPointSource::PackageJsonExports,
        }];
        let mut type_export = named_export("T");
        type_export.set_type_only(true);
        let resolved = vec![ResolvedModule {
            file_id: FileId(0),
            path: PathBuf::from("/p/index.ts"),
            exports: vec![type_export, named_export("v")].into(),
            ..Default::default()
        }];
        let graph = ModuleGraph::build(&resolved, &entry_points, &files);
        let public_entries: FxHashSet<FileId> = std::iter::once(FileId(0)).collect();
        let keys = graph.public_export_keys(&public_entries, Path::new("/p"));
        assert!(keys.contains("index.ts::v"));
        assert!(!keys.contains("index.ts::T"), "type-only export skipped");

        let type_origins =
            graph.public_export_origins_in_namespace(&public_entries, ExportNamespace::Type);
        assert!(
            type_origins
                .iter()
                .any(|origin| origin.export_name() == "T"),
            "type namespace keeps the public declaration"
        );
        assert!(
            graph
                .public_export_origins(&public_entries)
                .iter()
                .all(|origin| origin.export_name() != "T"),
            "value-only consumers still exclude type-only declarations"
        );
    }

    #[test]
    fn public_namespace_objects_expand_to_declaration_bindings() {
        let (graph, public_entries) = build_star_surface_graph(
            vec![re_export("*", "SDK", FileId(1))],
            vec![ResolvedModule {
                file_id: FileId(1),
                path: PathBuf::from("/p/sdk.ts"),
                exports: vec![named_export("Client")].into(),
                ..Default::default()
            }],
        );

        let declarations = graph.public_export_declaration_bindings_in_namespace(
            &public_entries,
            ExportNamespace::Value,
        );

        assert_eq!(declarations.len(), 1);
        let binding = *declarations.iter().next().expect("public Client binding");
        let origin = graph.export_binding_origin(binding).expect("direct origin");
        assert_eq!(origin.file_id(), FileId(1));
        assert_eq!(origin.export().name.to_string(), "Client");
    }

    fn build_star_surface_graph(
        entry_re_exports: Vec<ResolvedReExport>,
        source_modules: Vec<ResolvedModule>,
    ) -> (ModuleGraph, FxHashSet<FileId>) {
        let mut files = vec![file(0, "/p/index.ts")];
        files.extend(source_modules.iter().map(|module| {
            file(
                module.file_id.0,
                module.path.to_str().expect("test path is UTF-8"),
            )
        }));
        let entry_points = vec![EntryPoint {
            path: PathBuf::from("/p/index.ts"),
            source: EntryPointSource::PackageJsonExports,
        }];
        let mut resolved = vec![ResolvedModule {
            file_id: FileId(0),
            path: PathBuf::from("/p/index.ts"),
            re_exports: entry_re_exports,
            ..Default::default()
        }];
        resolved.extend(source_modules);
        let graph = ModuleGraph::build(&resolved, &entry_points, &files);
        (graph, std::iter::once(FileId(0)).collect())
    }

    #[test]
    fn explicit_export_hides_shadowed_star_binding_from_public_surface() {
        let (graph, public_entries) = build_star_surface_graph(
            vec![
                re_export("*", "*", FileId(1)),
                re_export("foo", "foo", FileId(2)),
            ],
            vec![
                ResolvedModule {
                    file_id: FileId(1),
                    path: PathBuf::from("/p/star-source.ts"),
                    exports: vec![named_export("foo")].into(),
                    ..Default::default()
                },
                ResolvedModule {
                    file_id: FileId(2),
                    path: PathBuf::from("/p/explicit-source.ts"),
                    exports: vec![named_export("foo")].into(),
                    ..Default::default()
                },
            ],
        );

        let keys = graph.public_export_keys(&public_entries, Path::new("/p"));

        assert_eq!(keys, FxHashSet::from_iter(["index.ts::foo".to_string()]));
    }

    #[test]
    fn ambiguous_star_binding_is_absent_from_public_surface() {
        let (graph, public_entries) = build_star_surface_graph(
            vec![
                re_export("*", "*", FileId(1)),
                re_export("*", "*", FileId(2)),
            ],
            vec![
                ResolvedModule {
                    file_id: FileId(1),
                    path: PathBuf::from("/p/left.ts"),
                    exports: vec![named_export("foo")].into(),
                    ..Default::default()
                },
                ResolvedModule {
                    file_id: FileId(2),
                    path: PathBuf::from("/p/right.ts"),
                    exports: vec![named_export("foo")].into(),
                    ..Default::default()
                },
            ],
        );

        let keys = graph.public_export_keys(&public_entries, Path::new("/p"));

        assert!(
            keys.is_empty(),
            "ambiguous foo is not a public binding: {keys:?}"
        );
    }

    #[test]
    fn convergent_star_diamond_has_one_exposed_public_key() {
        let (graph, public_entries) = build_star_surface_graph(
            vec![
                re_export("*", "*", FileId(1)),
                re_export("*", "*", FileId(2)),
            ],
            vec![
                ResolvedModule {
                    file_id: FileId(1),
                    path: PathBuf::from("/p/left.ts"),
                    re_exports: vec![re_export("*", "*", FileId(3))],
                    ..Default::default()
                },
                ResolvedModule {
                    file_id: FileId(2),
                    path: PathBuf::from("/p/right.ts"),
                    re_exports: vec![re_export("*", "*", FileId(3))],
                    ..Default::default()
                },
                ResolvedModule {
                    file_id: FileId(3),
                    path: PathBuf::from("/p/source.ts"),
                    exports: vec![named_export("foo")].into(),
                    ..Default::default()
                },
            ],
        );

        let keys = graph.public_export_keys(&public_entries, Path::new("/p"));

        assert_eq!(keys, FxHashSet::from_iter(["index.ts::foo".to_string()]));
    }

    #[test]
    fn public_surface_preserves_aliases_default_and_value_namespace() {
        let mut default_export = named_export("Widget");
        default_export.name = ExportName::Default;
        let mut type_export = named_export("T");
        type_export.set_type_only(true);
        let mut type_re_export = re_export("T", "PublicType", FileId(1));
        type_re_export.info.is_type_only = true;
        let (graph, public_entries) = build_star_surface_graph(
            vec![
                re_export("default", "default", FileId(1)),
                re_export("default", "Widget", FileId(1)),
                type_re_export,
            ],
            vec![ResolvedModule {
                file_id: FileId(1),
                path: PathBuf::from("/p/widget.ts"),
                exports: vec![default_export, type_export].into(),
                ..Default::default()
            }],
        );

        let keys = graph.public_export_keys(&public_entries, Path::new("/p"));

        assert_eq!(
            keys,
            FxHashSet::from_iter([
                "index.ts::default".to_string(),
                "index.ts::Widget".to_string(),
            ])
        );
    }

    #[test]
    fn public_surface_across_multiple_entries_includes_implicit_sfc_default() {
        let mut explicit_default = named_export("main");
        explicit_default.name = ExportName::Default;
        let mut type_export = named_export("OnlyType");
        type_export.set_type_only(true);

        let files = vec![
            file(0, "/p/a.ts"),
            file(1, "/p/b.vue"),
            file(2, "/p/barrel.ts"),
            file(3, "/p/star-a.ts"),
            file(4, "/p/star-b.ts"),
        ];
        let entry_points = vec![
            EntryPoint {
                path: PathBuf::from("/p/a.ts"),
                source: EntryPointSource::PackageJsonExports,
            },
            EntryPoint {
                path: PathBuf::from("/p/b.vue"),
                source: EntryPointSource::PackageJsonExports,
            },
            EntryPoint {
                path: PathBuf::from("/p/barrel.ts"),
                source: EntryPointSource::PackageJsonExports,
            },
        ];
        let resolved = vec![
            ResolvedModule {
                file_id: FileId(0),
                path: PathBuf::from("/p/a.ts"),
                exports: vec![named_export("alpha"), explicit_default, type_export].into(),
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(1),
                path: PathBuf::from("/p/b.vue"),
                exports: vec![named_export("vueHelper")].into(),
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(2),
                path: PathBuf::from("/p/barrel.ts"),
                re_exports: vec![
                    re_export("*", "*", FileId(3)),
                    re_export("*", "*", FileId(4)),
                ],
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(3),
                path: PathBuf::from("/p/star-a.ts"),
                exports: vec![named_export("shared"), named_export("onlyA")].into(),
                ..Default::default()
            },
            ResolvedModule {
                file_id: FileId(4),
                path: PathBuf::from("/p/star-b.ts"),
                exports: vec![named_export("shared"), named_export("onlyB")].into(),
                ..Default::default()
            },
        ];
        let graph = ModuleGraph::build(&resolved, &entry_points, &files);
        let public_entries: FxHashSet<FileId> =
            [FileId(0), FileId(1), FileId(2)].into_iter().collect();

        let keys = graph.public_export_keys(&public_entries, Path::new("/p"));
        assert_eq!(
            keys,
            FxHashSet::from_iter([
                "a.ts::alpha".to_string(),
                "a.ts::default".to_string(),
                "b.vue::default".to_string(),
                "b.vue::vueHelper".to_string(),
                "barrel.ts::onlyA".to_string(),
                "barrel.ts::onlyB".to_string(),
            ])
        );

        let value_bindings = graph.public_export_bindings(&public_entries);
        assert_eq!(value_bindings.len(), 6);
        assert!(
            value_bindings
                .iter()
                .any(|b| b.origin_file() == FileId(1) && b.is_implicit_default()),
            "implicit SFC default binding must be included"
        );

        let type_origins =
            graph.public_export_origins_in_namespace(&public_entries, ExportNamespace::Type);
        assert!(
            type_origins
                .iter()
                .any(|o| o.file_id() == FileId(0) && o.export_name() == "OnlyType"),
            "type namespace must include OnlyType"
        );
    }

    #[test]
    fn loader_star_re_export_does_not_publish_resource_exports() {
        let mut loader_star = re_export("*", "*", FileId(1));
        loader_star.info.source = "!!raw-loader!./x".to_string();
        let (graph, public_entries) = build_star_surface_graph(
            vec![loader_star],
            vec![ResolvedModule {
                file_id: FileId(1),
                path: PathBuf::from("/p/x.ts"),
                exports: vec![named_export("Widget")].into(),
                ..Default::default()
            }],
        );

        let keys = graph.public_export_keys(&public_entries, Path::new("/p"));
        assert!(
            keys.is_empty(),
            "inline loader star re-export must not publish resource exports: {keys:?}"
        );
        assert!(graph.public_export_bindings(&public_entries).is_empty());
    }
}
