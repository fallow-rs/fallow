//! The values that a program gives to its names, by position.
//!
//! A write in its own statement is active from its end to the end of its
//! statement list: each read there comes after it. A write in a condition or in
//! a nested expression can be skipped at run time, so this table omits it.

use oxc_semantic::{Scoping, SymbolId};
use oxc_span::Span;
use rustc_hash::FxHashMap;

/// The most aliases between a callback name and its function.
const MAX_ALIASES: usize = 8;
/// The most writes that one lookup tests, and the most reads that it returns.
/// Without a limit, generated code can make the lookups quadratic.
const MAX_TESTED_WRITES: usize = 32;
const MAX_TESTED_READS: usize = 256;

/// What a write changes.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Target {
    Name(SymbolId),
    /// The `input` property of the object that a name holds.
    Input(SymbolId),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Value {
    /// The start of a function.
    Function(u32),
    /// The value of another name at a position.
    Name(SymbolId, u32),
    /// An object literal that shows each of its properties.
    Object,
    Unknown,
}

/// A name that an expression reads.
#[derive(Clone, Copy)]
pub(super) struct Read {
    pub(super) symbol: SymbolId,
    /// `false` when the expression reads only another property of the name.
    pub(super) can_read_input: bool,
}

#[derive(Clone, Copy)]
pub(super) struct Write {
    /// The code that sees this value.
    pub(super) active: Span,
    pub(super) value: Value,
    pub(super) reads: ReadRange,
}

/// The reads of one written value, as a range of all reads.
#[derive(Clone, Copy)]
pub(super) struct ReadRange {
    start: usize,
    end: usize,
}

pub(super) enum Reads<'w> {
    Known(&'w [Read]),
    TooMany,
}

#[derive(Default)]
pub(super) struct Writes {
    /// The writes of each target, in the order of `active.start`.
    by_target: FxHashMap<Target, Vec<Write>>,
    /// The function declarations of each name.
    hoisted: FxHashMap<SymbolId, Vec<u32>>,
    reads: Vec<Read>,
}

impl Writes {
    pub(super) fn push(&mut self, target: Target, write: Write) {
        self.by_target.entry(target).or_default().push(write);
    }

    pub(super) fn push_hoisted(&mut self, symbol: SymbolId, function: u32) {
        self.hoisted.entry(symbol).or_default().push(function);
    }

    pub(super) fn push_read(&mut self, symbol: SymbolId, can_read_input: bool) {
        self.reads.push(Read {
            symbol,
            can_read_input,
        });
    }

    pub(super) fn read_count(&self) -> usize {
        self.reads.len()
    }

    pub(super) fn reads_since(&self, start: usize) -> ReadRange {
        ReadRange {
            start,
            end: self.reads.len(),
        }
    }

    pub(super) fn reads_of(&self, write: &Write) -> Reads<'_> {
        let reads = &self.reads[write.reads.start..write.reads.end];
        if reads.len() > MAX_TESTED_READS {
            Reads::TooMany
        } else {
            Reads::Known(reads)
        }
    }

    fn of(&self, target: Target) -> &[Write] {
        self.by_target.get(&target).map_or(&[], Vec::as_slice)
    }

    /// Whether the program declares one value for `symbol`.
    pub(super) fn has_one_value(&self, symbol: SymbolId) -> bool {
        let functions = self.hoisted.get(&symbol).map_or(0, Vec::len);
        functions + self.of(Target::Name(symbol)).len() == 1
    }

    /// The last write that each path to `position` runs. The value can still
    /// change in a condition after that write.
    pub(super) fn last_before(&self, target: Target, position: u32) -> Option<&Write> {
        let writes = self.of(target);
        let started = writes.partition_point(|write| write.active.start <= position);
        writes[..started]
            .iter()
            .rev()
            .take(MAX_TESTED_WRITES)
            .find(|write| {
                crate::cost::walk_step();
                position <= write.active.end
            })
    }

    /// The value of `symbol` at `position`.
    pub(super) fn value_at(&self, scoping: &Scoping, symbol: SymbolId, position: u32) -> Value {
        let hoisted = || {
            self.hoisted
                .get(&symbol)
                .and_then(|functions| functions.last())
                .map_or(Value::Unknown, |start| Value::Function(*start))
        };
        // A function can run after a later declaration gives the name its only
        // value, so the position does not matter.
        if self.has_one_value(symbol) && !scoping.symbol_is_mutated(symbol) {
            return self
                .of(Target::Name(symbol))
                .first()
                .map_or_else(hoisted, |write| write.value);
        }
        self.last_before(Target::Name(symbol), position)
            .map_or_else(hoisted, |write| write.value)
    }

    /// The start of the function that `value` is.
    pub(super) fn function_of(&self, scoping: &Scoping, value: Value) -> Option<u32> {
        let mut value = value;
        for _ in 0..=MAX_ALIASES {
            value = match value {
                Value::Function(start) => return Some(start),
                Value::Name(symbol, position) => self.value_at(scoping, symbol, position),
                Value::Object | Value::Unknown => return None,
            };
        }
        None
    }
}
