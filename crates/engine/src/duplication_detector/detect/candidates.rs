//! Store the occurrences of all candidates in one buffer.

use std::cmp::Reverse;

use super::concatenation::SuffixIndex;
use super::extraction::RawGroup;

/// The occurrences of one group fit in the text index. The total number
/// across nested groups can exceed the text length, so `start` uses `usize`.
struct Candidate<I> {
    start: usize,
    count: I,
    length: I,
}

pub(super) struct Candidates<I> {
    groups: Vec<Candidate<I>>,
    instances: Vec<(I, I)>,
}

impl<I: SuffixIndex> Candidates<I> {
    pub(super) const fn new() -> Self {
        Self {
            groups: Vec::new(),
            instances: Vec::new(),
        }
    }

    pub(super) fn len(&self) -> usize {
        self.groups.len()
    }

    pub(super) fn push(&mut self, length: usize, instances: &[(usize, usize)]) {
        debug_assert!(instances.windows(2).all(|pair| pair[0] <= pair[1]));
        self.groups.push(Candidate {
            start: self.instances.len(),
            count: I::from_usize(instances.len()),
            length: I::from_usize(length),
        });
        self.instances.extend(
            instances
                .iter()
                .map(|&(file, offset)| (I::from_usize(file), I::from_usize(offset))),
        );
    }

    pub(super) fn trim(
        &mut self,
        min_tokens: usize,
        leading: impl Fn(usize, usize, usize) -> usize,
    ) {
        self.groups.retain_mut(|group| {
            let (file, offset) = self.instances[group.start];
            let length = group.length.as_usize();
            let skip = leading(file.as_usize(), offset.as_usize(), length);
            if skip == 0 {
                return true;
            }
            if length - skip < min_tokens {
                return false;
            }
            group.length = I::from_usize(length - skip);
            for (_, offset) in &mut self.instances[group.start..][..group.count.as_usize()] {
                *offset = I::from_usize(offset.as_usize() + skip);
            }
            true
        });
    }

    /// The start in the slab also records the original order of the groups.
    pub(super) fn sort_by_length(&mut self) {
        self.groups
            .sort_unstable_by_key(|g| (Reverse(g.length), g.start));
    }

    /// Instances are in file and offset order. The first is the minimum.
    pub(super) fn sort_for_coverage(&mut self) {
        self.groups.sort_unstable_by_key(|g| {
            (
                Reverse(g.length),
                Reverse(g.count),
                self.instances[g.start],
                g.start,
            )
        });
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = GroupRef<'_, I>> {
        self.groups.iter().map(|group| GroupRef {
            start: group.start,
            length: group.length.as_usize(),
            instances: &self.instances[group.start..][..group.count.as_usize()],
        })
    }

    #[cfg(test)]
    pub(super) fn to_groups(&self) -> Vec<RawGroup> {
        self.iter().map(|group| group.materialize()).collect()
    }
}

#[cfg(test)]
impl<I: SuffixIndex> From<Vec<RawGroup>> for Candidates<I> {
    fn from(groups: Vec<RawGroup>) -> Self {
        let mut candidates = Self::new();
        for group in groups {
            candidates.push(group.length, &group.instances);
        }
        candidates
    }
}

pub(super) struct GroupRef<'a, I> {
    pub(super) start: usize,
    pub(super) length: usize,
    instances: &'a [(I, I)],
}

impl<I: SuffixIndex> GroupRef<'_, I> {
    pub(super) fn instances(&self) -> impl Iterator<Item = (usize, usize)> {
        self.instances
            .iter()
            .map(|&(file, offset)| (file.as_usize(), offset.as_usize()))
    }

    pub(super) fn materialize(&self) -> RawGroup {
        RawGroup {
            instances: self.instances().collect(),
            length: self.length,
        }
    }
}
