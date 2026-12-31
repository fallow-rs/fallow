//! Persisted call evidence for plain functions: the parameter contract of each
//! module-scope function binding, the direct calls of admitted callees, and
//! the references that let a local function escape.
//!
//! A rule reads these facts to report a parameter that gets the same value at
//! each call, or an optional parameter that no caller passes. The facts are
//! syntactic. The analysis resolves each call target through the module graph
//! and abstains when a caller can be invisible.

/// Call evidence of one module.
#[derive(Debug, Clone, Default, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub struct FunctionContractFacts {
    /// One contract for each function that a module-scope binding holds.
    pub declarations: Vec<FunctionContract>,
    /// Direct calls whose callee is an admitted import binding or a local
    /// function binding, one entry per callee, ordered by the first site.
    pub calls: Vec<FunctionCalls>,
    /// References to a local function binding that are not a direct callee,
    /// in source order.
    pub escapes: Vec<LocalFunctionEscape>,
    /// `true` for a Vue, Svelte, Astro, Glimmer or MDX host. A template, an
    /// inline script, or another script block of the file can call a binding,
    /// and the facts do not hold those calls. A consumer must treat each
    /// contract of the file, and each import that the file calls, as open.
    pub template_callers: bool,
    /// `true` when the module calls `eval` directly, at any depth. A direct
    /// `eval` can call each binding in scope with any value, so a consumer
    /// must treat each contract of the module, and each import that the
    /// module calls, as open. A contract whose own body or default values
    /// call `eval` also has [`ContractIncomplete::DirectEval`].
    pub direct_eval: bool,
    /// The uses of each `import()` or `require` call whose source gives no
    /// file and no pattern, such as `import(name)`. Such a call can load each
    /// module of the project.
    pub opaque_loads: OpaqueLoads,
    /// The local names of the exported module-scope `const` bindings whose
    /// initializer is a literal, in source order. A call argument that names
    /// one of these bindings through an import has a known identity.
    pub literal_consts: Vec<Box<str>>,
    /// The functions that a `typeof` type or an import alias names, such as
    /// `ReturnType<typeof getTax>` or `import alias = tax.getTax`. Such a use
    /// can require each key of the returned object.
    pub type_queries: Vec<TypeQuery>,
    /// The names that a `declare module "./tax"` body uses. A type there can
    /// name an export of `./tax` without an import.
    pub augmentation_names: Vec<Box<str>>,
}

/// A `typeof` type or an import alias of a local function or of an import
/// binding.
#[derive(Debug, Clone, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub struct TypeQuery {
    /// The binding that the type names.
    pub target: CallTarget,
    /// Dot-separated names after the binding, as in `typeof tax.getTax`.
    pub member_path: Box<str>,
    /// `true` for an import alias. The alias is also a value, and the facts do
    /// not hold the calls through it.
    pub is_alias: bool,
}

impl FunctionContractFacts {
    /// Each call site with its callee, ordered by callee and then by site.
    pub fn call_sites(&self) -> impl Iterator<Item = (CallTarget, &str, &CallSite)> {
        self.calls.iter().flat_map(|calls| {
            calls
                .sites
                .iter()
                .map(|site| (calls.target, &*calls.member_path, site))
        })
    }

    /// `true` when the module has no call evidence to store.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.declarations.is_empty()
            && self.calls.is_empty()
            && self.escapes.is_empty()
            && !self.template_callers
            && !self.direct_eval
            && self.opaque_loads.is_empty()
            && self.literal_consts.is_empty()
            && self.type_queries.is_empty()
            && self.augmentation_names.is_empty()
    }
}

/// How the code of one module uses the values of its loads with an unknown
/// source. A consumer must treat each exported contract of the project with
/// one of `names` as its export name as open. When `escapes` is `true`, the
/// consumer must treat each exported contract of the project as open. For
/// each of `loaders`, the consumer reads the results of the calls of that
/// function with the same rules.
#[derive(Debug, Clone, Default, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub struct OpaqueLoads {
    /// The export names that the code reads on a loaded value, sorted and
    /// without repeats. `default` names the default export.
    pub names: Vec<String>,
    /// `true` when a loaded value goes to code that the facts do not follow,
    /// for example an alias, a call argument, a spread, or a return from a
    /// function that has no contract.
    pub escapes: bool,
    /// The functions of the module that return a loaded value, sorted and
    /// without repeats. Each caller of such a function gets the loaded value.
    pub loaders: Vec<LoaderReturn>,
}

impl OpaqueLoads {
    /// `true` when no load reads a name, no loaded value escapes, and no
    /// function returns a loaded value.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.names.is_empty() && !self.escapes && self.loaders.is_empty()
    }

    /// Add the names, the escape and the loaders of `other`.
    pub fn merge(&mut self, other: Self) {
        self.names.extend(other.names);
        self.names.sort_unstable();
        self.names.dedup();
        self.escapes |= other.escapes;
        self.loaders.extend(other.loaders);
        self.loaders.sort_unstable();
        self.loaders.dedup();
    }

    /// Move each loader index past `base`, for the facts of a later script
    /// block of one host file.
    pub fn shift_loaders(&mut self, base: u32) {
        for loader in &mut self.loaders {
            loader.contract = loader.contract.saturating_add(base);
        }
    }
}

/// A function contract that returns the value of a load with an unknown
/// source, such as `const load = (path) => import(path)`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, bitcode::Encode, bitcode::Decode,
)]
pub struct LoaderReturn {
    /// Index into [`FunctionContractFacts::declarations`].
    pub contract: u32,
    /// `true` when a call of the function gives a promise of the loaded
    /// value: the function is `async`, or it returns the promise of an
    /// `import()`.
    pub promise: bool,
}

/// A property read can pass the returned object to a method as its receiver.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, bitcode::Encode, bitcode::Decode)]
pub struct ReturnKeyRead {
    /// The static property name.
    pub name: String,
    /// The caller invokes this property with the returned object as `this`.
    pub invokes: bool,
}

crate::flag_set! {
    /// How the code uses a call result, apart from the keys that it reads.
    #[derive(bitcode::Encode, bitcode::Decode)]
    pub struct ResultFlags {
        /// The code awaits the result or a copy of it. The `await` calls the
        /// `then` method of the value, if it has one.
        AWAITED,
        /// The code spreads the result, which runs each getter.
        COPIED,
        /// A type annotation, an assertion or a `satisfies` constraint applies
        /// to the result, or an optional chain or a decorator is around a call
        /// of a method. The rule accepts this for a direct read, but not for a
        /// copy.
        UNSAFE_COPY,
    }
}

/// The static property reads of a call result or a group of results.
#[derive(Debug, Clone, Default, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub struct ReturnKeyReads {
    /// Properties that the callers read on the result.
    pub names: Vec<ReturnKeyRead>,
    /// An async function requires an `await` before each read.
    pub requires_sync: bool,
    /// The other facts of the uses.
    pub flags: ResultFlags,
    /// The functions that return a new object with a spread of the result.
    /// The callers of these functions also read the keys.
    pub forwards: Vec<ReturnKeyForward>,
}

/// An object literal that copies the keys of a call result with a spread:
/// `{ net: 100, ...getTax(100) }`.
#[derive(
    Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, bitcode::Encode, bitcode::Decode,
)]
pub struct SpreadLiteral {
    /// The static keys after the spread. Each one replaces the copied key.
    /// `invokes` is `true` when a call of the value can read any key of the
    /// new object.
    pub later_keys: Vec<ReturnKeyRead>,
    /// The literal has another spread, which can add any key.
    pub other_spreads: bool,
    /// The literal has a value that can read any key of the new object when
    /// a method calls it.
    pub opaque_values: bool,
}

impl SpreadLiteral {
    /// `true` when a read of `name` on the new object can read the copied
    /// key, `false` when a later property replaces the key. `None` when the
    /// read calls a method that can read any key.
    #[must_use]
    pub fn reaches(&self, name: &str, invokes: bool) -> Option<bool> {
        let later = self.later_keys.iter().find(|key| key.name == name);
        // Another spread can replace the method, so its body is unknown.
        let opaque = later.map_or(self.opaque_values, |key| key.invokes);
        (!(invokes && (self.other_spreads || opaque))).then_some(later.is_none())
    }

    /// `false` when an `await` of the new object can call a `then` method
    /// that the literal does not show.
    #[must_use]
    pub const fn can_await(&self) -> bool {
        !self.other_spreads
    }
}

/// A function that returns a [`SpreadLiteral`] as its only result.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, bitcode::Encode, bitcode::Decode)]
pub struct ReturnKeyForward {
    /// Index into [`FunctionContractFacts::declarations`].
    pub contract: u32,
    /// The returned literal.
    pub literal: SpreadLiteral,
}

/// How the code uses the results of the calls of one callee, read with the
/// rules of [`OpaqueLoads`]. The extractor does not know what the callee
/// returns, so it reads the results in two ways. When the callee is a
/// loader ([`OpaqueLoads::loaders`]), a consumer reads the way that matches
/// the loader.
#[derive(Debug, Clone, Default, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub struct CallResultReads {
    /// The uses when each call gives the loaded value.
    pub value: OpaqueLoads,
    /// The uses when each call gives a promise of the loaded value.
    pub promise: OpaqueLoads,
    /// Absent if any use falls outside the property reads of `unused-return-key`.
    pub return_keys: Option<ReturnKeyReads>,
}

impl CallResultReads {
    /// Add the uses of `other`.
    pub fn merge(&mut self, other: Self) {
        self.value.merge(other.value);
        self.promise.merge(other.promise);
        match (&mut self.return_keys, other.return_keys) {
            (Some(current), Some(next)) => {
                current.names.extend(next.names);
                current.requires_sync |= next.requires_sync;
                current.flags.insert(next.flags);
                current.forwards.extend(next.forwards);
            }
            _ => self.return_keys = None,
        }
    }

    /// Move each contract index past `base`.
    pub fn shift_contracts(&mut self, base: u32) {
        self.value.shift_loaders(base);
        self.promise.shift_loaders(base);
        for forward in self
            .return_keys
            .iter_mut()
            .flat_map(|reads| &mut reads.forwards)
        {
            forward.contract = forward.contract.saturating_add(base);
        }
    }
}

/// A property of the only object literal that a function returns.
#[derive(Debug, Clone, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub struct ReturnKey {
    /// Static property name.
    pub name: String,
    /// Start byte of the key.
    pub span_start: u32,
    /// A method reads this key through `this`.
    pub read_by_method: bool,
    /// The extractor cannot determine how this value uses its receiver.
    pub opaque_method: bool,
    /// A copy of the object can need this key in a way that a direct read
    /// does not: a spread runs a getter, and a method of the copy can type its
    /// receiver.
    pub used_by_copy: bool,
    /// The source token when it differs from the property name.
    pub spelling: Option<Box<str>>,
}

/// The parameter contract of a function that a module-scope binding holds:
/// `function f() {}`, or `const f = () => {}` and `const f = function () {}`.
#[derive(Debug, Clone, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub struct FunctionContract {
    /// The module-scope binding name.
    pub binding_name: Box<str>,
    /// Start byte of the binding identifier.
    pub span_start: u32,
    /// One fact for each formal parameter, in order. A TypeScript `this`
    /// parameter is not a formal parameter.
    pub params: Vec<ParamFact>,
    /// `true` when a `return` of the function has an expression, or the arrow
    /// function has an expression body.
    pub returns_value: bool,
    /// Empty unless the function has a single, untyped object result.
    pub return_keys: Vec<ReturnKey>,
    /// `true` for an `async` function declaration, function expression or
    /// arrow function. A call of an async function always gives a promise.
    pub is_async: bool,
    /// The first reason found that the extractor cannot see each use of the
    /// parameters. `None` for a closed contract.
    pub incomplete: Option<ContractIncomplete>,
}

/// One formal parameter of a [`FunctionContract`].
#[derive(Debug, Clone, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "The cache format stores each field separately"
)]
pub struct ParamFact {
    /// The parameter name. `None` for an object or array pattern.
    pub name: Option<Box<str>>,
    /// Start byte of the parameter: the `...` of a rest parameter, else the
    /// binding or pattern.
    pub span_start: u32,
    /// The binding shape of the parameter.
    pub kind: ParamKind,
    /// `true` for a TypeScript `?` marker.
    pub optional: bool,
    /// `true` when the parameter has a default value.
    pub has_default: bool,
    /// `true` for a rest parameter.
    pub is_rest: bool,
    /// The count of conditions whose test is the parameter or its negation:
    /// the test of an `if`, a `?:`, a loop, or `p`, `!p` and `!!p` there.
    pub condition_reads: u32,
    /// `true` when the module writes the parameter binding: in the body, in
    /// a default value, or in a nested function or arrow, for example
    /// `p = !p`, `p ??= x`, `[p] = xs` or `p++`. For an object or array
    /// pattern, `true` when the module writes any binding of the pattern. A
    /// `var` or function declaration in the body that redeclares the
    /// parameter also counts as a write. A written parameter can hold a
    /// value that no caller passes.
    pub written: bool,
    /// The option keys of an object pattern, in source order. For an
    /// identifier, the keys that the module reads as static properties, such
    /// as `options.tint`, when each use of the parameter is such a read.
    /// Empty for each other parameter, and for a parameter whose default is
    /// not absent or an empty object literal, because such a default can
    /// set a key that no caller passes.
    pub keys: Vec<OptionKeyFact>,
    /// The properties that the function reads on the object, when the reads
    /// are complete and the function owns the type of the parameter. `None`
    /// for each other parameter.
    pub object_reads: Option<ObjectReads>,
}

/// The complete property reads of an object parameter.
#[derive(Debug, Clone, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub enum ObjectReads {
    /// The parameter has a type. Each declared property that the function does
    /// not read, in source order. Never empty.
    UnreadDeclared(Vec<DeclaredKey>),
    /// The parameter has no type. Each property that the function reads,
    /// sorted. Never empty.
    Untyped(Vec<Box<str>>),
}

/// A property in the type of a parameter.
#[derive(Debug, Clone, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub struct DeclaredKey {
    /// The property name.
    pub name: Box<str>,
    /// Start byte of the name in the type.
    pub span_start: u32,
}

/// One key of an object-pattern [`ParamFact`]: `retries` in
/// `{ retries = 3, signal: abort }`.
///
/// For an identifier parameter, the fact describes the first read of the
/// property: `tint` in `options.tint`.
///
/// In a pattern, only a static key whose value is a plain binding, with or
/// without a default, is recorded. A computed or numeric key, a nested pattern, and a
/// key that `Object.prototype` holds, such as `toString`, are not recorded.
#[derive(Debug, Clone, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub struct OptionKeyFact {
    /// The property key.
    pub key: Box<str>,
    /// The local binding name: `abort` for `signal: abort`. Equal to `key`
    /// for an identifier parameter.
    pub binding: Box<str>,
    /// Start byte of the binding identifier, or of the property name in the
    /// first read.
    pub span_start: u32,
    /// `true` when the key has a default value.
    pub has_default: bool,
    /// The count of conditions whose test is the binding or its negation,
    /// as [`ParamFact::condition_reads`] counts them.
    pub condition_reads: u32,
    /// `true` when the module writes the binding.
    pub written: bool,
}

/// The binding shape of a [`ParamFact`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub enum ParamKind {
    /// A plain identifier.
    Identifier,
    /// An object destructuring pattern.
    Object,
    /// An array destructuring pattern.
    Array,
}

/// Why a [`FunctionContract`] is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub enum ContractIncomplete {
    /// The function has TypeScript overload signatures.
    Overload,
    /// The body or a default value reads `arguments`, also in a decorator,
    /// a method parameter decorator, an `extends` clause or a computed key
    /// of a class inside the function.
    ArgumentsRead,
    /// The function calls `eval` directly.
    DirectEval,
    /// A `let` or `var` declaration holds the function.
    MutableBinding,
    /// The module assigns the binding again.
    Reassigned,
    /// A parameter has a decorator.
    Decorator,
    /// The function is a generator.
    Generator,
    /// A second declaration has the same name.
    DuplicateDeclaration,
}

/// The direct calls of one callee: an admitted import binding with a member
/// path, or a local function binding.
///
/// The extractor groups the sites per callee, so the target and the path are
/// stored once. Optional calls, computed callees and calls through bindings
/// that are not admitted are not stored.
#[derive(Debug, Clone, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub struct FunctionCalls {
    /// The binding that the callee names.
    pub target: CallTarget,
    /// Dot-separated static member suffix after an import binding, empty for
    /// a bare call. Always empty for a local target.
    ///
    /// For a namespace import, the first segment is the export name. For a
    /// named or default import of a function, a non-empty path, for example
    /// `call`, `apply` or `bind`, is not a plain call of the function, so a
    /// consumer must treat the function as open for that site.
    pub member_path: Box<str>,
    /// Each call of this callee, in source order. Never empty.
    pub sites: Vec<CallSite>,
    /// The uses of the results of the sites whose result the code uses.
    pub results: CallResultReads,
}

/// One direct call of a [`FunctionCalls`] callee.
#[derive(Debug, Clone, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub struct CallSite {
    /// The count of arguments, spread arguments included.
    pub arg_count: u32,
    /// One fact for each argument before the first spread, to a fixed
    /// maximum. A string literal longer than a fixed maximum is
    /// [`ArgFact::Unknown`]. A spread moves each later argument to an
    /// unknown parameter, so no fact is kept from the spread on. Empty when
    /// each kept argument is [`ArgFact::Unknown`], so `arg_count` then holds
    /// the shape.
    ///
    /// Do not index this list directly. Use [`CallSite::arg_at`], which
    /// gives one of three outcomes for a parameter position: a known fact,
    /// an unknown value, or an omitted argument.
    pub args: Vec<ArgFact>,
    /// The index of the first spread argument.
    pub spread_from: Option<u32>,
    /// `false` when the call, with or without `await` or `void`, is a whole
    /// expression statement.
    pub result_used: bool,
    /// Start byte of the call expression.
    pub span_start: u32,
}

impl CallSite {
    /// The argument that this call passes at parameter position `index`.
    ///
    /// - From the first spread on, each position is [`ArgAt::Unknown`],
    ///   because a spread can fill any later position.
    /// - A position at or past `arg_count` is [`ArgAt::Omitted`].
    /// - A position with a stored fact other than [`ArgFact::Unknown`] is
    ///   [`ArgAt::Fact`].
    /// - Each other position is [`ArgAt::Unknown`]: a stored unknown fact,
    ///   a position past the kept facts, or a call with an empty `args`.
    #[must_use]
    pub fn arg_at(&self, index: u32) -> ArgAt<'_> {
        if self.spread_from.is_some_and(|spread| index >= spread) {
            return ArgAt::Unknown;
        }
        if index >= self.arg_count {
            return ArgAt::Omitted;
        }
        match usize::try_from(index).ok().and_then(|at| self.args.get(at)) {
            Some(ArgFact::Unknown) | None => ArgAt::Unknown,
            Some(fact) => ArgAt::Fact(fact),
        }
    }
}

/// The argument of a [`CallSite`] at one parameter position. This type is
/// not stored in the cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgAt<'a> {
    /// A known argument fact. Never [`ArgFact::Unknown`].
    Fact(&'a ArgFact),
    /// The call passes a value that the facts do not know.
    Unknown,
    /// The call passes no argument at this position.
    Omitted,
}

/// The binding that a [`FunctionCalls`] callee names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, bitcode::Encode, bitcode::Decode)]
pub enum CallTarget {
    /// Index into `ModuleInfo.imports` of an admitted runtime ESM import.
    Import(u32),
    /// Index into [`FunctionContractFacts::declarations`].
    Local(u32),
}

/// The syntactic value of one call argument.
#[derive(Debug, Clone, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub enum ArgFact {
    /// A literal value.
    Literal(LiteralValue),
    /// The value of the parameter at this index of the called function. Only
    /// a self-call has this fact: a call of a local function inside the
    /// body or a default value of that same function. The argument is the
    /// unchanged identifier of a formal identifier parameter that the module
    /// never writes, so the call passes the value that the outer call got. A
    /// rest parameter never gets this fact, because the callee gets `[r]`
    /// for `f(r)`.
    Param(u32),
    /// An immutable binding: a module-scope `const` with a literal
    /// initializer, or an enum member.
    Binding(BindingArg),
    /// An object literal with no spread, no computed key, no numeric key,
    /// and no `__proto__` key. Each key appears once, with the value of its
    /// last property.
    Object(Vec<KeyArg>),
    /// Each other expression. `args` never holds a spread argument, because
    /// the list stops before the first spread.
    Unknown,
}

/// An argument that names an immutable binding.
///
/// The extractor checks a local binding. For an import, the analysis
/// resolves the origin export and checks that it is a `const` with a literal
/// initializer ([`FunctionContractFacts::literal_consts`]), or an enum with
/// the member.
#[derive(Debug, Clone, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub struct BindingArg {
    /// Where the root identifier of the argument comes from.
    pub root: BindingRoot,
    /// The dot-separated static path.
    ///
    /// - For [`BindingRoot::Local`]: the binding name, then the enum member
    ///   for an enum (`Mode.Grid`).
    /// - For [`BindingRoot::Import`] of a named or default import: empty for
    ///   a constant, else the enum member.
    /// - For [`BindingRoot::Import`] of a namespace import: the export name,
    ///   then the enum member.
    pub path: Box<str>,
}

/// The root of a [`BindingArg`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub enum BindingRoot {
    /// A module-scope `const` with a literal initializer, or a module-scope
    /// enum with the member, of the module that holds the call.
    Local,
    /// Index into `ModuleInfo.imports` of an admitted runtime ESM import.
    Import(u32),
}

/// One key of an [`ArgFact::Object`] argument.
#[derive(Debug, Clone, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub struct KeyArg {
    /// The property key.
    pub key: Box<str>,
    /// The value of the key.
    pub value: KeyValue,
    /// Start byte of the last property with this key. `None` when a type
    /// assertion or a `satisfies` constraint applies to the object, because
    /// that type can require the key.
    pub span_start: Option<u32>,
}

/// The value of one [`KeyArg`]. The same facts as [`ArgFact`], with no
/// nested object.
#[derive(Debug, Clone, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub enum KeyValue {
    /// A literal value.
    Literal(LiteralValue),
    /// An immutable binding.
    Binding(BindingArg),
    /// A self-call passes the unchanged binding of the same key of the same
    /// object-pattern parameter, at the same position:
    /// `walk(node, { depth })` inside `walk(node, { depth })`.
    PassThrough,
    /// Each other value, a method, a getter or a setter.
    Unknown,
}

/// A literal argument value in canonical form.
#[derive(Debug, Clone, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub enum LiteralValue {
    /// `true` or `false`.
    Boolean(bool),
    /// `null`.
    Null,
    /// The unshadowed identifier `undefined`.
    Undefined,
    /// The IEEE 754 bits of a numeric literal or its negation, so `1` and
    /// `1.0` are equal. `-0` and `0` are different values, because
    /// `Object.is` and `1 / x` tell them apart.
    Number(u64),
    /// The value of a string literal or of a template literal with no
    /// expression.
    String(Box<str>),
}

/// A reference to a local function binding that is not a direct callee, for
/// example `items.map(format)`, `const g = format`, `<Format />` or
/// `` format`x` ``.
#[derive(Debug, Clone, Copy, PartialEq, Eq, bitcode::Encode, bitcode::Decode)]
pub struct LocalFunctionEscape {
    /// Index into [`FunctionContractFacts::declarations`].
    pub contract: u32,
    /// Start byte of the reference.
    pub span_start: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site(arg_count: u32, args: Vec<ArgFact>, spread_from: Option<u32>) -> CallSite {
        CallSite {
            arg_count,
            args,
            spread_from,
            result_used: false,
            span_start: 0,
        }
    }

    const TRUE: ArgFact = ArgFact::Literal(LiteralValue::Boolean(true));

    #[test]
    fn a_position_from_the_spread_on_is_unknown() {
        let call = site(2, vec![TRUE], Some(1));
        assert_eq!(call.arg_at(0), ArgAt::Fact(&TRUE));
        assert_eq!(call.arg_at(1), ArgAt::Unknown);
        assert_eq!(call.arg_at(3), ArgAt::Unknown);
        assert_eq!(site(1, Vec::new(), Some(0)).arg_at(3), ArgAt::Unknown);
    }

    #[test]
    fn a_position_past_the_count_is_omitted() {
        assert_eq!(site(0, Vec::new(), None).arg_at(0), ArgAt::Omitted);
        assert_eq!(site(1, vec![TRUE], None).arg_at(1), ArgAt::Omitted);
    }

    #[test]
    fn empty_args_with_a_count_are_unknown() {
        let call = site(2, Vec::new(), None);
        assert_eq!(call.arg_at(0), ArgAt::Unknown);
        assert_eq!(call.arg_at(1), ArgAt::Unknown);
        assert_eq!(call.arg_at(2), ArgAt::Omitted);
    }

    #[test]
    fn a_stored_unknown_is_unknown_and_a_param_is_a_fact() {
        let call = site(2, vec![ArgFact::Unknown, ArgFact::Param(0)], None);
        assert_eq!(call.arg_at(0), ArgAt::Unknown);
        assert_eq!(call.arg_at(1), ArgAt::Fact(&ArgFact::Param(0)));
    }

    #[test]
    fn a_position_past_the_kept_facts_is_unknown() {
        // The extractor keeps 16 argument facts and the full count.
        let call = site(40, vec![TRUE; 16], None);
        assert_eq!(call.arg_at(15), ArgAt::Fact(&TRUE));
        assert_eq!(call.arg_at(16), ArgAt::Unknown);
        assert_eq!(call.arg_at(39), ArgAt::Unknown);
        assert_eq!(call.arg_at(40), ArgAt::Omitted);
    }
}
