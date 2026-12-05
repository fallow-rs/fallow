//! The duplication pass of a combined run that uses the parse of the
//! dead-code pass.

use std::process::ExitCode;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use fallow_engine::discover::DiscoveredFile;
use fallow_engine::duplicates::SharedParseTokens;

use crate::check::DupesOnSharedParse;
use crate::dupes::{DupesOptions, DupesResult};

/// The duplication pass that the dead-code pass runs after its parse. The
/// parse gives the duplication tokens of each JavaScript or TypeScript file,
/// so the duplication pass does not read or parse these files again.
pub(super) struct CombinedDupesOnParse<'a> {
    dupes_opts: DupesOptions<'a>,
    tokens: SharedParseTokens,
    files: Mutex<Option<Vec<DiscoveredFile>>>,
    result: Mutex<Option<Result<DupesResult, ExitCode>>>,
    elapsed: Mutex<Duration>,
}

impl<'a> CombinedDupesOnParse<'a> {
    pub(super) fn new(dupes_opts: DupesOptions<'a>) -> Self {
        let tokens = crate::dupes::shared_parse_tokens(&dupes_opts);
        Self {
            dupes_opts,
            tokens,
            files: Mutex::new(None),
            result: Mutex::new(None),
            elapsed: Mutex::new(Duration::ZERO),
        }
    }

    /// Give the pass the file walk of the run.
    pub(super) fn set_files(&self, files: Option<Vec<DiscoveredFile>>) {
        if let Ok(mut slot) = self.files.lock() {
            *slot = files;
        }
    }

    /// The result of the pass. When the dead-code pass did not run it, for
    /// example because its session reused an earlier parse, the pass runs
    /// here on its own parse.
    pub(super) fn finish(&self) -> Result<DupesResult, ExitCode> {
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
        let start = Instant::now();
        let result =
            crate::dupes::execute_dupes_sharing_parse(&self.dupes_opts, files, &self.tokens);
        if let Ok(mut elapsed) = self.elapsed.lock() {
            *elapsed = start.elapsed();
        }
        if let Ok(mut slot) = self.result.lock() {
            *slot = Some(result);
        }
    }

    fn elapsed(&self) -> Duration {
        self.elapsed
            .lock()
            .map_or(Duration::ZERO, |elapsed| *elapsed)
    }
}
