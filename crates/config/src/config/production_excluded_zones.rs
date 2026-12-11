use std::sync::{Arc, Mutex};

use rustc_hash::FxHashSet;

/// The boundary zones that hold a source file which production mode excluded.
///
/// Source discovery writes the set: in production mode it records the zone
/// of each file that it drops only because of a production pattern. A zone in
/// the set is empty by design in that run, so the empty-zone warning skips it
/// (issue #6167). Clones share one set, so the record of a walk reaches every
/// clone of the config that the analysis reads.
#[derive(Debug, Clone, Default)]
pub struct ProductionExcludedZones(Arc<Mutex<FxHashSet<String>>>);

impl ProductionExcludedZones {
    /// Replace the set with the zones of the last walk.
    pub fn replace(&self, zones: FxHashSet<String>) {
        if let Ok(mut guard) = self.0.lock() {
            *guard = zones;
        }
    }

    /// Whether the last walk recorded `zone`.
    #[must_use]
    pub fn contains(&self, zone: &str) -> bool {
        self.0.lock().is_ok_and(|guard| guard.contains(zone))
    }
}
