//! Owner and group annotations, and audit flags, for the CodeClimate findings
//! of a saved report.

use std::path::Path;

use fallow_output::{
    CodeClimateAnnotationField, CodeClimateFinding, annotate_codeclimate_findings,
};
use fallow_types::duplication::DuplicationReport;

use super::super::github_annotations::EnvelopeKind;
use super::super::grouping::{self, OwnershipResolver};

pub(super) fn annotate_dead_code_owner(
    cc_rows: &mut [CodeClimateFinding],
    resolver: Option<&OwnershipResolver>,
) {
    let Some(resolver) = resolver else {
        return;
    };
    annotate_codeclimate_findings(cc_rows, CodeClimateAnnotationField::Owner, |path| {
        grouping::resolve_owner(Path::new(path), Path::new(""), resolver)
    });
}

pub(super) fn annotate_health_groups(
    cc_rows: &mut [CodeClimateFinding],
    resolver: Option<&OwnershipResolver>,
) {
    let Some(resolver) = resolver else {
        return;
    };
    annotate_codeclimate_findings(cc_rows, CodeClimateAnnotationField::Group, |path| {
        grouping::resolve_owner(Path::new(path), Path::new(""), resolver)
    });
}

pub(super) fn annotate_duplication_groups(
    cc_rows: &mut [CodeClimateFinding],
    report: &DuplicationReport,
    root: &Path,
    resolver: Option<&OwnershipResolver>,
) {
    let Some(resolver) = resolver else {
        return;
    };
    // The CodeClimate builder emits one finding per instance in clone group order.
    let mut cc_rows = cc_rows.iter_mut();
    for group in &report.clone_groups {
        let owner = super::super::duplication_grouping::largest_owner(group, root, resolver);
        for cc_row in cc_rows.by_ref().take(group.instances.len()) {
            cc_row.group = Some(owner.clone());
        }
    }
}

pub(super) fn annotate_saved_fallback_grouping(
    cc_rows: &mut [CodeClimateFinding],
    kind: EnvelopeKind,
    resolver: Option<&OwnershipResolver>,
) {
    match kind {
        EnvelopeKind::Health | EnvelopeKind::Duplication => {
            annotate_health_groups(cc_rows, resolver);
        }
        _ => annotate_dead_code_owner(cc_rows, resolver),
    }
}

/// The audit flag of each saved clone group, in report order. The typed
/// clone group has no `introduced` field, so the flags come from the JSON.
/// `None` when a group has no flag: the section is not from an audit with a
/// base snapshot.
pub(super) fn saved_clone_group_flags(
    envelope: &serde_json::Value,
    pointer: &str,
) -> Option<Vec<bool>> {
    envelope
        .pointer(pointer)?
        .get("clone_groups")?
        .as_array()?
        .iter()
        .map(|group| group.get("introduced")?.as_bool())
        .collect()
}

/// The v4 clone id of each saved clone group, in report order.
///
/// Returns `None` when any group has no `fingerprint`, uses a non-v4 format, or
/// duplicates another group's id, so the caller computes ids from the report
/// instead.
pub(super) fn saved_clone_fingerprints(
    envelope: &serde_json::Value,
    pointer: &str,
) -> Option<Vec<String>> {
    let groups = envelope.pointer(pointer)?.get("clone_groups")?.as_array()?;
    let mut seen =
        rustc_hash::FxHashSet::with_capacity_and_hasher(groups.len(), rustc_hash::FxBuildHasher);
    let mut fingerprints = Vec::with_capacity(groups.len());
    for group in groups {
        let fingerprint = group.get("fingerprint")?.as_str()?;
        if !fallow_config::is_valid_ignored_clone_key(&format!("{fingerprint}:2"))
            || !seen.insert(fingerprint)
        {
            return None;
        }
        fingerprints.push(fingerprint.to_owned());
    }
    Some(fingerprints)
}

/// Annotate the dead-code findings of a saved section: the audit flag of each
/// stale suppression, then the owner group.
pub(super) fn annotate_saved_dead_code(
    cc_rows: &mut [CodeClimateFinding],
    envelope: &serde_json::Value,
    pointer: &str,
    resolver: Option<&OwnershipResolver>,
) {
    if let Some(introduced) = saved_stale_suppression_flags(envelope, pointer) {
        fallow_engine::audit::audit_keys::set_stale_suppression_audit_attribution(
            cc_rows, introduced,
        );
    }
    annotate_dead_code_owner(cc_rows, resolver);
}

/// The audit flag of each saved stale suppression, in report order. The
/// typed stale suppression has no `introduced` field, so the flags come from
/// the JSON. `None` when a suppression has no flag: the section is not from
/// an audit with a base snapshot.
fn saved_stale_suppression_flags(envelope: &serde_json::Value, pointer: &str) -> Option<Vec<bool>> {
    envelope
        .pointer(pointer)?
        .get("stale_suppressions")?
        .as_array()?
        .iter()
        .map(|suppression| suppression.get("introduced")?.as_bool())
        .collect()
}
