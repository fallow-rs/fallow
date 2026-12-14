//! Signed extension discovery and the private Wire v1 protocol.
//!
//! The host supplies the trusted locations and the signature verifier.
//! Only discovery can construct a [`VerifiedExtension`]. The host can then
//! select an interactive command or a framed [`ExtensionClient`].

mod client;
mod discovery;
mod manifest;
pub mod wire;

pub use client::{
    CANCEL_GRACE, ClientError, ClientOptions, DEFAULT_HANDSHAKE_TIMEOUT, ExtensionClient,
    ExtensionExit, STDERR_TAIL_CAP,
};
pub use discovery::{VerifiedExtension, discover};
pub use manifest::{ExtensionManifest, ExtensionTrustError, ManifestSignatureVerifier};

/// The only protocol version that this host accepts.
pub const PROTOCOL_VERSION: u32 = 1;

fn digest_hex(digest: sha2::Sha256) -> String {
    use sha2::Digest;
    use std::fmt::Write;

    digest
        .finalize()
        .iter()
        .fold(String::with_capacity(64), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

#[cfg(test)]
mod tests;
