//! Health anchors share the identity buckets and move rules of saved counts.

use std::collections::BTreeMap;
use std::path::Path;

use fallow_output::{
    AuditAnchor, AuditAnchorSource, AuditBudget, ComplexityViolation, HealthFinding,
};

use super::{
    HealthBaselineData, HealthBaselineMode, HealthFindingCountMap, health_bucket_key,
    moved_identity_bucket_remaps,
};

fn key(finding: &ComplexityViolation, root: &Path) -> String {
    health_bucket_key(finding, root, HealthBaselineMode::Identity)
}

fn measured(finding: &ComplexityViolation) -> AuditAnchor {
    let pair = finding
        .crap
        .zip(finding.coverage_pct)
        .filter(|_| !finding.crap_is_estimated());
    AuditAnchor {
        cyclomatic: finding.cyclomatic,
        cognitive: finding.cognitive,
        lines: finding.line_count,
        crap: pair.map(|(score, _)| score),
        coverage: pair.map(|(_, coverage)| coverage),
    }
}

pub(super) fn collect(
    findings: &[ComplexityViolation],
    root: &Path,
) -> BTreeMap<String, AuditAnchor> {
    let mut anchors = BTreeMap::new();
    for finding in findings {
        let value = measured(finding);
        // Same-named methods share one identity. Each ceiling and the
        // coverage floor must admit every method in that identity.
        anchors
            .entry(key(finding, root))
            .and_modify(|saved: &mut AuditAnchor| {
                saved.cyclomatic = saved.cyclomatic.max(value.cyclomatic);
                saved.cognitive = saved.cognitive.max(value.cognitive);
                saved.lines = saved.lines.max(value.lines);
                if let (Some(score), Some(coverage)) = (value.crap, value.coverage) {
                    saved.crap = Some(saved.crap.map_or(score, |old| old.max(score)));
                    saved.coverage = Some(saved.coverage.map_or(coverage, |old| old.min(coverage)));
                }
            })
            .or_insert(value);
    }
    anchors
}

impl HealthBaselineData {
    pub(crate) fn attach_anchors(
        &self,
        findings: &mut [HealthFinding],
        config: &fallow_config::ResolvedConfig,
    ) {
        if self.anchors.is_empty() {
            return;
        }
        let root = &config.root;
        let current = findings
            .iter()
            .map(|finding| (key(finding, root), BTreeMap::new()))
            .collect();
        let moves = moved_identity_bucket_remaps(&self.identity_finding_counts, &current, root)
            .into_iter()
            .map(|(saved, now)| (now, saved))
            .collect::<BTreeMap<_, _>>();
        for finding in findings {
            let identity = key(finding, root);
            let saved = moves.get(&identity).unwrap_or(&identity);
            if let Some(&anchor) = self.anchors.get(saved) {
                finding.audit_budget = Some(AuditBudget {
                    anchor,
                    anchor_source: AuditAnchorSource::Baseline,
                    tolerance: config.audit.worsened_tolerance.unwrap_or_default(),
                });
            }
        }
    }

    pub(super) fn lower_anchors(
        &mut self,
        findings: &[ComplexityViolation],
        counts: &HealthFindingCountMap,
        root: &Path,
    ) -> bool {
        if self.anchors.is_empty() {
            return false;
        }
        let current = collect(findings, root);
        let moves: BTreeMap<_, _> =
            moved_identity_bucket_remaps(&self.identity_finding_counts, counts, root)
                .into_iter()
                .collect();
        let mut changed = false;
        self.anchors.retain(|saved, anchor| {
            let Some(now) = current.get(moves.get(saved).unwrap_or(saved)) else {
                changed = true;
                return false;
            };
            let lower = lower_anchor(*anchor, *now);
            changed |= *anchor != lower;
            *anchor = lower;
            true
        });
        changed
    }
}

pub fn lower_anchor(saved: AuditAnchor, current: AuditAnchor) -> AuditAnchor {
    // A lower score tightens the ceiling. Higher coverage tightens the
    // floor. Prune can only tighten measurements that the file contains.
    AuditAnchor {
        cyclomatic: saved.cyclomatic.min(current.cyclomatic),
        cognitive: saved.cognitive.min(current.cognitive),
        lines: saved.lines.min(current.lines),
        crap: saved
            .crap
            .map(|old| current.crap.map_or(old, |now| old.min(now))),
        coverage: saved
            .coverage
            .map(|old| current.coverage.map_or(old, |now| old.max(now))),
    }
}
