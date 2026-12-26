//! Non-test source files reachable only from test-side files.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::output_dead_code::TestImporters;
use crate::serde_path;

/// A non-test source file that is not reachable from any production entry
/// point, while at least one test-side file reaches it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TestOnlyFile {
    /// Non-test source file reachable only from tests.
    #[serde(serialize_with = "serde_path::serialize")]
    pub path: PathBuf,
    /// The test-side files that reach this file.
    pub test_importers: TestImporters,
    /// True when each test-side importer is in the directory of this file or
    /// in a `__tests__` directory directly below it.
    pub colocated_only: bool,
}

impl TestOnlyFile {
    /// The message of the finding, for example `file is reachable only from 2
    /// test-side files`.
    #[must_use]
    pub fn message(&self) -> String {
        let count = self.test_importers.files.len() + self.test_importers.remaining;
        let noun = if count == 1 { "file" } else { "files" };
        format!("file is reachable only from {count} test-side {noun}")
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn file(importers: usize) -> TestOnlyFile {
        TestOnlyFile {
            path: PathBuf::from("src/legacy.ts"),
            test_importers: TestImporters::from_files(
                (0..importers)
                    .map(|index| PathBuf::from(format!("src/{index}.test.ts")))
                    .collect(),
            )
            .expect("at least one importer"),
            colocated_only: true,
        }
    }

    #[test]
    fn message_counts_every_importer() {
        assert_eq!(
            file(1).message(),
            "file is reachable only from 1 test-side file"
        );
        assert_eq!(
            file(7).message(),
            "file is reachable only from 7 test-side files"
        );
    }
}
