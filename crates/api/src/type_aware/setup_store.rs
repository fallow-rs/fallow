//! The user directory that `fallow type-aware setup` installs into.
//!
//! Each install lives in `<store>/<fallow version>/`. The directory holds the
//! unpacked, signature-checked bundle and its `bundle.json` manifest. Discovery
//! checks the store after `FALLOW_TYPE_AWARE_BIN` and the sibling of the
//! active executable. It prefers the install of the running Fallow version.
//! Otherwise it takes the newest install that speaks the same wire protocol, so
//! a Fallow upgrade keeps a working companion until the protocol changes.

#[cfg(test)]
use super::manifest::SIDECAR_PACKAGE;
use super::manifest::WIRE_PROTOCOL_VERSION;
use crate::release_signature::RELEASE_KEYS;
pub use fallow_engine::type_aware_setup::*;
use std::path::{Path, PathBuf};

/// The companion executable of the selected install, when one exists.
#[must_use]
pub fn find_setup_companion(store: &Path) -> Option<PathBuf> {
    let bundles = installed_bundles(store);
    let selected = select_bundle(&bundles, env!("CARGO_PKG_VERSION"), WIRE_PROTOCOL_VERSION)?;
    super::transport::find_sidecar_in(&selected.dir)
}

/// The companion of this user's setup directory, when one exists.
#[must_use]
pub fn find_user_setup_companion() -> Option<PathBuf> {
    find_setup_companion(&store_root()?)
}

/// Public keys of the release signatures that this binary holds.
#[must_use]
pub const fn release_signing_keys() -> ReleaseKeys {
    RELEASE_KEYS
}

#[cfg(test)]
#[path = "setup_store_tests.rs"]
pub(crate) mod tests;
