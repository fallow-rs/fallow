//! Watch transitions. The driver supplies time, root checks and the outcome of
//! installing a watcher. It finishes a refresh before polling for more paths.

use super::{DEBOUNCE_WINDOW, Instant, PathBuf, is_relevant_source};
use rustc_hash::FxHashSet;

#[derive(Default)]
pub(super) struct WatchCore {
    paths: Vec<PathBuf>,
    seen: FxHashSet<PathBuf>,
    last_update: Option<Instant>,
    pub(super) detached: bool,
    retry_reload: bool,
}

pub(super) enum Input {
    Paths(Vec<PathBuf>),
    Absent,
    Present { sources_changed: bool },
    Refreshed(Refresh),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Refresh {
    Installed,
    PreviousConfig,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Session {
    Fresh,
    Reuse,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Effect {
    Detach,
    Changed(Vec<PathBuf>),
    Refresh,
    Analyze(Session),
}

impl WatchCore {
    pub(super) fn contains(&self, path: &std::path::Path) -> bool {
        self.seen.contains(path)
    }

    pub(super) fn ready(&self, now: Instant) -> bool {
        !self.detached
            && self
                .last_update
                .is_some_and(|last| now.duration_since(last) >= DEBOUNCE_WINDOW)
    }

    pub(super) fn step(&mut self, now: Instant, input: Input) -> Vec<Effect> {
        match input {
            Input::Paths(paths) if !self.detached && !paths.is_empty() => {
                self.paths.extend(
                    paths
                        .into_iter()
                        .filter(|path| self.seen.insert(path.clone())),
                );
                self.last_update = Some(now);
            }
            Input::Absent if !self.detached => {
                self.detached = true;
                return vec![Effect::Detach];
            }
            Input::Present { .. } if self.detached => return vec![Effect::Refresh],
            Input::Present { sources_changed } if self.ready(now) => {
                let paths = self.take_batch();
                let reload = self.retry_reload
                    || sources_changed
                    || paths.iter().any(|path| !is_relevant_source(path));
                let next = if reload {
                    Effect::Refresh
                } else {
                    Effect::Analyze(Session::Reuse)
                };
                return vec![Effect::Changed(paths), next];
            }
            Input::Refreshed(result) => {
                self.retry_reload = result != Refresh::Installed;
                if self.detached {
                    if result == Refresh::Failed {
                        return Vec::new();
                    }
                    // A full scan of the reattached root covers all pending paths.
                    self.take_batch();
                    self.detached = false;
                    return vec![Effect::Analyze(Session::Fresh)];
                }
                return vec![Effect::Analyze(if result == Refresh::Installed {
                    Session::Fresh
                } else {
                    Session::Reuse
                })];
            }
            _ => {}
        }
        Vec::new()
    }

    fn take_batch(&mut self) -> Vec<PathBuf> {
        self.last_update = None;
        self.seen.clear();
        std::mem::take(&mut self.paths)
    }
}

#[cfg(test)]
#[path = "watch_model.rs"]
mod model;
