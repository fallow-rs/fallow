//! Shared parsed modules and persistent type-aware sessions across MCP calls.
//!
//! The server installs one parsed-module store and one bounded type-aware
//! session pool for the process. Repeated calls on an unchanged project reuse
//! parsed modules from memory and keep the TypeScript companion warm instead of
//! reloading `ts.Program` on every request. Code Mode calls use the same stores
//! when the host runs analysis in process.

use std::ffi::OsString;
use std::sync::Arc;

use fallow_engine::warm_parse::{self, WarmParseLimits, WarmParseStore};
use fallow_type_aware::{WarmTypeAwarePool, WarmTypeAwarePoolLimits, install_session_pool};

/// Set this variable to `0`, `false`, `off` or `no` to turn the stores off.
pub const WARM_SESSION_ENV: &str = "FALLOW_MCP_WARM_SESSION";

/// Guard that uninstalls the warm stores and terminates pooled sidecars on drop.
pub struct WarmSessionGuard;

impl Drop for WarmSessionGuard {
    fn drop(&mut self) {
        shutdown();
    }
}

/// Install the warm parse store and warm type-aware session pool unless
/// [`WARM_SESSION_ENV`] turns them off.
pub fn install_from_env() -> WarmSessionGuard {
    install(enabled_from(|name| std::env::var_os(name)));
    WarmSessionGuard
}

/// Clear both warm stores and terminate every pooled type-aware sidecar process.
pub fn shutdown() {
    install_session_pool(None);
    warm_parse::install(None);
}

fn install(enabled: bool) {
    warm_parse::install(enabled.then(|| Arc::new(WarmParseStore::new(WarmParseLimits::default()))));
    install_session_pool(
        enabled.then(|| Arc::new(WarmTypeAwarePool::new(WarmTypeAwarePoolLimits::default()))),
    );
}

/// Whether the store is on, from a variable lookup. An unset or empty value
/// keeps it on.
fn enabled_from(lookup: impl Fn(&str) -> Option<OsString>) -> bool {
    let Some(value) = lookup(WARM_SESSION_ENV) else {
        return true;
    };
    let value = value.to_string_lossy().trim().to_ascii_lowercase();
    !matches!(value.as_str(), "0" | "false" | "off" | "no")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_store_is_on_unless_the_variable_turns_it_off() {
        let with = |value: Option<&str>| {
            enabled_from(|name| {
                assert_eq!(name, WARM_SESSION_ENV);
                value.map(OsString::from)
            })
        };

        assert!(with(None));
        assert!(with(Some("")));
        assert!(with(Some("1")));
        assert!(with(Some("on")));
        for off in ["0", "false", "FALSE", " off ", "no"] {
            assert!(!with(Some(off)), "`{off}` turns the store off");
        }
    }
}
