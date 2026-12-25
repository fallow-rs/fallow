//! Single-pass glob-set classification for resolved boundary zones.

use super::boundaries::ResolvedZone;

#[derive(Debug, Clone)]
struct RootedZoneMatcher {
    root: Option<String>,
    glob_set: globset::GlobSet,
    /// Maps each pattern index in `glob_set` to its zone index in `zones`.
    pattern_to_zone: Vec<usize>,
}

/// Single-pass glob-set matcher across all resolved boundary zones.
///
/// Patterns are grouped by their normalized zone root so scoped patterns are
/// matched against `relative_path.strip_prefix(root)` without rewriting globs.
#[derive(Debug, Clone)]
pub struct ZoneMatcher {
    groups: Vec<RootedZoneMatcher>,
}

impl ZoneMatcher {
    /// Compile a single-pass glob-set index from `zones`.
    ///
    /// Returns `None` when no zone defines a compiled pattern or when building
    /// any underlying `GlobSet` fails, in which case callers fall back to the
    /// linear per-zone scan.
    pub(super) fn compile(zones: &[ResolvedZone]) -> Option<Self> {
        type RootedGlobs = (Option<String>, Vec<(usize, globset::Glob)>);
        let mut by_root: Vec<RootedGlobs> = Vec::new();
        for (zone_idx, zone) in zones.iter().enumerate() {
            let root = zone
                .root
                .as_deref()
                .filter(|r| !r.is_empty())
                .map(str::to_owned);
            for matcher in &zone.matchers {
                if let Some((_, entries)) = by_root.iter_mut().find(|(r, _)| *r == root) {
                    entries.push((zone_idx, matcher.glob().clone()));
                } else {
                    by_root.push((root.clone(), vec![(zone_idx, matcher.glob().clone())]));
                }
            }
        }
        if by_root.is_empty() {
            return None;
        }
        let mut groups = Vec::with_capacity(by_root.len());
        for (root, entries) in by_root {
            let mut builder = globset::GlobSetBuilder::new();
            let mut pattern_to_zone = Vec::with_capacity(entries.len());
            for (zone_idx, glob) in entries {
                builder.add(glob);
                pattern_to_zone.push(zone_idx);
            }
            let glob_set = builder.build().ok()?;
            groups.push(RootedZoneMatcher {
                root,
                glob_set,
                pattern_to_zone,
            });
        }
        Some(Self { groups })
    }

    /// Return the name of the first zone in `zones` that matches `relative_path`.
    pub(super) fn classify<'a>(
        &self,
        zones: &'a [ResolvedZone],
        relative_path: &str,
    ) -> Option<&'a str> {
        let mut matches = Vec::new();
        let mut best: Option<usize> = None;
        for group in &self.groups {
            let scoped = match group.root.as_deref() {
                Some(root) => {
                    let Some(stripped) = relative_path.strip_prefix(root) else {
                        continue;
                    };
                    stripped
                }
                None => relative_path,
            };
            matches.clear();
            group.glob_set.matches_into(scoped, &mut matches);
            if let Some(zone_idx) = matches
                .iter()
                .filter_map(|&idx| group.pattern_to_zone.get(idx).copied())
                .min()
                && best.is_none_or(|current| zone_idx < current)
            {
                best = Some(zone_idx);
            }
        }
        best.and_then(|zone_idx| zones.get(zone_idx))
            .map(|zone| zone.name.as_str())
    }
}
