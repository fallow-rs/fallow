//! One whole-file overlay written inside an authored run directory.
//!
//! Each overlay run writes `<run dir>/overlays/<index>/<source path>` with the
//! patched source text immediately before starting its companion process, and
//! drops the guard immediately after the process exits. At most `concurrency`
//! overlay files exist at one time, and the enclosing
//! [`super::authored_run_dir::AuthoredRunDir`] guarantees signal and crash
//! cleanup of the whole `overlays/` tree.
//!
//! Every directory creation and file open avoids following symlinks, and the
//! slot directory is created exclusively for each attempt so an existing link
//! cannot redirect writes or cleanup outside the run directory.

use std::fs;
use std::io::{self, Write as _};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use super::companion_temp::{create_private_dir, private_options, remove_dir};

/// How many times drop tries to remove the overlay slot directory. A killed
/// runner child can hold a handle briefly on Windows or under load.
const REMOVE_ATTEMPTS: u32 = 5;
const REMOVE_PAUSE: Duration = Duration::from_millis(50);

/// One active whole-file overlay on disk. Drop deletes its slot directory.
#[derive(Debug)]
pub struct OverlayFile {
    overlays_root: PathBuf,
    slot_dir: PathBuf,
    /// Run-dir-relative path (`overlays/<index>/<source_path>`), with `/`
    /// separators for the companion `init.path_map`.
    relative: String,
}

fn is_contained(path: &str) -> bool {
    !path.is_empty()
        && Path::new(path)
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}

/// True when `path` is a real directory and not a symbolic link.
fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_dir())
}

/// Ensures `dir` exists as a private real directory without following a
/// symbolic link.
fn ensure_real_dir(dir: &Path) -> io::Result<()> {
    match create_private_dir(dir) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            if is_real_dir(dir) {
                Ok(())
            } else {
                Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "overlay directory component is not a real directory",
                ))
            }
        }
        Err(error) => Err(error),
    }
}

impl OverlayFile {
    /// Writes `patched_code` to `<run_dir>/overlays/<index>/<source_path>`
    /// using private directories and no-follow exclusive file creation.
    ///
    /// # Errors
    ///
    /// Returns an error if `source_path` leaves the run directory, if any path
    /// segment is a symbolic link, if the slot already exists, or if any
    /// filesystem operation fails.
    pub fn write(
        run_dir: &Path,
        index: usize,
        source_path: &str,
        patched_code: &str,
    ) -> Result<Self, String> {
        if !is_contained(source_path) {
            return Err("overlay path must stay inside the run directory".to_owned());
        }
        if !is_real_dir(run_dir) {
            return Err("overlay run directory is missing or is a symbolic link".to_owned());
        }
        let overlays_root = run_dir.join("overlays");
        ensure_real_dir(&overlays_root)
            .map_err(|_| "cannot prepare the overlay root directory".to_owned())?;
        let slot_dir = overlays_root.join(index.to_string());
        create_private_dir(&slot_dir)
            .map_err(|_| "cannot create the exclusive overlay slot directory".to_owned())?;
        if let Err(message) = write_inside_slot(&slot_dir, source_path, patched_code) {
            let _ = remove_dir(&slot_dir);
            return Err(message);
        }
        let relative = format!("overlays/{index}/{source_path}");
        Ok(Self {
            overlays_root,
            slot_dir,
            relative,
        })
    }

    /// Run-dir-relative path (`overlays/<index>/<source_path>`) for
    /// `InitRequest::path_map`.
    #[must_use]
    pub fn relative_path(&self) -> &str {
        &self.relative
    }
}

fn write_inside_slot(slot_dir: &Path, source_path: &str, patched_code: &str) -> Result<(), String> {
    let rel = Path::new(source_path);
    let mut current = slot_dir.to_path_buf();
    if let Some(parent) = rel.parent() {
        for component in parent.components() {
            let Component::Normal(segment) = component else {
                return Err("overlay path must stay inside the run directory".to_owned());
            };
            current.push(segment);
            ensure_real_dir(&current)
                .map_err(|_| "cannot create an overlay subdirectory".to_owned())?;
        }
    }
    let Some(file_name) = rel.file_name() else {
        return Err("overlay path has no file name".to_owned());
    };
    let file_path = current.join(file_name);
    let mut file = private_options()
        .create_new(true)
        .open(&file_path)
        .map_err(|_| "cannot create the overlay file".to_owned())?;
    file.write_all(patched_code.as_bytes())
        .map_err(|_| "cannot write the overlay file".to_owned())?;
    Ok(())
}

impl Drop for OverlayFile {
    fn drop(&mut self) {
        if !is_real_dir(&self.overlays_root) || !is_real_dir(&self.slot_dir) {
            return;
        }
        let _ = (0..REMOVE_ATTEMPTS).any(|attempt| {
            if attempt > 0 {
                std::thread::sleep(REMOVE_PAUSE);
            }
            is_real_dir(&self.slot_dir) && remove_dir(&self.slot_dir)
        });
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "tests unwrap to keep assertions short")]
mod tests {
    use super::*;

    #[test]
    fn overlay_file_exists_only_until_drop() {
        let run_dir = tempfile::tempdir().unwrap();
        let path = run_dir.path().join("overlays/0/src/retry.ts");
        {
            let guard = OverlayFile::write(
                run_dir.path(),
                0,
                "src/retry.ts",
                "export const LIMIT = 4;\n",
            )
            .unwrap();
            assert_eq!(guard.relative_path(), "overlays/0/src/retry.ts");
            assert!(path.is_file());
            assert_eq!(
                fs::read_to_string(&path).unwrap(),
                "export const LIMIT = 4;\n"
            );
        }
        assert!(!path.exists());
        assert!(!run_dir.path().join("overlays/0").exists());
    }

    #[test]
    fn overlay_file_refuses_escaping_paths() {
        let run_dir = tempfile::tempdir().unwrap();
        for bad in ["", "../escape.ts", "/abs/path.ts", "a/../../escape.ts"] {
            assert!(
                OverlayFile::write(run_dir.path(), 0, bad, "x").is_err(),
                "{bad} must fail"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn overlay_file_refuses_symlink_overlays_dir() {
        let run_dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), run_dir.path().join("overlays")).unwrap();
        assert!(OverlayFile::write(run_dir.path(), 0, "src/retry.ts", "x").is_err());
        assert!(
            !outside.path().join("0/src/retry.ts").exists(),
            "must not write through a symlink"
        );
    }
}
