//! The identifiers that read untrusted data, by position.

use oxc_ast::ast::*;
use oxc_semantic::SemanticBuilder;
use rustc_hash::{FxHashMap, FxHashSet};

use fallow_types::extract::TaintedBinding;

use super::super::{DIRECT_TAINT_HOP, ReadShape, read_name, read_shape};
use super::visit_source_flow::{can_hold_source, source_reads};
use crate::visitor::{ModuleInfoExtractor, VisitorFlags};

/// The property of an object that holds untrusted data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SourceProperty {
    pub(super) name: &'static str,
    /// The source path that a read of the property records.
    pub(super) source: &'static str,
}

/// The property of a message event that holds its payload.
pub(in crate::visitor) const MESSAGE_DATA_PROPERTY: &str = "data";

/// The sources that the identifiers of a program read. The key is the start of
/// the identifier: `data`, or `event` in `event.data`.
#[derive(Debug, Default, Clone)]
pub struct SourceReads {
    sources: FxHashMap<u32, &'static str>,
    /// The identifiers that read an object with a source property.
    objects: FxHashMap<u32, SourceProperty>,
    /// The start of the first read of each source.
    first: FxHashMap<&'static str, u32>,
    /// The names in `<name>.data` that hold no message event.
    other_names: FxHashSet<u32>,
    /// The text of these names, for all programs of the file.
    other_receivers: FxHashSet<String>,
    /// The text of the names that can hold a message event.
    receivers: FxHashSet<String>,
}

impl SourceReads {
    pub(super) fn record(&mut self, root: u32, source: &'static str, start: u32) {
        self.sources.insert(root, source);
        let first = self.first.entry(source).or_insert(start);
        *first = start.min(*first);
    }

    pub(super) fn record_object(&mut self, root: u32, property: SourceProperty) {
        self.objects.insert(root, property);
    }

    pub(in crate::visitor) fn is_empty(&self) -> bool {
        self.sources.is_empty() && self.objects.is_empty() && self.other_names.is_empty()
    }

    /// Whether the name at `start` reads a source.
    pub(super) fn is_source(&self, start: u32) -> bool {
        self.sources.contains_key(&start)
    }

    pub(super) fn record_other_names(&mut self, other: Vec<(u32, String)>, kept: Vec<String>) {
        for (root, name) in other {
            self.other_names.insert(root);
            self.other_receivers.insert(name);
        }
        self.receivers.extend(kept);
    }

    /// Whether `ident` is the name in an `event.data` that is no message data.
    pub(in crate::visitor) fn holds_no_message_event(
        &self,
        ident: &IdentifierReference<'_>,
    ) -> bool {
        self.other_names.contains(&ident.span.start)
    }

    /// Remove the path `event.data` from the source paths of a member chain when
    /// `event` holds no message event.
    pub(in crate::visitor) fn remove_other_names(
        &self,
        expr: &Expression<'_>,
        paths: &mut Vec<String>,
    ) {
        if !self.other_names.is_empty()
            && let Some(root) = chain_root(expr)
            && self.holds_no_message_event(root)
        {
            let path = format!("{}.{MESSAGE_DATA_PROPERTY}", root.name);
            paths.retain(|other| *other != path);
        }
    }

    /// The source that `ident` reads.
    pub(in crate::visitor) fn of_name(
        &self,
        ident: &IdentifierReference<'_>,
    ) -> Option<&'static str> {
        self.sources.get(&ident.span.start).copied()
    }

    /// The source that a member chain reads: `event.data`, `data.url`.
    pub(in crate::visitor) fn of_chain(&self, expr: &Expression<'_>) -> Option<&'static str> {
        if self.sources.is_empty() {
            return None;
        }
        self.of_name(chain_root(expr)?)
    }

    /// The source that a helper reads when it gets `argument` and returns the
    /// property path `suffix` of it.
    pub(super) fn of_helper_argument(
        &self,
        argument: &Expression<'_>,
        suffixes: &[String],
    ) -> Option<&'static str> {
        if let Some(source) = self.of_chain(argument) {
            return Some(source);
        }
        let property = self.objects.get(&read_name(argument)?.span.start)?;
        suffixes
            .iter()
            .any(|suffix| suffix.split('.').next() == Some(property.name))
            .then_some(property.source)
    }
}

/// The name at the start of a member chain.
fn chain_root<'b, 'a>(expr: &'b Expression<'a>) -> Option<&'b IdentifierReference<'a>> {
    let mut expr = expr;
    loop {
        crate::cost::walk_step();
        expr = match read_shape(expr) {
            ReadShape::Member(member) => member.object(),
            ReadShape::Other(Expression::AwaitExpression(awaited)) => &awaited.argument,
            ReadShape::Other(Expression::Identifier(ident)) => return Some(ident),
            ReadShape::Call(_) | ReadShape::Other(_) => return None,
        };
    }
}

impl ModuleInfoExtractor {
    /// Find the source reads of `program`. An SFC visits several programs with
    /// one extractor, and their positions can repeat, so no read of the last
    /// program can stay.
    pub(in crate::visitor) fn record_program_source_reads(&mut self, program: &Program<'_>) {
        if self.flags.contains(VisitorFlags::SKIP_SECURITY)
            || self.flags.contains(VisitorFlags::HAS_SOURCE_READS)
        {
            return;
        }
        let reads = if can_hold_source(program) {
            let semantic = SemanticBuilder::new().build(program).semantic;
            source_reads(program, semantic.scoping())
        } else {
            SourceReads::default()
        };
        let last = std::mem::replace(&mut self.source_reads, reads);
        self.source_reads
            .other_receivers
            .extend(last.other_receivers);
        self.source_reads.receivers.extend(last.receivers);
    }

    /// Use the source reads of the only program of the file.
    pub(crate) fn set_source_reads(&mut self, reads: SourceReads) {
        self.flags = self.flags.with(VisitorFlags::HAS_SOURCE_READS);
        self.source_reads = reads;
    }

    /// The names in `<name>.data` that hold no message event at any read.
    pub(in crate::visitor) fn take_other_receivers(&mut self) -> Vec<String> {
        let reads = std::mem::take(&mut self.source_reads);
        let mut names: Vec<_> = reads
            .other_receivers
            .into_iter()
            .filter(|name| !reads.receivers.contains(name))
            .collect();
        names.sort_unstable();
        names
    }

    /// Add a binding for each source that the program reads, so the module
    /// counts as a reader of untrusted data. The local is not an identifier, so
    /// no sink argument can name it. The bindings come after the walk and use
    /// no slot of the module limit, because a slot can hold the only source of
    /// another candidate.
    pub(in crate::visitor) fn finish_source_reads(&mut self) {
        let mut reads: Vec<_> = self.source_reads.first.drain().collect();
        reads.sort_unstable_by_key(|(_, start)| *start);
        for (source, start) in reads {
            if self.tainted_bindings.iter().any(|b| b.local == source) {
                continue;
            }
            self.tainted_bindings.push(TaintedBinding {
                local: source.to_string(),
                source_path: source.to_string(),
                source_span_start: start,
            });
            self.tainted_binding_hops.push(DIRECT_TAINT_HOP);
        }
    }
}
