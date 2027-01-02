//! The resolution phase after the walk, the load kinds of imports, and the
//! assembly of a `ModuleInfo` from the extractor, also the merge of another
//! extractor into it.

use super::*;
use crate::parse::AdditionalModuleFacts;
use fallow_types::extract::ModuleFlags;

impl ModuleInfoExtractor {
    /// Run every finalize/resolve pass shared by `into_module_info` and
    /// `merge_into`, returning the collected namespace object aliases.
    pub(super) fn finalize_resolution_phase(
        &mut self,
    ) -> Vec<fallow_types::extract::NamespaceObjectAlias> {
        self.begin_resolution_phase();
        self.resolve_pending_local_export_specifiers();
        self.resolve_native_html_element_aliases();
        self.finalize_local_class_heritage();
        self.enrich_store_exports();
        self.finalize_di_key_sites();
        self.finalize_angular_metadata_refs();
        // Before `record_exported_instance_bindings` / `resolve_object_binding_candidates`,
        // which read `binding_target_names`, so a factory-return-bound local also
        // propagates through object literals and exported-instance bindings (parity
        // with the during-the-walk `new Class()` binding). See issue #1441.
        // Aliases first: promote `useApi(){ return api }` to a factory-return via
        // the typed local, so the `const x = useApi()` candidate below resolves.
        self.promote_context_read_functions();
        self.resolve_factory_return_aliases();
        // Before `resolve_factory_return_candidates`: it reads
        // `factory_return_object_shapes` for the same-file object-literal consumer
        // arm. Needs `enrich_local_class_exports` (above) for the typed-property
        // hop on `factory.prop` values. See issue #1858.
        self.resolve_factory_return_object_shapes();
        self.resolve_factory_property_observations();
        self.resolve_factory_property_accesses();
        self.resolve_factory_pass_through_callees();
        self.record_exported_factory_pass_throughs();
        self.resolve_factory_return_candidates();
        // Separate from the candidate pass, which early-returns when no member
        // candidate exists: an unnamed factory result records no member candidate.
        self.resolve_factory_unnamed_result_accesses();
        self.resolve_factory_whole_object_candidates();
        // Before `record_exported_instance_bindings`, so that
        // `export const sm = Cls.getInstance()` binds the export to the class.
        // See issue #5233.
        self.resolve_factory_call_candidates();
        self.resolve_static_factory_reads();
        self.record_exported_instance_bindings();
        self.resolve_object_binding_candidates();
        self.resolve_playwright_factory_call_definitions();
        self.record_playwright_test_binding_facts();
        self.resolve_structural_class_calls();
        // Before `resolve_bound_member_accesses` so the re-emitted accesses reach
        // the same typed-property expansion as unambiguous ones.
        self.resolve_walk_order_uses();
        self.resolve_bound_member_accesses();
        self.resolve_imported_call_element_accesses();
        self.complete_binding_producer_calls();
        self.propagate_local_subclass_member_accesses();
        self.resolve_projected_member_accesses();
        self.map_local_signature_refs_to_exports();
        self.apply_side_effect_registrations();
        self.resolve_typed_react_props();
        self.record_exported_direct_object_binding_facts();
        let namespace_object_aliases = self.collect_namespace_object_aliases();
        // Last: every resolution pass above relies on the per-class `this@<id>.`
        // keys, so the qualifier is stripped only once they have run, before any
        // spelling is emitted into `ModuleInfo`. See issue #1821 (Fix B).
        self.finish_this_reads();
        namespace_object_aliases
    }

    /// Record each import load-kind mark as a semantic fact, once per span.
    pub(super) fn mark_import_load_kind(&mut self, span: Span, kind: ImportLoadKind) {
        self.import_load_kind_marks.push((span, kind));
    }

    /// Drop each worker script URL whose global (`Worker`, `navigator`) is a
    /// module-level binding of this file. Such a `new Worker("x.js")` call can run any code,
    /// so the URL names no worker script.
    pub(super) fn finalize_worker_script_urls(&mut self) {
        let is_bound = |name: &str| {
            self.local_declaration_names.contains(name)
                || self.shadowed_reads.module_vars.contains(name)
                || self
                    .imports_for_local(name)
                    .any(|import| !import.is_type_only)
        };
        let dropped: Vec<u32> = self
            .new_url_context
            .worker_url_globals
            .iter()
            .filter(|(_, global)| is_bound(global))
            .map(|(span, _)| span.start)
            .collect();
        if dropped.is_empty() {
            return;
        }
        self.semantic_facts.retain(|fact| {
            !matches!(fact, SemanticFact::WorkerScriptUrl(url) if dropped.contains(&url.span_start))
        });
        self.import_load_kind_marks
            .retain(|(span, _)| !dropped.contains(&span.start));
    }

    fn finalize_import_load_kinds(&mut self) {
        if self.import_load_kind_marks.is_empty() {
            return;
        }
        let mut marks = std::mem::take(&mut self.import_load_kind_marks);
        marks.sort_unstable_by_key(|(span, kind)| (span.start, *kind));
        marks.dedup_by_key(|(span, _)| span.start);
        self.semantic_facts
            .extend(marks.into_iter().map(|(span, kind)| {
                SemanticFact::ImportLoadKindOverride(ImportLoadKindOverrideFact {
                    span_start: span.start,
                    kind,
                })
            }));
    }

    fn finalize_cjs_provenance(&mut self) {
        if self
            .flags
            .contains(crate::visitor::VisitorFlags::CJS_SINGLE_STATIC_OBJECT_MAP)
            && !self
                .flags
                .contains(crate::visitor::VisitorFlags::HAS_CJS_ES_MODULE_MARKER)
        {
            self.semantic_facts
                .push(SemanticFact::CjsSingleStaticObjectMap);
        }
    }

    pub(crate) fn into_module_info(
        self,
        file_id: fallow_types::discover::FileId,
        content_hash: u64,
        parsed: ParsedSuppressions,
    ) -> ModuleInfo {
        self.into_module_info_with_facts(
            file_id,
            content_hash,
            parsed,
            AdditionalModuleFacts::default(),
        )
    }

    /// The platform reads the exports of a self-target. Each other target
    /// runs as a separate program and uses every value export.
    fn apply_alchemy_mains(&mut self, mains: crate::alchemy::AlchemyMains) {
        if mains.is_empty() {
            return;
        }
        if !mains.own_exports.is_empty() {
            for export in &mut self.exports {
                if mains
                    .own_exports
                    .iter()
                    .any(|name| export.name.matches_str(name))
                {
                    export.mark_side_effect_used();
                }
            }
        }
        for (index, (source, span)) in mains.targets.into_iter().enumerate() {
            // A JavaScript identifier cannot start with a hash.
            let local_name = format!("#alchemy-main-{index}");
            self.whole_object_uses.push(local_name.clone());
            self.semantic_facts
                .push(SemanticFact::ImportLoadKindOverride(
                    ImportLoadKindOverrideFact {
                        span_start: span.start,
                        kind: ImportLoadKind::OutOfThread,
                    },
                ));
            self.dynamic_imports.push(DynamicImportInfo {
                source,
                span,
                destructured_names: Vec::new(),
                destructured_locals: Vec::new(),
                local_name: Some(local_name),
                is_speculative: true,
                value_escapes: false,
            });
        }
    }

    #[expect(clippy::too_many_lines, reason = "one field per module fact")]
    pub(crate) fn into_module_info_with_facts(
        mut self,
        file_id: fallow_types::discover::FileId,
        content_hash: u64,
        parsed: ParsedSuppressions,
        additional: AdditionalModuleFacts,
    ) -> ModuleInfo {
        self.finalize_cjs_provenance();
        self.finalize_worker_script_urls();
        self.finalize_log_transport_targets();
        self.finalize_import_load_kinds();
        let namespace_object_aliases = self.finalize_resolution_phase();
        let exported_factory_returns = self.collect_exported_factory_returns();
        let exported_factory_return_object_shapes =
            self.collect_exported_factory_return_object_shapes();
        let type_member_types = self.collect_type_member_types();
        Self::deduplicate_local_type_declarations(&mut self.local_type_declarations);
        self.keep_value_merged_namespaces_as_values();
        let runtime_stylesheet_urls = self.html_template_runtime_stylesheet_urls();
        self.semantic_facts.extend(
            additional
                .declaration_merges
                .into_iter()
                .map(SemanticFact::DeclarationMerge),
        );
        self.semantic_facts.extend(additional.federation);
        self.apply_alchemy_mains(additional.alchemy);
        let (suppressions, suppression_extras) = parsed.into_module_parts();
        ModuleInfo {
            security_facts: fallow_types::extract::SecurityFacts {
                security_sinks: self.security_sinks,
                security_sinks_skipped: self.security_sinks_skipped,
                security_unresolved_callee_sites: self.security_unresolved_callee_sites,
                inert_function_exports: self.inert_function_exports,
                tainted_bindings: self.tainted_bindings,
                sanitized_sink_args: self.sanitized_sink_args,
                security_control_sites: self.security_control_sites,
            }
            .into_option(),
            boundary_facts: fallow_types::extract::BoundaryFacts {
                directives: self.directives,
                env_reads: self.env_reads,
                client_only_dynamic_import_spans: self.client_only_dynamic_import_spans,
                misplaced_directives: self.misplaced_directives,
                inline_server_action_exports: self.inline_server_action_exports,
            }
            .into_option(),
            angular_facts: fallow_types::extract::AngularFacts {
                angular_inputs: self.angular_inputs,
                angular_outputs: self.angular_outputs,
                angular_component_selectors: self.angular_component_selectors,
                angular_used_selectors: self.angular_used_selectors,
                angular_entry_component_refs: self.angular_entry_component_refs,
                angular_metadata_only_refs: self.angular_metadata_only_refs,
                injection_tokens: self.injection_tokens,
                has_dynamic_component_render: self
                    .flags
                    .contains(crate::visitor::VisitorFlags::HAS_DYNAMIC_COMPONENT_RENDER),
            }
            .into_option(),
            sfc_facts: fallow_types::extract::SfcComponentFacts {
                di_key_sites: self.di_key_sites,
                svelte_context_sites: self.svelte_context_sites,
                has_dynamic_provide: self
                    .flags
                    .contains(crate::visitor::VisitorFlags::HAS_DYNAMIC_PROVIDE),
                svelte_dispatched_events: self.svelte_dispatched_events,
                has_dynamic_dispatch: self
                    .flags
                    .contains(crate::visitor::VisitorFlags::HAS_DYNAMIC_DISPATCH),
                ..Default::default()
            }
            .into_option(),
            template_facts: fallow_types::extract::TemplateFacts {
                registered_custom_elements: self.registered_custom_elements,
                used_custom_element_tags: {
                    let mut tags: Vec<String> = self.used_custom_element_tags.into_iter().collect();
                    tags.sort_unstable();
                    tags
                },
                ..Default::default()
            }
            .into_option(),
            loader_facts: fallow_types::extract::RouteLoaderFacts {
                load_return_keys: self.load_return_keys,
                has_unharvestable_load: self
                    .flags
                    .contains(crate::visitor::VisitorFlags::HAS_UNHARVESTABLE_LOAD),
                has_load_data_whole_use: self
                    .flags
                    .contains(crate::visitor::VisitorFlags::HAS_LOAD_DATA_WHOLE_USE),
            }
            .into_option(),
            react_facts: fallow_types::extract::ReactFacts {
                component_functions: self.component_functions,
                react_props: self.react_props,
                react_unread_declared_props: self.react_unread_declared_props,
                hook_uses: self.hook_uses,
                render_edges: self.render_edges,
                jsx_tag_only_import_bindings: Vec::new(),
                component_wrappers: self.component_wrappers,
            }
            .into_option(),
            resolver_facts: fallow_types::extract::ResolverExtras {
                runtime_stylesheet_urls,
                auto_import_candidates: self.og_image_template_candidates,
            }
            .into_option(),
            suppression_extras,
            package_facts: fallow_types::extract::PackageFacts {
                package_path_references: self.package_path_references.into_boxed_slice(),
                type_package_references: self.type_package_references.into_boxed_slice(),
                bin_path_references: self.bin_path_references.into_boxed_slice(),
                style_preprocessor_packages: Box::default(),
                package_resolve_sites: finish_package_resolve_sites(self.package_resolve_sites),
                package_resolve_specifiers: finish_package_resolve_sites(
                    self.package_resolve_specifiers,
                ),
                command_invocations: self.command_invocations,
            }
            .into_option(),
            file_id,
            exports: self.exports.into(),
            imports: self.imports,
            re_exports: self.re_exports,
            dynamic_imports: self.dynamic_imports,
            dynamic_import_patterns: self.dynamic_import_patterns,
            require_calls: self.require_calls,
            member_accesses: self.member_accesses.into(),
            semantic_facts: self.semantic_facts.into(),
            whole_object_uses: self.whole_object_uses.into(),
            module_flags: ModuleFlags::from_script(
                self.flags
                    .contains(crate::visitor::VisitorFlags::JSX_RUNTIME_FROM_CONFIG),
            )
            .with_value(
                ModuleFlags::HAS_CJS_EXPORTS,
                self.flags
                    .contains(crate::visitor::VisitorFlags::HAS_CJS_EXPORTS),
            )
            .with_value(
                ModuleFlags::HAS_ANGULAR_COMPONENT_TEMPLATE_URL,
                self.flags
                    .contains(crate::visitor::VisitorFlags::HAS_ANGULAR_COMPONENT_TEMPLATE_URL),
            )
            .with_value(
                ModuleFlags::HAS_OPAQUE_MODULE_LOAD,
                self.opaque_loads.has_any(),
            ),
            content_hash,
            parse_error_count: 0, // Set by the parse layer.
            suppressions,
            unused_import_bindings: Vec::new(),
            type_referenced_import_bindings: Vec::new(),
            value_referenced_import_bindings: Vec::new(),
            line_offsets: std::sync::Arc::default(),
            complexity: Vec::new(),
            flag_uses: Vec::new(),
            flag_registry_facts: None,
            class_heritage: self.class_heritage,
            exported_factory_returns: exported_factory_returns.into(),
            exported_factory_return_object_shapes: exported_factory_return_object_shapes.into(),
            type_member_types: type_member_types.into(),
            local_type_declarations: self.local_type_declarations,
            public_signature_type_references: self.public_signature_type_references,
            namespace_object_aliases,
            callee_uses: self.callee_uses,
            imported_call_sites: self.imported_call_sites.into(),
            import_binding_references: self.import_binding_references.into(),
            proof_facts: proof_sites::module_facts(self.proof_facts),
            declaration_scope: self.declaration_scope,
            triple_slash_reference_paths: self.triple_slash_reference_paths.into_boxed_slice(),
            // Populated in `release_resolution_payload`; empty at construction.
            referenced_import_bindings: Vec::new(),
            component_contracts: None,
            test_signals: None,
            checked_creates: None,
            effect_facts: None,
            function_contracts: (!self.function_contracts.is_empty())
                .then(|| Box::new(self.function_contracts)),
        }
    }

    pub(crate) fn merge_into(mut self, info: &mut ModuleInfo) {
        debug_assert!(
            self.inline_template_findings.is_empty(),
            "merge_into is the SFC-script path, which skips Angular components"
        );
        self.finalize_cjs_provenance();
        self.finalize_worker_script_urls();
        self.finalize_log_transport_targets();
        self.finalize_import_load_kinds();
        let namespace_object_aliases = self.finalize_resolution_phase();
        info.update_resolver_facts(|facts| {
            facts
                .auto_import_candidates
                .append(&mut self.og_image_template_candidates);
        });
        self.merge_module_graph(info, namespace_object_aliases);
        self.merge_security_info(info);
        self.merge_framework_info(info);
    }

    /// Whether an inline HTML script references a local or package module,
    /// dynamic import pattern, or worker script.
    pub(crate) fn has_html_inline_module_references(mut self) -> bool {
        self.finalize_worker_script_urls();
        self.imports
            .iter()
            .any(|imp| !crate::html::is_remote_url(&imp.source))
            || self
                .dynamic_imports
                .iter()
                .any(|imp| !crate::html::is_remote_url(&imp.source))
            || !self.dynamic_import_patterns.is_empty()
            || self.semantic_facts.iter().any(|fact| {
                matches!(
                    fact,
                    SemanticFact::WorkerScriptUrl(url) if !crate::html::is_remote_url(&url.source)
                )
            })
    }

    fn merge_module_graph(
        &mut self,
        info: &mut ModuleInfo,
        mut namespace_object_aliases: Vec<fallow_types::extract::NamespaceObjectAlias>,
    ) {
        // Compute before `self.exports` is drained below; the join reads exports.
        let mut exported_factory_returns = self.collect_exported_factory_returns();
        let mut exported_factory_return_object_shapes =
            self.collect_exported_factory_return_object_shapes();
        let mut type_member_types = self.collect_type_member_types();
        self.rebase_shared_state(info.imports.len() as u32);
        self.merge_import_binding_references(info);
        self.merge_proof_facts(info);
        self.merge_function_contracts(info);
        info.imports.append(&mut self.imports);
        record_extend::append_shared(&mut info.exports, &mut self.exports);
        info.re_exports.append(&mut self.re_exports);
        info.dynamic_imports.append(&mut self.dynamic_imports);
        info.dynamic_import_patterns
            .append(&mut self.dynamic_import_patterns);
        info.require_calls.append(&mut self.require_calls);
        info.update_package_facts(|facts| {
            let mut package_path_references =
                std::mem::take(&mut facts.package_path_references).into_vec();
            package_path_references.append(&mut self.package_path_references);
            facts.package_path_references = package_path_references.into_boxed_slice();
            let mut type_package_references =
                std::mem::take(&mut facts.type_package_references).into_vec();
            type_package_references.append(&mut self.type_package_references);
            facts.type_package_references = type_package_references.into_boxed_slice();
            let mut bin_path_references = std::mem::take(&mut facts.bin_path_references).into_vec();
            bin_path_references.append(&mut self.bin_path_references);
            facts.bin_path_references = bin_path_references.into_boxed_slice();
            let mut package_resolve_sites =
                std::mem::take(&mut facts.package_resolve_sites).into_vec();
            package_resolve_sites.extend(finish_package_resolve_sites(std::mem::take(
                &mut self.package_resolve_sites,
            )));
            facts.package_resolve_sites = package_resolve_sites.into_boxed_slice();
            let mut package_resolve_specifiers =
                std::mem::take(&mut facts.package_resolve_specifiers).into_vec();
            package_resolve_specifiers.extend(finish_package_resolve_sites(std::mem::take(
                &mut self.package_resolve_specifiers,
            )));
            facts.package_resolve_specifiers = package_resolve_specifiers.into_boxed_slice();
            facts
                .command_invocations
                .append(&mut self.command_invocations);
        });
        record_extend::append_shared(&mut info.member_accesses, &mut self.member_accesses);
        record_extend::append_shared(&mut info.whole_object_uses, &mut self.whole_object_uses);
        // Carry typed semantic facts through the SFC merge path; without this
        // every fact kind (factory-fn, fluent-chain, typed-property-hop, ...)
        // was silently dropped for Vue/Svelte `<script>` blocks, so the
        // analyze-layer cross-module joins never saw SFC consumers. See finding
        // #1785 (review finding).
        if !self.semantic_facts.is_empty() {
            let mut semantic_facts = std::mem::take(&mut info.semantic_facts).to_vec();
            semantic_facts.append(&mut self.semantic_facts);
            crate::shared_state::bound_merged_facts(&mut semantic_facts);
            info.semantic_facts = semantic_facts.into();
        }
        info.module_flags
            .insert(fallow_types::flag_set!(ModuleFlags {
                HAS_CJS_EXPORTS: self
                    .flags
                    .contains(crate::visitor::VisitorFlags::HAS_CJS_EXPORTS),
                HAS_ANGULAR_COMPONENT_TEMPLATE_URL: self
                    .flags
                    .contains(crate::visitor::VisitorFlags::HAS_ANGULAR_COMPONENT_TEMPLATE_URL),
                HAS_OPAQUE_MODULE_LOAD: self.opaque_loads.has_any(),
            }));
        info.class_heritage.append(&mut self.class_heritage);
        if !exported_factory_returns.is_empty() {
            let mut merged = std::mem::take(&mut info.exported_factory_returns).to_vec();
            merged.append(&mut exported_factory_returns);
            info.exported_factory_returns = merged.into();
        }
        if !exported_factory_return_object_shapes.is_empty() {
            let mut merged =
                std::mem::take(&mut info.exported_factory_return_object_shapes).to_vec();
            merged.append(&mut exported_factory_return_object_shapes);
            info.exported_factory_return_object_shapes = merged.into();
        }
        if !type_member_types.is_empty() {
            let mut merged = std::mem::take(&mut info.type_member_types).to_vec();
            merged.append(&mut type_member_types);
            info.type_member_types = merged.into();
        }

        info.local_type_declarations
            .append(&mut self.local_type_declarations);
        Self::deduplicate_local_type_declarations(&mut info.local_type_declarations);
        info.public_signature_type_references
            .append(&mut self.public_signature_type_references);
        info.namespace_object_aliases
            .append(&mut namespace_object_aliases);
        info.callee_uses.append(&mut self.callee_uses);

        if !self.imported_call_sites.is_empty() {
            let mut calls = std::mem::take(&mut info.imported_call_sites).to_vec();
            calls.append(&mut self.imported_call_sites);
            info.imported_call_sites = calls.into();
        }
    }

    fn merge_framework_info(&mut self, info: &mut ModuleInfo) {
        info.update_boundary_facts(|facts| {
            facts.directives.append(&mut self.directives);
            facts
                .client_only_dynamic_import_spans
                .append(&mut self.client_only_dynamic_import_spans);
            facts.env_reads.append(&mut self.env_reads);
            facts
                .misplaced_directives
                .append(&mut self.misplaced_directives);
            facts
                .inline_server_action_exports
                .append(&mut self.inline_server_action_exports);
        });
        info.update_loader_facts(|facts| {
            facts.load_return_keys.append(&mut self.load_return_keys);
            facts.has_unharvestable_load |= self
                .flags
                .contains(crate::visitor::VisitorFlags::HAS_UNHARVESTABLE_LOAD);
            facts.has_load_data_whole_use |= self
                .flags
                .contains(crate::visitor::VisitorFlags::HAS_LOAD_DATA_WHOLE_USE);
        });
        info.update_angular_facts(|facts| {
            facts.injection_tokens.append(&mut self.injection_tokens);
            facts.angular_inputs.append(&mut self.angular_inputs);
            facts.angular_outputs.append(&mut self.angular_outputs);
            facts
                .angular_component_selectors
                .append(&mut self.angular_component_selectors);
            facts
                .angular_used_selectors
                .append(&mut self.angular_used_selectors);
            facts
                .angular_entry_component_refs
                .append(&mut self.angular_entry_component_refs);
            facts
                .angular_metadata_only_refs
                .append(&mut self.angular_metadata_only_refs);
            facts.has_dynamic_component_render |= self
                .flags
                .contains(crate::visitor::VisitorFlags::HAS_DYNAMIC_COMPONENT_RENDER);
        });
        info.update_sfc_facts(|facts| {
            facts.di_key_sites.append(&mut self.di_key_sites);
            facts
                .svelte_context_sites
                .append(&mut self.svelte_context_sites);
            facts.has_dynamic_provide |= self
                .flags
                .contains(crate::visitor::VisitorFlags::HAS_DYNAMIC_PROVIDE);
            facts
                .svelte_dispatched_events
                .append(&mut self.svelte_dispatched_events);
            facts.has_dynamic_dispatch |= self
                .flags
                .contains(crate::visitor::VisitorFlags::HAS_DYNAMIC_DISPATCH);
        });
        self.merge_template_emits(info);
    }
}
