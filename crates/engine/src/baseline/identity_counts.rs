//! Loans of placeholder buckets in an identity health baseline.

use super::*;

/// The result of the greedy match for one bucket and one dimension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeveritySlotMatch {
    /// Saved slots per severity that a current finding uses.
    pub used: [usize; 3],
    /// Current findings per severity that a saved slot covers.
    pub(super) covered: [usize; 3],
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

/// A slot that a placeholder bucket lends to a named bucket of the same file.
pub(super) struct PlaceholderLoan {
    /// The placeholder bucket that owns the slot.
    pub(super) from: String,
    /// The current bucket of the named function that uses the slot.
    pub(super) to: String,
    /// The dimension of the slot.
    pub(super) dimension: HealthFindingDimension,
    /// The severity of the slot.
    pub(super) severity: fallow_output::FindingSeverity,
    /// The category of the slot.
    pub(super) category: &'static str,
    /// The number of lent slots.
    pub(super) count: usize,
}

/// The slots that placeholder buckets (`<anonymous>`, `<arrow>`) lend to
/// function names in the same file.
///
/// A function without a declared name can get a context name in a later
/// version (`Command.make("setup")`, an `Effect.fn` span name). Its findings
/// then move from the placeholder bucket to a named bucket that has no
/// slot for them. A loan keeps such a baseline valid. A slot is lent per
/// category, only to named buckets in the same file whose current count is
/// above their own slots, and only when the match of the placeholder bucket
/// does not use it. A slot that hides a finding of a lower severity in the
/// placeholder bucket is in use. Count mode has the same tolerance per file.
///
/// `saved_counts` has the keys of the current run. Returns the loans in the
/// order of the placeholder buckets.
pub(super) fn placeholder_loans(
    saved_counts: &HealthFindingCountMap,
    current_counts: &HealthFindingCountMap,
) -> Vec<PlaceholderLoan> {
    let mut named_by_path: FxHashMap<&str, Vec<NamedBucket<'_>>> = FxHashMap::default();
    for (key, counts) in current_counts {
        if let Some((path, name)) = identity_bucket_parts(key)
            && !is_anonymous_function_name(name)
        {
            named_by_path.entry(path).or_default().push((key, counts));
        }
    }
    let mut book = LoanBook {
        saved_counts,
        given: FxHashMap::default(),
        loans: Vec::new(),
    };
    for (key, placeholder_counts) in saved_counts {
        let Some((path, name)) = identity_bucket_parts(key) else {
            continue;
        };
        if !is_anonymous_function_name(name) {
            continue;
        }
        let Some(recipients) = named_by_path.get(path) else {
            continue;
        };
        for dimension in HEALTH_FINDING_DIMENSIONS {
            let saved = severity_counts_for_dimension(Some(placeholder_counts), dimension);
            let used = match_severity_slots(
                severity_counts_for_dimension(current_counts.get(key), dimension),
                saved,
            )
            .used;
            for severity in [
                fallow_output::FindingSeverity::Moderate,
                fallow_output::FindingSeverity::High,
                fallow_output::FindingSeverity::Critical,
            ] {
                let index = severity_index(severity);
                let category = HealthFindingCategory {
                    dimension,
                    severity,
                };
                book.lend(key, category, saved[index] - used[index], recipients);
            }
        }
    }
    book.loans
}

/// The loans of one run and the slots that each named bucket got so far.
struct LoanBook<'a> {
    saved_counts: &'a HealthFindingCountMap,
    given: FxHashMap<(&'a str, &'static str), usize>,
    loans: Vec<PlaceholderLoan>,
}

impl<'a> LoanBook<'a> {
    /// Lend up to `unused` slots of `category` from the placeholder bucket
    /// `from` to the named buckets that have more findings than slots.
    fn lend(
        &mut self,
        from: &str,
        category: HealthFindingCategory,
        mut unused: usize,
        recipients: &[NamedBucket<'a>],
    ) {
        let key = category.key();
        for (recipient_key, recipient_counts) in recipients {
            if unused == 0 {
                break;
            }
            let current = recipient_counts.get(key).map_or(0, |entry| entry.count);
            let own = bucket_category_count(self.saved_counts, recipient_key, key);
            let given = self.given.entry((recipient_key.as_str(), key)).or_default();
            let take = current.saturating_sub(own + *given).min(unused);
            if take == 0 {
                continue;
            }
            *given += take;
            unused -= take;
            self.loans.push(PlaceholderLoan {
                from: from.to_owned(),
                to: (*recipient_key).clone(),
                dimension: category.dimension,
                severity: category.severity,
                category: key,
                count: take,
            });
        }
    }
}

/// A current identity bucket with a function name: the key and its counts.
type NamedBucket<'a> = (&'a String, &'a BTreeMap<String, HealthBaselineCount>);

fn bucket_category_count(counts: &HealthFindingCountMap, key: &str, category: &str) -> usize {
    counts
        .get(key)
        .and_then(|bucket| bucket.get(category))
        .map_or(0, |entry| entry.count)
}
