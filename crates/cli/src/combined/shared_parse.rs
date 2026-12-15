//! The duplication pass of a combined run that uses the parse of the
//! dead-code pass.

use std::process::ExitCode;
use std::sync::Mutex;

use fallow_engine::discover::DiscoveredFile;
use fallow_engine::duplicates::{AuditDupeDeltaSlot, SharedParseTokens};

use crate::check::DupesOnSharedParse;
use crate::dupes::{DupesOptions, DupesResult};

/// The duplication pass that the dead-code pass runs after its parse, beside
/// its module graph. The parse gives the duplication tokens of each
/// JavaScript or TypeScript file. Uncached focused runs keep only token hashes
/// for non-focus files and hydrate surviving clone candidates from disk.
pub struct CombinedDupesOnParse<'a> {
    dupes_opts: DupesOptions<'a>,
    worker: crate::run_facts::Worker,
    tokens: SharedParseTokens,
    delta_slot: Option<&'a AuditDupeDeltaSlot>,
    files: Mutex<Option<Vec<DiscoveredFile>>>,
    result: Mutex<Option<Result<DupesResult, ExitCode>>>,
}

impl<'a> CombinedDupesOnParse<'a> {
    pub fn new(dupes_opts: DupesOptions<'a>) -> Self {
        Self::with_files_and_delta_slot(dupes_opts, None, None)
    }

    pub fn with_files_and_delta_slot(
        dupes_opts: DupesOptions<'a>,
        files: Option<Vec<DiscoveredFile>>,
        delta_slot: Option<&'a AuditDupeDeltaSlot>,
    ) -> Self {
        let tokens = crate::dupes::shared_parse_tokens(&dupes_opts, files.as_ref().map(Vec::len));
        Self {
            dupes_opts,
            worker: crate::run_facts::Worker::capture(),
            tokens,
            delta_slot,
            files: Mutex::new(files),
            result: Mutex::new(None),
        }
    }

    /// Give the pass the file walk of the run.
    pub fn set_files(&self, files: Option<Vec<DiscoveredFile>>) {
        if let Ok(mut slot) = self.files.lock() {
            *slot = files;
        }
    }

    /// The result of the pass. When the dead-code pass did not run it, for
    /// example because its session reused an earlier parse, the pass runs
    /// here on its own parse.
    pub fn finish(&self) -> Result<DupesResult, ExitCode> {
        if let Some(result) = self.result.lock().ok().and_then(|mut slot| slot.take()) {
            return result;
        }
        match self.take_files() {
            Some(files) => crate::dupes::execute_dupes_with_files(&self.dupes_opts, files),
            None => crate::dupes::execute_dupes(&self.dupes_opts),
        }
    }

    fn take_files(&self) -> Option<Vec<DiscoveredFile>> {
        self.files.lock().ok().and_then(|mut slot| slot.take())
    }
}

impl DupesOnSharedParse for CombinedDupesOnParse<'_> {
    fn tokens(&self) -> &SharedParseTokens {
        &self.tokens
    }

    fn run(&self) {
        let Some(files) = self.take_files() else {
            return;
        };
        let result = self.worker.collect(|| {
            crate::dupes::analysis::execute_dupes_sharing_parse_with_delta(
                &self.dupes_opts,
                files,
                &self.tokens,
                self.delta_slot,
            )
        });
        if let Ok(mut slot) = self.result.lock() {
            *slot = Some(result);
        }
    }
}
