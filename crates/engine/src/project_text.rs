//! Reads of project files that a change names.
//!
//! Git names each changed file, also a committed link that source discovery
//! skips. A reader of a changed file therefore repeats the checks of
//! discovery: the file must resolve inside the read scope of the project, be
//! a regular file and fit the size limit.

use std::path::Path;

pub use fallow_io::read_guard::read_regular_text;
use fallow_io::read_guard::{ReadRefusal, read_to_string_inside};

/// Read `path` as text when it resolves inside the read scope of `root` (see
/// [`fallow_config::project_scope_base`]), is a regular file and has at most
/// `max_bytes` bytes (see [`read_limit`]).
///
/// # Errors
///
/// Returns a [`ReadRefusal`] when a check fails, the read fails, or the
/// content is not valid UTF-8. The refusal never contains file content.
pub fn read_project_text(
    root: &Path,
    path: &Path,
    max_bytes: Option<u64>,
) -> Result<String, ReadRefusal> {
    let base = fallow_config::project_scope_base(root);
    read_to_string_inside(&base, &root.join(path), read_limit(path, max_bytes))
}

/// The size limit of the read of `path`. `None` is no limit, as for
/// `--max-file-size 0`. A declaration file has no limit, because discovery
/// does not skip it for its size.
#[must_use]
pub fn read_limit(path: &Path, max_bytes: Option<u64>) -> u64 {
    max_bytes
        .filter(|_| !fallow_graph::graph::is_declaration_file_path(path))
        .unwrap_or(u64::MAX)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn reads_project_files_only() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap().join("project");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("package.json"), "{}").unwrap();
        std::fs::write(root.join("src/a.ts"), "export {};").unwrap();
        std::fs::write(root.join("src/types.d.ts"), "export {};").unwrap();
        std::fs::write(root.join("../outside.ts"), "export {};").unwrap();
        symlink("a.ts", root.join("src/inside.ts")).unwrap();
        symlink("../../outside.ts", root.join("src/outside.ts")).unwrap();
        let read = |name: &str, limit| read_project_text(&root, &root.join(name), limit);

        assert_eq!(read("src/a.ts", None).unwrap(), "export {};");
        assert_eq!(read("src/types.d.ts", Some(9)).unwrap(), "export {};");
        assert_eq!(read("src/inside.ts", Some(10)).unwrap(), "export {};");
        for (name, limit) in [("src/a.ts", Some(9)), ("src/outside.ts", None)] {
            let refusal = read(name, limit).unwrap_err();
            assert!(!refusal.is_not_found(), "{name}: {refusal}");
        }
        assert!(read("src/none.ts", None).unwrap_err().is_not_found());
    }
}
