use std::fmt;
use std::path::{Component, Path};

use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};

use super::PROTOCOL_VERSION;

/// The host selects the signature algorithm and the trusted keys.
pub trait ManifestSignatureVerifier: Send + Sync {
    /// Reject a signature that does not authenticate the entire payload.
    fn verify(&self, canonical_payload: &[u8], signature: &str) -> Result<(), ExtensionTrustError>;
}

/// Verifies Wire v1 manifests with the host's trusted Ed25519 public key.
pub struct Ed25519Verifier([u8; 32]);

impl Ed25519Verifier {
    /// Use the same public key for every manifest in a discovery pass.
    #[must_use]
    pub const fn new(public_key: [u8; 32]) -> Self {
        Self(public_key)
    }
}

impl ManifestSignatureVerifier for Ed25519Verifier {
    fn verify(&self, canonical_payload: &[u8], signature: &str) -> Result<(), ExtensionTrustError> {
        if !is_lower_hex(signature, 128) {
            return Err(ExtensionTrustError::InvalidSignature);
        }
        let signature = signature
            .parse::<Signature>()
            .map_err(|_| ExtensionTrustError::InvalidSignature)?;
        VerifyingKey::from_bytes(&self.0)
            .and_then(|key| key.verify_strict(canonical_payload, &signature))
            .map_err(|_| ExtensionTrustError::InvalidSignature)
    }
}

fn is_lower_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

/// Untrusted fields from a version 1 extension manifest.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtensionManifest {
    pub schema_version: u32,
    pub extension_name: String,
    pub reserved_commands: Vec<String>,
    pub binary_rel_path: String,
    pub binary_sha256: String,
    pub protocol_version: u32,
    pub signature: String,
}

impl ExtensionManifest {
    /// Return compact UTF-8 JSON in declaration order, without the signature.
    /// The order of the commands is part of the signed payload.
    pub fn canonical_payload(&self) -> Result<Vec<u8>, ExtensionTrustError> {
        #[derive(Serialize)]
        struct Payload<'a> {
            schema_version: u32,
            extension_name: &'a str,
            reserved_commands: &'a [String],
            binary_rel_path: &'a str,
            binary_sha256: &'a str,
            protocol_version: u32,
        }

        Ok(serde_json::to_vec(&Payload {
            schema_version: self.schema_version,
            extension_name: &self.extension_name,
            reserved_commands: &self.reserved_commands,
            binary_rel_path: &self.binary_rel_path,
            binary_sha256: &self.binary_sha256,
            protocol_version: self.protocol_version,
        })?)
    }

    pub(super) fn verify(
        &self,
        verifier: &dyn ManifestSignatureVerifier,
    ) -> Result<(), ExtensionTrustError> {
        if self.schema_version != 1 || self.protocol_version != PROTOCOL_VERSION {
            return Err(ExtensionTrustError::InvalidManifest("unsupported version"));
        }
        if !is_token(&self.extension_name)
            || self
                .reserved_commands
                .iter()
                .any(|name| !is_token(name) || name.starts_with('-'))
        {
            return Err(ExtensionTrustError::InvalidManifest(
                "invalid name or command",
            ));
        }
        if !is_lower_hex(&self.binary_sha256, 64) {
            return Err(ExtensionTrustError::InvalidManifest("invalid SHA-256"));
        }
        if !valid_relative_path(&self.binary_rel_path) {
            return Err(ExtensionTrustError::InvalidPath);
        }
        if self.signature.is_empty() {
            return Err(ExtensionTrustError::InvalidSignature);
        }
        verifier.verify(&self.canonical_payload()?, &self.signature)
    }
}

fn is_token(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn valid_relative_path(value: &str) -> bool {
    // Path::components removes interior "." and repeated separators.
    // Wire paths use "/" on every platform and exclude drive and stream names.
    !value.contains(['\0', '\\', ':'])
        && value.split('/').all(|part| {
            !matches!(part, "" | "." | "..") && !part.eq_ignore_ascii_case("node_modules")
        })
        && Path::new(value)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

/// The first failed check aborts discovery for both locations.
#[derive(Debug)]
pub enum ExtensionTrustError {
    Io(std::io::Error),
    Json(serde_json::Error),
    InvalidManifest(&'static str),
    InvalidSignature,
    InvalidPath,
    InsecurePermissions,
    DigestMismatch,
    ShadowedCommand(String),
}

impl fmt::Display for ExtensionTrustError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(f),
            Self::Json(error) => error.fmt(f),
            Self::InvalidManifest(reason) => write!(f, "Invalid extension manifest ({reason})"),
            Self::InvalidSignature => f.write_str("Invalid extension signature"),
            Self::InvalidPath => f.write_str("Invalid extension path or file type"),
            Self::InsecurePermissions => f.write_str("Unsafe extension ownership or permissions"),
            Self::DigestMismatch => {
                f.write_str("The extension digest differs from the signed digest")
            }
            Self::ShadowedCommand(name) => write!(f, "Duplicate extension or command {name:?}"),
        }
    }
}

impl std::error::Error for ExtensionTrustError {}

impl From<std::io::Error> for ExtensionTrustError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for ExtensionTrustError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}
