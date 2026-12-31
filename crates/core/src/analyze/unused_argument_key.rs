//! Find keys that callers set in an object argument and that the function
//! never reads.
//!
//! The rule needs each caller, so a function with a hidden caller gives no
//! finding. One argument that is not a closed object literal can hold any key,
//! so it leaves the parameter out.

use fallow_types::extract::{
    ArgAt, ArgFact, FunctionContract, KeyArg, LiteralValue, ObjectReads, ParamFact,
};
use fallow_types::suppress::Rule;
use rustc_hash::FxHashMap;

use super::{Call, FnId, Gate, byte_offset_to_line_col, facts};
use crate::results::{
    ArgumentField, MAX_INSPECTED_CALL_SITES, UnusedArgumentKey, UnusedArgumentKeyFinding,
};
use crate::suppress::SuppressionContext;

/// The properties that pass one unread key.
struct UnreadKey<'a> {
    /// Start byte of the reported position in the file of the function.
    anchor: u32,
    fields: Vec<(Call<'a>, u32)>,
}

impl Gate<'_> {
    pub(super) fn unused_argument_keys(
        &self,
        suppressions: &SuppressionContext<'_>,
    ) -> Vec<UnusedArgumentKeyFinding> {
        let mut findings = Vec::new();
        let mut typed = None;
        for module in self.input.modules {
            let file = module.file_id;
            let is_reachable = self
                .input
                .graph
                .module(file)
                .is_some_and(|node| node.is_runtime_reachable());
            let Some(facts) = facts(module).filter(|_| is_reachable) else {
                continue;
            };
            for (index, contract) in (0..).zip(&facts.declarations) {
                let id = (file, index);
                if self.blocked.contains_key(&id) {
                    continue;
                }
                let calls = self.calls.get(&id).map_or(&[][..], Vec::as_slice);
                for (index, param) in (0..).zip(&contract.params) {
                    let unread = unread_keys(param, index, calls);
                    // A `typeof` type of the function can name each key.
                    if unread.is_empty()
                        || typed
                            .get_or_insert_with(|| self.typed_results())
                            .contains(&id)
                    {
                        continue;
                    }
                    findings.extend(unread.into_iter().filter_map(|(name, unread)| {
                        self.argument_finding(
                            (id, contract, param, index),
                            (name, unread),
                            calls.len(),
                            suppressions,
                        )
                    }));
                }
            }
        }
        findings
    }

    /// The finding for one key, unless only test files pass the key or a
    /// suppression covers it.
    fn argument_finding(
        &self,
        ((file, _), contract, param, parameter_index): (FnId, &FunctionContract, &ParamFact, u32),
        (name, unread): (&str, UnreadKey<'_>),
        call_count: usize,
        suppressions: &SuppressionContext<'_>,
    ) -> Option<UnusedArgumentKeyFinding> {
        let graph = self.input.graph;
        let is_shipped = |call: Call<'_>| {
            graph
                .module(call.file)
                .is_some_and(|node| !self.is_test_file(&node.path))
        };
        if !unread.fields.iter().any(|(call, _)| is_shipped(*call)) {
            return None;
        }
        let offsets = self.input.line_offsets_by_file;
        let (line, col) = byte_offset_to_line_col(offsets, file, unread.anchor);
        let is_suppressed = [param.span_start, contract.span_start]
            .into_iter()
            .map(|start| byte_offset_to_line_col(offsets, file, start).0)
            .chain([line])
            .any(|line| suppressions.is_suppressed(file, line, Rule::UnusedArgumentKey));
        if is_suppressed {
            return None;
        }
        let argument_field_count = u32::try_from(unread.fields.len()).unwrap_or(u32::MAX);
        let mut argument_fields: Vec<ArgumentField> = unread
            .fields
            .into_iter()
            .filter_map(|(call, start)| {
                let (line, col) = byte_offset_to_line_col(offsets, call.file, start);
                Some(ArgumentField {
                    path: graph.module(call.file)?.path.clone(),
                    line,
                    col,
                })
            })
            .collect();
        argument_fields.sort_by(|a, b| (&a.path, a.line, a.col).cmp(&(&b.path, b.line, b.col)));
        argument_fields.truncate(MAX_INSPECTED_CALL_SITES);
        Some(UnusedArgumentKeyFinding::with_actions(UnusedArgumentKey {
            path: graph.module(file)?.path.clone(),
            function_name: contract.binding_name.to_string(),
            parameter_name: param.name.as_deref().map(str::to_owned),
            parameter_index,
            key_name: name.to_owned(),
            line,
            col,
            call_site_count: u32::try_from(call_count).unwrap_or(u32::MAX),
            argument_field_count,
            argument_fields,
        }))
    }
}

/// The keys that a call passes for the parameter at `index` and that the
/// function never reads. Empty when a call can pass a key that the facts do
/// not hold.
fn unread_keys<'a>(
    param: &'a ParamFact,
    index: u32,
    calls: &[Call<'a>],
) -> Vec<(&'a str, UnreadKey<'a>)> {
    let Some(reads) = &param.object_reads else {
        return Vec::new();
    };
    let mut unread: FxHashMap<&str, UnreadKey<'a>> = FxHashMap::default();
    for call in calls {
        let Some(keys) = passed_keys(*call, index) else {
            return Vec::new();
        };
        for key in keys {
            let Some(anchor) = unread_anchor(reads, param, &key.key) else {
                continue;
            };
            // The type of an assertion on the object can require any key.
            let Some(start) = key.span_start else {
                return Vec::new();
            };
            unread
                .entry(&key.key)
                .or_insert_with(|| UnreadKey {
                    anchor,
                    fields: Vec::new(),
                })
                .fields
                .push((*call, start));
        }
    }
    let mut unread: Vec<_> = unread.into_iter().collect();
    unread.sort_unstable_by_key(|(name, key)| (key.anchor, *name));
    unread
}

/// The keys of the object literal that the call passes. `None` when the
/// argument is another value.
fn passed_keys(call: Call<'_>, index: u32) -> Option<&[KeyArg]> {
    match call.site.arg_at(index) {
        ArgAt::Omitted
        | ArgAt::Fact(ArgFact::Literal(LiteralValue::Undefined | LiteralValue::Null)) => Some(&[]),
        ArgAt::Fact(ArgFact::Object(keys)) => Some(keys),
        ArgAt::Fact(_) | ArgAt::Unknown => None,
    }
}

/// Where the rule reports `key`, or `None` when the function reads the key or
/// the parameter type does not declare it.
fn unread_anchor(reads: &ObjectReads, param: &ParamFact, key: &str) -> Option<u32> {
    match reads {
        ObjectReads::UnreadDeclared(keys) => keys
            .iter()
            .find(|declared| *declared.name == *key)
            .map(|declared| declared.span_start),
        ObjectReads::Untyped(names) => names
            .iter()
            .all(|name| **name != *key)
            .then_some(param.span_start),
    }
}
