//! Split facts: what a function and its same-file helpers hold together.
//!
//! [`SplitRecorder`] rides on the complexity visitor. During the walk it
//! records call sites, references and writes as spans, with no allocation per
//! function. [`SplitRecorder::finish`] then resolves the names of one file and
//! attaches a [`FunctionSplitFacts`] to each function that has a unique name
//! of its own.
//!
//! Names are matched as text, in one file, without scope analysis. A second
//! reference to the name of a helper, of any kind, stops the inline read of
//! that helper, so a shadowed or aliased name usually costs an inline read.
//! The match can also add one: a call `other.step()` on another object counts
//! as the call of a method `step` of the file.
//!
//! The work after the walk is linear in the number of functions, calls and
//! references of the file.

use fallow_types::extract::{FunctionComplexity, FunctionSplitFacts};
use oxc_ast::ast::{
    Argument, ArrowFunctionExpression, BindingPattern, CallExpression, Declaration, Expression,
    FormalParameters, Function, SimpleAssignmentTarget, UnaryOperator, VariableDeclarator,
};
use oxc_span::Span;
use rustc_hash::{FxHashMap, FxHashSet, FxHasher};
use std::hash::{Hash, Hasher};

use crate::complexity_names::is_placeholder_name;

/// Unit index of a frame that is not a function: the module body.
pub const NO_UNIT: u32 = u32::MAX;

/// Number of bindings of one frame above which a write looks its name up in
/// a hash index. Below it, a scan of the bindings is faster.
const INDEXED_FRAME_BINDINGS: usize = 48;

const OWN_NAME: u8 = 1;
const INLINE_ARGUMENT: u8 = 1 << 1;
const EXPORTED: u8 = 1 << 2;
const WRITES_ARGUMENT: u8 = 1 << 3;
const WRITES_OUTER: u8 = 1 << 4;
const STATUS_CODE: u8 = 1 << 5;
/// The name of the unit is a class member key or an object property key.
const MEMBER: u8 = 1 << 6;

/// One function frame of the file.
struct Unit {
    parent: u32,
    /// Index of the function in the complexity results, set when the frame
    /// closes.
    result: u32,
    /// Start of the parameters of this unit in `SplitRecorder::bindings`.
    bindings_start: u32,
    /// End of the parameters; the locals follow.
    params_end: u32,
    /// Nesting depth that the parent frame gives to the body of this unit.
    inline_nesting: u16,
    cognitive: u16,
    /// Number of cognitive increments that carry a nesting penalty.
    penalized: u16,
    flags: u8,
    /// Digest of the first string or number literal that the unit returns.
    first_literal: Option<u64>,
}

/// One call whose callee is a name: `name()`, `this.name()` or `object.name()`.
struct CallSite {
    unit: u32,
    name: Span,
    nesting: u16,
    /// The callee is a member: `this.name()` or `object.name()`.
    member: bool,
}

/// A resolved call from one unit to a function with a unique name.
struct Edge {
    caller: u32,
    target: u32,
    nesting: u16,
}

/// Hash index of the bindings of one large frame.
struct FrameIndex {
    unit: u32,
    /// Number of entries of `SplitRecorder::bindings` that the index holds.
    indexed: usize,
    params: FxHashSet<u64>,
    locals: FxHashSet<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Binding {
    Parameter,
    Local,
    Outer,
}

/// Records the split facts of one file during the complexity walk.
#[derive(Default)]
pub struct SplitRecorder {
    units: Vec<Unit>,
    calls: Vec<CallSite>,
    /// References to a name outside the callee position: identifiers and the
    /// property names of member expressions.
    value_refs: Vec<Span>,
    /// Parameters and locals of the open function frames. Each unit owns the
    /// range from its `bindings_start` to the end while it is the top frame.
    bindings: Vec<Span>,
    /// Indexes of the open frames with many bindings, innermost last.
    frame_indexes: Vec<FrameIndex>,
    /// Flags of the functions that the walk reaches next, by the start of
    /// the function span. The parent node of a function sets them.
    pending: FxHashMap<u32, u8>,
    skip_identifier: Option<Span>,
    skip_member: Option<Span>,
    type_depth: u32,
}

impl SplitRecorder {
    /// Open the unit of a function frame and bind its parameters.
    pub fn enter(
        &mut self,
        span: Span,
        has_own_id: bool,
        parent: u32,
        parent_nesting: u16,
        params: &FormalParameters<'_>,
    ) -> u32 {
        let mut flags = if has_own_id { OWN_NAME } else { 0 };
        if !self.pending.is_empty() {
            flags |= self.pending.remove(&span.start).unwrap_or(0);
        }
        let bindings_start = to_u32(self.bindings.len());
        for item in &params.items {
            self.bind_pattern(&item.pattern);
        }
        if let Some(rest) = &params.rest {
            self.bind_pattern(&rest.rest.argument);
        }
        self.units.push(Unit {
            parent,
            result: NO_UNIT,
            bindings_start,
            params_end: to_u32(self.bindings.len()),
            inline_nesting: parent_nesting,
            cognitive: 0,
            penalized: 0,
            flags,
            first_literal: None,
        });
        to_u32(self.units.len() - 1)
    }

    /// Close a unit with the totals of its frame.
    pub fn exit(&mut self, unit: u32, result: usize, cognitive: u16, penalized: u16) {
        let Some(entry) = self.units.get_mut(unit as usize) else {
            return;
        };
        entry.result = to_u32(result);
        entry.cognitive = cognitive;
        entry.penalized = penalized;
        self.bindings.truncate(entry.bindings_start as usize);
        if self
            .frame_indexes
            .last()
            .is_some_and(|index| index.unit == unit)
        {
            self.frame_indexes.pop();
        }
    }

    fn bind_pattern(&mut self, pattern: &BindingPattern<'_>) {
        match pattern {
            BindingPattern::BindingIdentifier(id) => self.bindings.push(id.span),
            BindingPattern::ObjectPattern(object) => {
                for property in &object.properties {
                    self.bind_pattern(&property.value);
                }
                if let Some(rest) = &object.rest {
                    self.bind_pattern(&rest.argument);
                }
            }
            BindingPattern::ArrayPattern(array) => {
                for element in array
                    .elements
                    .iter()
                    .filter_map(oxc_ast::ast::ArrayPatternElement::as_binding_pattern)
                {
                    self.bind_pattern(element);
                }
                if let Some(rest) = &array.rest {
                    self.bind_pattern(&rest.argument);
                }
            }
            BindingPattern::AssignmentPattern(assignment) => self.bind_pattern(&assignment.left),
        }
    }

    /// Bind the name of a local declaration in `unit`.
    pub fn bind_local(&mut self, unit: u32, pattern: &BindingPattern<'_>) {
        if unit != NO_UNIT {
            self.bind_pattern(pattern);
        }
    }

    /// Bind the name of a nested function declaration in `unit`.
    pub fn bind_local_name(&mut self, unit: u32, name: Span) {
        if unit != NO_UNIT {
            self.bindings.push(name);
        }
    }

    fn mark(&mut self, span: Span, flags: u8) {
        *self.pending.entry(span.start).or_insert(0) |= flags;
    }

    /// A declarator binds its names, and gives its own name to a function
    /// that it initializes directly.
    pub fn declarator(&mut self, unit: u32, declarator: &VariableDeclarator<'_>) {
        self.bind_local(unit, &declarator.id);
        if matches!(declarator.id, BindingPattern::BindingIdentifier(_))
            && let Some(span) = declarator.init.as_ref().and_then(function_span)
        {
            self.mark(span, OWN_NAME);
        }
    }

    /// Mark the value of a class property or an object property as a function
    /// with a member name of its own, when it is a function.
    pub fn own_member_name(&mut self, value: Option<&Expression<'_>>) {
        if let Some(span) = value.and_then(function_span) {
            self.mark(span, OWN_NAME | MEMBER);
        }
    }

    /// Mark the body of a method as a function with a member name of its own.
    pub fn own_name_method(&mut self, method: &Function<'_>) {
        if method.body.is_some() {
            self.mark(method.span, OWN_NAME | MEMBER);
        }
    }

    /// Mark the functions that an `export` declaration declares.
    pub fn exported_declaration(&mut self, declaration: &Declaration<'_>) {
        match declaration {
            Declaration::FunctionDeclaration(function) => self.exported_function(function),
            Declaration::VariableDeclaration(variables) => {
                for declarator in &variables.declarations {
                    if let Some(span) = declarator.init.as_ref().and_then(function_span) {
                        self.mark(span, EXPORTED);
                    }
                }
            }
            _ => {}
        }
    }

    /// Mark a function declaration of an `export` or `export default`.
    pub fn exported_function(&mut self, function: &Function<'_>) {
        if function.body.is_some() {
            self.mark(function.span, EXPORTED);
        }
    }

    /// Record a call, and the writes that the call makes to its receiver.
    pub fn call(&mut self, unit: u32, nesting: u16, call: &CallExpression<'_>, source: &str) {
        self.inline_arguments(&call.arguments);
        match &call.callee {
            Expression::Identifier(callee) => {
                self.skip_identifier = Some(callee.span);
                self.calls.push(CallSite {
                    unit,
                    name: callee.span,
                    nesting,
                    member: false,
                });
            }
            Expression::StaticMemberExpression(member) => {
                if is_plain_receiver(&member.object) {
                    self.skip_member = Some(member.span);
                    self.calls.push(CallSite {
                        unit,
                        name: member.property.span,
                        nesting,
                        member: true,
                    });
                }
                if unit == NO_UNIT {
                    return;
                }
                let method = member.property.name.as_str();
                if is_mutating_method(method) {
                    self.write_through(unit, &member.object, source);
                }
                if method == "assign"
                    && matches!(&member.object, Expression::Identifier(object) if object.name == "Object")
                    && let Some(Argument::Identifier(target)) = call.arguments.first()
                    && self.classify(unit, target.span, source) == Binding::Parameter
                {
                    self.flag(unit, WRITES_ARGUMENT);
                }
            }
            Expression::PrivateFieldExpression(member) if is_plain_receiver(&member.object) => {
                self.skip_member = Some(member.span);
                self.calls.push(CallSite {
                    unit,
                    name: member.field.span,
                    nesting,
                    member: true,
                });
            }
            _ => {}
        }
    }

    /// Mark each function that is an argument of a call as an inline callback.
    pub fn inline_arguments(&mut self, arguments: &[Argument<'_>]) {
        for argument in arguments {
            if let Some(span) = argument.as_expression().and_then(function_span) {
                self.mark(span, INLINE_ARGUMENT);
            }
        }
    }

    /// Record the write of an assignment, of `++` or `--`, or of one target
    /// in a destructuring assignment.
    pub fn write_target(&mut self, unit: u32, target: &SimpleAssignmentTarget<'_>, source: &str) {
        if unit == NO_UNIT {
            return;
        }
        match target {
            SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => {
                if !self.has_flag(unit, WRITES_OUTER)
                    && self.classify(unit, id.span, source) == Binding::Outer
                {
                    self.flag(unit, WRITES_OUTER);
                }
            }
            SimpleAssignmentTarget::StaticMemberExpression(member) => {
                self.write_through(unit, &member.object, source);
            }
            SimpleAssignmentTarget::ComputedMemberExpression(member) => {
                self.write_through(unit, &member.object, source);
            }
            SimpleAssignmentTarget::PrivateFieldExpression(member) => {
                self.write_through(unit, &member.object, source);
            }
            _ => {}
        }
    }

    /// A write to a member of `object`, or a mutating call on it.
    fn write_through(&mut self, unit: u32, object: &Expression<'_>, source: &str) {
        if self.has_flag(unit, WRITES_ARGUMENT | WRITES_OUTER) {
            return;
        }
        let Some(root) = root_identifier(object) else {
            return;
        };
        match self.classify(unit, root, source) {
            Binding::Parameter => self.flag(unit, WRITES_ARGUMENT),
            Binding::Outer => self.flag(unit, WRITES_OUTER),
            Binding::Local => {}
        }
    }

    /// Whether `name` is a parameter of `unit`, a local of it, or neither.
    /// `unit` is the innermost open frame.
    fn classify(&mut self, unit: u32, name: Span, source: &str) -> Binding {
        let Some(entry) = self.units.get(unit as usize) else {
            return Binding::Outer;
        };
        let Some(text) = slice(source, name) else {
            return Binding::Outer;
        };
        let start = entry.bindings_start as usize;
        let params_end = entry.params_end as usize;
        if self.bindings.len() - start <= INDEXED_FRAME_BINDINGS {
            let bound = |bindings: &[Span]| {
                bindings
                    .iter()
                    .any(|binding| slice(source, *binding) == Some(text))
            };
            return if bound(&self.bindings[start..params_end]) {
                Binding::Parameter
            } else if bound(&self.bindings[params_end..]) {
                Binding::Local
            } else {
                Binding::Outer
            };
        }
        if self
            .frame_indexes
            .last()
            .is_none_or(|index| index.unit != unit)
        {
            self.frame_indexes.push(FrameIndex {
                unit,
                indexed: start,
                params: FxHashSet::default(),
                locals: FxHashSet::default(),
            });
        }
        let Some(index) = self.frame_indexes.last_mut() else {
            return Binding::Outer;
        };
        for (position, binding) in self.bindings.iter().enumerate().skip(index.indexed) {
            let Some(bound) = slice(source, *binding) else {
                continue;
            };
            if position < params_end {
                index.params.insert(text_digest(bound));
            } else {
                index.locals.insert(text_digest(bound));
            }
        }
        index.indexed = self.bindings.len();
        let digest = text_digest(text);
        if index.params.contains(&digest) {
            Binding::Parameter
        } else if index.locals.contains(&digest) {
            Binding::Local
        } else {
            Binding::Outer
        }
    }

    fn has_flag(&self, unit: u32, flags: u8) -> bool {
        self.units
            .get(unit as usize)
            .is_some_and(|entry| entry.flags & flags == flags)
    }

    fn flag(&mut self, unit: u32, flag: u8) {
        if let Some(entry) = self.units.get_mut(unit as usize) {
            entry.flags |= flag;
        }
    }

    /// Record the value of a `return`, or of an arrow expression body.
    pub fn returned(&mut self, unit: u32, value: &Expression<'_>) {
        let Some(entry) = self.units.get_mut(unit as usize) else {
            return;
        };
        let Some(digest) = literal_digest(value) else {
            return;
        };
        match entry.first_literal {
            None => entry.first_literal = Some(digest),
            Some(first) if first != digest => entry.flags |= STATUS_CODE,
            Some(_) => {}
        }
    }

    /// Record the expression body of an arrow function as its return value.
    pub fn arrow_body(&mut self, unit: u32, arrow: &ArrowFunctionExpression<'_>) {
        if let Some(body) = arrow.get_expression() {
            self.returned(unit, body);
        }
    }

    /// Record an identifier reference outside a type and outside the callee
    /// position.
    pub fn identifier(&mut self, span: Span) {
        if self.type_depth == 0 && self.skip_identifier != Some(span) {
            self.value_refs.push(span);
        }
    }

    /// Record the property name of a member expression that is not a callee.
    pub fn member(&mut self, member: Span, property: Span) {
        if self.skip_member != Some(member) {
            self.value_refs.push(property);
        }
    }

    pub const fn enter_type(&mut self) {
        self.type_depth += 1;
    }

    pub const fn leave_type(&mut self) {
        self.type_depth -= 1;
    }

    /// Resolve the names of the file and attach the facts to `results`.
    pub fn finish(self, source: &str, results: &mut [FunctionComplexity]) {
        let facts = Resolver::new(&self, source, results).map(|resolver| resolver.facts());
        for (result, fact) in facts.into_iter().flatten() {
            if let Some(function) = results.get_mut(result) {
                function.split_facts = Some(Box::new(fact));
            }
        }
    }
}

/// Name resolution of one file, after the walk.
struct Resolver<'a> {
    recorder: &'a SplitRecorder,
    results: &'a [FunctionComplexity],
    /// Units that have a unique name of their own.
    named: Vec<bool>,
    call_sites: Vec<u32>,
    single_use: Vec<bool>,
    /// Resolved calls, sorted by caller in source order.
    edges: Vec<Edge>,
    edge_start: Vec<u32>,
    /// Units without a name of their own, sorted by parent in source order.
    children: Vec<u32>,
    child_start: Vec<u32>,
}

impl<'a> Resolver<'a> {
    /// `None` when the file has no function with a unique name of its own.
    fn new(
        recorder: &'a SplitRecorder,
        source: &'a str,
        results: &'a [FunctionComplexity],
    ) -> Option<Self> {
        let unit_count = recorder.units.len();
        let mut by_name: FxHashMap<&str, u32> = FxHashMap::default();
        for (index, unit) in recorder.units.iter().enumerate() {
            if unit.flags & OWN_NAME == 0 {
                continue;
            }
            let Some(function) = results.get(unit.result as usize) else {
                continue;
            };
            if is_placeholder_name(&function.name) {
                continue;
            }
            by_name
                .entry(function.name.as_str())
                .and_modify(|slot| *slot = NO_UNIT)
                .or_insert_with(|| to_u32(index));
        }
        by_name.retain(|_, unit| *unit != NO_UNIT);
        if by_name.is_empty() {
            return None;
        }
        let mut named = vec![false; unit_count];
        for unit in by_name.values() {
            named[*unit as usize] = true;
        }

        let filter = NameFilter::new(by_name.keys().copied());
        let lookup = |span: Span| -> Option<u32> {
            let text = slice(source, span)?;
            if !filter.may_contain(text) {
                return None;
            }
            by_name.get(text).copied()
        };

        let mut call_sites = vec![0u32; unit_count];
        let mut other_refs = vec![false; unit_count];
        let mut edges = Vec::new();
        for call in &recorder.calls {
            let Some(target) = lookup(call.name) else {
                continue;
            };
            // `object.name()` is no call of a plain function `name`, and
            // `name()` is no call of a member `name`. Each is a reference to
            // the name all the same.
            if call.member != (recorder.units[target as usize].flags & MEMBER != 0) {
                other_refs[target as usize] = true;
                continue;
            }
            call_sites[target as usize] += 1;
            if call.unit != NO_UNIT && call.unit != target {
                edges.push(Edge {
                    caller: call.unit,
                    target,
                    nesting: call.nesting,
                });
            }
        }
        for span in &recorder.value_refs {
            if let Some(target) = lookup(*span) {
                other_refs[target as usize] = true;
            }
        }
        let mut single_use: Vec<bool> = (0..unit_count)
            .map(|unit| {
                named[unit]
                    && call_sites[unit] == 1
                    && !other_refs[unit]
                    && recorder.units[unit].flags & EXPORTED == 0
            })
            .collect();
        exclude_call_cycles(recorder, &edges, &named, &mut single_use);

        edges.sort_by_key(|edge| edge.caller);
        let edge_start = group_starts(unit_count, edges.iter().map(|edge| edge.caller));

        let mut children: Vec<u32> = (0..to_u32(unit_count))
            .filter(|unit| {
                !named[*unit as usize] && recorder.units[*unit as usize].parent != NO_UNIT
            })
            .collect();
        children.sort_by_key(|unit| recorder.units[*unit as usize].parent);
        let child_start = group_starts(
            unit_count,
            children
                .iter()
                .map(|unit| recorder.units[*unit as usize].parent),
        );

        Some(Self {
            recorder,
            results,
            named,
            call_sites,
            single_use,
            edges,
            edge_start,
            children,
            child_start,
        })
    }

    fn edges_of(&self, unit: u32) -> &[Edge] {
        let start = self.edge_start[unit as usize] as usize;
        let end = self.edge_start[unit as usize + 1] as usize;
        &self.edges[start..end]
    }

    fn children_of(&self, unit: u32) -> &[u32] {
        let start = self.child_start[unit as usize] as usize;
        let end = self.child_start[unit as usize + 1] as usize;
        &self.children[start..end]
    }

    /// The facts of each named unit, with the index of its function in the
    /// complexity results.
    fn facts(&self) -> Vec<(usize, FunctionSplitFacts)> {
        let expanded = self.expand_all();
        let mut out = Vec::new();
        for (index, unit) in self.recorder.units.iter().enumerate() {
            if !self.named[index] {
                continue;
            }
            let total = expanded[index];
            out.push((
                unit.result as usize,
                FunctionSplitFacts {
                    cognitive: unit.cognitive,
                    expanded_cognitive: total.cognitive,
                    inlined_helpers: u16::try_from(total.helpers).unwrap_or(u16::MAX),
                    call_sites: u16::try_from(self.call_sites[index]).unwrap_or(u16::MAX),
                    single_use: self.single_use[index],
                    writes_to_argument: unit.flags & WRITES_ARGUMENT != 0,
                    writes_to_outer_binding: unit.flags & WRITES_OUTER != 0,
                    status_code_return: unit.flags & STATUS_CODE != 0,
                    callees: self.callees(to_u32(index)),
                },
            ));
        }
        out
    }

    /// Cognitive total of each unit with its single-use helpers and its
    /// inline callbacks read inline.
    ///
    /// A single-use helper has one call site and an inline callback has one
    /// parent, so the inline reads form a forest once
    /// [`exclude_call_cycles`] ran. Each unit is therefore read one time, and
    /// an explicit stack keeps a long chain of helpers off the call stack.
    fn expand_all(&self) -> Vec<Expanded> {
        let unit_count = self.recorder.units.len();
        let mut totals = vec![Expanded::default(); unit_count];
        let mut visited = vec![false; unit_count];
        let mut stack: Vec<(u32, bool)> = Vec::new();
        for root in 0..to_u32(unit_count) {
            if visited[root as usize] {
                continue;
            }
            visited[root as usize] = true;
            stack.push((root, false));
            while let Some((unit, children_done)) = stack.pop() {
                if children_done {
                    totals[unit as usize] = self.total_of(unit, &totals);
                    continue;
                }
                stack.push((unit, true));
                let helpers = self
                    .edges_of(unit)
                    .iter()
                    .filter(|edge| self.single_use[edge.target as usize])
                    .map(|edge| edge.target);
                let callbacks = self
                    .children_of(unit)
                    .iter()
                    .copied()
                    .filter(|child| self.is_inline_callback(*child));
                for inner in helpers.chain(callbacks) {
                    if !visited[inner as usize] {
                        visited[inner as usize] = true;
                        stack.push((inner, false));
                    }
                }
            }
        }
        totals
    }

    fn is_inline_callback(&self, unit: u32) -> bool {
        self.recorder.units[unit as usize].flags & INLINE_ARGUMENT != 0
    }

    /// The total of `unit` from the finished totals of its inline reads.
    fn total_of(&self, unit: u32, totals: &[Expanded]) -> Expanded {
        let own = &self.recorder.units[unit as usize];
        let mut total = Expanded {
            cognitive: u32::from(own.cognitive),
            penalized: u32::from(own.penalized),
            helpers: 0,
        };
        for edge in self.edges_of(unit) {
            if self.single_use[edge.target as usize] {
                total.add(totals[edge.target as usize], edge.nesting);
                total.helpers = total.helpers.saturating_add(1);
            }
        }
        for child in self.children_of(unit) {
            if self.is_inline_callback(*child) {
                let nesting = self.recorder.units[*child as usize].inline_nesting;
                total.add(totals[*child as usize], nesting);
            }
        }
        total
    }

    /// Names of the named units that `unit` calls, directly or from a nested
    /// function without a name of its own.
    fn callees(&self, unit: u32) -> Vec<String> {
        let mut names = Vec::new();
        let mut frames = vec![unit];
        while let Some(frame) = frames.pop() {
            for edge in self.edges_of(frame) {
                if edge.target == unit {
                    continue;
                }
                let target = &self.recorder.units[edge.target as usize];
                if let Some(function) = self.results.get(target.result as usize) {
                    names.push(function.name.as_str());
                }
            }
            frames.extend_from_slice(self.children_of(frame));
        }
        names.sort_unstable();
        names.dedup();
        names.into_iter().map(str::to_owned).collect()
    }
}

/// Clear `single_use` for each helper on a call cycle.
///
/// The unit that reads a helper inline is the caller of its one call site, or
/// the parent of a callback. Each unit has at most one such reader, so a walk
/// along the readers either ends or returns to a unit of the same walk. A
/// helper on such a cycle has no outside caller, and its total would depend
/// on the function that the walk started from.
fn exclude_call_cycles(
    recorder: &SplitRecorder,
    edges: &[Edge],
    named: &[bool],
    single_use: &mut [bool],
) {
    /// Mark of a unit whose walk is complete.
    const DONE: u32 = NO_UNIT - 1;
    let unit_count = recorder.units.len();
    let mut reader = vec![NO_UNIT; unit_count];
    for (index, unit) in recorder.units.iter().enumerate() {
        if unit.flags & INLINE_ARGUMENT != 0 && !named[index] {
            reader[index] = unit.parent;
        }
    }
    for edge in edges {
        if single_use[edge.target as usize] {
            reader[edge.target as usize] = edge.caller;
        }
    }
    // The start of the walk that reached each unit first, and `DONE` after
    // that walk.
    let mut walk = vec![NO_UNIT; unit_count];
    for start in 0..to_u32(unit_count) {
        let mut current = start;
        while current != NO_UNIT && walk[current as usize] == NO_UNIT {
            walk[current as usize] = start;
            current = reader[current as usize];
        }
        if current != NO_UNIT && walk[current as usize] == start {
            let first = current;
            loop {
                single_use[current as usize] = false;
                current = reader[current as usize];
                if current == first || current == NO_UNIT {
                    break;
                }
            }
        }
        let mut current = start;
        while current != NO_UNIT && walk[current as usize] == start {
            walk[current as usize] = DONE;
            current = reader[current as usize];
        }
    }
}

#[derive(Default, Clone, Copy)]
struct Expanded {
    cognitive: u32,
    penalized: u32,
    helpers: u32,
}

impl Expanded {
    /// Add an inline read at `nesting`: each penalized increment of the inner
    /// code gets the nesting depth of the site.
    const fn add(&mut self, inner: Self, nesting: u16) {
        self.cognitive = self
            .cognitive
            .saturating_add(inner.cognitive)
            .saturating_add(inner.penalized.saturating_mul(nesting as u32));
        self.penalized = self.penalized.saturating_add(inner.penalized);
        self.helpers = self.helpers.saturating_add(inner.helpers);
    }
}

/// Cheap reject of a name before the hash lookup: most references of a file
/// name no function.
struct NameFilter {
    lengths: u64,
    first_bytes: [bool; 256],
}

impl NameFilter {
    fn new<'n>(names: impl Iterator<Item = &'n str>) -> Self {
        let mut filter = Self {
            lengths: 0,
            first_bytes: [false; 256],
        };
        for name in names {
            filter.lengths |= 1 << name.len().min(63);
            if let Some(first) = name.as_bytes().first() {
                filter.first_bytes[usize::from(*first)] = true;
            }
        }
        filter
    }

    fn may_contain(&self, text: &str) -> bool {
        self.lengths & (1 << text.len().min(63)) != 0
            && text
                .as_bytes()
                .first()
                .is_some_and(|first| self.first_bytes[usize::from(*first)])
    }
}

/// Start offset of each group in a list sorted by group, with one more entry
/// for the end.
fn group_starts(groups: usize, sorted: impl Iterator<Item = u32>) -> Vec<u32> {
    let mut starts = vec![0u32; groups + 1];
    for group in sorted {
        starts[group as usize + 1] += 1;
    }
    for index in 0..groups {
        starts[index + 1] += starts[index];
    }
    starts
}

fn slice(source: &str, span: Span) -> Option<&str> {
    source.get(span.start as usize..span.end as usize)
}

fn text_digest(text: &str) -> u64 {
    let mut hasher = FxHasher::default();
    text.hash(&mut hasher);
    hasher.finish()
}

/// The span of `expression` when it is a function with a body.
fn function_span(expression: &Expression<'_>) -> Option<Span> {
    match expression.get_inner_expression() {
        Expression::ArrowFunctionExpression(arrow) => Some(arrow.span),
        Expression::FunctionExpression(function) if function.body.is_some() => Some(function.span),
        _ => None,
    }
}

/// A receiver that makes `receiver.name()` a call of `name`: `this` or one
/// identifier.
const fn is_plain_receiver(object: &Expression<'_>) -> bool {
    matches!(
        object,
        Expression::ThisExpression(_) | Expression::Identifier(_)
    )
}

fn is_mutating_method(name: &str) -> bool {
    matches!(
        name,
        "push"
            | "pop"
            | "shift"
            | "unshift"
            | "splice"
            | "set"
            | "add"
            | "delete"
            | "clear"
            | "sort"
            | "reverse"
            | "fill"
    )
}

/// The identifier at the root of a member chain: `a` in `a.b[c].d`.
fn root_identifier(expression: &Expression<'_>) -> Option<Span> {
    let mut current = expression;
    loop {
        current = match current.get_inner_expression() {
            Expression::Identifier(id) => return Some(id.span),
            Expression::StaticMemberExpression(member) => &member.object,
            Expression::ComputedMemberExpression(member) => &member.object,
            Expression::PrivateFieldExpression(member) => &member.object,
            Expression::ChainExpression(chain) => chain.expression.as_member_expression()?.object(),
            _ => return None,
        };
    }
}

/// Digest of a string or number literal, also with a sign.
fn literal_digest(expression: &Expression<'_>) -> Option<u64> {
    let mut hasher = FxHasher::default();
    match expression.get_inner_expression() {
        Expression::StringLiteral(literal) => {
            0u8.hash(&mut hasher);
            literal.value.as_str().hash(&mut hasher);
        }
        Expression::NumericLiteral(literal) => {
            1u8.hash(&mut hasher);
            literal.value.to_bits().hash(&mut hasher);
        }
        Expression::UnaryExpression(unary)
            if matches!(
                unary.operator,
                UnaryOperator::UnaryNegation | UnaryOperator::UnaryPlus
            ) =>
        {
            let Expression::NumericLiteral(literal) = unary.argument.get_inner_expression() else {
                return None;
            };
            let value = if unary.operator == UnaryOperator::UnaryNegation {
                -literal.value
            } else {
                literal.value
            };
            1u8.hash(&mut hasher);
            value.to_bits().hash(&mut hasher);
        }
        _ => return None,
    }
    Some(hasher.finish())
}

fn to_u32(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(NO_UNIT)
}

#[cfg(all(test, not(miri)))]
#[path = "split_facts_tests.rs"]
mod tests;
