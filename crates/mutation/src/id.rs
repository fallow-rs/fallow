//! Epoch 2 assigns IDs in source order before any selection or emission.

use oxc_ast::ast::Program;
use oxc_span::Span;
use rustc_hash::FxHashMap;
use xxhash_rust::xxh3::xxh3_64;

use crate::collect::{Collected, Edit, EditPart};
use crate::fingerprint::{AnchorFingerprint, Erase, TokenIndex};
use crate::owner::{MemberKind, OwnerPath, OwnerSegment};
use crate::{MutantId, MutationError, Operator};

/// The version of the rules that produce a mutant ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdEpoch(pub u32);

impl IdEpoch {
    /// The epoch of documents that have no `id_epoch` field.
    pub const LEGACY: Self = Self(1);
    /// The epoch of IDs that this build produces.
    pub const CURRENT: Self = Self(2);
}

struct TokenRange {
    first: u32,
    len: u32,
}

struct IdPreimage<'a> {
    path: &'a str,
    owner: &'a OwnerPath,
    anchor: AnchorFingerprint,
    position: TokenRange,
    operator: Operator,
    edit: &'a Edit,
    occurrence: u32,
}

fn push_text(buffer: &mut Vec<u8>, text: &str) {
    buffer.extend_from_slice(&(text.len() as u64).to_le_bytes());
    buffer.extend_from_slice(text.as_bytes());
}

impl IdPreimage<'_> {
    fn prefix(&self, bytes: &mut Vec<u8>) {
        bytes.clear();
        bytes.extend_from_slice(b"fallow-mutant/2\0");
        push_text(bytes, self.path);
        bytes.extend_from_slice(&(self.owner.0.len() as u64).to_le_bytes());
        for segment in &self.owner.0 {
            match segment {
                OwnerSegment::Binding(name) => {
                    bytes.push(0);
                    push_text(bytes, name);
                }
                OwnerSegment::Member {
                    name,
                    kind,
                    is_static,
                } => {
                    let tag = match kind {
                        MemberKind::Method => 0,
                        MemberKind::Getter => 1,
                        MemberKind::Setter => 2,
                        MemberKind::Field => 3,
                    };
                    bytes.extend_from_slice(&[1, tag, u8::from(*is_static)]);
                    push_text(bytes, name);
                }
                OwnerSegment::Default => bytes.push(2),
            }
        }
    }

    fn suffix(&self, bytes: &mut Vec<u8>, tokens: &TokenIndex<'_>) {
        bytes.extend_from_slice(&self.anchor.0.to_le_bytes());
        bytes.extend_from_slice(&self.position.first.to_le_bytes());
        bytes.extend_from_slice(&self.position.len.to_le_bytes());
        push_text(bytes, self.operator.as_str());
        bytes.extend_from_slice(&(self.edit.0.len() as u64).to_le_bytes());
        for part in &self.edit.0 {
            match part {
                EditPart::Text(text) => {
                    bytes.push(0);
                    push_text(bytes, text);
                }
                EditPart::Source((start, end)) => {
                    bytes.push(1);
                    let fingerprint = tokens.fingerprint(Span::new(*start, *end));
                    bytes.extend_from_slice(&fingerprint.0.to_le_bytes());
                }
            }
        }
    }

    fn digest(&self, bytes: &mut Vec<u8>) -> u64 {
        bytes.extend_from_slice(&self.occurrence.to_le_bytes());
        xxh3_64(bytes)
    }
}

/// Occurrences compare the complete encoded input. A repeated digest alone
/// must never advance an occurrence counter.
#[derive(Default)]
pub struct IdTable {
    // A long owner name is stored once per file. Equal paths in different
    // script blocks must share a counter despite their local OwnerPathIds.
    prefixes: FxHashMap<Vec<u8>, usize>,
    occurrences: FxHashMap<(usize, Vec<u8>), u32>,
    assigned: FxHashMap<u64, (u32, u32)>,
}

impl IdTable {
    /// Returns one digest per candidate, in the same order as the sites.
    pub fn assign(
        &mut self,
        path: &str,
        offset: u32,
        program: &Program<'_>,
        collected: &Collected,
    ) -> Result<Vec<u64>, MutationError> {
        if collected.sites.is_empty() {
            return Ok(Vec::new());
        }
        let tokens = TokenIndex::new(program, Erase::Trivia);
        let mut anchors = FxHashMap::default();
        let count = collected
            .sites
            .iter()
            .map(|site| site.candidates.len())
            .sum();
        self.occurrences.reserve(count);
        self.assigned.reserve(count);
        let mut ids = Vec::with_capacity(count);
        let mut bytes = Vec::with_capacity(128 + path.len());
        let mut previous = None;
        let mut prefix = 0;
        let mut prefix_len = 0;
        for site in &collected.sites {
            let span = Span::new(site.anchor.0, site.anchor.1);
            let anchor = *anchors
                .entry(site.anchor)
                .or_insert_with(|| tokens.fingerprint(span));
            for candidate in &site.candidates {
                let (start, end) = candidate.region;
                let range = tokens.token_range(span, Span::new(start, end));
                let mut input = IdPreimage {
                    path,
                    owner: collected.owners.path(site.owner),
                    anchor,
                    position: TokenRange {
                        first: range.start as u32,
                        len: range.len() as u32,
                    },
                    operator: candidate.operator,
                    edit: &candidate.edit,
                    occurrence: 0,
                };
                if previous != Some(site.owner) {
                    input.prefix(&mut bytes);
                    let next = self.prefixes.len();
                    prefix = *self.prefixes.entry(bytes.clone()).or_insert(next);
                    prefix_len = bytes.len();
                    previous = Some(site.owner);
                }
                bytes.truncate(prefix_len);
                input.suffix(&mut bytes, &tokens);
                let key = (prefix, bytes[prefix_len..].to_vec());
                let count = self.occurrences.entry(key).or_default();
                input.occurrence = *count;
                *count += 1;
                let hash = input.digest(&mut bytes);
                self.register(hash, (offset + start, offset + end), candidate.operator)?;
                ids.push(hash);
            }
        }
        Ok(ids)
    }

    pub fn register(
        &mut self,
        hash: u64,
        region: (u32, u32),
        operator: Operator,
    ) -> Result<(), MutationError> {
        if let Some(first) = self.assigned.insert(hash, region) {
            return Err(MutationError::IdCollision {
                id: MutantId(format!("{hash:016x}")),
                first,
                second: region,
                operator,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_digest_collision_is_not_another_occurrence() {
        let mut table = IdTable::default();
        assert!(table.register(42, (4, 8), Operator::BooleanLiteral).is_ok());
        assert_eq!(
            table.register(42, (20, 21), Operator::ArithmeticOperator),
            Err(MutationError::IdCollision {
                id: MutantId("000000000000002a".to_owned()),
                first: (4, 8),
                second: (20, 21),
                operator: Operator::ArithmeticOperator,
            })
        );
    }
}
