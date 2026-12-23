//! Exported instance bindings, Playwright fixtures, and the resolution of factory
//! calls, returns, aliases and object shapes.

use super::*;
use fallow_types::extract::{FactoryCallee, FactoryValue};

/// The most reads that finalization credits by name to passed-on factory
/// results. It bounds the product of reads and factory calls in a bundle.
const MAX_PASSED_ON_CREDITS: usize = 65_536;

/// The call that a wrapper function returns, through other wrappers.
struct PassThroughTarget {
    callee: FactoryCallee,
    /// The wrapper gives the result in a promise, so only an awaited call of the
    /// wrapper reads it.
    gives_promise: bool,
}

/// What the factory return candidates of a module credit.
#[derive(Default)]
struct FactoryCandidateCredits {
    /// `(local, class)` for a local that holds one class everywhere.
    binding_targets: Vec<(String, String)>,
    member_accesses: Vec<MemberAccess>,
    /// `(callee, member, awaited)` for an imported callee.
    factory_facts: Vec<(String, String, bool)>,
    /// `(callee, property path, member)` for an imported callee.
    object_property_facts: Vec<FactoryReturnObjectPropertyAccessFact>,
}

impl FactoryCandidateCredits {
    fn credit_value(&mut self, value: &FactoryValue, member: &str) {
        match value {
            FactoryValue::Class(class) => self.member_accesses.push(MemberAccess {
                object: class.clone(),
                member: member.to_string(),
            }),
            FactoryValue::Call(callee) => {
                self.factory_facts
                    .push((callee.name.clone(), member.to_string(), callee.awaited));
            }
        }
    }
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

            if self.has_imported_local(&callee_object) {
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

    /// Turn the reads on class fields and on assigned `let` locals into reads on
    /// the factory results that they hold. A read on a holder of two factories
    /// is a read on both results. A factory whose returns name different classes
    /// gives no read, because the class of the holder is not known.
    pub(super) fn resolve_factory_holder_reads(&mut self) {
        let reads = std::mem::take(&mut self.assigned_factory_reads);
        let assigned = std::mem::take(&mut self.assigned_factories);
        for (slot, path, member) in reads {
            for callee in assigned.get(slot).into_iter().flatten() {
                self.push_factory_result_read(callee, path.clone(), member.clone());
            }
        }
        let fields = std::mem::take(&mut self.factory_fields);
        if fields.is_empty() {
            return;
        }
        let mut callees_by_field: FxHashMap<&str, Vec<&FactoryCallee>> = FxHashMap::default();
        for (field, callee) in &fields {
            callees_by_field.entry(field).or_default().push(callee);
        }
        let mut field_reads = Vec::new();
        for access in &self.member_accesses {
            // `this@3.field` or `this@3.field.path`.
            let Some(field_start) = access.object.find('.').map(|dot| dot + 1) else {
                continue;
            };
            let (field, path) = match access.object[field_start..].find('.') {
                Some(dot) => (
                    &access.object[..field_start + dot],
                    Some(&access.object[field_start + dot + 1..]),
                ),
                None => (access.object.as_str(), None),
            };
            for &callee in callees_by_field.get(field).into_iter().flatten() {
                field_reads.push((callee, path.map(str::to_string), access.member.clone()));
            }
        }
        for (callee, path, member) in field_reads {
            self.push_factory_result_read(callee, path, member);
        }
    }

    fn push_factory_result_read(
        &mut self,
        callee: &FactoryCallee,
        path: Option<String>,
        member: String,
    ) {
        if !self.mixed_class_factories.is_empty() {
            let target = self.pass_through_target(&callee.name);
            let factory = target.as_ref().map_or(callee, |target| &target.callee);
            if self.mixed_class_factories.contains(&factory.name) {
                return;
            }
        }
        match path {
            Some(path) => self.factory_scoped_object_property_accesses.push(
                FactoryReturnObjectPropertyAccessFact {
                    callee_name: callee.name.clone(),
                    awaited: callee.awaited,
                    property_path: path.into(),
                    member,
                },
            ),
            None => self.factory_unnamed_result_accesses.push((
                callee.name.clone(),
                member,
                callee.awaited,
            )),
        }
    }

    /// Rewrite the callee of each factory call on a pass-through wrapper to the
    /// callee that the wrapper returns, so `const { ctx } = setup()` with
    /// `const setup = () => newService()` resolves as `newService()` (issue
    /// #5366). A name that is a factory itself keeps its own proof. A plain
    /// call of an `async` wrapper gives a promise, so it stays as it is.
    pub(super) fn resolve_factory_pass_through_callees(&mut self) {
        if self.factory_pass_through_functions.is_empty() {
            return;
        }
        let targets: FxHashMap<String, PassThroughTarget> = self
            .factory_pass_through_functions
            .keys()
            .filter_map(|wrapper| {
                self.pass_through_target(wrapper)
                    .map(|target| (wrapper.clone(), target))
            })
            .collect();
        let follow = |callee: &mut String, awaited: &mut bool| {
            if let Some(target) = targets.get(callee.as_str())
                && (*awaited || !target.gives_promise)
            {
                callee.clone_from(&target.callee.name);
                *awaited |= target.callee.awaited;
            }
        };
        for candidate in &mut self.factory_return_candidates {
            follow(&mut candidate.callee_name, &mut candidate.awaited);
        }
        for (callee, _, awaited) in &mut self.factory_unnamed_result_accesses {
            follow(callee, awaited);
        }
        for access in &mut self.factory_scoped_object_property_accesses {
            follow(&mut access.callee_name, &mut access.awaited);
        }
        for callee in &mut self.factory_whole_object_candidates {
            follow(callee, &mut false);
        }
    }

    /// The end of the wrapper chain that starts at `wrapper`. `None` when the
    /// chain has a cycle, passes the hop limit, or starts at a name that is a
    /// factory itself.
    fn pass_through_target(&self, wrapper: &str) -> Option<PassThroughTarget> {
        const MAX_PASS_THROUGH_HOPS: usize = 8;
        let is_factory = |name: &str| {
            self.factory_return_functions.contains_key(name)
                || self.factory_return_object_shapes.contains_key(name)
        };
        if is_factory(wrapper) {
            return None;
        }
        let mut current = wrapper;
        let mut awaited = false;
        let mut gives_promise = false;
        for _ in 0..MAX_PASS_THROUGH_HOPS {
            if !self.name_has_one_fixed_binding(current) {
                return None;
            }
            let next = self.factory_pass_through_functions.get(current)?;
            // An `async` wrapper gives the awaited result of its call in a
            // promise, unless the wrapper before it awaits that promise.
            let is_async = self.promise_factory_functions.contains(current);
            gives_promise |= is_async && !awaited;
            awaited |= is_async || next.awaited;
            if next.name == wrapper {
                return None;
            }
            if is_factory(&next.name)
                || !self.factory_pass_through_functions.contains_key(&next.name)
            {
                return Some(PassThroughTarget {
                    callee: FactoryCallee {
                        name: next.name.clone(),
                        awaited,
                    },
                    gives_promise,
                });
            }
            current = &next.name;
        }
        None
    }

    /// What the wrapper `name` returns, for a consumer in another module, and
    /// whether the wrapper gives it in a promise.
    pub(super) fn pass_through_value(&self, name: &str) -> Option<(FactoryValue, bool)> {
        let target = self.pass_through_target(name)?;
        let value = self.factory_call_value(&target.callee);
        if value.is_none() && !target.gives_promise {
            // A sync wrapper of an `async` factory of this module.
            let class = self
                .strict_async_factory_return_functions
                .get(&target.callee.name)?;
            return Some((FactoryValue::Class(class.clone()), true));
        }
        Some((value?, target.gives_promise))
    }

    /// The value of a factory call, as another module can resolve it: the class
    /// that a factory of this module returns on every path, or the call itself
    /// when its callee is an import. The result of an `async` factory counts
    /// only when the module awaits the call.
    fn factory_call_value(&self, callee: &FactoryCallee) -> Option<FactoryValue> {
        let name = callee.name.as_str();
        if let Some(class) = self
            .strict_factory_return_functions
            .get(name)
            .or_else(|| {
                self.strict_async_factory_return_functions
                    .get(name)
                    .filter(|_| callee.awaited)
            })
            .cloned()
            .or_else(|| self.local_static_factory_class(name))
        {
            return Some(FactoryValue::Class(class));
        }
        self.is_imported_factory_callee(name)
            .then(|| FactoryValue::Call(callee.clone()))
    }

    /// The class of `Store.create()`, when this module declares `Store` and its
    /// static method `create` returns an instance.
    fn local_static_factory_class(&self, callee_name: &str) -> Option<String> {
        let (class, method) = callee_name.split_once('.')?;
        self.local_class_exports
            .get(class)?
            .members
            .iter()
            .any(|member| {
                member.is_instance_returning_static
                    && member.kind == MemberKind::ClassMethod
                    && member.name == method
            })
            .then(|| class.to_string())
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
        let callee_name = target
            .as_ref()
            .map_or(callee_name, |target| target.callee.name.as_str());
        self.factory_return_functions.contains_key(callee_name)
            || self.factory_return_object_shapes.contains_key(callee_name)
            || self.is_imported_factory_callee(callee_name)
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
        if match shape {
            Some(_) => !self.call_result_is_returned_value(callee_name, candidate.awaited),
            None => !self.is_imported_factory_callee(callee_name),
        } {
            return;
        }
        for access in reads {
            let path = access.object.split_once('.').map(|(_, path)| path);
            match (shape, path) {
                (Some(shape), Some(path)) => {
                    if let Some(property) = shape.iter().find(|p| p.property_path == path) {
                        credits.credit_value(&property.value, &access.member);
                    }
                }
                (Some(_), None) => {}
                (None, Some(path)) => {
                    credits
                        .object_property_facts
                        .push(FactoryReturnObjectPropertyAccessFact {
                            callee_name: callee_name.clone(),
                            awaited: candidate.awaited,
                            property_path: path.into(),
                            member: access.member.clone(),
                        });
                }
                (None, None) => credits.factory_facts.push((
                    callee_name.clone(),
                    access.member.clone(),
                    candidate.awaited,
                )),
            }
        }
    }

    fn flush_factory_candidate_credits(&mut self, credits: FactoryCandidateCredits) {
        for (local_name, class_name) in credits.binding_targets {
            self.binding_target_names
                .entry(local_name)
                .or_insert(BindingTarget::Class(class_name));
        }
        self.member_accesses.extend(credits.member_accesses);
        for (callee_name, member, awaited) in credits.factory_facts {
            self.record_factory_fn_member_fact(callee_name, member, awaited);
        }
        self.semantic_facts.extend(
            credits
                .object_property_facts
                .into_iter()
                .map(SemanticFact::FactoryReturnObjectPropertyAccess),
        );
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
        if let Some(shape) = same_file_shape {
            if !self.call_result_is_returned_value(&candidate.callee_name, candidate.awaited) {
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
                    std::borrow::Cow::Borrowed(property)
                } else if let Some((_, rest)) = access.object.split_once('.') {
                    std::borrow::Cow::Owned(join_dot(property, rest))
                } else {
                    continue;
                };
                if let Some(entry) = shape.iter().find(|entry| entry.property_path == path) {
                    credits.credit_value(&entry.value, &access.member);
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
            credits
                .object_property_facts
                .push(FactoryReturnObjectPropertyAccessFact {
                    callee_name: candidate.callee_name.clone(),
                    awaited: candidate.awaited,
                    property_path: path.into(),
                    member: access.member.clone(),
                });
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
        if self.factory_unnamed_result_accesses.is_empty() {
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
            if let Some(object) = self.local_static_factory_class(&callee_name) {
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
        let scoped_object_accesses =
            std::mem::take(&mut self.factory_scoped_object_property_accesses);
        let mut credits = FactoryCandidateCredits::default();
        for access in scoped_object_accesses {
            if let Some(shape) = self.factory_return_object_shapes.get(&access.callee_name) {
                if self.call_result_is_returned_value(&access.callee_name, access.awaited)
                    && let Some(property) = shape
                        .iter()
                        .find(|property| *property.property_path == *access.property_path)
                {
                    credits.credit_value(&property.value, &access.member);
                }
            } else if self.is_imported_factory_callee(&access.callee_name) {
                credits.object_property_facts.push(access);
            }
        }
        self.flush_factory_candidate_credits(credits);
    }

    /// `const { a, ...rest } = f()` and `const { [k]: v } = f()` can read ANY property
    /// of the factory result, so no set of visible keys describes what is used.
    /// Credit the returned class wholesale rather than credit the keys we happen to
    /// see: crediting only `a` would leave every other live member reported as dead.
    pub(super) fn resolve_factory_whole_object_candidates(&mut self) {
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

    /// True when `callee_name` is an imported local binding (`fn`), a function of
    /// a module namespace (`ns.exportName`), or a dotted name on an imported
    /// class or context (`Store.create`, `Ctx.get`). The analysis checks that
    /// the export gives a class. An `obj.method` callee on a local returns false.
    pub(super) fn is_imported_factory_callee(&self, callee_name: &str) -> bool {
        if let Some((namespace_local, export_name)) = callee_name.split_once('.') {
            !export_name.contains('.')
                && (self.has_namespace_import_local(namespace_local)
                    || self.holds_module_namespace(namespace_local)
                    || self.imports_factory_local(namespace_local))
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
            for (property_path, value) in &candidate.properties {
                let Some(value) = self.resolve_object_property_value(value) else {
                    continue;
                };
                resolved.push(fallow_types::extract::FactoryReturnObjectProperty {
                    property_path: property_path.clone(),
                    value,
                });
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

    /// The class of a property value, or the call of an imported factory that
    /// gives it.
    fn resolve_object_property_value(&self, value: &ObjectPropValueRef) -> Option<FactoryValue> {
        if let ObjectPropValueRef::Call(callee) = value {
            return match self.pass_through_target(&callee.name) {
                Some(target) if target.gives_promise && !callee.awaited => None,
                Some(target) => self.factory_call_value(&FactoryCallee {
                    awaited: target.callee.awaited || callee.awaited,
                    ..target.callee
                }),
                None => self.factory_call_value(callee),
            };
        }
        self.resolve_object_property_value_class(value)
            .map(FactoryValue::Class)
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
            ObjectPropValueRef::Call(_) => None,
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
                    is_async: self.promise_factory_functions.contains(local_name),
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
