//! A report file that gets its content only when the report is complete.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;

/// A longer report moves from memory to a temp file.
const MEMORY_LIMIT: usize = 1024 * 1024;

/// The longest report that goes back to memory after its temp file fails. A
/// report only has a temp file above [`MEMORY_LIMIT`], so this limit is higher.
const RECOVERY_LIMIT: u64 = 64 * 1024 * 1024;

/// A report in progress. Write the content, then call [`Self::commit`].
///
/// The destination keeps its old content until the commit, so a report that
/// reads its source lines during the write can replace one of those source
/// files. The commit writes into the open file and never renames another file
/// over it. The file keeps its owner, permissions, access control list and
/// hard links. Without a commit, the destination stays as it was.
pub struct StagedFile(Option<Stage>);

enum Stage {
    /// A device or a named pipe takes the content directly.
    Direct(File),
    Held {
        destination: Destination,
        content: Content,
    },
}

struct Destination {
    file: File,
    /// The path of a file that did not exist before this report.
    created: Option<PathBuf>,
}

enum Content {
    Memory {
        bytes: Vec<u8>,
        /// False after a temp file failed, for example on a full disk.
        may_spill: bool,
    },
    /// A temp file without a name, so an interrupted run leaves nothing.
    Temp(File),
}

impl StagedFile {
    /// Write to a device or a named pipe, which has no old content to keep.
    #[must_use]
    pub const fn direct(file: File) -> Self {
        Self(Some(Stage::Direct(file)))
    }

    /// Replace the content of `file`, which is open for writing and not
    /// truncated. `created` is its path when the open call created it. A
    /// report that fails then removes the file again.
    #[must_use]
    pub const fn replacing(file: File, created: Option<PathBuf>) -> Self {
        Self(Some(Stage::Held {
            destination: Destination { file, created },
            content: Content::Memory {
                bytes: Vec::new(),
                may_spill: true,
            },
        }))
    }

    /// Write the content to the destination. Later writes have no effect.
    ///
    /// # Errors
    ///
    /// Returns the error of the write. When the destination has no room for
    /// the content, it keeps its old content.
    pub fn commit(&mut self) -> io::Result<()> {
        match self.0.take() {
            None => Ok(()),
            Some(Stage::Direct(mut file)) => file.flush(),
            Some(Stage::Held {
                mut destination,
                content,
            }) => {
                let result = match content {
                    Content::Memory { bytes, .. } => {
                        replace_content(&mut io::Cursor::new(bytes), &mut destination.file)
                    }
                    Content::Temp(mut temp) => replace_content(&mut temp, &mut destination.file),
                };
                if result.is_err() {
                    destination.discard();
                }
                result
            }
        }
    }

    /// Drop the content and leave the destination as it was before the
    /// report. Later writes have no effect.
    pub fn discard(&mut self) {
        if let Some(Stage::Held { destination, .. }) = self.0.take() {
            destination.discard();
        }
    }
}

impl Drop for StagedFile {
    fn drop(&mut self) {
        self.discard();
    }
}

impl Write for StagedFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match &mut self.0 {
            None => Ok(buf.len()),
            Some(Stage::Direct(file)) => file.write(buf),
            Some(Stage::Held { content, .. }) => content.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match &mut self.0 {
            Some(Stage::Direct(file)) => file.flush(),
            None | Some(Stage::Held { .. }) => Ok(()),
        }
    }
}

impl Destination {
    /// Remove a file that this report created. Another process can fill or
    /// replace the file in the meantime, so remove only an empty regular file.
    fn discard(self) {
        let Self { file, created } = self;
        drop(file);
        if let Some(path) = created
            && path
                .symlink_metadata()
                .is_ok_and(|meta| meta.is_file() && meta.len() == 0)
        {
            let _ = std::fs::remove_file(path);
        }
    }
}

impl Content {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if let Self::Memory {
            bytes,
            may_spill: may_spill @ true,
        } = self
            && bytes.len().saturating_add(buf.len()) > MEMORY_LIMIT
        {
            match spill(bytes) {
                Ok(temp) => *self = Self::Temp(temp),
                Err(_) => *may_spill = false,
            }
        }
        match self {
            Self::Memory { bytes, .. } => bytes.write(buf),
            Self::Temp(temp) => match temp.write(buf) {
                Err(error) if error.kind() != io::ErrorKind::Interrupted => {
                    // The disk of the temp file can be full while the
                    // destination still has room. A longer report fails
                    // here, so it does not fill the memory.
                    let needed = temp.metadata()?.len().saturating_add(buf.len() as u64);
                    if needed > RECOVERY_LIMIT {
                        return Err(error);
                    }
                    let mut bytes = Vec::new();
                    temp.rewind()?;
                    temp.read_to_end(&mut bytes)?;
                    bytes.extend_from_slice(buf);
                    *self = Self::Memory {
                        bytes,
                        may_spill: false,
                    };
                    Ok(buf.len())
                }
                result => result,
            },
        }
    }
}

fn spill(bytes: &[u8]) -> io::Result<File> {
    let mut temp = tempfile::tempfile()?;
    temp.write_all(bytes)?;
    Ok(temp)
}

/// Write `content` into `file` in place.
///
/// The part that makes the file longer goes first, after the old content.
/// When the disk has no room for it, the old content is still complete. The
/// rest then overwrites space that the file already has.
fn replace_content(content: &mut (impl Read + Seek), file: &mut File) -> io::Result<()> {
    let old_len = file.metadata()?.len();
    let new_len = content.seek(SeekFrom::End(0))?;
    if new_len > old_len {
        content.seek(SeekFrom::Start(old_len))?;
        file.seek(SeekFrom::Start(old_len))?;
        if let Err(error) = io::copy(content, file) {
            let _ = file.set_len(old_len);
            return Err(error);
        }
    }
    content.rewind()?;
    file.rewind()?;
    io::copy(&mut content.take(old_len.min(new_len)), file)?;
    file.set_len(new_len)
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;
    use std::path::Path;

    use super::{Content, Destination, MEMORY_LIMIT, RECOVERY_LIMIT, Stage, StagedFile};

    fn read(path: &Path) -> Vec<u8> {
        std::fs::read(path).unwrap()
    }

    fn staged(path: &Path) -> StagedFile {
        let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        StagedFile::replacing(file, None)
    }

    /// The sizes cover a report that is shorter than the old content, longer
    /// than it, and too long for memory.
    #[cfg_attr(miri, ignore = "the filesystem is blocked by Miri isolation")]
    #[test]
    fn a_commit_writes_the_content_into_the_same_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("report");
        let link = dir.path().join("link");
        std::fs::write(&path, "old content").unwrap();
        std::fs::hard_link(&path, &link).unwrap();

        let long: Vec<u8> = (0..=250u8).cycle().take(MEMORY_LIMIT * 2).collect();
        for content in [&b"new"[..], b"a longer report", &long, b"", b"end"] {
            let old = read(&path);
            let mut staged = staged(&path);
            for chunk in content.chunks(64 * 1024) {
                staged.write_all(chunk).unwrap();
            }
            assert!(read(&path) == old, "the old content stays until the commit");
            staged.commit().unwrap();
            assert!(read(&path) == content, "{} bytes", content.len());
            assert!(read(&link) == content, "the hard link stays");
        }
    }

    #[cfg_attr(miri, ignore = "the filesystem is blocked by Miri isolation")]
    #[test]
    fn a_report_without_a_commit_leaves_the_destination_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("report");
        std::fs::write(&path, "old").unwrap();
        staged(&path).write_all(b"cut").unwrap();
        assert_eq!(read(&path), b"old");

        let new = dir.path().join("new");
        let created =
            || StagedFile::replacing(std::fs::File::create(&new).unwrap(), Some(new.clone()));
        created().write_all(b"cut").unwrap();
        assert!(!new.exists());

        let mut report = created();
        std::fs::write(&new, "the report of another process").unwrap();
        report.discard();
        assert!(new.exists());
    }

    /// A read-only handle stands for a temp file on a full disk.
    #[cfg_attr(miri, ignore = "the filesystem is blocked by Miri isolation")]
    #[test]
    fn a_temp_file_that_fails_gives_its_content_back_to_memory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("report");
        let temp = dir.path().join("temp");
        std::fs::write(&temp, "first ").unwrap();
        let mut staged = StagedFile(Some(Stage::Held {
            destination: Destination {
                file: std::fs::File::create(&path).unwrap(),
                created: None,
            },
            content: Content::Temp(std::fs::File::open(&temp).unwrap()),
        }));
        staged.write_all(b"second").unwrap();
        staged.commit().unwrap();
        assert_eq!(read(&path), b"first second");
    }

    #[cfg_attr(miri, ignore = "the filesystem is blocked by Miri isolation")]
    #[test]
    fn a_long_temp_file_that_fails_does_not_go_back_to_memory() {
        let dir = tempfile::tempdir().unwrap();
        let temp = dir.path().join("temp");
        std::fs::File::create(&temp)
            .unwrap()
            .set_len(RECOVERY_LIMIT)
            .unwrap();
        let mut content = Content::Temp(std::fs::File::open(&temp).unwrap());
        assert!(content.write(b"more").is_err());
        assert!(matches!(content, Content::Temp(_)));
    }
}
