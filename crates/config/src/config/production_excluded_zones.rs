use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rustc_hash::FxHashSet;

#[derive(Debug, Default)]
struct ExcludedZoneRecord {
    zones: FxHashSet<String>,
    public_file_zones: FxHashSet<String>,
}

/// The boundary zones that hold a source file which production mode excluded.
///
/// Source discovery writes the record: in production mode it records the zone
/// of each file that it drops only because of a production pattern, and also
/// records which zones had a dropped file matching their `publicFiles` globs.
/// A zone in the set is empty by design in that run, so the empty-zone warning
/// skips it (issue #6167). Clones share one record, so the result of a walk
/// reaches every clone of the config that the analysis reads.
#[derive(Debug, Clone, Default)]
pub struct ProductionExcludedZones(Arc<Mutex<ExcludedZoneRecord>>);

impl ProductionExcludedZones {
    /// Replace the record with the excluded zones and public-file zones of the
    /// last walk.
    pub fn replace(&self, zones: FxHashSet<String>, public_file_zones: FxHashSet<String>) {
        if let Ok(mut guard) = self.0.lock() {
            guard.zones = zones;
            guard.public_file_zones = public_file_zones;
        }
    }

    /// Whether the last walk recorded `zone`.
    #[must_use]
    pub fn contains(&self, zone: &str) -> bool {
        self.0.lock().is_ok_and(|guard| guard.zones.contains(zone))
    }

    /// Whether the last walk recorded a production-excluded file matching
    /// `publicFiles` for `zone`.
    #[must_use]
    pub fn contains_public_file(&self, zone: &str) -> bool {
        self.0
            .lock()
            .is_ok_and(|guard| guard.public_file_zones.contains(zone))
    }
}

/// Source files that production mode excluded during the last source walk and
/// that matched a policy `files` glob.
///
/// Source discovery writes this list only in production mode when `rulePacks`
/// or `bannedDependencies` declare `files` globs. Each entry passed every
/// non-production discovery filter and was dropped only by a production
/// exclusion pattern. Policy empty-glob warnings skip rules that match one of
/// these files (issue #6608). Clones share one list, so the record of a walk
/// reaches every clone of the config that analysis reads.
#[derive(Debug, Clone, Default)]
pub struct ProductionExcludedFiles(Arc<Mutex<Vec<PathBuf>>>);

impl ProductionExcludedFiles {
    /// Replace the list with the excluded source files of the last walk.
    pub fn replace(&self, files: Vec<PathBuf>) {
        if let Ok(mut guard) = self.0.lock() {
            *guard = files;
        }
    }

    /// Visit each recorded excluded source file path.
    pub fn for_each(&self, mut visit: impl FnMut(&Path)) {
        if let Ok(guard) = self.0.lock() {
            for path in guard.iter() {
                visit(path);
            }
        }
    }
}
