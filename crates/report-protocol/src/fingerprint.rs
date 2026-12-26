//! Stable FNV-1a 64 fingerprints and finding identifier schemes.
//!
//! All fallow tools share one FNV-1a 64 implementation so finding identifiers
//! and fingerprints stay identical across crates and across Rust releases.

use serde::{Deserialize, Serialize};

const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0100_0000_01b3;
/// Written after each part. No UTF-8 string contains this byte, so the parts
/// `["ab", "c"]` and `["a", "bc"]` produce different hashes.
const PART_SEPARATOR: u8 = 0xff;

const fn fnv1a64_update(mut hash: u64, bytes: &[u8]) -> u64 {
    let mut index = 0;
    while index < bytes.len() {
        hash ^= bytes[index] as u64;
        hash = hash.wrapping_mul(FNV_PRIME);
        index += 1;
    }
    hash
}

const fn fnv1a64_update_part(hash: u64, part: &str) -> u64 {
    fnv1a64_update(fnv1a64_update(hash, part.as_bytes()), &[PART_SEPARATOR])
}

/// FNV-1a 64 hash of `parts`, with the byte `0xff` written after each part.
///
/// The output is fixed across Rust versions and across platforms.
#[must_use]
pub fn fnv1a64_parts(parts: &[&str]) -> u64 {
    parts.iter().fold(FNV_OFFSET_BASIS, |hash, part| {
        fnv1a64_update_part(hash, part)
    })
}

/// FNV-1a 64 hash of `parts`, with the byte `0xff` written after each part,
/// formatted as 16 lowercase hexadecimal digits.
#[must_use]
pub fn fnv1a64_parts_hex(parts: &[&str]) -> String {
    format!("{:016x}", fnv1a64_parts(parts))
}

/// FNV-1a 64 hash of raw `bytes` with no part separators, formatted as 16
/// lowercase hexadecimal digits.
#[must_use]
pub fn fnv1a64_hex(bytes: &[u8]) -> String {
    format!("{:016x}", fnv1a64_update(FNV_OFFSET_BASIS, bytes))
}

/// Versioned prefix scheme for stable finding identifiers.
///
/// A scheme prefix identifies the hash input layout for a finding family. When
/// a hash input layout changes, a new scheme variant gets a new prefix so old
/// identifiers do not collide with new ones.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum IdScheme {
    /// Dead-code finding identifier scheme (`dc1`).
    DeadCodeV1,
    /// Code-duplication finding identifier scheme (`dup1`).
    DuplicationV1,
    /// Code-health finding identifier scheme (`hl1`).
    HealthV1,
    /// Security finding identifier scheme (`sec1`).
    SecurityV1,
    /// Rust analysis finding identifier scheme (`rs1`).
    RustV1,
}

impl IdScheme {
    /// The short versioned prefix string for this scheme.
    #[must_use]
    pub const fn prefix(&self) -> &'static str {
        match self {
            Self::DeadCodeV1 => "dc1",
            Self::DuplicationV1 => "dup1",
            Self::HealthV1 => "hl1",
            Self::SecurityV1 => "sec1",
            Self::RustV1 => "rs1",
        }
    }

    /// Format a stable finding identifier as `{prefix}:{rule}:{hash:016x}`.
    ///
    /// The hash input is `[prefix, rule, parts...]` using [`fnv1a64_parts`].
    #[must_use]
    pub fn format_id(&self, rule: &str, parts: &[&str]) -> String {
        let prefix = self.prefix();
        let hash = fnv1a64_update_part(fnv1a64_update_part(FNV_OFFSET_BASIS, prefix), rule);
        let hash = parts
            .iter()
            .fold(hash, |acc, part| fnv1a64_update_part(acc, part));
        format!("{prefix}:{rule}:{hash:016x}")
    }
}
