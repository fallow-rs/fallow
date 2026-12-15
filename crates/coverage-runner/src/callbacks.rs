//! Host hooks for an interactive command on its dispatch thread.
use fallow_engine::resolved_run::ResolvedRun;
use fallow_output::OutputFormat;
use fallow_output::host::{HostContext, run_facts::FailureReason};
use std::cell::RefCell;
use std::path::{Path, PathBuf};

type ResolvedHook = fn(&ResolvedRun, Option<&Path>, OutputFormat, bool);

#[derive(Clone, Copy, Default)]
pub struct HostCallbacks {
    pub failure: Option<fn(FailureReason)>,
    pub resolved: Option<ResolvedHook>,
}
thread_local! {
    static ACTIVE: RefCell<(PathBuf, HostCallbacks)> = RefCell::default();
}

pub struct Guard((PathBuf, HostCallbacks));
impl Drop for Guard {
    fn drop(&mut self) {
        ACTIVE.set(std::mem::take(&mut self.0));
    }
}
pub fn bind(host: &HostContext, hooks: HostCallbacks) -> Guard {
    Guard(ACTIVE.replace((host.core_path.clone(), hooks)))
}
pub fn failure(reason: FailureReason) {
    if let Some(hook) = ACTIVE.with_borrow(|a| a.1.failure) {
        hook(reason);
    }
}
pub fn resolved(run: &ResolvedRun, path: Option<&Path>, output: OutputFormat, quiet: bool) {
    if let Some(hook) = ACTIVE.with_borrow(|a| a.1.resolved) {
        hook(run, path, output, quiet);
    }
}
pub fn core_path() -> std::io::Result<PathBuf> {
    let path = ACTIVE.with_borrow(|a| a.0.clone());
    if path.is_absolute() {
        Ok(path)
    } else {
        Err(std::io::Error::other("Missing host executable"))
    }
}
