//! Moves the spans of an extractor from a parsed body to its host file.
//!
//! A `.vue`, `.svelte`, `.astro` or `.mdx` file parses only part of its source.
//! Each fact that a detector reads as a byte offset must pass through this
//! remap, or the detector reports a position in the body as a position in the
//! file.

use fallow_types::extract::{ArgFact, MarkupSinkAnchor, ObjectReads};
use oxc_span::Span;

use super::{ModuleInfoExtractor, PendingBindingForward};

/// The start of each key of an object literal argument.
fn object_key_starts(arg: &mut ArgFact) -> impl Iterator<Item = &mut u32> {
    let keys = match arg {
        ArgFact::Object(keys) => keys.as_mut_slice(),
        _ => &mut [],
    };
    keys.iter_mut().filter_map(|key| key.span_start.as_mut())
}

impl ModuleInfoExtractor {
    pub(crate) fn remap_spans_with(&mut self, mut remap: impl FnMut(Span) -> Span) {
        self.remap_non_security_spans_with(&mut remap);
        self.remap_security_spans(&mut remap);
    }

    /// Move the security spans of a markup snippet with `remap` and each other
    /// span to `anchor`. Record the anchor of each sink, because a suppression
    /// comment can only precede the whole tag.
    pub(crate) fn remap_markup_spans(&mut self, anchor: u32, mut remap: impl FnMut(Span) -> Span) {
        self.remap_non_security_spans_with(&mut |_| Span::new(anchor, anchor));
        self.remap_security_spans(&mut remap);
        self.markup_sink_anchors
            .extend(self.security_sinks.iter().map(|sink| MarkupSinkAnchor {
                sink_start: sink.span_start,
                anchor,
            }));
    }

    fn remap_non_security_spans_with(&mut self, remap: &mut impl FnMut(Span) -> Span) {
        self.remap_graph_spans(remap);
        self.remap_type_and_signature_spans(remap);
        self.remap_handled_spans(remap);
        self.remap_site_offsets(remap);
        self.remap_shared_state(remap);
    }

    /// Remap the facts that store only the start offset of a site.
    fn remap_site_offsets(&mut self, remap: &mut impl FnMut(Span) -> Span) {
        // `remap` keeps the empty span at offset 0 unchanged, but a site is
        // never empty, so a one-byte span maps every site start.
        let mut remap_start = |start: u32| remap(Span::new(start, start + 1)).start;
        for call in &mut self.imported_call_sites {
            call.span_start = remap_start(call.span_start);
        }
        for reference in &mut self.import_binding_references {
            reference.span_start = remap_start(reference.span_start);
        }
        super::proof_sites::remap_starts(&mut self.proof_facts, &mut remap_start);
        super::proof_sites::remap_block_wrapper_starts(&mut self.proof_scan, &mut remap_start);
        self.remap_contract_offsets(&mut remap_start);
        for start in self
            .callee_uses
            .iter_mut()
            .flat_map(|callee| callee.span_starts.iter_mut())
        {
            *start = remap_start(*start);
        }
        for invocation in &mut self.command_invocations {
            invocation.span_start = remap_start(invocation.span_start);
        }
        for site in &mut self.di_key_sites {
            site.span_start = remap_start(site.span_start);
        }
        for site in &mut self.misplaced_directives {
            site.span_start = remap_start(site.span_start);
        }
        for start in &mut self.client_only_dynamic_import_spans {
            *start = remap_start(*start);
        }
        for read in &mut self.env_reads {
            read.span_start = remap_start(read.span_start);
        }
        for fact in &mut self.semantic_facts {
            if let fallow_types::extract::SemanticFact::NewDynamicImportMember(span_start)
            | fallow_types::extract::SemanticFact::AmbientValueExport(span_start)
            | fallow_types::extract::SemanticFact::TypeOnlyNamespaceExport(span_start) = fact
            {
                *span_start = remap_start(*span_start);
            }
            if let fallow_types::extract::SemanticFact::OuterClientWrite(write) = fact {
                write.span_start = remap_start(write.span_start);
                write.transaction_start = remap_start(write.transaction_start);
            }
        }
    }

    fn remap_contract_offsets(&mut self, remap_start: &mut impl FnMut(u32) -> u32) {
        for contract in &mut self.function_contracts.declarations {
            contract.span_start = remap_start(contract.span_start);
            for key in &mut contract.return_keys {
                key.span_start = remap_start(key.span_start);
            }
            for param in &mut contract.params {
                param.span_start = remap_start(param.span_start);
                for key in &mut param.keys {
                    key.span_start = remap_start(key.span_start);
                }
                if let Some(ObjectReads::UnreadDeclared(keys)) = &mut param.object_reads {
                    for key in keys {
                        key.span_start = remap_start(key.span_start);
                    }
                }
            }
        }
        for site in self
            .function_contracts
            .calls
            .iter_mut()
            .flat_map(|calls| calls.sites.iter_mut())
        {
            site.span_start = remap_start(site.span_start);
            for start in site.args.iter_mut().flat_map(object_key_starts) {
                *start = remap_start(*start);
            }
        }
        for escape in &mut self.function_contracts.escapes {
            escape.span_start = remap_start(escape.span_start);
        }
    }

    /// Remap import/export/re-export/dynamic-import/require graph spans.
    fn remap_graph_spans(&mut self, remap: &mut impl FnMut(Span) -> Span) {
        for export in &mut self.exports {
            export.span = remap(export.span);
            for member in export.members_mut() {
                member.span = remap(member.span);
            }
        }
        for import in &mut self.imports {
            import.span = remap(import.span);
            import.source_span = remap(import.source_span);
            import.statement_span = remap(import.statement_span);
        }
        for re_export in &mut self.re_exports {
            re_export.span = remap(re_export.span);
            re_export.statement_span = remap(re_export.statement_span);
            re_export.source_span = remap(re_export.source_span);
        }
        for dynamic_import in &mut self.dynamic_imports {
            dynamic_import.span = remap(dynamic_import.span);
        }
        for pattern in &mut self.dynamic_import_patterns {
            pattern.span = remap(pattern.span);
        }
        for (span, _) in &mut self.import_load_kind_marks {
            *span = remap(*span);
        }
        for (span, _) in &mut self.new_url_context.worker_url_globals {
            *span = remap(*span);
        }
        for fact in &mut self.semantic_facts {
            if let fallow_types::extract::SemanticFact::WorkerScriptUrl(url) = fact {
                let span = remap(Span::new(url.span_start, url.span_end));
                url.span_start = span.start;
                url.span_end = span.end;
            }
        }
        for require_call in &mut self.require_calls {
            require_call.span = remap(require_call.span);
        }
        for (_, span) in &mut self.package_resolve_sites {
            *span = remap(*span);
        }
        for (_, span) in &mut self.package_resolve_specifiers {
            *span = remap(*span);
        }
    }

    /// Remap type declarations, signature references, pending specifiers, and
    /// local class member spans.
    fn remap_type_and_signature_spans(&mut self, remap: &mut impl FnMut(Span) -> Span) {
        for declaration in &mut self.local_type_declarations {
            declaration.span = remap(declaration.span);
        }
        for reference in &mut self.public_signature_type_references {
            reference.span = remap(reference.span);
        }
        for reference in &mut self.local_signature_type_references {
            reference.span = remap(reference.span);
        }
        for specifier in &mut self.pending_local_export_specifiers {
            specifier.span = remap(specifier.span);
        }
        for forward in &mut self.pending_binding_forwards {
            if let PendingBindingForward::ExportAssignment { span, .. } = forward {
                *span = remap(*span);
            }
        }
        for class in self.local_class_exports.values_mut() {
            for member in &mut class.members {
                member.span = remap(member.span);
            }
        }
    }

    /// Remap the deduped handled-require / handled-import span sets.
    fn remap_handled_spans(&mut self, remap: &mut impl FnMut(Span) -> Span) {
        self.handled_require_spans = self
            .handled_require_spans
            .iter()
            .map(|span| remap(*span))
            .collect();
        self.handled_import_spans = self
            .handled_import_spans
            .iter()
            .map(|span| remap(*span))
            .collect();
    }

    /// Remap inline-template, security sink, security control and taint source
    /// spans.
    fn remap_security_spans(&mut self, remap: &mut impl FnMut(Span) -> Span) {
        for finding in &mut self.inline_template_findings {
            finding.decorator_start =
                remap(Span::new(finding.decorator_start, finding.decorator_start)).start;
        }
        for sink in &mut self.security_sinks {
            let span = remap(Span::new(sink.span_start, sink.span_end));
            sink.span_start = span.start;
            sink.span_end = span.end;
        }
        for skipped in &mut self.security_unresolved_callee_sites {
            let span = remap(Span::new(skipped.span_start, skipped.span_end));
            skipped.span_start = span.start;
            skipped.span_end = span.end;
        }
        for arg in &mut self.sanitized_sink_args {
            arg.span_start = remap(Span::new(arg.span_start, arg.span_start)).start;
        }
        for control in &mut self.security_control_sites {
            let span = remap(Span::new(control.span_start, control.span_end));
            control.span_start = span.start;
            control.span_end = span.end;
        }
        for binding in &mut self.tainted_bindings {
            // `0` means that the binding has no source read.
            let start = binding.source_span_start;
            if start != 0 {
                binding.source_span_start = remap(Span::new(start, start + 1)).start;
            }
        }
    }
}
