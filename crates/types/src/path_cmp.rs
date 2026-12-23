//! A path comparison with the order of [`Path::cmp`] that is faster for the
//! paths of one project, which share a long root.

use std::cmp::Ordering;
use std::path::Path;

/// Compare two paths. The result is always the result of [`Path::cmp`].
///
/// `Path::cmp` looks for the first different byte one byte at a time. On Unix
/// this function looks at eight bytes at a time, and then compares only the
/// two components that hold the difference. It calls `Path::cmp` when one path
/// is a prefix of the other, and when one of the two components is empty, `.`
/// or `..`, because the bytes alone do not give the order there. On other
/// platforms it always calls `Path::cmp`.
#[must_use]
pub fn cmp_paths(a: &Path, b: &Path) -> Ordering {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        if let Some(order) = cmp_plain(a.as_os_str().as_bytes(), b.as_os_str().as_bytes()) {
            return order;
        }
    }
    a.cmp(b)
}

/// The order of two Unix paths, or `None` when only [`Path::cmp`] can tell.
///
/// The components before the first difference are equal, so the first
/// component that differs gives the order.
#[cfg(unix)]
fn cmp_plain(a: &[u8], b: &[u8]) -> Option<Ordering> {
    let Some(difference) = first_difference(a, b) else {
        return (a.len() == b.len()).then_some(Ordering::Equal);
    };
    let start = a[..difference]
        .iter()
        .rposition(|&byte| byte == b'/')
        .map_or(0, |separator| separator + 1);
    let left = plain_component(&a[start..])?;
    let right = plain_component(&b[start..])?;
    Some(left.cmp(right))
}

/// The bytes before the first separator. `None` for a component that
/// [`Path::components`] skips or does not order by its bytes.
#[cfg(unix)]
pub fn plain_component(rest: &[u8]) -> Option<&[u8]> {
    let end = rest
        .iter()
        .position(|&byte| byte == b'/')
        .unwrap_or(rest.len());
    let component = &rest[..end];
    (!matches!(component, b"" | b"." | b"..")).then_some(component)
}

/// The index of the first different byte within the shorter length.
#[cfg(unix)]
pub fn first_difference(a: &[u8], b: &[u8]) -> Option<usize> {
    let len = a.len().min(b.len());
    let (a_words, a_tail) = a[..len].as_chunks::<8>();
    let (b_words, b_tail) = b[..len].as_chunks::<8>();
    for (index, (left, right)) in a_words.iter().zip(b_words).enumerate() {
        let difference = u64::from_le_bytes(*left) ^ u64::from_le_bytes(*right);
        if difference != 0 {
            return Some(index * 8 + difference.trailing_zeros() as usize / 8);
        }
    }
    a_tail
        .iter()
        .zip(b_tail)
        .position(|(left, right)| left != right)
        .map(|index| a_words.len() * 8 + index)
}

#[cfg(test)]
mod tests {
    use super::cmp_paths;
    use std::path::{Path, PathBuf};

    fn assert_same_order(a: &Path, b: &Path) {
        assert_eq!(cmp_paths(a, b), a.cmp(b), "{a:?} against {b:?}");
    }

    fn assert_same_order_for_all_pairs(paths: &[PathBuf]) {
        for a in paths {
            for b in paths {
                assert_same_order(a, b);
            }
        }
    }

    /// Empty components give repeated, leading and trailing separators. The
    /// characters `-` and `.` sort before `/`, so a byte compare of the whole
    /// path gives another order for `a.b` and `a/b`.
    #[test]
    #[cfg_attr(miri, ignore = "a million pairs take too long under Miri")]
    fn every_short_component_sequence_has_the_path_order() {
        const COMPONENTS: &[&str] = &["", ".", "..", "...", ".a", "a", "a-b", "a.b", "b", "é"];
        let mut paths = vec![PathBuf::new(), PathBuf::from("/")];
        for first in COMPONENTS {
            paths.push(PathBuf::from(first));
            for second in COMPONENTS {
                paths.push(PathBuf::from(format!("{first}/{second}")));
                for third in COMPONENTS {
                    paths.push(PathBuf::from(format!("{first}/{second}/{third}")));
                }
            }
        }
        assert_same_order_for_all_pairs(&paths);
    }

    #[test]
    fn windows_path_forms_have_the_path_order() {
        let paths: Vec<PathBuf> = [
            r"C:\a\b",
            r"c:\a\b",
            r"C:\a/b",
            r"C:/a/b",
            r"C:\a\\b",
            r"C:\a\.\b",
            r"C:\a\..\b",
            r"C:\a.b",
            r"C:\a\b\",
            r"C:\",
            r"C:",
            r"C:a\b",
            r"D:\a\b",
            r"\a\b",
            r"/a/b",
            r"a\b",
            r"a/b",
            r"a.b",
            r"\\server\share\a",
            r"\\server\share",
            r"\\server\other\a",
            r"\\?\C:\a\b",
            r"\\?\C:\a/b",
            r"\\?\C:\a\.\b",
            r"\\?\C:\a\..\b",
            r"\\?\UNC\server\share\a",
            r"\\?\name\a",
            r"\\.\COM1",
            r"\\.\COM1\a",
        ]
        .iter()
        .map(PathBuf::from)
        .collect();
        assert_same_order_for_all_pairs(&paths);
    }

    #[test]
    #[cfg_attr(miri, ignore = "the filesystem is blocked by Miri isolation")]
    fn repository_files_have_the_path_order() {
        fn collect(directory: &Path, files: &mut Vec<PathBuf>) {
            for entry in std::fs::read_dir(directory).unwrap() {
                let entry = entry.unwrap();
                if entry.file_type().unwrap().is_dir() {
                    collect(&entry.path(), files);
                } else {
                    files.push(entry.path());
                }
            }
        }
        let mut files = Vec::new();
        let crate_root = std::env::var_os("CARGO_MANIFEST_DIR").unwrap();
        collect(Path::new(&crate_root), &mut files);
        assert!(files.len() > 100, "only {} files", files.len());
        assert_same_order_for_all_pairs(&files);
    }

    #[cfg(unix)]
    mod proptests {
        use super::assert_same_order;
        use proptest::prelude::*;
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        use std::path::PathBuf;

        fn bytes(alphabet: &'static [u8], max_len: usize) -> impl Strategy<Value = Vec<u8>> {
            prop::collection::vec(prop::sample::select(alphabet), 0..max_len)
        }

        proptest! {
            /// Raw bytes, so names that are not UTF-8 occur. The shared root
            /// moves the first difference over each position of a word.
            #[test]
            fn random_bytes_after_a_shared_root_have_the_path_order(
                root in bytes(b"/.ab", 20),
                a in bytes(b"/.-ab\x80\xff", 12),
                b in bytes(b"/.-ab\x80\xff", 12),
            ) {
                let path = |rest: &[u8]| {
                    PathBuf::from(OsString::from_vec([root.as_slice(), rest].concat()))
                };
                assert_same_order(&path(&a), &path(&b));
            }
        }
    }
}
