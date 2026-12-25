//! Exported instance bindings, Playwright fixtures, and the resolution of factory
//! calls, returns, aliases and object shapes.

use super::*;

/// The most reads that finalization credits by name to passed-on factory
/// results. It bounds the product of reads and factory calls in a bundle.
const MAX_PASSED_ON_CREDITS: usize = 65_536;

/// What the factory return candidates of a module credit.
#[derive(Default)]
struct FactoryCandidateCredits {
    /// `(local, class)` for a local that holds one class everywhere.
    binding_targets: Vec<(String, String)>,
    member_accesses: Vec<MemberAccess>,
    /// `(callee, member, awaited)` for an imported callee.
    factory_facts: Vec<(String, String, bool)>,
    /// `(callee, property path, member)` for an imported callee.
    object_property_facts: Vec<(String, String, String)>,
}

impl ModuleInfoExtractor {
    pub(super) fn record_exported_instance_bindings(&mut self) {
        if self.binding_target_names.is_empty() {
            return;
        }

        for export in self.exports.clone() {
            let Some(local_name) = export.local_name() else {
                continue;
            };
            let (target_name, factory_method) = match self.binding_target_names.get(local_name) {
                Some(BindingTarget::Class(class_name)) => (class_name.clone(), None),
                Some(BindingTarget::FactoryCall {
                    callee_object,
                    callee_method,
                }) => (callee_object.clone(), Some(callee_method.clone())),
                Some(BindingTarget::Ambiguous) | None => continue,
            };
            self.semantic_facts
                .push(SemanticFact::InstanceExportBinding(
                    InstanceExportBindingFact {
                        export_name: export.name.to_string(),
                        target_name,
                        factory_method,
                    },
                ));
        }
    }

    pub(super) fn resolve_playwright_factory_call_definitions(&mut self) {
        let pending_calls = std::mem::take(&mut self.pending_playwright_factory_calls);
        let pending_aliases = std::mem::take(&mut self.pending_playwright_factory_aliases);
        let local_fixture_defs = std::mem::take(&mut self.playwright_local_fixture_defs);
        if pending_calls.is_empty() && pending_aliases.is_empty() {
            return;
        }

        let mut factory_bindings: FxHashMap<String, Vec<(String, String)>> = FxHashMap::default();
        // Helper bindings on an imported base, keyed by helper name. Each entry
        // is `(base, fixture, type)` and becomes a conditional fact.
        let mut conditional_bindings: FxHashMap<String, Vec<(String, String, String)>> =
            FxHashMap::default();
        for entry in pending_calls {
            match entry.base_name {
                Some(base) if !self.is_playwright_test_name(&base) => {
                    if !self.is_conditional_playwright_base(&base) {
                        continue;
                    }
                    conditional_bindings
                        .entry(entry.test_name)
                        .or_default()
                        .extend(entry.type_bindings.into_iter().map(
                            |(fixture_name, type_name)| (base.clone(), fixture_name, type_name),
                        ));
                }
                _ => factory_bindings
                    .entry(entry.test_name)
                    .or_default()
                    .extend(entry.type_bindings),
            }
        }
        for bindings in factory_bindings.values_mut() {
            bindings.sort();
            bindings.dedup();
        }
        for bindings in conditional_bindings.values_mut() {
            bindings.sort();
            bindings.dedup();
        }

        let max_iters = pending_aliases.len() + 1;
        for _ in 0..max_iters {
            let mut changed = false;
            for (caller, callee) in &pending_aliases {
                if factory_bindings.contains_key(caller) {
                    continue;
                }
                // Inherit from another captured helper factory OR a local
                // `base.extend<T>({...})` fixture const wrapped via `<X>.extend(...)`
                // (issue #1791). Local const defs are only an inheritance SOURCE:
                // their facts were already emitted directly, so they are never
                // re-emitted (only `factory_bindings` keys, the helper names, are).
                if let Some(bindings) = factory_bindings
                    .get(callee)
                    .or_else(|| local_fixture_defs.get(callee))
                    .cloned()
                {
                    factory_bindings.insert(caller.clone(), bindings);
                    changed = true;
                } else if !conditional_bindings.contains_key(caller)
                    && let Some(bindings) = conditional_bindings.get(callee).cloned()
                {
                    conditional_bindings.insert(caller.clone(), bindings);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }

        for (test_name, bindings) in conditional_bindings {
            for (base_name, fixture_name, type_name) in bindings {
                self.record_playwright_conditional_fixture_definition_fact(
                    test_name.clone(),
                    base_name,
                    fixture_name,
                    type_name,
                );
            }
        }

        for (test_name, bindings) in factory_bindings {
            for (fixture_name, type_name) in bindings {
                self.record_playwright_fixture_definition_fact(
                    test_name.clone(),
                    fixture_name,
                    type_name,
                );
            }
        }
    }

    /// Mark each local name proven to hold a Playwright test. An untyped
    /// `base.extend({...})` emits no definition, so without this fact another
    /// file could not prove that an import of it is a Playwright test.
    pub(super) fn record_playwright_test_binding_facts(&mut self) {
        let mut names: Vec<String> = std::mem::take(&mut self.playwright_local_tests)
            .into_iter()
            .collect();
        names.sort_unstable();
        self.semantic_facts
            .extend(names.into_iter().map(|test_name| {
                SemanticFact::PlaywrightTestBinding(PlaywrightTestBindingFact { test_name })
            }));
    }

    pub(super) fn resolve_factory_call_candidates(&mut self) {
        if self.factory_call_candidates.is_empty() {
            return;
        }
        let candidates = std::mem::take(&mut self.factory_call_candidates);
        // Candidates come from every scope. Two different calls for one name
        // (a module-level `const sm = A.getInstance()` and a `const sm =
        // B.getInstance()` in a function) give no single target, the same as
        // two `new` expressions. The exported-instance fact reads this map
        // across modules, so the first candidate must not win. See #5233.
        let mut first_call: FxHashMap<&str, (&str, &str)> = FxHashMap::default();
        let mut conflicting: FxHashSet<String> = FxHashSet::default();
        for candidate in &candidates {
            let call = (
                candidate.callee_object.as_str(),
                candidate.callee_method.as_str(),
            );
            if *first_call
                .entry(candidate.local_name.as_str())
                .or_insert(call)
                != call
            {
                conflicting.insert(candidate.local_name.clone());
            }
        }
        for candidate in candidates {
            let FactoryCallCandidate {
                local_name,
                callee_object,
                callee_method,
                ..
            } = candidate;

            if self.binding_target_names.contains_key(&local_name) {
                continue;
            }
            if conflicting.contains(&local_name) {
                self.binding_target_names
                    .insert(local_name, BindingTarget::Ambiguous);
                continue;
            }

            if let Some(local_class) = self.local_class_exports.get(&callee_object)
                && local_class.members.iter().any(|m| {
                    m.is_instance_returning_static
                        && m.kind == MemberKind::ClassMethod
                        && m.name == callee_method
                })
            {
                self.insert_class_binding_target(local_name, callee_object);
                continue;
            }

            if self.imports_factory_local(&callee_object) {
                self.binding_target_names.insert(
                    local_name,
                    BindingTarget::FactoryCall {
                        callee_object,
                        callee_method,
                    },
                );
            }
        }
    }

    /// Promote `useApi() { return api }`-style functions so `const x = useApi()`
    /// credits the class. TWO promotions with different proofs:
    ///
    /// - SAME-FILE (loose) `factory_return_functions`: the returned identifier
    ///   resolves to a class in `binding_target_names` (e.g. a typed `let api:
    ///   RESTApi`). A type annotation is acceptable here, the blast radius is one
    ///   file. This preserves the original var-return behavior.
    /// - CROSS-MODULE (strict) `strict_factory_return_functions`: ALSO requires a
    ///   VALUE proof, the returned local must be assigned `new Class()` or a
    ///   strict same-file factory (`value_prove_alias`), and the function must be
    ///   sync + non-falling-through (`strict_alias_eligible`). A type annotation
    ///   alone (`let api: RESTApi` assigned a mock) must NOT leak into
    ///   cross-module credit. See #1441 (Part A).
    pub(super) fn resolve_factory_return_aliases(&mut self) {
        if self.factory_return_alias_functions.is_empty() {
            return;
        }
        let aliases = std::mem::take(&mut self.factory_return_alias_functions);
        for (fn_name, returned_id) in aliases {
            if self.factory_return_functions.contains_key(&fn_name) {
                continue;
            }
            let Some(class_name) = self
                .binding_target_names
                .get(&returned_id)
                .and_then(BindingTarget::class_name)
            else {
                continue;
            };
            let class_name = class_name.to_string();
            // Cross-module strict promotion: a sync, terminal body AND a VALUE
            // proof tied to THIS function. Done before the loose insert so a
            // type-only binding never reaches the strict map.
            if self.strict_alias_eligible.contains(&fn_name)
                && let Some(proven_class) = self.value_prove_alias(&fn_name, &returned_id)
            {
                self.strict_factory_return_functions
                    .insert(fn_name.clone(), proven_class);
            }
            self.factory_return_functions.insert(fn_name, class_name);
        }
    }

    /// VALUE-prove the class an alias factory `fn_name` returns through its
    /// returned identifier `returned_id`. The proof is tied to the function:
    /// assignments to `returned_id` inside `fn_name`'s OWN body
    /// (`alias_in_body_assignments`) plus a MODULE-SCOPE initializer of
    /// `returned_id` (`module_scope_initializers`), never an assignment in an
    /// unrelated/sibling function. `new Class()` proves directly; `factory()`
    /// proves only when `factory` is a strict same-file factory. Proven ONLY with
    /// at least one resolvable source and ALL sources agreeing on one class; any
    /// `Other`/unresolved/conflicting source abstains. So `let api: RESTApi` with
    /// no class-proven write is not proven. See #1441 (Part A).
    fn value_prove_alias(&self, fn_name: &str, returned_id: &str) -> Option<String> {
        // PROOF: dominating writes, the alias's own dominating in-body
        // assignments and module-scope initializers. Must be unanimous on one
        // class, with at least one source.
        let mut class: Option<String> = None;
        let mut saw_source = false;
        let proof_sources = self
            .alias_in_body_assignments
            .get(fn_name)
            .into_iter()
            .flatten()
            .chain(
                self.module_scope_initializers
                    .get(returned_id)
                    .into_iter()
                    .flatten(),
            );
        for value in proof_sources {
            saw_source = true;
            let resolved = self.resolve_factory_assigned_value(value)?;
            match &class {
                None => class = Some(resolved),
                Some(existing) if *existing == resolved => {}
                Some(_) => return None,
            }
        }
        let class = if saw_source { class? } else { return None };

        // POISON: ANY write to the binding (any scope, incl. sibling functions
        // and non-dominating branches) that is `Other`/unresolved or a CONFLICTING
        // class means the binding can hold a non-`class` value at return time
        // (e.g. `poison() { api = {} as any }`). Abstain. A write that resolves to
        // the same class is harmless. See #1441 (Part A).
        let poison_sources = self
            .identifier_write_values
            .get(returned_id)
            .into_iter()
            .flatten()
            .chain(
                self.module_scope_initializers
                    .get(returned_id)
                    .into_iter()
                    .flatten(),
            );
        for value in poison_sources {
            match self.resolve_factory_assigned_value(value) {
                Some(resolved) if resolved == class => {}
                _ => return None,
            }
        }
        Some(class)
    }

    /// Resolve a classified assignment value to the class it produces: a direct
    /// `new Class()`, or a `factory()` call only when the callee is a strict
    /// same-file factory. `Other` and unresolved calls yield `None`. #1441 (A).
    fn resolve_factory_assigned_value(&self, value: &FactoryAssignedValue) -> Option<String> {
        match value {
            FactoryAssignedValue::NewClass(name) => Some(name.clone()),
            FactoryAssignedValue::Call(callee) => {
                self.strict_factory_return_functions.get(callee).cloned()
            }
            FactoryAssignedValue::Other => None,
        }
    }

    /// Rewrite the callee of each factory call on a pass-through wrapper to the
    /// callee that the wrapper returns, so `const { ctx } = setup()` with
    /// `const setup = () => newService()` resolves as `newService()` (issue
    /// #5366). A name that is a factory itself keeps its own proof. An `async`
    /// wrapper rewrites only awaited calls.
    pub(super) fn resolve_factory_pass_through_callees(&mut self) {
        if self.factory_pass_through_functions.is_empty() {
            return;
        }
        let targets: FxHashMap<String, (String, bool, bool)> = self
            .factory_pass_through_functions
            .keys()
            .filter_map(|wrapper| {
                self.pass_through_chain_target(wrapper)
                    .map(|chain| (wrapper.clone(), chain))
            })
            .collect();
        let rewrite = |callee: &mut String, awaited: &mut bool| {
            if let Some((target, is_async, awaits_target)) = targets.get(callee.as_str()) {
                if *is_async && !*awaited {
                    return;
                }
                callee.clone_from(target);
                *awaited |= *awaits_target;
            }
        };
        for candidate in &mut self.factory_return_candidates {
            rewrite(&mut candidate.callee_name, &mut candidate.awaited);
        }
        for (callee, _, awaited) in &mut self.factory_unnamed_result_accesses {
            rewrite(callee, awaited);
        }
        for (callee, _, _, awaited) in &mut self.factory_scoped_object_property_accesses {
            rewrite(callee, awaited);
        }
        for callee in &mut self.factory_whole_object_candidates {
            let mut awaited = false;
            rewrite(callee, &mut awaited);
        }
        for (callee, _, awaited) in &mut self.factory_scoped_whole_object_uses {
            rewrite(callee, awaited);
        }
    }

    /// Emit `ExportedFactoryPassThrough` facts for exported functions that
    /// forward an imported factory or context read across modules.
    pub(super) fn record_exported_factory_pass_throughs(&mut self) {
        if self.factory_pass_through_functions.is_empty() {
            return;
        }
        let mut facts = Vec::new();
        for export in &self.exports {
            if export.is_type_only() {
                continue;
            }
            let local_name = match (export.local_name(), &export.name) {
                (Some(local), _) => local,
                (None, ExportName::Named(name)) => name.as_str(),
                (None, ExportName::Default) => continue,
            };
            if self
                .strict_factory_return_functions
                .contains_key(local_name)
                || self
                    .strict_async_factory_return_functions
                    .contains_key(local_name)
            {
                continue;
            }
            if let Some((target_callee, is_async, awaits_target)) =
                self.pass_through_chain_target(local_name)
                && self.is_imported_factory_callee(&target_callee)
            {
                facts.push(SemanticFact::ExportedFactoryPassThrough(
                    fallow_types::extract::ExportedFactoryPassThroughFact {
                        export_name: export.name.to_string(),
                        target_callee,
                        is_async,
                        awaits_target,
                    },
                ));
            }
        }
        self.semantic_facts.extend(facts);
    }

    /// Count a function that returns a typed context value, such as
    /// `const useConfig = () => ConfigContext.get()` or
    /// `export function useStore() { return useContext(StoreCtx); }`, as a
    /// factory of the value type.
    pub(super) fn promote_context_read_functions(&mut self) {
        for (function, callee) in &self.factory_pass_through_functions {
            if (callee.contains('.') || self.typed_context_keys.contains(callee))
                && self.name_has_one_fixed_binding(function)
                && !self.factory_return_functions.contains_key(function)
                && let Some(value_type) = self.strict_factory_return_functions.get(callee).cloned()
            {
                self.strict_factory_return_functions
                    .insert(function.clone(), value_type.clone());
                self.factory_return_functions
                    .insert(function.clone(), value_type);
            }
        }
    }

    /// The end of the wrapper chain that starts at `wrapper`. `None` when the
    /// chain has a cycle, passes the hop limit, or starts at a name that is a
    /// factory itself.
    fn pass_through_target(&self, wrapper: &str) -> Option<String> {
        self.pass_through_chain_target(wrapper)
            .map(|(target, _, _)| target)
    }

    /// Follow a pass-through wrapper chain, returning `(target_callee,
    /// any_async_wrapper, awaits_final_target)`.
    fn pass_through_chain_target(&self, wrapper: &str) -> Option<(String, bool, bool)> {
        const MAX_PASS_THROUGH_HOPS: usize = 8;
        let is_factory = |name: &str| {
            self.factory_return_functions.contains_key(name)
                || self.factory_return_object_shapes.contains_key(name)
                || self.factory_return_object_call_shapes.contains_key(name)
        };
        if is_factory(wrapper) {
            return None;
        }
        let mut current = wrapper;
        let mut any_async = false;
        for _ in 0..MAX_PASS_THROUGH_HOPS {
            if !self.name_has_one_fixed_binding(current) {
                return None;
            }
            any_async |= self.promise_factory_functions.contains(current);
            let awaits_next = self.factory_pass_through_awaits.contains(current);
            let next = self.factory_pass_through_functions.get(current)?;
            if next == wrapper {
                return None;
            }
            if is_factory(next) || !self.factory_pass_through_functions.contains_key(next) {
                return Some((next.clone(), any_async, awaits_next));
            }
            current = next;
        }
        None
    }

    /// Resolve `const x = useApi()` bindings. A same-file factory whose body
    /// returns `new Class()` binds `x` directly to the class so `x.member`
    /// credits it. An IMPORTED factory callee instead emits a typed
    /// `FactoryFnMemberAccess` fact so the analyze layer resolves the returned
    /// class across the module boundary via `exported_factory_returns`. See finding
    /// #1441 (Part A).
    pub(super) fn resolve_factory_return_candidates(&mut self) {
        if self.factory_return_candidates.is_empty() {
            return;
        }
        let candidates = std::mem::take(&mut self.factory_return_candidates);
        let mut destructured_locals = self.uniform_destructured_locals(&candidates);
        let uniform_locals = self.uniform_named_locals(&candidates);
        let passed_on_index = self.index_passed_on_reads();
        let mut passed_on_credits = 0;
        let mut resolved_calls: FxHashSet<(String, String, bool, bool)> = FxHashSet::default();
        let mut member_access_index: Option<FxHashMap<&str, Vec<usize>>> = None;
        let mut credits = FactoryCandidateCredits::default();
        for candidate in candidates {
            if let Some(property) = &candidate.property_path {
                // One resolution for each local name: the reads of a name are
                // not scoped, so a second binding adds the same reads again.
                if !destructured_locals.remove(&candidate.local_name) {
                    continue;
                }
                self.resolve_destructured_property_candidate(
                    &candidate,
                    property,
                    &mut member_access_index,
                    &mut credits,
                );
                continue;
            }
            // The reads of a name are not scoped, so an equal binding adds the
            // same reads again.
            if !resolved_calls.insert((
                candidate.local_name.clone(),
                candidate.callee_name.clone(),
                candidate.awaited,
                candidate.is_passed_on,
            )) {
                continue;
            }
            // `record_scoped_factory_member_access` resolves a name with
            // different bindings (for example `const s` in sibling functions)
            // in lexical scope, so its reads never leak across functions. Only
            // the reads on a local with an unknown value stay for this name.
            if !uniform_locals.contains(&candidate.local_name) {
                let reads = passed_on_index.get(candidate.local_name.as_str());
                let Some(reads) = reads.filter(|_| candidate.is_passed_on) else {
                    continue;
                };
                passed_on_credits += reads.len();
                if passed_on_credits <= MAX_PASSED_ON_CREDITS {
                    self.credit_candidate_reads(&candidate, reads, &mut credits);
                }
                continue;
            }
            // Same-file factory returning `new Class()`: bind the local to the
            // class so `resolve_bound_member_accesses` credits `x.member` directly.
            if let Some(class_name) = self.factory_return_functions.get(&candidate.callee_name) {
                // A plain call of an `async` factory gives a promise, not the class.
                if self.call_result_is_returned_value(&candidate.callee_name, candidate.awaited) {
                    credits
                        .binding_targets
                        .push((candidate.local_name, class_name.clone()));
                }
                continue;
            }
            // We do NOT route an imported callee through `binding_target_names`:
            // the Pinia store-consumption heuristic (`is_store_factory_call`)
            // already weakly binds every imported-call local to its bare callee
            // name, which would shadow a fact binding. See issue #1441 (Part A).
            let index = member_access_index
                .get_or_insert_with(|| index_member_accesses_by_root(&self.member_accesses));
            if let Some(indices) = index.get(candidate.local_name.as_str()) {
                let reads: Vec<&MemberAccess> = indices
                    .iter()
                    .map(|&index| &self.member_accesses[index])
                    .collect();
                self.credit_candidate_reads(&candidate, &reads, &mut credits);
            }
        }
        drop(member_access_index);
        drop(passed_on_index);
        self.flush_factory_candidate_credits(credits);
    }

    /// The local names that every binding in the module gives the result of one
    /// call, as in a test file where each test runs `const s = createStore()`.
    fn uniform_named_locals(&self, candidates: &[FactoryReturnCandidate]) -> FxHashSet<String> {
        let mut groups: FxHashMap<&str, (u32, &FactoryReturnCandidate, bool)> =
            FxHashMap::default();
        for candidate in candidates.iter().filter(|c| c.property_path.is_none()) {
            let group = groups
                .entry(candidate.local_name.as_str())
                .or_insert((0, candidate, true));
            group.0 += 1;
            group.2 &= group.1.callee_name == candidate.callee_name
                && group.1.awaited == candidate.awaited;
        }
        groups
            .into_iter()
            .filter(|(local, (count, _, uniform))| {
                *uniform && self.binding_name_counts.get(*local) == Some(count)
            })
            .map(|(local, _)| local.to_string())
            .collect()
    }

    /// The different reads on locals with an unknown value, by the name of the
    /// local.
    fn index_passed_on_reads(&self) -> FxHashMap<&str, Vec<&MemberAccess>> {
        let mut index: FxHashMap<&str, Vec<&MemberAccess>> = FxHashMap::default();
        let mut seen: FxHashSet<(&str, &str)> = FxHashSet::default();
        let mut factory_calls: FxHashMap<&str, bool> = FxHashMap::default();
        for read in &self.passed_on_reads {
            if let ScopedFactoryLocal::Call { callee_name, .. } = &read.binding
                && *factory_calls
                    .entry(callee_name)
                    .or_insert_with(|| self.resolves_to_factory(callee_name))
            {
                continue;
            }
            let Some(access) = self.member_accesses.get(read.access_index) else {
                continue;
            };
            if seen.insert((&access.object, &access.member)) {
                let root = access.object.split('.').next().unwrap_or(&access.object);
                index.entry(root).or_default().push(access);
            }
        }
        index
    }

    /// Whether a call of `callee_name`, or of the function that it wraps, has a
    /// factory result of its own: a same-file factory or an imported function.
    fn resolves_to_factory(&self, callee_name: &str) -> bool {
        let target = self.pass_through_target(callee_name);
        let callee_name = target.as_deref().unwrap_or(callee_name);
        self.is_same_file_factory(callee_name) || self.is_imported_factory_callee(callee_name)
    }

    /// Credit `reads`, which are on a local that holds the result of
    /// `candidate`.
    ///
    /// A same-file factory credits its class, or the class of the property path
    /// when it returns an object literal (issue #1858). An imported callee emits
    /// facts, because the analyze layer credits a class only when the callee
    /// resolves to a proven factory export (issue #1441, Part A). The first
    /// segment of a read path is the local, so `uiExtra` is never a read of `ui`.
    fn credit_candidate_reads(
        &self,
        candidate: &FactoryReturnCandidate,
        reads: &[&MemberAccess],
        credits: &mut FactoryCandidateCredits,
    ) {
        let callee_name = &candidate.callee_name;
        if let Some(class_name) = self.factory_return_functions.get(callee_name) {
            if self.call_result_is_returned_value(callee_name, candidate.awaited) {
                credits
                    .member_accesses
                    .extend(reads.iter().map(|access| MemberAccess {
                        object: match access.object.split_once('.') {
                            Some((_, path)) => join_dot(class_name, path),
                            None => class_name.clone(),
                        },
                        member: access.member.clone(),
                    }));
            }
            return;
        }
        let shape = self.factory_return_object_shapes.get(callee_name);
        let call_shape = self.factory_return_object_call_shapes.get(callee_name);
        if shape.is_some() || call_shape.is_some() {
            if self.call_result_is_returned_value(callee_name, candidate.awaited) {
                Self::credit_same_file_object_reads(shape, call_shape, reads, credits);
            }
            return;
        }
        if !self.is_imported_factory_callee(callee_name) {
            return;
        }
        for access in reads {
            match access.object.split_once('.') {
                Some((_, path)) => credits.object_property_facts.push((
                    callee_name.clone(),
                    path.to_string(),
                    access.member.clone(),
                )),
                None => credits.factory_facts.push((
                    callee_name.clone(),
                    access.member.clone(),
                    candidate.awaited,
                )),
            }
        }
    }

    fn credit_same_file_object_reads(
        shape: Option<&Vec<fallow_types::extract::FactoryReturnObjectProperty>>,
        call_shape: Option<&Vec<(String, String, bool)>>,
        reads: &[&MemberAccess],
        credits: &mut FactoryCandidateCredits,
    ) {
        for access in reads {
            let Some((_, path)) = access.object.split_once('.') else {
                continue;
            };
            if let Some(property) = shape.and_then(|s| s.iter().find(|p| p.property_path == path)) {
                credits.member_accesses.push(MemberAccess {
                    object: property.class_local_name.clone(),
                    member: access.member.clone(),
                });
            }
            if let Some((_, target_callee, target_awaited)) =
                call_shape.and_then(|s| s.iter().find(|(p, _, _)| p == path))
            {
                credits.factory_facts.push((
                    target_callee.clone(),
                    access.member.clone(),
                    *target_awaited,
                ));
            }
        }
    }

    fn flush_factory_candidate_credits(&mut self, credits: FactoryCandidateCredits) {
        for (local_name, class_name) in credits.binding_targets {
            self.binding_target_names
                .entry(local_name)
                .or_insert(BindingTarget::Class(class_name));
        }
        for access in credits.member_accesses {
            self.credit_class_path_member(access.object, access.member);
        }
        for (callee_name, member, awaited) in credits.factory_facts {
            self.record_factory_fn_member_fact(callee_name, member, awaited);
        }
        for (callee_name, property_path, member) in credits.object_property_facts {
            self.semantic_facts
                .push(SemanticFact::FactoryReturnObjectPropertyAccess(
                    FactoryReturnObjectPropertyAccessFact {
                        callee_name,
                        property_path,
                        member,
                    },
                ));
        }
    }

    /// Whether the module binds `name` once and never assigns it again. Calls
    /// and reads are matched by name, not by scope, so a second binding (a
    /// shadowing local, a parameter, an import) or an assignment can give the
    /// name another value.
    fn name_has_one_fixed_binding(&self, name: &str) -> bool {
        self.binding_name_counts.get(name) == Some(&1)
            && !self.identifier_write_values.contains_key(name)
            && !self.has_imported_local(name)
    }

    /// The local names of destructured factory properties whose reads are safe
    /// to credit. The member accesses of a module are not scoped, so a name
    /// qualifies only when each of its bindings is a destructure of the same
    /// property of the same callee, as in a test file where each test runs
    /// `const { ctx } = setup()` (issues #5298 and #5366). A parameter, an
    /// import, another declaration, or a plain assignment of the name
    /// disqualifies it.
    fn uniform_destructured_locals(
        &self,
        candidates: &[FactoryReturnCandidate],
    ) -> FxHashSet<String> {
        let mut groups: FxHashMap<&str, (u32, &FactoryReturnCandidate, bool)> =
            FxHashMap::default();
        for candidate in candidates.iter().filter(|c| c.property_path.is_some()) {
            let group = groups
                .entry(candidate.local_name.as_str())
                .or_insert((0, candidate, true));
            group.0 += 1;
            group.2 &= group.1.callee_name == candidate.callee_name
                && group.1.property_path == candidate.property_path
                && group.1.awaited == candidate.awaited;
        }
        groups
            .into_iter()
            .filter(|(local, (count, _, uniform))| {
                *uniform
                    && self.binding_name_counts.get(*local) == Some(count)
                    && !self.identifier_write_values.contains_key(*local)
                    && !self.has_imported_local(local)
            })
            .map(|(local, _)| local.to_string())
            .collect()
    }

    /// Resolve the reads on `local` from `const { property: local } = callee()`
    /// as reads on `callee().property` (issue #5298). A same-file object
    /// factory credits the class of the matching shape path. An imported callee
    /// emits the object-property fact that the analyze layer joins against the
    /// exported object shape of the factory.
    fn resolve_destructured_property_candidate<'a>(
        &'a self,
        candidate: &FactoryReturnCandidate,
        property: &str,
        member_access_index: &mut Option<FxHashMap<&'a str, Vec<usize>>>,
        credits: &mut FactoryCandidateCredits,
    ) {
        let same_file_shape = self
            .factory_return_object_shapes
            .get(&candidate.callee_name);
        let same_file_call_shape = self
            .factory_return_object_call_shapes
            .get(&candidate.callee_name);
        if same_file_shape.is_some() || same_file_call_shape.is_some() {
            if self.call_result_is_returned_value(&candidate.callee_name, candidate.awaited) {
                let index = member_access_index
                    .get_or_insert_with(|| index_member_accesses_by_root(&self.member_accesses));
                if let Some(indices) = index.get(candidate.local_name.as_str()) {
                    self.credit_same_file_destructured_reads(candidate, property, indices, credits);
                }
            }
            return;
        }
        if !self.is_imported_factory_callee(&candidate.callee_name) {
            return;
        }
        let index = member_access_index
            .get_or_insert_with(|| index_member_accesses_by_root(&self.member_accesses));
        let Some(indices) = index.get(candidate.local_name.as_str()) else {
            return;
        };
        for &idx in indices {
            let access = &self.member_accesses[idx];
            let path = if access.object == candidate.local_name {
                property.to_string()
            } else if let Some((_, rest)) = access.object.split_once('.') {
                join_dot(property, rest)
            } else {
                continue;
            };
            credits.object_property_facts.push((
                candidate.callee_name.clone(),
                path,
                access.member.clone(),
            ));
        }
    }

    fn credit_same_file_destructured_reads(
        &self,
        candidate: &FactoryReturnCandidate,
        property: &str,
        indices: &[usize],
        credits: &mut FactoryCandidateCredits,
    ) {
        let same_file_shape = self
            .factory_return_object_shapes
            .get(&candidate.callee_name);
        let same_file_call_shape = self
            .factory_return_object_call_shapes
            .get(&candidate.callee_name);
        for &idx in indices {
            let access = &self.member_accesses[idx];
            let path = if access.object == candidate.local_name {
                std::borrow::Cow::Borrowed(property)
            } else if let Some((_, rest)) = access.object.split_once('.') {
                std::borrow::Cow::Owned(join_dot(property, rest))
            } else {
                continue;
            };
            if let Some(entry) =
                same_file_shape.and_then(|s| s.iter().find(|entry| entry.property_path == path))
            {
                credits.member_accesses.push(MemberAccess {
                    object: entry.class_local_name.clone(),
                    member: access.member.clone(),
                });
            }
            if let Some((_, target_callee, target_awaited)) =
                same_file_call_shape.and_then(|s| s.iter().find(|(p, _, _)| p == path.as_ref()))
            {
                credits.factory_facts.push((
                    target_callee.clone(),
                    access.member.clone(),
                    *target_awaited,
                ));
            }
        }
    }

    /// Credit a member read straight off a factory result the source never named
    /// (`f().member`, `const { member } = f()`).
    ///
    /// The callee and the member are both known at capture time, so resolve them
    /// directly rather than routing through a stand-in local: a stand-in would make
    /// every `helper().x` in a file a candidate, and candidate resolution rescans
    /// every member access, which is quadratic on a file full of such calls.
    ///
    /// A same-file factory binds the class immediately. An imported callee emits the
    /// typed fact the analyze layer resolves through `exported_factory_returns`; any
    /// other callee resolves to no proven factory export and is a no-op there.
    ///
    /// The callee is matched by name and not by scope, so a local binding that shadows
    /// an imported factory is treated as that factory. It can only ADD credit, so the
    /// worst case is a member that stays unreported.
    pub(super) fn resolve_factory_unnamed_result_accesses(&mut self) {
        if self.factory_unnamed_result_accesses.is_empty()
            && self.factory_scoped_object_property_accesses.is_empty()
        {
            return;
        }
        let inline_accesses = std::mem::take(&mut self.factory_unnamed_result_accesses);
        let mut deferred_facts = Vec::new();
        for (callee_name, member, awaited) in inline_accesses {
            if let Some(class_name) = self.factory_return_functions.get(&callee_name) {
                if !self.call_result_is_returned_value(&callee_name, awaited) {
                    continue;
                }
                let object = class_name.clone();
                self.member_accesses.push(MemberAccess { object, member });
                continue;
            }
            if self.is_imported_factory_callee(&callee_name) {
                deferred_facts.push((callee_name, member, awaited));
            }
        }
        for (callee_name, member, awaited) in deferred_facts {
            self.record_factory_fn_member_fact(callee_name, member, awaited);
        }
        let mut scoped_object_accesses =
            std::mem::take(&mut self.factory_scoped_object_property_accesses);
        let mut seen = FxHashSet::default();
        scoped_object_accesses.retain(|access| seen.insert(access.clone()));
        let mut deferred_object_members = Vec::new();
        let mut deferred_object_facts = Vec::new();
        let mut deferred_call_facts = Vec::new();
        for (callee_name, property_path, member, awaited) in scoped_object_accesses {
            if self.is_same_file_factory(&callee_name) {
                if self.call_result_is_returned_value(&callee_name, awaited) {
                    let classes = self.result_property_classes(&callee_name, &property_path);
                    deferred_object_members.extend(classes.into_iter().map(|object| {
                        MemberAccess {
                            object,
                            member: member.clone(),
                        }
                    }));
                    if let Some((_, target_callee, target_awaited)) = self
                        .factory_return_object_call_shapes
                        .get(&callee_name)
                        .and_then(|entries| entries.iter().find(|(p, _, _)| p == &property_path))
                    {
                        deferred_call_facts.push((target_callee.clone(), member, *target_awaited));
                    }
                }
            } else if self.is_imported_factory_callee(&callee_name) {
                deferred_object_facts.push((callee_name, property_path, member));
            }
        }
        for access in deferred_object_members {
            self.credit_class_path_member(access.object, access.member);
        }
        for (callee_name, member, awaited) in deferred_call_facts {
            self.record_factory_fn_member_fact(callee_name, member, awaited);
        }
        for (callee_name, property_path, member) in deferred_object_facts {
            self.semantic_facts
                .push(SemanticFact::FactoryReturnObjectPropertyAccess(
                    FactoryReturnObjectPropertyAccessFact {
                        callee_name,
                        property_path,
                        member,
                    },
                ));
        }
    }

    fn is_same_file_factory(&self, callee_name: &str) -> bool {
        self.factory_return_functions.contains_key(callee_name)
            || self.factory_return_object_shapes.contains_key(callee_name)
            || self
                .factory_return_object_call_shapes
                .contains_key(callee_name)
    }

    /// The classes that the property `path` of a same-file factory result can
    /// have. A final object literal gives the class of the value. Otherwise the
    /// path through the type of the result, such as `Ctx.admin`, also counts.
    fn result_property_classes(&self, callee_name: &str, path: &str) -> Vec<String> {
        let shape = self.factory_return_object_shapes.get(callee_name);
        let property = shape.and_then(|shape| shape.iter().find(|p| p.property_path == path));
        let mut classes: Vec<String> = property
            .map(|property| property.class_local_name.clone())
            .into_iter()
            .collect();
        if (classes.is_empty() || self.changeable_factory_object_shapes.contains(callee_name))
            && let Some(type_name) = self.factory_return_functions.get(callee_name)
        {
            classes.push(join_dot(type_name, path));
        }
        classes
    }

    /// Credit the class of a same-file factory result, or the class of its
    /// property, wholesale for each opaque use of the local that holds it.
    fn resolve_factory_scoped_whole_object_uses(&mut self) {
        let mut uses = std::mem::take(&mut self.factory_scoped_whole_object_uses);
        let mut seen = FxHashSet::default();
        uses.retain(|result| seen.insert(result.clone()));
        for (callee_name, property_path, awaited) in uses {
            if !self.call_result_is_returned_value(&callee_name, awaited) {
                continue;
            }
            let class_names = match property_path {
                None => Vec::from_iter(self.factory_return_functions.get(&callee_name).cloned()),
                Some(path) => self.result_property_classes(&callee_name, &path),
            };
            for class_name in class_names {
                let class_name = match self.expand_typed_property_compound(&class_name, None) {
                    TypedPropertyExpansion::Resolved(terminal, _, _) => terminal,
                    _ if class_name.contains('.') => continue,
                    _ => class_name,
                };
                self.push_whole_object_use(class_name);
            }
        }
    }

    /// `const { a, ...rest } = f()` and `const { [k]: v } = f()` can read ANY property
    /// of the factory result, so no set of visible keys describes what is used.
    /// Credit the returned class wholesale rather than credit the keys we happen to
    /// see: crediting only `a` would leave every other live member reported as dead.
    pub(super) fn resolve_factory_whole_object_candidates(&mut self) {
        self.resolve_factory_scoped_whole_object_uses();
        if self.factory_whole_object_candidates.is_empty() {
            return;
        }
        let callees = std::mem::take(&mut self.factory_whole_object_candidates);
        for callee_name in callees {
            // Same-file factory: the class is known, mark it used wholesale.
            if let Some(class_name) = self.factory_return_functions.get(&callee_name) {
                if !self.call_result_is_returned_value(&callee_name, false) {
                    continue;
                }
                let class_name = class_name.clone();
                self.whole_object_uses.push(class_name);
                continue;
            }
            // Cross-module: the analyze layer resolves the callee to the class it
            // returns and suppresses that export.
            if self.is_imported_factory_callee(&callee_name) {
                self.semantic_facts.push(SemanticFact::FactoryFnWholeObject(
                    FactoryFnWholeObjectFact { callee_name },
                ));
            }
        }
    }

    /// True when `callee_name` is either an imported local binding (`fn`) or a
    /// proven namespace-import member (`ns.exportName` where `ns` is a
    /// namespace import). Arbitrary `obj.method` callees return false.
    fn is_imported_factory_callee(&self, callee_name: &str) -> bool {
        if let Some((namespace_local, export_name)) = callee_name.split_once('.') {
            !export_name.contains('.')
                && (self.has_namespace_import_local(namespace_local)
                    || self
                        .namespace_binding_names
                        .iter()
                        .any(|n| n == namespace_local)
                    || (super::visit_impl::visit_di::is_context_read(export_name)
                        && self.imports_factory_local(namespace_local)))
        } else {
            self.imports_factory_local(callee_name)
        }
    }

    /// Whether `name` is an import of this script, or of the script of the
    /// component when this extractor reads a markup snippet.
    pub(super) fn imports_factory_local(&self, name: &str) -> bool {
        self.has_imported_local(name) || self.markup_imports_factory(name)
    }

    /// Whether the script of the component imports `name`, when this extractor
    /// reads a markup snippet.
    pub(super) fn markup_imports_factory(&self, name: &str) -> bool {
        self.markup
            .script_for(name)
            .is_some_and(|script| script.factory_import_locals.contains(name))
    }

    /// Resolve each captured object-literal factory-return candidate's property
    /// values to terminal LOCAL class names, populating the same-file (loose) and
    /// cross-module (strict) shape maps. Reuses `resolve_bound_object_name` +
    /// `expand_typed_property_compound` (the proven receiver-type resolution) to turn
    /// a `new X()` / local-alias / `factory.prop` value into the class it instances.
    /// A value that does not resolve to a same-file terminal class is dropped (a
    /// conservative false negative, never an over-credit).
    ///
    /// I1 (issue #1858 FP-safety): this pass READS `binding_target_names` /
    /// `local_class_exports` / `interface_property_types` only; it never mutates
    /// `member_accesses` or `binding_target_names`. Must run after those maps are
    /// populated and before `resolve_factory_return_candidates` (the same-file
    /// consumer arm reads `factory_return_object_shapes`).
    pub(super) fn resolve_factory_return_object_shapes(&mut self) {
        if self.factory_return_object_candidates.is_empty() {
            return;
        }
        let candidates = std::mem::take(&mut self.factory_return_object_candidates);
        for candidate in candidates {
            let mut resolved: Vec<fallow_types::extract::FactoryReturnObjectProperty> = Vec::new();
            let mut call_entries: Vec<(String, String, bool)> = Vec::new();
            for (property_path, value) in &candidate.properties {
                self.resolve_object_shape_property(
                    property_path,
                    value,
                    &mut resolved,
                    &mut call_entries,
                );
            }
            if !call_entries.is_empty() && self.name_has_one_fixed_binding(&candidate.fn_name) {
                self.factory_return_object_call_shapes
                    .insert(candidate.fn_name.clone(), call_entries);
            }
            if resolved.is_empty() {
                continue;
            }
            if candidate.is_strict_eligible {
                self.strict_factory_return_object_shapes
                    .insert(candidate.fn_name.clone(), resolved.clone());
            }
            self.factory_return_object_shapes
                .insert(candidate.fn_name, resolved);
        }
    }

    fn resolve_object_shape_property(
        &self,
        property_path: &str,
        value: &ObjectPropValueRef,
        resolved: &mut Vec<fallow_types::extract::FactoryReturnObjectProperty>,
        call_entries: &mut Vec<(String, String, bool)>,
    ) {
        if let ObjectPropValueRef::FactoryCall {
            callee_name,
            awaited,
            fallback_path,
        } = value
        {
            if let Some((target_callee, target_awaited)) =
                self.resolve_object_prop_call_target(callee_name, *awaited)
            {
                if let Some(class_name) = self.factory_return_functions.get(&target_callee) {
                    if self.call_result_is_returned_value(&target_callee, target_awaited) {
                        resolved.push(fallow_types::extract::FactoryReturnObjectProperty {
                            property_path: property_path.to_string(),
                            class_local_name: class_name.clone(),
                        });
                    }
                    return;
                }
                if self.is_imported_factory_callee(&target_callee) {
                    call_entries.push((property_path.to_string(), target_callee, target_awaited));
                    return;
                }
            }
            if let Some(path) = fallback_path
                && let Some(class_local_name) = self
                    .resolve_object_property_value_class(&ObjectPropValueRef::Path(path.clone()))
            {
                resolved.push(fallow_types::extract::FactoryReturnObjectProperty {
                    property_path: property_path.to_string(),
                    class_local_name,
                });
            }
            return;
        }
        if let Some(class_local_name) = self.resolve_object_property_value_class(value) {
            resolved.push(fallow_types::extract::FactoryReturnObjectProperty {
                property_path: property_path.to_string(),
                class_local_name,
            });
        }
    }

    fn resolve_object_prop_call_target(
        &self,
        callee_name: &str,
        awaited: bool,
    ) -> Option<(String, bool)> {
        match self.pass_through_chain_target(callee_name) {
            Some((target, is_async, awaits_target)) => {
                if is_async && !awaited {
                    return None;
                }
                Some((target, awaited || awaits_target))
            }
            None => Some((callee_name.to_string(), awaited)),
        }
    }

    /// Resolve one object-literal property value to a terminal local class name.
    ///
    /// A `new X()` leaf names the class directly. A `Path` leaf (`o`,
    /// `factory.ordersPage`) resolves through `binding_target_names`: a bare local
    /// bound to `new X()` yields `Class("X")` (no dot) taken directly; a compound
    /// (`OrdersInvokerFactory.ordersPage`) hops through the class's typed-property
    /// binding via `expand_typed_property_compound`. A cross-module factory class,
    /// an opaque hop, or an unbound path drops. See issue #1858.
    fn resolve_object_property_value_class(&self, value: &ObjectPropValueRef) -> Option<String> {
        match value {
            ObjectPropValueRef::Class(name, _) => Some(name.clone()),
            ObjectPropValueRef::Path(path) => match self.resolve_bound_object_name(path)? {
                // A bare local (`o` bound to `new X()`) resolves to a plain class
                // name with no `.`; take it directly. Piping a no-dot name through
                // `expand_typed_property_compound` returns `Opaque` (it early-returns
                // on an empty remaining path), silently dropping the alias shape.
                BindingTarget::Class(class) if !class.contains('.') => Some(class),
                // A compound (`OrdersInvokerFactory.ordersPage`) hops through the
                // class's typed-property binding to the terminal property class.
                BindingTarget::Class(compound) => {
                    match self.expand_typed_property_compound(&compound, None) {
                        TypedPropertyExpansion::Resolved(terminal, _, _) => Some(terminal),
                        TypedPropertyExpansion::CrossModule { .. }
                        | TypedPropertyExpansion::Opaque => None,
                    }
                }
                BindingTarget::FactoryCall { .. } | BindingTarget::Ambiguous => None,
            },
            ObjectPropValueRef::FactoryCall { .. } => None,
        }
    }

    /// Join the STRICT object-literal factory-return shapes against this module's
    /// exports (mirrors `collect_exported_factory_returns`): honors
    /// `export { createUi as createOrdersUi }`, skips type-only and default exports.
    /// Class names stay local to this module; resolution is deferred to the
    /// analyze-layer join. See issue #1858.
    pub(super) fn collect_exported_factory_return_object_shapes(
        &self,
    ) -> Vec<fallow_types::extract::FactoryReturnObjectShapeExport> {
        if self.strict_factory_return_object_shapes.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for export in &self.exports {
            if export.is_type_only() {
                continue;
            }
            let local_name = match (export.local_name(), &export.name) {
                (Some(local), _) => local,
                (None, ExportName::Named(name)) => name.as_str(),
                (None, ExportName::Default) => continue,
            };
            if let Some(properties) = self.strict_factory_return_object_shapes.get(local_name) {
                out.push(fallow_types::extract::FactoryReturnObjectShapeExport {
                    export_name: export.name.to_string(),
                    properties: properties.clone().into_boxed_slice(),
                });
            }
        }
        out
    }
}

fn index_member_accesses_by_root(member_accesses: &[MemberAccess]) -> FxHashMap<&str, Vec<usize>> {
    let mut index: FxHashMap<&str, Vec<usize>> = FxHashMap::default();
    for (idx, access) in member_accesses.iter().enumerate() {
        let root = access
            .object
            .split('.')
            .next()
            .unwrap_or(access.object.as_str());
        index.entry(root).or_default().push(idx);
    }
    index
}
