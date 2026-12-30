//! Check returned objects before the parameter rule excludes single callers.
//!
//! A function that returns `{ ...result }` gives the keys of `result` to its own
//! callers, so the rule also reads the callers of that function.

use fallow_types::discover::FileId;
use fallow_types::extract::{CallTarget, ExportName, FunctionContract, ResultFlags};
use fallow_types::suppress::Rule;
use rustc_hash::{FxHashMap, FxHashSet};

use super::{FnId, Gate, byte_offset_to_line_col, facts, import_export_name};
use crate::graph::{EffectiveExportResolution, ExportNamespace};
use crate::resolve::ResolveResult;
use crate::results::{UnusedReturnKey, UnusedReturnKeyFinding};
use crate::suppress::SuppressionContext;

/// What the callers of a function do with the returned object.
#[derive(Default)]
struct CallerReads<'a> {
    /// Each key that a caller reads. The flag is `true` when a caller invokes
    /// the value with the object as the receiver.
    names: FxHashMap<&'a str, bool>,
    /// An `await` can call a `then` method of the object or of a copy.
    awaited: bool,
    /// A caller spreads the object, which runs each getter.
    copied: bool,
    /// A type can require a key of the object, or a caller can call a method
    /// that the reads do not show. The rule accepts this for a direct read,
    /// but not for a copy.
    unsafe_copy: bool,
}

/// The most keys that the callers of one function read through copies. A
/// function with more reads has an unsupported use, so a long chain of copies
/// stays cheap.
const MAX_CALLER_READS: usize = 512;

/// The caller reads of the functions that the rule visited, `None` for a
/// function with an unsupported use.
type CallerReadsById<'a> = FxHashMap<FnId, Option<CallerReads<'a>>>;

impl<'a> Gate<'a> {
    pub(super) fn unused_return_keys(
        &self,
        suppressions: &SuppressionContext<'_>,
    ) -> Vec<UnusedReturnKeyFinding> {
        let mut findings = Vec::new();
        let typed = self.typed_results();
        let mut memo = CallerReadsById::default();
        let offsets = self.input.line_offsets_by_file;
        for module in self.input.modules {
            let file = module.file_id;
            let Some(node) = self
                .input
                .graph
                .module(file)
                .filter(|node| node.is_runtime_reachable())
            else {
                continue;
            };
            let Some(facts) = facts(module) else { continue };
            for (index, contract) in facts.declarations.iter().enumerate() {
                let Ok(index) = u32::try_from(index) else {
                    break;
                };
                let Some(reads) = self.return_reads((file, index), contract, &typed, &mut memo)
                else {
                    continue;
                };
                let (function_line, _) =
                    byte_offset_to_line_col(offsets, file, contract.span_start);
                if suppressions.is_suppressed(file, function_line, Rule::UnusedReturnKey) {
                    continue;
                }
                let unread = contract.return_keys.iter().filter(|key| {
                    !(key.read_by_method
                        || (key.used_by_copy && reads.copied)
                        || reads.names.contains_key(key.name.as_str()))
                });
                for key in unread {
                    let (line, col) = byte_offset_to_line_col(offsets, file, key.span_start);
                    if suppressions.is_suppressed(file, line, Rule::UnusedReturnKey) {
                        continue;
                    }
                    let mut finding = UnusedReturnKeyFinding::with_actions(UnusedReturnKey {
                        path: node.path.clone(),
                        function_name: contract.binding_name.to_string(),
                        key_name: key.name.clone(),
                        line,
                        col,
                    });
                    finding.spelling.clone_from(&key.spelling);
                    findings.push(finding);
                }
            }
        }
        findings
    }

    /// The caller reads of a function with return keys. A method read
    /// protects its key but cannot supply the required caller read.
    fn return_reads<'m>(
        &self,
        id: FnId,
        contract: &FunctionContract,
        typed: &FxHashSet<FnId>,
        memo: &'m mut CallerReadsById<'a>,
    ) -> Option<&'m CallerReads<'a>> {
        if contract.return_keys.is_empty() {
            return None;
        }
        self.visit_callers(id, typed, memo);
        let caller = memo.get(&id)?.as_ref()?;
        let names = &caller.names;
        let mut has_read = false;
        let mut known_calls = 0;
        for key in &contract.return_keys {
            if let Some(invokes) = names.get(key.name.as_str()) {
                let opaque = key.opaque_method || caller.copied && key.used_by_copy;
                if opaque && *invokes {
                    return None;
                }
                has_read = true;
                known_calls += usize::from(*invokes);
            }
        }
        // A copy inherits each other method that a caller invokes, for
        // example `valueOf`. Such a method gets the whole object.
        let calls = names.values().filter(|invokes| **invokes).count();
        (has_read && (!caller.copied || calls == known_calls)).then_some(caller)
    }

    /// Fill `memo` for `id` and for each function that forwards its result.
    /// An entry is `None` while its forwards are open, so each function that
    /// reaches a cycle of forwards has an unsupported use.
    fn visit_callers(&self, id: FnId, typed: &FxHashSet<FnId>, memo: &mut CallerReadsById<'a>) {
        let mut stack = Vec::new();
        let mut next = Some(id);
        loop {
            if let Some(id) = next.take().filter(|id| !memo.contains_key(id)) {
                memo.insert(id, None);
                stack.push((id, self.forwards(id)));
            }
            let Some((id, forwards)) = stack.last_mut() else {
                return;
            };
            next = forwards.next();
            if next.is_none() {
                let id = *id;
                let reads = self.caller_reads(id, typed, memo);
                memo.insert(id, reads);
                stack.pop();
            }
        }
    }

    /// The functions whose result type another type can read. A type-only
    /// import or re-export can only serve types, so it counts for each function
    /// that it names. Thus the rule does not follow the names that it adds.
    fn typed_results(&self) -> FxHashSet<FnId> {
        let mut typed = FxHashSet::default();
        // Many modules can import one type.
        let mut seen = FxHashSet::default();
        let mut add = |target: Option<&ResolveResult>, name: Option<&'a str>| {
            let file = match target {
                None | Some(ResolveResult::Unresolvable(_)) => None,
                Some(target) => match target.internal_file_id() {
                    Some(file) => Some(file),
                    // A package outside the project exports no function of it.
                    None => return,
                },
            };
            if seen.insert((file, name)) {
                typed.extend(self.typed_exports(file, name));
            }
        };
        let mut local = Vec::new();
        for module in self.input.modules {
            for (index, import) in module.imports.iter().enumerate() {
                // An import type without a name can read each export.
                if import.is_type_only {
                    let target = self.resolved_import(module, index);
                    add(
                        target.map(|import| &import.target),
                        import_export_name(import.imported_name()),
                    );
                }
            }
            if let Some(resolved) = self.resolved.get(&module.file_id) {
                for re_export in resolved
                    .re_exports
                    .iter()
                    .filter(|re_export| re_export.info.is_type_only)
                {
                    let name = re_export.info.imported_name.as_str();
                    add(
                        Some(&re_export.target),
                        Some(name).filter(|name| *name != "*"),
                    );
                }
            }
            for query in facts(module)
                .into_iter()
                .flat_map(|facts| &facts.type_queries)
            {
                match query.target {
                    CallTarget::Local(index) => local.push((module.file_id, index)),
                    CallTarget::Import(index) => {
                        let index = index as usize;
                        // The loop above adds each type-only import.
                        if let Some(import) = module
                            .imports
                            .get(index)
                            .filter(|import| !import.is_type_only)
                        {
                            // The first name after a namespace import.
                            let member = query.member_path.split('.').next();
                            let name = import_export_name(import.imported_name())
                                .or_else(|| member.filter(|name| !name.is_empty()));
                            let target = self.resolved_import(module, index);
                            add(target.map(|import| &import.target), name);
                        }
                    }
                }
            }
        }
        typed.extend(local);
        typed.extend(self.augmented_functions());
        typed
    }

    /// The functions that a type in a module augmentation can name. The names
    /// come from the augmented module, so each function that has the name, or
    /// that a module exports with the name, counts.
    fn augmented_functions(&self) -> Vec<FnId> {
        let contract_facts = || {
            let modules = self.input.modules.iter();
            modules.filter_map(|module| Some((module.file_id, facts(module)?)))
        };
        let names: FxHashSet<&str> = contract_facts()
            .flat_map(|(_, facts)| &facts.augmentation_names)
            .map(AsRef::as_ref)
            .collect();
        if names.is_empty() {
            return Vec::new();
        }
        let exported = self.input.modules.iter().flat_map(|module| {
            let own = module
                .exports
                .iter()
                .filter_map(|export| match &export.name {
                    ExportName::Named(name) => Some(name.as_str()),
                    ExportName::Default => None,
                });
            let re_exports = module.re_exports.iter();
            own.chain(re_exports.map(|re_export| re_export.exported_name.as_str()))
                .filter(|name| names.contains(name))
                .flat_map(|name| self.typed_exports(Some(module.file_id), Some(name)))
        });
        let declared = contract_facts().flat_map(|(file, facts)| {
            (0..)
                .zip(&facts.declarations)
                .filter(|(_, contract)| names.contains(&*contract.binding_name))
                .map(move |(index, _)| (file, index))
        });
        exported.chain(declared).collect()
    }

    /// The functions that a type of the export `name` of `file` can read.
    /// `None` for `name` stands for each export, and `None` for `file` for an
    /// unresolved module.
    fn typed_exports(&self, file: Option<FileId>, name: Option<&str>) -> Vec<FnId> {
        let graph = self.input.graph;
        match (file, name) {
            (Some(file), None) => {
                self.surface_functions(graph.unique_export_bindings(file, ExportNamespace::Value))
            }
            (Some(file), Some(name))
                if let EffectiveExportResolution::Unique(binding) =
                    graph.resolve_export(file, name, ExportNamespace::Value) =>
            {
                self.surface_functions([binding])
            }
            (_, name) => name
                .and_then(|name| self.by_export_name.get(name))
                .cloned()
                .unwrap_or_default(),
        }
    }

    /// The functions that return a new object with a spread of the result.
    fn forwards(&self, id: FnId) -> impl Iterator<Item = FnId> {
        self.results
            .get(&id)
            .into_iter()
            .flatten()
            .filter_map(|(file, group)| Some((*file, group.return_keys.as_ref()?)))
            .flat_map(|(file, reads)| {
                reads
                    .forwards
                    .iter()
                    .map(move |forward| (file, forward.contract))
            })
    }

    /// One unsupported use anywhere invalidates the whole set.
    fn caller_reads(
        &self,
        id: FnId,
        typed: &FxHashSet<FnId>,
        memo: &CallerReadsById<'a>,
    ) -> Option<CallerReads<'a>> {
        if self.blocked.contains_key(&id) {
            return None;
        }
        let is_async = self.contract(id)?.is_async;
        let mut caller = CallerReads {
            awaited: is_async,
            unsafe_copy: typed.contains(&id),
            ..CallerReads::default()
        };
        for (file, group) in self.results.get(&id)? {
            let reads = group.return_keys.as_ref()?;
            if is_async && reads.requires_sync {
                return None;
            }
            caller.awaited |= reads.flags.contains(ResultFlags::AWAITED);
            caller.copied |= reads.flags.contains(ResultFlags::COPIED);
            caller.unsafe_copy |= reads.flags.contains(ResultFlags::UNSAFE_COPY);
            for read in &reads.names {
                *caller.names.entry(&read.name).or_default() |= read.invokes;
            }
            for forward in &reads.forwards {
                let copy = memo.get(&(*file, forward.contract))?.as_ref()?;
                if copy.unsafe_copy || copy.awaited && !forward.literal.can_await() {
                    return None;
                }
                caller.awaited |= copy.awaited;
                for (name, invokes) in &copy.names {
                    if forward.literal.reaches(name, *invokes)? {
                        *caller.names.entry(name).or_default() |= *invokes;
                    }
                }
            }
        }
        let supported =
            !caller.copied || !caller.unsafe_copy && caller.names.len() <= MAX_CALLER_READS;
        supported.then_some(caller)
    }

    fn contract(&self, (file, index): FnId) -> Option<&'a FunctionContract> {
        facts(self.modules.get(&file)?)?
            .declarations
            .get(usize::try_from(index).ok()?)
    }
}
