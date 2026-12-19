//! A report file that gets its content only when the report is complete.

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use tempfile::NamedTempFile;

use super::{
    CheckedTarget, WriteFailure, WriteTarget, absolute_and_scope, check_target, open_no_follow,
    open_no_follow_keeping_content, open_null_device, open_stream, same_owner_and_one_link,
};

/// A report in progress. Write the content, then call [`Self::commit`].
///
/// The destination keeps its old content until the commit, so a report that
/// reads its source lines during the write can replace one of those source
/// files. When the write or the commit fails, the destination is empty: a
/// consumer then reads neither a cut report nor the report of an earlier run.
pub struct StagedFile(Option<Stage>);

enum Stage {
    /// A device or a named pipe takes the content directly.
    Direct(File),
    Temp {
        temp: NamedTempFile,
        destination: PathBuf,
    },
    /// The content when no directory takes a temp file, for example in a
    /// container with a read-only file system and one writable mount.
    Memory {
        content: Vec<u8>,
        destination: PathBuf,
    },
}

/// Start a report for `path`, after the checks of [`super::create_file`]. A
/// missing file is created empty, and an existing file keeps its content.
///
/// # Errors
///
/// Returns the errors of [`super::create_file`].
pub fn stage_file(path: &Path, target: WriteTarget) -> Result<StagedFile, WriteFailure> {
    let (absolute, scope) = absolute_and_scope(path, target);
    let stage = match check_target(path, &absolute, scope)? {
        CheckedTarget::NullDevice => open_null_device().map(Stage::Direct),
        CheckedTarget::Stream(resolved) => open_stream(&resolved).map(Stage::Direct),
        CheckedTarget::File(resolved) => open_no_follow_keeping_content(&resolved)
            .map(|_| stage_content(&resolved, || temp_file_for(&resolved))),
    };
    Ok(StagedFile(Some(stage.map_err(WriteFailure::File)?)))
}

fn stage_content(destination: &Path, temp: impl FnOnce() -> io::Result<NamedTempFile>) -> Stage {
    let destination = destination.to_path_buf();
    match temp() {
        Ok(temp) => Stage::Temp { temp, destination },
        Err(_) => Stage::Memory {
            content: Vec::new(),
            destination,
        },
    }
}

/// A temp file beside `destination`, or in the system temp directory when the
/// directory of `destination` takes no new file.
fn temp_file_for(destination: &Path) -> io::Result<NamedTempFile> {
    let mut prefix = destination.file_name().unwrap_or_default().to_os_string();
    prefix.push(".");
    let mut builder = tempfile::Builder::new();
    builder.prefix(&prefix).suffix(".tmp");
    destination
        .parent()
        .map_or_else(
            || Err(io::ErrorKind::NotFound.into()),
            |dir| builder.tempfile_in(dir),
        )
        .or_else(|_| builder.tempfile())
}

impl StagedFile {
    /// Move the content to the destination.
    ///
    /// # Errors
    ///
    /// Returns the error of the write. The destination is then empty.
    pub fn commit(mut self) -> io::Result<()> {
        let (result, destination) = match self.0.take() {
            None => return Ok(()),
            Some(Stage::Direct(mut file)) => return file.flush(),
            Some(Stage::Temp { temp, destination }) => (publish(temp, &destination), destination),
            Some(Stage::Memory {
                content,
                destination,
            }) => (
                copy_in_place(&mut content.as_slice(), &destination),
                destination,
            ),
        };
        result.inspect_err(|_| empty(&destination))
    }
}

impl Write for StagedFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match &mut self.0 {
            None => Ok(buf.len()),
            Some(Stage::Direct(file)) => file.write(buf),
            Some(Stage::Temp { temp, .. }) => temp.write(buf),
            Some(Stage::Memory { content, .. }) => content.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match &mut self.0 {
            None | Some(Stage::Memory { .. }) => Ok(()),
            Some(Stage::Direct(file)) => file.flush(),
            Some(Stage::Temp { temp, .. }) => temp.flush(),
        }
    }
}

impl Drop for StagedFile {
    fn drop(&mut self) {
        if let Some(Stage::Temp { destination, .. } | Stage::Memory { destination, .. }) = &self.0 {
            empty(destination);
        }
    }
}

/// Rename `temp` over `destination`. Copy the content instead when a rename
/// changes more than the content, or when the system refuses it, for example
/// for a file that a container mounts.
fn publish(temp: NamedTempFile, destination: &Path) -> io::Result<()> {
    let temp = if rename_changes_only_content(&temp, destination) {
        match fallow_io::atomic_file::persist(temp, destination) {
            Ok(()) => return Ok(()),
            Err(error) => error.file,
        }
    } else {
        temp
    };
    copy_in_place(&mut temp.reopen()?, destination)
}

/// Give `temp` the permissions of `destination`, and return whether the two
/// files then differ only in their content. A rename of another file drops
/// the hard links of the destination or changes its owner.
fn rename_changes_only_content(temp: &NamedTempFile, destination: &Path) -> bool {
    let Ok(old) = destination.symlink_metadata() else {
        return false;
    };
    if !old.is_file() || temp.as_file().set_permissions(old.permissions()).is_err() {
        return false;
    }
    temp.as_file()
        .metadata()
        .is_ok_and(|new| same_owner_and_one_link(&old, &new))
}

fn copy_in_place(content: &mut impl Read, destination: &Path) -> io::Result<()> {
    let mut file = open_no_follow(destination)?;
    io::copy(content, &mut file)?;
    file.flush()
}

/// Remove the content of `destination`. The caller already reports the error
/// that made the report incomplete, so an error here adds nothing.
fn empty(destination: &Path) {
    let _ = open_no_follow(destination);
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;
    use std::path::Path;

    use super::{Stage, StagedFile, publish, stage_content};

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn a_report_without_a_temp_file_stays_in_memory_until_the_commit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("report.sarif");
        std::fs::write(&path, "old").unwrap();

        let stage = stage_content(&path, || Err(std::io::ErrorKind::ReadOnlyFilesystem.into()));
        assert!(matches!(stage, Stage::Memory { .. }));
        let mut staged = StagedFile(Some(stage));
        staged.write_all(b"new").unwrap();
        assert_eq!(read(&path), "old");
        staged.commit().unwrap();
        assert_eq!(read(&path), "new");
    }

    /// A path that becomes a symlink during the analysis must not lead the
    /// write to the target of the symlink.
    #[cfg(unix)]
    #[test]
    fn a_destination_swapped_for_a_symlink_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("report.sarif");
        let outside = dir.path().join("outside");
        std::fs::write(&outside, "kept").unwrap();
        std::os::unix::fs::symlink(&outside, &path).unwrap();

        let mut temp = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        temp.write_all(b"new").unwrap();
        assert!(publish(temp, &path).is_err());
        assert_eq!(read(&outside), "kept");
    }
}
