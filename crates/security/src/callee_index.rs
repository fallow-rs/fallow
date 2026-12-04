//! Lookup of the catalogue rows whose callee patterns can match a path.
//!
//! A callee pattern pins one segment of every path that it matches: the
//! first segment for an exact or trailing-wildcard pattern (`fetch`,
//! `child_process.*`), the last segment for a leading-wildcard pattern
//! (`*.innerHTML`). The index maps each pinned segment to the rows that pin
//! it, so a lookup reads a few rows instead of the full catalogue.

use rustc_hash::FxHashMap;

use crate::{CalleePattern, Catalogue, Matcher};

/// The row indexes of each pinned segment, in declaration order.
#[derive(Debug, Default)]
pub struct CalleeIndex {
    by_first_segment: FxHashMap<String, Vec<usize>>,
    by_last_segment: FxHashMap<String, Vec<usize>>,
}

/// The segment that a callee pattern pins in each path that it matches.
enum PinnedSegment<'p> {
    First(&'p str),
    Last(&'p str),
}

impl CalleePattern {
    /// `None` for a pattern that matches no path.
    fn pinned_segment(&self) -> Option<PinnedSegment<'_>> {
        if self.leading_wildcard && self.trailing_wildcard {
            return None;
        }
        if self.leading_wildcard {
            self.suffix_segments
                .last()
                .map(|segment| PinnedSegment::Last(segment))
        } else {
            self.suffix_segments
                .first()
                .map(|segment| PinnedSegment::First(segment))
        }
    }
}

impl CalleeIndex {
    pub fn build(matchers: &[Matcher]) -> Self {
        let mut index = Self::default();
        for (row, matcher) in matchers.iter().enumerate() {
            for pattern in &matcher.callee_patterns {
                let (map, segment) = match pattern.pinned_segment() {
                    Some(PinnedSegment::First(segment)) => (&mut index.by_first_segment, segment),
                    Some(PinnedSegment::Last(segment)) => (&mut index.by_last_segment, segment),
                    None => continue,
                };
                let rows = map.entry(segment.to_owned()).or_default();
                if rows.last() != Some(&row) {
                    rows.push(row);
                }
            }
        }
        index
    }

    /// The indexes of the rows that have a pattern that can match one of
    /// `paths`, ascending and without duplicates. A row outside the result
    /// matches none of `paths`.
    pub fn candidate_rows(&self, paths: &[&str]) -> Vec<usize> {
        let mut rows = Vec::new();
        for path in paths {
            let first = path.split('.').next().unwrap_or(path);
            let last = path.rsplit('.').next().unwrap_or(path);
            for found in [
                self.by_first_segment.get(first),
                self.by_last_segment.get(last),
            ]
            .into_iter()
            .flatten()
            {
                rows.extend_from_slice(found);
            }
        }
        rows.sort_unstable();
        rows.dedup();
        rows
    }
}

impl Catalogue {
    /// The matchers that have a callee pattern that can match one of
    /// `paths`, in declaration order. A matcher outside the result matches
    /// none of `paths`, so a first-match scan over the result gives the same
    /// row as a scan over [`Self::matchers`].
    pub fn matchers_for_callee_paths<'c>(
        &'c self,
        paths: &[&str],
    ) -> impl Iterator<Item = &'c Matcher> + use<'c> {
        self.indexed_matchers_for_callee_paths(paths)
            .map(|(_, matcher)| matcher)
    }

    /// [`Self::matchers_for_callee_paths`] with the index of each matcher in
    /// [`Self::matchers`].
    pub fn indexed_matchers_for_callee_paths<'c>(
        &'c self,
        paths: &[&str],
    ) -> impl Iterator<Item = (usize, &'c Matcher)> + use<'c> {
        self.callee_index
            .candidate_rows(paths)
            .into_iter()
            .map(|row| (row, &self.matchers[row]))
    }
}

#[cfg(test)]
mod tests {
    /// Every row that matches a path is a candidate for that path.
    #[test]
    fn candidates_cover_every_matching_row() {
        let catalogue = crate::catalogue();
        let paths = [
            "fetch",
            "axios",
            "axios.get",
            "el.innerHTML",
            "this.node.innerHTML",
            "child_process.exec",
            "node:child_process.exec",
            "node:fs.readFile",
            "res.redirect",
            "window.location.href",
            "db.query",
            "this.editor.update",
            "console.log",
            "innerHTML",
            "a.b.c.d.e",
        ];
        for path in paths {
            let candidates = catalogue.callee_index.candidate_rows(&[path]);
            for (row, matcher) in catalogue.matchers().iter().enumerate() {
                if matcher.first_matching_pattern(path).is_some() {
                    assert!(
                        candidates.binary_search(&row).is_ok(),
                        "row {row} ({}) matches {path} but is not a candidate",
                        matcher.id
                    );
                }
            }
        }
    }

    /// A path built from each catalogue pattern finds every row that it
    /// matches, so the index drops no row of the real catalogue.
    #[test]
    fn candidates_cover_every_catalogue_pattern() {
        let catalogue = crate::catalogue();
        for matcher in catalogue.matchers() {
            for pattern in &matcher.callee_patterns {
                let mut path = pattern.raw().to_owned();
                if let Some(rest) = path.strip_prefix("*.") {
                    path = format!("receiver.{rest}");
                }
                if let Some(rest) = path.strip_suffix(".*") {
                    path = format!("{rest}.member");
                }
                for path in [path.clone(), format!("a.b.{path}"), format!("{path}.c.d")] {
                    let candidates = catalogue.callee_index.candidate_rows(&[path.as_str()]);
                    for (row, other) in catalogue.matchers().iter().enumerate() {
                        if other.first_matching_pattern(&path).is_some() {
                            assert!(
                                candidates.binary_search(&row).is_ok(),
                                "row {row} ({}) matches {path} but is not a candidate",
                                other.id
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn candidates_are_sorted_and_unique() {
        let catalogue = crate::catalogue();
        let rows = catalogue
            .callee_index
            .candidate_rows(&["fetch", "fetch", "el.innerHTML"]);
        assert!(!rows.is_empty());
        assert!(rows.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn unknown_path_has_no_candidates() {
        let catalogue = crate::catalogue();
        assert!(
            catalogue
                .callee_index
                .candidate_rows(&["notACatalogueName.alsoUnknown"])
                .is_empty()
        );
    }
}
