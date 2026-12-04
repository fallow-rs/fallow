use ed25519_dalek::Signer as _;
use ml_dsa::{KeyExport as _, Keypair as _, MlDsa65};

use super::*;

const DATA: &[u8] = b"release artifact bytes";

struct TestSigner {
    ed25519: ed25519_dalek::SigningKey,
    mldsa65: ml_dsa::SigningKey<MlDsa65>,
}

impl TestSigner {
    fn from_seed(seed: u8) -> Self {
        Self {
            ed25519: ed25519_dalek::SigningKey::from_bytes(&[seed; 32]),
            mldsa65: ml_dsa::SigningKey::<MlDsa65>::from_seed(&[seed; 32].into()),
        }
    }

    fn keys(&self) -> ReleaseKeys {
        let mldsa65: [u8; MLDSA65_PUBLIC_KEY_BYTES] = self
            .mldsa65
            .verifying_key()
            .to_bytes()
            .as_slice()
            .try_into()
            .expect("an ML-DSA-65 public key has 1952 bytes");
        ReleaseKeys {
            ed25519: self.ed25519.verifying_key().to_bytes(),
            mldsa65,
        }
    }

    fn ed25519(&self, data: &[u8]) -> Vec<u8> {
        self.ed25519.sign(data).to_bytes().to_vec()
    }

    fn mldsa65(&self, data: &[u8]) -> Vec<u8> {
        self.mldsa65
            .expanded_key()
            .sign_deterministic(data, &[])
            .expect("deterministic ML-DSA-65 signature")
            .encode()
            .to_vec()
    }
}

fn signatures<'a>(ed25519: &'a [u8], mldsa65: Option<&'a [u8]>) -> DetachedSignatures<'a> {
    DetachedSignatures { ed25519, mldsa65 }
}

#[test]
fn the_compiled_in_mldsa65_key_decodes_from_its_hex() {
    assert_eq!(MLDSA65_PUBLIC_KEY_HEX.len(), MLDSA65_PUBLIC_KEY_BYTES * 2);
    let hex = RELEASE_MLDSA65_SIGNING_KEY
        .iter()
        .fold(String::new(), |mut hex, byte| {
            use std::fmt::Write as _;
            write!(hex, "{byte:02x}").expect("write to a String");
            hex
        });
    assert_eq!(hex, MLDSA65_PUBLIC_KEY_HEX);
}

#[test]
fn a_valid_mldsa65_signature_verifies() {
    let signer = TestSigner::from_seed(7);
    let keys = signer.keys();
    let signature = signer.mldsa65(DATA);
    assert_eq!(signature.len(), MLDSA65_SIGNATURE_BYTES);
    assert_eq!(
        verify_mldsa65_detached(DATA, &signature, &keys.mldsa65),
        Ok(())
    );
}

#[test]
fn an_mldsa65_signature_of_another_key_is_rejected() {
    let signature = TestSigner::from_seed(7).mldsa65(DATA);
    let other = TestSigner::from_seed(8).keys();
    let error = verify_mldsa65_detached(DATA, &signature, &other.mldsa65)
        .expect_err("another key is rejected");
    assert!(error.contains("does not match"), "{error}");
    assert!(verify_mldsa65_detached(DATA, &signature, &RELEASE_MLDSA65_SIGNING_KEY).is_err());
}

#[test]
fn an_mldsa65_signature_of_changed_data_is_rejected() {
    let signer = TestSigner::from_seed(7);
    let signature = signer.mldsa65(DATA);
    let mut changed = DATA.to_vec();
    changed[0] ^= 1;
    assert!(verify_mldsa65_detached(&changed, &signature, &signer.keys().mldsa65).is_err());

    let mut tampered = signature;
    tampered[100] ^= 1;
    assert!(verify_mldsa65_detached(DATA, &tampered, &signer.keys().mldsa65).is_err());
}

#[test]
fn an_mldsa65_signature_with_the_wrong_length_is_rejected() {
    let signer = TestSigner::from_seed(7);
    let signature = signer.mldsa65(DATA);
    let short = verify_mldsa65_detached(DATA, &signature[..3308], &signer.keys().mldsa65)
        .expect_err("a short signature is rejected");
    assert!(short.contains("3308 bytes"), "{short}");
    let mut long = signature;
    long.push(0);
    assert!(verify_mldsa65_detached(DATA, &long, &signer.keys().mldsa65).is_err());
    assert!(verify_mldsa65_detached(DATA, &[], &signer.keys().mldsa65).is_err());
}

#[test]
fn mldsa_is_required_only_after_the_last_release_without_it() {
    assert!(!mldsa_required(None));
    for version in ["3.53.0", "v3.53.0", "3.52.9", "2.99.99", "0.0.0"] {
        assert!(!mldsa_required(Some(version)), "{version}");
    }
    for version in [
        "3.53.1",
        "3.54.0",
        "v3.54.0",
        "3.54.0-rc.1",
        "4.0.0",
        "3.53.1+build",
    ] {
        assert!(mldsa_required(Some(version)), "{version}");
    }
    // A pre-release or build label never exempts an artifact, so a crafted
    // version at or below the threshold cannot skip the check.
    for crafted in [
        "3.53.0-rc.1",
        "3.52.0-x",
        "3.53.0+",
        "3.53.0+build",
        "3.53.0-rc_1",
    ] {
        assert!(mldsa_required(Some(crafted)), "{crafted}");
    }
    for malformed in ["", "3.54", "three", "3.54.0.1", "3.54.0-", "-1.0.0"] {
        assert!(mldsa_required(Some(malformed)), "{malformed:?}");
    }
}

#[test]
fn both_signatures_verify_together() {
    let signer = TestSigner::from_seed(7);
    let ed25519 = signer.ed25519(DATA);
    let mldsa65 = signer.mldsa65(DATA);
    let both = signatures(&ed25519, Some(&mldsa65));
    for version in [None, Some("3.53.0"), Some("3.54.0")] {
        assert_eq!(
            verify_release_signatures(DATA, &both, &signer.keys(), version),
            Ok(())
        );
    }
}

#[test]
fn a_present_mldsa65_signature_must_verify_at_every_version() {
    let signer = TestSigner::from_seed(7);
    let ed25519 = signer.ed25519(DATA);
    let wrong = TestSigner::from_seed(8).mldsa65(DATA);
    let bad = signatures(&ed25519, Some(&wrong));
    for version in [None, Some("3.53.0"), Some("3.54.0")] {
        assert!(verify_release_signatures(DATA, &bad, &signer.keys(), version).is_err());
    }
}

#[test]
fn a_bad_ed25519_signature_fails_even_with_a_valid_mldsa65_signature() {
    let signer = TestSigner::from_seed(7);
    let wrong = TestSigner::from_seed(8).ed25519(DATA);
    let mldsa65 = signer.mldsa65(DATA);
    let error = verify_release_signatures(
        DATA,
        &signatures(&wrong, Some(&mldsa65)),
        &signer.keys(),
        None,
    )
    .expect_err("a bad Ed25519 signature is rejected");
    assert!(error.contains("Fallow release key"), "{error}");
}

#[test]
fn a_missing_mldsa65_signature_is_refused_above_the_threshold() {
    let signer = TestSigner::from_seed(7);
    let ed25519 = signer.ed25519(DATA);
    let missing = signatures(&ed25519, None);
    let error = verify_release_signatures(DATA, &missing, &signer.keys(), Some("3.54.0"))
        .expect_err("a later release needs an ML-DSA-65 signature");
    assert!(error.contains("ML-DSA-65 signature is missing"), "{error}");
}

#[test]
fn a_missing_mldsa65_signature_is_accepted_at_or_below_the_threshold() {
    let signer = TestSigner::from_seed(7);
    let ed25519 = signer.ed25519(DATA);
    let missing = signatures(&ed25519, None);
    for version in [None, Some("3.53.0"), Some("3.40.0")] {
        assert_eq!(
            verify_release_signatures(DATA, &missing, &signer.keys(), version),
            Ok(())
        );
    }
}

/// `tests/fixtures/release-signing/mldsa65-node-vector.json` holds a signature
/// that `.github/scripts/sign-binary-mldsa.mjs` made with `node:crypto`. The
/// Rust verifier must accept it, so both sides use pure ML-DSA-65 with an
/// empty context.
#[test]
fn the_node_signed_vector_verifies() {
    let vector: serde_json::Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/release-signing/mldsa65-node-vector.json"
    ))
    .expect("parse the vector");
    let field = |name: &str| vector[name].as_str().expect("string field").to_owned();
    let decode = |hex: &str| -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).expect("hex byte"))
            .collect()
    };
    let message = field("message_utf8");
    let key: [u8; MLDSA65_PUBLIC_KEY_BYTES] = decode(&field("public_key_hex"))
        .try_into()
        .expect("raw ML-DSA-65 public key");
    let mut signature = decode(&field("signature_hex"));

    assert!(verify_mldsa65_detached(message.as_bytes(), &signature, &key).is_ok());
    signature[0] ^= 1;
    assert!(verify_mldsa65_detached(message.as_bytes(), &signature, &key).is_err());
}
