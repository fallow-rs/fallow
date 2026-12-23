//! Proof that a name such as `event` holds no message event.
//!
//! The source catalogue reads `event.data` as message data by the name of the
//! receiver, because a handler can get its event from another file. A query
//! result or a webhook body can have the same name. This module finds the names
//! whose declaration shows another value: a type, the result of a request hook, a
//! function or a caught error. A name without such a proof stays a source, and
//! so does a name whose value can come from an event of the file.

use memchr::memmem;
use oxc_ast::ast::*;
use oxc_semantic::SymbolId;
use rustc_hash::{FxHashMap, FxHashSet};

use super::super::super::visit_sink_argument_walk::collect_idents_into;
use super::super::super::{ReadShape, member_name, read_name, read_shape};
use super::super::type_reference_last_name;
use super::message_events::{self, MESSAGE_DATA, MESSAGE_EVENT_TYPES};
use super::{Place, Resolution, SourceFlow, Value};

/// The receivers that the catalogue row `message-event-data` allows.
const RECEIVER_NAMES: [&str; 7] = ["event", "e", "evt", "ev", "msg", "message", "messageevent"];

/// The DOM event types that a message event does not have.
const OTHER_EVENT_TYPES: [&str; 22] = [
    "AnimationEvent",
    "BeforeUnloadEvent",
    "ClipboardEvent",
    "CloseEvent",
    "CompositionEvent",
    "CustomEvent",
    "DragEvent",
    "ErrorEvent",
    "FocusEvent",
    "FormEvent",
    "HashChangeEvent",
    "InputEvent",
    "KeyboardEvent",
    "MouseEvent",
    "PointerEvent",
    "PopStateEvent",
    "ProgressEvent",
    "StorageEvent",
    "SubmitEvent",
    "TouchEvent",
    "TransitionEvent",
    "WheelEvent",
];

/// Words in the name of a React hook that requests data from a server.
const REQUEST_WORDS: [&str; 5] = ["Fetch", "Loader", "Mutation", "Query", "SWR"];

/// Words in the name of a hook that can return an event or its payload.
const EVENT_WORDS: [&str; 7] = [
    "Channel",
    "Event",
    "Listener",
    "Message",
    "Socket",
    "Subscription",
    "Worker",
];

/// Whether a function with this name is a hook such as `useQuery`, whose result
/// is the answer of a server. The rule is closed, because each other function
/// can return an event: `waitForEvent()`, `queue.receive()`, `useState()`.
fn is_request_hook(name: &str) -> bool {
    let has = |words: &[&str]| words.iter().any(|word| name.contains(word));
    name.strip_prefix("use")
        .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_uppercase()))
        && has(&REQUEST_WORDS)
        && !has(&EVENT_WORDS)
}

fn is_receiver_name(name: &str) -> bool {
    RECEIVER_NAMES
        .iter()
        .any(|receiver| receiver.eq_ignore_ascii_case(name))
}

/// Whether `source` can read `event.data`. The cheap test comes first, because
/// the pass builds a symbol table.
pub(super) fn can_read_event_data(source: &str) -> bool {
    memmem::find_iter(source.as_bytes(), b".data").any(|index| {
        let receiver = source[..index].trim_end_matches(['?', '!']);
        receiver
            .rsplit(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
            .next()
            .is_some_and(is_receiver_name)
    })
}

/// Where a part of a value comes from.
enum Origin {
    /// The result of a request hook, or a primitive value.
    New,
    Name(SymbolId),
    MemberOf(SymbolId),
    /// The result of a method of the object that a name holds.
    MethodOf(SymbolId),
    Unknown,
}

/// A name in the value of a local.
struct ValueRead {
    symbol: Option<SymbolId>,
    start: u32,
    /// Whether the name alone makes the value a possible event.
    is_receiver: bool,
}

/// The names that a declaration or an assignment writes.
struct Local {
    symbols: Vec<SymbolId>,
    origins: Vec<Origin>,
    reads: Vec<ValueRead>,
}

/// What an imported type is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ImportedType {
    MessageEvent,
    /// A type of a package, by its own name.
    Package,
    /// A file of the project can give the type another name.
    Project,
}

#[derive(Default)]
pub(super) struct MessageNames {
    locals: Vec<Local>,
    imported_types: FxHashMap<SymbolId, ImportedType>,
    /// The names whose type is not a message event.
    other_types: FxHashSet<SymbolId>,
    parameters: FxHashSet<SymbolId>,
    /// The names whose property `data` the file writes.
    written: FxHashSet<SymbolId>,
}

/// What the type of a name says about it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TypeProof {
    MessageEvent,
    Other,
    Unknown,
}

impl SourceFlow<'_> {
    pub(super) fn record_imported_types(&mut self, import: &ImportDeclaration<'_>) {
        let path = import.source.value.as_str().unwrap_or_default();
        let is_package = path.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '@')
            && !path.starts_with("@/");
        let origin = if is_package {
            ImportedType::Package
        } else {
            ImportedType::Project
        };
        for specifier in import.specifiers.iter().flatten() {
            let is_event = matches!(specifier, ImportDeclarationSpecifier::ImportSpecifier(named)
                if MESSAGE_EVENT_TYPES.contains(&named.imported.name().as_str()));
            let imported = if is_event {
                ImportedType::MessageEvent
            } else {
                origin
            };
            if let Some(symbol) = specifier.local().symbol_id.get() {
                self.names.imported_types.insert(symbol, imported);
            }
        }
    }

    pub(super) fn record_name_type(&mut self, id: &BindingIdentifier<'_>, ty: &TSType<'_>) {
        if self.type_proof(ty) == TypeProof::Other
            && let Some(symbol) = id.symbol_id.get()
        {
            self.names.other_types.insert(symbol);
        }
    }

    pub(super) fn record_parameter(&mut self, pattern: &BindingPattern<'_>) {
        if self.reads_event_data {
            let ids = pattern.get_binding_identifiers();
            let symbols = ids.into_iter().filter_map(|id| id.symbol_id.get());
            self.names.parameters.extend(symbols);
        }
    }

    pub(super) fn is_message_event_type(&self, ty: &TSType<'_>) -> bool {
        self.type_proof(ty) == TypeProof::MessageEvent
    }

    fn type_proof(&self, ty: &TSType<'_>) -> TypeProof {
        match ty {
            TSType::TSParenthesizedType(inner) => self.type_proof(&inner.type_annotation),
            TSType::TSUnionType(union) => {
                let mut proofs = union.types.iter().map(|ty| self.type_proof(ty));
                strongest(&mut proofs, TypeProof::Unknown)
            }
            // Each part of an intersection holds, so one proof is enough.
            TSType::TSIntersectionType(both) => {
                let mut proofs = both.types.iter().map(|ty| self.type_proof(ty));
                strongest(&mut proofs, TypeProof::Other)
            }
            TSType::TSStringKeyword(_)
            | TSType::TSNumberKeyword(_)
            | TSType::TSBooleanKeyword(_)
            | TSType::TSNullKeyword(_)
            | TSType::TSUndefinedKeyword(_)
            | TSType::TSVoidKeyword(_)
            | TSType::TSLiteralType(_)
            | TSType::TSArrayType(_)
            | TSType::TSTupleType(_)
            | TSType::TSFunctionType(_) => TypeProof::Other,
            TSType::TSTypeReference(reference) => self.reference_proof(ty, reference),
            _ => TypeProof::Unknown,
        }
    }

    fn reference_proof(&self, ty: &TSType<'_>, reference: &TSTypeReference<'_>) -> TypeProof {
        let Some(last) = type_reference_last_name(ty) else {
            return TypeProof::Unknown;
        };
        let mut root = &reference.type_name;
        while let TSTypeName::QualifiedName(qualified) = root {
            root = &qualified.left;
        }
        let TSTypeName::IdentifierReference(root) = root else {
            return TypeProof::Unknown;
        };
        let symbol = self.symbol(root);
        let imported = symbol.and_then(|symbol| self.names.imported_types.get(&symbol));
        if MESSAGE_EVENT_TYPES.contains(&last) || imported == Some(&ImportedType::MessageEvent) {
            return TypeProof::MessageEvent;
        }
        // `Stripe.Event`, `React.MouseEvent`, `MouseEvent`. A package type such
        // as `Message` can be the message event of a socket library.
        let is_other = match imported {
            Some(ImportedType::Package) => !last.contains("Message"),
            Some(_) => false,
            None => symbol.is_none() && OTHER_EVENT_TYPES.contains(&last),
        };
        // `Readonly<T>` and `Ref<MessageEvent>` hold their type argument.
        let arguments = reference
            .type_arguments
            .iter()
            .flat_map(|args| &args.params);
        if is_other
            && arguments
                .into_iter()
                .all(|argument| self.type_proof(argument) == TypeProof::Other)
        {
            TypeProof::Other
        } else {
            TypeProof::Unknown
        }
    }

    /// Record the origins of the names that `pattern` takes from `init`.
    pub(super) fn record_local(&mut self, pattern: &BindingPattern<'_>, init: &Expression<'_>) {
        if !self.reads_event_data {
            return;
        }
        let ids = pattern.get_binding_identifiers();
        let symbols = ids.into_iter().filter_map(|id| id.symbol_id.get());
        self.names.locals.push(Local {
            symbols: symbols.collect(),
            origins: self.origins(init),
            reads: self.value_reads(init),
        });
    }

    /// Record a write to a name or to its property `data`.
    pub(super) fn record_write(&mut self, target: &AssignmentTarget<'_>, value: &Expression<'_>) {
        if !self.reads_event_data {
            return;
        }
        if let AssignmentTarget::AssignmentTargetIdentifier(id) = target {
            self.names.locals.push(Local {
                symbols: self.symbol(id).into_iter().collect(),
                origins: vec![Origin::Unknown],
                reads: self.value_reads(value),
            });
        } else if let Some(member) = target.as_member_expression()
            && member_name(member).is_none_or(|name| name == MESSAGE_DATA.name)
        {
            let object = self.name_symbol(member.object());
            self.names.written.extend(object);
        }
    }

    /// Record the target of `Object.assign(<name>, ...)`.
    pub(super) fn record_assign_call(&mut self, call: &CallExpression<'_>) {
        if self.reads_event_data
            && let ReadShape::Member(member) = read_shape(&call.callee)
            && member_name(member).is_some_and(|name| name == "assign")
            && let Some(target) = call.arguments.first().and_then(Argument::as_expression)
        {
            let target = self.name_symbol(target);
            self.names.written.extend(target);
        }
    }

    fn value_reads(&self, value: &Expression<'_>) -> Vec<ValueRead> {
        let mut reads = Vec::new();
        collect_idents_into(value, &mut |ident| {
            reads.push(ValueRead {
                symbol: self.symbol(ident),
                start: ident.span.start,
                is_receiver: is_receiver_name(&ident.name),
            });
        });
        reads
    }

    fn origins(&self, init: &Expression<'_>) -> Vec<Origin> {
        let mut out = Vec::new();
        let mut pending = vec![(init, false)];
        while let Some((expr, is_member)) = pending.pop() {
            crate::cost::walk_step();
            let value = match read_shape(expr) {
                ReadShape::Member(member) => {
                    pending.push((member.object(), true));
                    continue;
                }
                ReadShape::Call(call) => {
                    out.push(self.call_origin(call));
                    continue;
                }
                ReadShape::Other(value) => value,
            };
            out.push(match value {
                Expression::AwaitExpression(awaited) => {
                    pending.push((&awaited.argument, is_member));
                    continue;
                }
                Expression::ConditionalExpression(conditional) => {
                    pending.push((&conditional.consequent, is_member));
                    pending.push((&conditional.alternate, is_member));
                    continue;
                }
                Expression::LogicalExpression(logical) => {
                    pending.push((&logical.left, is_member));
                    pending.push((&logical.right, is_member));
                    continue;
                }
                Expression::Identifier(ident) => match self.symbol(ident) {
                    Some(symbol) if is_member => Origin::MemberOf(symbol),
                    Some(symbol) => Origin::Name(symbol),
                    None => Origin::Unknown,
                },
                Expression::TemplateLiteral(_)
                | Expression::StringLiteral(_)
                | Expression::NumericLiteral(_)
                | Expression::BooleanLiteral(_)
                | Expression::NullLiteral(_)
                | Expression::BinaryExpression(_) => Origin::New,
                _ => Origin::Unknown,
            });
        }
        out
    }

    /// The origin of a call result. Only a request hook of another file is
    /// proof.
    fn call_origin(&self, call: &CallExpression<'_>) -> Origin {
        let member = match read_shape(&call.callee) {
            ReadShape::Member(member) => Some(member),
            _ => None,
        };
        let name = match member {
            Some(member) => member_name(member),
            None => read_name(&call.callee).map(|name| name.name.as_str().into()),
        };
        let mut arguments = call.arguments.iter().filter_map(Argument::as_expression);
        if !name.is_some_and(|name| is_request_hook(&name))
            || arguments.any(message_events::is_event_name)
        {
            return Origin::Unknown;
        }
        let mut root = &call.callee;
        let root = loop {
            crate::cost::walk_step();
            root = match read_shape(root) {
                ReadShape::Member(member) => member.object(),
                ReadShape::Call(call) => &call.callee,
                ReadShape::Other(value) => break value,
            };
        };
        let Expression::Identifier(root) = root else {
            return Origin::Unknown;
        };
        let local = self
            .symbol(root)
            .filter(|symbol| !self.scoping.symbol_flags(*symbol).is_import());
        match local {
            None => Origin::New,
            Some(_) if member.is_none() => Origin::Unknown,
            Some(symbol) => Origin::MethodOf(symbol),
        }
    }

    /// Record the reads of `<name>.data` whose name holds no message event.
    pub(super) fn disprove_names(&mut self, found: &Resolution) {
        let locals = std::mem::take(&mut self.names.locals);
        let from_event = self.names_from_events(&locals, found);
        let mut new = FxHashSet::default();
        for local in &locals {
            let is_new = local.origins.iter().all(|origin| match origin {
                Origin::New => true,
                Origin::Name(symbol) => self.is_other(*symbol, &new),
                Origin::MemberOf(symbol) => new.contains(symbol),
                Origin::MethodOf(symbol) => !self.holds_object_of_file(*symbol),
                Origin::Unknown => false,
            });
            if is_new {
                new.extend(local.symbols.iter().copied().filter(|symbol| {
                    !from_event.contains(symbol) && !self.scoping.symbol_is_mutated(*symbol)
                }));
            }
        }
        let mut other = Vec::new();
        let mut kept = Vec::new();
        for read in &self.property_reads {
            if read.property != MESSAGE_DATA || !is_receiver_name(&read.name) {
                continue;
            }
            let is_other = read.object.is_some_and(|symbol| {
                !found.objects.contains_key(&symbol) && self.is_other(symbol, &new)
            });
            if is_other {
                other.push((read.root, read.name.clone()));
            } else {
                kept.push(read.name.clone());
            }
        }
        self.reads.record_other_names(other, kept);
    }

    /// The names whose value can hold an event of the file or its payload. In a
    /// file with a listener, a parameter can hold the payload too.
    fn names_from_events(&self, locals: &[Local], found: &Resolution) -> FxHashSet<SymbolId> {
        let has_listener = !found.objects.is_empty() || !found.data.is_empty();
        let mut readers: FxHashMap<SymbolId, Vec<usize>> = FxHashMap::default();
        let mut pending = Vec::new();
        for (index, local) in locals.iter().enumerate() {
            let can_hold_event = local.reads.iter().any(|read| {
                let Some(symbol) = read.symbol else {
                    return read.is_receiver;
                };
                self.reads.is_source(read.start)
                    || found.objects.contains_key(&symbol)
                    || (self.names.parameters.contains(&symbol)
                        && (has_listener || read.is_receiver)
                        && !self.names.other_types.contains(&symbol))
            });
            if can_hold_event {
                pending.push(index);
            }
            for symbol in local.reads.iter().filter_map(|read| read.symbol) {
                readers.entry(symbol).or_default().push(index);
            }
        }
        let mut from_event = FxHashSet::default();
        while let Some(index) = pending.pop() {
            crate::cost::walk_step();
            for symbol in &locals[index].symbols {
                if from_event.insert(*symbol) {
                    pending.extend(readers.get(symbol).into_iter().flatten().copied());
                }
            }
        }
        from_event
    }

    /// Whether `symbol` holds an object literal or a class, whose methods are
    /// functions of the file.
    fn holds_object_of_file(&self, symbol: SymbolId) -> bool {
        let mut pending = vec![symbol];
        let mut visited = FxHashSet::default();
        while let Some(symbol) = pending.pop() {
            crate::cost::walk_step();
            if !visited.insert(symbol) {
                continue;
            }
            let values = self.definitions.get(&Place::Symbol(symbol));
            for bound in values.into_iter().flatten() {
                match &bound.value {
                    Value::Object(_) => return true,
                    Value::Place(Place::Symbol(next)) => pending.push(*next),
                    _ => {}
                }
            }
        }
        false
    }

    /// Whether the declaration of `symbol` shows another value than a message
    /// event. `new` has the locals with a new value.
    fn is_other(&self, symbol: SymbolId, new: &FxHashSet<SymbolId>) -> bool {
        let flags = self.scoping.symbol_flags(symbol);
        !self.names.written.contains(&symbol)
            && (self.names.other_types.contains(&symbol)
                || new.contains(&symbol)
                || flags.is_function()
                || flags.is_class()
                || flags.is_catch_variable())
    }
}

/// The proof of a type with several parts. A message event in one part wins,
/// and then `next`.
fn strongest(proofs: &mut dyn Iterator<Item = TypeProof>, next: TypeProof) -> TypeProof {
    let mut result = None;
    for proof in proofs {
        if proof == TypeProof::MessageEvent {
            return proof;
        }
        if result.is_none() || proof == next {
            result = Some(proof);
        }
    }
    result.unwrap_or(TypeProof::Unknown)
}
