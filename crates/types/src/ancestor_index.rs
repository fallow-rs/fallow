//! A map of directories that gives the values of the directories above a path.

use std::path::Path;

use rustc_hash::FxHashMap;

/// A map from directory to value, for the question "which of these
/// directories hold this path".
///
/// The answers are the answers of a map lookup for each entry of
/// [`Path::ancestors`]. That loop hashes the start of the path again for each
/// parent directory. On Unix this index looks up only the ancestors that have
/// the length of an indexed directory, and it hashes them as bytes.
#[derive(Debug, Clone, Default)]
pub struct AncestorIndex<V> {
    dirs: FxHashMap<Key, V>,
    /// The different lengths of the directories, longest first.
    #[cfg(unix)]
    lengths: Vec<usize>,
}

#[cfg(unix)]
type Key = Vec<u8>;
#[cfg(not(unix))]
type Key = std::path::PathBuf;

impl<V> AncestorIndex<V> {
    /// True when the index holds no directory.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.dirs.is_empty()
    }

    /// The value of the deepest indexed directory that holds `path` or is
    /// `path`.
    #[must_use]
    pub fn nearest(&self, path: &Path) -> Option<&V> {
        self.containing(path).next()
    }

    /// The value of each indexed directory that holds `path` or is `path`,
    /// deepest directory first.
    #[cfg(unix)]
    pub fn containing<'s, 'p>(
        &'s self,
        path: &'p Path,
    ) -> impl Iterator<Item = &'s V> + use<'s, 'p, V> {
        let path = one_spelling(path);
        self.lengths.iter().filter_map(move |&length| {
            ends_at_component(&path, length)
                .then(|| self.dirs.get(&path[..length]))
                .flatten()
        })
    }

    /// The value of each indexed directory that holds `path` or is `path`,
    /// deepest directory first.
    #[cfg(not(unix))]
    pub fn containing<'s, 'p>(
        &'s self,
        path: &'p Path,
    ) -> impl Iterator<Item = &'s V> + use<'s, 'p, V> {
        path.ancestors()
            .filter_map(|ancestor| self.dirs.get(ancestor))
    }
}

/// When two directories are equal, the last value stays, as in a map.
impl<P: AsRef<Path>, V> FromIterator<(P, V)> for AncestorIndex<V> {
    #[cfg(unix)]
    fn from_iter<I: IntoIterator<Item = (P, V)>>(entries: I) -> Self {
        let dirs: FxHashMap<Key, V> = entries
            .into_iter()
            .map(|(dir, value)| (one_spelling(dir.as_ref()).into_owned(), value))
            .collect();
        let mut lengths: Vec<usize> = dirs.keys().map(Vec::len).collect();
        lengths.sort_unstable_by(|a, b| b.cmp(a));
        lengths.dedup();
        Self { dirs, lengths }
    }

    #[cfg(not(unix))]
    fn from_iter<I: IntoIterator<Item = (P, V)>>(entries: I) -> Self {
        Self {
            dirs: entries
                .into_iter()
                .map(|(dir, value)| (dir.as_ref().to_path_buf(), value))
                .collect(),
        }
    }
}

/// The bytes of `path` in the spelling that equal paths share: one separator
/// between two components, no `.` component after the first component, and no
/// separator at the end.
#[cfg(unix)]
fn one_spelling(path: &Path) -> std::borrow::Cow<'_, [u8]> {
    use std::borrow::Cow;
    use std::os::unix::ffi::{OsStrExt, OsStringExt};

    let bytes = path.as_os_str().as_bytes();
    let has_other_spelling = bytes.iter().enumerate().any(|(index, &byte)| {
        byte == b'/'
            && match &bytes[index + 1..] {
                [] => index > 0,
                [b'/', ..] | [b'.'] | [b'.', b'/', ..] => true,
                _ => false,
            }
    });
    if has_other_spelling {
        let path: std::path::PathBuf = path.components().collect();
        Cow::Owned(path.into_os_string().into_vec())
    } else {
        Cow::Borrowed(bytes)
    }
}

/// True when the first `length` bytes of `path` are an entry of
/// [`Path::ancestors`].
#[cfg(unix)]
fn ends_at_component(path: &[u8], length: usize) -> bool {
    match length {
        // Only a relative path has the ancestor `""`.
        0 => path.first() != Some(&b'/'),
        // The root directory keeps its separator.
        1 if path.first() == Some(&b'/') => true,
        _ => path.len() == length || path.get(length) == Some(&b'/'),
    }
}

#[cfg(test)]
mod tests {
    use super::AncestorIndex;
    use rustc_hash::FxHashMap;
    use std::path::{Path, PathBuf};

    fn assert_same_answers(dirs: &[PathBuf], paths: &[PathBuf]) {
        let entries = || dirs.iter().enumerate().map(|(value, dir)| (dir, value));
        let map: FxHashMap<&PathBuf, usize> = entries().collect();
        let map: FxHashMap<&Path, usize> = map
            .into_iter()
            .map(|(dir, value)| (dir.as_path(), value))
            .collect();
        let index: AncestorIndex<usize> = entries().collect();
        for path in paths {
            let expected: Vec<usize> = path
                .ancestors()
                .filter_map(|ancestor| map.get(ancestor).copied())
                .collect();
            let actual: Vec<usize> = index.containing(path).copied().collect();
            assert_eq!(actual, expected, "{path:?}");
            assert_eq!(index.nearest(path).copied(), expected.first().copied());
        }
    }

    fn short_paths(steps: usize) -> Vec<PathBuf> {
        let mut paths = vec![String::new()];
        let mut from = 0;
        for _ in 0..steps {
            let to = paths.len();
            for index in from..to {
                for character in ['/', '.', 'a', 'b'] {
                    paths.push(format!("{}{character}", paths[index]));
                }
            }
            from = to;
        }
        paths.into_iter().map(PathBuf::from).collect()
    }

    #[test]
    #[cfg_attr(miri, ignore = "the lookups take too long under Miri")]
    fn every_short_path_has_the_answers_of_the_ancestor_loop() {
        let paths = short_paths(6);
        assert_same_answers(&short_paths(4), &paths);
        for dir in short_paths(3) {
            assert_same_answers(&[dir], &paths);
        }
    }

    #[test]
    fn windows_path_forms_have_the_answers_of_the_ancestor_loop() {
        let paths: Vec<PathBuf> = [
            r"C:\a\b",
            r"c:\a",
            r"C:/a/b\c",
            r"C:\a\",
            r"C:\",
            r"C:",
            r"\a",
            r"\\server\share\a",
            r"\\server\share",
            r"\\?\C:\a\b",
            r"\\?\C:\a",
        ]
        .iter()
        .map(PathBuf::from)
        .collect();
        assert_same_answers(&paths, &paths);
    }
}
