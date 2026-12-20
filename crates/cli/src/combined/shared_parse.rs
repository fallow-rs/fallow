//! The duplication pass of a combined run that uses the parse of the
//! dead-code pass.

use std::process::ExitCode;
use std::sync::Mutex;

use fallow_engine::discover::DiscoveredFile;
use fallow_engine::duplication::{AuditDupeDeltaSlot, SharedParseTokens};
use fallow_types::discover::DiscoveredSymlinks;

use crate::check::DuplicationOnSharedParse;
use crate::duplication::{DuplicationOptions, DuplicationResult};

type SharedWalk = (Vec<DiscoveredFile>, DiscoveredSymlinks);

/// The duplication pass that the dead-code pass runs after its parse, beside
/// its module graph. The parse gives the duplication tokens of each
/// JavaScript or TypeScript file. Uncached focused runs keep only token hashes
/// for non-focus files and hydrate surviving clone candidates from disk.
pub struct CombinedDuplicationOnParse<'a> {
    duplication_opts: DuplicationOptions<'a>,
    worker: crate::run_facts::Worker,
    tokens: SharedParseTokens,
    delta_slot: Option<&'a AuditDupeDeltaSlot>,
    walk: Mutex<Option<SharedWalk>>,
    result: Mutex<Option<Result<DuplicationResult, ExitCode>>>,
}

impl<'a> CombinedDuplicationOnParse<'a> {
    pub fn new(duplication_opts: DuplicationOptions<'a>) -> Self {
        Self::with_walk_and_delta_slot(duplication_opts, None, None)
    }

    pub fn with_walk_and_delta_slot(
        duplication_opts: DuplicationOptions<'a>,
        walk: Option<SharedWalk>,
        delta_slot: Option<&'a AuditDupeDeltaSlot>,
    ) -> Self {
        let tokens = crate::duplication::shared_parse_tokens(
            &duplication_opts,
            walk.as_ref().map(|(files, _)| files.len()),
        );
        Self {
            duplication_opts,
            worker: crate::run_facts::Worker::capture(),
            tokens,
            delta_slot,
            walk: Mutex::new(walk),
            result: Mutex::new(None),
        }
    }

    /// Give the pass the file walk and symlink state of the run.
    pub fn set_walk(&self, walk: Option<SharedWalk>) {
        if let Ok(mut slot) = self.walk.lock() {
            *slot = walk;
        }
    }

    /// The result of the pass. When the dead-code pass did not run it, for
    /// example because its session reused an earlier parse, the pass runs
    /// here on its own parse.
    pub fn finish(&self) -> Result<DuplicationResult, ExitCode> {
        if let Some(result) = self.result.lock().ok().and_then(|mut slot| slot.take()) {
            return result;
        }
        match self.take_walk() {
            Some((files, symlinks)) => crate::duplication::execute_duplication_with_files(
                &self.duplication_opts,
                files,
                symlinks,
            ),
            None => crate::duplication::execute_duplication(&self.duplication_opts),
        }
    }

    fn take_walk(&self) -> Option<SharedWalk> {
        self.walk.lock().ok().and_then(|mut slot| slot.take())
    }
}

impl DuplicationOnSharedParse for CombinedDuplicationOnParse<'_> {
    fn tokens(&self) -> &SharedParseTokens {
        &self.tokens
    }

    fn run(&self) {
        let Some((files, symlinks)) = self.take_walk() else {
            return;
        };
        let result = self.worker.collect(|| {
            crate::duplication::analysis::execute_duplication_sharing_parse_with_delta(
                &self.duplication_opts,
                files,
                symlinks,
                &self.tokens,
                self.delta_slot,
            )
        });
        if let Ok(mut slot) = self.result.lock() {
            *slot = Some(result);
        }
    }
}
