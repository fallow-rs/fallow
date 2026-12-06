//! Pause points inside the cross-process race windows of the reusable audit
//! cache. A test installs a hook that acts as a second process at one point,
//! so each race runs in a fixed order on the real file system. Outside
//! `cfg(test)` the points compile to nothing.

use std::path::Path;

/// A race window of the reusable audit cache protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RacePoint {
    /// A sidecar open probed the path and has not opened or created it yet.
    SidecarProbed,
    /// A lock acquirer opened the lock file and has not taken the flock yet.
    LockOpened,
    /// A sweep decided to remove an entry and has not taken its lock yet.
    RemovalDecided,
}

#[cfg(test)]
type Hook = Box<dyn FnMut(RacePoint, &Path)>;

#[cfg(test)]
thread_local! {
    static HOOK: std::cell::RefCell<Option<Hook>> = const { std::cell::RefCell::new(None) };
}

/// Run the hook of the current test thread. The hook is taken out while it
/// runs, so the cache code that it calls does not fire it again.
#[cfg(test)]
pub(super) fn race_point(point: RacePoint, path: &Path) {
    let Some(mut hook) = HOOK.with(|slot| slot.borrow_mut().take()) else {
        return;
    };
    hook(point, path);
    HOOK.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.is_none() {
            *slot = Some(hook);
        }
    });
}

#[cfg(not(test))]
#[inline]
pub(super) const fn race_point(_point: RacePoint, _path: &Path) {}

/// Removes the hook of the current test thread when dropped.
#[cfg(test)]
pub(super) struct HookGuard;

#[cfg(test)]
impl Drop for HookGuard {
    fn drop(&mut self) {
        HOOK.with(|slot| slot.borrow_mut().take());
    }
}

/// Install `hook` for the current test thread until the guard drops.
#[cfg(test)]
pub(super) fn install_race_hook(hook: impl FnMut(RacePoint, &Path) + 'static) -> HookGuard {
    HOOK.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
    HookGuard
}
