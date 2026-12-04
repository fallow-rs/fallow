//! Detached signatures of release artifacts.
//!
//! The release workflow signs each binary and each type-aware bundle twice:
//! with an Ed25519 key in `<file>.sig`, and with an ML-DSA-65 key (FIPS 204)
//! in `<file>.mldsa65.sig`. Fallow holds both public keys and checks a
//! companion with them before the companion is trusted.

use ed25519_dalek::{Signature, VerifyingKey};
use ml_dsa::{EncodedSignature, EncodedVerifyingKey, MlDsa65};

/// Ed25519 public key of the release signatures. It must equal
/// `EMBEDDED_PUBLIC_KEY` in `npm/fallow/scripts/verify-binary.js`;
/// `scripts/signing-key-parity.mjs` checks this.
pub const RELEASE_BINARY_SIGNING_KEY: [u8; 32] = [
    131, 78, 111, 215, 115, 51, 230, 238, 223, 119, 147, 71, 199, 16, 172, 180, 3, 210, 216, 35,
    77, 85, 159, 94, 215, 200, 126, 85, 42, 222, 11, 209,
];

/// Length of a detached Ed25519 signature.
pub const SIGNATURE_BYTES: usize = 64;

/// Check a detached signature of `data` against `key`.
///
/// # Errors
///
/// Returns a message when the key is invalid, the signature has the wrong
/// length, or the signature does not match `data`.
pub fn verify_detached(data: &[u8], signature: &[u8], key: &[u8; 32]) -> Result<(), String> {
    let signature: [u8; SIGNATURE_BYTES] = signature.try_into().map_err(|_| {
        format!(
            "the signature has {} bytes, expected {SIGNATURE_BYTES}",
            signature.len()
        )
    })?;
    let key = VerifyingKey::from_bytes(key)
        .map_err(|error| format!("the compiled-in release key is invalid: {error}"))?;
    key.verify_strict(data, &Signature::from_bytes(&signature))
        .map_err(|_| "the signature does not match the Fallow release key".to_owned())
}

/// File name suffix of the detached ML-DSA-65 signature of an artifact.
pub const MLDSA65_SIGNATURE_SUFFIX: &str = ".mldsa65.sig";

/// Length of a raw ML-DSA-65 public key.
pub const MLDSA65_PUBLIC_KEY_BYTES: usize = 1952;

/// Length of a detached ML-DSA-65 signature.
pub const MLDSA65_SIGNATURE_BYTES: usize = 3309;

/// Last release that has no ML-DSA-65 signatures. An artifact of a later
/// release must carry one. `scripts/signing-key-parity.mjs` checks that every
/// verifier uses the same value.
pub const MLDSA_REQUIRED_AFTER_VERSION: &str = "3.53.0";

/// Raw ML-DSA-65 public key of the release signatures, as hex. It must equal
/// `MLDSA65_PUBLIC_KEY_HEX` in `npm/fallow/scripts/verify-binary.js`;
/// `scripts/signing-key-parity.mjs` checks this.
const MLDSA65_PUBLIC_KEY_HEX: &str = concat!(
    "4c48de0f1acf20ada796c8ab150711c85fe6bc6150700f3351a0954b120decce",
    "df3313f1ed909ab7e777f8e04737ac0e545728aea7caf36567efcf6896a56b0d",
    "4e0eb58eb3763066b80ec5d150de68bd8d970930d956552966062a7a8e71c218",
    "e680760d983ebcf29e2343b235d9c0ea0715538b30d4d01988d47082542b8645",
    "a61701ba8ef754e83381093b3c3c05922918fd09e6714ec7acbf5b3cf0d2da9e",
    "87f800c5e9094b11c7e189fe13f0dcb81c2121d870065a7e1ea3d060aa598428",
    "0873fa7726e4bbd4930b7724f87b3881469d84ed3c36fa6485492e663f92fed9",
    "95b7b87feabb654f5f481a41152bf74c78c18e05d7c91c569abe16179baba0ea",
    "cd96778236ea5b39a23d576012417fd3c02688396ffc0b9da9f572ab7ee66fa1",
    "eb8f19ab1dd8be3cb2bf3c40ce90495aa5b233dc37fe02c949bdc834c9ecfe1b",
    "d238531449354c78f44ff57d755d7cd6b679962994811fd319657f87e41bc4eb",
    "c4f253907f8c128e7e5c02d221b3121eeef70248fa415038bcdfe27bdf728282",
    "8db6a78682b08cfd7329040166479831cd6f01309f623a1413e969886d3fbccf",
    "b8f219cb2c30a2dac8a053f16608b6c371b1fcf7434658daf93a36c21bc95c8c",
    "34663e38689105313fe19e7af8da7fe365f8af794495700744fa3568ad0193bd",
    "ff8d5e5cf9a0876204dd0e27f05d11b8ec1365fdca938d97647fee413e4c94d6",
    "21ce28ab7f7d7c66adb56a626b01af005131142080c1aa82e629081b9e8bb2d0",
    "1982d9671ab9f4e31a5f624aeefdcda143e94d4582da8a6435f817dd2c03f20e",
    "8b1f462631e4fc82f6dcd0146d7365d4ed7611bd3b5e541d8f989f9693c98dbe",
    "1492960908bfa9f03ebf1af5244af44a537bc80f8bfd7d18acc4177a7b736f81",
    "6b035e2f20f9494fc9025ae0e9034b3010c9293fccbd7da4c8f5add8e1e3a7cf",
    "3ac3df9fa049e4201fd7a85a24992e4a5de268f89f4cae9f9f15b78f798eb5e3",
    "aa5c89561ae4a294da473d7454881a6333faf6855f4248e95accfce40b9ca8ff",
    "8cfc725ada938df53140c9c653e5221864b6551676f156365c619ead85520459",
    "f83a83c6044c1741d85855375eeab48193a90b3f726369deaa49b83107ed7e6c",
    "4852162c9f54e67cadd9dbc245b9794f1d65ba0f2d706fbd5eee034dcd37bbd0",
    "6d2028bd30795d564a50ef993a9eed3a2735182c73820bfafa9944a607c88c5b",
    "c69e27e31a6b7f4d4a804c7df1d1cea0968aa1ade59b69d38239e8fcdba466ea",
    "805ef10af3909b6671b3b6387d89d463e7e14700163e03f8e3a62573bb94af43",
    "2f1dabdb346fc2ef879afec074d89f02e8dea509e754f5436da51a773510ec87",
    "377e864f54034f3ee45430803f0215a746bd23ea6a7369fb8ec39cdefc7a79d5",
    "d6236bd0721139b289c6ea445963e9301403ed730203155156e00b56df4ca632",
    "0e8bde8bda8160d9fa48927013838e70cb4bd8ba55ed5ecbaeec118cbbac42bf",
    "efbf5ee5e631bcc0ffbcfbe1c2a6b317fe4ac4d19a18f02485a8745072c24b2b",
    "a59387a4cd49b4566bd552755cabdfa1c81d962eea7194270ddd0a4f89e014f4",
    "37ea18fcabb332676b305ae4ea023aa4bfbf49b76d666f611df9c66869e485d0",
    "ea6aa5c7de0bd02739022fc03e0a1178966bbe08506ced844685c05682b63ba8",
    "1efc7fc2e9167a8b163b2bd68085803928e9cf0db08c2032dc865d763a22bc93",
    "768b6046621ffcf5a79c1bf61b8fd39c9d6554edd3d1df89008f38967feee52b",
    "c91f573f3497cb0d3ea783388d583cf40807f315bbd30cf11589e764c9f66dbb",
    "acd537088be5d7233eaef5b629b7dda513173a321160db4237c0747bc3cb1b3e",
    "2ea6b3af60de4d2cbf7755a7063b79063ce850ab2aed158c9e0ab24d446f3fe8",
    "08076044e7913d2a8b81232f6ddd60d200a4122de028c372cb59ccd553b8d2ee",
    "430d47a39b5eb8f64288e4e6661518f7be79c00ecd73b9cb88bb907221af96f7",
    "ebad12a438a027a869ace3859a299bad8ad234b5a0bf5a7de50e0240a7db63fb",
    "ca9374087031fff30a10ab0c73d77e7acc262e3e1e5eeea7573374901d9700cb",
    "7a8acff745ea7229a7bc85b3fa2e7dff006e189b20d8e8046c09d6dc8362c82f",
    "c6a4dab850ce308789aaa8d472c74011f2e4d36b596e03804b58f020833d1beb",
    "a34cc7d1c01048ac27adc36e0d00da9f1d0109cae726b77cb0a96646fed2f4f5",
    "b9d4aaf33392f01167d762f380af298279345eee66df697cb1cc3fdb96fdc578",
    "94ae744bb03f68843bf0925c683061c486724e246241ea6b7b21787c3ce5304f",
    "30b3af3b5bb30921c630ad3691c02a67d70b7a1ad0bf03b740325f67632d1f36",
    "dc2fbf880f0c50a2906a8beea98214e20953eaeb35823b94514e1c3cc34c2a48",
    "9bc0a1f014a4d87519e1bb36ffeafecb1bc47081b4b96f771c3d700d9ef44c59",
    "7635ab3dbaa1f0fb43397166d7e6ab0abfafe4a731cab9c2f1c666bf663882b5",
    "ae70a8b6f29dcb5f8f62a383c2e294c186b6ebaa4f148e348de578fb1e611573",
    "d1bbb2474313b66ba4a0755095eb716e3f486fd771dce3d3f780d6ac01be7fa7",
    "24f3ae5576b1fb0a306a1cddf1a5b92c98041fd199ee541b73814d2d18aad8b8",
    "79167820f92944e3f2e34e5f331cfea5cb17a88b5d06d2adfb53413d7fc1886c",
    "050bb39b367313f0e0a3c9d2db819149e03b71d0240ee8a33e2bf2c32e3ab089",
    "4d05c50d941edcf18aef5298603326c0fa91521e08a0044948486bd5db9bf2e6",
);

/// ML-DSA-65 public key of the release signatures.
pub const RELEASE_MLDSA65_SIGNING_KEY: [u8; MLDSA65_PUBLIC_KEY_BYTES] =
    decode_hex(MLDSA65_PUBLIC_KEY_HEX);

/// The two public keys that check a release artifact.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReleaseKeys {
    /// Raw Ed25519 public key.
    pub ed25519: [u8; 32],
    /// Raw ML-DSA-65 public key.
    pub mldsa65: [u8; MLDSA65_PUBLIC_KEY_BYTES],
}

/// The public keys of the Fallow release signatures.
pub const RELEASE_KEYS: ReleaseKeys = ReleaseKeys {
    ed25519: RELEASE_BINARY_SIGNING_KEY,
    mldsa65: RELEASE_MLDSA65_SIGNING_KEY,
};

/// The detached signatures of one artifact. `mldsa65` is `None` when the
/// artifact has no `.mldsa65.sig` sibling.
#[derive(Debug, Clone, Copy)]
pub struct DetachedSignatures<'a> {
    /// Content of `<file>.sig`.
    pub ed25519: &'a [u8],
    /// Content of `<file>.mldsa65.sig`, when that file exists.
    pub mldsa65: Option<&'a [u8]>,
}

const fn hex_value(digit: u8) -> u8 {
    match digit {
        b'0'..=b'9' => digit - b'0',
        b'a'..=b'f' => digit - b'a' + 10,
        _ => panic!("the ML-DSA-65 public key hex has a character outside 0-9a-f"),
    }
}

const fn decode_hex<const N: usize>(hex: &str) -> [u8; N] {
    let digits = hex.as_bytes();
    assert!(
        digits.len() == N * 2,
        "the ML-DSA-65 public key hex has the wrong length"
    );
    let mut bytes = [0_u8; N];
    let mut index = 0;
    while index < N {
        bytes[index] = (hex_value(digits[index * 2]) << 4) | hex_value(digits[index * 2 + 1]);
        index += 1;
    }
    bytes
}

/// Check a detached pure ML-DSA-65 signature (FIPS 204, empty context) of
/// `data` against `key`.
///
/// # Errors
///
/// Returns a message when the signature has the wrong length, is not a valid
/// encoding, or does not match `data`.
pub fn verify_mldsa65_detached(
    data: &[u8],
    signature: &[u8],
    key: &[u8; MLDSA65_PUBLIC_KEY_BYTES],
) -> Result<(), String> {
    let encoded = EncodedSignature::<MlDsa65>::try_from(signature).map_err(|_| {
        format!(
            "the ML-DSA-65 signature has {} bytes, expected {MLDSA65_SIGNATURE_BYTES}",
            signature.len()
        )
    })?;
    let mismatch = || "the ML-DSA-65 signature does not match the Fallow release key".to_owned();
    let signature = ml_dsa::Signature::<MlDsa65>::decode(&encoded).ok_or_else(mismatch)?;
    let key = ml_dsa::VerifyingKey::<MlDsa65>::decode(&EncodedVerifyingKey::<MlDsa65>::from(*key));
    if key.verify_with_context(data, &[], &signature) {
        Ok(())
    } else {
        Err(mismatch())
    }
}

/// True when an artifact of `version` must carry an ML-DSA-65 signature.
///
/// An unknown version (`None`) does not require one. Only a plain
/// `major.minor.patch` version at or below [`MLDSA_REQUIRED_AFTER_VERSION`]
/// is exempt. A pre-release, a build suffix, or a malformed version requires
/// one, so a crafted version label cannot skip the check.
#[must_use]
pub fn mldsa_required(version: Option<&str>) -> bool {
    let Some(version) = version else {
        return false;
    };
    let Some(threshold) = parse_version(MLDSA_REQUIRED_AFTER_VERSION) else {
        return true;
    };
    parse_version(version).is_none_or(|parsed| parsed > threshold)
}

/// Parse a plain `major.minor.patch` release version, with an optional `v`
/// prefix. A pre-release or build suffix does not parse.
fn parse_version(version: &str) -> Option<(u64, u64, u64)> {
    let version = version.trim();
    let version = version.strip_prefix('v').unwrap_or(version);
    let mut parts = version.split('.');
    let mut next = || -> Option<u64> {
        let part = parts.next()?;
        if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        part.parse().ok()
    };
    let parsed = (next()?, next()?, next()?);
    if parts.next().is_some() {
        return None;
    }
    Some(parsed)
}

/// Check both detached signatures of a release artifact.
///
/// The Ed25519 signature must always match. When an ML-DSA-65 signature is
/// present it must match too. When it is absent, the artifact is accepted
/// only when [`mldsa_required`] is false for `version`.
///
/// # Errors
///
/// Returns a message for the first signature that is missing, malformed, or
/// does not match `data`.
pub fn verify_release_signatures(
    data: &[u8],
    signatures: &DetachedSignatures<'_>,
    keys: &ReleaseKeys,
    version: Option<&str>,
) -> Result<(), String> {
    verify_detached(data, signatures.ed25519, &keys.ed25519)?;
    match signatures.mldsa65 {
        Some(signature) => verify_mldsa65_detached(data, signature, &keys.mldsa65),
        None if mldsa_required(version) => Err(format!(
            "the ML-DSA-65 signature is missing; every release after {MLDSA_REQUIRED_AFTER_VERSION} has one"
        )),
        None => Ok(()),
    }
}

#[cfg(test)]
#[path = "release_signature_tests.rs"]
mod tests;
