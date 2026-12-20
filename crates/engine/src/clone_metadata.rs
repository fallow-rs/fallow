//! Clone fingerprints and names for report builders.

use fallow_output::duplication_output::{
    AttributedInstance, CloneFamilyFinding, CloneGroupFinding, CloneInputs, CloneMetadata,
};
use fallow_types::duplication::{CloneFamily, CloneGroup, CloneInstance};
use rayon::prelude::*;

use crate::duplication::{CloneFingerprintSet, dominant_identifier};

/// The engine supplies report fingerprints and names before the formatter removes fragments.
#[derive(Clone, Debug)]
pub struct EngineCloneMetadata;

impl CloneInputs for EngineCloneMetadata {
    type Group = CloneGroup;
    type Instance = AttributedInstance;
}

impl CloneMetadata for EngineCloneMetadata {
    type Fingerprints = CloneFingerprintSet;

    fn fingerprints(groups: &[CloneGroup]) -> (Self::Fingerprints, Vec<String>) {
        CloneFingerprintSet::from_groups_with_ordered(groups)
    }

    fn fingerprint_for_parts(
        set: &Self::Fingerprints,
        instances: &[CloneInstance],
        token_count: usize,
        line_count: usize,
    ) -> String {
        set.fingerprint_for_parts(instances, token_count, line_count)
    }

    fn dominant_identifier(group: &CloneGroup) -> Option<String> {
        dominant_identifier(group)
    }

    fn map_groups(
        groups: &[CloneGroup],
        ordered: Vec<String>,
        build: impl Fn(&CloneGroup, String) -> CloneGroupFinding<Self> + Sync + Send,
    ) -> Vec<CloneGroupFinding<Self>> {
        groups
            .par_iter()
            .zip(ordered)
            .map(|(group, key)| build(group, key))
            .collect()
    }

    fn map_families(
        families: &[CloneFamily],
        build: impl Fn(&CloneFamily) -> CloneFamilyFinding<Self> + Sync + Send,
    ) -> Vec<CloneFamilyFinding<Self>> {
        families.par_iter().map(build).collect()
    }
}

#[cfg(test)]
#[path = "clone_metadata_tests.rs"]
mod tests;
