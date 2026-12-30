//! Signed extension discovery and the private Wire v1 protocol.
//!
//! The host supplies the trusted locations and the signature verifier.
//! Only discovery can construct a [`VerifiedExtension`]. The host can then
//! select an interactive command or a framed [`ExtensionClient`].

mod client;
mod discovery;
mod manifest;
pub mod stream;
pub mod wire;

pub use client::{
    CANCEL_GRACE, ClientError, ClientOptions, DEFAULT_HANDSHAKE_TIMEOUT, ExtensionClient,
    ExtensionExit, STDERR_TAIL_CAP, finish_exchange,
};
pub use discovery::{ExtensionEnv, VerifiedExtension, discover};
pub use manifest::{
    Ed25519Verifier, ExtensionManifest, ExtensionTrustError, ManifestSignatureVerifier,
};

/// The only protocol version that this host accepts.
pub const PROTOCOL_VERSION: u32 = 1;

/// The lowercase SHA-256 digest that closes a Wire v1 binary stream.
#[must_use]
pub fn digest_hex(digest: sha2::Sha256) -> String {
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
