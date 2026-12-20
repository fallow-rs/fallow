//! Match and tighten severity slots within a function identity.

/// The result of the greedy match for one bucket and one dimension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeveritySlotMatch {
    /// Saved slots per severity that a current finding uses.
    pub used: [usize; 3],
    /// Current findings per severity that a saved slot covers.
    pub covered: [usize; 3],
    /// `true` for a severity that has more current findings than
    /// compatible slots.
    pub overflow: [bool; 3],
}

/// Match current findings to saved slots, lowest severity first. A finding
/// takes the lowest free slot of its own or a higher severity.
pub fn match_severity_slots(current: [usize; 3], saved: [usize; 3]) -> SeveritySlotMatch {
    let mut available = saved;
    let mut covered = [0; 3];
    let mut overflow = [false; 3];
    for severity_idx in 0..3 {
        let compatible = available[severity_idx..]
            .iter()
            .copied()
            .fold(0usize, usize::saturating_add);
        overflow[severity_idx] = compatible < current[severity_idx];
        let mut matched = current[severity_idx].min(compatible);
        covered[severity_idx] = matched;
        for slot in available.iter_mut().skip(severity_idx) {
            let taken = matched.min(*slot);
            *slot -= taken;
            matched -= taken;
            if matched == 0 {
                break;
            }
        }
    }
    SeveritySlotMatch {
        used: [
            saved[0] - available[0],
            saved[1] - available[1],
            saved[2] - available[2],
        ],
        covered,
        overflow,
    }
}

/// Unique minimal downward severity shifts `(from_idx, to_idx, count)` that
/// transform `used` saved slots into `covered` current severities.
///
/// Exact-severity slots stay where they are; only higher-severity slots used by
/// lower-severity findings tighten. Because `excess` and `deficit` have disjoint
/// supports over three severities (`excess[0] == 0`, `deficit[2] == 0`), this
/// decomposition is unique.
pub(super) fn severity_tightenings(
    used: [usize; 3],
    covered: [usize; 3],
) -> [(usize, usize, usize); 3] {
    let mut excess = [0; 3];
    let mut deficit = [0; 3];
    for idx in 0..3 {
        let kept = used[idx].min(covered[idx]);
        excess[idx] = used[idx] - kept;
        deficit[idx] = covered[idx] - kept;
    }
    debug_assert_eq!(excess[0], 0, "moderate slots cannot tighten further");
    debug_assert_eq!(
        deficit[2], 0,
        "critical findings cannot borrow from a higher slot"
    );
    let high_to_moderate = deficit[0].min(excess[1]);
    let critical_to_moderate = (deficit[0] - high_to_moderate).min(excess[2]);
    let critical_to_high = deficit[1].min(excess[2] - critical_to_moderate);
    [
        (1, 0, high_to_moderate),
        (2, 0, critical_to_moderate),
        (2, 1, critical_to_high),
    ]
}
