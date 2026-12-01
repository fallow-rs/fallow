//! The final step of entry-point discovery: drop duplicate paths, and keep
//! a fixture-only path only when no other entry rule seeds it.
//!
//! A plugin fixture pattern (such as `**/fixtures/**`) seeds each matching
//! file as a support entry point. The graph build checks the exports of a
//! file that only such a pattern seeds when a module outside the fixture
//! directories imports a name from it (issue #5082). A file of a `tsc -p`
//! project follows the same rule (issue #5673).

use std::path::{Path, PathBuf};

use rustc_hash::{FxHashMap, FxHashSet};

use super::{CategorizedEntryPoints, dedup_entry_paths};

/// The entry files that only fixture rules seed. The graph build checks the
/// exports of such a file once a module imports a name from it.
#[derive(Debug, Clone, Default)]
pub struct FixtureSeeds {
    /// Files that only fixture patterns and fixture-like rules seed, with at
    /// least one plugin fixture pattern.
    pub(crate) fixture_only: Vec<PathBuf>,
    /// Files that only
    /// [`PathRule::fixture_like`](crate::plugins::PathRule::fixture_like)
    /// rules seed.
    pub(crate) fixture_like_only: Vec<PathBuf>,
}

impl FixtureSeeds {
    pub(super) fn extend(&mut self, other: Self) {
        self.fixture_only.extend(other.fixture_only);
        self.fixture_like_only.extend(other.fixture_like_only);
    }
}

impl CategorizedEntryPoints {
    #[must_use]
    pub(crate) fn dedup(mut self) -> Self {
        self.retain_fixture_only_paths();
        dedup_entry_paths(&mut self.all);
        dedup_entry_paths(&mut self.runtime);
        dedup_entry_paths(&mut self.test);
        dedup_entry_paths(&mut self.support);
        if !self.production_excluded.is_empty() {
            let seeded: FxHashSet<&Path> = self.all.iter().map(|ep| ep.path.as_path()).collect();
            self.production_excluded
                .retain(|path| !seeded.contains(path.as_path()));
            self.production_excluded.sort_unstable();
            self.production_excluded.dedup();
        }
        self
    }

    /// Keep a fixture-only or fixture-like path only when every
    /// entry of `all` for that path comes from one of these two lists. Each
    /// push to a list adds one entry to `all`, so the two counts are equal
    /// exactly then.
    fn retain_fixture_only_paths(&mut self) {
        if self.fixture_seeds.fixture_only.is_empty()
            && self.fixture_seeds.fixture_like_only.is_empty()
        {
            return;
        }
        let mut checked_counts: FxHashMap<&Path, usize> = FxHashMap::default();
        for path in self
            .fixture_seeds
            .fixture_only
            .iter()
            .chain(&self.fixture_seeds.fixture_like_only)
        {
            *checked_counts.entry(path.as_path()).or_default() += 1;
        }
        let mut entry_counts: FxHashMap<&Path, usize> = FxHashMap::default();
        for entry in &self.all {
            if checked_counts.contains_key(entry.path.as_path()) {
                *entry_counts.entry(entry.path.as_path()).or_default() += 1;
            }
        }
        let kept: FxHashSet<PathBuf> = checked_counts
            .iter()
            .filter(|(path, count)| entry_counts.get(*path) == Some(count))
            .map(|(path, _)| path.to_path_buf())
            .collect();
        for list in [
            &mut self.fixture_seeds.fixture_only,
            &mut self.fixture_seeds.fixture_like_only,
        ] {
            list.retain(|path| kept.contains(path));
            list.sort_unstable();
            list.dedup();
        }
    }

    /// Files that only fixture patterns, or fixture patterns together with
    /// fixture-like rules, seed.
    #[must_use]
    pub(crate) fn fixture_only(&self) -> &[PathBuf] {
        &self.fixture_seeds.fixture_only
    }

    /// Files that only fixture-like rules seed.
    #[must_use]
    pub(crate) fn fixture_like_only(&self) -> &[PathBuf] {
        &self.fixture_seeds.fixture_like_only
    }
}
