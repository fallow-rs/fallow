//! A prefix check with the result of [`Path::strip_prefix`] that is faster for
//! the paths of one project.

use std::path::Path;

/// Remove `base` from the start of `path`, or return `None` when `path` is not
/// below `base`. The result is always the result of [`Path::strip_prefix`].
///
/// `Path::strip_prefix` compares one component at a time. On Unix this
/// function looks at eight bytes at a time. It calls `Path::strip_prefix` when
/// the bytes alone do not give the result, for example for an empty component
/// or a `.` component. On other platforms it always calls
/// `Path::strip_prefix`.
#[must_use]
pub fn strip_path_prefix<'a>(path: &'a Path, base: &Path) -> Option<&'a Path> {
    #[cfg(unix)]
    {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        match strip_plain(path.as_os_str().as_bytes(), base.as_os_str().as_bytes()) {
            Plain::Below(rest) => return Some(Path::new(OsStr::from_bytes(rest))),
            Plain::NotBelow => return None,
            Plain::Unknown => {}
        }
    }
    path.strip_prefix(base).ok()
}

/// What the bytes of two Unix paths tell about the prefix.
#[cfg(unix)]
enum Plain<'a> {
    /// The path is below the base, and this is the rest of the path.
    Below(&'a [u8]),
    NotBelow,
    /// Only [`Path::strip_prefix`] can tell.
    Unknown,
}

#[cfg(unix)]
fn strip_plain<'a>(path: &'a [u8], base: &[u8]) -> Plain<'a> {
    use crate::path_cmp::{first_difference, plain_component};

    let difference = match first_difference(path, base) {
        Some(index) => index,
        None if base.len() == path.len() => return Plain::Below(b""),
        None if base.len() >= path.len() || matches!(base.last(), None | Some(b'/')) => {
            return Plain::Unknown;
        }
        None if path[base.len()] == b'/' => {
            let rest = &path[base.len() + 1..];
            let last = rest
                .iter()
                .rposition(|&byte| byte == b'/')
                .map_or(rest, |separator| &rest[separator + 1..]);
            return if plain_component(rest).is_some() && !matches!(last, b"" | b".") {
                Plain::Below(rest)
            } else {
                Plain::Unknown
            };
        }
        None => base.len(),
    };
    let start = path[..difference]
        .iter()
        .rposition(|&byte| byte == b'/')
        .map_or(0, |separator| separator + 1);
    if plain_component(&path[start..]).is_some() && plain_component(&base[start..]).is_some() {
        Plain::NotBelow
    } else {
        Plain::Unknown
    }
}

#[cfg(test)]
mod tests {
    use super::strip_path_prefix;
    use std::path::{Path, PathBuf};

    fn assert_same_result(path: &Path, base: &Path) {
        assert_eq!(
            strip_path_prefix(path, base).map(Path::as_os_str),
            path.strip_prefix(base).ok().map(Path::as_os_str),
            "{path:?} below {base:?}"
        );
    }

    /// Repeated, leading and trailing separators, `.` and `..` components, and
    /// names that start with the name of the base.
    #[test]
    #[cfg_attr(miri, ignore = "the pairs take too long under Miri")]
    fn every_short_path_has_the_strip_prefix_result() {
        const ALPHABET: &[char] = &['/', '.', 'a', 'b'];
        let mut paths = vec![String::new()];
        let mut from = 0;
        for _ in 0..5 {
            let to = paths.len();
            for index in from..to {
                for character in ALPHABET {
                    paths.push(format!("{}{character}", paths[index]));
                }
            }
            from = to;
        }
        for path in &paths {
            for base in &paths {
                assert_same_result(Path::new(path), Path::new(base));
            }
        }
    }

    #[test]
    fn windows_path_forms_have_the_strip_prefix_result() {
        let paths: Vec<PathBuf> = [
            r"C:\a\b",
            r"c:\a",
            r"C:\a",
            r"C:/a",
            r"C:\a\",
            r"C:\",
            r"C:",
            r"D:\a",
            r"\a",
            r"\\server\share\a",
            r"\\server\share",
            r"\\?\C:\a\b",
            r"\\?\C:\a",
        ]
        .iter()
        .map(PathBuf::from)
        .collect();
        for path in &paths {
            for base in &paths {
                assert_same_result(path, base);
            }
        }
    }
}
